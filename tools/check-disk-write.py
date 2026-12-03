#!/usr/bin/env python3
"""usage: tools/check-disk-write.py <scratch image> <copy of it before the test> <generation> <sector size>

The image must hold exactly: the generation counter in sector 1, that generation's data in sectors
8-27, and everything else byte for byte as before."""
import sys

image, before, generation, size = open(sys.argv[1], "rb").read(), open(sys.argv[2], "rb").read(), int(sys.argv[3]), int(sys.argv[4])
FIRST, COUNT, M = 8, 20, 0xFFFFFFFFFFFFFFFF


def pattern(gen):
    out = bytearray()
    for lba in range(FIRST, FIRST + COUNT):
        sector = bytearray(f"HYDROGEN WRITE {gen:08d} {lba:08d} ".encode())
        x = (((gen << 32) | lba) * 0x9E3779B97F4A7C15 & M) | 1
        while len(sector) < size:
            x ^= (x << 13) & M
            x ^= x >> 7
            x ^= (x << 17) & M
            sector += x.to_bytes(8, "little")
        out += sector[:size]
    return bytes(out)


expected = bytearray(before)
expected[size:2 * size] = f"GENERATION {generation:08d}".encode().ljust(size, b"\0")
expected[FIRST * size:(FIRST + COUNT) * size] = pattern(generation)
if image == bytes(expected):
    print(f"[test] ok:   the scratch image holds generation {generation} and is otherwise unchanged")
else:
    bad = [i // size for i in range(0, len(image), size) if image[i:i + size] != expected[i:i + size]]
    print(f"[test] FAIL: sectors differ from what was expected: {bad[:20]}")
    sys.exit(1)
