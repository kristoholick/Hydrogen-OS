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
sha256sum build/fat/{mbr,loop,sata-bad}.img > build/fat/ahci.sha256
export OVMF_PFLASH=1 TIMEOUT=100 MONITOR_DELAY=0.11
# QEMU ide-hd requires writable media. Isolate it with disposable overlays.
export QEMU_EXTRA="-device qemu-xhci,id=x1 -device usb-kbd,bus=x1.0
 -drive file=build/fat/mbr.img,if=none,id=s0,format=raw,snapshot=on -device ide-hd,bus=ide.0,drive=s0
 -drive file=build/fat/loop.img,if=none,id=s1,format=raw,snapshot=on -device ide-hd,bus=ide.1,drive=s1
 -drive file=build/fat/sata-bad.img,if=none,id=s3,format=raw,snapshot=on -device ide-hd,bus=ide.3,drive=s3"
MONITOR=$(python3 tools/sendkeys.py '/disk0/probe fat<ret>echo ready<ret>')
export MONITOR
bash tools/test-boot.sh build/hardware-shell.iso build/test-ahci \
  "FAT32 sata0 Mbr at 2048 mounted read-only on /disk0" \
  "FAT32 sata1 at 2048 refused: invalid or repeated FAT cluster" \
  "partitions sata2 refused: invalid GPT header" \
  "FAT32 probe passed on /disk0" "screen] ready"
sha256sum -c build/fat/ahci.sha256
