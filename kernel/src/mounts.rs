//! Disks' file systems (Phase 5.7): every FAT32 volume found at boot is mounted, read-only, at
//! `/disk0`, `/disk1`, ... in the order the disks and their partitions were found.
//!
//! The FAT32 and partition-table code (`hydrogen_fs::{fat, part}`) treats the disk as untrusted
//! and has no write code. Here it gets a `Reader`: one partition of one disk, every read checked
//! against the partition's end, small reads served from a 4 KiB cache (FAT entries and folder
//! entries are read a few bytes at a time).
//!
//! Locks: `MOUNTS` is a spin lock that does not mask interrupts (like the disk list), because a
//! read waits for the device. It is taken before the disk list's lock, never after.
//!
//! The build for the real PC (`no-disks`) has no disk drivers: there this module finds nothing.

use hydrogen_fs::fat::{self, Entry, Node};

#[cfg(not(feature = "no-disks"))]
pub use real::{init, log_files};
#[cfg(not(feature = "no-disks"))]
use real::{find_mount, with};

#[cfg(feature = "no-disks")]
fn find_mount(_name: &str) -> Option<usize> {
    None
}

#[cfg(feature = "no-disks")]
struct Reader;

#[cfg(feature = "no-disks")]
impl hydrogen_fs::ReadAt for Reader {
    fn read_at(&mut self, _offset: u64, _buf: &mut [u8]) -> Result<(), ()> {
        Err(())
    }
}

#[cfg(feature = "no-disks")]
fn with<R>(_mount: usize, _f: impl FnOnce(&fat::Volume, &mut Reader) -> R) -> Option<R> {
    None
}

/// The mount a path's first name refers to (`"disk0"` → its number), if any.
pub fn find(first_name: &str) -> Option<usize> {
    find_mount(first_name)
}

/// The file or folder at `names` inside mount `m` (no names = its root folder).
pub fn lookup(m: usize, names: &[&str]) -> Result<Node, fat::Error> {
    with(m, |v, r| v.lookup_names(r, names)).unwrap_or(Err(fat::Error::NotFound))
}

pub fn read(m: usize, node: &Node, offset: u64, buf: &mut [u8]) -> Result<usize, fat::Error> {
    with(m, |v, r| v.read(r, node, offset, buf)).unwrap_or(Err(fat::Error::Io))
}

pub fn list(m: usize, node: &Node) -> Result<alloc::vec::Vec<Entry>, fat::Error> {
    with(m, |v, r| v.list(r, node)).unwrap_or(Err(fat::Error::Io))
}

#[cfg(not(feature = "no-disks"))]
mod real {
    use crate::drivers::block;
    use crate::fs;
    use crate::{klogln, kprintln};
    use alloc::format;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;
    use hydrogen_fs::fat::{self, Kind, Node, Volume};
    use hydrogen_fs::{ReadAt, part, path};
    use spin::Mutex;

    const CACHE: u64 = 4096;

    /// The last 4 KiB block read from a disk.
    struct Cache {
        /// Byte offset on the disk (a multiple of `CACHE`), or `u64::MAX` when empty.
        at: u64,
        /// May be shorter than `CACHE` at the end of a disk.
        data: Vec<u8>,
    }

    /// One partition of one disk.
    pub struct Reader<'a> {
        disk: usize,
        disk_bytes: u64,
        start: u64,
        len: u64,
        cache: &'a mut Cache,
    }

    impl ReadAt for Reader<'_> {
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), ()> {
            let end = offset.checked_add(buf.len() as u64).ok_or(())?;
            if end > self.len {
                return Err(()); // outside the partition
            }
            if buf.is_empty() {
                return Ok(());
            }
            let at = self.start + offset;
            let block = at / CACHE * CACHE;
            if buf.len() as u64 > CACHE || (at + buf.len() as u64 - 1) / CACHE * CACHE != block {
                return block::read_bytes(self.disk, at, buf).map_err(|_| ());
            }
            if self.cache.at != block {
                let n = CACHE.min(self.disk_bytes - block) as usize;
                self.cache.data.resize(n, 0);
                self.cache.at = u64::MAX; // stays empty if the read fails
                block::read_bytes(self.disk, block, &mut self.cache.data).map_err(|_| ())?;
                self.cache.at = block;
            }
            let from = (at - block) as usize;
            buf.copy_from_slice(self.cache.data.get(from..from + buf.len()).ok_or(())?);
            Ok(())
        }
    }

    struct Mount {
        name: String,
        disk: usize,
        disk_bytes: u64,
        start: u64,
        len: u64,
        volume: Volume,
        cache: Cache,
    }

    static MOUNTS: Mutex<Vec<Mount>> = Mutex::new(Vec::new());

    pub fn find_mount(name: &str) -> Option<usize> {
        MOUNTS.lock().iter().position(|m| m.name == name)
    }

    pub fn with<R>(m: usize, f: impl FnOnce(&Volume, &mut Reader) -> R) -> Option<R> {
        let mut mounts = MOUNTS.lock();
        let m = mounts.get_mut(m)?;
        let mut r = Reader { disk: m.disk, disk_bytes: m.disk_bytes, start: m.start, len: m.len, cache: &mut m.cache };
        Some(f(&m.volume, &mut r))
    }

    fn empty_cache() -> Cache {
        Cache { at: u64::MAX, data: Vec::new() }
    }

    /// Look at every disk: partition table, then each partition that may hold FAT32.
    pub fn init() {
        let mut mounts = MOUNTS.lock();
        for (disk, (name, sector_size, sectors)) in block::geometry().into_iter().enumerate() {
            let disk_bytes = sector_size as u64 * sectors;
            let mut cache = empty_cache();
            let mut whole = Reader { disk, disk_bytes, start: 0, len: disk_bytes, cache: &mut cache };
            let (scheme, parts) = match part::scan(&mut whole, sector_size as u64, sectors) {
                Ok(found) => found,
                Err(part::Error::NoTable) => {
                    kprintln!("[hydrogen] disk {}: no partition table and no FAT32 file system", name);
                    continue;
                }
                Err(e) => {
                    kprintln!("[hydrogen] disk {}: partition table refused ({:?})", name, e);
                    continue;
                }
            };
            for p in parts {
                let what = match scheme {
                    part::Scheme::Whole => String::from("whole disk"),
                    part::Scheme::Mbr => format!("MBR partition {}", p.number),
                    part::Scheme::Gpt => format!("GPT partition {}", p.number),
                };
                if !p.kind.may_be_fat() {
                    kprintln!("[hydrogen] disk {}: {} ({:?}) is not FAT, left alone", name, what, p.kind);
                    continue;
                }
                let (start, len) = (p.first_lba * sector_size as u64, p.sectors * sector_size as u64);
                let mut cache = empty_cache();
                let mut r = Reader { disk, disk_bytes, start, len, cache: &mut cache };
                match Volume::open(&mut r, len) {
                    Ok(volume) => {
                        let mount = format!("disk{}", mounts.len());
                        if let Err(e) = fs::with(|f| f.create_dir(&format!("/{mount}"))) {
                            kprintln!("[hydrogen] disk {}: cannot make /{} ({:?})", name, mount, e);
                            continue;
                        }
                        kprintln!(
                            "[hydrogen] disk {}: {}: FAT32 \"{}\", {} KiB, mounted at /{} (read-only)",
                            name, what, volume.label(), volume.capacity() / 1024, mount
                        );
                        mounts.push(Mount { name: mount, disk, disk_bytes, start, len, volume, cache });
                    }
                    Err(e) => kprintln!("[hydrogen] disk {}: {}: not mounted ({:?})", name, what, e),
                }
            }
        }
        if mounts.is_empty() {
            kprintln!("[hydrogen] disks: no FAT32 file system to mount");
        }
    }

    /// Log every folder and file on every mounted disk with size and checksum (serial only), for
    /// `make test-fat`, which compares them with the files that were put on the test disks.
    pub fn log_files() {
        let count = MOUNTS.lock().len();
        for m in 0..count {
            let name = MOUNTS.lock()[m].name.clone();
            let root = with(m, |v, _| v.root()).expect("mounted");
            let (mut files, mut folders, mut failed) = (0, 0, 0);
            let mut todo = vec![(format!("/{name}"), root, 0)];
            while let Some((at, dir, depth)) = todo.pop() {
                let entries = match super::list(m, &dir) {
                    Ok(e) => e,
                    Err(e) => {
                        klogln!("[hydrogen] disk listing: {} FAILED ({:?})", at, e);
                        failed += 1;
                        continue;
                    }
                };
                for e in entries {
                    let p = format!("{at}/{}", e.name);
                    match e.node.kind {
                        Kind::Dir => {
                            klogln!("[hydrogen] disk listing: folder {}", p);
                            folders += 1;
                            if depth < path::DEPTH_MAX {
                                todo.push((p, e.node, depth + 1));
                            }
                        }
                        Kind::File => match whole_file(m, &e.node) {
                            Ok(data) => {
                                klogln!("[hydrogen] disk listing: file {} {} bytes fnv1a {:016x}", p, data.len(), fs::fnv1a(&data));
                                files += 1;
                            }
                            Err(err) => {
                                klogln!("[hydrogen] disk listing: file {} FAILED ({:?})", p, err);
                                failed += 1;
                            }
                        },
                    }
                }
            }
            kprintln!("[hydrogen] disk /{}: {} files, {} folders read{}", name, files, folders,
                if failed == 0 { String::new() } else { format!(", {failed} could not be read") });
        }
    }

    fn whole_file(m: usize, node: &Node) -> Result<Vec<u8>, fat::Error> {
        let mut data = vec![0; node.size as usize];
        let mut done = 0;
        while done < data.len() {
            // a piece at a time, so the lock is given up in between
            let end = (done + 64 * 1024).min(data.len());
            match super::read(m, node, done as u64, &mut data[done..end])? {
                0 => return Err(fat::Error::Damaged("file ended early")),
                n => done += n,
            }
        }
        Ok(data)
    }
}
