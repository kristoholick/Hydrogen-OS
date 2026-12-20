//! VirtIO disks (version 1 "modern" interface over PCI): the standard disk of virtual machines.
//! One request at a time, polled. Read requests only, except in the QEMU test build `disk-write`.

use super::block::Disk;
use super::dma::{Page, wait};
use super::pci;
use crate::kprintln;
use super::virtio::{Mmio, find_structures, map};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use hydrogen_pci::Device;

const ACKNOWLEDGE: u8 = 1;
const DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const FEATURES_OK: u8 = 8;
const NEXT: u16 = 1;
const DEVICE_WRITES: u16 = 2;
const QUEUE: u16 = 16;

pub struct VirtioDisk {
    #[cfg(feature = "disk-write")]
    read_only: bool,
    name: String,
    sectors: u64,
    notify: Mmio,
    descriptors: Page,
    available: Page,
    used: Page,
    header: Page,
    data: Page,
    next_available: u16,
    seen_used: u16,
}

impl VirtioDisk {
    fn start(d: &Device, number: usize) -> Result<Self, &'static str> {
        let (s, multiplier) = find_structures(d.at).ok_or("no capabilities")?;
        let common = map(d.at, s[0].ok_or("no common configuration")?).ok_or("cannot map common configuration")?;
        let notify_s = s[1].ok_or("no notification area")?;
        let device = map(d.at, s[3].ok_or("no device configuration")?).ok_or("cannot map device configuration")?;
        pci::enable_memory_and_dma(d.at);

        common.w8(0x14, 0); // reset
        if !wait(1000, || common.r8(0x14) == 0) {
            return Err("does not reset");
        }
        common.w8(0x14, ACKNOWLEDGE | DRIVER);
        common.w32(0x00, 1);
        if common.r32(0x04) & 1 == 0 {
            return Err("not a version 1 device");
        }
        common.w32(0x08, 1);
        common.w32(0x0c, 1);
        common.w32(0x00, 0);
        let ro = common.r32(0x04) & (1 << 5); // VIRTIO_BLK_F_RO
        common.w32(0x08, 0);
        common.w32(0x0c, ro);
        common.w8(0x14, ACKNOWLEDGE | DRIVER | FEATURES_OK);
        if common.r8(0x14) & FEATURES_OK == 0 {
            return Err("did not accept the features");
        }
        common.w16(0x16, 0);
        let size = common.r16(0x18);
        if size < 4 {
            return Err("queue too small");
        }
        let n = QUEUE.min(size);
        common.w16(0x18, n);
        let (descriptors, available, used) =
            (Page::new(false).ok_or("out of memory")?, Page::new(false).ok_or("out of memory")?, Page::new(false).ok_or("out of memory")?);
        common.w64(0x20, descriptors.phys);
        common.w64(0x28, available.phys);
        common.w64(0x30, used.phys);
        common.w16(0x1c, 1);
        let notify_offset = common.r16(0x1e) as u64 * multiplier as u64;
        let notify = map(d.at, (notify_s.0, notify_s.1 + notify_offset as u32, 2)).ok_or("cannot map notification")?;
        common.w8(0x14, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK);

        let sectors = loop {
            let generation = common.r8(0x15);
            let c = device.r32(0) as u64 | (device.r32(4) as u64) << 32;
            if common.r8(0x15) == generation {
                break c;
            }
        };
        if sectors == 0 {
            return Err("empty disk");
        }
        Ok(VirtioDisk {
            #[cfg(feature = "disk-write")]
            read_only: ro != 0,
            name: format!("virtio{}", number),
            sectors,
            notify,
            descriptors,
            available,
            used,
            header: Page::new(false).ok_or("out of memory")?,
            data: Page::new(false).ok_or("out of memory")?,
            next_available: 0,
            seen_used: 0,
        })
    }

    fn descriptor(&self, i: usize, address: u64, len: u32, flags: u16, next: u16) {
        self.descriptors.write64(16 * i, address);
        self.descriptors.write32(16 * i + 8, len);
        self.descriptors.write16(16 * i + 12, flags);
        self.descriptors.write16(16 * i + 14, next);
    }
}

impl Disk for VirtioDisk {
    fn name(&self) -> &str {
        &self.name
    }
    fn sector_size(&self) -> u32 {
        512
    }
    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn read_some(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        self.request(0, lba, buf.len())?; // 0 = read ("in")
        self.data.copy_to(buf);
        Ok(())
    }

    #[cfg(feature = "disk-write")]
    fn writable(&self) -> bool { !self.read_only }

    #[cfg(feature = "disk-write")]
    fn write_some(&mut self, lba: u64, buf: &[u8]) -> Result<(), &'static str> {
        if self.read_only { return Err("read-only VirtIO device"); }
        self.data.copy_from(buf);
        self.request(1, lba, buf.len()) // 1 = write ("out")
    }
}

impl VirtioDisk {
    /// One request of `kind` (0 = read; 1 = write, only in the test build) over `len` bytes of the
    /// data page; the status byte goes after the header.
    fn request(&mut self, kind: u32, lba: u64, len: usize) -> Result<(), &'static str> {
        self.header.write32(0, kind);
        self.header.write32(4, 0);
        self.header.write64(8, lba);
        self.header.write32(16, 0xff);
        let data_flags = if kind == 0 { NEXT | DEVICE_WRITES } else { NEXT };
        self.descriptor(0, self.header.phys, 16, NEXT, 1);
        self.descriptor(1, self.data.phys, len as u32, data_flags, 2);
        self.descriptor(2, self.header.phys + 16, 1, DEVICE_WRITES, 0);
        let n = QUEUE as usize;
        self.available.write16(4 + 2 * (self.next_available as usize % n), 0);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.next_available = self.next_available.wrapping_add(1);
        self.available.write16(2, self.next_available);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.notify.w16(0, 0);
        let target = self.seen_used.wrapping_add(1);
        if !wait(2000, || self.used.read16(2) == target) {
            return Err("no answer");
        }
        self.seen_used = target;
        if self.header.read32(16) & 0xff != 0 {
            return Err("device reported an error");
        }
        Ok(())
    }
}

pub fn start() {
    let mut number = 0;
    for d in pci::devices().iter().filter(|d| d.vendor == 0x1af4 && (d.id == 0x1042 || d.id == 0x1001)) {
        match pci::take(d, "virtio-blk", |d| VirtioDisk::start(d, number)) {
            Ok(disk) => {
                kprintln!("[hydrogen] virtio disk {} at {}", disk.name, d.at);
                super::block::add(Box::new(disk));
                number += 1;
            }
            Err(why) => kprintln!("[hydrogen] virtio disk at {} not used: {}", d.at, why),
        }
    }
}
