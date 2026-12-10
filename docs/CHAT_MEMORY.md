# Chat memory — project kickoff session (2026-11-22)

A record of the first working session between the owner and Claude Code: what was asked,
what was decided, what was built, and what comes next. Read this first when resuming work.

---

## 1. What the owner wants

- A **real, independent operating system built from scratch** — own kernel with direct hardware
  access (ring 0), not a Linux distribution, not a web/desktop mock-up.
- Long-term ambition: support as much hardware as possible and offer equivalents of the
  everyday features of Windows 11.
- A fully customised UI/UX with **three home screens** (locked — see §3).
- Inspiration: medieval history and the games *Elden Ring*, *The Witcher 3: Wild Hunt* and
  *Red Dead Redemption 2* (mood references only; all shipped art must be original).
- Reference projects the owner shared: SerenityOS, Redox, Asterinas, ToaruOS, Theseus, seL4,
  Haiku, KolibriOS, aeneas, OSDev Wiki/Forum, r/osdev, phil-opp's "Writing an OS in Rust",
  xv6 book, UEFI/ACPI/PCI/USB/VirtIO/NVMe specs, Limine, ACPICA, smoltcp.
- Two planning documents from the owner shaped the plan: a technical stack specification
  (Limine, Clay/PlutoVG/stb_truetype, QOI, uACPI, design tokens, test harness) and an
  independent-OS research & build plan (Rust `no_std`, phased roadmap, safety rules).

## 2. The owner's working rules (always follow)

1. **Discuss everything before implementing.** Propose each milestone, explain options in plain
   language, wait for a clear yes.
2. **Test safely and visibly.** Every run logged; results reported honestly, failures included.
3. **"Don't mess up my PC."** Never touch the host's disks, EFI partition, boot settings or
   firmware. Windows settings/features are changed by the owner, not Claude.
4. **Push every commit to GitHub:** https://github.com/kristoholick/Hydrogen-OS
5. The owner later allowed using this laptop as a real-hardware test machine — still never
   flash firmware or write the internal SSD; USB-stick boots only, prepared by the owner.

Communication style that works: casual, short explanations, tables for comparisons, a clear
recommendation plus the reasons, and one question at the end.

## 3. 🔒 Locked UI requirement — three home screens

| Screen | Owner's description |
|---|---|
| **Left — THEATRE** | Full-Bleed Cinematic Console UI (PS5 / media-first): full-screen atmospheric artwork, whisper-quiet top status info, bold card rows, zero cluttered file trees or tiny buttons |
| **Center — AETHER** (default) | Detached-Chrome Spatial UI (visionOS style): navigation and controls detach into floating pills orbiting the content, with physical depth and lighting — no heavy window frames |
| **Right — THE KEEP** | Medieval history + Elden Ring / Witcher 3 / RDR2 look: ink-brush panels, tarnished-gold frames, parchment maps, radial wheel, inventory grid, skill-tree settings, wax-seal notifications |

The owner explicitly asked that these stay as specified. Never merge, drop or restyle one into
another without the owner's OK. Full text: `docs/DESIGN_SYSTEM.md` ("LOCKED" section).

## 4. Decisions made (full log in `docs/DECISIONS.md`)

| Topic | Decision |
|---|---|
| OS type | Independent kernel (no Linux) |
| Kernel language | Rust `no_std` + minimal x86-64 assembly |
| Architecture | Modular monolithic first; drivers behind traits so they can move to userspace later |
| Bootloader | Limine **11.2.1** (pinned by commit + SHA-256). The spec's "12.x" doesn't exist yet |
| Boot | UEFI only (no legacy BIOS) |
| Target CPU | x86-64 first |
| CPU table formats | **Option A:** `x86_64` crate 0.15.5 for GDT/IDT/TSS/page-table formats only; all policy code is ours; replaceable later (owner chose after a full A-vs-B comparison) |
| UI libraries (Phase 6) | taffy (layout), tiny-skia (vector), fontdue (fonts), QOI (images) |
| Fonts | Cinzel, EB Garamond, JetBrains Mono (all OFL) |
| Art | Original only; game screenshots are mood references |
| Name | Working codename **SIGIL**; final name TBD (repo is called Hydrogen-OS — note OnePlus ships "HydrogenOS") |

## 5. Environment (set up during this session)

- **Host:** Dell Latitude 3400 laptop — Intel Core i5-8265U, Intel UHD 620, 16 GB RAM, Windows 11.
- **WSL2 + Ubuntu 26.04.1 LTS**, installed by the owner (needed a restart and Virtual Machine
  Platform; Linux password prompt shows no characters while typing — that's normal).
- **Installed in Ubuntu (with approval):** build-essential, clang/lld/llvm 21, xorriso, mtools,
  QEMU 10.2.1, OVMF, gdb, socat; Rust `nightly-2026-11-22` with `x86_64-unknown-none`,
  rust-src, llvm-tools. `/dev/kvm` works, so QEMU runs with hardware acceleration.
- Run Linux commands from PowerShell with `.\tools\wsl.ps1 <command>`.

## 6. What was built

### Phase 0 — Planning + Design Lab ✅
- Planning docs: ARCHITECTURE, ROADMAP, DESIGN_SYSTEM, SAFETY, HARDWARE_MATRIX, DECISIONS, CLAUDE.md.
- `design-lab/` — browser prototype of all three home screens with procedural original art,
  radial wheel, parchment file map, skill-tree settings, wax-seal letters and a style tweaker
  (press `T`, then "Copy tokens" to send choices back).

### Phase 1 — First boot ✅
- Rust kernel boots via Limine in QEMU; COM1 serial log; framebuffer boot screen in the Keep
  palette; crimson kernel-panic screen; Makefile + headless QEMU test with screenshots.

### Phase 2 — Kernel foundations ✅
- GDT/TSS with 3 emergency stacks; IDT handles all 32 CPU exceptions.
- Bitmap physical memory manager; own 4-level page tables (2 MiB direct map, per-section kernel
  permissions, NX + write-protect); 64 KiB kernel stack with guard page.
- Size-class kernel heap (`Vec`, `Box`, `String`, `BTreeMap`); interrupt-safe locks.
- Legacy PIC masked; Local APIC timer (xAPIC/x2APIC) at 100 Hz, calibrated against the PIT and
  verified against the RTC (exactly 100 ticks per second in QEMU).
- `crates/sigil-mm` with 13 host unit tests; deliberate fault tests (page fault, stack overflow,
  breakpoint); test script detects triple-fault resets.
- `make test-all` passes. Screenshots in `docs/screenshots/`.

### Lessons from debugging
- QEMU always logs **two CPU resets at power-on** (EIP=0000fff0, paging off) — harmless. A real
  triple fault shows a 64-bit `RIP=` state; the test script checks for exactly that.
- Memory self-tests must reserve their own heap space *before* measuring free frames, because
  heap growth takes frames from the PMM too.
- Unix sockets can't live on `/mnt/c`; QEMU's monitor socket goes in WSL's `/tmp`.

## 6b. Session 2 (2026-11-23) — second dev PC
- The owner is now also working on a **Ryzen 5 5600G desktop** (repo at `C:\Claude code work\Hydrogen-OS`).
  It is a build/QEMU machine only — not approved for real-hardware boots (that is still the Dell).
- Installed its toolchain (owner: "install everything you need"); `tools/wsl.ps1` no longer hardcodes
  the laptop path. Details in `docs/SAFETY.md`.
- `make test-all` passes there with KVM on AMD. The very first boot after a WSL restart once stalled
  inside OVMF before loading the DVD (kernel never started); not reproduced in 9 later runs.
- Captured the Design Lab's three home screens into `docs/screenshots/design-lab-*.png`.
- Lesson: from Git Bash, `/mnt/...` paths passed to `wsl` get rewritten — call `wsl` from PowerShell.

## 6c. Session 2, continued (2026-11-23/24) — Phase 3 started
- Owner approved `docs/PHASE3_PLAN.md` (choices A–F as recommended) and the name **Hydrogen**.
- **3.0 done:** everything renamed SIGIL → Hydrogen (commit `3c7dc5f`).
- **3.1 done:** kernel threads in `kernel/src/sched/` — thread 0 is the boot path; new threads
  get 16 KiB stacks in slots at `0xffff_fd00_0000_0000` (guard page each); context switch is
  ~15 lines of asm; switching was cooperative in this step. `make test-all` = 13 unit tests + 7 QEMU boots, all pass.
- **3.2 done:** the timer preempts threads (10 ms round-robin); `sleep_ms` never wakes early and
  was at most 1 tick late with 3 busy rivals; idle thread is id 1; exited threads are freed by the
  next thread to run (`reap`), stack slots reused; the boot thread exits after boot.
  - Found while testing: printing a whole line with interrupts off lost timer ticks (25-43 ms per
    line here, because the QEMU log sits on slow `/mnt/c`; ~17 ms is the calculated figure for real
    38400-baud hardware). Serial output now goes through a ring, 4 bytes per lock.
  - Without KVM, QEMU's own timer stalls on `/mnt/c` logging, so `test-boot.sh` logs to `/tmp` then.
  - The tests were checked by breaking the kernel on purpose (8 ways); all 8 are caught.
  - Known limits: woken sleepers jump the queue (no priorities yet); drawing to the screen still
    holds a lock with interrupts off (not measured; matters in Phase 6); thread 0's boot stack is
    not freed; not run on the Dell yet.
- **3.3 done (2026-11-25):** programs run in ring 3 (`proc/`, `syscall/`, `arch/x86_64/{space,syscall}.rs`).
  - The kernel never dereferences user pointers: it walks the page tables and copies through the
    direct map, so SMAP stays on and a bad pointer is just an error code.
  - No `swapgs` yet (deviation from the plan's risk table): one core, so two statics are enough.
    Must be added with multi-core support.
  - All 256 upper top-level page-table entries are filled at boot (1 MiB) so every process shares
    later kernel mappings.
  - 14 deliberate breakages: 12 caught by `make test-user` (2 only after improving the tests), one
    changes nothing (rbx, saved by the compiler too), and one — interrupts on just before `sysret` — is a
    one-instruction window only caught by a one-off 30 s system call storm (normal test: 500 ms).
  - Known limits: a process has one thread; exit codes of processes nobody waits for are kept
    forever; no Meltdown/Spectre mitigations; freeing a process runs with interrupts off.
- **3.4 done (2026-11-25):** ELF loader + user programs. `userspace/` is its own Cargo workspace, built from
  inside that folder (other linker script and code model). New program: add a file in
  `userspace/apps/src/bin/`, its name in the Makefile's `APPS` and a `module_path` line in `boot/limine.conf`.
  15 deliberate breakages of the parser: 13 caught, 2 change nothing (a later bounds check refuses the file too).
- **3.5 done (2026-11-25):** `make test-all` = 25 unit tests + 13 QEMU boots. Boot ends with `phase 3 boot complete`.
  - 14 deliberate breakages, all caught (copy direction flag only after adding a check on entry).
  - Found by testing: without masking the single-step flag, a program single-stepping into `syscall` stops the kernel;
    the mask works, and kinds 40/41 of crash-test guard it. QEMU without KVM reports other exceptions than a
    real CPU in places, so some kinds accept any.
  - Programs get one number as start argument (`spawn_elf(.., arg)`) until there are command lines.
- **Phase 3 review (2026-11-25):** see ROADMAP for the list. Notes:
  - The heap now takes its addresses from `hydrogen_mm::runs` (1 bit per page). `make fuzz` (not in test-all,
    about 3 minutes; `FUZZ_SEED=n`) found the heap problem. Kernel stacks: deepest use 1.4 of 16 KiB.
  - The clock check failed 1 of 10 boots once: on an overloaded host a single byte write took up to 14 ms
    (measured), longer than a tick. Serial now sends 1 byte per lock and the check allows 3 attempts;
    a blocking kernel fails all three (checked). Idea for later: keep time from the CPU's cycle counter, so
    lost ticks do not matter.
  - `sysenter`, local descriptor table and global-translation changes cannot be proven on the Ryzen (AMD refuses
    `sysenter` anyway): check on the Dell.
  - Known limits: allocating or freeing many megabytes holds the heap lock with interrupts off.
- 2026-11-25 owner: Hydrogen will be installed only on the Ryzen desktop, no other PC is available (the Dell is
  gone). `make test-isolation`'s checks also pass with QEMU emulating an Intel CPU.
- **4.1 done (2026-11-25):** 25 deliberate breakages of the two parsers, all caught (one only after adding a test).
  Device registers are mapped in their own window at `0xffff_c000_0000_0000` (64-bit device addresses could have
  collided with other kernel regions in the direct map). Firmware tables are only read if inside the memory map.
- **4.2 done (2026-11-29):** `time::ticks()` comes from the TSC; `time::interrupts()` counts timer interrupts (the
  clock checks now compare those two). Screen log: `drivers/console.rs`, lines wrap to the top instead of scrolling
  (scrolling uncached graphics memory is slow). 8 deliberate breakages: 6 caught (one only after adding a check),
  one is a 0.1% error below what the tests can see, one changed nothing.
- **4.3 done (2026-11-29):** `drivers/xhci.rs` + `drivers/keyboard.rs` (keys queue for the shell). Polled by a "usb"
  kernel thread every 10 ms, started after the self-tests (they count threads and memory). Not yet: hubs, freeing a
  removed device's slot, interrupts (MSI). The firmware handoff cannot be tested in QEMU (no legacy capability):
  first real boot will tell.
  - 13 deliberate breakages: 11 caught (the port-bit rule only after moving it into the tested crate, because QEMU
    ignores port power). 2 that QEMU cannot show: skipping the packet-size update and asking for report instead of
    boot protocol; real keyboards may care.
- **4.4 done (2026-11-30):** `drivers/mouse.rs` keeps the pointer (starts in the middle, clamped to the screen); the
  compositor will draw it. QEMU's monitor turns any wheel amount into one step (not our bug). 4 deliberate breakages,
  all caught (the sign one only after the checker also compared the position at every click).
- **4.5 done (2026-11-30):** `drivers/{block,dma,virtio_blk,nvme}.rs`; one request at a time, polled. Real-PC build:
  `build/hydrogen-no-disks.iso` (feature `no-disks`). 10 deliberate breakages: 8 caught (ignoring device errors
  only after adding faulty disks via QEMU blkdebug), 1 changes nothing (ring slot index: every slot holds 0),
  1 only by unit tests (8 KiB sectors, which QEMU cannot make).
- **4.6 done (2026-12-03):** write path behind feature `disk-write` (VirtIO only; scratch marker "HYDROGEN SCRATCH
  DISK" in sector 0; sector 1 counts generations). 6 deliberate breakages, all caught ("past the end" only after
  counting device requests for refused writes, as for reads in 4.5). Found while testing: `abuse-test` used a fixed
  busy loop that took >10 s in QEMU without KVM (1 of 5 boots); now it loops by the clock (40 ms).
- **4.7 done (2026-12-05), Phase 4 complete in QEMU:** `pci::take` gives a device to one driver only; the boot
  ends with `drivers::overview()` and `phase 4 boot complete`. 8 deliberate breakages, all caught. Found while
  testing: an unplugged USB device's port stayed marked as in use, so a device plugged into the same port later
  was ignored (fixed, tested by `make test-roundup`); VirtIO disks were listed as "SCSI disk controller" (their
  class code), now "VirtIO disk". `test-pci-ports` timed out in 9 of 20 boots: on QEMU's old "pc" machine the
  firmware and Limine need ~21 s to read the ISO from the emulated IDE CD drive (q35: 1 s); the kernel itself was
  as fast as on q35 (measured), so that test now has 90 s. Known limit: a removed USB device's slot is not freed (64 plug-ins, then none).
- **5.1 done (2026-12-06):** system calls 6-8 (`memory_map`, `memory_unmap`, `memory_in_use`); programs pick
  addresses in their own 1 GiB region at 64 GiB, at most 128 MiB each, the kernel keeps 16 MiB; `libhydrogen` has a
  heap (the kernel's size-class heap from `hydrogen-mm`). `make test-user-memory` (program `memory-test`). 14
  deliberate breakages, all caught in the end. Found while testing: (1) the up-front "already mapped" check was
  redundant, the rollback already undoes half-done requests (check removed, an overlap at the end is tested now);
  (2) a real race: programs asking at the same moment could all pass the free-memory check and dig into the kernel's
  reserve together (fixed: memory being mapped counts as promised before the check); (3) the first reserve test
  could not see that, because programs still got clean "no memory" answers: the kernel now records the least free
  memory after every request, and five greedy copies (one 128 MiB request each, then retries) fill the machine to
  the reserve. Known limits: page tables of freed memory are kept until the program ends; one heap per program (no
  threads yet).
- **5.2 done (2026-12-07):** crate `hydrogen-fs`: `path` (strict: `/a/b`, no `//`, `.`, `..`, control
  characters; names ≤ 255 bytes, ≤ 32 deep), `tar` (POSIX ustar only; checksum, octal numbers, names, sizes,
  duplicates and file-vs-folder clashes checked before anything is used; links, devices, pax and GNU extensions
  refused), `ramfs` (files from the archive point into it, copied on first change; 64 MiB / 65,536 nodes limit in
  the kernel). The Makefile packs `apps/*` and `boot/files/` into `bootfiles.tar` (sorted, no owners or times),
  the only Limine module now; the kernel unpacks it into `/boot` and loads programs from `/boot/apps/`. Host test
  archive `crates/hydrogen-fs/testdata/sample.tar` made by GNU tar (incl. a >100-character path). 10 deliberate
  breakages, all caught. Known limit: the file system lock keeps interrupts off (fine for boot; 5.3 must not hold it
  for long copies).
- **5.3 done (2026-12-08):** `kernel/src/vfs.rs` — system calls 9-15: open (flags READ/WRITE/CREATE/TRUNCATE),
  close, read, write, seek, list (entry n of an open folder: kind, size, name), info. Each process has its own table
  (`Process.files`, at most 64, lowest free number reused, dropped with the process). Programs may write only under
  `/tmp`; `/boot` is read-only to them (decision #26). Data goes through a kernel buffer, at most 64 KiB per call, so
  the file system lock is never held while program memory is touched (`copy_to_user` added, refuses read-only
  pages). `RamFs` got stamps (a reused node number gets a new stamp; handles keep the stamp) and `entry(dir, n)`.
  `libhydrogen`: raw `sys::call`/`call4` are now `unsafe` (some calls write into program memory); safe `fs` module.
  Test program `file-test` (4 modes: everything, intruder, holder, stale). Found while testing: `open("")` said
  "bad address" (Rust's empty string points nowhere) — empty paths are now refused first. 18 deliberate
  breakages, all caught; fuzz (20,000 random programs, now also given the new call numbers) passed; test-all 614 s;
  KVM 6/6, TCG 3/3. Known limits: no remove/rename/mkdir for programs yet; no current folder (the shell keeps
  it); growing a big file copies it with interrupts off; `/tmp` holds at most what the 64 MiB file system limit allows.
- 2026-12-08 the owner said they don't know what we are doing or whether it is going well: explain progress in plain
  words (house comparison: foundation/walls/wiring done, now "moving in", decorating = Phase 6), with a screenshot,
  before technical detail. Keep reports short and plain.
- **5.4 done (2026-12-08):** `kernel/src/tty.rs` — call 16 puts program text on the screen (serial copy tagged
  `[name pid screen]`), call 17 waits for a typed line (kernel echoes, Backspace, other keys ignored, ≤ 255 chars,
  one reader at a time: `Busy` = -15; polls the key queue every 10 ms). Key presses now log to serial only
  (`klogln!`). Console: program rows (kernel lines start below an unfinished prompt), `erase_last`, `screen_rows`
  (reads every row back from the pixels). `libhydrogen::console` (`write`, `read_line`, `screen!`, `screenln!`).
  `typing` program: started after every boot ("type a line"), plus self-test modes. Found while testing: writing
  `""` hit the same "points nowhere" issue as 5.3; fixed in libhydrogen (empty text: nothing to send).
  13 deliberate breakages, all caught (after a first run that proved nothing, see the lesson below); fuzz passed;
  test-all 616 s; test-console KVM 6/6, TCG 3/3 (typed on QEMU's USB keyboard). Known limits: the reader polls
  every 10 ms (no wake-up on key yet); Backspace can't go back across a wrapped screen row; US layout only.
- Tests no longer depend on how slow `/mnt/c` is (measured 0.4 to 1.5 ms per byte, changes with what Windows does):
  logs go to `/tmp`; `make test-slow-serial` imitates a real 38400-baud port instead. `test-all` boots the normal
  ISO once (`test-selftests`), crash variants skip the self-tests: about 230 s instead of 310-385 s.
- 2026-11-25 owner asked to decode a Windows 11 ISO (`Windows 11/`, git-ignored, never commit) with REA and copy its
  features. Declined: no decompiling or copying of Windows code (license, and Hydrogen must stay original). Features
  are built from public documentation; the list is in ARCHITECTURE.md section 8.
- REA (reverse-engineering tool) is installed on the Ryzen outside the repo; not needed for Hydrogen.
- 2026-11-25 owner: "keep working each phase one by one with testing, finding issue, noticing, analyzing and fixing"
  (done: the rest of the approved Phase 3 plan; Phase 4 needs its own plan first), and wants Hydrogen to run on as
  many kinds of devices as possible. The three-screen design is settled; don't ask for more choices before Phase 6.
- VirtualBox was asked about (not installed on the Ryzen). SAFETY.md allows QEMU only, so using it needs the owner's OK.
- **5.5 done (2026-12-08):** `kernel/src/exec.rs` — call 18 spawn(path, args) loads the file through
  `vfs::load` (borrowed from the archive, or copied 64 KiB per lock from /tmp; ≤ 16 MiB) and starts it; call 19
  wait(child, out) writes kind (0 exited / 1 killed) and code. `proc`: `Family` (child→parent links, statuses,
  live count) replaces `EXITS`; a process that ends forgets its children (orphans' statuses are not kept);
  `enter_user` now also passes rsi/rdx (arguments' address and length). Limits: 32 programs, 4 KiB / 64
  arguments, 16 MiB kept for the kernel + 4 MiB room per spawn. New errors -16 BadFile, -17 NoSuchChild,
  -18 TooMany, -19 BadArgs. `libhydrogen`: `args()`, `process::{spawn, wait, pack_args, spawn_raw}`. Test
  program `spawn-test` (parent + roles: exit, check-args, crash, nest, orphan, hold, steal, …). Passed on its
  first run. 16 deliberate breakages, all caught.
  Found during the full suite: the Phase 4.2 clock self-test (interrupts blocked 300 ms) failed once in
  test-no-disks with "2 timer interrupts got through". A flaw in the test: it read the counter before blocking, so a
  normal tick could land in between when the host paused the CPU. Now it counts inside the blocked time and demands
  exactly 0 (stricter); a kernel that doesn't block interrupts is still caught.
- Lesson (5.5): writing Rust through Python heredocs, `'\0'` turned into a real 0 byte in the source; check new
  files with `grep -caP "\x00"` and write such characters with `chr(92)`.
- **5.6 done (2026-12-08):** `userspace/apps/src/bin/shell.rs` (built-ins + run programs; `split` handles
  quotes; `resolve` handles `.`/`..`), `kernel/src/session.rs` (starts the shell after boot instead of `typing`,
  again when it ends; in test builds dumps the screen rows to serial each time). Call 20 PROCESSES ("pid parent
  name" lines; `libhydrogen::process::list`). Form feed clears the console (`console::clear`). Exit-code-0 lines and
  program log lines are serial-only now (`klogln!`). `tools/sendkeys.py` turns text into QEMU sendkey commands
  (`<ret>`, `<bs>`); test-console now goes through the shell (`typing` is started from it). Passed on its first run.
  10 deliberate breakages, all caught, after one fix to the test: "clear does nothing" first slipped through,
  because the screen holds ~20 rows that wrap, so old text had scrolled away anyway. The test now also demands
  at most 6 rows on the screen after `clear` (4 normally).
  fuzz passed; test-all 691 s; test-shell KVM 6/6, TCG 3/3. Known limits: the console does not scroll (a full
  screen starts again at the top, a Phase 1 choice for speed on real graphics memory), which is confusing in a
  long shell session; no command history or Tab completion; no pipes or redirection; US keyboard layout only.
- **Scrolling (2026-12-09, owner's choice before 5.7):** `drivers/console.rs` keeps a character grid (static,
  160 x 256) and redraws only changed rows when everything moves up; `screen_rows` is now top to bottom.
  Self-test `screen scroll` (after preemption starts, it uses the clock check) prints rows + 5 lines and reads
  every row back. 5 deliberate breakages, all caught. `tools/test-boot.sh` got `AS_USB_STICK=1` (the ISO copied
  into a USB stick image on xHCI, no CD drive).
  test-all 798 s; boot test KVM 5/5; USB stick image in software emulation 3/3.
- Lesson (5.6): the Bash tool halves backslashes inside heredocs, so `\n`, `\0`, `\x0c` in Python patch
  scripts became real control characters. Write anything with backslashes using the Write/Edit tools, or build it
  with `chr(92)` in Python; check with `grep -caP` for 0 and form-feed bytes.
- Lesson (5.4): breakage scripts must name their backup copies by full path. Two files called `console.rs` once
  overwrote each other's backups; every build failed (so that run proved nothing) and the restore put the kernel's
  file into libhydrogen. Always check that a breakage run built at all before trusting "caught".
- Lesson: very long Bash commands fail on Windows (nothing runs); write files with the Write tool.
- Lesson: passing `$?`/`|`/quotes through `tools/wsl.ps1` gets mangled by PowerShell; put
  multi-part commands in a script (e.g. `build/run-test-all.sh`, not committed) and run that.
- **5.7 Disks: partitions + FAT32, read-only (2026-12-10, cloud session from the owner's phone):**
  `crates/hydrogen-fs/src/{part,fat,fat_tests}.rs`, `kernel/src/mounts.rs`, disk paths in `vfs.rs` (`Place::Memory`
  / `Place::Disk` in open files), `block::geometry`/`read_bytes`, error -20 `DiskError` (shell: "the disk could
  not be read (damaged?)"). Test disks: `tools/make-fat-disk.py` (mtools; `tree`, `disk --layout gpt|mbr|whole
  --damage loop|cut|free:PATH`, `garbage`, `expect`); `tools/check-fat.py` compares the boot listing with the
  tree. `make test-fat` passed; regressions (unit, selftests, shell, disk, no-disks, files, spawn) passed.
  6 deliberate breakages, each caught on its own (short names only, 4K-sector disks skipped, disk paths not
  routed, programs not loadable from disk, one byte flipped, boot signature unchecked). test-fat 4/4 (TCG).
  Known limits: a chain that loops back inside a file is not noticed (data repeats, but reads stay bounded by
  the file size); only the primary GPT is read; the mount lock is a spin lock held during disk reads; mounts
  are fixed at boot (no hot-plug); names are compared ASCII case-insensitively only.
- Lesson (5.7): a breakage script must restore files with a NEW time stamp (`shutil.copy` + `os.utime`, never
  `copy2`/`cp -p`): with the old time stamp cargo kept the broken build, so later breakages ran on top of earlier
  ones and their "caught" proved nothing. Caught by repeating the real test afterwards (it failed); redone clean.
- Full run in the cloud (2026-12-10, owner's request, every test target one by one, TCG, 929 s): 32 of 33 passed.
  test-clock-fallback cannot run there (`-cpu host` needs KVM); the same check with `-cpu max,-hypervisor,-invtsc`
  passed (fallback warning shown, clock self-test skipped, 0 wrong results).
- Cloud environment: QEMU 10.2.1 built from source there (distro 8.2 named some CPU faults differently and the
  isolation self-test stopped the boot). See SAFETY.md "Cloud sessions".

## 7. What's next

1. **Phase 5 — usable system** (`docs/PHASE5_PLAN.md`, approved 2026-12-06 with the recommended choices):
   5.1-5.7 done, screen scrolling done. Next 5.8 (FAT32 writing, QEMU test build only), then 5.9 round-up.
2. **USB stick boot:** the owner has a USB stick ready (it showed up as D: on Windows; Claude must not touch
   it). Steps for the owner: `docs/USB_BOOT.md` (Rufus, DD image mode, `build/hydrogen-no-disks.iso`, UEFI boot
   menu). `make test-usb-stick` checks that image boots from a USB stick image in QEMU. Waiting for the owner's
   photo and the PC's make and model; on the main desktop SAFETY.md 4b still applies (backup, recovery USB, OK).
3. **First boot on the owner's desktop** from a USB stick with `build/hydrogen-no-disks.iso` (SAFETY.md 4b); needs
   the owner's OK, a backup, a recovery USB and a spare stick. Phase 4 is done in QEMU, so this is the moment to
   find out what the real PC does differently (xHCI handoff, its USB keyboard and mouse, timer).
4. Later: file system + shell → **compositor and
   the three home screens (Phase 6)** → networking → USB/audio/NVMe → security.

## 8. Still open (ask the owner)

_Answered 2026-11-23: name = **Hydrogen**; Windows features = **all** (map in ARCHITECTURE.md §8);
chose Phase 3 over the laptop USB boot for now. Phase 3 plan proposed in `docs/PHASE3_PLAN.md`._

- Visual details: not a question any more (owner, 2026-11-25) — use what the Design Lab shows now; the owner
  checks screenshots of all three screens in Phase 6.
- First real boot on the owner's desktop (SAFETY.md 4b): OK, backup, recovery USB, spare USB stick.
- A separate disk for installing Hydrogen later.
- Branch `claude/modest-carson-aetal7` on GitHub: an older parallel version of step 3.1 by another Claude session,
  superseded; delete it or keep it?
