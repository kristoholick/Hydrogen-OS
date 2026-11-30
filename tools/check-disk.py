#!/usr/bin/env python3
"""usage: tools/check-disk.py <serial.log> <name>=<image>:<sector size>[:<lba>+<count> that must fail] ...

Every read the kernel logged for a disk must have the fingerprint of the same sectors in the image,
every disk must have been read at the four test places, and reads outside it must be refused."""
import re
import sys


def fnv(b):
    h = 0xCBF29CE484222325
    for c in b:
        h = ((h ^ c) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


log = open(sys.argv[1], errors="replace").read()
ok = True
for spec in sys.argv[2:]:
    name, rest = spec.split("=")
    path, size, *fail = rest.split(":")
    size, image = int(size), open(path, "rb").read()
    failed = re.findall(rf"\[hydrogen\] disk {name}: sectors (\d+\+\d+): FAILED", log)
    if failed != fail:
        print(f"[test] FAIL: {name}: failed reads {failed}, expected {fail}")
        ok = False
    reads = re.findall(rf"\[hydrogen\] disk {name}: sectors (\d+)\+(\d+): ([0-9a-f]{{16}})", log)
    good = 0
    for lba, count, fp in reads:
        lba, count = int(lba), int(count)
        want = fnv(image[lba * size:(lba + count) * size])
        if int(fp, 16) == want:
            good += 1
        else:
            print(f"[test] FAIL: {name} sectors {lba}+{count}: kernel {fp}, image {want:016x}")
            ok = False
    size_line = f"disk {name}: {len(image) // size} sectors of {size} bytes"
    refused = f"disk {name}: reads outside the disk refused"
    for need in (size_line, refused):
        if need not in log:
            print(f"[test] FAIL: \"{need}\" not in the log")
            ok = False
    if len(reads) + len(fail) != 5:
        print(f"[test] FAIL: {name}: {len(reads)} good reads logged, expected {5 - len(fail)}")
        ok = False
    print(f"[test] {name}: {good} of {len(reads)} reads match the image")
print("[test] ok:   every read matches the image files" if ok else "[test] FAILED")
sys.exit(0 if ok else 1)
