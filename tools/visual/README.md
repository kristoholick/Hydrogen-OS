# Hydrogen visual checks

The [three original screenshots](../../docs/DESIGN_SYSTEM.md#visual-acceptance) are the
reference. Open the [local review](../../docs/phase6-review.html) to compare them with
the QEMU captures, inspect differences or see the same live directory in three layouts.
The browser prototype and the OS are checked separately.

## Setup on the Windows development PC

Run from the repository root with Node, Python and the existing WSL Rust environment.
Setup downloads a pinned Chrome for Testing headless shell for Windows x64, local npm
dependencies, Python packages and Google Fonts. The browser archive and five Latin
WOFF2 files are SHA-256 checked. The browser and fonts stay under `build/visual/`.
Use this browser only for the local prototype. No system fonts or extensions are needed.

```powershell
New-Item -ItemType Directory -Force build/visual | Out-Null
.\tools\visual\setup.ps1 *> build/visual/setup.log
```

Setup runs the visual tests, builds the graphics libraries for `x86_64-unknown-none`
and runs host checks for layout, font rendering and QOI round trips. The desktop
ships three of the 11 tested Latin font variants (Inter, Cinzel and EB Garamond)
with their OFL licenses in `/boot/ui/licenses`.

## Run the OS

From the prepared checkout, use PowerShell in the repository root.

```powershell
.\tools\visual\desktop.ps1 -Run
```

This builds `build/desktop-1600x1000.iso` and opens QEMU with emulated USB
input. Close the window to quit. The interactive run has a 30 minute timeout.
The separate `make shell-iso` recovery image opens the shell. A single-size desktop
build requires its matching framebuffer. The [combined ISO](../../docs/NETWORK.md)
contains all three packs and selects one at startup. Unsupported sizes return to the shell.

| Control | Action |
|---|---|
| Q / E, Page Up / Page Down or the top navigation | Switch realms. Page keys also work during text entry. |
| Arrows and Enter | Select and open. In Aether the play button toggles its visual state. |
| F, Backspace | Open The Archive, go up a directory or leave a file preview |
| Z / C in The Keep | Cycle through Satchel, Archive and Codex |
| Hold Tab or right mouse in The Keep | Select a Quick Rite with arrows or the pointer. Release to invoke. |
| T, Escape | Show controls, close an app or cancel the wheel |
| F12 or The Forge | Return to the text shell |

The Archive reads the real VFS and previews up to 1024 bytes. Chronicle saves
one short note with Enter in `/tmp/note.txt` until reboot. Astrolabe lists
processes and Hourglass displays uptime. Other cards and settings include
previews. Press F12 for the network client. Audio playback, power control, session
lock, gamepad and touch input remain future work.

## Build and test the desktop

```powershell
.\tools\visual\desktop.ps1 -Bake
.\tools\visual\desktop.ps1 -Size 1280x800 -Bake
.\tools\visual\desktop.ps1 -Size 1920x1080 -Bake
node tools/visual/check.mjs sizes *> build/visual/sizes.log
.\tools\wsl.ps1 make test-desktop-fallback *> build/visual/fallback.log
```

The helper calls `node tools/visual/bake.mjs 1600 1000` and WSL
`make pack-ui SIZE=1600x1000` for the reference size, then runs
`make test-desktop SIZE=1600x1000`. Omit `-Bake` to reuse packed assets.
Repeat the export after changing fonts, layer definitions or the prototype.
Build and test logs are under `build/visual/`.

The export renders the original Design Lab elements with the pinned browser and
records each element group's contribution and hit boxes. It never reads the
reference PNGs. The guest composites 83 QOI layers across the available states.
The browser runs only on the build host. Clocks, weather, library content, home
typography and lighting use the locked example states. The exact match applies
to those three home states. Other interactive states and animation timing,
including pointer parallax, are outside that comparison.

## Repeat a comparison

```powershell
npm.cmd --prefix tools/visual test *> build/visual/lab.log
```

This runs the checker tests and renders each realm from the Design Lab source at
1600×1000, device scale 1. The capture uses local fonts and software rendering with
partial rasterization disabled. Theatre shows 12:06 am at 599.97 ms into the zoom.
Aether opens the library with the pointer still. The Keep shows 12:10 am with
the notification fully visible. These settings affect only the test browser.
Find the PNGs and difference overlays in `build/visual/lab/`.

## OS verification

`boot.py` uses QMP to send USB input and capture actual QEMU frames. Tests
cover navigation, file preview, selection and note retention across switches,
the wheel, mouse, shell recovery and shell readback. Each of 13 switches
at 1080p must average at least 60 FPS. The metric is completed submissions
per second from the first frame to the last, including pacing. It excludes
preparation before the first frame and cannot measure monitor refresh.
Run performance tests alone. Host contention can delay individual copies.
The fallback test boots the 1600×1000 pack at 1280×800 and requires a working shell.
The reference run also cycles through every card, album and occupied Satchel slot.

The locked-size captures are under `build/visual/qemu/`. Larger and smaller
builds have size-suffixed directories. The `sizes` command checks them against
fresh lab renders at the corresponding native dimensions.

```powershell
npm.cmd --prefix tools/visual run qemu *> build/visual/qemu.log
node tools/visual/check.mjs qemu --record *> build/visual/record.log
```

Check the exit code and log. Missing inputs, changed reference hashes, incorrect
dimensions or any unequal RGBA pixel fail the check. Each `*-diff.png` highlights
differences in red. The pixel comparison includes anti-aliased edges.
Only use `--record` to refresh the local review after a passing desktop test.
It writes to `docs/screenshots/phase6/` and leaves the originals unchanged.
Show all three comparisons to the owner before visual sign-off.
