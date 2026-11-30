//! Disks: one interface for every kind, with the bounds check in one place.
//!
//! Read-only: there is no write operation at all in Phase 4.5.

use crate::kprintln;
use alloc::boxed::Box;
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
}

/// A spin lock, not an interrupt-masking one: drivers wait for their devices while holding it.
static DISKS: Mutex<Vec<Box<dyn Disk>>> = Mutex::new(Vec::new());

pub fn add(d: Box<dyn Disk>) {
    DISKS.lock().push(d);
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
        kprintln!("[hydrogen] disk {}: {} sectors of {} bytes ({} KiB), read-only", d.name(), sectors, size, sectors * size as u64 / 1024);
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
