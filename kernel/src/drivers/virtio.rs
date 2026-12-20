//! Modern PCI transport shared by VirtIO disk and Ethernet drivers.
use super::pci;
use crate::mm::vmm;
use hydrogen_pci::Address;

pub(super) struct Mmio(pub(super) u64);

impl Mmio {
    pub(super) fn r8(&self, o: u64) -> u8 {
        // SAFETY: inside the configuration window mapped uncached by `start`.
        unsafe { ((self.0 + o) as *const u8).read_volatile() }
    }
    pub(super) fn w8(&self, o: u64, v: u8) {
        // SAFETY: as in `r8`.
        unsafe { ((self.0 + o) as *mut u8).write_volatile(v) }
    }
    pub(super) fn r16(&self, o: u64) -> u16 {
        // SAFETY: as in `r8`.
        unsafe { ((self.0 + o) as *const u16).read_volatile() }
    }
    pub(super) fn w16(&self, o: u64, v: u16) {
        // SAFETY: as in `r8`.
        unsafe { ((self.0 + o) as *mut u16).write_volatile(v) }
    }
    pub(super) fn r32(&self, o: u64) -> u32 {
        // SAFETY: as in `r8`.
        unsafe { ((self.0 + o) as *const u32).read_volatile() }
    }
    pub(super) fn w32(&self, o: u64, v: u32) {
        // SAFETY: as in `r8`.
        unsafe { ((self.0 + o) as *mut u32).write_volatile(v) }
    }
    pub(super) fn w64(&self, o: u64, v: u64) {
        self.w32(o, v as u32);
        self.w32(o + 4, (v >> 32) as u32);
    }
}

/// Where each configuration structure is: (BAR, offset, length) by kind, plus the notify multiplier.
pub(super) fn find_structures(at: Address) -> Option<([Option<(u16, u32, u32)>; 5], u32)> {
    let mut found = [None; 5];
    let mut multiplier = 0;
    let mut next = if pci::read(at, 4) >> 20 & 1 != 0 {
        pci::read(at, 0x34) as u8 & 0xfc
    } else {
        0
    };
    let mut left = 48;
    while next >= 0x40 && left > 0 {
        left -= 1;
        let o = next as u16;
        let head = pci::read(at, o);
        if head as u8 == 0x09 {
            let kind = (head >> 24) as u8;
            let bar = pci::read(at, o + 4) as u8 as u16;
            if (1..=5).contains(&kind) && bar < 6 {
                found[kind as usize - 1] = Some((bar, pci::read(at, o + 8), pci::read(at, o + 12)));
                if kind == 2 {
                    multiplier = pci::read(at, o + 16);
                }
            }
        }
        next = (head >> 8) as u8 & 0xfc;
    }
    Some((found, multiplier))
}

pub(super) fn map(at: Address, s: (u16, u32, u32)) -> Option<Mmio> {
    let (base, size) = pci::memory_bar(at, s.0)?;
    let (offset, len) = (s.1 as u64, (s.2 as u64).max(4));
    if offset.checked_add(len)? > size {
        return None;
    }
    Some(Mmio(vmm::map_mmio(base + offset, len)?))
}
