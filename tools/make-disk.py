#!/usr/bin/env python3
"""usage: tools/make-disk.py <image> <bytes> <sector size>

Writes a test disk image whose every sector is recognisable: it starts with
"HYDROGEN SECTOR <number>" and is filled with bytes that depend on the number."""
import sys

path, total, size = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
out = bytearray()
for lba in range(total // size):
    head = f"HYDROGEN SECTOR {lba:08d} ".encode()
    x = (lba * 0x9E3779B97F4A7C15 + 1) & 0xFFFFFFFFFFFFFFFF
    rest = bytearray()
    while len(rest) < size - len(head):
        x ^= (x << 13) & 0xFFFFFFFFFFFFFFFF
        x ^= x >> 7
        x ^= (x << 17) & 0xFFFFFFFFFFFFFFFF
        rest += x.to_bytes(8, "little")
    out += head + rest[: size - len(head)]
open(path, "wb").write(out)
