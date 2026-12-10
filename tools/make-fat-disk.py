#!/usr/bin/env python3
"""FAT32 test disks for Phase 5.7, made with mtools (an independent FAT implementation), so the
kernel's reader is checked against someone else's writer. Only writes the image file it is given.

  make-fat-disk.py tree DIR [FILE ...]
      Fill DIR with the standard test files (FILEs are copied into DIR/apps).
  make-fat-disk.py disk OUT --layout gpt|mbr|whole --size-mib N [--sector 512|4096]
                   [--label NAME] [--src DIR] [--damage loop|cut|free:PATH]
      Make a disk image: partition table (none for "whole"), one FAT32 file system made by
      mformat, DIR's contents copied in by mcopy. --damage breaks one file's cluster chain:
      loop = its middle cluster points back to its first, cut = the chain ends in the middle,
      free = its second cluster is marked free.
  make-fat-disk.py garbage OUT --size-mib N
      Random bytes (fixed seed): no table, no file system.
  make-fat-disk.py expect DIR MOUNT
      Print what the kernel must log for DIR mounted at MOUNT (folders and files, sizes, FNV-1a).
"""
import argparse
import os
import random
import shutil
import struct
import subprocess
import sys
import uuid
import zlib

ENV = dict(os.environ, MTOOLS_SKIP_CHECK="1", MTOOLS_NO_VFAT="0")
BASIC_DATA = uuid.UUID("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7").bytes_le
PART_START = 1 << 20  # partitions start at 1 MiB (aligned for any sector size)


def fnv1a(data):
    h = 0xCBF29CE484222325
    for b in data:
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def tree(d, programs):
    """The standard test files: 8.3 names in both cases, long and Unicode names, an empty file,
    a big file over many clusters, deep folders, a folder bigger than one cluster, programs."""
    if os.path.exists(d):
        shutil.rmtree(d)
    os.makedirs(d)

    def put(rel, data):
        p = os.path.join(d, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "wb") as f:
            f.write(data)

    put("notes.txt", b"Hello from a FAT32 disk.\nHydrogen read this file.\n")
    put("README.TXT", b"An old-style upper-case 8.3 name.\n")
    put("A long file name, with spaces.txt", b"Long names come from VFAT entries.\n")
    put("über-été-日本.txt", "Unicode names work too: über, été, 日本.\n".encode())
    put("empty.txt", b"")
    rng = random.Random(57)
    put("big.bin", bytes(rng.getrandbits(8) for _ in range(300 * 1024 + 123)))
    put("deep/a/b/c/leaf.txt", b"Four folders down.\n")
    for i in range(40):  # 40 long-named files: the folder needs several clusters
        put(f"many/file number {i:02}.txt", f"This is file {i}.\n".encode())
    for p in programs:
        put(os.path.join("apps", os.path.basename(p)), open(p, "rb").read())


def expect(d, mount):
    out = []
    for root, dirs, files in os.walk(d):
        rel = os.path.relpath(root, d)
        base = mount if rel == "." else f"{mount}/{rel}"
        for n in dirs:
            out.append(f"folder {base}/{n}")
        for n in files:
            data = open(os.path.join(root, n), "rb").read()
            out.append(f"file {base}/{n} {len(data)} bytes fnv1a {fnv1a(data):016x}")
    print("\n".join(sorted(out)))


def gpt(img, sector, sectors, first, last):
    """Protective MBR, primary and backup GPT with one basic-data partition."""
    count, esize = 128, 128
    arr_sectors = count * esize // sector
    entries = bytearray(count * esize)
    entries[0:16] = BASIC_DATA
    entries[16:32] = uuid.UUID(int=0x48594452_4F47454E_46415433_32000001).bytes_le
    struct.pack_into("<QQQ", entries, 32, first, last, 0)
    name = "Hydrogen test".encode("utf-16-le")
    entries[56:56 + len(name)] = name
    ecrc = zlib.crc32(entries)

    def header(my, alt, arr_lba):
        h = bytearray(92)
        h[0:8] = b"EFI PART"
        struct.pack_into("<IIIIQQQQ", h, 8, 0x10000, 92, 0, 0, my, alt, 2 + arr_sectors, sectors - 2 - arr_sectors)
        h[56:72] = uuid.UUID(int=0x48594452_4F47454E_4449534B_00000001).bytes_le
        struct.pack_into("<QIII", h, 72, arr_lba, count, esize, ecrc)
        struct.pack_into("<I", h, 16, zlib.crc32(h))
        return bytes(h)

    mbr = bytearray(512)
    mbr[446:462] = bytes([0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF]) + struct.pack("<II", 1, min(sectors - 1, 0xFFFFFFFF))
    mbr[510:512] = b"\x55\xAA"
    img.seek(0); img.write(mbr)
    img.seek(sector); img.write(header(1, sectors - 1, 2))
    img.seek(2 * sector); img.write(entries)
    img.seek((sectors - 1 - arr_sectors) * sector); img.write(entries)
    img.seek((sectors - 1) * sector); img.write(header(sectors - 1, 1, sectors - 1 - arr_sectors))


def mbr(img, first, count):
    m = bytearray(512)
    m[0:2] = b"\xFA\x33"  # some boot code, not a jump: must not look like a FAT boot sector
    m[446:462] = bytes([0x80, 0xFE, 0xFF, 0xFF, 0x0C, 0xFE, 0xFF, 0xFF]) + struct.pack("<II", first, count)
    m[510:512] = b"\x55\xAA"
    img.seek(0); img.write(m)


def run(*cmd):
    subprocess.run(cmd, check=True, env=ENV, stdout=subprocess.DEVNULL)


def damage(out, offset, kind, path):
    """Break one file's cluster chain in both FATs, using mshowfat to find the chain."""
    shown = subprocess.run(["mshowfat", "-i", f"{out}@@{offset}", f"::/{path}"], check=True, env=ENV,
                           capture_output=True, text=True).stdout
    clusters = []
    for part in shown.split("<", 1)[1].split(">", 1)[0].split(","):
        a, _, b = part.strip().partition("-")
        clusters += range(int(a), int(b or a) + 1)
    with open(out, "r+b") as f:
        f.seek(offset)
        boot = f.read(512)
        bps, = struct.unpack_from("<H", boot, 11)
        reserved, = struct.unpack_from("<H", boot, 14)
        fats, fat_sectors = boot[16], struct.unpack_from("<I", boot, 36)[0]
        middle = clusters[len(clusters) // 2]
        at, value = {"loop": (middle, clusters[0]), "cut": (middle, 0x0FFFFFFF), "free": (clusters[1], 0)}[kind]
        for n in range(fats):
            f.seek(offset + (reserved + n * fat_sectors) * bps + at * 4)
            f.write(struct.pack("<I", value))


def disk(a):
    size = a.size_mib << 20
    sectors = size // a.sector
    with open(a.out, "wb") as img:
        img.truncate(size)
        if a.layout == "gpt":
            first, last = PART_START // a.sector, sectors - (PART_START // a.sector) - 1
            gpt(img, a.sector, sectors, first, last)
            offset, length = PART_START, (last - first + 1) * a.sector
        elif a.layout == "mbr":
            first, count = PART_START // a.sector, sectors - 2 * (PART_START // a.sector)
            mbr(img, first, count)
            offset, length = PART_START, count * a.sector
        else:
            offset, length = 0, size
    target = f"{a.out}@@{offset}"
    run("mformat", "-i", target, "-F", "-T", str(length // 512), "-v", a.label, "::")
    if a.src:
        entries = sorted(os.listdir(a.src))
        if entries:
            run("mcopy", "-s", "-Q", "-i", target, *[os.path.join(a.src, e) for e in entries], "::/")
    for d in a.damage or []:
        kind, path = d.split(":", 1)
        damage(a.out, offset, kind, path)


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "tree":
        return tree(sys.argv[2], sys.argv[3:])
    if len(sys.argv) > 1 and sys.argv[1] == "expect":
        return expect(sys.argv[2], sys.argv[3])
    if len(sys.argv) > 1 and sys.argv[1] == "garbage":
        rng = random.Random(5)
        with open(sys.argv[2], "wb") as f:
            f.write(bytes(rng.getrandbits(8) for _ in range(int(sys.argv[4]) << 20)))
        return
    p = argparse.ArgumentParser()
    p.add_argument("cmd", choices=["disk"])
    p.add_argument("out")
    p.add_argument("--layout", choices=["gpt", "mbr", "whole"], required=True)
    p.add_argument("--size-mib", type=int, required=True)
    p.add_argument("--sector", type=int, default=512, choices=[512, 4096])
    p.add_argument("--label", default="HYDROGEN")
    p.add_argument("--src")
    p.add_argument("--damage", action="append")
    disk(p.parse_args())


if __name__ == "__main__":
    main()
