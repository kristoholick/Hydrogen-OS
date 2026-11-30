#!/usr/bin/env python3
"""usage: tools/check-mouse.py <serial.log> <screen width> <screen height> <QEMU monitor commands>

Works out where the pointer must be at every click and at the end, which button changes must be
seen and the wheel, from the same mouse_move / mouse_button commands QEMU was given, and compares
with what the kernel logged."""
import re
import sys

log = open(sys.argv[1], errors="replace").read()
w, h = int(sys.argv[2]), int(sys.argv[3])
x, y, held, wheel = w // 2, h // 2, 0, 0
expected = []  # ("button", text, (x, y)) in order
for cmd in [c.split() for c in sys.argv[4].split(";") if c.strip()]:
    if cmd[0] == "mouse_move":
        x = min(max(x + int(cmd[1]), 0), w - 1)
        y = min(max(y + int(cmd[2]), 0), h - 1)
        if len(cmd) > 3 and int(cmd[3]) != 0:
            # QEMU's monitor turns any wheel value into one step in that direction
            wheel += 1 if int(cmd[3]) > 0 else -1
    elif cmd[0] == "mouse_button":
        new = int(cmd[1])
        for bit, number in ((1, 1), (2, 2), (4, 3)):
            if (held ^ new) & bit:
                expected.append((f"{number} {'down' if new & bit else 'up'}", (x, y)))
        held = new

seen, pos, seen_wheel = [], None, 0
for kind, a, b in re.findall(r"\[hydrogen\] mouse: (at|button|wheel) \(?(-?\d+)(?:, | )?(\d+|down|up)?", log):
    if kind == "at":
        pos = (int(a), int(b))
    elif kind == "button":
        seen.append((f"{a} {b}", pos or (w // 2, h // 2)))
    else:
        seen_wheel += int(a)
print(f"[test] clicks at {seen}; ended at {pos}; wheel {seen_wheel}")
if seen == expected and pos == (x, y) and seen_wheel == wheel:
    print("[test] ok:   pointer position at every click and at the end, buttons and wheel are exactly what QEMU sent")
else:
    print(f"[test] FAIL: expected clicks at {expected}, end at {(x, y)}, wheel {wheel}")
    sys.exit(1)
