//! Disks: one interface for every kind, with the bounds check in one place.
//!
//! Read-only: writing exists only in the QEMU test build `disk-write` (Phase 4.6), and even there
//! only on disks whose first sector says "HYDROGEN SCRATCH DISK".

use crate::kprintln;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use hydrogen_storage::{fingerprint, in_range};
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

/// Requests that reached a device (to prove that refused reads never do).
static REQUESTS: AtomicU64 = AtomicU64::new(0);

pub trait Disk: Send {
    fn name(&self) -> &str;
    fn sector_size(&self) -> u32;
    fn sectors(&self) -> u64;
    /// Read whole sectors starting at `lba` into `buf` (a multiple of the sector size, at most
    /// 4 KiB). Only called with a range already checked against `sectors()`.
    fn read_some(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str>;
    /// Test build only. Drivers without a write path refuse.
    #[cfg(feature = "disk-write")]
    fn write_some(&mut self, _lba: u64, _buf: &[u8]) -> Result<(), &'static str> {
        Err("this kind of disk cannot write")
    }
}

/// A spin lock, not an interrupt-masking one: drivers wait for their devices while holding it.
static DISKS: Mutex<Vec<Box<dyn Disk>>> = Mutex::new(Vec::new());

/// Name and size in bytes of every disk, for the overview.
pub fn list() -> Vec<(String, u64)> {
    DISKS.lock().iter().map(|d| (String::from(d.name()), d.sectors() * d.sector_size() as u64)).collect()
}

pub fn add(d: Box<dyn Disk>) {
    DISKS.lock().push(d);
}

/// Name, sector size and sector count of every disk, in the order found (the index is the disk's
/// number for `read_bytes`).
pub fn geometry() -> Vec<(String, u32, u64)> {
    DISKS.lock().iter().map(|d| (String::from(d.name()), d.sector_size(), d.sectors())).collect()
}

/// Read bytes at any offset of disk `index`: the whole sectors around them are read, the same
/// bounds checks apply.
pub fn read_bytes(index: usize, offset: u64, buf: &mut [u8]) -> Result<(), &'static str> {
    if buf.is_empty() {
        return Ok(());
    }
    let mut disks = DISKS.lock();
    let d = disks.get_mut(index).ok_or("no such disk")?;
    let size = d.sector_size() as u64;
    let end = offset.checked_add(buf.len() as u64).ok_or("outside the disk")?;
    let first = offset / size;
    let count = end.div_ceil(size) - first;
    let mut sectors = vec![0u8; usize::try_from(count * size).map_err(|_| "too big")?];
    read(d.as_mut(), first, &mut sectors)?;
    let skip = (offset - first * size) as usize;
    buf.copy_from_slice(&sectors[skip..skip + buf.len()]);
    Ok(())
}

/// Read `buf.len() / sector size` sectors from `lba`. Refuses anything outside the disk.
pub fn read(d: &mut dyn Disk, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
    let size = d.sector_size() as usize;
    if buf.is_empty() || buf.len() % size != 0 || !in_range(lba, (buf.len() / size) as u64, d.sectors()) {
        return Err("outside the disk");
    }
    let per_request = (4096 / size).max(1);
    for (i, chunk) in buf.chunks_mut(per_request * size).enumerate() {
        REQUESTS.fetch_add(1, Ordering::Relaxed);
        d.read_some(lba + (i * per_request) as u64, chunk)?;
    }
    Ok(())
}

/// Read a few places of every disk and log fingerprints of what is there (the test compares them
/// with the image files). Also checks that reads outside the disk are refused.
pub fn check_all() {
    let mut disks = DISKS.lock();
    for d in disks.iter_mut() {
        let (size, sectors) = (d.sector_size() as usize, d.sectors());
        let access = if cfg!(feature = "disk-write") { "writable if it is a scratch disk" } else { "read-only" };
        kprintln!("[hydrogen] disk {}: {} sectors of {} bytes ({} KiB), {}", d.name(), sectors, size, sectors * size as u64 / 1024, access);
        // a run that spans several requests, and a sweep of 64 requests (more than any queue holds)
        let run = ((3 * 4096 + size) / size) as u64;
        let sweep = (64 * 4096 / size) as u64;
        for (lba, count) in [(0, 1), (1, 1), (sectors - 1, 1), (3, run), (0, sweep.min(sectors))] {
            if !in_range(lba, count, sectors) {
                continue;
            }
            let mut buf = vec![0u8; count as usize * size];
            match read(d.as_mut(), lba, &mut buf) {
                Ok(()) => {
                    let text: alloc::string::String = buf[..24].iter().map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '.' }).collect();
                    kprintln!("[hydrogen] disk {}: sectors {}+{}: {:016x} \"{}\"", d.name(), lba, count, fingerprint(&buf), text);
                }
                Err(why) => kprintln!("[hydrogen] disk {}: sectors {}+{}: FAILED: {}", d.name(), lba, count, why),
            }
        }
        let mut one = vec![0u8; size];
        let before = REQUESTS.load(Ordering::Relaxed);
        let refused = [sectors, u64::MAX, sectors - 1]
            .iter()
            .zip([1usize, 1, 2])
            .all(|(&lba, n)| {
                let mut b = vec![0u8; n * size];
                read(d.as_mut(), lba, &mut b).is_err()
            })
            && read(d.as_mut(), 0, &mut one[..size - 1]).is_err()
            && REQUESTS.load(Ordering::Relaxed) == before; // refused here, not by the device
        kprintln!("[hydrogen] disk {}: reads outside the disk {}", d.name(), if refused { "refused" } else { "NOT REFUSED" });
    }
    if disks.is_empty() {
        kprintln!("[hydrogen] disk: none found");
    }
}

#[cfg(feature = "disk-write")]
pub use scratch::test_all as write_test;

#[cfg(feature = "disk-write")]
mod scratch {
    //! Writing, for the QEMU test build only. The marker in sector 0 is what makes a disk
    //! writable; sector 1 counts the boots that wrote; sectors 8.. get data that depends on that.
    use super::*;

    const MARKER: &[u8] = b"HYDROGEN SCRATCH DISK";
    const FIRST: u64 = 8;
    const COUNT: u64 = 20;

    /// Write `buf.len() / sector size` sectors at `lba`: only on a scratch disk, never sector 0.
    pub fn write(d: &mut dyn Disk, lba: u64, buf: &[u8]) -> Result<(), &'static str> {
        let size = d.sector_size() as usize;
        if buf.is_empty() || buf.len() % size != 0 || !in_range(lba, (buf.len() / size) as u64, d.sectors()) {
            return Err("outside the disk");
        }
        if lba == 0 {
            return Err("sector 0 is never written");
        }
        let mut first = vec![0u8; size];
        read(d, 0, &mut first)?;
        if !first.starts_with(MARKER) {
            return Err("not a scratch disk");
        }
        let per_request = (4096 / size).max(1);
        for (i, chunk) in buf.chunks(per_request * size).enumerate() {
            REQUESTS.fetch_add(1, Ordering::Relaxed);
            d.write_some(lba + (i * per_request) as u64, chunk)?;
        }
        Ok(())
    }

    /// The same bytes `tools/check-disk-write.py` expects.
    fn pattern(generation: u64, size: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(COUNT as usize * size);
        for lba in FIRST..FIRST + COUNT {
            let head = alloc::format!("HYDROGEN WRITE {:08} {:08} ", generation, lba);
            let mut x = (generation << 32 | lba).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let mut sector = head.into_bytes();
            while sector.len() < size {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                sector.extend_from_slice(&x.to_le_bytes());
            }
            sector.truncate(size);
            out.extend(sector);
        }
        out
    }

    pub fn test_all() {
        kprintln!("[hydrogen] disk write path compiled in (QEMU test build)");
        let mut disks = DISKS.lock();
        for d in disks.iter_mut() {
            let d = d.as_mut();
            let size = d.sector_size() as usize;
            let mut zero = vec![0u8; size];
            if read(d, 0, &mut zero).is_err() || !zero.starts_with(MARKER) {
                let refused = write(d, FIRST, &vec![0u8; size]).is_err();
                kprintln!("[hydrogen] disk {}: writing {}", d.name(), if refused { "refused (not a scratch disk)" } else { "WAS ALLOWED" });
                continue;
            }
            let mut counter = vec![0u8; size];
            if read(d, 1, &mut counter).is_err() {
                continue;
            }
            let generation: u64 = core::str::from_utf8(&counter[11..19]).ok().and_then(|t| t.parse().ok()).unwrap_or(0);
            let mut now = vec![0u8; COUNT as usize * size];
            if generation > 0 {
                let intact = read(d, FIRST, &mut now).is_ok() && now == pattern(generation, size);
                kprintln!("[hydrogen] disk {}: generation {} {} after the reboot", d.name(), generation, if intact { "found intact" } else { "NOT FOUND" });
            }
            let next = generation + 1;
            let data = pattern(next, size);
            let written = write(d, FIRST, &data).is_ok() && read(d, FIRST, &mut now).is_ok() && now == data;
            let mut c = alloc::format!("GENERATION {:08}", next).into_bytes();
            c.resize(size, 0);
            let counted = write(d, 1, &c).is_ok();
            let end = d.sectors();
            let before = REQUESTS.load(Ordering::Relaxed);
            let guarded = write(d, 0, &zero).is_err() && write(d, end, &zero).is_err()
                && REQUESTS.load(Ordering::Relaxed) == before; // refused here, before any device request
            kprintln!("[hydrogen] disk {}: wrote generation {}{}{}", d.name(), next,
                if written && counted { ", read back ok" } else { ", WRITE FAILED" },
                if guarded { "; sector 0 and outside the disk refused" } else { "; GUARDS FAILED" });
        }
    }
}
