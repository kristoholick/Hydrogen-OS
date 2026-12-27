# Hardware compatibility matrix

Levels: **Detected** (IDs read) → **Initialized** → **Working** (tested end-to-end) → **Accelerated**.
Nothing is marked above "Not started" until it has been tested.

## Virtual (QEMU)
| Device | Status |
|---|---|
| UEFI GOP framebuffer | **Working** — 1280×800×32 via Limine, QEMU std VGA + OVMF (Phase 1, 2026-11-22) |
| COM1 serial | **Working** — 16550 output, 38400 8N1 (Phase 1, 2026-11-22) |
| Local APIC + timer | **Working** — xAPIC mode, periodic 100 Hz, PIT-calibrated, RTC-verified (Phase 2) |
| 8259 PIC | **Working** — remapped and masked (Phase 2) |
| PIT channel 2 | **Working** — one-shot calibration only (Phase 2) |
| CPU protections NX, SMEP, SMAP, UMIP | **Working** — KVM on Ryzen 5 5600G and QEMU TCG; SMAP/SMEP proven by fault tests (Phase 3.5) |
| CPU cycle counter (TSC) | **Working** — steady clock in QEMU (KVM and TCG); fallback to interrupts tested with the counter hidden (Phase 4.2) |
| CMOS RTC | **Working** — seconds register read (Phase 2) |
| PS/2 keyboard / mouse | Not started |
| VirtIO blk | **Working** in QEMU. Read-only by default, scratch writes in the separate test build (Phases 4.6 and 5.8) |
| VirtIO net | **Working** in QEMU via modern PCI. DHCP, DNS, TCP, HTTP, timeout and recovery tested on the combined ISO. |
| VirtIO input / gpu | Not started |
| NVMe (emulated) | **Working** in QEMU, read-only, 512- and 4096-byte sectors (Phase 4.5) |
| FAT32 on virtual disks | **Working** read-only in QEMU on VirtIO (MBR, 512-byte sectors) and NVMe (GPT, 4096-byte sectors), including launching an ELF from each volume (Phase 5.7, 2026-12-16) |
| FAT32 scratch edits | **Working** in the QEMU `disk-write` build on marked VirtIO GPT images with 512-byte sectors. Reboot and mtools read-back tested (Phase 5.8, 2026-12-17) |
| AHCI (emulated) | **Working** read-only on ICH9. SATA FAT32 execution, cyclic FAT and damaged GPT tested. |
| xHCI USB | **Working** in QEMU (qemu-xhci, nec-usb-xhci): keyboards at full and high speed, hot-plug (Phase 4.3); interrupts by MSI-X and MSI (2026-12-27) |
| USB keyboard (boot protocol) | **Working** in QEMU (usb-kbd) |
| USB mouse (boot protocol) | **Working** in QEMU (usb-mouse), full and high speed |
| e1000 | **Working** in QEMU with emulated 82540EM. DHCP, DNS, TCP, HTTP, timeout and recovery tested on the combined ISO. |
| Intel HDA | **Working** with ICH9 and hda-output in QEMU. Recorded two 500 Hz stereo tones at 48 kHz. |
| Realtek RTL8139 C+ | **Working** with DHCP, DNS, HTTP, timeout and reconnect tests. |
| USB HID gamepad | **Working** with a synthetic single-report HID controller through xHCI. Hot-plug, navigation, confirmation and removal tested. |
| Virtual installation | **Working** in QEMU on a new 128 MiB GPT disk with a FAT32 EFI partition. |

## Target PC — owner's desktop (from read-only check, 2026-11-25)
**First real boot 2026-12-11** (owner, USB stick written with Rufus in DD mode, `hydrogen-no-disks.iso` of
commit 9107cc1): Limine started from the F11 menu ("UEFI: USB Disk 2.0, Partition 2") and the kernel ran its
self-tests up to "clock kept time while printing", which failed ("something stops the clock": 15 ticks counted,
34 real). Cause: screen memory was uncached and the new scrolling redrew the whole screen with interrupts off
(about 55 ms per line). Fixed the same week (write-combining + row-by-row redraw); needs a second real boot.
USB, keyboard and mouse were never reached (they start after the self-tests).
| Component | Known | Status | Notes |
|---|---|---|---|
| Board / firmware | ASRock B450 Pro4 R2.0, AMI UEFI P5.00, Secure Boot off | **Boots** (Limine, UEFI, from USB) | 2026-12-11 |
| CPU | AMD Ryzen 5 5600G (6C/12T) | **Initialized** | ACPI found 12 CPUs; SMEP, SMAP, UMIP on; cycle counter steady, 3900 MHz |
| Interrupts / timer | xAPIC, 2 I/O APICs | **Initialized** | APIC timer 6250 ticks/ms, 100 Hz, RTC check passed |
| GPU | AMD Radeon (integrated), 1920x1080 | **Detected** (framebuffer used) | firmware framebuffer works but was very slow (uncached); acceleration is long-term |
| RAM | 16 GB | **Initialized** | 15636 MiB usable, 60 map entries |
| PCI | 38 devices (PCIe configuration space) | **Detected** | full list in the owner's photo, 2026-12-11 |
| Disk | Crucial P3 500 GB, NVMe — the only disk, holds Windows | Not started | **read-only driver only**; see SAFETY.md 4b |
| SATA | AHCI controllers (AMD + ASMedia), nothing attached | Untested | Excluded from the PC test ISO |
| USB | AMD xHCI controllers | Not started | needed first: keyboard and mouse are USB |
| Keyboard / mouse | USB | Not started | needs xHCI + USB HID |
| Serial | COM1 reported by the firmware | Not started | may need a header cable |
| Ethernet | Realtek RTL8168 family | Untested | Experimental driver, needs physical link and DHCP tests |
| Wi-Fi / Bluetooth | AIC8800D80 (USB) | Not started | very hard: no public documentation known to us |
| Audio | Realtek ALC892 codec (HDA) | Untested | Analogue route discovery implemented. Check with `tone` |

## Former laptop — Dell Latitude 3400 (from read-only check, 2026-11-22; no longer available)
| Component | Known | Status | Notes |
|---|---|---|---|
| CPU | Intel Core i5-8265U (Whiskey Lake, 4C/8T) | Not started | x86-64, AVX2 available |
| GPU | Intel UHD 620 | Not started | GOP framebuffer first; acceleration is long-term |
| RAM | 16 GB | Not started | |
| Storage | TBD (likely NVMe or SATA SSD) | Not started | **read-only drivers only** on bare metal |
| Touchpad | TBD (likely I2C-HID) | Not started | hard: needs I2C + ACPI + HID |
| Keyboard | TBD (likely PS/2-compatible via EC) | Not started | |
| Wi-Fi | TBD | Not started | very hard: chipset firmware + 802.11 stack |
| Ethernet | TBD | Not started | |
| Audio | TBD (likely Intel HDA + Realtek codec) | Not started | |
