#!/usr/bin/env bash
# Real mtools files, independent GPT checksums, two sector sizes, two device drivers,
# a cyclic FAT, a damaged GPT and an error reported by the device during a file read.
set -euo pipefail
iso=$1
python3 tools/make-fat.py "$2"
sha256sum build/fat/*.img > build/fat/before.sha256
export OVMF_PFLASH=1
export QEMU_EXTRA="
  -drive file=build/fat/mbr.img,if=none,id=f0,format=raw,readonly=on -device virtio-blk-pci,drive=f0,disable-legacy=on
  -drive file=build/fat/loop.img,if=none,id=f1,format=raw,readonly=on -device virtio-blk-pci,drive=f1,disable-legacy=on
  -drive file=build/fat/bad-gpt.img,if=none,id=f2,format=raw,readonly=on -device virtio-blk-pci,drive=f2,disable-legacy=on
  -drive file=build/fat/gpt.img,if=none,id=f3,format=raw,readonly=on -device nvme,drive=f3,serial=fat1,logical_block_size=4096,physical_block_size=4096
  -drive if=none,id=f4,readonly=on,format=raw,file.driver=blkdebug,file.config=build/fat/io.conf,file.image.filename=build/fat/io.img
  -device nvme,drive=f4,serial=fat2"
commands='ls /<ret>ls /disk0<ret>ls /disk1/docs<ret>cat "/disk0/docs/Long file name.txt"<ret>cat "/disk1/docs/Long file name.txt"<ret>'
commands+='/disk0/probe fat<ret>/disk1/probe fat<ret>cat "/disk2/docs/Long file name.txt"<ret>cat /disk2/other.txt<ret>echo still alive<ret>exit<ret>'
export MONITOR_DELAY=0.1 TIMEOUT=120
QEMU_EXTRA+=" -device qemu-xhci,id=x1 -device usb-kbd,bus=x1.0"
MONITOR=$(python3 tools/sendkeys.py "$commands")
export MONITOR
bash tools/test-boot.sh "$iso" build/test-fat \
  "FAT32 virtio0 Mbr at 2048 mounted read-only on /disk0" \
  "FAT32 nvme0 Gpt at 2048 mounted read-only on /disk1" \
  "FAT32 virtio1 at 2048 refused: invalid or repeated FAT cluster" \
  "partitions virtio2 refused: invalid GPT header" \
  "FAT32 nvme1 Mbr at 2048 mounted read-only on /disk2" \
  "screen]   disk0/" "screen]   disk1/" "screen]   docs/" "screen]   Long file name.txt" \
  "screen] Hydrogen read mbr directly from FAT32." "screen] Hydrogen read gpt directly from FAT32." \
  "[probe " "screen] FAT32 probe passed on /disk0 (70003 bytes, seek, EOF, read-only)" \
  "screen] FAT32 probe passed on /disk1 (70003 bytes, seek, EOF, read-only)" \
  "screen] cat: /disk2/docs/Long file name.txt: disk read error" "screen] The rest of this disk still works." "screen shows: still alive" \
  "shell ended (Exited(0)); starting a new one"
sha256sum -c build/fat/before.sha256
if grep -aqE 'PANIC|file-test FAILED|mounted read-only on /disk3' build/test-fat/serial.log; then
  echo "[test] FAIL: unexpected mount or failure"
  exit 1
fi
echo "[test] ok: FAT32 files, program execution, refusals, unchanged images"
