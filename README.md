# Hydrogen

Hydrogen is an independent operating system built from scratch in Rust. It has its own kernel,
drivers, file system, shell and a native desktop with three home screens.

> **Phase 6** · [Review the QEMU captures](docs/phase6-review.html) locally alongside
> the locked 1600×1000 originals. All three home states match every RGBA pixel.
> [Build and run the desktop](tools/visual/README.md) in QEMU. Aether opens first.
> Use Q and E to switch realms, F for files and F12 for the shell.
> The owner approved all three home screens on 2026-12-19.

| Theatre | Aether | The Keep |
|---|---|---|
| ![Theatre](docs/screenshots/phase6/theatre.png) | ![Aether](docs/screenshots/phase6/aether.png) | ![The Keep](docs/screenshots/phase6/keep.png) |

> **Recovery image** · The default ISO still boots to a text shell in QEMU. It can list folders, read files
> and run programs directly from FAT32 disks. Disk writes require the separate
> `disk-write` test build and a marked VirtIO scratch image.
> See the [Phase 5 plan](docs/PHASE5_PLAN.md) and
> [hardware test results](docs/HARDWARE_MATRIX.md). Early history used the codename SIGIL.

| Shell reading a FAT32 volume | Stack overflow caught |
|---|---|
| ![FAT32 shell](docs/screenshots/phase5-9-shell.png) | ![stack](docs/screenshots/phase2-stack-overflow.png) |

## Repo map
| Path | What it is |
|---|---|
| `kernel/` | The Rust `no_std` kernel (entry point, serial, framebuffer, panic screen) |
| `crates/` | Host-tested memory, ELF, device and file system code |
| `userspace/` | Program runtime, desktop, shell and test programs |
| `boot/limine.conf` | Bootloader menu |
| `Makefile` | Build, run and test targets |
| `tools/` | Test and helper scripts |
| `CLAUDE.md` | Rules the AI assistant follows in this repo |
| `docs/ARCHITECTURE.md` | Kernel, drivers, compositor and app model |
| `docs/DESIGN_SYSTEM.md` | The three realms, art direction, tokens, fonts |
| `docs/ROADMAP.md` | Phases with acceptance tests and results |
| `docs/SAFETY.md` | How we protect the host PC; installed toolchain |
| `docs/HARDWARE_MATRIX.md` | Tested hardware status (honest) |
| `docs/DECISIONS.md` | Decision log |
| `docs/CHAT_MEMORY.md` | Summary of the planning/build sessions: goals, rules, decisions, progress, next steps |
| `design-lab/` | Browser prototype for finding the visual style |

## Build and run
Requires the WSL2 Ubuntu toolchain described in `docs/SAFETY.md`.
From PowerShell in the repo folder:

```powershell
.\tools\wsl.ps1 make test
```

| Command | What it does |
|---|---|
| `make test-all` | Host tests, boot checks, screen redraw and the QEMU regression suite, including both FAT32 tests |
| `make unit` | Run host unit tests for all seven library crates |
| `make test` | Boot headless, check startup and screen redraw time, save `build/test/serial.log` and `frame.png` |
| `make test-fat` | Build partitioned disk images with mtools, type commands in QEMU and check image hashes |
| `make test-fat-write` | Edit a scratch GPT image, check it with mtools and reboot into the read-only kernel |
| `make fuzz` | Separate stress test with 20,000 randomized programs |
| `make test-panic` | Same with a deliberate panic, checks the crash screen |
| `make test-fault-pagefault` / `-stack` / `-int3` | Deliberate CPU faults: must be caught, never reset |
| `make run` | Boot in a QEMU window (serial log in the terminal) |
| `make debug` | Boot paused with a GDB server on port 1234 |
| `make clean` | Remove build outputs |

Use only image files in QEMU. The normal ISO includes disk readers. The separate
`no-disks` build excludes disk drivers and mounts. See [safety rules](docs/SAFETY.md).

### Check a boot

The serial log records `[hydrogen] phase 5 boot complete` once the kernel has started
the shell. A normal test also waits for that shell's `/>` prompt. The shell restarts
after `exit` without repeating the boot message. Run `.\tools\wsl.ps1 make run` to
open QEMU with a virtual USB keyboard. Try `help`, `ls /boot`, `cat /boot/hello.txt` and `ps`.

Run `.\tools\wsl.ps1 make test-all` for the regression suite. Tests run in sequence
because some share disk images and some measure time. Each boot has a separate
`build/<test-name>/` folder with a serial log, a QEMU log and a screenshot.
Run `.\tools\wsl.ps1 make fuzz` for the longer randomized program test.

### Try the FAT32 test

Run `.\tools\wsl.ps1 make test-fat` from PowerShell. QEMU attaches the test images and types
commands including `ls /disk0`, `cat "/disk0/docs/Long file name.txt"` and `/disk0/probe fat`.
See `build/test-fat/serial.log` and `build/test-fat/frame.png` for results. The read error
on `/disk2` is intentional. The test checks that the shell still answers afterwards.
For software emulation, use `.\tools\wsl.ps1 make test-fat QEMU_ACCEL=tcg`.

### Test FAT32 edits in QEMU

Run `.\tools\wsl.ps1 make test-fat-write`. It creates disposable images under
`build/fat-write/`. The first boot runs `file-test save` to create, overwrite, extend,
rename, truncate and delete files. The second runs `file-test verify` on the same images.
The test checks every saved byte, both FAT copies, free space and protected image hashes.
Logs and screenshots are in `build/test-fat-write-save/` and `build/test-fat-write-verify/`.

Only a marked, writable VirtIO image with a clean, mirrored FAT32 volume can be edited.
Renames stay in the same folder and cannot replace an existing file. Each operation can
stage up to 1 MiB of sectors. A failed write triggers an attempt to restore the old sectors.
There is no power-loss recovery. Never boot the `disk-write` image on real hardware.

## Try the Design Lab
Open `design-lab/index.html` in any browser (fonts load from Google Fonts). Keys:
- `Q` / `E` — switch realm (or click the names at the top)
- `←` / `→` — browse cards in Theatre; arrows move through the Satchel in the Keep
- `Z` / `C` — Keep pages (Satchel, Archive, Codex)
- `Tab` or right mouse button (hold) — radial wheel in the Keep, release to invoke
- `T` — style tweaker; **Copy tokens** gives the chosen values back to Claude
