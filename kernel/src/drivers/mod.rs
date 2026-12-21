//! Device drivers. Each one stays small and owns its hardware exclusively.
pub mod acpi;
#[cfg(all(feature = "full", not(feature = "no-disks")))]
pub mod ahci;
#[cfg(not(feature = "no-disks"))]
pub mod block;
pub mod console;
#[cfg(any(feature = "network", not(feature = "no-disks")))]
pub mod dma;
#[cfg(any(feature = "network", not(feature = "no-disks")))]
mod virtio;
#[cfg(feature = "network")]
pub mod net;
pub mod framebuffer;
#[cfg(feature = "full")]
pub mod hda;
pub mod keyboard;
pub mod mouse;
#[cfg(not(feature = "no-disks"))]
pub mod nvme;
pub mod pci;
pub mod serial;
pub mod xhci;
#[cfg(not(feature = "no-disks"))]
pub mod virtio_blk;

use crate::kprintln;
use alloc::string::String;
use core::fmt::Write;

/// Log every device with the driver that owns it, then a count of PCI devices, USB devices and
/// disks. Runs at the end of the boot.
pub fn overview() {
    let devices = pci::devices();
    let mut driven = 0;
    for d in &devices {
        let owner = pci::owner(d.at);
        driven += owner.is_some() as usize;
        kprintln!("[hydrogen] device {} {:04x}:{:04x} {}: {}", d.at, d.vendor, d.id, d.kind(), owner.unwrap_or("no driver"));
    }
    kprintln!("[hydrogen] overview: {} PCI devices, {} with a driver, {} without", devices.len(), driven, devices.len() - driven);

    let usb = xhci::devices();
    let mut text = String::new();
    for (i, (at, port, what, vendor, product)) in usb.iter().enumerate() {
        let _ = write!(text, "{}{} {:04x}:{:04x} (xHCI {} port {})", if i == 0 { ": " } else { ", " }, what, vendor, product, at, port);
    }
    kprintln!("[hydrogen] overview: {} USB devices{}", usb.len(), text);

    #[cfg(not(feature = "no-disks"))]
    {
        let disks = block::list();
        let mut text = String::new();
        for (i, (name, bytes)) in disks.iter().enumerate() {
            let _ = write!(text, "{}{} ({} KiB)", if i == 0 { ": " } else { ", " }, name, bytes / 1024);
        }
        let access = if cfg!(feature = "disk-write") { "scratch disks writable" } else { "read-only" };
        kprintln!("[hydrogen] overview: {} disks, {}{}", disks.len(), access, text);
    }
    #[cfg(feature = "no-disks")]
    kprintln!("[hydrogen] overview: disks not looked for (build without disk drivers)");
}

/// Self-test: no device can get a second driver, and unknown devices cannot be claimed.
pub fn check_ownership() {
    let devices = pci::devices();
    let mut owned = 0;
    for d in &devices {
        let Some(owner) = pci::owner(d.at) else { continue };
        owned += 1;
        if pci::claim(d.at, "selftest").is_ok() || pci::owner(d.at) != Some(owner) {
            kprintln!("[hydrogen] selftest ownership FAILED: device {} got a second driver", d.at);
            return;
        }
    }
    let nowhere = hydrogen_pci::Address { bus: 255, device: 31, function: 7 };
    if devices.iter().all(|d| d.at != nowhere) && pci::claim(nowhere, "selftest").is_ok() {
        kprintln!("[hydrogen] selftest ownership FAILED: a device that does not exist was claimed");
        return;
    }
    kprintln!("[hydrogen] selftest ownership: ok ({} devices with a driver, a second claim on each refused)", owned);
}
