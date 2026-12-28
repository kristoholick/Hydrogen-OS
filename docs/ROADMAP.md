# Roadmap

Each phase ends with acceptance tests. The next phase starts only after they pass and the owner agrees.

## Phase 0 — Planning and Design Lab
- [x] Read-only host check
- [x] Planning docs, safety rules, decision log
- [x] Design Lab (browser prototype of the three realms)
- [x] Visual direction: the three locked screens, details as the Design Lab shows them (owner checks them in Phase 6)
- [x] Owner gives Windows features: all of them (2026-11-23)
- [x] Owner installs WSL2 (`wsl --install`), then approves toolchain install

## Phase 1 — First boot  ✅ done 2026-11-22
Limine (pinned) + Rust kernel, COM1 serial, GOP framebuffer, panic handler, UEFI ISO, QEMU+OVMF,
headless test script with screen dump.
**Accept:** `make test` boots in QEMU, `serial.log` contains the startup banner, `frame.png` shows a
filled framebuffer with text; a deliberate panic prints file/line to serial.

Results (QEMU 10.2.1 + KVM, OVMF, Limine 11.2.1):
- [x] `make test` PASS — serial shows `SIGIL kernel online` … `phase 1 boot complete`
- [x] Boot screen rendered at 1280×800×32 — `docs/screenshots/phase1-boot.png`
- [x] `make test-panic` PASS — `PANIC at kernel/src/main.rs:100:5` on serial + crimson screen — `docs/screenshots/phase1-panic.png`
- [x] Only `build/` and `target/` written (checked with `git status`); temp QEMU socket removed

## Phase 2 — Kernel foundations  ✅ done 2026-11-22
GDT/TSS (3 emergency stacks), IDT (all 32 exceptions), legacy PIC masked, Local APIC (xAPIC + x2APIC)
timer calibrated against the PIT, bitmap PMM, own 4-level page tables (2 MiB direct map, per-section
kernel permissions, NX + WP), 64 KiB kernel stack with guard page, size-class kernel heap.
CPU table formats via the `x86_64` crate 0.15.5 (decision #16); all policy code is ours.
**Accept:** page fault caught and reported; `Vec`/`Box` work; timer ticks logged; unit tests for allocators.

Results (`make test-all`, QEMU 10.2.1 + KVM):
- [x] `make unit` — 13/13 `sigil-mm` host tests pass (bitmap + heap)
- [x] `make test` — all boot stages logged; self-checks pmm/paging/heap ok; timer: **100 ticks per RTC second**
- [x] `make test-fault-pagefault` — `PAGE FAULT at 0xdeadb000 (CAUSED_BY_WRITE)` + crimson screen
- [x] `make test-fault-stack` — `DOUBLE FAULT … kernel stack overflow caught on emergency stack`, no reset
- [x] `make test-fault-int3` — breakpoint handled, kernel resumed to `phase 2 boot complete`
- [x] `make test-panic` — Phase 1 crash test still passes
- [x] Every run checked for triple-fault resets (none); only `build/` and `target/` written
- Screenshots: `docs/screenshots/phase2-boot.png`, `phase2-page-fault.png`, `phase2-stack-overflow.png`

## Phase 2.5 — First boot on real hardware (owner's desktop)  ← needs the owner's OK, see SAFETY.md 4b
Owner writes the ISO to a USB stick (Rufus). The build has no disk drivers, so the internal SSD cannot be
touched. Useful only once the log also appears on the screen. Check: boots, screen draws, timer check passes on real hardware.

## Phase 3 — Multitasking ✅ (in QEMU, 2026-11-25, plan in `docs/PHASE3_PLAN.md`)
Threads, context switch, scheduler, ring-3 processes, `syscall`/`sysret`, ELF loader.
**Accept:** two user processes print interleaved; a faulting process is killed without killing the kernel.

- [x] 3.0 Rename SIGIL → **Hydrogen** (crates `hydrogen-kernel`/`hydrogen-mm`, `[hydrogen]` log tags,
      boot screen, ISO, Limine entry). `make test-all` PASS on the Ryzen desktop (KVM, AMD) —
      `docs/screenshots/phase3-0-hydrogen-boot.png`
- [x] 3.1 Kernel threads — 16 KiB stacks with guard pages, `switch_context` (asm), cooperative
  `yield_now`/`exit`; `make test-threads` (kernel checks exact order `A1 B1 A2 B2 A3 B3`) and
  `make test-fault-thread-stack` (overflow hits the thread's own guard page). Passed 2026-11-24 on the Ryzen.
- [x] 3.2 Preemption — timer switches threads every 10 ms (round-robin), `sleep_ms`, idle thread,
  exited threads' stacks freed and reused, serial output no longer blocks the timer; `make test-preempt`.
  Passed 2026-11-24 on the Ryzen (25/25 boots with KVM, 5/5 without). Not yet run on the Dell.
- [x] 3.3 Ring 3 + syscalls — page tables per process, `syscall`/`sysret`, 6 system calls, SMEP/SMAP/UMIP
  on, x87/SSE off for programs until their registers are saved per thread; `make test-user`.
  Passed 2026-11-25 on the Ryzen (10/10 boots with KVM, 5/5 without). Not yet run on the Dell.
- [x] 3.4 ELF loader — own parser `crates/hydrogen-elf` (no `unsafe`, 12 host tests incl. 300,000 randomly
  damaged files), programs in `userspace/` shipped as Limine modules; `make test-elf` (hello-a and hello-b
  interleave). Passed 2026-11-25 on the Ryzen (10/10 boots with KVM, 5/5 without). Not yet run on the Dell.
- [x] 3.5 Fault isolation — exceptions in ring 3 end only that program; `make test-isolation` (43 kinds of crash
  next to innocent programs, 24 bad system call arguments/CPU states, no leaks), `make test-fault-smap`,
  `make test-fault-smep`. Passed 2026-11-25 on the Ryzen (10/10 boots with KVM, 5/5 without) —
  `docs/screenshots/phase3-boot.png`
- [x] **Accept** (QEMU on the Ryzen): two user processes interleave (3.4); a faulting process is killed without
  killing the kernel (3.5). `make test-all`: 25 unit tests + 13 QEMU boots pass.
- [x] Phase 3 review (2026-11-25) — 5 problems found and fixed: heap addresses never reused (kernel died after 1 GiB of
  allocations), log flooding stopped the clock, segment registers leaked between programs, `sysenter` entry and
  local descriptor table/global translations left as firmware set them. New: `make fuzz` (20,000 programs of random
  machine code; passed with 3 seeds), 58 kinds of crash, 1.1 GiB heap test. `make test-all`: 30 unit tests + 13 QEMU boots.
- [x] Intel check: the Dell is no longer available (owner, 2026-11-25), so the isolation test runs with QEMU
  emulating an Intel CPU instead (passes; `sysenter` is refused as intended). Emulation is not a real Intel CPU.
- [ ] Boot on the real Ryzen PC (Phase 2.5)

## Phase 4 — Hardware ✅ (in QEMU, 2026-12-05; plan: `docs/PHASE4_PLAN.md`; the real PC is still to come)
- [x] 4.1 Device list — ACPI tables (`crates/hydrogen-acpi`) and PCI/PCIe walk (`crates/hydrogen-pci`), both without
  `unsafe` and host-tested; `make test-pci` compares the kernel's list with QEMU's own on a PCIe machine (16 devices,
  3 bridges) and on an old one without PCIe (ports). Passed 2026-11-25 (15/15 boots with KVM, 5/5 without).
- [x] 4.2 Screen log + steady clock — time from the CPU cycle counter (measured against the PIT for 50 ms at boot;
  falls back to counting interrupts on CPUs without a steady counter); the kernel log on the screen, read back from
  the pixels by a self-test. Passed 2026-11-29 (15/15 boots with KVM, 5/5 without) — `docs/screenshots/phase4-2-boot.png`
- [x] 4.3 USB keyboard — xHCI driver (firmware handoff, reset, command/event rings, port reset, device addressing,
  descriptors, boot-protocol keyboard), logic in `crates/hydrogen-usb` (host-tested). `make test-keyboard`: QEMU types
  through two controllers at high and full speed, 132 keys (more than one ring of events), plug in and out while
  running; the kernel must see exactly the typed text. Passed 2026-11-29 in QEMU. Not tried on the real PC.
- [x] 4.4 USB mouse — boot-protocol mice on the same driver; pointer position kept on the screen. `make test-mouse`:
  QEMU moves (also beyond one report and beyond the screen edge), clicks three buttons and turns the wheel, at high
  and full speed; position at every click, at the end, buttons and wheel must match exactly. Passed 2026-11-30 in QEMU.
- [x] 4.5 Disks, read-only — VirtIO disks and NVMe (512- and 4096-byte sectors), logic in `crates/hydrogen-storage`;
  the kernel has no write code at all. `make test-disk`: fingerprints of sectors (single, across requests, a sweep of
  64 requests) must match image files with known contents, reads outside a disk are refused before reaching it, a
  faulty sector (QEMU blkdebug) is reported, the images stay unchanged. `make test-no-disks`: the build for the real
  PC (`build/hydrogen-no-disks.iso`) has no disk drivers and touches no disk. Passed 2026-11-30 in QEMU.
- [x] 4.6 Disk, writing — only in the QEMU test build `disk-write`, only VirtIO, only on disks whose sector 0 carries
  the scratch marker, never sector 0. `make test-disk-write`: two boots on one image (the second finds the first's
  data), the file then holds exactly the expected bytes; a writable disk without the marker is refused and stays
  unchanged; the normal kernel is checked to contain no write path. Passed 2026-12-03 in QEMU.
- [x] 4.7 Round-up — every PCI device has at most one driver (a second claim is refused; a driver that fails gives
  the device back); the boot ends with an overview (each device and its driver, USB devices, disks) and
  `phase 4 boot complete`. `make test-roundup` compares the overview with QEMU's own list on a machine with
  everything so far, including a disk the driver must give back, and plugs a keyboard out and in again.
  Passed 2026-12-05 in QEMU.

PCIe enumeration, uACPI, VirtIO (blk, net, input, gpu), PS/2 keyboard/mouse, AHCI.
**Accept:** device list printed with vendor/device IDs; reads a sector from a VirtIO disk image.

## Phase 5 — Usable system ✅ (in QEMU, 2026-12-18, plan in `docs/PHASE5_PLAN.md`)
VFS, FAT32 + RamFS/initrd, shell, basic libc-like runtime.
**Accept:** shell can `ls`, `cat`, run a program from disk.
- [x] 5.1 Memory for programs — system calls 6-8 (map, unmap, how much); a 1 GiB region per program, at most
  128 MiB at once, 16 MiB always kept for the kernel; `libhydrogen` has a heap (`Vec`, `String`, …).
  `make test-user-memory`. Passed 2026-12-06 in QEMU.
- [x] 5.2 Boot files (RamFS) — programs and `boot/files/` go into one `ustar` archive (`bootfiles.tar`, the only
  Limine module), unpacked into `/boot` of a file system in memory without copying; new crate `hydrogen-fs`
  (paths, tar reader, RamFS; 17 host tests). `make test-ramfs` compares the kernel's list with Python's own
  tar reader. Passed 2026-12-07 in QEMU.
- [x] 5.3 Files for programs (VFS) — system calls 9-15 (open, close, read, write, seek, list, info); each program
  has its own table of at most 64 open files; programs may change files only under `/tmp` (`/boot` is read-only to
  them); at most 64 KiB per read or write. `libhydrogen::fs` (`read`, `write`, `list`, `info`, `File`).
  `make test-files`. Passed 2026-12-07 in QEMU.
- [x] 5.4 Typing and screen text — system calls 16 (text onto the screen) and 17 (wait for a typed line:
  echoed, Backspace works, other keys ignored, at most 255 characters; one reader at a time, others hear "busy").
  The `typing` program starts after boot and shows typed lines back (until the shell, 5.6). Key presses are
  logged to the serial port only, so the screen stays readable. `make test-typing`, `make test-console` (types on
  QEMU's USB keyboard, reads the screen back from the pixels). Passed 2026-12-08 in QEMU.
- [x] 5.5 Starting programs — system calls 18 (spawn a program file from any folder, with arguments) and 19
  (wait for one's own child: exit code or "killed"). Arguments: UTF-8 strings each ending with a 0 byte, at most 4 KiB
  and 64, on top of the child's stack (`libhydrogen::args()`). The 32 process slots include
  children whose exit codes the parent has yet to collect. `libhydrogen::process` (`spawn`, `wait`).
  `make test-spawn` passed 2026-12-08 in QEMU.
- [x] 5.6 The shell — `/boot/apps/shell`, a normal program, starts after boot (the kernel starts a new one when
  it ends): help, ls, cat, echo ("quotes"), cd, pwd, ps, uptime, clear, exit, and any program in /boot/apps by name
  (or by path) with arguments. New call 20 (process list); form feed in screen text clears the screen. Routine
  lines (exit code 0, programs' log lines) go to the serial log only. `make test-shell` types 19 commands on QEMU's
  USB keyboard. Passed 2026-12-08 in QEMU.
- [x] Between 5.6 and 5.7 (owner's request): the screen text scrolls like a terminal (was: wrap to the top).
  `make test-usb-stick` boots the real-PC image from a USB stick image (no CD drive), as Rufus writes it; the
  owner's steps are in `docs/USB_BOOT.md`. Passed 2026-12-09 in QEMU.
- [x] 5.7 Read-only FAT32 on MBR and GPT partitions. `make test-fat` checks shell listings,
  file contents, seeking, refused writes and program execution from two mtools volumes.
  A cyclic FAT and a damaged GPT are refused. A simulated device failure reaches the shell
  as an error, and every image retains its original hash. Passed in QEMU on 2026-12-16.
  [Shell screenshot](screenshots/phase5-7-fat.png)
- [x] 5.8 FAT32 writing on marked QEMU VirtIO scratch images only (2026-12-17).
  `make test-fat-write` checks create, overwrite, extension, rename, truncate and delete,
  remounts the image read-only after reboot and checks mtools output, allocation and hashes.
  [Read-back screenshot](screenshots/phase5-8-reboot.png)
- [x] 5.9 Round-up (2026-12-18). `make test-all` passed 101 host tests and 33 QEMU
  boots in sequence. 27 reached the shell and six caught deliberate crashes. The suite
  rejected 12 deliberately broken boot logs and outcomes. The session now announces
  `phase 5 boot complete` after starting the first shell, and tests require its prompt.
  Separate checks covered missing and damaged shells, software emulation and 20,000
  randomized programs with `make fuzz`.
  [Phase 5 shell screenshot](screenshots/phase5-9-shell.png)

## Phase 6 — Compositor and the three realms
Pre-baked backdrops, dirty rects, taffy/tiny-skia/fontdue, app model, Theatre/Aether/Keep, radial wheel.
**Acceptance criteria**
- [x] All 13 switches cleared 60 FPS at 1080p in QEMU/KVM. In isolated runs,
      each switch averaged 62–65 FPS at both 1080p and 1600×1000. The slowest
      frame copy took 24 ms at 1080p and 26 ms at 1600×1000.
      The guest measures completed frame submissions. Individual frames can take longer than 16.7 ms.
- [x] The Archive renders one live directory in all three realms and retains the selected file.
- [x] Compare native Theatre, Aether and The Keep frames following
      [Visual acceptance](DESIGN_SYSTEM.md#visual-acceptance). Zero differing pixels
      across the three original 1600×1000 images. All six additional frames at
      1280×800 and 1920×1080 matched same-size Design Lab renders.
- [x] Owner approved all three home screens on 2026-12-19 after the
      [side-by-side review](phase6-review.html).

See the [desktop guide](../tools/visual/README.md) for build steps, controls,
tests and the limits of the current app previews.

## Phase 7 — Networking
- [x] Modern VirtIO-net and Intel e1000 in QEMU with smoltcp and per-process TCP streams.
- [x] DHCP lease, DNS lookup and HTTP GET on both adapters. Tested DNS failure,
      unreachable peers and reconnecting after timeout.
- [x] [Combined UEFI ISO](NETWORK.md) with all three desktop resolutions, shell,
      read-only storage and networking. Tested as a virtual CD and a virtual USB drive.

## Phase 8 — Hardware expansion and first bare-metal boot
[Builds and verification](PHASE8.md) · [Target PC](HARDWARE_MATRIX.md)

- [x] Read-only AHCI in QEMU with file execution, damaged media and hash checks.
- [x] HDA output measured from a QEMU recording. USB HID gamepad hot-plug and navigation.
- [x] Realtek C+ descriptor path tested on emulated RTL8139. RTL8168 hardware remains unverified.
- [x] Approved virtual installer creates a separate GPT image and boots it without the ISO.
- [x] No-disk-driver desktop image booted from emulated USB at 1080p with 12 logical CPUs.
- [ ] Owner-run PC boot to check the clock fix, USB input, ALC892 audio and RTL8168 Ethernet.
      Any physical installation requires a separate decision under [the safety rules](SAFETY.md#4b-the-owners-desktop-target-machine-since-2026-11-25).

## Hands-on review (2026-12-25)
The owner asked for every feature, command and program to be tried and every bug fixed. All suites passed
beforehand, so this looked for what they miss. Found, reproduced and fixed:
- [x] **Whole system crashed** on any download larger than the 8 KiB receive buffer (`net get`).
- [x] **Whole system crashed** when programs held most of the memory and one wrote to `/tmp`; a big program could
      also start from the memory the kernel keeps for itself. Cutting a file to nothing never gave its memory back.
- [x] One unreadable sector took a whole SATA disk away until the next boot.
- [x] Kernel messages (a USB device plugged in) were drawn across the desktop.
- [x] In the shell, every mouse movement printed a line in the middle of what was being typed.
- [x] Backspace stopped at the start of a wrapped row and left deleted text on the screen.
- [x] Notes past the first line were invisible, file previews stopped at 1 KiB and cut long lines, going up a folder
      lost the place, files had a folder icon in Theatre.
- [x] Leaving the desktop was final. `exit` in the shell now goes back to it.
- [x] `ls a b` showed only `a`; `crash-test 3` and `spawn-test` could not be used from the shell; test programs gave
      no answer on the screen.

`make test-hands-on` types every command, runs every program, downloads on all three network cards and clicks through
the desktop. Next: the [proposed plan](PERFORMANCE_PLAN.md) for everyday features and gaming speed.

## Quick input (2026-12-27, step G2 of the [plan](PERFORMANCE_PLAN.md))
- [x] USB controllers interrupt (MSI-X or MSI) instead of being looked at every 10 ms. A look every 10 ms stays
      as a net, and is all there is on a controller that cannot interrupt.
- [x] `sched::Signal`: a thread sleeps until there is something for it and then runs at once. Used by the USB driver,
      typed lines and raw input. The desktop sleeps until something happens.
- [x] Every key reports going down and up, also Ctrl, Shift and Alt; pulling a keyboard out lets its keys go.
- [x] A program can take the raw keys (calls 33 and 34, `libhydrogen::input`). The `keys` program shows what is held.
- [x] `make test-input`: three emulated controllers (MSI-X, MSI, no interrupts), 12 mixed changes in order, a held
      key, unplugging, 150 quick changes with their delay.

Measured from outside in QEMU, average over 200 keys: key to kernel 11.6 → 1.3 ms, key to desktop 30.6 → 2.0 ms
(worst 59.8 → 3.8). Inside, from the interrupt to a program: about 0.2 ms, worst 0.6 ms in 6,400 changes.
Not measured on the real PC; a real keyboard adds its own 1 to 10 ms.

## Full-screen drawing (2026-12-28, from step G5 of the [plan](PERFORMANCE_PLAN.md))
- [x] A program started from the shell can take the whole screen together with the raw keys (calls 35 and 36,
      `libhydrogen::display`). Nothing else draws meanwhile; text written then appears afterwards.
- [x] It draws each picture in its own memory and hands it over whole. The kernel enlarges it to fit, without
      changing its shape, black around.
- [x] Keys, screen and all text come back when it ends, crashes or forgets to give them back. Ctrl+Alt+Esc closes
      one that hangs, sleeps or waits.
- [x] `stars`: a small ship to steer, with its frame rate in the corner. `stars fast` draws as fast as it can.
- [x] `make test-screen`: six picture shapes compared in every pixel at three screen sizes, 20 right and wrong
      requests, every way to end, frame rate.

Measured in QEMU at 1920x1080, in pictures a second: `stars` 60 (longest wait 17 ms), as fast as it can 1,840
from 320x200 and 330 from full-size pictures. Not measured on the real PC, whose screen memory was very slow in
the first boot. There is no waiting for the monitor's own refresh, so a picture can still be cut by a line while
things move fast (tearing). Games start from the shell only; Theatre is unchanged.

## Later — more kinds of devices (owner's goal, 2026-11-25: "work on all type system ... wherever I want")
Order proposed by Claude, not yet decided: Intel/AMD 64-bit UEFI PCs first (Phase 8), then a port to 64-bit ARM
after the home screens. New CPU-specific code stays in `kernel/src/arch/`. Not possible: devices locked to their
maker's software (iPhones, consoles).

## Phase 9 — Security and maturity
Permissions, sandboxing, signed updates, Secure Boot, encryption, crash recovery.
