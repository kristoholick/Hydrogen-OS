//! Permanent read-only mounts. The root has one empty RamFS directory per volume for
//! enumeration. Opening it or any descendant resolves directly against the immutable index.
//! No RamFS, process or interrupt-masking lock is held when waiting for a disk.

use crate::{drivers::block, fs, kprintln, syscall::Error};
use alloc::{format, string::String, vec::Vec};
use hydrogen_fs::fat::Volume;
use hydrogen_fs::partition::{self, Disk, Result};
use hydrogen_fs::ramfs::NodeId;
use spin::Once;

#[derive(Clone, Copy)]
struct Device {
    index: usize,
    size: usize,
    sectors: u64,
}

impl Disk for Device {
    fn sector_size(&self) -> usize { self.size }
    fn sectors(&self) -> u64 { self.sectors }
    fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<()> {
        block::with_disk(self.index, |disk| block::read(disk, lba, out))
    }
}

pub struct Mount {
    name: String,
    device: Device,
    pub volume: Volume,
}

impl Mount {
    pub fn read(&self, id: NodeId, offset: u64, buf: &mut [u8]) -> core::result::Result<usize, Error> {
        let mut disk = self.device;
        self.volume.read(&mut disk, id, offset, buf).map_err(|_| Error::Io)
    }
}

static MOUNTS: Once<Vec<Mount>> = Once::new();

pub fn get(name: &str) -> Option<&'static Mount> {
    MOUNTS.get()?.iter().find(|m| m.name == name)
}

pub fn init() {
    MOUNTS.call_once(|| {
        let mut mounts = Vec::new();
        // Bound boot work across disks as well as within each filesystem.
        let mut attempts = 0;
        for (index, (disk, _)) in block::list().into_iter().enumerate() {
            let mut device = block::with_disk(index, |d| Device {
                index, size: d.sector_size() as usize, sectors: d.sectors(),
            });
            let parts = match partition::scan(&mut device) {
                Ok(p) => p,
                Err(e) => {
                    kprintln!("[hydrogen] partitions {} refused: {}", disk, e);
                    continue;
                }
            };
            for part in parts {
                if mounts.len() >= 4 || attempts >= 16 {
                    kprintln!("[hydrogen] FAT32 mount limit reached");
                    return mounts;
                }
                attempts += 1;
                let volume = match Volume::mount(&mut device, part) {
                    Ok(v) => v,
                    Err(e) => {
                        kprintln!("[hydrogen] FAT32 {} at {} refused: {}", disk, part.start, e);
                        continue;
                    }
                };
                let name = format!("disk{}", mounts.len());
                let path = format!("/{name}");
                if fs::with(|fs| fs.create_dir(&path)).is_err() {
                    kprintln!("[hydrogen] cannot create mount point {}", path);
                    continue;
                }
                kprintln!("[hydrogen] FAT32 {} {:?} at {} mounted read-only on {}", disk, part.scheme, part.start, path);
                mounts.push(Mount { name, device, volume });
            }
        }
        mounts
    });
}
