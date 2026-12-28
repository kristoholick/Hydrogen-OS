# Hydrogen build — run inside WSL Ubuntu from the repo root (or `.\tools\wsl.ps1 make <target>`).
# Everything generated goes into build/ and target/. Nothing outside the repo is written.

SHELL := /bin/bash

# The QEMU targets share disk fixtures and measure wall-clock behavior. Keep the
# suite sequential even if the caller enables parallel jobs through MAKEFLAGS.
ifneq ($(filter test-all,$(MAKECMDGOALS)),)
.NOTPARALLEL:
endif

BUILD        := build
KERNEL_ELF   := target/x86_64-unknown-none/release/hydrogen-kernel
FULL_ELF     := target/variants/full/x86_64-unknown-none/release/hydrogen-kernel
ISO          := $(BUILD)/hydrogen-shell.iso
# User programs (userspace/apps/src/bin/*.rs). They go into the boot archive (bootfiles.tar, one
# Limine module) as apps/<name>, next to everything in boot/files/.
APPS         := hello-a hello-b memory-check crash-test abuse-test memory-test file-test typing spawn-test keys stars screen-test shell
APPS_DIR     := target/userspace/x86_64-unknown-none/release
# Test variants: each is the normal kernel plus one Cargo feature, built in its own target dir.
VARIANTS     := no-disks disk-write panic-test fault-pagefault fault-stack fault-int3 fault-thread-stack fault-smap fault-smep

# --- Limine, pinned (official repo: codeberg.org/Limine/Limine) ---
LIMINE_TAG    := v11.2.1-binary
LIMINE_COMMIT := deba356b4a70ee183ec3214864f0ba2ffe510b8c
LIMINE_URL    := https://codeberg.org/Limine/Limine.git
LIMINE_DIR    := $(BUILD)/limine
LIMINE_SHA256 := 698013c27ce2102766d399451fc3520c12662e84ebecc504f09f77417a5103d1  $(LIMINE_DIR)/BOOTX64.EFI\n50cd55b04ce5373731624d61ffcd2ddce7b2fa7ca3921df984dc8910c01c2b2f  $(LIMINE_DIR)/limine-uefi-cd.bin

# --- QEMU (UEFI firmware from Ubuntu's ovmf package) ---
OVMF := /usr/share/ovmf/OVMF.fd
ACCEL     := $(shell [ -r /dev/kvm ] && [ -w /dev/kvm ] && echo "-accel kvm -cpu host" || echo "-accel tcg -cpu max")
# Hydrogen reads USB keyboards. The default QEMU PS/2 keyboard has no driver yet.
QEMU_KEYS := -device qemu-xhci,id=x1 -device usb-kbd,bus=x1.0
QEMU_BASE  = qemu-system-x86_64 $(ACCEL) -M q35 -m 512M -no-reboot $(QEMU_KEYS) -bios $(OVMF)

.PHONY: test-slow-screen test-usb-stick test-shell test-spawn test-console test-typing test-files test-ramfs test-user-memory test-roundup test-keyboard test-mouse test-disk test-no-disks test-disk-write test-selftests test-slow-serial test-clock-fallback all kernel apps iso run debug unit test test-threads test-preempt test-user test-elf test-isolation test-pci test-panic test-fault-pagefault test-fault-stack \
        test-fault-int3 test-fault-thread-stack test-fault-smap test-fault-smep fuzz test-all limine clean distclean FORCE

all: iso

.PHONY: test-fat test-fat-write
test-fat: shell-iso
	@bash tools/test-fat.sh $(ISO) $(APPS_DIR)/file-test

test-fat-write: $(BUILD)/hydrogen-disk-write.iso shell-iso $(BUILD)/hydrogen-no-disks.iso
	@bash tools/test-fat-write.sh $< $(ISO)

# ---------- Limine ----------
limine: $(LIMINE_DIR)/.verified

$(LIMINE_DIR)/.verified:
	@mkdir -p $(BUILD)
	@[ -d $(LIMINE_DIR) ] || git clone -q -c advice.detachedHead=false --depth=1 --branch=$(LIMINE_TAG) $(LIMINE_URL) $(LIMINE_DIR)
	@[ "$$(git -C $(LIMINE_DIR) rev-parse HEAD)" = "$(LIMINE_COMMIT)" ] || { echo "Limine commit mismatch — refusing to use it"; exit 1; }
	@printf "$(LIMINE_SHA256)\n" | sha256sum --quiet -c - || { echo "Limine checksum mismatch — refusing to use it"; exit 1; }
	@touch $@
	@echo "[make] Limine $(LIMINE_TAG) verified"

# ---------- kernel ----------
kernel:
	cargo build --release -p hydrogen-kernel

# ---------- user programs (their own workspace, see userspace/Cargo.toml) ----------
apps:
	cd userspace && cargo build --release --target-dir ../target/userspace

# ---------- ISO (UEFI boot only) ----------
# $(1) kernel ELF, $(2) output ISO, $(3) staging dir, $(4) primary desktop assets,
# $(5) extra native sizes for the combined ISO (fonts and executable are shared).
define make_iso
	@rm -rf $(3)
	@rm -rf $(3)-files
	@mkdir -p $(3)/boot/limine $(3)/EFI/BOOT $(3)-files/apps
	@cp $(addprefix $(APPS_DIR)/,$(APPS)) $(3)-files/apps/
	@cp -r boot/files/. $(3)-files/
	$(if $(4),@cp -r $(4)/ui $(3)-files/ && cp $(APPS_DIR)/desktop $(3)-files/ui/)
	$(if $(4),@cp -r tools/visual/licenses $(3)-files/ui/)
	$(if $(5),@set -e; for size in $(5); do \
		src=$(BUILD)/visual/$$size; dst=$(3)-files/ui/$$size; mkdir -p $$dst; \
		cp $$src/ui/hits $$dst/; \
		while read -r layer; do cp "$$src/ui/$$layer" $$dst/; done < $$src/layers.txt; \
	done)
	@# plain POSIX ustar, same bytes every time (sorted, no owners, no times)
	@tar --format=ustar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 --mode=u=rwX,go=rX \
		-C $(3)-files -cf $(3)/boot/bootfiles.tar $$(ls $(3)-files)
	@cp $(1) $(3)/boot/hydrogen-kernel
	$(if $(4),@objcopy --strip-debug $(3)/boot/hydrogen-kernel)
	@cp boot/limine.conf $(LIMINE_DIR)/limine-uefi-cd.bin $(3)/boot/limine/
	$(if $(6),@echo "    resolution: $(6)x32" >> $(3)/boot/limine/limine.conf,$(if $(5),,$(if $(4),@echo "    resolution: $(SIZE)x32" >> $(3)/boot/limine/limine.conf)))
	@cp $(LIMINE_DIR)/BOOTX64.EFI $(3)/EFI/BOOT/
	@xorriso -as mkisofs -R -r -J \
		--efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image \
		--protective-msdos-label $(3) -o $(2) 2>$(BUILD)/xorriso.log || { cat $(BUILD)/xorriso.log; exit 1; }
	@echo "[make] built $(2)"
endef

shell-iso: limine kernel apps
	$(call make_iso,$(KERNEL_ELF),$(ISO),$(BUILD)/iso_root)

.PHONY: shell-iso full-kernel test-network test-iso
full-kernel:
	cargo build --locked --release -p hydrogen-kernel --features full --target-dir target/variants/full

# Exercise the same full kernel without waiting for a manual desktop exit.
# Every shell command and program, then the desktop, typed and clicked like a person would.
# Uses the combined ISO as it is (make iso).
.PHONY: test-hands-on
test-hands-on: hardware-shell
	sha256sum -c $(BUILD)/hydrogen.iso.sha256
	python3 -u tools/test-hands-on.py

# Keys held and let go, on controllers with each kind of interrupt and with none; the delay from
# the hardware to a program; a keyboard pulled out with keys held.
.PHONY: test-input
test-input: hardware-shell
	python3 -u tools/test-input.py

# One program with the whole screen: every pixel compared at three screen sizes, the text back after
# every way to end, Ctrl+Alt+Esc, then the frame rate (one guest at a time).
.PHONY: test-screen
test-screen: hardware-shell
	python3 -u tools/test-screen.py

.PHONY: hardware-shell test-ahci
hardware-shell: APPS += net tone
hardware-shell: limine full-kernel apps
	$(call make_iso,$(FULL_ELF),$(BUILD)/hardware-shell.iso,$(BUILD)/iso_root_hw)

test-ahci: hardware-shell
	@bash tools/test-ahci.sh $(APPS_DIR)/file-test

.PHONY: pc-iso test-pc test-hda test-gamepad
test-hda: hardware-shell
	@bash tools/test-hda.sh

pc-iso: APPS += net tone
pc-iso: limine desktop-app
	cargo build --locked --release -p hydrogen-kernel --features full,no-disks --target-dir target/variants/pc
	@mkdir -p $(BUILD)/pc
	$(call make_iso,target/variants/pc/x86_64-unknown-none/release/hydrogen-kernel,$(BUILD)/pc/hydrogen-no-disks.iso.tmp,$(BUILD)/iso_root_pc,$(BUILD)/visual/1600x1000,1280x800 1920x1080,1920x1080)
	@mv -f $(BUILD)/pc/hydrogen-no-disks.iso.tmp $(BUILD)/pc/hydrogen-no-disks.iso
	@sha256sum $(BUILD)/pc/hydrogen-no-disks.iso > $(BUILD)/pc/hydrogen-no-disks.iso.sha256

test-pc:
	sha256sum -c $(BUILD)/pc/hydrogen-no-disks.iso.sha256
	python3 -u tools/visual/boot.py 1920x1080 --pc
	sha256sum -c $(BUILD)/pc/hydrogen-no-disks.iso.sha256

test-gamepad:
	sha256sum -c $(BUILD)/hydrogen.iso.sha256
	python3 -u tools/test-gamepad.py

.PHONY: install-virtual test-installed
install-virtual:
	python3 -u tools/install-virtual.py

test-installed:
	sha256sum -c $(BUILD)/hydrogen-installed.img.sha256
	python3 -u tools/visual/boot.py 1600x1000 --installed
	sha256sum -c $(BUILD)/hydrogen-installed.img.sha256

iso: APPS += net tone
iso: limine full-kernel desktop-app
	@for size in 1600x1000 1280x800 1920x1080; do test -f $(BUILD)/visual/$$size/ui/hits || { echo "Prepare $$size using tools/visual/desktop.ps1 -Size $$size -Bake"; exit 1; }; done
	$(call make_iso,$(FULL_ELF),$(BUILD)/hydrogen.iso.tmp,$(BUILD)/iso_root_full,$(BUILD)/visual/1600x1000,1280x800 1920x1080)
	@mv -f $(BUILD)/hydrogen.iso.tmp $(BUILD)/hydrogen.iso
	@sha256sum $(BUILD)/hydrogen.iso > $(BUILD)/hydrogen.iso.sha256

test-network: iso
	python3 -u tools/test-network.py $(SIZE)

# Validate the already built image without replacing it or its checksum.
test-iso: apps
	sha256sum -c $(BUILD)/hydrogen.iso.sha256
	python3 tools/make-fat.py $(APPS_DIR)/file-test
	sha256sum $(BUILD)/fat/mbr.img $(BUILD)/fat/gpt.img > $(BUILD)/fat/iso-fixtures.sha256
	python3 -u tools/test-network.py 1600x1000 --storage
	sha256sum -c $(BUILD)/fat/iso-fixtures.sha256
	python3 -u tools/visual/boot.py 1280x800 --usb
	python3 -u tools/visual/boot.py 1600x1000 --iso
	python3 -u tools/visual/boot.py 1920x1080 --iso
	@TIMEOUT=90 MONITOR='sendkey n;sendkey e;sendkey t;sendkey ret' \
		QEMU_EXTRA="-nic none -vga none -device VGA,xres=1024,yres=768 $(QEMU_KEYS)" \
		bash tools/test-boot.sh $(BUILD)/hydrogen.iso $(BUILD)/network/fallback \
		"desktop loading 1024x768" "desktop needs 1600x1000, returning to shell" \
		"desktop ended Exited(1)" "net: no adapter or DNS answer"
	sha256sum -c $(BUILD)/hydrogen.iso.sha256

# One native resolution per desktop image. Keep the shell recovery ISO independent.
SIZE ?= 1600x1000
ifneq ($(filter 1600x1000 1920x1080 1280x800,$(SIZE)),$(SIZE))
$(error Unsupported desktop SIZE)
endif
ifneq ($(words $(SIZE)),1)
$(error Expected one desktop SIZE)
endif
.PHONY: desktop desktop-app pack-ui run-desktop test-desktop test-desktop-fallback
pack-ui:
	cargo run --locked --release --manifest-path tools/visual/rust-check/Cargo.toml --target x86_64-unknown-linux-gnu --example pack -- $(SIZE)

desktop-app: apps
	cd userspace && cargo build --release -p desktop --target-dir ../target/userspace

desktop: APPS += net tone
desktop: limine full-kernel desktop-app
	@test -f $(BUILD)/visual/$(SIZE)/ui/hits || { echo "Missing assets. Run tools/visual/desktop.ps1 -Size $(SIZE) -Bake"; exit 1; }
	$(call make_iso,$(FULL_ELF),$(BUILD)/desktop-$(SIZE).iso,$(BUILD)/iso_root_$(SIZE),$(BUILD)/visual/$(SIZE))

# Route output to WSLg when available. Automated tests use an isolated WAV backend.
AUDIO_BACKEND ?= $(if $(wildcard /mnt/wslg/PulseServer),pa,none)
QEMU_AUDIO = -audiodev $(AUDIO_BACKEND),id=snd,out.frequency=48000 -device ich9-intel-hda -device hda-output,audiodev=snd
QEMU_DESKTOP = timeout 30m $(QEMU_BASE) $(QEMU_AUDIO) -netdev user,id=n0 -device virtio-net-pci,netdev=n0,disable-legacy=on,romfile= -device usb-mouse,bus=x1.0 -vga none -device VGA,xres=$(word 1,$(subst x, ,$(SIZE))),yres=$(word 2,$(subst x, ,$(SIZE)))

run-desktop: desktop
	$(QEMU_DESKTOP) -cdrom $(BUILD)/desktop-$(SIZE).iso -serial stdio

test-desktop: desktop
	python3 -u tools/visual/boot.py $(SIZE)

# Deliberately mismatch the framebuffer and the reference pack. Recovery must
# reach an interactive shell without stretching the image or crashing.
test-desktop-fallback: override SIZE := 1280x800
test-desktop-fallback: limine kernel desktop-app
	$(call make_iso,$(KERNEL_ELF),$(BUILD)/desktop-mismatch.iso,$(BUILD)/iso_root_mismatch,$(BUILD)/visual/1600x1000)
	@TIMEOUT=90 QEMU_EXTRA="-vga none -device VGA,xres=1280,yres=800 $(QEMU_KEYS)" \
		bash tools/test-boot.sh $(BUILD)/desktop-mismatch.iso $(BUILD)/test-desktop-fallback \
		"desktop loading 1280x800" "desktop needs 1600x1000, returning to shell" "desktop ended Exited(1)"

# build/hydrogen-<variant>.iso, e.g. build/hydrogen-fault-stack.iso
$(BUILD)/hydrogen-%.iso: limine apps FORCE
	cargo build --release -p hydrogen-kernel --features $* --target-dir target/variants/$*
	$(call make_iso,target/variants/$*/x86_64-unknown-none/release/hydrogen-kernel,$@,$(BUILD)/iso_root_$*)

FORCE:
.PRECIOUS: $(BUILD)/hydrogen-%.iso

# ---------- run / debug (opens a QEMU window on the Windows desktop via WSLg) ----------
.PHONY: run-iso
run: iso
run run-iso:
	sha256sum -c $(BUILD)/hydrogen.iso.sha256
	$(QEMU_DESKTOP) -cdrom $(BUILD)/hydrogen.iso -serial stdio

debug: shell-iso
	@echo "[make] QEMU paused, GDB server on :1234. In another Ubuntu shell:"
	@echo "       gdb $(KERNEL_ELF) -ex 'target remote :1234'"
	$(QEMU_BASE) -cdrom $(ISO) -serial stdio -s -S

# ---------- automated tests (headless, time-limited) ----------
unit:
	cargo test -p hydrogen-mm -p hydrogen-elf -p hydrogen-acpi -p hydrogen-pci -p hydrogen-usb -p hydrogen-storage -p hydrogen-fs --target x86_64-unknown-linux-gnu
	cargo test -p hydrogen-fs --features disk-write --target x86_64-unknown-linux-gnu write_tests

E_COMPLETE := "[hydrogen] phase 5 boot complete"
E_BOOT := "Hydrogen kernel online" "IDT loaded" "paging: own page tables active" "now on kernel stack" \
	"selftest pmm: ok" "selftest paging: ok" "selftest heap: ok" "timer ok" "selftest threads: ok" \
	"screen: write-combining on" $(E_COMPLETE)
# Also: drawing the whole screen must be fast here. KVM follows the page attribute table, so
# without write-combining it takes ~90 ms instead of ~1 ms. Checked here on the host, never in
# the kernel: a real PC's screen may legitimately be slower.
test: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test $(E_BOOT)
	@us=$$(grep -ao 'redrawing all [0-9]* rows took [0-9]* us' $(BUILD)/test/serial.log | grep -o '[0-9]* us' | grep -o '[0-9]*'); \
		[ -n "$$us" ] && [ "$$us" -lt 20000 ] && echo "[test] ok:   full screen redraw took $$us us (fast: write-combining works)" \
		|| { echo "[test] FAIL: full screen redraw took $${us:-?} us (write-combining not working?)"; exit 1; }

# Phase 3.1: two kernel threads alternate A1 B1 A2 B2 A3 B3 (the kernel checks the exact order).
E_THREADS := "sched: boot path is now thread 0" "thread A (id 2): step 1" "thread B (id 3): step 1" \
	"thread A (id 2): step 3" "thread B (id 3): step 3" "selftest threads: ok (A1 B1 A2 B2 A3 B3;"
E_STEADY := "time: steady clock from the CPU cycle counter" "selftest clock: ok (300 ms without timer interrupts" \
	"selftest screen log: ok (last line read back from the pixels)" "selftest screen scroll: ok (" "screen: write-combining on" "boot screen drawn"
test-threads: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-threads $(E_THREADS)

# Phase 3.2: the timer takes the CPU from endless loops, sleeps end on time, forced switches
# corrupt nothing, finished threads leak nothing, the idle thread runs when all others sleep.
E_PREEMPT := "sched: preemption on (10 ms time slices)" "locks mask interrupts" \
	"clock kept time while printing" "3 threads in endless loops got" \
	"results under forced switches, 0 wrong" "50 threads started and finished, no memory leaked" \
	"idle thread took" "selftest signals: ok" $(E_COMPLETE)
test-preempt: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-preempt $(E_PREEMPT)

# Phase 3.3: programs in ring 3 with private memory, talking to the kernel through system calls.
E_USER := "user mode: syscall door open; SMEP on, SMAP on" "] hello from ring 3" "exited with code 0" \
	"hello ran in ring 3, exit code 0" "registers intact across system calls" \
	"500 ms of nothing but system calls" "segment registers do not leak" "programs flooded the log" \
	"each saw only its own data" "50 programs started and finished, no memory leaked" \
	$(E_COMPLETE)
test-user: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-user $(E_USER)

# Phase 3.4: two separate program files are loaded and take turns; the loader gets memory right.
E_ELF := "boot files: 15 files, 2 folders from bootfiles.tar" "] A5" "] B5" "constants, variables and stack are fine" \
	"selftest elf: ok (hello-a and hello-b" "selftest elf: ok (memory-check" \
	"selftest elf: ok (damaged program files refused" "selftest elf: ok (no memory leaked" \
	$(E_COMPLETE)
test-elf: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-elf $(E_ELF)
	@bash tools/check-interleave.sh $(BUILD)/test-elf/serial.log

# Phase 3.5: programs that misbehave are ended; the kernel and the other programs carry on.
E_ISOLATION := "KILLED: PAGE FAULT at 0xffffffff80000000" "KILLED: DIVIDE ERROR" "KILLED: INVALID OPCODE" \
	"KILLED: GENERAL PROTECTION FAULT" "58 kinds of crash, each ended only its own program" \
	"] [hydrogen] forged kernel line??[31mred" "bad system call arguments come back as errors" \
	"crashed programs leaked no memory" $(E_COMPLETE)
test-isolation: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-isolation $(E_ISOLATION)

# Phase 5.1: programs ask for memory and give it back; limits, bad arguments, freed pages, no leaks.
E_USER_MEMORY := "] raw memory calls answer correctly" "] heap works: Vec, String, BTreeMap; big blocks went back" 	"then the kernel said no (limit for one program)" "] program memory is fine" "files and big programs are refused when memory is low" 	"selftest program memory: ok (two copies at once, each with its own heap)" 	"selftest program memory: ok (pages given back and heap code can't be used)" 	"selftest program memory: ok (5 greedy copies:" "selftest program memory: ok (all memory came back)" 	$(E_COMPLETE)
test-user-memory: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-user-memory $(E_USER_MEMORY)

# Phase 5.2: one archive with all boot files, unpacked into memory; the kernel's list must match
# what Python's own tar reader finds in it (names, sizes, contents).
E_RAMFS := "boot files: 15 files, 2 folders from bootfiles.tar" "boot file /boot/hello.txt" 	"boot folder /boot/apps" "selftest boot files: ok (" "5 kinds of damage refused" 	"selftest boot files: ok (unpacking twice refused; files are copied only when changed)" 	"selftest elf: ok (hello-a and hello-b" $(E_COMPLETE)
test-ramfs: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-ramfs $(E_RAMFS)
	@python3 tools/check-bootfiles.py $(BUILD)/test-ramfs/serial.log $(BUILD)/iso_root/boot/bootfiles.tar

# Phase 5.3: programs open, read, write and list files; every bad path, flag, handle and buffer
# is refused; a program can't use another's handles; /boot stays read-only; nothing leaks.
E_FILES := "file-test: read /boot/hello.txt (" "] file-test: bad paths, flags, handles and buffers refused; /boot can't be changed" \
	"] file-test: wrote, read back, grew and cut a file in /tmp" "] file-test: 64 open files at most; closed handles are reused" \
	"] file-test: all checks passed; ending with 3 files open" "] file-test: holding 3 handles" \
	"] file-test: none of another program's handles work here" "] file-test: all 3 handles still work after the intruder" \
	"selftest files: ok (a program read, listed and wrote files; bad paths, flags, handles and buffers refused)" \
	"selftest files: ok (no handle works in another program; the owner's kept working)" 	"] file-test: a handle to a removed file works no more, though another file took its place" 	"selftest files: ok (a handle to a removed file stops working, even when its slot is reused)" \
	"selftest files: ok (files cut to nothing give their memory back)" "selftest files: ok (programs ended with files open; nothing leaked over a second round)" $(E_COMPLETE)
test-files: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-files $(E_FILES)

# Phase 5.4: programs read typed lines and write to the screen. The self-test types into the key
# queue (Backspace, the length limit, other keys, two readers at once, no leaks); test-console
# types on QEMU's USB keyboard, with a typo fixed by Backspace, and reads the screen back.
E_TYPING := "] typing: bad buffers and lengths refused" "] typing: line 4 arrived exactly (255 characters)" 	"] typing: line 6 arrived exactly (1 characters)" 	"selftest typing: ok (7 typed lines arrived exactly; Backspace, the length limit and other keys handled; the screen shows them)" 	"selftest typing: ok (a second reader hears busy; the first still gets its line)" 	"selftest typing: ok (nothing leaked over a second round)" $(E_COMPLETE)
# Phase 5.5: programs start programs from files (with arguments) and wait for their exit codes.
E_SPAWN := "] spawn-test: exit records stay bounded and wait frees a slot" "] spawn-test: children got their arguments; exit codes and crashes came back" 	"] spawn-test: missing, broken and wrongly given programs refused" 	"] spawn-test: a program copied into /tmp runs; damaged copies are refused" 	"] spawn-test: only the parent can wait, once per child" "the next one was refused (too many); all ended" 	"selftest spawn: ok (programs started programs from /boot and /tmp, with arguments; exit codes, crashes, refusals and the limit all right)" 	"selftest spawn: ok (an orphaned grandchild ended by itself; no status or link left behind)" 	"selftest spawn: ok (nothing leaked over a second round)" $(E_COMPLETE)
test-spawn: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-spawn $(E_SPAWN)

test-typing: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-typing $(E_TYPING)
# Since 5.6 the shell runs after boot: it starts `typing`, which gets the line; then both exit.
TYPED := typing<ret>Hydrogwn<bs><bs>en 5.4!<ret>exit<ret>exit<ret>
test-console: shell-iso
	@TIMEOUT=60 QEMU_EXTRA="$(QEMU_KEYS)" MONITOR="$$(python3 tools/sendkeys.py '$(TYPED)')" \
		bash tools/test-boot.sh $(ISO) $(BUILD)/test-console \
		"keyboard 0627:0001 (high speed), ready" $(E_COMPLETE) \
		'typing: got "Hydrogen 5.4!" (13 characters)' "screen] you typed: Hydrogen 5.4!" \
		'typing: got "exit" (4 characters)' "screen shows: > Hydrogen 5.4!" "screen shows: > exit" \
		"screen shows: you typed: Hydrogen 5.4!" "screen shows: /> typing" "shell ended (Exited(0)); starting a new one"

# Phase 5.6: the shell. QEMU types commands; the shell's answers (serial copy) and what the screen
# really shows (read back from the pixels when the shell exits) must be right. `clear` must
# really empty the screen.
SHELL_TYPED := help<ret>pwd<ret>ls /boot<ret>cd /boot/about<ret>pwd<ret>cat hydrogen.txt<ret>cd ..<ret>ls<ret>cat /nope<ret>cd hello.txt<ret>echo hello "big  world"<ret>uptime<ret>ps<ret>spawn-test exit 7<ret>spawn-test crash<ret>nosuch<ret>clear<ret>echo after clear<ret>exit<ret>
test-shell: shell-iso
	@TIMEOUT=90 MONITOR_DELAY=0.1 QEMU_EXTRA="$(QEMU_KEYS)" MONITOR="$$(python3 tools/sendkeys.py '$(SHELL_TYPED)')" \
		bash tools/test-boot.sh $(ISO) $(BUILD)/test-shell \
		$(E_COMPLETE) "screen] Hydrogen shell. Type help to see the commands." "screen] Commands:" \
		"screen]   ls [folder ...]  what is in a folder" "screen] Programs: " \
		"screen]   about/" "screen]   apps/" "screen]   hello.txt                     101 bytes" \
		"screen] /boot/about" "screen] Hydrogen is an operating system written from scratch in Rust." \
		"screen] cat: /nope: not found" "screen] cd: /boot/hello.txt: not a folder" \
		"screen] hello big  world" "screen] up 0 min" "screen]     PID PARENT  NAME" "0  shell" \
		"screen] spawn-test: ended with code 7" "screen] spawn-test: stopped by the kernel (it did something not allowed)" \
		"screen] no such command or program: nosuch" "[screen cleared]" \
		"screen shows: /boot> echo after clear" "screen shows: after clear" "screen shows: /boot> exit" "screen shows: bye" \
		"shell ended (Exited(0)); starting a new one"
	@# After `clear` only 4 rows were written (echo, its answer, exit, bye): a screen that was not
	@# emptied still has the help text and more on it.
	@rows=$$(grep -ac "screen shows:" $(BUILD)/test-shell/serial.log); \
		! grep -aq "screen shows: hello big" $(BUILD)/test-shell/serial.log && [ "$$rows" -le 6 ] \
		&& echo "[test] ok:   clear emptied the screen ($$rows rows on it afterwards)" \
		|| { echo "[test] FAIL: the screen was not emptied by clear ($$rows rows on it)"; exit 1; }
	@! grep -aqF -e "screen shows: [shell" -e "exited with code" <(grep -a "screen shows:" $(BUILD)/test-shell/serial.log) \
		&& echo "[test] ok:   programs' log lines and exit lines stay off the screen" \
		|| { echo "[test] FAIL: log or exit lines on the screen"; exit 1; }
	@test "$$(grep -ac 'shell: started' $(BUILD)/test-shell/serial.log)" = 2 && echo "[test] ok:   a new shell started after exit" \
		|| { echo "[test] FAIL: the shell was not started again exactly once"; exit 1; }

# Phase 4.1: the kernel's device list must match QEMU's own, including devices behind bridges.
PCI_DEVICES := -device pcie-root-port,id=rp1,chassis=1,slot=1 -device pcie-root-port,id=rp2,chassis=2,slot=2 \
               -device qemu-xhci -device nec-usb-xhci,bus=rp1 -device virtio-rng-pci -device e1000 \
               -device pcie-pci-bridge,id=br1,bus=rp2 -device rtl8139,bus=br1,addr=3 -device intel-hda \
               -device i6300esb,bus=br1,addr=9
test-pci: shell-iso
	@QEMU_EXTRA="$(PCI_DEVICES)" MONITOR="info pci" bash tools/test-boot.sh $(ISO) $(BUILD)/test-pci \
		"pci: express configuration space" "USB 3 controller (xHCI), MSI-X" "acpi: " $(E_COMPLETE)
	@python3 tools/check-pci.py $(BUILD)/test-pci/serial.log $(BUILD)/test-pci/monitor.log
	@# The old machine reads the ISO through an emulated IDE CD drive: firmware and Limine alone take
	@# about 21 s there (1 s on q35), so the kernel needs more than the usual 40 s to finish.
	@TIMEOUT=90 MACHINE=pc QEMU_EXTRA="-device pci-bridge,id=b1,chassis_nr=1 -device rtl8139,bus=b1,addr=5 -device e1000" MONITOR="info pci" 		bash tools/test-boot.sh $(ISO) $(BUILD)/test-pci-ports "pci: no express configuration space, using ports" $(E_COMPLETE)
	@python3 tools/check-pci.py $(BUILD)/test-pci-ports/serial.log $(BUILD)/test-pci-ports/monitor.log

# The serial port of a real PC is slow. This build waits as long per byte as 38400 baud takes, which
# shows code that keeps interrupts off while printing (the timer would lose ticks).
test-slow-serial: $(BUILD)/hydrogen-slow-serial.iso
	@TIMEOUT=90 bash tools/test-boot.sh $< $(BUILD)/test-slow-serial "serial: deliberately slow" \
		"clock kept time while printing" "programs flooded the log" $(E_COMPLETE)

# A real PC's screen can be slow: on the owner's desktop (2026-12-11) each pixel was a separate
# write to the graphics card, and redrawing the screen in one go blocked the timer (the clock check
# failed). This build makes every pixel write about that slow (a full redraw ~55 ms), for code that draws with
# interrupts off for long.
test-slow-screen: $(BUILD)/hydrogen-slow-screen.iso
	@TIMEOUT=150 bash tools/test-boot.sh $< $(BUILD)/test-slow-screen "screen: write-combining on" \
		"clock kept time while printing" "selftest screen scroll: ok (" "programs flooded the log" $(E_COMPLETE)

# Phase 4.2: a CPU whose cycle counter is not steady (hidden from the kernel here) falls back to
# counting timer interrupts, and everything still works.
test-clock-fallback: shell-iso
	@QEMU_EXTRA="-cpu host,-hypervisor,-invtsc" bash tools/test-boot.sh $(ISO) $(BUILD)/test-clock-fallback \
		"WARNING: the CPU cycle counter is not steady; time counts timer interrupts" \
		"selftest clock: skipped" "timer ok" "results under forced switches, 0 wrong" $(E_COMPLETE)

# Phase 4.3: a USB keyboard. QEMU types through its monitor; the kernel must see exactly that text.
# A second, unrelated USB device is attached too, and a second controller with nothing on it.
KEYS := shift-h y d r o g e n spc 4 dot 3 shift-1 spc shift-k e y s spc minus equal slash
test-keyboard: shell-iso
	@QEMU_EXTRA="-device qemu-xhci,id=x1 -device usb-kbd,bus=x1.0 -device usb-tablet,bus=x1.0 -device nec-usb-xhci" \
		MONITOR="$$(printf 'sendkey %s;' $(KEYS))" bash tools/test-boot.sh $(ISO) $(BUILD)/test-keyboard \
		"usb: xHCI" "keyboard 0627:0001 (high speed), ready" "device 0627:0001 class" $(E_COMPLETE)
	@python3 tools/check-keys.py $(BUILD)/test-keyboard/serial.log "Hydrogen 4.3! Keys -=/"
	@# A full-speed keyboard (like most real ones) on the second controller, next to a mouse. The text
	@# is typed 6 times (more than one ring of events), then a keyboard is plugged in and out.
	@QEMU_EXTRA="-device qemu-xhci,id=x1 -device usb-mouse,bus=x1.0 -device nec-usb-xhci,id=x2 -device usb-kbd,bus=x2.0,usb_version=1" \
		MONITOR_DELAY=0.08 MONITOR="$$(for i in 1 2 3 4 5 6; do printf 'sendkey %s;' $(KEYS); done)device_add usb-kbd,bus=x1.0,id=late;device_del late" \
		bash tools/test-boot.sh $(ISO) $(BUILD)/test-keyboard-fs \
		"keyboard 0627:0001 (full speed), ready" "mouse 0627:0001 (high speed), ready" $(E_COMPLETE) \
		"port 6: keyboard 0627:0001 (high speed), ready" "port 6: device removed"
	@python3 tools/check-keys.py $(BUILD)/test-keyboard-fs/serial.log "$$(for i in 1 2 3 4 5 6; do printf 'Hydrogen 4.3! Keys -=/'; done)"

# Phase 4.4: a USB mouse. QEMU moves it (once beyond what one report can carry, once beyond the
# screen edge) and clicks; the pointer must end exactly where the moves add up to.
MOUSE := mouse_move 10 20;mouse_move -30 5;mouse_move 200 -100;mouse_button 1;mouse_button 0;mouse_button 2;mouse_button 0;\
	mouse_button 4;mouse_button 0;mouse_move 0 0 -2;mouse_move 3000 3000
test-mouse: shell-iso
	@QEMU_EXTRA="-device qemu-xhci,id=x1 -device usb-mouse,bus=x1.0 -device usb-kbd,bus=x1.0" MONITOR_DELAY=0.15 \
		MONITOR="$(MOUSE)" bash tools/test-boot.sh $(ISO) $(BUILD)/test-mouse \
		"mouse 0627:0001 (high speed), ready" "keyboard 0627:0001 (high speed), ready" $(E_COMPLETE)
	@python3 tools/check-mouse.py $(BUILD)/test-mouse/serial.log 1280 800 "$(MOUSE)"
	@QEMU_EXTRA="-device nec-usb-xhci,id=x2 -device usb-mouse,bus=x2.0,usb_version=1" MONITOR_DELAY=0.15 \
		MONITOR="$(MOUSE)" bash tools/test-boot.sh $(ISO) $(BUILD)/test-mouse-fs \
		"mouse 0627:0001 (full speed), ready" $(E_COMPLETE)
	@python3 tools/check-mouse.py $(BUILD)/test-mouse-fs/serial.log 1280 800 "$(MOUSE)"

# Phase 4.5: disks, read-only. Image files with known contents (QEMU opens them read-only too); the
# kernel's fingerprints must match the files, reads outside a disk must be refused, and the files
# must be unchanged afterwards. Two more disks have a bad sector (QEMU blkdebug): reads over it
# must be reported as failed.
DISKS := -drive file=$(BUILD)/disk-virtio.img,if=none,id=d1,format=raw,readonly=on \
	-device virtio-blk-pci,drive=d1,disable-legacy=on \
	-drive file=$(BUILD)/disk-nvme.img,if=none,id=d2,format=raw,readonly=on \
	-device nvme,drive=d2,serial=hydrogen1,logical_block_size=4096,physical_block_size=4096 \
	-drive file=$(BUILD)/disk-nvme512.img,if=none,id=d3,format=raw,readonly=on -device nvme,drive=d3,serial=hydrogen2 \
	-drive if=none,id=d4,readonly=on,format=raw,file.driver=blkdebug,file.config=tools/blkdebug.conf,file.image.filename=$(BUILD)/disk-virtio.img \
	-device virtio-blk-pci,drive=d4,disable-legacy=on \
	-drive if=none,id=d5,readonly=on,format=raw,file.driver=blkdebug,file.config=tools/blkdebug.conf,file.image.filename=$(BUILD)/disk-nvme512.img \
	-device nvme,drive=d5,serial=hydrogen3
test-disk: shell-iso
	@python3 tools/make-disk.py $(BUILD)/disk-virtio.img 1048576 512
	@python3 tools/make-disk.py $(BUILD)/disk-nvme.img 2097152 4096
	@python3 tools/make-disk.py $(BUILD)/disk-nvme512.img 1048576 512
	@sha256sum $(BUILD)/disk-*.img > $(BUILD)/disks.sha256
	@QEMU_EXTRA="$(DISKS)" bash tools/test-boot.sh $(ISO) $(BUILD)/test-disk \
		"virtio disk virtio0" "nvme0: \"QEMU NVMe Ctrl\"" "nvme1:" $(E_COMPLETE)
	@python3 tools/check-disk.py $(BUILD)/test-disk/serial.log virtio0=$(BUILD)/disk-virtio.img:512 \
		nvme0=$(BUILD)/disk-nvme.img:4096 nvme1=$(BUILD)/disk-nvme512.img:512 \
		virtio1=$(BUILD)/disk-virtio.img:512:0+512 nvme2=$(BUILD)/disk-nvme512.img:512:0+512
	@sha256sum --quiet -c $(BUILD)/disks.sha256 && echo "[test] ok:   the image files are unchanged"

# The build for the first boots on the real PC: same kernel without disk drivers. With disks attached
# it must not find (or touch) any, and the disk images must stay unchanged.
# The real-PC image (no disk drivers) started from a USB stick written the way Rufus' DD mode
# writes it, with no CD drive at all; then the shell answers a typed command.
test-usb-stick: $(BUILD)/hydrogen-no-disks.iso
	@AS_USB_STICK=1 TIMEOUT=60 QEMU_EXTRA="-device qemu-xhci,id=x1 -device usb-kbd,bus=x1.0" \
		MONITOR="$$(python3 tools/sendkeys.py 'ls /boot<ret>')" bash tools/test-boot.sh $< $(BUILD)/test-usb-stick \
		"disks: left alone (build without disk drivers)" "selftest screen scroll: ok (" $(E_COMPLETE) \
		"screen] Hydrogen shell. Type help to see the commands." "screen]   apps/"

test-no-disks: $(BUILD)/hydrogen-no-disks.iso
	@python3 tools/make-disk.py $(BUILD)/disk-virtio.img 1048576 512
	@python3 tools/make-disk.py $(BUILD)/disk-nvme.img 2097152 4096
	@python3 tools/make-disk.py $(BUILD)/disk-nvme512.img 1048576 512
	@QEMU_EXTRA="$(DISKS)" bash tools/test-boot.sh $< $(BUILD)/test-no-disks \
		"disks: left alone (build without disk drivers)" $(E_COMPLETE)
	@grep -q "disks: left alone" $(BUILD)/test-no-disks/serial.log && ! grep -aq "\] disk \|nvme0\|virtio disk" $(BUILD)/test-no-disks/serial.log \
		&& echo "[test] ok:   no disk was found or read" || { echo "[test] FAIL: a disk was touched"; exit 1; }

# Phase 4.6: writing, in the QEMU test build only, on a scratch image. Two boots on the same file: the
# second must find the first one's data, and the file must then hold exactly the second's. A second
# disk is writable for QEMU but has no scratch marker: the kernel must refuse to write to it. And the
# normal kernel must not contain the write path at all.
WRITE_DISKS = -drive file=$(BUILD)/disk-scratch.img,if=none,id=w1,format=raw -device virtio-blk-pci,drive=w1,disable-legacy=on \
	-drive file=$(BUILD)/disk-plain.img,if=none,id=w2,format=raw -device virtio-blk-pci,drive=w2,disable-legacy=on
test-disk-write: $(BUILD)/hydrogen-disk-write.iso shell-iso
	@python3 tools/make-disk.py $(BUILD)/disk-scratch.img 1048576 512 scratch
	@python3 tools/make-disk.py $(BUILD)/disk-plain.img 1048576 512
	@cp $(BUILD)/disk-scratch.img $(BUILD)/disk-scratch.before
	@sha256sum $(BUILD)/disk-plain.img > $(BUILD)/disk-plain.sha256
	@QEMU_EXTRA="$(WRITE_DISKS)" bash tools/test-boot.sh $< $(BUILD)/test-disk-write-1 \
		"disk write path compiled in" "disk virtio0: wrote generation 1, read back ok; sector 0 and outside the disk refused" \
		"disk virtio1: writing refused (not a scratch disk)" $(E_COMPLETE)
	@QEMU_EXTRA="$(WRITE_DISKS)" bash tools/test-boot.sh $< $(BUILD)/test-disk-write-2 \
		"disk virtio0: generation 1 found intact after the reboot" \
		"disk virtio0: wrote generation 2, read back ok; sector 0 and outside the disk refused" $(E_COMPLETE)
	@python3 tools/check-disk-write.py $(BUILD)/disk-scratch.img $(BUILD)/disk-scratch.before 2 512
	@sha256sum --quiet -c $(BUILD)/disk-plain.sha256 && echo "[test] ok:   the disk without marker is unchanged"
	@! grep -aq "disk write path compiled in" $(KERNEL_ELF) && grep -aq "disk write path compiled in" \
		target/variants/disk-write/x86_64-unknown-none/release/hydrogen-kernel \
		&& echo "[test] ok:   the normal kernel does not contain the write path" \
		|| { echo "[test] FAIL: write path found in the normal kernel (or not in the test build)"; exit 1; }

# Phase 4.7: one machine with everything so far. The overview must list every device QEMU has, each
# with the right driver; a disk the driver cannot use (legacy-only VirtIO) must be given back; the
# self-test tries a second driver on every owned device. Then the keyboard is unplugged and plugged
# into the same port again.
ROUNDUP = -device qemu-xhci,id=x1 -device usb-kbd,bus=x1.0,port=1,id=k1 -device usb-mouse,bus=x1.0,port=2 	-drive file=$(BUILD)/disk-virtio.img,if=none,id=r1,format=raw,readonly=on -device virtio-blk-pci,drive=r1,disable-legacy=on 	-drive file=$(BUILD)/disk-virtio.img,if=none,id=r2,format=raw,readonly=on -device virtio-blk-pci,drive=r2,disable-modern=on 	-drive file=$(BUILD)/disk-nvme512.img,if=none,id=r3,format=raw,readonly=on -device nvme,drive=r3,serial=hydrogen4 	-device e1000
test-roundup: shell-iso
	@python3 tools/make-disk.py $(BUILD)/disk-virtio.img 1048576 512
	@python3 tools/make-disk.py $(BUILD)/disk-nvme512.img 1048576 512
	@QEMU_EXTRA="$(ROUNDUP)" MONITOR_DELAY=0.5 MONITOR="info pci;device_del k1;device_add usb-kbd,bus=x1.0,port=1,id=k2" 		bash tools/test-boot.sh $(ISO) $(BUILD)/test-roundup "selftest ownership: ok (3 devices with a driver" 		"not used" "overview: 2 USB devices" "overview: 2 disks, read-only" $(E_COMPLETE)
	@python3 tools/check-overview.py $(BUILD)/test-roundup/serial.log $(BUILD)/test-roundup/monitor.log 		usb=keyboard,mouse disks=virtio0,nvme0 1b36:000d=xhci 1af4:1042=virtio-blk 1b36:0010=nvme

# All of the above in one boot (what test-all uses): same checks, a sixth of the time.
test-selftests: shell-iso
	@bash tools/test-boot.sh $(ISO) $(BUILD)/test-selftests \
		$(E_BOOT) $(E_STEADY) $(E_THREADS) $(E_PREEMPT) $(E_USER) $(E_ELF) $(E_ISOLATION) $(E_USER_MEMORY) $(E_RAMFS) $(E_FILES) $(E_TYPING) $(E_SPAWN)
	@bash tools/check-interleave.sh $(BUILD)/test-selftests/serial.log
	@python3 tools/test-boot-checks.py $(BUILD)/test-selftests/serial.log

test-panic: $(BUILD)/hydrogen-panic-test.iso
	@EXPECT_PANIC=1 bash tools/test-boot.sh $< $(BUILD)/test-panic "PANIC at kernel/src/main.rs"

test-fault-pagefault: $(BUILD)/hydrogen-fault-pagefault.iso
	@EXPECT_PANIC=1 bash tools/test-boot.sh $< $(BUILD)/test-fault-pagefault "EXCEPTION: PAGE FAULT at 0xdeadb000"

test-fault-stack: $(BUILD)/hydrogen-fault-stack.iso
	@EXPECT_PANIC=1 bash tools/test-boot.sh $< $(BUILD)/test-fault-stack "EXCEPTION: DOUBLE FAULT" "kernel stack overflow"

test-fault-int3: $(BUILD)/hydrogen-fault-int3.iso
	@bash tools/test-boot.sh $< $(BUILD)/test-fault-int3 "BREAKPOINT at rip=" "resumed after breakpoint" $(E_COMPLETE)

# Phase 3.1: a kernel thread overflowing its 16 KiB stack hits its own guard page.
test-fault-thread-stack: $(BUILD)/hydrogen-fault-thread-stack.iso
	@EXPECT_PANIC=1 bash tools/test-boot.sh $< $(BUILD)/test-fault-thread-stack "EXCEPTION: DOUBLE FAULT" "thread stack overflow"

# Phase 3.5: the CPU stops the kernel itself from reading (SMAP) or running (SMEP) program memory.
test-fault-smap: $(BUILD)/hydrogen-fault-smap.iso
	@EXPECT_PANIC=1 bash tools/test-boot.sh $< $(BUILD)/test-fault-smap "EXCEPTION: PAGE FAULT at 0x400000 (PageFaultErrorCode(PROTECTION_VIOLATION))"

test-fault-smep: $(BUILD)/hydrogen-fault-smep.iso
	@EXPECT_PANIC=1 bash tools/test-boot.sh $< $(BUILD)/test-fault-smep "EXCEPTION: PAGE FAULT at 0x400000 (PageFaultErrorCode(PROTECTION_VIOLATION | INSTRUCTION_FETCH))"

# Not part of test-all (takes minutes): 20,000 programs made of random machine code.
fuzz: $(BUILD)/hydrogen-fuzz-user.iso
	@TIMEOUT=900 bash tools/test-boot.sh $< $(BUILD)/fuzz "fuzz: ok (20000 programs" $(E_COMPLETE)

test-all: unit test-selftests test test-shell test-spawn test-console test-files test-ramfs test-user-memory test-roundup test-slow-serial test-slow-screen test-clock-fallback test-keyboard test-mouse test-disk test-no-disks test-usb-stick test-disk-write test-pci test-panic test-fault-pagefault test-fault-stack \
          test-fault-int3 test-fault-thread-stack test-fault-smap test-fault-smep test-fat test-fat-write
	@echo "[make] ALL TESTS PASSED"

clean:
	rm -rf $(BUILD)/iso_root* $(BUILD)/*.iso $(BUILD)/hydrogen.iso.sha256 $(BUILD)/test* $(BUILD)/ovmf-vars.fd $(BUILD)/xorriso.log
	cargo clean

distclean: clean
	rm -rf $(BUILD)
