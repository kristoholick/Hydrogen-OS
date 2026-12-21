//! HDA output only. One 48 kHz stereo stream. No capture or background polling.
use super::{
    dma::{Page, wait},
    pci,
    virtio::Mmio,
};
use crate::{arch::x86_64::space, kprintln, sched, syscall::Error, time};
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};
use spin::Mutex;
type Fault = &'static str;
static OUTPUT: Mutex<Option<Output>> = Mutex::new(None);
const PCM: u16 = 0x11; // 48 kHz, two signed 16-bit channels
struct Output {
    r: Mmio,
    stream: u64,
    low: bool,
    ring: Page,
    bdl: Page,
    pages: Vec<Page>,
    cad: u32,
    wp: u8,
    valid: bool,
}

impl Output {
    fn verb(&mut self, n: u32, command: u32) -> Result<u32, Fault> {
        // At most one outstanding verb. Unsolicited responses are disabled.
        self.wp = self.wp.wrapping_add(1);
        self.ring
            .write32(4 * self.wp as usize, self.cad << 28 | n << 20 | command);
        fence(Ordering::Release);
        self.r.w16(0x48, self.wp as u16);
        if !wait(30, || self.r.r16(0x58) as u8 == self.wp) {
            kprintln!(
                "[hydrogen] HDA verb {:#x} node {} pending {} received {}",
                command,
                n,
                self.wp,
                self.r.r16(0x58)
            );
            return Err("codec timeout");
        }
        fence(Ordering::Acquire);
        self.r.w8(0x5d, 1);
        let o = 1024 + 8 * self.wp as usize;
        if self.ring.read32(o + 4) & 31 != self.cad {
            return Err("wrong codec");
        }
        Ok(self.ring.read32(o))
    }
    fn param(&mut self, n: u32, id: u32) -> Result<u32, Fault> {
        self.verb(n, 0xf0000 | id)
    }
    fn children(&mut self, n: u32) -> Result<core::ops::Range<u32>, Fault> {
        let v = self.param(n, 4)?;
        let first = (v >> 16) & 255;
        Ok(first..(first + (v & 255)).min(128))
    }
    fn route(&mut self) -> Result<bool, Fault> {
        let vendor = self.param(0, 0)?;
        if vendor == 0 || vendor == u32::MAX {
            return Ok(false);
        }
        for group in self.children(0)? {
            if self.param(group, 5)? & 0x7f != 1 {
                continue;
            }
            self.verb(group, 0x70500)?;
            let nodes = self.children(group)?;
            // Prefer connected line out, then speakers/headphones. Support
            // direct converters and one-hop analogue mixers (e.g. ALC892).
            let mut pins = Vec::new();
            for pin in nodes.clone() {
                if (self.param(pin, 9)? >> 20) & 15 != 4 || self.param(pin, 12)? & 16 == 0 {
                    continue;
                }
                let cfg = self.verb(pin, 0xf1c00)?;
                let kind = (cfg >> 20) & 15;
                if cfg >> 30 != 1 && kind <= 2 {
                    pins.push((kind, pin))
                }
            }
            pins.sort_unstable();
            for (_, pin) in pins {
                let count = self.param(pin, 14)?;
                if count == 0 || count > 4 {
                    continue;
                }
                let choices = self.verb(pin, 0xf0200)?;
                for i in 0..count {
                    let target = (choices >> (8 * i)) & 255;
                    if !nodes.contains(&target) {
                        continue;
                    }
                    let typ = (self.param(target, 9)? >> 20) & 15;
                    let dac = match typ {
                        0 => target,
                        2 => self.verb(target, 0xf0200)? & 255,
                        _ => continue,
                    };
                    if !nodes.contains(&dac) {
                        continue;
                    }
                    let caps = self.param(dac, 9)?;
                    if (caps >> 20) & 15 != 0 || caps & 0x201 != 1 {
                        continue;
                    }
                    let pcm = self.param(if caps & 16 != 0 { dac } else { group }, 10)?;
                    if pcm & 0x20040 != 0x20040 {
                        continue;
                    }
                    for node in [pin, target, dac] {
                        let wc = self.param(node, 9)?;
                        if wc & (1 << 10) != 0 {
                            self.verb(node, 0x70500)?;
                        }
                        if wc & 4 != 0 {
                            let amp = self.param(if wc & 8 != 0 { node } else { group }, 18)?;
                            self.verb(node, 0x3b000 | (amp & 127))?;
                        }
                    }
                    if typ == 2 && self.param(target, 9)? & 2 != 0 {
                        self.verb(target, 0x37000)?;
                    }
                    if count > 1 {
                        self.verb(pin, 0x70100 | i)?;
                    }
                    self.verb(pin, 0x70740)?;
                    if self.param(pin, 12)? & (1 << 16) != 0 {
                        self.verb(pin, 0x70c02)?;
                    }
                    self.verb(dac, 0x70610)?;
                    self.verb(dac, 0x20000 | PCM as u32)?;
                    kprintln!(
                        "[hydrogen] HDA codec {:08x} DAC {} pin {} ready 48000 Hz stereo",
                        vendor,
                        dac,
                        pin
                    );
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    fn setup(&mut self) -> Result<(), Fault> {
        let r = &self.r;
        r.w32(8, 0);
        if !wait(100, || r.r32(8) & 1 == 0) {
            return Err("HDA reset");
        }
        sched::sleep_ms(1);
        r.w32(8, 1);
        if !wait(100, || r.r32(8) & 1 != 0) {
            return Err("HDA start");
        }
        sched::sleep_ms(2);
        let codecs = r.r16(0xe) & 0x7fff;
        if codecs == 0 {
            return Err("no codec");
        }
        r.w32(0x20, 0);
        r.w8(0x4c, 0);
        r.w8(0x5c, 0);
        if r.r8(0x4e) & 64 == 0 || r.r8(0x5e) & 64 == 0 {
            return Err("small ring");
        }
        for reg in [0x4e, 0x5e] {
            if r.r8(reg) & 3 != 2 {
                r.w8(reg, 2);
            }
        }
        r.w64(0x40, self.ring.phys);
        r.w64(0x50, self.ring.phys + 1024);
        r.w16(0x4a, 0x8000);
        r.w16(0x4a, 0);
        r.w16(0x48, 0);
        r.w16(0x58, 0x8000);
        r.w16(0x5a, 1);
        r.w8(0x5c, 3);
        r.w8(0x4c, 2);
        for cad in 0..15 {
            if codecs & (1 << cad) == 0 {
                continue;
            }
            self.cad = cad;
            if self.route()? {
                return Ok(());
            }
        }
        Err("no analogue output")
    }
    fn play(&mut self, addr: u64, len: usize) -> Result<i64, Error> {
        if !self.valid {
            return Err(Error::NotFound);
        }
        let r = &self.r;
        let s = self.stream;
        r.w8(s, 1);
        if !wait(20, || r.r8(s) & 1 == 1) {
            return Err(Error::TimedOut);
        }
        r.w8(s, 0);
        if !wait(20, || r.r8(s) & 1 == 0) {
            return Err(Error::TimedOut);
        }
        let count = len.div_ceil(4096);
        for i in 0..count {
            if self.pages.len() == i {
                self.pages.push(Page::new(self.low).ok_or(Error::NoMemory)?)
            }
            let n = (len - 4096 * i).min(4096);
            let page = &mut self.pages[i];
            // SAFETY: the stream is reset and stopped. Each chunk lies inside one owned page.
            let chunk = unsafe { page.cpu_bytes(0, n) };
            space::copy_from_user(
                addr.checked_add((4096 * i) as u64)
                    .ok_or(Error::BadAddress)?,
                chunk,
            )
            .ok_or(Error::BadAddress)?;
            self.bdl.write64(i * 16, page.phys);
            self.bdl.write32(i * 16 + 8, n as u32);
            self.bdl.write32(i * 16 + 12, 0);
        }
        // DMA completion precedes audible output. Drain the FIFO with two
        // silence periods and leave two more before the cyclic buffer wraps.
        if self.pages.len() == count {
            self.pages.push(Page::new(self.low).ok_or(Error::NoMemory)?)
        }
        let silence = &mut self.pages[count];
        // SAFETY: the stream is still stopped and this page belongs to it.
        unsafe { silence.cpu_bytes(0, 4096) }.fill(0);
        for j in 0..4 {
            let offset = (count + j) * 16;
            self.bdl.write64(offset, silence.phys);
            self.bdl.write32(offset + 8, 4096);
            self.bdl.write32(offset + 12, (j == 1) as u32);
        }
        r.w8(s + 3, 0x1c);
        r.w8(s + 2, 0x10);
        r.w32(s + 8, len as u32 + 4 * 4096);
        r.w16(s + 12, count as u16 + 3);
        r.w16(s + 18, PCM);
        r.w64(s + 24, self.bdl.phys);
        fence(Ordering::Release);
        r.w8(s, 6);
        let deadline = time::uptime_ms() + len as u64 / 192 + 300;
        while r.r8(s + 3) & 0x1c == 0 && time::uptime_ms() < deadline {
            sched::sleep_ms(2);
        }
        let status = r.r8(s + 3);
        r.w8(s, 0);
        if !wait(30, || r.r8(s) & 2 == 0) {
            self.valid = false;
            return Err(Error::TimedOut);
        }
        if status & 0x1c != 4 {
            return Err(Error::TimedOut);
        }
        Ok(0)
    }
}
pub fn play(addr: u64, len: u64) -> Result<i64, Error> {
    if !(8192..=192000).contains(&len) || len % 128 != 0 {
        return Err(Error::BadArgs);
    }
    OUTPUT
        .try_lock()
        .ok_or(Error::Busy)?
        .as_mut()
        .ok_or(Error::NotFound)?
        .play(addr, len as usize)
}
pub fn start() {
    for d in pci::devices()
        .iter()
        .filter(|d| (d.class, d.subclass) == (4, 3))
    {
        let result = pci::take(d, "hda", |d| {
            let (base, len) = pci::memory_bar(d.at, 0).ok_or("missing HDA BAR")?;
            if len < 0x400 {
                return Err("short HDA BAR");
            }
            let r = Mmio(crate::mm::vmm::map_mmio(base, 0x400).ok_or("HDA map")?);
            pci::enable_memory_and_dma(d.at);
            let caps = r.r16(0);
            if caps >> 12 == 0 {
                return Err("no output streams");
            }
            let stream = 0x80 + 32 * ((caps as u64 >> 8) & 15);
            let low = caps & 1 == 0;
            let page = || Page::new(low).ok_or("no HDA page");
            let mut device = Output {
                r,
                stream,
                low,
                ring: page()?,
                bdl: page()?,
                pages: Vec::new(),
                wp: 0,
                cad: 0,
                valid: true,
            };
            if let Err(e) = device.setup() {
                device.r.w8(0x4c, 0);
                device.r.w8(0x5c, 0);
                if !wait(30, || {
                    device.r.r8(0x4c) & 2 == 0 && device.r.r8(0x5c) & 2 == 0
                }) {
                    core::mem::forget(device)
                }
                return Err(e);
            }
            *OUTPUT.lock() = Some(device);
            Ok(())
        });
        match result {
            Ok(()) => break,
            Err(e) => kprintln!("[hydrogen] HDA {}: {}", d.at, e),
        }
    }
}
