//! Intel 82540EM (QEMU e1000), legacy receive and transmit descriptors.
use super::{Error, MTU, N, buffers};
use crate::drivers::{
    dma::{Page, wait},
    pci,
    virtio::Mmio,
};
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};
use hydrogen_pci::Device;

struct Ring {
    desc: Page,
    data: Vec<Page>,
    next: usize,
}
impl Ring {
    fn new() -> Result<Self, Error> {
        let desc = Page::new(false).ok_or("no descriptors")?;
        let data = buffers()?;
        for (i, page) in data.iter().enumerate() {
            desc.write64(i * 16, page.phys)
        }
        Ok(Self {
            desc,
            data,
            next: 0,
        })
    }
    fn install(&self, regs: &Mmio, base: u64) {
        regs.w64(base, self.desc.phys);
        regs.w32(base + 8, (N * 16) as u32);
        regs.w32(base + 16, 0);
        regs.w32(base + 24, 0);
    }
}
pub(super) struct Intel {
    r: Mmio,
    rx: Ring,
    tx: Ring,
}
impl Intel {
    pub fn start(d: &Device) -> Result<(Self, [u8; 6]), Error> {
        let (base, size) = pci::memory_bar(d.at, 0).ok_or("no register BAR")?;
        if size < 0x6000 {
            return Err("short BAR");
        }
        let r = Mmio(crate::mm::vmm::map_mmio(base, 0x6000).ok_or("cannot map BAR")?);
        pci::enable_memory_and_dma(d.at);
        r.w32(0xd8, u32::MAX); // IMC
        r.w32(0, 1 << 26);
        if !wait(100, || r.r32(0) & (1 << 26) == 0) {
            return Err("reset timed out");
        }
        r.w32(0xd8, u32::MAX);
        r.w32(0, r.r32(0) | 1 << 6); // set link up
        let lo = r.r32(0x5400).to_le_bytes();
        let hi = r.r32(0x5404).to_le_bytes();
        let mac = [lo[0], lo[1], lo[2], lo[3], hi[0], hi[1]];
        super::check_mac(mac)?;
        let rx = Ring::new()?;
        let tx = Ring::new()?;
        for i in 0..N {
            tx.desc.write32(i * 16 + 12, 1)
        }
        rx.install(&r, 0x2800);
        tx.install(&r, 0x3800);
        r.w32(0x5404, r.r32(0x5404) | 1 << 31);
        fence(Ordering::SeqCst);
        r.w32(0x2818, (N - 1) as u32);
        r.w32(0x410, 0x0060200a);
        r.w32(0x400, (1 << 1) | (1 << 3) | (15 << 4) | (64 << 12)); // enable, pad short packets
        r.w32(0x100, (1 << 1) | (1 << 15) | (1 << 26)); // 2048 bytes, broadcast, strip CRC
        Ok((Self { r, rx, tx }, mac))
    }
    pub fn receive(&mut self, out: &mut [u8]) -> Option<usize> {
        let q = &mut self.rx;
        let i = q.next;
        let flags = q.desc.read32(i * 16 + 12);
        if flags & 1 == 0 {
            return None;
        }
        fence(Ordering::Acquire);
        let n = q.desc.read16(i * 16 + 8) as usize;
        let valid = flags & 0xff02 == 2 && (14..=MTU).contains(&n);
        if valid {
            q.data[i].copy_to(&mut out[..n])
        }
        q.desc.write32(i * 16 + 12, 0);
        fence(Ordering::Release);
        self.r.w32(0x2818, i as u32);
        q.next = (i + 1) % N;
        valid.then_some(n)
    }
    pub fn ready(&mut self) -> bool {
        let q = &self.tx;
        let next = (q.next + 1) % N;
        // Do not let the tail lap the hardware head.
        q.desc.read32(q.next * 16 + 12) & 1 != 0 && next != self.r.r32(0x3810) as usize
    }
    pub fn send<R>(&mut self, len: usize, f: impl FnOnce(&mut [u8]) -> R) -> R {
        let q = &mut self.tx;
        let i = q.next;
        fence(Ordering::Acquire);
        // SAFETY: ready() observed DD on this descriptor, no resubmission
        // until the closure returns and the tail register is updated.
        let result = f(unsafe { q.data[i].cpu_bytes(0, len) });
        q.desc.write32(i * 16 + 12, 0);
        q.desc.write32(i * 16 + 8, len as u32 | 0x0b00_0000); // EOP, IFCS, RS
        q.next = (i + 1) % N;
        fence(Ordering::Release);
        self.r.w32(0x3818, q.next as u32);
        result
    }
}
