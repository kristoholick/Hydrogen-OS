#!/usr/bin/env python3
"""Compare the boot files the kernel lists with the archive, read by Python's own tarfile module
(an independent tar reader). Every folder and file must be there exactly once, with the same size
and the same contents (FNV-1a checksum), and nothing else.

Usage: check-bootfiles.py <serial.log> <bootfiles.tar>
"""
import re
import sys
import tarfile


def fnv1a(data: bytes) -> int:
    h = 0xCBF29CE484222325
    for b in data:
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def main() -> int:
    log, archive = sys.argv[1], sys.argv[2]
    want = {}
    with tarfile.open(archive, format=tarfile.USTAR_FORMAT) as t:
        for m in t.getmembers():
            path = "/boot/" + m.name.rstrip("/")
            if m.isdir():
                want[path] = ("folder",)
            elif m.isfile():
                want[path] = ("file", m.size, fnv1a(t.extractfile(m).read()))
            else:
                print(f"[check] archive has an entry that is neither file nor folder: {m.name}")
                return 1
    # Folders only implied by a file inside them.
    for path in list(want):
        parts = path.split("/")
        for i in range(3, len(parts)):
            want.setdefault("/".join(parts[:i]), ("folder",))

    got, problems = {}, []
    text = open(log, encoding="utf-8", errors="replace").read()
    for line in text.splitlines():
        m = re.search(r"\[hydrogen\] boot folder (\S+)$", line)
        f = re.search(r"\[hydrogen\] boot file (\S+) (\d+) bytes fnv1a ([0-9a-f]{16})$", line)
        entry = ("folder",) if m else ("file", int(f.group(2)), int(f.group(3), 16)) if f else None
        if entry:
            path = (m or f).group(1)
            if path in got:
                problems.append(f"listed twice: {path}")
            got[path] = entry
    for path in sorted(set(want) | set(got)):
        if path not in got:
            problems.append(f"missing in the kernel's list: {path}")
        elif path not in want:
            problems.append(f"not in the archive: {path}")
        elif got[path] != want[path]:
            problems.append(f"different: {path}: kernel {got[path]}, archive {want[path]}")
    files = sum(1 for v in want.values() if v[0] == "file")
    summary = re.search(r"boot files: (\d+) files, (\d+) folders from", text)
    if not summary or int(summary.group(1)) != files or int(summary.group(2)) != len(want) - files:
        problems.append(f"summary line wrong or missing (archive: {files} files, {len(want) - files} folders)")
    for p in problems:
        print("[check] FAIL:", p)
    if problems:
        return 1
    print(f"[check] ok: {files} files and {len(want) - files} folders, names, sizes and contents match")
    return 0


if __name__ == "__main__":
    sys.exit(main())
