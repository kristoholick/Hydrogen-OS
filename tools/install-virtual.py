"""Install Hydrogen from the verified ISO to one NEW virtual file, never a device.

No destination argument. Only the fixed filename in this checkout's build
directory is accepted. Refuse existing images, including symlinks. Populate a
temporary image and check every file before publishing it with exclusive create.
"""
import hashlib
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import uuid
import zlib

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build"
SOURCE = BUILD / "hydrogen.iso"
DEST = BUILD / "hydrogen-installed.img"
SECTORS = 256 * 1024
START = 2048
LAST = SECTORS - 2049
FILES = ("EFI/BOOT/BOOTX64.EFI", "boot/limine/limine.conf", "boot/hydrogen-kernel", "boot/bootfiles.tar")


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def partition(f):
    f.truncate(SECTORS * 512)
    mbr = bytearray(512)
    struct.pack_into("<B3xII", mbr, 450, 0xee, 1, SECTORS - 1)
    mbr[510:] = bytes.fromhex("55aa")
    f.write(mbr)
    entries = bytearray(128 * 128)
    esp = uuid.UUID("c12a7328-f81f-11d2-ba4b-00a0c93ec93b")
    struct.pack_into("<16s16sQQQ72s", entries, 0, esp.bytes_le, uuid.uuid4().bytes_le,
                     START, LAST, 0, "Hydrogen".encode("utf-16le"))
    disk = uuid.uuid4().bytes_le
    for here, other, table in [(1, SECTORS - 1, 2), (SECTORS - 1, 1, SECTORS - 33)]:
        header = bytearray(struct.pack("<8sIIIIQQQQ16sQIII", b"EFI PART", 65536, 92, 0, 0,
                                     here, other, 34, SECTORS - 34, disk, table, 128, 128, zlib.crc32(entries)))
        struct.pack_into("<I", header, 16, zlib.crc32(header))
        f.seek(here * 512)
        f.write(header)
        f.seek(table * 512)
        f.write(entries)


def verify_gpt(f):
    for at, backup, table in [(1, SECTORS - 1, 2), (SECTORS - 1, 1, SECTORS - 33)]:
        f.seek(at * 512)
        header = bytearray(f.read(92))
        crc, = struct.unpack_from("<I", header, 16)
        header[16:20] = bytes(4)
        f.seek(table * 512)
        entries = f.read(128 * 128)
        if (header[:8] != b"EFI PART" or zlib.crc32(header) != crc
                or struct.unpack_from("<QQ", header, 24) != (at, backup)
                or struct.unpack_from("<Q", header, 72)[0] != table
                or struct.unpack_from("<I", header, 88)[0] != zlib.crc32(entries)
                or struct.unpack_from("<QQ", entries, 32) != (START, LAST)):
            raise ValueError("invalid GPT read-back")


def install():
    if len(sys.argv) != 1 or BUILD.resolve() != BUILD or not BUILD.is_dir():
        raise SystemExit("Only the fixed project build directory is permitted")
    if os.path.lexists(DEST) or os.path.lexists(DEST.with_suffix(".img.sha256")):
        raise SystemExit("Refusing existing virtual disk or checksum")
    if SOURCE.is_symlink() or not SOURCE.is_file():
        raise SystemExit("Missing regular source ISO")
    expected = SOURCE.with_suffix(".iso.sha256").read_text().split()[0]
    if digest(SOURCE) != expected:
        raise SystemExit("Source ISO checksum mismatch")
    with TemporaryDirectory(dir=BUILD) as tmp:
        work = Path(tmp)
        extract = ["xorriso", "-osirrox", "on", "-indev", str(SOURCE)]
        for path in FILES:
            extract.extend(["-extract", "/" + path, str(work / Path(path).name)])
        subprocess.run(extract, check=True)
        if digest(SOURCE) != expected:
            raise SystemExit("Source ISO changed during extraction")
        image = work / "disk.img"
        with image.open("xb") as f:
            partition(f)

        def m(tool, *args):
            subprocess.run([tool, "-i", f"{image}@@{START * 512}", *args], check=True)

        # 1 KiB clusters keep the full boot archive within Hydrogen's bounded
        # 131072-cluster FAT index, with enough clusters for FAT32.
        m("mformat", "-F", "-c", "2", "-T", str(LAST - START + 1), "-H", str(START),
          "-S", "2", "-v", "HYDROGEN", "::")
        for folder in ("EFI", "EFI/BOOT", "boot", "boot/limine"):
            m("mmd", "::/" + folder)
        for path in FILES:
            source = work / Path(path).name
            restored = work / ("read-" + source.name)
            m("mcopy", source, "::/" + path)
            m("mcopy", "::/" + path, restored)
            if digest(restored) != digest(source):
                raise ValueError(f"FAT32 read-back failed for {path}")
            print("Verified", path)
        with image.open("rb") as f:
            verify_gpt(f)
        checksum = digest(image)
        with image.open("rb") as src, DEST.open("xb") as output:
            shutil.copyfileobj(src, output, length=1024 * 1024)
        if digest(DEST) != checksum:
            raise ValueError("destination checksum mismatch")
        with DEST.with_suffix(".img.sha256").open("x") as out:
            out.write(f"{checksum}  build/{DEST.name}\n")
        print("Verified 128 MiB GPT disk with FAT32 EFI system partition", DEST.name)


if __name__ == "__main__":
    install()
