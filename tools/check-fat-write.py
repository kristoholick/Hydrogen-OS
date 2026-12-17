"""Check the saved GPT image with mtools and an independent FAT allocation audit."""
from pathlib import Path
import struct
import subprocess

out = Path("build/fat-write")
image = out / "scratch.img"
base = 2048 * 512
spec = f"{image}@@{base}"


def m(tool, *args):
    r = subprocess.run([tool, "-i", spec, *args], check=True, capture_output=True)
    if r.stderr:
        raise SystemExit(f"{tool}: {r.stderr.decode()}")
    return r.stdout


payload = bytearray((i * 13 + i // 257) & 255 for i in range(70003))
payload[510:515] = b"patch"
payload.extend(bytes(71000 - len(payload)) + b"end")
listing = m("mdir", "-b", "-s", "::/").decode().splitlines()
assert sorted(listing) == ["::/docs/", "::/docs/Saved payload.bin", "::/docs/note.txt"], listing
for name, expected in [("Saved payload.bin", payload), ("note.txt", b"saved\n")]:
    path = "::/docs/" + name
    print(m("mshowfat", path).decode().strip())
    assert m("mtype", path) == expected, path

before = (out / "before.img").read_bytes()
disk = image.read_bytes()
end = base + 70000 * 512
assert len(disk) == len(before) and disk[:base] == before[:base] and disk[end:] == before[end:]
boot = disk[base:base + 512]
reserved = int.from_bytes(boot[14:16], "little")
length = int.from_bytes(boot[36:40], "little")
assert boot[13] == 1 and boot[16] == 2
first = base + reserved * 512
second = first + length * 512
data = second + length * 512
assert disk[first:second] == disk[second:data], "FAT copies differ"
info = base + int.from_bytes(boot[48:50], "little") * 512
assert disk[base:info + 488] == before[base:info + 488]
assert disk[info + 496:first] == before[info + 496:first]
clusters = (end - data) // 512
fat = [v & 0xfffffff for (v,) in struct.iter_unpack("<I", disk[first:second])]
used = {i for i in range(2, clusters + 2) if fat[i]}
assert struct.unpack_from("<I", disk, info + 488)[0] == clusters - len(used), "FSInfo free count"
seen = set()


def follow(c, count):
    for _ in range(count):
        assert c in used and c not in seen, "invalid, shared or cyclic cluster"
        seen.add(c)
        c = fat[c]
    assert c >= 0xffffff8, "wrong chain length"


def children(c):
    offset = data + (c - 2) * 512
    for at in range(offset, offset + 512, 32):
        e = disk[at:at + 32]
        if e[0] == 0:
            break
        if e[0] in (0xe5, ord(".")) or e[11] & 8:
            continue
        start = int.from_bytes(e[20:22], "little") << 16 | int.from_bytes(e[26:28], "little")
        yield start, int.from_bytes(e[28:], "little")


root = int.from_bytes(boot[44:48], "little")
follow(root, 1)
[(docs, size)] = children(root)
assert size == 0
follow(docs, 1)
for start, size in children(docs):
    follow(start, (size + 511) // 512)
assert seen == used, "lost clusters"
print("[test] ok: mtools listing, chains and bytes, both FATs, FSInfo, GPT and complete allocation map")
