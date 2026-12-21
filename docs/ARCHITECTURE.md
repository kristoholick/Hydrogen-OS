# Architecture

## 1. Planned layers
```
┌──────────────────────────────────────────────────────────────┐
│ REALMS (shells)   Theatre (left) · Aether (center) · Keep (right) │
│ APPS              written once, rendered by any realm         │
├──────────────────────────────────────────────────────────────┤
│ USERSPACE         compositor · libsigil-ui · init · services  │
│                   shell · network manager · (later) drivers   │
├────────────────────────── syscalls / IPC ────────────────────┤
│ KERNEL (ring 0)   scheduler · processes · IPC · VMM/PMM/heap  │
│                   VFS · net (smoltcp) · driver framework      │
├──────────────────────────────────────────────────────────────┤
│ HAL               x86_64: GDT/IDT/APIC/HPET/TSC · paging      │
│                   PCIe · ACPI (uACPI) · MMIO · DMA            │
├──────────────────────────────────────────────────────────────┤
│ HARDWARE          QEMU virtual devices first, then real PCs   │
└──────────────────────────────────────────────────────────────┘
```

## 2. Kernel
- **Language:** Rust `no_std`, target `x86_64-unknown-none`, nightly pinned via `rust-toolchain.toml`.
- **Style:** modular monolithic. Each driver sits behind a trait (`BlockDevice`, `NetDevice`,
  `InputDevice`, `Display`) so it can later move to userspace (Redox model) without rewriting.
- **Boot:** UEFI → Limine → kernel ELF in the higher half. Limine hands over memory map,
  framebuffer (GOP), RSDP, SMP cores, and modules (initrd, fonts, wallpapers).
- **Memory:** bitmap/buddy physical allocator → 4-level paging → slab heap (`GlobalAlloc`).
- **Unsafe policy:** all `unsafe` lives in `arch/` and `drivers/*/hw.rs`; each block has a
  `// SAFETY:` comment.

### Phase 5 implementation

Limine loads the kernel and one `bootfiles.tar` module. The kernel checks the archive
before publishing its contents under `/boot`. Programs have read-only access there.
They can create files under `/tmp`, which lives in RAM and starts empty after a reboot.

The kernel starts `/boot/apps/shell` in ring 3. It reports `phase 5 boot complete`
after the first successful launch. The shell handles relative paths, quotes and built-in
commands. It starts other programs by passing an absolute path and UTF-8 arguments to
`spawn`. The session thread waits for the shell and restarts it on exit. It stops after
three consecutive exits within two seconds of each launch.

| Component | Where to look | Responsibility |
|---|---|---|
| Program runtime | `userspace/libhydrogen/src/` | Heap, file handles, console, arguments and process calls |
| Process lifetime | `kernel/src/exec.rs`, `kernel/src/proc/` | Validate arguments, load ELF files and retain exit status until the parent waits or exits |
| File interface | `kernel/src/vfs.rs`, `kernel/src/mounts.rs` | Route paths to RamFS or FAT32, check each process's handles and copy data in chunks of up to 64 KiB |
| File formats | `crates/hydrogen-fs/src/` | Validate paths, tar archives, MBR/GPT partitions and FAT32 directory and file chains |
| Storage | `kernel/src/drivers/block.rs` | Check sector bounds before dispatch to VirtIO or NVMe |

The normal kernel mounts supported FAT32 partitions read-only at `/disk0`, `/disk1`,
and so on. The `no-disks` build excludes the storage drivers. Only the QEMU
`disk-write` build includes FAT32 edits, limited to marked writable VirtIO images.
See [the safety rules](SAFETY.md) for the exact restrictions.

### Phase 7 networking

The combined kernel uses one VirtIO-net or e1000 adapter. The driver supplies
Ethernet frames to smoltcp. A request for network access starts DHCP and a
maintenance thread. Calls 26–31 expose the IPv4 lease, DNS lookup and outgoing
TCP streams to userspace. Each stream belongs to one process and closes on exit.
See [networking and the combined ISO](NETWORK.md) for limits and tests.

### Phase 8 hardware

The full build adds SATA reads through AHCI. The desktop build with
`full,no-disks` omits the block layer and all three disk drivers. HDA output
uses call 32 for bounded 48 kHz stereo PCM. HID gamepad reports go to the
active desktop only. The [Phase 8 guide](PHASE8.md) explains the supported
devices, virtual installer and physical validation still needed.

## 3. Directory plan (created as phases need it, not all at once)
```
kernel/src/{arch/x86_64, mm, interrupts, sched, proc, syscall, ipc, drivers, fs, net, main.rs}
userspace/{libsigil-ui, compositor, init, shell, apps/*}
assets/{fonts, wallpapers, sigils, sfx}
tools/{build, run-qemu, test-visual-boot}
design-lab/   (browser prototype; never shipped in the OS)
```

## 4. Graphics and compositor (userspace)
### Phase 6 implementation
The desktop ISO adds a kernel-launched user process at `/boot/ui/desktop`. It owns
display syscalls 23 (dimensions), 24 (pop a USB input event) and 25 (present a
BGRX rectangle with source stride). The kernel validates the entire source range
before the first write and copies page by page. User space receives no physical
framebuffer mapping. On exit or launch failure, the session restores the console.

The combined ISO shares one executable and font set across three resolutions.
The desktop selects the matching assets using the framebuffer dimensions. It
returns to the shell if the firmware selects an unsupported size.

The build exports separate art and control layers from the Design Lab at each
supported size. Baked pixels include shadows, glass and fixed home labels. The
native compositor reads QOI layers, draws changing data with taffy, tiny-skia and
fontdue, and submits changed bands or cursor rectangles. Switching realms presents
two strips directly from the existing surfaces and refreshes the cursor shadow
once at the end of the transition. The Archive uses one directory model with
three layouts, preserving the path and selection across switches. The [guide](../tools/visual/README.md)
lists tested inputs, capture states and limitations.

### Graphics goals
- Draws to the GOP linear framebuffer (later VirtIO-GPU).
- CPU compositor with **dirty-rectangle** tracking and SIMD (SSE2/AVX2) blits.
- **Live blur is too expensive on CPU.** Each wallpaper is pre-baked into three buffers
  at load: sharp, smoked-glass (blurred + darkened), and monochrome (for the Keep's pause/ink look).
  Glass panels sample the pre-blurred buffer — looks like live blur over a static backdrop.
- Libraries: **taffy** (flex/grid layout), **tiny-skia** (anti-aliased vector), **fontdue**
  (glyph raster + cache), **QOI** decoder.
- Target: 60 FPS at 1920×1080 on the host laptop's CPU class.

## 5. App model — the key idea
Apps are **not** written three times. An app publishes:
- a **content tree** (lists, grids, media, text, forms)
- a set of **actions** (open, delete, share, …) with semantic roles
- optional **hero art** (used by Theatre) and a **sigil** (icon, used by the Keep)

Each realm is a renderer for that same description:
| | Theatre | Aether | Keep |
|---|---|---|---|
| Chrome | none; quiet top status line | detached floating pills | ink-brush panel + gold hairline frame |
| Actions | button prompts at bottom (gamepad glyphs) | pill toolbar orbiting the window | radial wheel + footer prompts |
| Lists | big card rows | glass list | parchment/ledger list |

## 6. Unified input action bus
Keyboard, mouse, touchpad and gamepad → one stream of actions:
`NAV_UP/DOWN/LEFT/RIGHT, CONFIRM, BACK, REALM_PREV, REALM_NEXT, HOLD_RADIAL, INSPECT, MENU`.
Pointer events pass through for mouse-first realms (Aether).

## 7. Hardware strategy
1. QEMU virtual devices (VirtIO blk/net/gpu/input, PS/2, AHCI, NVMe, xHCI, e1000, HDA).
2. Owner's desktop (see HARDWARE_MATRIX.md). Hard parts: USB Wi-Fi without documentation, Radeon acceleration.
3. Common devices on other PCs.
4. Long term: a LinuxKPI-style compatibility shim (as FreeBSD does) to reuse Linux GPU/Wi-Fi drivers.

## 8. Windows 11 feature parity
Owner's goal (2026-11-23): **equivalents of all everyday Windows 11 features.** We build our own
versions; running native Windows `.exe` software is out of scope (Wine-scale project).
Order follows the roadmap — each feature needs the layers under it first:

| Windows 11 feature | Hydrogen equivalent | Phase |
|---|---|---|
| Multitasking, Task Manager | scheduler + processes; **Astrolabe** (system monitor) | 3 → 6 |
| Device Manager, drivers, plug-and-play | PCIe/ACPI device tree, driver framework | 4, 8 |
| File Explorer, search, zip | VFS + **The Archive** (map in the Keep, lists elsewhere) | 5 → 6 |
| Terminal / PowerShell | **The Forge** + shell | 5 |
| Desktop, Start menu, taskbar, Snap layouts, virtual desktops | the three realms (Theatre / Aether / Keep), radial wheel, Satchel | 6 |
| Notifications, Action Center, quick settings | wax-seal letters (Keep), pills (Aether), status line (Theatre) | 6 |
| Settings app | **Codex** (skill tree in the Keep) | 6 |
| Lock screen, sign-in, user accounts | session manager + per-user home | 6, 9 |
| Wi-Fi, Ethernet, Bluetooth | network stack (smoltcp); Wi-Fi/BT drivers are long-term | 7, 8+ |
| Web browser (Edge) | port of an existing engine (later decision) | 7+ |
| Sound, volume mixer | HDA audio + mixer; **The Bard** | 8 |
| USB, printers, game controllers | xHCI + HID; printing much later | 8+ |
| Photos, Media Player, Clock, Notepad, Mail | Lanternlight, Moving Pictures, Hourglass, Chronicle, Ravenpost | 6+ |
| Microsoft Store | **The Market** (package manager) | 6+ |
| Windows Update | signed updates | 9 |
| Windows Security, firewall, BitLocker | permissions, sandboxing, firewall, disk encryption | 9 |
| Sleep / hibernate, battery | ACPI power management | 8+ |
| OneDrive, Copilot, Phone Link | cloud/AI features — much later, after networking | 9+ |

