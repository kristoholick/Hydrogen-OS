# Hydrogen visual checks

The [three original screenshots](../../docs/DESIGN_SYSTEM.md#visual-acceptance) are the
reference. The lab run checks the browser prototype. The QEMU run checks actual OS frames
once the compositor exists. Keep the two sets of results separate.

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
and runs host checks for layout, font rendering and QOI round trips. The separate
Rust workspace leaves the kernel and userspace dependency graphs unchanged.
The 11 static TTFs under `build/visual/fonts/` are local test inputs. Before shipping
fonts in an OS image, include their licenses and check the required language coverage.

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

The current shell can exercise the QEMU framebuffer and screenshot path at reference
size. Run the following after building the normal test ISO. For the performance
resolution, use 1920 and 1080 with a separate output directory.

```powershell
.\tools\wsl.ps1 make test *> build/visual/boot.log
.\tools\wsl.ps1 "QEMU_EXTRA='-vga none -device VGA,xres=1600,yres=1000' bash tools/test-boot.sh build/hydrogen.iso build/visual/edid 'framebuffer: 1600x1000'" *> build/visual/edid.log
```

When the OS home screens are working, capture them at the same state and resolution.
Save fresh QEMU frames as `build/visual/qemu/theatre.png`, `aether.png` and `keep.png`.
Run the following to compare those files without launching a browser.

```powershell
npm.cmd --prefix tools/visual run qemu *> build/visual/qemu.log
```

Check the exit code and log. Missing inputs, changed reference hashes, incorrect
dimensions or any unequal RGBA pixel fail the check. Each `*-diff.png` highlights
differences in red. The pixel comparison includes anti-aliased edges.
Show all three comparisons to the owner before visual sign-off.
