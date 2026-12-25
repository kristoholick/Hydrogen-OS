#!/usr/bin/env bash
set -euo pipefail
python3 tools/make-fat.py "$1"
# OVMF can repair a primary GPT from the backup in the writable overlay.
# Corrupt both headers in a private fixture so the guest sees the intended fault.
python3 - <<'PY'
from pathlib import Path
raw = bytearray(Path("build/fat/bad-gpt.img").read_bytes())
raw[-512:-504] = bytes(8)
Path("build/fat/sata-bad.img").write_bytes(raw)
PY
sha256sum build/fat/{mbr,loop,sata-bad,io}.img > build/fat/ahci.sha256
export OVMF_PFLASH=1 TIMEOUT=100 MONITOR_DELAY=0.11
# QEMU ide-hd requires writable media. Isolate it with disposable overlays.
export QEMU_EXTRA="-device qemu-xhci,id=x1 -device usb-kbd,bus=x1.0
 -drive file=build/fat/mbr.img,if=none,id=s0,format=raw,snapshot=on -device ide-hd,bus=ide.0,drive=s0
 -drive file=build/fat/loop.img,if=none,id=s1,format=raw,snapshot=on -device ide-hd,bus=ide.1,drive=s1
 -drive file=build/fat/sata-bad.img,if=none,id=s3,format=raw,snapshot=on -device ide-hd,bus=ide.3,drive=s3
 -drive if=none,id=s4,format=raw,snapshot=on,file.driver=blkdebug,file.config=build/fat/io.conf,file.image.filename=build/fat/io.img
 -device ide-hd,bus=ide.4,drive=s4"
# The fourth disk has one bad sector. The error reaches the shell and the rest stays readable.
commands='/disk0/probe fat<ret>cat "/disk1/docs/Long file name.txt"<ret>cat /disk1/other.txt<ret>'
commands+='cat "/disk1/docs/Long file name.txt"<ret>cat /disk1/other.txt<ret>echo ready<ret>'
MONITOR=$(python3 tools/sendkeys.py "$commands")
export MONITOR
bash tools/test-boot.sh build/hardware-shell.iso build/test-ahci \
  "FAT32 sata0 Mbr at 2048 mounted read-only on /disk0" \
  "FAT32 sata1 at 2048 refused: invalid or repeated FAT cluster" \
  "partitions sata2 refused: invalid GPT header" \
  "FAT32 sata3 Mbr at 2048 mounted read-only on /disk1" \
  "FAT32 probe passed on /disk0" "screen] cat: /disk1/docs/Long file name.txt: disk read error" "screen] ready"
[ "$(grep -ac 'screen] The rest of this disk still works.' build/test-ahci/serial.log)" = 2 ] ||
  { echo "[test] FAIL: a bad sector took the whole SATA disk away"; exit 1; }
sha256sum -c build/fat/ahci.sha256
