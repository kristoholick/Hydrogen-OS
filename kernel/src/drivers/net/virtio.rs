//! Modern VirtIO-net. Two split queues, fixed buffers and no offload negotiation.
use super::{Error, MTU, N, buffers};
use crate::drivers::{
    dma::{Page, wait},
    pci,
    virtio::{Mmio, find_structures, map},
};
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};
use hydrogen_pci::Device;

const HEADER: usize = 12; // VERSION_1 includes num_buffers even without mergeable RX
const ALL: u16 = u16::MAX;
const _: () = assert!(N == 16);

struct Queue {
    desc: Page,
    avail: Page,
    used: Page,
    data: Vec<Page>,
    notify: Mmio,
    next: u16,
    seen: u16,
    free: u16,
}
impl Queue {
    fn allocate(notify: Mmio) -> Result<Self, Error> {
        Ok(Self {
            desc: Page::new(false).ok_or("no descriptors")?,
            avail: Page::new(false).ok_or("no avail ring")?,
            used: Page::new(false).ok_or("no used ring")?,
            data: buffers()?,
            notify,
            next: 0,
            seen: 0,
            free: ALL,
        })
    }
    fn install(&self, c: &Mmio, index: u16) {
        c.w16(0x16, index);
        c.w16(0x18, N as u16);
        c.w64(0x20, self.desc.phys);
        c.w64(0x28, self.avail.phys);
        c.w64(0x30, self.used.phys);
        self.avail.write16(0, 1); // polled, no interrupts
        c.w16(0x1c, 1);
    }
    fn post(&mut self, id: usize, len: usize, rx: bool) {
        self.free &= !(1 << id);
        self.desc.write64(id * 16, self.data[id].phys);
        self.desc.write32(id * 16 + 8, len as u32);
        self.desc.write32(id * 16 + 12, if rx { 2 } else { 0 });
        self.avail
            .write16(4 + 2 * (self.next as usize % N), id as u16);
        fence(Ordering::Release);
        self.next = self.next.wrapping_add(1);
        self.avail.write16(2, self.next);
    }
    fn kick(&self, index: u16) {
        fence(Ordering::SeqCst);
        self.notify.w16(0, index);
    }
    fn completed(&mut self) -> Option<(usize, usize)> {
        let count = self.used.read16(2).wrapping_sub(self.seen);
        if count == 0 || count as usize > N {
            return None;
        }
        fence(Ordering::Acquire);
        let pos = 4 + 8 * (self.seen as usize % N);
        let id = self.used.read32(pos) as usize;
        let n = self.used.read32(pos + 4) as usize;
        self.seen = self.seen.wrapping_add(1);
        if id >= N || self.free & (1 << id) != 0 {
            return None;
        }
        self.free |= 1 << id;
        Some((id, n))
    }
}

pub(super) struct Virtio {
    rx: Queue,
    tx: Queue,
}
impl Virtio {
    pub fn start(d: &Device) -> Result<(Self, [u8; 6]), Error> {
        let (s, mul) = find_structures(d.at).ok_or("no PCI capabilities")?;
        let common = s[0].filter(|v| v.2 >= 56).ok_or("short common config")?;
        let c = map(d.at, common).ok_or("common BAR")?;
        let device =
            map(d.at, s[3].filter(|v| v.2 >= 6).ok_or("short MAC config")?).ok_or("MAC BAR")?;
        let notify = s[1].ok_or("no notify config")?;
        pci::enable_memory_and_dma(d.at);
        c.w8(0x14, 0);
        if !wait(1000, || c.r8(0x14) == 0) {
            return Err("reset timeout");
        }
        c.w8(0x14, 3); // ACKNOWLEDGE | DRIVER
        for (bank, required) in [(0, 1 << 5), (1, 1)] {
            // MAC + VERSION_1
            c.w32(0, bank);
            if c.r32(4) & required != required {
                return Err("missing MAC or VERSION_1");
            }
            c.w32(8, bank);
            c.w32(12, required);
        }
        c.w8(0x14, 11);
        if c.r8(0x14) & 8 == 0 {
            return Err("features rejected");
        }
        let mac = core::array::from_fn(|i| device.r8(i as u64));
        super::check_mac(mac)?;
        let queue = |index: u16| {
            c.w16(0x16, index);
            if c.r16(0x18) < N as u16 {
                return Err("short virtqueue");
            }
            let off = (c.r16(0x1e) as u32)
                .checked_mul(mul)
                .ok_or("notify overflow")?;
            if off % 2 != 0 || off.checked_add(2).is_none_or(|end| end > notify.2) {
                return Err("notify offset");
            }
            let offset = notify.1.checked_add(off).ok_or("notify overflow")?;
            Queue::allocate(map(d.at, (notify.0, offset, 2)).ok_or("notify BAR")?)
        };
        // All fallible steps precede enabling DMA into these pages.
        let mut rx = queue(0)?;
        let tx = queue(1)?;
        rx.install(&c, 0);
        tx.install(&c, 1);
        for i in 0..N {
            rx.post(i, 2048, true)
        }
        c.w8(0x14, 15);
        rx.kick(0);
        Ok((Self { rx, tx }, mac))
    }
    pub fn receive(&mut self, out: &mut [u8]) -> Option<usize> {
        let q = &mut self.rx;
        let (id, n) = q.completed()?;
        let len = n.saturating_sub(HEADER);
        let valid = (14..=MTU).contains(&len);
        if valid {
            // SAFETY: this RX descriptor was returned by the device, and
            // the checked payload is copied before the descriptor is reposted.
            out[..len].copy_from_slice(unsafe { q.data[id].cpu_bytes(HEADER, len) });
        }
        q.post(id, 2048, true);
        q.kick(0);
        valid.then_some(len)
    }
    pub fn ready(&mut self) -> bool {
        for _ in 0..N {
            if self.tx.completed().is_none() {
                break;
            }
        }
        self.tx.free != 0
    }
    pub fn send<R>(&mut self, len: usize, f: impl FnOnce(&mut [u8]) -> R) -> R {
        let q = &mut self.tx;
        let id = q.free.trailing_zeros() as usize;
        // SAFETY: ready() reserved a free page and the caller owns the only TX token.
        let bytes = unsafe { q.data[id].cpu_bytes(0, HEADER + len) };
        bytes[..HEADER].fill(0);
        let result = f(&mut bytes[HEADER..]);
        q.post(id, HEADER + len, false);
        q.kick(1);
        result
    }
}
