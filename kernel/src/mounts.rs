//! Permanent mounts. The root has one empty RamFS directory per volume for enumeration.
//! Only marked scratch volumes in the disk-write build can change.
//! No RamFS, process or interrupt-masking lock is held when waiting for a disk.

use crate::{drivers::block, fs, kprintln, syscall::Error};
use alloc::{format, string::String, vec::Vec};
use hydrogen_fs::fat::Volume;
use hydrogen_fs::partition::{self, Disk, Result};
use hydrogen_fs::ramfs::NodeId;
use spin::{Mutex, Once};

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
    pub volume: Mutex<Volume>,
    pub writable: bool,
}

impl Mount {
    pub fn read(&self, id: NodeId, offset: u64, buf: &mut [u8]) -> core::result::Result<usize, Error> {
        let mut disk = self.device;
        let v = self.volume.lock();
        v.info(id).ok_or(Error::BadHandle)?;
        v.read(&mut disk, id, offset, buf).map_err(|_| Error::Io)
    }
}

#[cfg(feature = "disk-write")]
impl hydrogen_fs::fat::WritableDisk for Device {
    fn write_sector(&mut self, lba: u64, bytes: &[u8]) -> Result<()> {
        block::with_disk(self.index, |d| block::write(d, lba, bytes))
    }
}

#[cfg(feature = "disk-write")]
impl From<hydrogen_fs::fat::WriteError> for Error {
    fn from(err: hydrogen_fs::fat::WriteError) -> Self {
        use hydrogen_fs::fat::WriteError::*;
        match err {
            Io => Error::Io,
            InvalidName => Error::BadPath,
            Denied => Error::NotAllowed,
            NoSpace => Error::NoSpace,
        }
    }
}

#[cfg(feature = "disk-write")]
impl Mount {
    pub fn open_write(&self, path: &[&str], flags: u64) -> core::result::Result<NodeId, Error> {
        use crate::vfs::{CREATE, TRUNCATE};
        if !self.writable { return Err(Error::NotAllowed); }
        let mut disk = self.device;
        let mut v = self.volume.lock();
        match v.lookup(path) {
            Ok(id) => {
                v.writable_file(id)?;
                if flags & TRUNCATE != 0 { v.truncate(&mut disk, id)?; }
                Ok(id)
            }
            Err(hydrogen_fs::ramfs::Error::NotFound) if flags & CREATE != 0 => {
                let (name, dir) = path.split_last().ok_or(Error::BadPath)?;
                let parent = v.lookup(dir)?;
                Ok(v.create(&mut disk, parent, name)?)
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn write(&self, id: NodeId, offset: u64, bytes: &[u8]) -> core::result::Result<usize, Error> {
        if !self.writable { return Err(Error::NotAllowed); }
        let mut v = self.volume.lock();
        v.info(id).ok_or(Error::BadHandle)?;
        let mut disk = self.device;
        v.write(&mut disk, id, offset, bytes)?;
        Ok(bytes.len())
    }

    pub fn change_name(&self, path: &[&str], new: Option<&str>) -> core::result::Result<i64, Error> {
        if !self.writable { return Err(Error::NotAllowed); }
        let mut v = self.volume.lock();
        let id = v.lookup(path)?;
        let mut disk = self.device;
        match new {
            Some(name) => v.rename(&mut disk, id, name)?,
            None => v.delete(&mut disk, id)?,
        }
        Ok(0)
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
                #[cfg(feature = "disk-write")]
                let writable = block::with_disk(index, |d| block::partitioned_scratch(d))
                    && volume.can_edit(&mut device);
                #[cfg(not(feature = "disk-write"))]
                let writable = false;
                let mode = if writable { "scratch" } else { "read-only" };
                kprintln!("[hydrogen] FAT32 {} {:?} at {} mounted {} on {}", disk, part.scheme, part.start, mode, path);
                mounts.push(Mount { name, device, volume: Mutex::new(volume), writable });
            }
        }
        mounts
    });
}
