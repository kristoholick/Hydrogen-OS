"""Run the real desktop under QEMU with a USB keyboard and mouse. WSL only."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

size = sys.argv[1]
if size not in {"1600x1000", "1920x1080", "1280x800"}:
    raise ValueError(size)
w, h = size.split("x")
out = Path("build/visual") / ("qemu" if size == "1600x1000" else "qemu-" + size)
pc = "--pc" in sys.argv
installed = "--installed" in sys.argv
if pc or installed:
    out = Path("build/test-pc" if pc else "build/test-installed")
out.mkdir(exist_ok=True, parents=True)
# A failed boot must never be mistaken for a fresh comparison.
for name in ("theatre", "aether", "keep", "files-theatre", "files-aether", "files-keep", "wheel"):
    (out / (name + ".png")).unlink(missing_ok=True)
(out / "passed.txt").unlink(missing_ok=True)
shipping = "--iso" in sys.argv or "--usb" in sys.argv or pc or installed
iso = Path("build/hydrogen.iso" if shipping else f"build/desktop-{size}.iso")
if pc:
    iso = Path("build/pc/hydrogen-no-disks.iso")
if installed:
    iso = Path("build/hydrogen-installed.img")
assert iso.is_file()
accel, cpu = ("kvm", "host") if os.access("/dev/kvm", os.R_OK | os.W_OK) else ("tcg", "max")
serial = tempfile.NamedTemporaryFile(prefix="hydrogen-display-")
cmd = [
    "timeout", "180", "qemu-system-x86_64", "-accel", accel, "-cpu", cpu,
    "-M", "q35", "-m", "512M", "-no-reboot", "-display", "none", "-qmp", "stdio",
    "-serial", "file:" + serial.name, "-d", "cpu_reset,guest_errors", "-D", str(out/"qemu.log"),
    "-bios", "/usr/share/ovmf/OVMF.fd",
    "-netdev", "user,id=n,restrict=on", "-device", "virtio-net-pci,disable-legacy=on,netdev=n,romfile=",
    "-cdrom", str(iso), "-vga", "none", "-device", f"VGA,xres={w},yres={h}",
    "-device", "qemu-xhci,id=x1", "-device", "usb-kbd,bus=x1.0", "-device", "usb-mouse,bus=x1.0",
]
if pc:
    # Same core topology as the target. Attach a visible decoy disk and
    # check that the no-disks kernel never binds it or mounts anything.
    assert size == "1920x1080"
    # Exercise the shared Realtek descriptor path and the stereo output in
    # the same guest. This is an emulation, not a physical RTL8168/ALC892.
    nic = cmd.index("virtio-net-pci,disable-legacy=on,netdev=n,romfile=")
    cmd[nic] = "rtl8139,netdev=n,romfile="
    cmd.extend(["-audiodev", f"wav,id=snd,path={out/'tone.wav'},out.frequency=48000",
                "-device", "ich9-intel-hda", "-device", "hda-output,audiodev=snd"])
    guard = tempfile.NamedTemporaryFile(dir=out, suffix=".img")
    guard.truncate(8 * 1024 * 1024)
    guard.flush()
    if cpu == "host" and "AuthenticAMD" in Path("/proc/cpuinfo").read_text():
        cmd[cmd.index("-cpu")+1] = "host,topoext=on"
    i = cmd.index("-cdrom")
    cmd[i:i+2] = ["-smp", "12,sockets=1,cores=6,threads=2",
                  "-device", "qemu-xhci,id=stickbus",
                  "-drive", f"if=none,id=stick,readonly=on,format=raw,file={iso}",
                  "-device", "usb-storage,bus=stickbus.0,drive=stick,bootindex=1",
                  "-drive", f"if=none,id=guard,readonly=on,format=raw,file={guard.name}",
                  "-device", "nvme,drive=guard,serial=guard"]
elif installed:
    i = cmd.index("-cdrom")
    cmd[i:i+2] = ["-drive", f"if=none,id=os,readonly=on,format=raw,file={iso}",
                  "-device", "virtio-blk-pci,drive=os,disable-legacy=on,bootindex=1"]
elif "--usb" in sys.argv:
    # A read-only file attached to a second, emulated controller. Use the
    # firmware's default display mode, with no custom EDID or CD drive.
    assert size == "1280x800"
    i = cmd.index("-cdrom")
    cmd[i:i+6] = ["-device", "qemu-xhci,id=stickbus",
                  "-drive", f"if=none,id=stick,readonly=on,format=raw,file={iso}",
                  "-device", "usb-storage,bus=stickbus.0,drive=stick"]
start = time.monotonic()
p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
log = Path(serial.name)


def qmp(op, **args):
    print(json.dumps({"execute": op, "arguments": args}), file=p.stdin, flush=True)
    while True:
        reply = json.loads(p.stdout.readline())
        if "event" not in reply:
            if "error" in reply:
                raise RuntimeError(reply)
            return reply["return"]


def wait(pattern, offset=0, seconds=8):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        data = log.read_bytes()[offset:].decode(errors="replace")
        if re.search(r"PANIC|desktop failed|panic:|boot failed|killed|desktop ended.*Killed", data):
            break
        match = re.search(pattern, data)
        if match:
            print(match.group(), flush=True)
            return
        if p.poll() is not None:
            break
        time.sleep(0.05)
    raise RuntimeError(f"waiting for {pattern}\n{data[-950:]}")


def shot(name):
    path = out/(name + ".png")
    qmp("screendump", filename=str(path), format="png")
    print("captured", path, flush=True)


def key(code, expect, duration=70):
    at = log.stat().st_size
    qmp("human-monitor-command", **{"command-line": f"sendkey {code} {duration}"})
    wait(expect, at)
    time.sleep(0.12)


def mouse(button, down, expect):
    at = log.stat().st_size
    qmp("input-send-event", events=[{"type": "btn", "data": {"button": button, "down": down}}])
    wait(expect, at)


def hold(code, down, expect):
    # HMP sendkey releases previously held keys when the next command arrives.
    # QMP lets us hold Tab through the arrow press and Escape.
    at = log.stat().st_size
    qmp("input-send-event", events=[{"type": "key", "data": {
        "key": {"type": "qcode", "data": code}, "down": down}}])
    wait(expect, at)


try:
    assert "QMP" in json.loads(p.stdout.readline())
    qmp("qmp_capabilities")
    wait("desktop ready realm=1", seconds=85)
    print("UEFI to Aether, seconds", round(time.monotonic() - start, 2))
    wait("framebuffer: " + size)
    if pc:
        wait("12 CPUs")
        wait("net: rtl8139 at")
        wait("48000 Hz stereo")
        wait("disks: left alone")
        wait("NVMe disk: no driver")
        wait("SATA disk controller: no driver")
        wait("overview: disks not looked for")
        assert not re.search(rb"FAT32 |disk nvme|disk virtio|AHCI sata",log.read_bytes())
    if installed:
        wait("FAT32 virtio0 Gpt at 2048 mounted read-only on /disk0")
    shot("aether")
    key("q", "shown realm=0")
    shot("theatre")
    key("e", "shown realm=1")
    shot("returned")
    key("e", "shown realm=2")
    shot("keep")
    hold("tab", True, r"wheel=Some\(0\)")
    shot("wheel")
    hold("tab", False, "rite invoked=0")
    wait("app=0 realm=2 path=/ rows=")
    shot("files-keep")
    key("q", "shown realm=1")
    shot("files-aether")
    key("q", "shown realm=0")
    shot("files-theatre")
    key("ret", "app=0 realm=0 path=/boot ")
    key("down", "selected=1")
    key("down", "selected=2")
    key("e", "app=0 realm=1 path=/boot rows=4 selected=2")
    key("q", "app=0 realm=0 path=/boot rows=4 selected=2")
    key("ret", "app=0 realm=0 path=/boot/hello.txt ")
    shot("file-preview")
    key("backspace", "app=0 realm=0 path=/boot ")
    key("esc", "shown realm=0")
    key("right", "shown realm=0 card=1")
    shot("chronicle")
    key("ret", "app=1 realm=0")
    for letter in "te":
        key(letter, "app=1 realm=0")
    key("pgdn", "app=1 realm=1")
    key("pgdn", "app=1 realm=2")
    key("pgup", "app=1 realm=1")
    key("pgup", "app=1 realm=0")
    for letter in "st":
        key(letter, "app=1 realm=0")
    key("ret", "app=1 realm=0")
    shot("note")
    key("esc", "shown realm=0")
    key("left", "shown realm=0 card=0")
    if size == "1600x1000":
        # Exercise every background and focus patch, including wraparound.
        for i in range(1, 11):
            key("right", f"shown realm=0 card={i % 10} ")
        shot("theatre-returned")
        assert (out/"theatre-returned.png").read_bytes() == (out/"theatre.png").read_bytes()
    key("e", "shown realm=1")
    key("right", "shown realm=1 card=0 album=1")
    if size == "1600x1000":
        for i in range(2, 10):
            key("right", f"shown realm=1 card=0 album={i % 8} ")
        key("spc", "shown realm=1")
        shot("playing")
        key("spc", "shown realm=1")
    key("e", "shown realm=2")
    key("right", "item=1")
    if size == "1600x1000":
        for i in range(2, 12):
            key("right", f"item={i} ")
            if i in (3, 4, 5, 6, 7, 8, 10):
                key("ret", f"app={i} realm=2")
                if i in (6, 10):
                    shot("monitor" if i == 6 else "uptime")
                key("esc", "shown realm=2")
        key("ret", "tab=2")
        key("esc", "tab=0")
    key("c", "tab=1")
    shot("map")
    key("c", "tab=2")
    shot("codex")
    key("esc", "tab=0")
    # Real USB reports. A right-button hold opens the wheel, releasing
    # invokes the selection. A left click in the ledger opens /boot.
    mouse("right", True, r"wheel=Some\(0\)")
    mouse("right", False, "app=0 realm=2 path=/ ")
    ledger = next(line for line in (Path("build/visual")/size/"hits.txt").read_text().splitlines()
                  if line.startswith("ledger "))
    _, _, x, y, _, _ = ledger.split()
    dx, dy = int(x)+50-int(w)//2, int(y)+20-int(h)//2
    qmp("human-monitor-command", **{"command-line": f"mouse_move {dx} {dy}"})
    time.sleep(0.7)
    mouse("left", True, "app=0 realm=2 path=/boot ")
    mouse("left", False, "app=0 realm=2 path=/boot ")
    shot("mouse")
    key("esc", "shown realm=2")
    hold("tab", True, r"wheel=Some\(0\)")
    key("right", r"wheel=Some\(1\)")
    key("esc", "wheel=None")
    hold("tab", False, "wheel=None")
    # The pointer is still over the ledger. Releasing the right button
    # without moving it must confirm the visible selection.
    mouse("right", True, r"wheel=Some\(0\)")
    mouse("right", False, "app=0 realm=2 path=/ ")
    key("esc", "shown realm=2")
    for steps, app in ((4, 13), (5, 14)):
        hold("tab", True, r"wheel=Some\(0\)")
        for i in range(1, steps + 1):
            key("right", rf"wheel=Some\({i}\)")
        hold("tab", False, f"app={app} realm=2")
        key("esc", "shown realm=2")
    key("f12", r"desktop ended.*Exited\(0\)")
    wait(r"\[shell \d+ screen\] /> ")
    at = log.stat().st_size
    for c in "cat /tmp/note.txt\n":
        code = {" ": "spc", "/": "slash", ".": "dot", "\n": "ret"}.get(c, c)
        qmp("human-monitor-command", **{"command-line": f"sendkey {code} 60"})
        time.sleep(0.13)
    wait(r"\[shell \d+ screen\] test", at)
    shot("shell")
    if shipping:
        at = log.stat().st_size
        for code in ("n", "e", "t", "ret"):
            qmp("human-monitor-command", **{"command-line": f"sendkey {code} 60"})
            time.sleep(0.13)
        wait(r"DHCP address 10\.0\.2\.15", at)
    if pc:
        wait(r"\[shell \d+ screen\] /> ", at)
        at = log.stat().st_size
        for code in ("t", "o", "n", "e", "ret"):
            qmp("human-monitor-command", **{"command-line": f"sendkey {code} 60"})
            time.sleep(0.13)
        wait("tone: played 500 Hz stereo", at)
        wait(r"\[shell \d+ screen\] /> ", at)
        shot("hardware")
    stats = re.findall(rb"frames=(\d+) elapsed_ms=(\d+) worst_copy_ms=(\d+) fps=(\d+)",log.read_bytes())
    print("frames, elapsed ms, worst copy ms, FPS", stats)
    assert len(stats) == 13
    if size == "1920x1080":
        assert all(int(row[3]) >= 60 for row in stats)
    if size == "1600x1000":
        assert (out/"returned.png").read_bytes() == (out/"aether.png").read_bytes()
finally:
    if p.poll() is None:
        qmp("quit")
    p.wait(timeout=10)
    shutil.copyfile(log,out/"serial.log")
    serial.close()
    if pc:
        guard.close()
(out / "passed.txt").write_text(size)
print("PASS", size)
