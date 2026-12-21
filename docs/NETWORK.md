# Phase 7 · Networking and the combined ISO

## Boot in QEMU

The x86-64 UEFI image is `build/hydrogen.iso`. The build also writes
`build/hydrogen.iso.sha256`. Use the existing WSL2 Ubuntu toolchain from
PowerShell in the project root. Keep the keyboard and mouse virtual.

```powershell
.\tools\wsl.ps1 "sha256sum -c build/hydrogen.iso.sha256"
.\tools\wsl.ps1 make run-iso SIZE=1920x1080
```

QEMU uses KVM when available, 512 MiB of guest RAM, the in-memory OVMF firmware
and an emulated VirtIO network adapter with user-mode NAT. There are no incoming
port forwards. Close QEMU to quit. The interactive run times out after 30 minutes.
The ISO was tested in QEMU as a CD and as read-only emulated USB storage. It
includes read-only VirtIO block, NVMe and AHCI drivers. Keep the separate
[hardware boot procedure](USB_BOOT.md) and its no-disk-driver image for the owner.

The desktop chooses its native assets at startup. The supported framebuffers
are 1280×800, 1600×1000 and 1920×1080. An unsupported framebuffer opens
the shell. The 1600×1000 home states are the [approved originals](DESIGN_SYSTEM.md#visual-acceptance).
The boot archive shares the font files, app binaries and licenses. The desktop
decodes only the selected size. The full kernel keeps the early memory checks
and skips the long diagnostic process suite. Kernel debug information stays
in the build tree.

## Use the network

Starting in Aether, press F12. In the shell, type `net` to request or display
the DHCP lease. Use `net dns HOST` for an IPv4 address or `net get HOST /path`
for a plaintext HTTP GET on port 80. Use trusted test endpoints. The client
has no HTTPS or certificate support. It does not follow redirects or render HTML.
It accepts up to 64 KiB of response bytes and shows up to 20 lines from the
first 2048 bytes. The private test name `hydrogen.test` exists only in the
automated Ethernet fixture.

![Hydrogen obtaining a DHCP lease, resolving hydrogen.test and fetching a page from the private QEMU test peer](screenshots/phase7-network.png)

## Build from a prepared checkout

[Prepare the visual tools](../tools/visual/README.md) once. For a fresh checkout
or after changing the artwork, export each of the three packs. The helper runs
the single-size desktop tests and keeps logs under `build/visual/`.

```powershell
foreach ($size in '1280x800','1600x1000','1920x1080') {
    .\tools\visual\desktop.ps1 -Size $size -Bake
}
New-Item -ItemType Directory -Force build/network | Out-Null
.\tools\wsl.ps1 make iso *> build/network/build.log
.\tools\wsl.ps1 make test-iso *> build/network/test-iso.log
node tools/visual/check.mjs qemu *> build/network/pixels.log
node tools/visual/check.mjs sizes *> build/network/sizes.log
```

Check exit codes after each step. Run the performance checks with no other
VM active. `make test-iso` checks the existing ISO hash before and after the
run. It generates virtual FAT32 fixtures, boots each of three emulated NICs, reads and executes
programs from read-only storage, then runs desktop checks against the same ISO
at all three resolutions. The virtual USB test uses stock VGA. The CD tests
set the preferred resolution explicitly. Another boot checks shell recovery at
1024×768 with no network adapter. The separate `make test-all` suite
uses the recovery and diagnostic images. Its FAT32 tests use split OVMF
firmware and a private copy of the virtual variables in `build/`.
Run these suites sequentially since
they share the FAT32 fixtures.

## Network implementation

- One adapter per session. Probe order is modern VirtIO-net, e1000 (82540EM),
  RTL8168 and RTL8139 C+. The [Phase 8 guide](PHASE8.md) lists physical test gaps.
  The drivers use 16 slots per direction, reusable DMA pages and a bounded
  receive budget. Receive copies once and immediately returns the descriptor.
  Transmit writes directly into an available DMA page.
- The kernel uses smoltcp 0.14.0 with Ethernet, IPv4, DHCPv4, DNS and TCP.
  DHCP and the maintenance thread start on the first request. Maintenance sleeps
  for a second without open TCP streams and polls more often with an active
  stream. System calls release the device lock before sleeping.
- `libhydrogen::net` provides `address`, `lookup` and `TcpStream`. Calls 26–31
  query the lease, resolve a name, connect, send, receive and close. Each process
  can hold one outgoing connection. There are eight slots overall, with 8 KiB
  buffers in each direction and up to 4096 bytes per call. Exit releases the
  process's stream. Blocking operations have a six-second wait limit.
- The automated tests use a private socket pair, a controlled DHCP server, DNS
  A and negative responses, and a two-segment HTTP response. They check TCP
  checksums, request bytes, closing, timeouts, reconnecting and reusing a lease.
  The display tests also request a lease from QEMU's restricted user network.
  No external website, physical NIC or host network configuration is required.
- Physical Realtek Ethernet remains unverified. Wi-Fi, IPv6, inbound listening,
  TLS and graphical network settings remain future work.
