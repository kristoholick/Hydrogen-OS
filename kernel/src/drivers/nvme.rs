//! NVMe SSDs (the target PC's kind of disk). Admin queue plus one I/O queue pair, polled; the only
//! I/O command this driver can send is "read" (`hydrogen_storage::nvme` builds no other).

use super::block::Disk;
use super::dma::{PAGE, Page, wait};
use super::pci;
use crate::kprintln;
use crate::mm::vmm;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use hydrogen_pci::Device;
use hydrogen_storage::nvme::{self, Command};

const ENTRIES: u16 = 16;

struct Queue {
    submissions: Page,
    completions: Page,
    tail: u16,
    head: u16,
    phase: bool,
    /// Doorbell register offsets.
    sq_bell: u64,
    cq_bell: u64,
}

pub struct NvmeDisk {
    name: String,
    regs: u64,
    /// Kept for later admin commands (and so its memory stays the controller's).
    _admin: Queue,
    io: Queue,
    nsid: u32,
    sectors: u64,
    sector_size: u32,
    data: Page,
    next_id: u16,
}

fn r32(regs: u64, o: u64) -> u32 {
    // SAFETY: inside the controller's register window, mapped uncached by `start`.
    unsafe { ((regs + o) as *const u32).read_volatile() }
}
fn w32(regs: u64, o: u64, v: u32) {
    // SAFETY: as in `r32`.
    unsafe { ((regs + o) as *mut u32).write_volatile(v) }
}

impl Queue {
    fn new(below_4g: bool, number: u64, stride: u64) -> Option<Self> {
        Some(Queue {
            submissions: Page::new(below_4g)?,
            completions: Page::new(below_4g)?,
            tail: 0,
            head: 0,
            phase: true,
            sq_bell: 0x1000 + 2 * number * stride,
            cq_bell: 0x1000 + (2 * number + 1) * stride,
        })
    }
}

impl NvmeDisk {
    /// Send one command and wait for its completion.
    fn run(regs: u64, q: &mut Queue, c: Command) -> Result<u32, &'static str> {
        let at = q.tail as usize * 64;
        for (i, w) in c.iter().enumerate() {
            q.submissions.write32(at + 4 * i, *w);
        }
        q.tail = (q.tail + 1) % ENTRIES;
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        w32(regs, q.sq_bell, q.tail as u32);
        let slot = q.head as usize * 16;
        let read = |q: &Queue| nvme::completion([0, 4, 8, 12].map(|o| q.completions.read32(slot + o)));
        if !wait(5000, || read(q).phase == q.phase) {
            return Err("no answer");
        }
        let done = read(q);
        q.head = (q.head + 1) % ENTRIES;
        if q.head == 0 {
            q.phase = !q.phase;
        }
        w32(regs, q.cq_bell, q.head as u32);
        if done.id as u32 != c[0] >> 16 {
            return Err("answer to a different command");
        }
        if done.status != 0 {
            return Err("command failed");
        }
        Ok(q.completions.read32(slot))
    }

    fn start(d: &Device, number: usize) -> Result<Self, &'static str> {
        let (phys, size) = pci::memory_bar(d.at, 0).ok_or("no register window")?;
        pci::enable_memory_and_dma(d.at);
        let regs = vmm::map_mmio(phys, size.min(0x4000)).ok_or("cannot map registers")?;
        let cap = r32(regs, 0) as u64 | (r32(regs, 4) as u64) << 32;
        let stride = 4u64 << ((cap >> 32) & 0xf);
        let timeout = ((cap >> 24) & 0xff).max(1) * 500;
        if (cap >> 37) & 1 == 0 {
            return Err("no NVM command set");
        }
        if (cap >> 48) & 0xf != 0 {
            return Err("needs pages larger than 4 KiB");
        }
        if (cap & 0xffff) < 1 || 0x1000 + 4 * stride > size.min(0x4000) {
            return Err("unusable queue limits");
        }
        // disable, set up the admin queues, enable
        w32(regs, 0x14, 0);
        if !wait(timeout, || r32(regs, 0x1c) & 1 == 0) {
            return Err("does not stop");
        }
        let below_4g = false; // NVMe addresses memory with 64 bits
        let mut admin = Queue::new(below_4g, 0, stride).ok_or("out of memory")?;
        w32(regs, 0x24, ((ENTRIES as u32 - 1) << 16) | (ENTRIES as u32 - 1));
        for (o, v) in [(0x28, admin.submissions.phys), (0x30, admin.completions.phys)] {
            w32(regs, o, v as u32);
            w32(regs, o + 4, (v >> 32) as u32);
        }
        w32(regs, 0x14, 1 | 6 << 16 | 4 << 20); // enable; 64-byte commands, 16-byte completions
        if !wait(timeout, || r32(regs, 0x1c) & 3 != 0) || r32(regs, 0x1c) & 2 != 0 {
            return Err("did not become ready");
        }

        let data = Page::new(below_4g).ok_or("out of memory")?;
        Self::run(regs, &mut admin, nvme::identify(1, 1, 0, data.phys))?;
        let mut info = [0u8; PAGE];
        data.copy_to(&mut info);
        let model: String = nvme::model(&info).collect();
        Self::run(regs, &mut admin, nvme::identify(2, 0, 1, data.phys))?;
        data.copy_to(&mut info);
        let ns = nvme::namespace(&info).ok_or("namespace 1 missing or in an unsupported format")?;

        let io = Queue::new(below_4g, 1, stride).ok_or("out of memory")?;
        Self::run(regs, &mut admin, nvme::create_completion_queue(3, 1, ENTRIES, io.completions.phys))?;
        Self::run(regs, &mut admin, nvme::create_submission_queue(4, 1, ENTRIES, io.submissions.phys, 1))?;
        kprintln!("[hydrogen] nvme{}: \"{}\" at {}", number, model, d.at);
        Ok(NvmeDisk {
            name: format!("nvme{}", number),
            regs,
            _admin: admin,
            io,
            nsid: 1,
            sectors: ns.sectors,
            sector_size: ns.sector_size,
            data,
            next_id: 0,
        })
    }
}

impl Disk for NvmeDisk {
    fn name(&self) -> &str {
        &self.name
    }
    fn sector_size(&self) -> u32 {
        self.sector_size
    }
    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn read_some(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        let count = (buf.len() / self.sector_size as usize) as u16;
        self.next_id = self.next_id.wrapping_add(1);
        let c = nvme::read(self.next_id, self.nsid, lba, count, self.data.phys);
        Self::run(self.regs, &mut self.io, c)?;
        self.data.copy_to(buf);
        Ok(())
    }
}

pub fn start() {
    let mut number = 0;
    for d in pci::devices().iter().filter(|d| (d.class, d.subclass, d.interface) == (1, 8, 2)) {
        match pci::take(d, "nvme", |d| NvmeDisk::start(d, number)) {
            Ok(disk) => {
                super::block::add(Box::new(disk));
                number += 1;
            }
            Err(why) => kprintln!("[hydrogen] nvme at {} not used: {}", d.at, why),
        }
    }
}
