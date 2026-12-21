//! RTL8168 family and RTL8139 C+ descriptor mode. Use firmware-initialized
//! PHY settings. Never write EEPROM or load model-specific PHY firmware.
use super::{Error, MTU, N, buffers};
use crate::drivers::{
    dma::{Page, wait},
    pci,
    virtio::Mmio,
};
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};
use hydrogen_pci::Device;
const OWN: u32 = 1 << 31;
const SINGLE: u32 = 3 << 28;
fn end(i: usize) -> u32 {
    if i + 1 == N { 1 << 30 } else { 0 }
}
struct Ring {
    desc: Page,
    data: Vec<Page>,
    next: usize,
}
impl Ring {
    fn new(rx: bool) -> Result<Self, Error> {
        let desc = Page::new(false).ok_or("no ring")?;
        let data = buffers()?;
        for (i, b) in data.iter().enumerate() {
            desc.write64(i * 16 + 8, b.phys);
            desc.write32(i * 16, end(i) | if rx { OWN | 2048 } else { 0 });
        }
        Ok(Self {
            desc,
            data,
            next: 0,
        })
    }
    fn install(&self, r: &Mmio, base: u64) {
        r.w32(base + 4, (self.desc.phys >> 32) as u32);
        r.w32(base, self.desc.phys as u32);
    }
}
pub(super) struct Realtek {
    r: Mmio,
    rx: Ring,
    tx: Ring,
    poll: u64,
}
impl Realtek {
    pub fn start(d: &Device) -> Result<(Self, [u8; 6]), Error> {
        let plus = d.id == 0x8139;
        let (base, len) =
            pci::memory_bar(d.at, if plus { 1 } else { 2 }).ok_or("missing Realtek BAR")?;
        if len < 256 {
            return Err("short Realtek BAR");
        }
        let r = Mmio(crate::mm::vmm::map_mmio(base, 256).ok_or("cannot map NIC")?);
        pci::enable_memory_and_dma(d.at);
        let rx = Ring::new(true)?;
        let tx = Ring::new(false)?;
        r.w16(0x3c, 0);
        r.w8(0x37, 0x10);
        if !wait(150, || r.r8(0x37) & 16 == 0) {
            return Err("Realtek reset timeout");
        }
        let mac = core::array::from_fn(|i| r.r8(i as u64));
        super::check_mac(mac)?;
        r.w8(0x50, 0xc0);
        r.w16(0x3c, 0);
        r.w16(0x3e, 0xffff);
        if plus {
            r.w16(0xe0, 3);
            if r.r16(0xe0) & 3 != 3 {
                r.w8(0x50, 0);
                return Err("C+ unavailable");
            }
        } else {
            r.w16(0xe0, r.r16(0xe0) & !0x60);
            r.w16(0xda, 1522);
            r.w8(0xec, 0x3f);
        }
        fence(Ordering::Release);
        tx.install(&r, 0x20);
        rx.install(&r, 0xe4);
        r.w8(0x37, 0x0c);
        r.w32(0x40, 0x0300_0700);
        // DMA bursts, accept only own unicast and broadcast.
        r.w32(0x44, 0xe70a);
        r.w8(0x50, 0);
        Ok((
            Self {
                r,
                rx,
                tx,
                poll: if plus { 0xd9 } else { 0x38 },
            },
            mac,
        ))
    }
    pub fn ready(&mut self) -> bool {
        self.tx.desc.read32(self.tx.next * 16) & OWN == 0
    }
    pub fn send<T>(&mut self, len: usize, f: impl FnOnce(&mut [u8]) -> T) -> T {
        let q = &mut self.tx;
        let i = q.next;
        fence(Ordering::Acquire);
        let size = len.max(60);
        // SAFETY: ready observed host ownership. Hand it back only after filling and padding.
        let b = unsafe { q.data[i].cpu_bytes(0, size) };
        let result = f(&mut b[..len]);
        b[len..].fill(0);
        q.desc.write32(i * 16 + 4, 0);
        fence(Ordering::Release);
        q.desc.write32(i * 16, OWN | end(i) | SINGLE | size as u32);
        q.next = (i + 1) % N;
        fence(Ordering::SeqCst);
        self.r.w8(self.poll, 0x40);
        result
    }
    pub fn receive(&mut self, out: &mut [u8]) -> Option<usize> {
        let q = &mut self.rx;
        let i = q.next;
        let flags = q.desc.read32(i * 16);
        if flags & OWN != 0 {
            return None;
        }
        fence(Ordering::Acquire);
        let size = ((flags & 0x1fff) as usize).saturating_sub(4);
        let ok = flags & (SINGLE | 1 << 21) == SINGLE && (14..=MTU).contains(&size);
        if ok {
            q.data[i].copy_to(&mut out[..size])
        }
        q.desc.write32(i * 16 + 4, 0);
        fence(Ordering::Release);
        q.desc.write32(i * 16, OWN | end(i) | 2048);
        q.next = (i + 1) % N;
        ok.then_some(size)
    }
}
