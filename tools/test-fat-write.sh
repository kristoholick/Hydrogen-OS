#!/usr/bin/env bash
# Only the marked, writable VirtIO image may change. Boot the ordinary kernel on
# the same drives after saving, with QEMU still allowing writes to the scratch image.
set -euo pipefail
out=build/fat-write
kernel=x86_64-unknown-none/release/hydrogen-kernel
python3 tools/make-fat.py --scratch
nm -C target/variants/disk-write/$kernel > "$out/scratch.symbols"
nm -C target/$kernel > "$out/normal.symbols"
nm -C target/variants/no-disks/$kernel > "$out/no-disks.symbols"
grep -q 'hydrogen_fs::fat::write::' "$out/scratch.symbols"
if grep -q 'hydrogen_fs::fat::write::' "$out/normal.symbols" "$out/no-disks.symbols"; then
  echo "[test] FAIL: FAT writer in a read-only kernel"
  exit 1
fi
echo "[test] ok: FAT writer symbols only present in disk-write"
sha256sum "$out"/{plain,readonly,nvme}.img > "$out/guards.sha256"
export QEMU_EXTRA="
  -drive file=$out/scratch.img,if=none,id=s0,format=raw -device virtio-blk-pci,drive=s0,disable-legacy=on
  -drive file=$out/plain.img,if=none,id=s1,format=raw -device virtio-blk-pci,drive=s1,disable-legacy=on
  -drive file=$out/readonly.img,if=none,id=s2,format=raw,readonly=on -device virtio-blk-pci,drive=s2,disable-legacy=on
  -drive file=$out/nvme.img,if=none,id=s3,format=raw -device nvme,drive=s3,serial=guard
  -device qemu-xhci,id=x1 -device usb-kbd,bus=x1.0"
export TIMEOUT=120 MONITOR_DELAY=0.1 OVMF_PFLASH=1
boot() {
  MONITOR=$(python3 tools/sendkeys.py "file-test $2<ret>ls /disk0/docs<ret>cat /disk0/docs/note.txt<ret>exit<ret>")
  export MONITOR
  bash tools/test-boot.sh "$1" "build/test-fat-write-$2" \
    "FAT32 virtio0 Gpt at 2048 mounted $3 on /disk0" \
    "FAT32 virtio1 Gpt at 2048 mounted read-only on /disk1" \
    "FAT32 virtio2 Gpt at 2048 mounted read-only on /disk2" \
    "FAT32 nvme0 Gpt at 2048 mounted read-only on /disk3" \
    "screen] FAT32 scratch $4 passed" "screen]   Saved payload.bin" "screen] saved" \
    "shell ended (Exited(0)); starting a new one"
  if grep -aqE 'PANIC|file-test FAILED' "build/test-fat-write-$2/serial.log"; then exit 1; fi
  sha256sum -c "$out/guards.sha256"
}
boot "$1" save scratch save
python3 tools/check-fat-write.py
sha256sum "$out/scratch.img" >> "$out/guards.sha256"
boot "$2" verify read-only reboot
echo "[test] ok: scratch edits survived reboot and protected disks stayed unchanged"
