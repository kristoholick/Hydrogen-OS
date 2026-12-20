//! Memory devices read and write by themselves (DMA): whole zeroed pages, reached by the kernel
//! through the direct map. x86 keeps caches coherent with devices, so no flushing is needed.

use crate::mm::{pmm, vmm};

pub const PAGE: usize = 4096;

pub struct Page {
    pub phys: u64,
    virt: *mut u8,
}

// SAFETY: the page belongs to whoever owns this value; nothing else refers to it.
unsafe impl Send for Page {}

impl Page {
    /// Temporarily lend a buffer to the CPU between device ownership transfers.
    #[cfg(feature = "network")]
    pub unsafe fn cpu_bytes(&mut self, offset: usize, len: usize) -> &mut [u8] {
        assert!(offset <= PAGE && len <= PAGE - offset);
        // SAFETY: the caller has observed completion and will not resubmit
        // this descriptor until the borrowed bytes have been released.
        unsafe { core::slice::from_raw_parts_mut(self.virt.add(offset), len) }
    }
    /// `below_4g`: for devices that can only address 32 bits.
    pub fn new(below_4g: bool) -> Option<Self> {
        let phys = pmm::alloc_frame()?.as_u64();
        if below_4g && phys >= 1 << 32 {
            pmm::free_frame(x86_64::PhysAddr::new(phys));
            return None;
        }
        let virt = (vmm::hhdm() + phys) as *mut u8;
        // SAFETY: a fresh frame, exclusively ours, reachable through the direct map.
        unsafe { core::ptr::write_bytes(virt, 0, PAGE) };
        Some(Page { phys, virt })
    }

    pub fn write32(&self, offset: usize, v: u32) {
        assert!(offset % 4 == 0 && offset + 4 <= PAGE);
        // SAFETY: aligned and inside our page.
        unsafe { (self.virt.add(offset) as *mut u32).write_volatile(v) }
    }

    pub fn read32(&self, offset: usize) -> u32 {
        assert!(offset % 4 == 0 && offset + 4 <= PAGE);
        // SAFETY: aligned and inside our page; the device may change it (volatile).
        unsafe { (self.virt.add(offset) as *const u32).read_volatile() }
    }

    pub fn write16(&self, offset: usize, v: u16) {
        assert!(offset % 2 == 0 && offset + 2 <= PAGE);
        // SAFETY: as in `write32`.
        unsafe { (self.virt.add(offset) as *mut u16).write_volatile(v) }
    }

    pub fn read16(&self, offset: usize) -> u16 {
        assert!(offset % 2 == 0 && offset + 2 <= PAGE);
        // SAFETY: as in `read32`.
        unsafe { (self.virt.add(offset) as *const u16).read_volatile() }
    }

    pub fn write64(&self, offset: usize, v: u64) {
        self.write32(offset, v as u32);
        self.write32(offset + 4, (v >> 32) as u32);
    }

    /// Copy `data` to the start of the page.
    #[cfg(feature = "disk-write")]
    pub fn copy_from(&self, data: &[u8]) {
        assert!(data.len() <= PAGE);
        // SAFETY: inside our page; `data` is ordinary memory that does not overlap it.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.virt, data.len()) }
    }

    /// Copy `out.len()` bytes from the start of the page.
    pub fn copy_to(&self, out: &mut [u8]) {
        assert!(out.len() <= PAGE);
        // SAFETY: inside our page; `out` is ordinary memory that does not overlap it.
        unsafe { core::ptr::copy_nonoverlapping(self.virt, out.as_mut_ptr(), out.len()) }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        pmm::free_frame(x86_64::PhysAddr::new(self.phys));
    }
}

/// Wait up to `ms` milliseconds for `done`, spinning (callers may hold a disk lock).
pub fn wait(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = crate::time::uptime_ms() + ms;
    while crate::time::uptime_ms() < end {
        if done() {
            return true;
        }
        core::hint::spin_loop();
    }
    done()
}
