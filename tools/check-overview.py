#!/usr/bin/env python3
"""usage: tools/check-overview.py <serial.log> <monitor.log> usb=<what,...> disks=<name,...> <vendor:device>=<driver> ...

Checks the kernel's device overview (Phase 4.7) against QEMU's own device list (`info pci`):
every device appears exactly once, with the driver this test expects for its vendor:device pair
(or "no driver"), and the counts add up. Also checks the USB and disk lines, and that a USB port
freed by unplugging takes the next device."""
import re
import sys

log = open(sys.argv[1], errors="replace").read().replace("\r", "")
mon = open(sys.argv[2], errors="replace").read()
args = dict(a.split("=", 1) for a in sys.argv[3:])
usb_expected = args.pop("usb").split(",")
disks_expected = args.pop("disks").split(",")
drivers = args  # vendor:device -> driver
fail = False


def bad(text):
    global fail
    print("[test] FAIL:", text)
    fail = True


qemu = sorted(
    (f"{int(b):02x}:{int(d):02x}.{f}", vid)
    for b, d, f, vid in re.findall(
        r"Bus\s+(\d+), device\s+(\d+), function (\d+):\s+[^\n]*?PCI (?:device|bridge) ([0-9a-f]{4}:[0-9a-f]{4})", mon)
)
shown = re.findall(r"\[hydrogen\] device ([0-9a-f]{2}:[0-9a-f]{2}\.\d) ([0-9a-f]{4}:[0-9a-f]{4}) [^:\n]*: ([^\n]+)", log)
if not qemu:
    bad("no device list from QEMU")
seen = {}
for at, vid, owner in shown:
    if at in seen:
        bad(f"device {at} listed twice")
    seen[at] = (vid, owner)
driven = 0
for at, vid in qemu:
    want = drivers.get(vid, "no driver")
    got = seen.pop(at, None)
    if got is None:
        bad(f"device {at} {vid} missing from the overview")
    elif got != (vid, want):
        bad(f"device {at} {vid}: overview says {got[1]!r} for {got[0]}, expected {want!r}")
    else:
        print(f"[test]   {at} {vid}: {want}")
    driven += want != "no driver"
for at in seen:
    bad(f"device {at} in the overview but not in QEMU")
summary = f"overview: {len(qemu)} PCI devices, {driven} with a driver, {len(qemu) - driven} without"
if summary in log:
    print(f'[test] ok:   "{summary}"')
else:
    bad(f'"{summary}" not in the log')

m = re.search(r"overview: (\d+) USB devices(?:: ([^\n]*))?", log)
usb = [re.match(r"(.*) [0-9a-f]{4}:[0-9a-f]{4} \(", u).group(1) for u in (m.group(2) or "").split(", ") if u] if m else None
if m and int(m.group(1)) == len(usb) and sorted(usb) == sorted(usb_expected):
    print(f"[test] ok:   USB devices: {', '.join(usb)}")
else:
    bad(f"USB devices {usb}, expected {usb_expected}")

m = re.search(r"overview: (\d+) disks, [^:\n]*(?:: ([^\n]*))?", log)
disks = [d.split(" ")[0] for d in (m.group(2) or "").split(", ") if d] if m else None
if m and int(m.group(1)) == len(disks) and disks == disks_expected:
    print(f"[test] ok:   disks: {', '.join(disks)}")
else:
    bad(f"disks {disks}, expected {disks_expected}")

# unplugged, then plugged into the same port again: the port must take the new device
gone = re.search(r"usb: port (\d+): device removed \(1 USB devices left in service\)", log)
if gone and re.search(rf"usb: port {gone.group(1)}: keyboard [0-9a-f:]+ \([a-z ]+\), ready", log[gone.end():]):
    print(f"[test] ok:   port {gone.group(1)} took a new keyboard after the old one was unplugged")
else:
    bad("no new keyboard on the port that was freed by unplugging")

if fail:
    sys.exit(1)
print("[test] ok:   overview matches QEMU")
