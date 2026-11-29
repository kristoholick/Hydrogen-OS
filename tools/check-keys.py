#!/usr/bin/env python3
"""usage: tools/check-keys.py <serial.log> <expected text>

The keys the kernel logged (in order) must spell exactly the expected text."""
import re
import sys

log = open(sys.argv[1], errors="replace").read()
typed = "".join(re.findall(r"\[hydrogen\] keyboard: '(.)'", log))
print(f"[test] keys typed: {typed!r}")
if typed == sys.argv[2]:
    print(f"[test] ok:   the kernel saw exactly {sys.argv[2]!r}")
else:
    print(f"[test] FAIL: expected {sys.argv[2]!r}")
    sys.exit(1)
