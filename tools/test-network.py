"""Boot the shipping ISO with an isolated Ethernet peer. No TAP, host ports or external DNS."""
from pathlib import Path
import json
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

SERVER = bytes([10, 7, 0, 1])
CLIENT = bytes([10, 7, 0, 42])
MAC = bytes.fromhex("020000000001")
NAME = b"\x08hydrogen\x04test\x00"
BODY = b"Hello from Hydrogen!\n"
RESPONSE = b"HTTP/1.0 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n" % len(BODY) + BODY


def pack(fmt, *args):
    return struct.pack("!" + fmt, *args)


def checksum(buf):
    buf += b"\0" * (len(buf) % 2)
    n = sum(struct.unpack("!%dH" % (len(buf) // 2), buf))
    while n > 65535:
        n = (n >> 16) + (n & 65535)
    return 65535 - n


class Peer:
    """A minimal fixed DHCP lease, DNS A record and HTTP/1.0 test endpoint."""
    def __init__(self, link):
        self.link = link
        self.seen = []
        self.error = None
        self.enabled = True
        self.tx = {}
        self.ident = 0

    def loop(self):
        def read(n):
            data = b""
            while len(data) < n:
                chunk = self.link.recv(n - len(data))
                if not chunk:
                    raise EOFError
                data += chunk
            return data
        try:
            while True:
                n, = struct.unpack("!I", read(4))
                assert n <= 65536
                frame = read(n)
                if self.enabled:
                    self.handle(frame)
        except (EOFError, ConnectionResetError):
            return
        except Exception as exc:
            self.error = exc
            raise

    def send(self, data):
        self.link.sendall(pack("I", len(data)) + data)

    def ip(self, proto, packet, dest=CLIENT):
        self.ident += 1
        header = pack("BBHHHBBH", 69, 0, 20 + len(packet), self.ident, 0, 64, proto, 0) + SERVER + dest
        header = header[:10] + pack("H", checksum(header)) + header[12:]
        self.send(self.client + MAC + b"\x08\x00" + header + packet)

    def udp(self, port, remote, data, dest=CLIENT):
        self.ip(17, pack("HHHH", port, remote, 8 + len(data), 0) + data, dest)

    def tcp(self, port, seq, ack, flags, data=b""):
        head = pack("HHIIBBHHH", 80, port, seq, ack, 80, flags, 16384, 0, 0)
        pseudo = SERVER + CLIENT + pack("BBH", 0, 6, len(head) + len(data))
        self.ip(6, head[:16] + pack("H", checksum(pseudo + head + data)) + head[18:] + data)

    def handle(self, frame):
        self.client = frame[6:12]
        if frame[12:14] == b"\x08\x06":
            if frame[20:22] == b"\0\1" and frame[38:42] == SERVER:
                self.send(self.client + MAC + b"\x08\x06" + frame[14:20] + b"\0\2" + MAC + SERVER + self.client + CLIENT)
            return
        if frame[12:14] != b"\x08\x00":
            return
        ip = frame[14:]
        assert checksum(ip[:20]) == 0
        payload = ip[20:int.from_bytes(ip[2:4], "big")]
        port, dst = struct.unpack("!HH", payload[:4])
        if ip[9] == 17:
            data = payload[8:]
            if dst == 67:
                kind = 2 if b"\x35\x01\x01" in data[240:] else 5
                self.seen.append("offer" if kind == 2 else "ack")
                header = b"\x02" + data[1:12] + bytes(4) + CLIENT + SERVER + data[24:240]
                opts = (bytes([53, 1, kind, 54, 4]) + SERVER + b"\x01\x04\xff\xff\xff\x00"
                        + b"\x03\x04" + SERVER + b"\x06\x04" + SERVER + b"\x33\x04\x00\x00\x0e\x10\xff")
                self.udp(67, 68, (header + opts).ljust(300, b"\0"), b"\xff" * 4)
            if dst == 53 and ip[16:20] == SERVER:
                end = data.index(b"\0", 12) + 5
                question = data[12:end]
                assert question[-4:] == b"\0\1\0\1"
                self.seen.append("dns")
                if question[:-4] == NAME:
                    self.udp(53, port, data[:2] + pack("HHHHH", 0x8180, 1, 1, 0, 0)
                             + question + b"\xc0\x0c" + pack("HHIH", 1, 1, 60, 4) + SERVER)
                else:
                    self.udp(53, port, data[:2] + pack("HHHHH", 0x8183, 1, 0, 0, 0) + question)
        if ip[9] == 6 and dst == 80 and ip[16:20] == SERVER:
            assert checksum(CLIENT + SERVER + pack("BBH", 0, 6, len(payload)) + payload) == 0
            seq, ack = struct.unpack("!II", payload[4:12])
            flags = payload[13]
            data = payload[(payload[12] >> 4) * 4:]
            if flags & 2:
                self.tx[port] = 10000
                self.tcp(port, 10000, seq + 1, 0x12)
            elif data:
                assert ack == self.tx[port] + 1
                assert data.startswith(b"GET / HTTP/1.0\r\nHost: hydrogen.test\r\n")
                self.seen.append("get")
                # Deliver two TCP segments so the client has to read to EOF.
                self.tcp(port, ack, seq + len(data), 0x18, RESPONSE[:32])
                self.tcp(port, ack + 32, seq + len(data), 0x19, RESPONSE[32:])
            elif flags & 1:
                self.seen.append("fin")
                self.tcp(port, ack, seq + 1, 0x10)


def boot(size, card, storage=False):
    w, h = size.split("x")
    out = Path("build/network") / (card + ("-storage" if storage else ""))
    out.mkdir(exist_ok=True, parents=True)
    accel, cpu = ("kvm", "host") if os.access("/dev/kvm", os.R_OK | os.W_OK) else ("tcg", "max")
    with tempfile.NamedTemporaryFile() as log:
        host, guest = socket.socketpair()
        # QEMU must not block its event loop on a guest socket read.
        guest.setblocking(False)
        peer = Peer(host)
        driver = "virtio-net-pci,disable-legacy=on" if card == "virtio-net" else card
        cmd = ["timeout", "150", "qemu-system-x86_64", "-accel", accel, "-cpu", cpu,
               "-M", "q35", "-m", "512M", "-no-reboot", "-display", "none", "-qmp", "stdio",
               "-serial", "file:" + log.name, "-d", "cpu_reset,guest_errors", "-D", str(out/"qemu.log"),
               "-bios", "/usr/share/ovmf/OVMF.fd",
               "-cdrom", "build/hydrogen.iso", "-vga", "none", "-device", f"VGA,xres={w},yres={h}",
               "-device", "qemu-xhci,id=x1", "-device", "usb-kbd,bus=x1.0", "-device", "usb-mouse,bus=x1.0",
               "-netdev", f"socket,id=n,fd={guest.fileno()}", "-device", driver + ",netdev=n,romfile="]
        if storage:
            cmd.extend(["-drive", "file=build/fat/mbr.img,if=none,id=blk0,format=raw,readonly=on",
                        "-device", "virtio-blk-pci,drive=blk0,disable-legacy=on",
                        "-drive", "file=build/fat/gpt.img,if=none,id=blk1,format=raw,readonly=on",
                        "-device", "nvme,drive=blk1,serial=fat1,logical_block_size=4096,physical_block_size=4096"])
        start = time.monotonic()
        p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, pass_fds=(guest.fileno(),))
        guest.close()
        thread = threading.Thread(target=peer.loop, daemon=True)
        thread.start()

        def qmp(op, **args):
            print(json.dumps({"execute": op, "arguments": args}), file=p.stdin, flush=True)
            while True:
                line = p.stdout.readline()
                if not line:
                    raise EOFError("QEMU closed its monitor")
                response = json.loads(line)
                if "event" not in response:
                    if "error" in response:
                        raise RuntimeError(response)
                    return response["return"]

        def wait(pattern, offset=0, seconds=12):
            deadline = time.monotonic() + seconds
            while time.monotonic() < deadline:
                data = Path(log.name).read_bytes()[offset:].decode(errors="replace")
                if peer.error or p.poll() is not None or re.search(r"PANIC|KILLED|boot failed", data):
                    break
                found = re.search(pattern, data)
                if found:
                    print(card, found.group())
                    return
                time.sleep(0.05)
            if p.poll() is None:
                try:
                    qmp("screendump", filename=str(out/"failed.png"), format="png")
                except (EOFError, BrokenPipeError):
                    pass  # Preserve the original boot failure when QEMU has exited.
            raise AssertionError(f"waiting for {pattern}\n{data[-1300:]} peer={peer.seen}")

        def command(line, pattern):
            offset = os.stat(log.name).st_size
            for ch in line + "\n":
                code = {" ": "spc", ".": "dot", "\n": "ret", "/": "slash"}.get(ch, ch)
                qmp("human-monitor-command", **{"command-line": f"sendkey {code} 40"})
                time.sleep(.09)
            wait(pattern, offset)
            wait(r"\[shell \d+ screen\] /> ", offset)

        try:
            assert "QMP" in json.loads(p.stdout.readline())
            qmp("qmp_capabilities")
            wait("desktop ready realm=1", seconds=75)
            print("UEFI to Aether, seconds", round(time.monotonic()-start, 2))
            wait("net: " + card + " at")
            qmp("screendump", filename=str(out/"aether.png"), format="png")
            qmp("human-monitor-command", **{"command-line": "sendkey f12 60"})
            wait(r"\[shell \d+ screen\] /> ")
            assert not peer.seen
            command("net", r"DHCP address 10\.7\.0\.42")
            command("net dns hydrogen.test", r"DNS hydrogen\.test -> 10\.7\.0\.1")
            command("net get hydrogen.test", "Hello from Hydrogen!")
            wait("HTTP/1.0 200 OK")
            qmp("screendump", filename=str(out/"http.png"), format="png")
            if storage:
                for i in (0, 1):
                    command(f"/disk{i}/probe fat", f"FAT32 probe passed on /disk{i}")
                qmp("screendump", filename=str(out/"storage.png"), format="png")
            command("net dns invalid.test", "no adapter or DNS answer")
            command("net dns bad..name", "usage: net")
            # Drop SYNs and verify the timeout releases the stream. Further
            # requests must reuse the DHCP lease and wrap both DMA rings.
            peer.enabled = False
            command("net get 10.7.0.1", "net: timed out")
            peer.enabled = True
            for _ in range(4):
                command("net get hydrogen.test", "Hello from Hydrogen!")
            assert peer.seen.count("offer") == peer.seen.count("ack") == 1
            assert peer.seen.count("get") == peer.seen.count("fin") == 5, peer.seen
            print("PASS", card, peer.seen)
        finally:
            shutil.copyfile(log.name, out/"serial.log")
            try:
                if p.poll() is None:
                    qmp("quit")
            finally:
                p.wait(timeout=10)
                thread.join(timeout=2)
                host.close()


if __name__ == "__main__":
    size = sys.argv[1]
    assert size in {"1280x800", "1600x1000", "1920x1080"}
    for nic in [arg for arg in sys.argv[2:] if arg != "--storage"] or ["virtio-net", "e1000", "rtl8139"]:
        assert nic in {"virtio-net", "e1000", "rtl8139"}
        boot(size, nic, "--storage" in sys.argv)
