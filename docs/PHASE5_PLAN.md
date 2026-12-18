# Phase 5 plan — A usable system (APPROVED by the owner 2026-12-06, with the recommended choices)

**Goal (from ROADMAP.md):** VFS, FAT32 + RamFS/initrd, shell, basic runtime for programs.
**Accept:** the shell can `ls`, `cat` and run a program from a disk.

**Verified in QEMU on 2026-12-18.** The shell listed folders, printed a file with a
long name and ran a program from both an MBR VirtIO image and a GPT NVMe image.
The program verified 70,003 bytes on each volume. A separate scratch test saved
changes and read them back after reboot. See the [round-up](ROADMAP.md) and
[shell screenshot](screenshots/phase5-9-shell.png).

In plain words: after Phase 4 Hydrogen sees its devices, but programs can only print and sleep. After Phase 5
you type commands on the keyboard, see files and folders, read them, and start programs from a disk.
Everything still looks like a text console; the three home screens come in Phase 6.

## 1. Where we start

| Already there | Missing for Phase 5 |
|---|---|
| Programs in ring 3 with 6 system calls (log, exit, yield, sleep, pid, uptime) | Memory for programs, files, keyboard input, starting other programs |
| Programs arrive as Limine boot modules | Folders, names, a file system |
| Keyboard keys are queued in the kernel; nobody reads them | A way for a program to read typed text |
| Disks readable as raw sectors (VirtIO, NVMe) | Partitions and FAT32 on top of them |

## 2. Steps (each = its own tests, deliberate breakages, commit and push)

| Step | What gets built | New test | Pass means |
|---|---|---|---|
| **5.1 Memory for programs** | A system call that gives a program more memory (and takes it back); `libhydrogen` gets a heap, so programs can use `Vec` and `String` | `make test-user-memory` | A program grows and shrinks its heap; asking for too much returns an error, not a crash; one program can't see another's memory |
| **5.2 Boot files (RamFS)** | Programs and data come in one archive (standard `tar`, own small reader, host-tested and fuzzed as untrusted input). Folders and files in memory; files can be made and changed there, lost at reboot | host unit tests, `make test-ramfs` | Kernel lists exactly the files packed into the archive; damaged archives are rejected |
| **5.3 Files for programs (VFS)** | One file layer for all file systems: open, read, write, close, list a folder, file info. Paths like `/boot/hello`, `/disk0/notes.txt`. Each program has its own table of open files | `make test-files` | A program reads a known file, lists a folder; bad paths and closed handles give errors; a program can't use another's handles |
| **5.4 Typing and screen text** | Programs read typed lines (with backspace) and write text to the screen console | `make test-console` | QEMU types a line, the program receives exactly it and shows it |
| **5.5 Starting programs** | `spawn(path, arguments)` and `wait`: a program starts another from a file and gets its exit code | `make test-spawn` | Parent starts child with arguments, gets the right exit code; a missing or broken file gives an error |
| **5.6 The shell** | First real program: `help`, `ls`, `cat`, `echo`, `cd`, `pwd`, `ps`, `uptime`, `clear`, and running any program by name. Starts by itself after boot | `make test-shell` | QEMU types commands; the screen and log show the right answers |
| **5.7 Disks: partitions + FAT32, read-only** | GPT/MBR partition tables and FAT32 (own reader, host-tested and fuzzed). A FAT partition is mounted at `/disk0` etc. **No write code** | host unit tests, `make test-fat` | `ls`/`cat` on a test disk made with mtools show its exact contents; a program runs from it (the Phase 5 acceptance); damaged images give errors, not crashes |
| **5.8 FAT32 writing (QEMU test build only)** | Create, write, rename, delete files on a scratch FAT image, in the `disk-write` build only | `make test-fat-write` | Changes survive a reboot; mtools' own checker finds no errors; other builds contain no write code |
| **5.9 Round-up** | `phase 5 boot complete`, full suite, deliberate breakages, docs | `make test-all` | Everything from Phases 1–5 passes |

## 3. Choices — with my recommendation

| # | Question | Recommendation |
|---|---|---|
| A | Boot file archive: standard `tar` or our own format? | **`tar`.** The host already makes it; the reader is ~150 lines, tested like the ELF loader. |
| B | FAT32: own code or the `fatfs` crate? | **Own code**, read-only first. It reads untrusted disks, so it is security-critical (same reason as the ELF and ACPI readers). |
| C | Paths: Unix style (`/disk0/…`) or drive letters (`C:\…`)? | **`/` paths inside the system.** The Phase 6 screens can show friendly names ("The Archive") on top. |
| D | Shell inside the kernel or as a normal program? | **Normal program in ring 3.** It tests the system calls for real, and a crash in the shell can't take the kernel down. |
| E | Runtime for programs: Rust only, or also a C library now? | **Rust only** (`libhydrogen` grows). A C library comes when we port C programs. |
| F | Your PC's Windows disk (NTFS) | The `no-disks` build for owner-run hardware checks uses only boot files. It excludes storage drivers. NTFS is outside Phase 5. |
| G | FAT test disks | **mtools, already installed in WSL** (`mformat`, `mcopy`): a second, independent FAT implementation to check ours against. No new install. |
| H | 5.8 (FAT writing) | **Do it last, and only in the QEMU test build.** Skippable if you'd rather go to Phase 6 sooner. |

## 4. Safety
- Disks are image files in `build/`, never real ones. Nothing touches Windows' disks, partitions or boot settings.
- Real-hardware builds keep no disk write code, and Phase 5 mounts no real disk.
- RamFS writes go to memory only.

## 5. Not in Phase 5
Windows, mouse and graphics UI (Phase 6), network (Phase 7), USB sticks as disks and other file systems such as
NTFS, exFAT and ext4 (later, own plan), users and passwords (security phase), C programs (later), several CPU cores
(own step later).

## 6. Risks and how they're covered
| Risk | Cover |
|---|---|
| Damaged tar or FAT data crashes the kernel | Own readers, host unit tests plus fuzzing, every size and offset checked |
| A program reads another program's files or memory | Per-program handle tables and address spaces, isolation tests as in Phase 3 |
| The shell test depends on typing speed | Keys sent through the QEMU monitor; the test waits for each prompt |
| FAT writing damages the image | Only in the QEMU build, on scratch images, checked with mtools afterwards |
