#!/usr/bin/env python3
"""usage: tools/check-fat.py SERIAL_LOG MOUNT=TREE[:BROKEN,...] ...

Checks the kernel's boot-time listing of mounted FAT32 disks ("disk listing:" lines in the
serial log) against the files mtools was given: every folder and file, each file's size and
FNV-1a hash, nothing missing and nothing extra. BROKEN files (paths inside the tree whose
cluster chain was damaged on purpose) must be logged as FAILED instead. Only reads."""
import subprocess
import sys

log = open(sys.argv[1], "rb").read().decode("utf-8", "replace")
got = sorted(l.split("disk listing: ", 1)[1].rstrip("\r") for l in log.splitlines() if "disk listing: " in l)
want = []
for arg in sys.argv[2:]:
    mount, _, rest = arg.partition("=")
    tree, _, broken = rest.partition(":")
    broken = {f"file {mount}/{b}" for b in broken.split(",") if b}
    lines = subprocess.run([sys.executable, "tools/make-fat-disk.py", "expect", tree, mount], check=True,
                           capture_output=True, text=True).stdout.splitlines()
    for l in lines:
        hit = [b for b in broken if l.startswith(b + " ")]
        want.append(f"{hit[0]} FAILED" if hit else l)
    if len([l for l in lines if any(l.startswith(b + " ") for b in broken)]) != len(broken):
        sys.exit(f"[test] FAIL: check-fat.py: a broken file is not in {tree}")


def norm(l):  # a FAILED line also says why: compare only up to the word
    return l.split(" FAILED", 1)[0] + " FAILED" if " FAILED" in l else l


got_n, want = sorted(map(norm, got)), sorted(want)
missing = [l for l in want if l not in got_n]
extra = [l for l in got_n if l not in want]
for l in missing[:10]:
    print(f"[test]   missing: {l}")
for l in extra[:10]:
    print(f"[test]   extra:   {l}")
if missing or extra or len(got_n) != len(want):
    sys.exit(f"[test] FAIL: disk listing differs from what mtools wrote ({len(missing)} missing, {len(extra)} extra)")
failed = sum(1 for l in want if l.endswith(" FAILED"))
print(f"[test] ok:   disk listing matches what mtools wrote ({len(want)} entries, {failed} damaged file(s) refused)")
