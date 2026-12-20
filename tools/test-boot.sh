#!/usr/bin/env bash
# Headless boot test.
# Boots an ISO in QEMU with no window, waits until the kernel reports it is done (or panics,
# or the time limit hits), takes a screenshot, stops QEMU and checks the serial log.
# Safety: OVMF uses memory or a disposable copy of the virtual firmware variables.
#
# usage: tools/test-boot.sh <iso> <out-dir> <expected text> [more expected text ...]
# Require a successful boot and shell prompt, or a deliberate panic (EXPECT_PANIC=1).
set -uo pipefail

ISO=$1
OUT=$2
shift 2
EXPECTS=("$@")
LIMIT=${TIMEOUT:-40}
# Optional: MACHINE = QEMU machine type (default q35).
# Optional: QEMU_EXTRA = more QEMU arguments (devices), MONITOR = QEMU monitor commands to run
# once the kernel is done, separated by ";" (their output goes to $OUT/monitor.log); MONITOR_DELAY
# = seconds after each (default 0.3).

# Optional: AS_USB_STICK=1 = no CD drive: the ISO is copied byte for byte (as Rufus' DD mode
# writes it) into $OUT/usb-stick.img, which QEMU gets as a USB stick on an xHCI controller.

ACCEL="-accel tcg -cpu max"
[ "${QEMU_ACCEL:-auto}" != tcg ] && [ -r /dev/kvm ] && [ -w /dev/kvm ] && ACCEL="-accel kvm -cpu host"

# Clear only generated files, and only inside this checkout's build directory.
dest=$(realpath -m -- "$OUT") || exit 1
if [[ "$dest" != "$PWD"/build/* ]]; then
  echo "[test] refusing output outside build/: $OUT" >&2
  exit 1
fi
mkdir -p -- "$OUT" || exit 1
rm -f -- "$OUT"/{serial.log,monitor.log,qemu.log,frame.png,frame.ppm,ovmf-vars.fd,usb-stick.img} || exit 1
MEDIA=(-cdrom "$ISO")
FIRMWARE=(-bios /usr/share/ovmf/OVMF.fd)
# With several FAT volumes the combined OVMF image can hang during device
# enumeration. Keep the split firmware and private variable store for these tests.
if [ "${OVMF_PFLASH:-0}" = 1 ]; then
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "$OUT/ovmf-vars.fd" || exit 1
  FIRMWARE=(-drive if=pflash,unit=0,format=raw,file=/usr/share/OVMF/OVMF_CODE_4M.fd,readonly=on
            -drive if=pflash,unit=1,format=raw,file="$OUT/ovmf-vars.fd")
fi
if [ "${AS_USB_STICK:-0}" = 1 ]; then
  cp "$ISO" "$OUT/usb-stick.img" || exit 1
  MEDIA=(-device qemu-xhci,id=stickbus -drive if=none,id=stick,format=raw,file="$OUT/usb-stick.img"
         -device usb-storage,bus=stickbus.0,drive=stick)
fi
# The log goes to /tmp and is copied afterwards: writing it to /mnt/c byte by byte is slow (0.4 to
# 1.5 ms per byte, depending on what else Windows is doing) and made results depend on that.
LOG=$(mktemp /tmp/hydrogen-serial-XXXXXX.log)
SOCK=$(mktemp -u /tmp/hydrogen-qemu-XXXXXX.sock)   # unix sockets cannot live on /mnt/c

echo "[test] booting $ISO ($ACCEL), limit ${LIMIT}s"
timeout $((LIMIT + 10)) qemu-system-x86_64 $ACCEL -M ${MACHINE:-q35} -m 512M -no-reboot \
  "${FIRMWARE[@]}" \
  "${MEDIA[@]}" \
  -serial file:"$LOG" \
  -display none \
  -monitor unix:"$SOCK",server,nowait \
  -d cpu_reset,guest_errors -D "$OUT/qemu.log" ${QEMU_EXTRA:-} &
QPID=$!

# A boot message alone does not mean the shell is accepting input.
status="timeout"
for ((i = 0; i < LIMIT * 10; i++)); do
  if grep -aqF '[hydrogen] PANIC at ' "$LOG"; then status="panic"; break; fi
  if grep -aqF '[hydrogen] phase 5 boot complete' "$LOG" &&
     grep -aqE '^\[shell [0-9]+ screen\] /> ' "$LOG"; then status="shell-ready"; break; fi
  if grep -aqE '^\[hydrogen\] (boot failed|shell: (cannot start|.* is missing))' "$LOG"; then status="boot-failed"; break; fi
  if ! kill -0 $QPID 2>/dev/null; then status="qemu-exited"; break; fi
  sleep 0.1
done
sleep 0.5   # let the last pixels land

if kill -0 $QPID 2>/dev/null; then
  : > "$OUT/monitor.log"
  if [ "$status" = shell-ready ]; then
    IFS=';' read -ra commands <<< "${MONITOR:-}"
    for c in "${commands[@]}"; do
      (echo "$c"; sleep "${MONITOR_DELAY:-0.3}") | socat - UNIX-CONNECT:"$SOCK" >> "$OUT/monitor.log" 2>&1 ||
        { status="monitor-failed"; break; }
    done
  fi
  sleep 1 # let the kernel log what the commands caused
  echo "screendump $OUT/frame.ppm" | socat - UNIX-CONNECT:"$SOCK" >/dev/null 2>&1
  sleep 1
  echo "quit" | socat - UNIX-CONNECT:"$SOCK" >/dev/null 2>&1
fi
wait $QPID 2>/dev/null || status="qemu-failed"
rm -f "$SOCK"
[ "$LOG" = "$OUT/serial.log" ] || { cp "$LOG" "$OUT/serial.log"; rm -f "$LOG"; }

[ -f "$OUT/frame.ppm" ] && python3 "$(dirname "$0")/ppm2png.py" "$OUT/frame.ppm" "$OUT/frame.png" && rm -f "$OUT/frame.ppm"

echo "[test] stop reason: $status"
echo "----- serial.log -----"
tr -d '\r' < "$OUT/serial.log" 2>/dev/null | grep -v '^\x1b' || echo "(no serial output)"
echo "----------------------"

fail=0
# QEMU logs the CPU state at every reset. Start-up resets show the power-on state
# (EIP=0000fff0, paging off). A reset caused by our code (triple fault) would show a running
# 64-bit CPU ("RIP=...") or some other instruction pointer.
bad_resets=$(grep -E '^(RIP|EIP)=' "$OUT/qemu.log" 2>/dev/null | grep -vc '^EIP=0000fff0' || true)
if [ "${bad_resets:-0}" -gt 0 ]; then
  echo "[test] FAIL: $bad_resets CPU reset(s) after code started running (triple fault)"
  fail=1
fi
python3 "$(dirname "$0")/check-boot.py" "$OUT" "$status" "${EXPECT_PANIC:-0}" || fail=1
for e in "${EXPECTS[@]}"; do
  if grep -qF -- "$e" "$OUT/serial.log" 2>/dev/null; then
    echo "[test] ok:   \"$e\""
  else
    echo "[test] FAIL: \"$e\" not found in serial log"
    fail=1
  fi
done

if [ $fail -eq 0 ]; then
  echo "[test] PASS  (screenshot: $OUT/frame.png)"
else
  echo "[test] FAILED"
fi
exit $fail
