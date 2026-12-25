# Decision log

| # | Date | Decision | Why |
|---|---|---|---|
| 1 | 2026-11-22 | Independent kernel, not a Linux distro | Owner wants a real OS from scratch |
| 2 | 2026-11-22 | Kernel in Rust `no_std` + minimal asm | Memory safety for a large driver surface; Redox/Asterinas/Theseus prove it |
| 3 | 2026-11-22 | Limine + UEFI, x86-64 first | Focus on the kernel, not the bootloader |
| 4 | 2026-11-22 | Modular monolithic, drivers behind traits | Easy start; can move drivers to userspace later |
| 5 | 2026-11-22 | UI: taffy + tiny-skia + fontdue + QOI | Rust equivalents of Clay/PlutoVG/stb_truetype |
| 6 | 2026-11-22 | Three realms on one app model | Apps written once, rendered three ways |
| 7 | 2026-11-22 | Keep art = owner's references: medieval history + Elden Ring / Witcher 3 / RDR2 look | Owner's direction. Original assets only |
| 8 | 2026-11-22 | Design Lab in the browser before OS UI code | Find the style in days, not months |
| 9 | 2026-11-22 | Working codename "SIGIL" | Placeholder until the owner picks a name |
| 10 | 2026-11-22 | Code lives at github.com/kristoholick/Hydrogen-OS; push after every commit | Owner's request |
| 11 | 2026-11-22 | Limine **11.2.1** (commit `deba356b`), verified by commit + SHA-256 in the Makefile | Latest release; the spec's "12.x" does not exist yet |
| 12 | 2026-11-22 | `limine` crate 0.6.5 (base revision 6), Rust `nightly-2026-11-22` | Current versions; crate needs nightly |
| 13 | 2026-11-22 | UEFI-only boot ISO (no legacy BIOS) | Target PCs are UEFI; simpler, fewer moving parts |
| 14 | 2026-11-22 | `font8x8` bitmap font for early text | Placeholder until fontdue + real fonts in Phase 6 |
| 15 | 2026-11-22 | 🔒 Three home screens locked: left PS5-style Theatre, center visionOS-style Aether, right medieval Keep | Owner's explicit requirement; changes need the owner's OK |
| 16 | 2026-11-22 | Option A: `x86_64` crate 0.15.5 for CPU table formats only (GDT/IDT/TSS/page-table entries, registers) | Fewer silent-reset bugs, faster progress; contained in `arch/x86_64/`, replaceable later. All policy code is ours |
| 17 | 2026-11-22 | Memory algorithms in a separate `sigil-mm` crate (renamed `hydrogen-mm` in step 3.0) | Unit-testable on the host |
| 18 | 2026-11-22 | Owner's laptop may be used as a real-hardware test machine | Owner's permission. Still never: firmware flashing, writing the internal SSD |
| 19 | 2026-11-23 | **OS name: Hydrogen** (replaces codename SIGIL) | Owner's choice. Note: OnePlus once shipped an Android skin called "HydrogenOS" — fine for a personal project, worth a check before any public release |
| 20 | 2026-11-23 | Long-term goal: equivalents of **all** everyday Windows 11 features | Owner's request. Built in phase order (see ARCHITECTURE.md §8); running Windows `.exe` files stays out of scope |
| 21 | 2026-11-25 | No `swapgs`/per-core data until multi-core support; system call entry uses two statics | One core only; avoids a whole class of entry bugs. The plan mentioned `swapgs` |
| 22 | 2026-11-25 | x87/SSE switched off for programs until their registers are saved per thread | A program using them is ended instead of silently sharing registers. Needed again before Phase 6 |
| 23 | 2026-11-25 | Target machine: the owner's Ryzen desktop (owner: "install hydrogen only on this pc"; no other PC) | Strict rules in SAFETY.md 4b, because its only disk holds Windows. Nothing approved for real hardware yet |
| 24 | 2026-12-06 | Program memory: the program picks page addresses in its own 1 GiB region (at 64 GiB); at most 128 MiB at once; 16 MiB always kept for the kernel | Simple for the kernel (no address bookkeeping per program); the same heap code as the kernel. Limits are for now and can grow with real machines |
| 25 | 2026-12-07 | Boot files: one POSIX `ustar` archive (`bootfiles.tar`) as the only Limine module, unpacked into `/boot` of an in-memory file system; own reader in `hydrogen-fs` | Standard format the host makes itself; small reader (untrusted input), tested against GNU tar and Python's tarfile |
| 26 | 2026-12-07 | Files for programs: per-program table of open files (64), handles are small numbers; absolute paths only; programs write only under `/tmp`; a handle remembers its file's stamp, so it never reaches a file that later takes the same slot | A program can't overwrite programs in `/boot` or reach another program's files; the current folder (`cd`) can live in the shell. Read-only `/boot` can be relaxed later if needed |
| 27 | 2026-12-08 | Typing for programs: the kernel edits the line (echo, Backspace) and hands over whole lines; one reader at a time (others get "busy"); program screen text has no tag, its serial copy does; key presses go to the serial log only; a small `typing` program runs after every boot until the shell exists | Simple and enough for a shell; whole lines keep programs simple. The `typing` program doubles as a keyboard check on a real PC |
| 28 | 2026-12-08 | Starting programs: `spawn(path, arguments)` + `wait(child)` (no fork/exec); arguments are 0-terminated UTF-8 strings copied to the top of the child's stack; only the parent may wait, once; children of an ended parent are forgotten; at most 32 programs at once | Simplest model that a shell needs; no copying of address spaces; nothing piles up in kernel memory when programs don't wait |
| 29 | 2026-12-08 | The shell: a normal program started by the kernel after boot and started again when it ends (not after 3 quick ends in a row); built-in commands plus programs from /boot/apps; the shell keeps the current folder and works out `.`/`..`. Once programs run, routine lines (exit code 0, programs' own log lines) go to the serial log only; crashes and kernel messages still show | The screen belongs to the person typing; nothing useful is lost (the serial log keeps everything, and crashes stay visible) |
| 30 | 2026-12-09 | The screen text scrolls: characters are kept in a grid in memory and rows are redrawn from it (only changed rows); the screen's memory is only written, never read back | Reads from real graphics memory are slow (often uncached); redrawing from memory keeps scrolling fast enough that the clock check passes with 87 rows. Replaces the Phase 1 "wrap to the top" |
| 31 | 2026-12-11 | Screen memory is write-combining (page attribute entry 1, chosen by the write-through bit, set to WC; the kernel checks the screen pages really use it), and changed rows are redrawn one row per lock | The first real boot showed the screen was uncached and a whole-screen redraw blocked the timer for ~55 ms. New test build `slow-screen` reproduces that crash with the old drawing and passes with the new |
| 32 | 2026-12-16 | Read-only FAT32 mounted at `/disk0`, `/disk1` and so on. Build a bounded index of names and validated cluster chains before exposing a partition. Fetch file data on demand through the existing block drivers. | Detect cycles and shared clusters before use, keep disk waits outside interrupt-masking locks and let the shell use its existing file and program calls. The no-disks build excludes this path. |
| 33 | 2026-12-17 | Compile the FAT32 writer only with `disk-write`. Stage one bounded edit under the volume lock, validate it through the reader and keep the original sectors for rollback. | Only marked QEMU VirtIO images are eligible. Stable node numbers protect open handles across rename and deletion. Failed rollback disables the volume until reboot. |
| 34 | 2026-12-18 | Record boot completion once, after launching the first shell. A normal QEMU test must see its prompt. | A kernel can reach the boot screen with a missing or invalid shell. The test must detect that failure and distinguish it from an intentional crash. |
| 35 | 2026-12-18 | Count uncollected exit statuses against the 32 process slots and check capacity while registering each new child. | A parent could keep starting short-lived children without waiting, growing the kernel's exit table indefinitely. Concurrent parents could also claim the same last slot. |
| 36 | 2026-12-25 | Memory for programs, for their files in `/tmp` and for loading them is promised first (`proc::Promise`) and refused if the kernel's 16 MiB would be touched | Files and program loading skipped the check that `memory_map` had, so ordinary programs could run the kernel out of memory, which stops the whole system |
| 37 | 2026-12-25 | On images with the desktop, `exit` in the shell goes back to the desktop. A shell that crashes is replaced by a new shell, as before | F12 (or The Forge) was a one-way trip: only a restart brought the desktop back |
| 38 | 2026-12-25 | While the desktop has the screen, kernel messages go to the serial log only | They were drawn across the approved home screens |

## Open questions for the owner
- The plan for everyday features and gaming speed (`docs/PERFORMANCE_PLAN.md`)
