"""Build QEMU-only partitioned images in build/fat with independent mtools FAT32 volumes."""
from pathlib import Path
import struct
import subprocess
import sys
import uuid
import zlib

SCRATCH = sys.argv[1] == "--scratch"
OUT = Path("build/fat-write" if SCRATCH else "build/fat")
OUT.mkdir(exist_ok=True)
APP = Path(sys.argv[1])
START = 2048
LENGTH = 70000
TOTAL = START + LENGTH + 2048


def put(f, at, data):
    f.seek(at)
    f.write(data)


def partitions(f, size, gpt):
    mbr = bytearray(512)
    struct.pack_into("<B3xII", mbr, 450, 0xee if gpt else 0x0c,
                     1 if gpt else START, TOTAL - 1 if gpt else LENGTH)
    mbr[510:] = b"\x55\xaa"
    put(f, 0, mbr)
    if not gpt:
        return
    entries = bytearray(128 * 128)
    entries[:16] = uuid.UUID("ebd0a0a2-b9e5-4433-87c0-68b6b72699c7").bytes_le
    entries[16:32] = uuid.UUID(int=12).bytes_le
    struct.pack_into("<QQ", entries, 32, START, START + LENGTH - 1)
    backup = TOTAL - 1
    n = len(entries) // size
    for at, other, array in [(1, backup, 2), (backup, 1, backup - n)]:
        header = bytearray(struct.pack(
            "<8sIIIIQQQQ16sQIII", b"EFI PART", 0x10000, 92, 0, 0, at, other, 2 + n,
            backup - n - 1, uuid.UUID(int=11).bytes_le, array, 128, 128, zlib.crc32(entries)))
        struct.pack_into("<I", header, 16, zlib.crc32(header))
        put(f, at * size, header)
        put(f, array * size, entries)


def image(name, size, gpt=False):
    path = OUT / (name + ".img")
    with path.open("wb") as f:
        f.truncate(TOTAL * size)
        partitions(f, size, gpt)
        if SCRATCH:
            put(f, 0, b"HYDROGEN SCRATCH DISK")
    if name == "bad-gpt":
        with path.open("r+b") as f:
            put(f, size + 56, b"\xff")  # corrupt disk GUID without fixing the checksum
        return
    base = START * size
    spec = f"{path}@@{base}"

    def m(tool, *args):
        subprocess.run([tool, "-i", spec, *args], check=True)

    m("mformat", "-F", "-c", "1", "-T", str(LENGTH), "-H", str(START),
      "-S", "5" if size == 4096 else "2", "-v", "HYDROGEN", "::")
    with path.open("rb") as f:
        f.seek(base)
        boot = f.read(512)
    assert int.from_bytes(boot[11:13], "little") == size and boot[13] == 1
    assert int.from_bytes(boot[32:36], "little") == LENGTH
    reserved = int.from_bytes(boot[14:16], "little")
    fat_len = int.from_bytes(boot[36:40], "little")
    root = int.from_bytes(boot[44:48], "little")
    if name == "loop":
        with path.open("r+b") as f:
            for i in range(boot[16]):
                put(f, base + (reserved + i * fat_len) * size + 4 * root, struct.pack("<I", root))
        return
    message = f"Hydrogen read {name} directly from FAT32.\n".encode()
    note = OUT / "note.txt"
    note.write_bytes(message)
    m("mmd", "::/docs")
    m("mcopy", note, "::/docs/Long file name.txt")
    if SCRATCH:
        return
    if name == "io":
        # A second file that stays readable: one bad sector must not cost the whole disk.
        other = OUT / "other.txt"
        other.write_bytes(b"The rest of this disk still works.\n")
        m("mcopy", other, "::/other.txt")
        # Inject a device error on the file data only, after the directory has mounted.
        data = START + reserved + boot[16] * fat_len
        with path.open("rb") as f:
            f.seek(data * size)
            offset = f.read(size * 64).index(message)
        assert offset % size == 0
        (OUT / "io.conf").write_text(
            f'[inject-error]\nevent = "read_aio"\nerrno = "5"\nsector = "{data + offset // size}"\n')
        return
    pattern = OUT / "pattern.bin"
    pattern.write_bytes(bytes((i * 17 + i // 509) & 255 for i in range(70003)))
    m("mcopy", pattern, "::/data.bin")
    m("mcopy", APP, "::/probe")
    m("mdir", "-b", "-s", "::/")
    for src, expected in [("docs/Long file name.txt", note), ("data.bin", pattern), ("probe", APP)]:
        got = subprocess.check_output(["mtype", "-i", spec, "::/" + src])
        if got != expected.read_bytes():
            raise SystemExit(f"mtools read-back mismatch on {name}: {src}")


if SCRATCH:
    import shutil
    image("scratch", 512, True)
    for name in ["before", "plain", "readonly", "nvme"]:
        shutil.copyfile(OUT / "scratch.img", OUT / (name + ".img"))
    with (OUT / "plain.img").open("r+b") as f:
        put(f, 0, bytes(21))
else:
    image("mbr", 512)
    image("gpt", 4096, True)
    image("loop", 512)
    image("bad-gpt", 512, True)
    image("io", 512)
