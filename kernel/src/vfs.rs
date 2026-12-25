//! Files for programs (Phase 5.3): the one layer between the file system calls and the file
//! systems (RamFS and FAT32).
//!
//! Paths are absolute (`/boot/hello.txt`). Each program has its own table of open files, so a
//! handle is a small number that means something only to the program that opened it, and the
//! table goes away with the program. Outside QEMU scratch tests only `/tmp` is writable. `/boot`
//! holds the programs themselves and is read-only to them.
//!
//! The file system lock keeps interrupts off, so it is never held while program memory is
//! touched: data goes through a kernel buffer, at most `CHUNK` bytes per call.

use crate::arch::x86_64::space::{copy_from_user, copy_to_user};
use crate::syscall::Error;
use crate::{fs, proc, sched};
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use hydrogen_fs::path;
use hydrogen_fs::ramfs::{self, Info, Kind, NodeId, RamFs};

pub const READ: u64 = 1;
pub const WRITE: u64 = 2;
/// Make the file (empty) if it isn't there. Needs `WRITE`.
pub const CREATE: u64 = 4;
/// Cut the file to 0 bytes when opening. Needs `WRITE`.
pub const TRUNCATE: u64 = 8;
const ALL_FLAGS: u64 = READ | WRITE | CREATE | TRUNCATE;

/// What `info` and `list` say a node is.
pub const KIND_FILE: u64 = 1;
pub const KIND_DIR: u64 = 2;

/// Open files one program may have at once.
pub const MAX_OPEN: usize = 64;
/// Longest path, in bytes.
pub const PATH_MAX: u64 = 4096;
/// Most bytes one `read` or `write` moves.
pub const CHUNK: u64 = 64 * 1024;
/// More than a new file's name and entry, or the page tables for its contents, ever take.
const NODE_ROOM: u64 = 64 * 1024;
/// The only writable RamFS folder.
const WRITABLE: &str = "tmp";

impl From<ramfs::Error> for Error {
    fn from(e: ramfs::Error) -> Self {
        match e {
            ramfs::Error::NotFound => Self::NotFound,
            ramfs::Error::NotADir => Self::NotADir,
            ramfs::Error::IsADir => Self::IsADir,
            ramfs::Error::BadPath(_) => Self::BadPath,
            ramfs::Error::NoSpace => Self::NoSpace,
            ramfs::Error::BadNode => Self::BadHandle,
            // not reachable through these calls (nothing is created over or removed)
            ramfs::Error::Exists | ramfs::Error::NotEmpty => Self::NotAllowed,
        }
    }
}

#[derive(Clone, Copy)]
enum Source {
    Ram(u64), // slot stamp
    #[cfg(not(feature = "no-disks"))]
    Fat(&'static crate::mounts::Mount),
}

#[derive(Clone, Copy)]
struct OpenFile {
    node: NodeId,
    source: Source,
    kind: Kind,
    read: bool,
    write: bool,
    pos: u64,
}

/// One program's open files; a handle is an index into it.
pub struct Handles(Vec<Option<OpenFile>>);

impl Handles {
    pub const fn new() -> Self {
        Self(Vec::new())
    }
}

/// Work on the calling program's table (the program's own thread is the only one that does).
fn table<R>(f: impl FnOnce(&mut Vec<Option<OpenFile>>) -> R) -> Result<R, Error> {
    sched::with_process(|p| f(&mut p.files.lock().0)).ok_or(Error::BadHandle)
}

fn get(handle: u64) -> Result<OpenFile, Error> {
    table(|t| usize::try_from(handle).ok().and_then(|h| t.get(h).copied().flatten()))?.ok_or(Error::BadHandle)
}

fn set_pos(handle: u64, pos: u64) -> Result<(), Error> {
    table(|t| {
        if let Some(Some(f)) = t.get_mut(handle as usize) {
            f.pos = pos;
        }
    })
}

/// The node is still the one the handle was opened on.
fn check(fs: &RamFs, f: &OpenFile) -> Result<(), Error> {
    match f.source {
        Source::Ram(stamp) if fs.stamp(f.node) == Ok(stamp) => Ok(()),
        _ => Err(Error::BadHandle),
    }
}

impl OpenFile {
    fn info(&self) -> Result<Info, Error> {
        #[cfg(not(feature = "no-disks"))]
        if let Source::Fat(m) = self.source {
            return m.volume.lock().info(self.node).ok_or(Error::BadHandle);
        }
        fs::with(|fs| {
            check(fs, self)?;
            Ok(fs.info(self.node)?)
        })
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        #[cfg(not(feature = "no-disks"))]
        if let Source::Fat(m) = self.source {
            return m.read(self.node, offset, buf);
        }
        fs::with(|fs| {
            check(fs, self)?;
            Ok(fs.read(self.node, offset, buf)?)
        })
    }

    fn entry(&self, index: u64) -> Result<Option<Vec<u8>>, Error> {
        #[cfg(not(feature = "no-disks"))]
        if let Source::Fat(m) = self.source {
            return Ok(m.volume.lock().entry(self.node, index).map(|(name, info)| describe(info, name)));
        }
        let entry = fs::with(|fs| -> Result<_, Error> {
            check(fs, self)?;
            let Some((name, id)) = fs.entry(self.node, index)? else { return Ok(None) };
            Ok(Some((String::from(name), fs.info(id)?)))
        })?;
        // Release the interrupt-masking RamFS lock before waiting for a volume.
        let Some((name, info)) = entry else { return Ok(None) };
        #[cfg(not(feature = "no-disks"))]
        if self.node == RamFs::ROOT && let Some(m) = crate::mounts::get(&name) {
            let root = m.volume.lock().info(0).ok_or(Error::BadHandle)?;
            return Ok(Some(describe(root, &name)));
        }
        Ok(Some(describe(info, &name)))
    }
}

pub fn read_path(ptr: u64, len: u64) -> Result<String, Error> {
    if len > PATH_MAX {
        return Err(Error::TooLong);
    }
    // An empty path is wrong wherever it is (and `""` in Rust points nowhere in particular).
    if len == 0 {
        return Err(Error::BadPath);
    }
    let mut bytes = alloc::vec![0; len as usize];
    copy_from_user(ptr, &mut bytes).ok_or(Error::BadAddress)?;
    String::from_utf8(bytes).map_err(|_| Error::BadPath)
}

/// Open a file (or a folder, to list it) and return its handle.
pub fn open(ptr: u64, len: u64, flags: u64) -> Result<i64, Error> {
    let write = flags & WRITE != 0;
    if flags & !ALL_FLAGS != 0 || flags & (READ | WRITE) == 0 || (flags & (CREATE | TRUNCATE) != 0 && !write) {
        return Err(Error::BadFlags);
    }
    let path = read_path(ptr, len)?;
    // Room in the table first, so a refused open never leaves a new file behind.
    if table(|t| t.len() >= MAX_OPEN && t.iter().all(Option::is_some))? {
        return Err(Error::TooManyOpen);
    }
    let file = resolve(&path, flags)?;
    table(|t| match t.iter().position(Option::is_none) {
        Some(h) => {
            t[h] = Some(file);
            h
        }
        None => {
            t.push(Some(file));
            t.len() - 1
        }
    })
    .map(|h| h as i64)
}

/// Common path for opening and executing. Check access before any creation or truncation.
fn resolve(path: &str, flags: u64) -> Result<OpenFile, Error> {
    let names = path::split(path).map_err(|_| Error::BadPath)?;
    let write = flags & WRITE != 0;
    if write && (names.len() < 2 || proc::is_fuzz()) {
        return Err(Error::NotAllowed);
    }
    #[cfg(not(feature = "no-disks"))]
    if let Some(m) = names.first().and_then(|n| crate::mounts::get(n)) {
        if write && !m.writable { return Err(Error::NotAllowed); }
        #[cfg(feature = "disk-write")]
        if write {
            let node = m.open_write(&names[1..], flags)?;
            return Ok(OpenFile { node, source: Source::Fat(m), kind: Kind::File, read: flags & READ != 0, write, pos: 0 });
        }
        let v = m.volume.lock();
        let node = v.lookup(&names[1..])?;
        let kind = v.info(node).ok_or(Error::BadHandle)?.kind;
        return Ok(OpenFile { node, source: Source::Fat(m), kind, read: true, write: false, pos: 0 });
    }
    if write && names[0] != WRITABLE { return Err(Error::NotAllowed); }
    fs::with(|fs| {
        let id = match fs.lookup(path) {
            Ok(id) => id,
            Err(ramfs::Error::NotFound) if flags & CREATE != 0 => {
                let _promise = proc::Promise::new(NODE_ROOM).ok_or(Error::NoSpace)?;
                fs.create_file(path, Cow::Owned(Vec::new()))?
            }
            Err(e) => return Err(Error::from(e)),
        };
        let kind = fs.info(id)?.kind;
        if kind == Kind::Dir && write {
            return Err(Error::IsADir);
        }
        if flags & TRUNCATE != 0 {
            fs.set_size(id, 0)?;
        }
        Ok(OpenFile { node: id, source: Source::Ram(fs.stamp(id)?), kind, read: flags & READ != 0, write, pos: 0 })
    })
}

/// Scratch files only. Renaming never replaces a file or crosses a directory.
#[cfg(all(feature = "disk-write", not(feature = "no-disks")))]
pub fn change_name(ptr: u64, len: u64, to: Option<(u64, u64)>) -> Result<i64, Error> {
    if proc::is_fuzz() { return Err(Error::NotAllowed); }
    let path = read_path(ptr, len)?;
    let names = path::split(&path).map_err(|_| Error::BadPath)?;
    if names.len() < 2 { return Err(Error::NotAllowed); }
    let m = crate::mounts::get(names[0]).ok_or(Error::NotAllowed)?;
    if let Some((p, n)) = to {
        let dest = read_path(p, n)?;
        let parts = path::split(&dest).map_err(|_| Error::BadPath)?;
        let (name, dir) = parts.split_last().ok_or(Error::BadPath)?;
        if dir != &names[..names.len()-1] { return Err(Error::NotAllowed); }
        m.change_name(&names[1..], Some(name))
    } else {
        m.change_name(&names[1..], None)
    }
}

pub fn close(handle: u64) -> Result<i64, Error> {
    table(|t| t.get_mut(handle as usize).and_then(Option::take).is_some())?.then_some(0).ok_or(Error::BadHandle)
}

/// Read from the handle's position into the program's buffer; how many bytes (0 at the end).
pub fn read(handle: u64, buf: u64, len: u64) -> Result<i64, Error> {
    let f = get(handle)?;
    if f.kind == Kind::Dir {
        return Err(Error::IsADir);
    }
    if !f.read {
        return Err(Error::NotAllowed);
    }
    let mut data = alloc::vec![0; len.min(CHUNK) as usize];
    let n = f.read_at(f.pos, &mut data)?;
    copy_to_user(buf, &data[..n]).ok_or(Error::BadAddress)?;
    set_pos(handle, f.pos + n as u64)?;
    Ok(n as i64)
}

/// Write the program's bytes at the handle's position (the file grows as needed).
pub fn write(handle: u64, buf: u64, len: u64) -> Result<i64, Error> {
    let f = get(handle)?;
    if f.kind == Kind::Dir {
        return Err(Error::IsADir);
    }
    if !f.write {
        return Err(Error::NotAllowed);
    }
    let mut data = alloc::vec![0; len.min(CHUNK) as usize];
    copy_from_user(buf, &mut data).ok_or(Error::BadAddress)?;
    let n = match f.source {
        Source::Ram(_) => fs::with(|fs| {
            check(fs, &f)?;
            // Files live in the kernel's memory: they must not use up what it needs itself.
            let _promise = match fs.write_needs(f.node, f.pos, data.len())? {
                0 => None,
                bytes => Some(proc::Promise::new(bytes as u64 + NODE_ROOM).ok_or(Error::NoSpace)?),
            };
            fs.write(f.node, f.pos, &data).map_err(Error::from)
        })?,
        #[cfg(all(feature = "disk-write", not(feature = "no-disks")))]
        Source::Fat(m) => m.write(f.node, f.pos, &data)?,
        #[cfg(not(any(feature = "disk-write", feature = "no-disks")))]
        Source::Fat(_) => return Err(Error::NotAllowed),
    };
    set_pos(handle, f.pos + n as u64)?;
    Ok(n as i64)
}

/// Move the handle's position (from the start of the file; past the end is allowed).
pub fn seek(handle: u64, pos: u64) -> Result<i64, Error> {
    let f = get(handle)?;
    if f.kind == Kind::Dir {
        return Err(Error::IsADir);
    }
    f.info()?;
    set_pos(handle, pos)?;
    Ok(0)
}

/// Largest program file `load` reads.
pub const LOAD_MAX: u64 = 16 << 20;

/// A whole file, for starting a program from it: borrowed if it is unchanged boot archive
/// contents, otherwise copied `CHUNK` bytes per lock.
pub fn load(path: &str) -> Result<Cow<'static, [u8]>, Error> {
    let file = resolve(path, READ)?;
    if file.kind == Kind::Dir {
        return Err(Error::IsADir);
    }
    match file.source {
        Source::Ram(_) => {
            if let Some(data) = fs::with(|fs| fs.archive_data(file.node)) {
                return Ok(Cow::Borrowed(data));
            }
        }
        #[cfg(not(feature = "no-disks"))]
        Source::Fat(_) => {}
    }
    let size = file.info()?.size;
    if size > LOAD_MAX {
        return Err(Error::BadFile);
    }
    // The file size comes from an untrusted disk. A failed allocation must not panic the kernel.
    let promise = proc::Promise::new(size + NODE_ROOM).ok_or(Error::NoMemory)?;
    let mut data = Vec::new();
    data.try_reserve_exact(size as usize).map_err(|_| Error::NoMemory)?;
    drop(promise);
    data.resize(size as usize, 0);
    for (i, piece) in data.chunks_mut(CHUNK as usize).enumerate() {
        let n = file.read_at(i as u64 * CHUNK, piece)?;
        if n != piece.len() {
            return Err(Error::BadFile); // cut short while being read
        }
    }
    Ok(Cow::Owned(data))
}

/// Kind and size (bytes, or entries for a folder), as two little-endian u64.
fn describe(info: Info, name: &str) -> Vec<u8> {
    let kind = if info.kind == Kind::Dir { KIND_DIR } else { KIND_FILE };
    let mut out = Vec::with_capacity(16 + name.len());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&info.size.to_le_bytes());
    out.extend_from_slice(name.as_bytes());
    out
}

/// Entry `index` of an open folder: kind, size and name (16 + name bytes) into the buffer.
/// Returns the bytes written, or 0 past the last entry.
pub fn list(handle: u64, index: u64, buf: u64, len: u64) -> Result<i64, Error> {
    let f = get(handle)?;
    if f.kind != Kind::Dir {
        return Err(Error::NotADir);
    }
    let entry = f.entry(index)?;
    let Some(entry) = entry else { return Ok(0) };
    if entry.len() as u64 > len {
        return Err(Error::TooLong);
    }
    copy_to_user(buf, &entry).ok_or(Error::BadAddress)?;
    Ok(entry.len() as i64)
}

/// Kind and size of an open file or folder: 16 bytes into the buffer.
pub fn info(handle: u64, buf: u64) -> Result<i64, Error> {
    let f = get(handle)?;
    let out = describe(f.info()?, "");
    copy_to_user(buf, &out).ok_or(Error::BadAddress)?;
    Ok(0)
}
