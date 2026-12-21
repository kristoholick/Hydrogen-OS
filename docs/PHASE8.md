# Phase 8 · Hardware and virtual installation

The target is the ASRock B450 Pro4 R2.0 with a Ryzen 5 5600G, Radeon integrated
graphics, 16 GB RAM and a 1920×1080 display. All Phase 8 runs so far used QEMU
on that host. Hardware confirmation is still open in the [device matrix](HARDWARE_MATRIX.md).

## Choose the image

| Local file | Purpose | Storage access in Hydrogen |
|---|---|---|
| `build/hydrogen.iso` | Combined desktop and shell for QEMU | Read-only VirtIO, NVMe and SATA |
| `build/pc/hydrogen-no-disks.iso` | 1080p desktop for the owner’s PC test | All disk drivers compiled out |
| `build/hydrogen-no-disks.iso` | Shell-only diagnostic build | All disk drivers compiled out |
| `build/hydrogen-installed.img` | New 128 MiB GPT virtual disk for QEMU | Same kernel as the combined desktop |

Each release image has a SHA-256 file beside it. The root-level ISO from the
earlier hardware trial predates Phase 8. Use the full paths above.

The desktop build starts in Aether. Press Q and E to switch realms or F to
open the Archive. F12 exits to the shell. Type `tone` to play a quiet 500 Hz
stereo signal or `net` to request an IPv4 lease. Network access is on demand.
The interactive QEMU launcher uses PulseAudio when the WSLg server is available.
Use `AUDIO_BACKEND=none` for a silent session.

## Repeat the tests

Start with [the prepared artwork and WSL toolchain](NETWORK.md#build-from-a-prepared-checkout).
Run each command from the checkout in PowerShell, checking its result before
continuing. Run the suites sequentially because they share virtual FAT images.
Record the output under `build/phase8/`. The boot harnesses save serial logs,
QEMU logs and screenshots under `build/`.

```powershell
.\tools\wsl.ps1 make iso
.\tools\wsl.ps1 make pc-iso
.\tools\wsl.ps1 make test-all
.\tools\wsl.ps1 make test-iso
node tools/visual/check.mjs qemu
node tools/visual/check.mjs sizes
.\tools\wsl.ps1 make test-pc
.\tools\wsl.ps1 make test-gamepad
.\tools\wsl.ps1 make test-hda
.\tools\wsl.ps1 make test-ahci
```

To create a **new virtual disk**, run `.\tools\wsl.ps1 make install-virtual`
once. The installer accepts no destination arguments. It checks the source ISO,
builds the two GPT headers and a FAT32 EFI system partition, reads each file
back and uses exclusive creation for both the final image and checksum.
Existing files are refused. Use `.\tools\wsl.ps1 make test-installed` to boot
that disk alone via VirtIO and verify the checksum before and after.

The installer uses 1 KiB clusters. With 512-byte clusters, firmware booted
successfully but Hydrogen refused to index the large archive. The larger
clusters keep the image within the 131,072-cluster validation limit.

## What the tests prove

- **PC profile.** The boot test uses six virtual cores with two threads each,
  512 MiB of guest memory, a read-only virtual USB stick, a blank virtual
  NVMe drive and no CD drive. Hydrogen detects 12 logical CPUs and leaves the
  disk controllers unclaimed. The kernel currently schedules on one CPU.
  Rendering uses the firmware framebuffer. There is no Radeon acceleration.
- **Graphics.** Transitions present visible source strips directly and refresh
  the cursor shadow once. This removes one 8,294,400-byte surface and 25 full
  staging copies per 26-frame 1080p transition. The desktop uses the same
  approved artwork. The full build skips the diagnostic disk fingerprint sweep.
- **Ethernet.** The isolated peer checks DHCP, DNS, HTTP, failed lookups, timeouts
  and reconnects on VirtIO-net, e1000 and RTL8139 C+. The experimental RTL8168
  path uses firmware PHY settings. QEMU covers the common descriptor logic.
  Physical link negotiation on the target controller remains unverified.
- **Audio.** System call 32 plays one bounded buffer of 48 kHz signed 16-bit
  stereo PCM. `libhydrogen::play_pcm` accepts 8,192 to 192,000 bytes aligned
  to 128 bytes. DMA pages are allocated on first use and reused. Silent
  descriptors let buffered samples drain before the stream stops. The test
  checks two recorded tones for pitch, level and equal channels. The physical
  ALC892 pin routing and speakers still need checking.
- **Gamepad.** A private socket pair simulates a single-report USB HID gamepad
  through xHCI. X/Y axes and the hat generate direction keys. Buttons 1–6
  map to Enter, Escape, Backspace, Space, Page Up and Page Down. Held buttons
  emit one press. Input is desktop-only. Proprietary protocols, multiple input
  report IDs and USB hubs are outside this implementation.
- **SATA.** Only ATA IDENTIFY and READ DMA EXT are issued. A virtual ICH9
  controller reads a FAT32 program, rejects cyclic chains and invalid GPT
  headers, and leaves the backing files unchanged. QEMU uses disposable
  overlays for the emulated SATA disks. Both GPT copies in the broken fixture
  are damaged to prevent firmware from repairing the test case.

## Physical verification

Only the owner prepares and boots a physical USB stick under the
[desktop safeguards](SAFETY.md#4b-the-owners-desktop-target-machine-since-2026-11-25).
See [USB boot](USB_BOOT.md) for the one-time boot procedure. Check the display,
USB input, `tone` and wired `net`. Record the last visible screen if startup
stops. The virtual installer has no physical installation path. Installing on
the Windows drive is prohibited.

## Engineering references

Register layouts and protocol checks used the [Intel AHCI specification](https://www.intel.com/content/dam/www/public/us/en/documents/technical-specifications/serial-ata-ahci-spec-rev1-3-1.pdf),
[Intel HDA specification](https://www.intel.cn/content/dam/www/public/us/en/documents/product-specifications/high-definition-audio-specification.pdf),
[USB-IF HID documents](https://usb.org/hid) and [USB redirection protocol](https://github.com/SPICEorg/usbredir/blob/master/usb-redirection-protocol.txt).
The [QEMU RTL8139 model](https://github.com/qemu/qemu/blob/master/hw/net/rtl8139.c)
and [Realtek register definitions](https://github.com/torvalds/linux/blob/master/drivers/net/ethernet/realtek/r8169_main.c)
helped distinguish the two Realtek paths.
