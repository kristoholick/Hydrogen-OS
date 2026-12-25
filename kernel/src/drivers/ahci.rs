//! AHCI SATA, one outstanding command per port. No write opcodes or ATAPI.
use super::{
    block::{self, Disk},
    dma::{Page, wait},
    pci,
    virtio::Mmio,
};
use crate::kprintln;
use alloc::{boxed::Box, format, string::String};
use core::sync::atomic::{Ordering, fence};
type Error = &'static str;
struct Drive {
    name: String,
    p: Mmio,
    commands: Page,
    data: Page,
    count: u64,
    size: u32,
    online: bool,
}
impl Drive {
    /// After a failed command the port stands still until it is stopped, its error bits are
    /// cleared and it is started again (AHCI 1.3.1, 6.2.2.1). An unreadable sector must not cost
    /// the rest of the disk. No reset is sent: a drive that is still busy then stays offline.
    fn recover(&self) -> bool {
        let r = &self.p;
        r.w32(0x18, r.r32(0x18) & !1);
        // Stopped also means that the controller no longer writes into our pages.
        if !wait(500, || r.r32(0x18) & 0x8000 == 0) || r.r32(0x20) & 0x88 != 0 {
            return false;
        }
        r.w32(0x30, u32::MAX);
        r.w32(0x10, u32::MAX);
        r.w32(0x18, r.r32(0x18) | 1);
        true
    }
    // CLB at 0, received FIS at 1024 and command table at 1280 share a
    // coherent page. Only slot zero is used. A second page holds one PRD.
    fn issue(&mut self, lba: Option<u64>, len: usize) -> Result<(), Error> {
        if !self.online {
            return Err("SATA port offline");
        }
        let r = &self.p;
        if !wait(250, || r.r32(0x20) & 0x88 == 0 && r.r32(0x38) == 0) {
            self.online = false;
            return Err("SATA busy");
        }
        let c = &self.commands;
        c.write32(0, (1 << 16) | 5);
        c.write32(4, 0);
        c.write64(8, c.phys + 1280);
        let addr = lba.unwrap_or(0);
        let op = if lba.is_some() { 0x25 } else { 0xec }; // READ DMA EXT or IDENTIFY
        c.write32(1280, 0x8027 | op << 16);
        c.write32(
            1284,
            (addr as u32 & 0xffffff) | if lba.is_some() { 1 << 30 } else { 0 },
        );
        c.write32(1288, (addr >> 24) as u32);
        c.write32(
            1292,
            if lba.is_some() {
                len as u32 / self.size
            } else {
                0
            },
        );
        c.write64(1408, self.data.phys);
        c.write32(1420, len as u32 - 1);
        r.w32(0x30, u32::MAX);
        r.w32(0x10, u32::MAX);
        fence(Ordering::Release);
        r.w32(0x38, 1);
        if !wait(1000, || {
            r.r32(0x38) & 1 == 0 || r.r32(0x10) & 0x78000000 != 0
        }) || r.r32(0x10) & 0x78000000 != 0
            || r.r32(0x20) & 0x21 != 0
        {
            self.online = self.recover();
            return Err("SATA command failed");
        }
        fence(Ordering::Acquire);
        if c.read32(4) != len as u32 {
            return Err("short SATA transfer");
        }
        Ok(())
    }
    fn identify(&mut self) -> Result<(), Error> {
        self.issue(None, 512)?;
        let word = |n: usize| self.data.read16(n * 2);
        if word(83) & (1 << 10) == 0 {
            return Err("no 48-bit addressing");
        }
        let count = self.data.read32(200) as u64 | ((self.data.read32(204) as u64) << 32);
        self.size = if word(106) & 0xd000 == 0x5000 {
            (word(117) as u32 | (word(118) as u32) << 16)
                .checked_mul(2)
                .ok_or("bad sector size")?
        } else {
            512
        };
        if !matches!(self.size, 512 | 4096) || !(1..=1 << 48).contains(&count) {
            return Err("invalid geometry");
        }
        self.count = count;
        Ok(())
    }
}
impl Disk for Drive {
    fn name(&self) -> &str {
        &self.name
    }
    fn sector_size(&self) -> u32 {
        self.size
    }
    fn sectors(&self) -> u64 {
        self.count
    }
    fn read_some(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), Error> {
        self.issue(Some(lba), buf.len())?;
        self.data.copy_to(buf);
        Ok(())
    }
}
fn attach(p: Mmio, low: bool, index: usize) -> Result<(), Error> {
    let commands = Page::new(low).ok_or("no command page")?;
    let data = Page::new(low).ok_or("no transfer page")?;
    p.w32(0x18, p.r32(0x18) & !1);
    if !wait(500, || p.r32(0x18) & 0x8000 == 0) {
        return Err("command engine busy");
    }
    p.w32(0x18, p.r32(0x18) & !0x10);
    if !wait(500, || p.r32(0x18) & 0x4000 == 0) {
        return Err("FIS engine busy");
    }
    if p.r32(0x34) != 0 || p.r32(0x38) != 0 {
        return Err("outstanding commands");
    }
    p.w32(0x14, 0);
    p.w64(0, commands.phys);
    p.w64(8, commands.phys + 1024);
    p.w32(0x18, p.r32(0x18) | 0x10);
    p.w32(0x18, p.r32(0x18) | 1);
    let mut drive = Box::new(Drive {
        name: format!("sata{}", index),
        p,
        commands,
        data,
        size: 512,
        count: 0,
        online: true,
    });
    if let Err(e) = drive.identify() {
        // A timed-out controller could still DMA. Quarantine at most two pages per port.
        core::mem::forget(drive);
        return Err(e);
    }
    kprintln!(
        "[hydrogen] AHCI {}: {} sectors of {} bytes, read-only",
        drive.name,
        drive.count,
        drive.size
    );
    block::add(drive);
    Ok(())
}
pub fn start() {
    let mut index = 0;
    for d in pci::devices()
        .iter()
        .filter(|d| (d.class, d.subclass, d.interface) == (1, 6, 1))
    {
        let result = pci::take(d, "ahci", |d| {
            let (base, len) = pci::memory_bar(d.at, 5).ok_or("missing BAR")?;
            if len < 0x180 {
                return Err("short BAR");
            }
            let size = len.min(0x1100);
            let h = Mmio(crate::mm::vmm::map_mmio(base, size).ok_or("AHCI mapping")?);
            pci::enable_memory_and_dma(d.at);
            if h.r32(0x24) & 1 != 0 {
                h.w32(0x28, h.r32(0x28) | 2);
                if !wait(2000, || h.r32(0x28) & 0x11 == 0) {
                    return Err("firmware owns SATA");
                }
            }
            h.w32(4, 1 << 31);
            if h.r32(4) & (1 << 31) == 0 {
                return Err("AHCI disabled");
            }
            let ports = h.r32(12);
            for i in 0..32 {
                let offset = 0x100 + i * 128;
                if ports & (1 << i) == 0 || offset + 128 > size {
                    continue;
                }
                let p = Mmio(h.0 + offset);
                // Never reset or issue commands to optical drives or empty ports.
                if p.r32(0x28) & 15 != 3 || p.r32(0x24) != 0x101 {
                    continue;
                }
                match attach(p, h.r32(0) & (1 << 31) == 0, index) {
                    Ok(()) => index += 1,
                    Err(e) => kprintln!("[hydrogen] AHCI {} port {}: {}", d.at, i, e),
                }
            }
            Ok(())
        });
        if let Err(e) = result {
            kprintln!("[hydrogen] AHCI {}: {}", d.at, e)
        }
    }
}
