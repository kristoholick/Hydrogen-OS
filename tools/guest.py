"""Drive a Hydrogen guest in QEMU: type on its USB keyboard, move its mouse, read its log.

Shared by the interactive tests. Only image files, a private Ethernet peer and emulated
input. WSL only."""
import importlib
import json
import os
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).parent))
sys.dont_write_bytecode = True
network = importlib.import_module("test-network")

NAMED = {" ": "spc", ".": "dot", "/": "slash", "-": "minus", "=": "equal", ",": "comma", ";": "semicolon",
         "'": "apostrophe", "\n": "ret", "\b": "backspace", "[": "bracket_left", "]": "bracket_right",
         "\\": "backslash", "`": "grave_accent", "\t": "tab"}
SHIFTED = dict(zip("!@#$%^&*()", "1234567890")) | {
    "\"": "apostrophe", "_": "minus", ":": "semicolon", "?": "slash", "+": "equal", "<": "comma", ">": "dot",
    "{": "bracket_left", "}": "bracket_right", "|": "backslash", "~": "grave_accent"}


def key_for(c):
    if c.isascii() and (c.islower() or c.isdigit()):
        return c
    if c.isascii() and c.isupper():
        return "shift-" + c.lower()
    return NAMED[c] if c in NAMED else "shift-" + SHIFTED[c]


class Peer(network.Peer):
    """The usual test peer, plus /large: more than the guest's 8 KiB receive buffer, in segments
    that do not divide it evenly, sent as fast as the guest's window allows."""
    LARGE = b"HTTP/1.0 200 OK\r\nConnection: close\r\n\r\n" + bytes(33 + i * 7 % 90 for i in range(40000))
    SEGMENT = 700

    def __init__(self, link):
        super().__init__(link)
        self.large = {}

    def handle(self, frame):
        if frame[12:14] == b"\x08\x00" and frame[23] == 6 and frame[36:38] == b"\0\x50":
            self.client = frame[6:12]
            ip = frame[14:]
            payload = ip[20:int.from_bytes(ip[2:4], "big")]
            port, = struct.unpack("!H", payload[:2])
            seq, ack = struct.unpack("!II", payload[4:12])
            window, = struct.unpack("!H", payload[14:16])
            data = payload[(payload[12] >> 4) * 4:]
            if data.startswith(b"GET /large "):
                self.large[port] = {"base": ack, "sent": 0, "ack": seq + len(data)}
            state = self.large.get(port)
            if state and not payload[13] & 2:
                if payload[13] & 1:
                    self.seen.append("large-fin")
                    self.tcp(port, ack, seq + 1, 0x10)
                    del self.large[port]
                    return
                done = ack - state["base"]
                while state["sent"] < len(self.LARGE):
                    piece = self.LARGE[state["sent"]:state["sent"] + self.SEGMENT]
                    if state["sent"] - done + len(piece) > window:
                        return
                    last = state["sent"] + len(piece) == len(self.LARGE)
                    self.tcp(port, state["base"] + state["sent"], state["ack"], 0x19 if last else 0x18, piece)
                    state["sent"] += len(piece)
                return
        super().handle(frame)


class Guest:
    BAD = r"\[hydrogen\] PANIC|\[hydrogen\] EXCEPTION|boot failed"

    def __init__(self, iso, out, extra=(), nic="virtio-net", size="1280x800", memory="512M",
                 usb="qemu-xhci"):
        self.out = Path(out)
        self.out.mkdir(exist_ok=True, parents=True)
        self.serial = tempfile.NamedTemporaryFile(prefix="hydrogen-guest-")
        self.log = Path(self.serial.name)
        w, h = size.split("x")
        accel, cpu = ("kvm", "host") if os.access("/dev/kvm", os.R_OK | os.W_OK) else ("tcg", "max")
        cmd = ["timeout", "900", "qemu-system-x86_64", "-accel", accel, "-cpu", cpu, "-M", "q35", "-m", memory,
               "-no-reboot", "-display", "none", "-qmp", "stdio", "-serial", "file:" + self.serial.name,
               "-d", "cpu_reset,guest_errors", "-D", str(self.out / "qemu.log"), "-bios", "/usr/share/ovmf/OVMF.fd",
               "-cdrom", str(iso), "-vga", "none", "-device", f"VGA,xres={w},yres={h}",
               "-device", usb + ",id=x1", "-device", "usb-kbd,bus=x1.0,id=kbd", "-device", "usb-mouse,bus=x1.0"]
        self.peer = None
        fds = ()
        if nic:
            host, guest = socket.socketpair()
            guest.setblocking(False)  # QEMU must not block its event loop on a guest socket read
            self.peer = Peer(host)
            driver = "virtio-net-pci,disable-legacy=on" if nic == "virtio-net" else nic
            cmd += ["-netdev", f"socket,id=n,fd={guest.fileno()}", "-device", driver + ",netdev=n,romfile="]
            fds = (guest.fileno(),)
        else:
            cmd += ["-nic", "none"]
        self.p = subprocess.Popen(cmd + list(extra), stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, pass_fds=fds)
        if nic:
            guest.close()
            self.host = host
            threading.Thread(target=self.peer.loop, daemon=True).start()
        assert "QMP" in json.loads(self.p.stdout.readline())
        self.qmp("qmp_capabilities")

    def __enter__(self):
        return self

    def __exit__(self, kind, *_):
        try:
            if self.p.poll() is None:
                if kind:
                    self.shot("failed")
                self.qmp("quit")
        except (EOFError, BrokenPipeError):
            pass
        finally:
            self.p.wait(timeout=10)
            shutil.copyfile(self.log, self.out / "serial.log")
            self.serial.close()
            if self.peer:
                self.host.close()

    def qmp(self, op, **args):
        print(json.dumps({"execute": op, "arguments": args}), file=self.p.stdin, flush=True)
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise EOFError("QEMU closed its monitor")
            reply = json.loads(line)
            if "event" not in reply:
                if "error" in reply:
                    raise RuntimeError(reply)
                return reply["return"]

    def monitor(self, line):
        return self.qmp("human-monitor-command", **{"command-line": line})

    def mark(self):
        return self.log.stat().st_size

    def since(self, offset):
        return self.log.read_bytes()[offset:].decode(errors="replace").replace("\r", "")

    def wait(self, pattern, offset=0, seconds=15):
        end = time.monotonic() + seconds
        while True:
            data = self.since(offset)
            found = re.search(pattern, data)
            if found:
                return found
            bad = re.search(self.BAD, data)
            if bad or self.p.poll() is not None or time.monotonic() > end or (self.peer and self.peer.error):
                why = "the kernel stopped" if bad else "no answer"
                raise AssertionError(f"{why}, waiting for {pattern!r}:\n{data[-2500:]}")
            time.sleep(0.03)

    def key(self, code, hold=25, pause=0.075):
        # QEMU plays a key as "down, hold, up, hold" and queues later keys behind it. Type slower
        # than that, or a mouse click overtakes the end of the text.
        assert pause * 1000 >= 2 * hold
        self.monitor(f"sendkey {code} {hold}")
        time.sleep(pause)

    def press(self, code, down):
        """One key down or up, at once, for holding keys and measuring (`key` is for typing)."""
        self.qmp("input-send-event", events=[{"type": "key", "data": {
            "key": {"type": "qcode", "data": code}, "down": down}}])

    def type(self, text):
        for c in text:
            self.key(key_for(c))

    def shot(self, name):
        self.qmp("screendump", filename=str(self.out / f"{name}.png"), format="png")

    def shell(self, seconds=60):
        """Wait for the first prompt."""
        self.wait(r"\[shell \d+ screen\] /> ", seconds=seconds)

    def run(self, line, seconds=20):
        """Type a command; what appeared on the screen until the next prompt."""
        at = self.mark()
        self.type(line + "\n")
        self.wait(r"\[shell \d+\] shell: command ", at, seconds)
        self.wait(r"\[shell \d+ screen\] /[^\n]*> ", at, seconds)
        text = self.since(at)
        text = text[text.index("shell: command "):].split("\n", 1)[1]
        return "\n".join(m.group(1) for m in re.finditer(r"^\[\S+ \d+ screen\] (.*)$", text, re.M)
                         if not re.fullmatch(r"/[^ ]*> ", m.group(1)))
