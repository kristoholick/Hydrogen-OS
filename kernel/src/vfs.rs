//! Files for programs (Phase 5.3): the one layer between the file system calls and the file
//! systems: the one in memory (`fs`) and, from Phase 5.7, FAT32 disks mounted at `/disk0`,
//! `/disk1`, ... (`mounts`, read-only).
//!
//! Paths are absolute (`/boot/hello.txt`). Each program has its own table of open files, so a
//! handle is a small number that means something only to the program that opened it, and the
//! table goes away with the program. Programs may change files only under `/tmp`: `/boot`
//! holds the programs themselves and is read-only to them, and disks are read-only to everyone.
//!
//! The file system lock keeps interrupts off, so it is never held while program memory is
//! touched: data goes through a kernel buffer, at most `CHUNK` bytes per call. Disk reads hold
//! the mount lock instead (interrupts on), also never while program memory is touched.

use crate::arch::x86_64::space::{copy_from_user, copy_to_user};
use crate::syscall::Error;
use crate::{fs, mounts, proc, sched};
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use hydrogen_fs::fat;
use hydrogen_fs::path;
use hydrogen_fs::ramfs::{self, Kind, NodeId, RamFs};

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
/// The only folder whose contents programs may change.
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

impl From<fat::Error> for Error {
    fn from(e: fat::Error) -> Self {
        match e {
            fat::Error::NotFound => Self::NotFound,
            fat::Error::NotADir => Self::NotADir,
            fat::Error::IsADir => Self::IsADir,
            fat::Error::BadPath => Self::BadPath,
            fat::Error::Io | fat::Error::NotFat(_) | fat::Error::Damaged(_) => Self::DiskError,
        }
    }
}

/// Where an open file is.
#[derive(Clone, Copy)]
enum Place {
    /// In the file system in memory. `stamp`: the node's stamp when opened; if it changed, the
    /// file is gone and the number reused.
    Memory { node: NodeId, stamp: u64 },
    /// On a mounted disk (read-only, so what was found stays valid).
    Disk { mount: usize, node: fat::Node },
}

#[derive(Clone, Copy)]
struct OpenFile {
    place: Place,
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
fn check(fs: &RamFs, node: NodeId, stamp: u64) -> Result<(), Error> {
    if fs.stamp(node) == Ok(stamp) { Ok(()) } else { Err(Error::BadHandle) }
}

/// A path on a mounted disk: the mount and the names inside it.
fn on_disk<'a>(names: &'a [&'a str]) -> Option<(usize, &'a [&'a str])> {
    let (first, rest) = names.split_first()?;
    mounts::find(first).map(|m| (m, rest))
}

fn kind_of(k: fat::Kind) -> Kind {
    match k {
        fat::Kind::File => Kind::File,
        fat::Kind::Dir => Kind::Dir,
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
    let names = path::split(&path).map_err(|_| Error::BadPath)?;
    // Random programs (fuzz build) only read: what they wrote would stay in memory.
    if write && (names.len() < 2 || names[0] != WRITABLE || proc::is_fuzz()) {
        return Err(Error::NotAllowed);
    }
    // Room in the table first, so a refused open never leaves a new file behind.
    if table(|t| t.len() >= MAX_OPEN && t.iter().all(Option::is_some))? {
        return Err(Error::TooManyOpen);
    }
    if let Some((mount, rest)) = on_disk(&names) {
        let node = mounts::lookup(mount, rest)?;
        let file = OpenFile { place: Place::Disk { mount, node }, kind: kind_of(node.kind), read: true, write: false, pos: 0 };
        return insert(file);
    }
    let file = fs::with(|fs| {
        let id = match fs.lookup(&path) {
            Ok(id) => id,
            Err(ramfs::Error::NotFound) if flags & CREATE != 0 => fs.create_file(&path, Cow::Owned(Vec::new()))?,
            Err(e) => return Err(Error::from(e)),
        };
        let kind = fs.info(id)?.kind;
        if kind == Kind::Dir && write {
            return Err(Error::IsADir);
        }
        if flags & TRUNCATE != 0 {
            fs.set_size(id, 0)?;
        }
        let place = Place::Memory { node: id, stamp: fs.stamp(id)? };
        Ok(OpenFile { place, kind, read: flags & READ != 0, write, pos: 0 })
    })?;
    insert(file)
}

/// Put an open file into the lowest free slot of the caller's table.
fn insert(file: OpenFile) -> Result<i64, Error> {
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
    let n = match f.place {
        Place::Memory { node, stamp } => fs::with(|fs| {
            check(fs, node, stamp)?;
            fs.read(node, f.pos, &mut data).map_err(Error::from)
        })?,
        Place::Disk { mount, node } => mounts::read(mount, &node, f.pos, &mut data)?,
    };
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
    let Place::Memory { node, stamp } = f.place else { return Err(Error::NotAllowed) };
    let mut data = alloc::vec![0; len.min(CHUNK) as usize];
    copy_from_user(buf, &mut data).ok_or(Error::BadAddress)?;
    let n = fs::with(|fs| {
        check(fs, node, stamp)?;
        fs.write(node, f.pos, &data).map_err(Error::from)
    })?;
    set_pos(handle, f.pos + n as u64)?;
    Ok(n as i64)
}

/// Move the handle's position (from the start of the file; past the end is allowed).
pub fn seek(handle: u64, pos: u64) -> Result<i64, Error> {
    let f = get(handle)?;
    if f.kind == Kind::Dir {
        return Err(Error::IsADir);
    }
    if let Place::Memory { node, stamp } = f.place {
        fs::with(|fs| check(fs, node, stamp))?;
    }
    set_pos(handle, pos)?;
    Ok(0)
}

/// Largest program file `load` reads.
pub const LOAD_MAX: u64 = 16 << 20;

/// A whole file, for starting a program from it: borrowed if it is unchanged boot archive
/// contents, otherwise copied `CHUNK` bytes per lock.
pub fn load(path: &str) -> Result<Cow<'static, [u8]>, Error> {
    let names = path::split(path).map_err(|_| Error::BadPath)?;
    if let Some((mount, rest)) = on_disk(&names) {
        let node = mounts::lookup(mount, rest)?;
        if node.kind == fat::Kind::Dir {
            return Err(Error::IsADir);
        }
        if node.size > LOAD_MAX {
            return Err(Error::BadFile);
        }
        let mut data = alloc::vec![0; node.size as usize];
        for (i, piece) in data.chunks_mut(CHUNK as usize).enumerate() {
            if mounts::read(mount, &node, i as u64 * CHUNK, piece)? != piece.len() {
                return Err(Error::BadFile);
            }
        }
        return Ok(Cow::Owned(data));
    }
    let (id, stamp, size, archive) = fs::with(|fs| {
        let id = fs.lookup(path)?;
        let info = fs.info(id)?;
        if info.kind == Kind::Dir {
            return Err(Error::IsADir);
        }
        Ok((id, fs.stamp(id)?, info.size, fs.archive_data(id)))
    })?;
    if let Some(data) = archive {
        return Ok(Cow::Borrowed(data));
    }
    if size > LOAD_MAX {
        return Err(Error::BadFile);
    }
    let mut data = alloc::vec![0; size as usize];
    for (i, piece) in data.chunks_mut(CHUNK as usize).enumerate() {
        let n = fs::with(|fs| {
            if fs.stamp(id) != Ok(stamp) {
                return Err(Error::NotFound); // removed while being read
            }
            fs.read(id, i as u64 * CHUNK, piece).map_err(Error::from)
        })?;
        if n != piece.len() {
            return Err(Error::BadFile); // cut short while being read
        }
    }
    Ok(Cow::Owned(data))
}

/// Kind and size (bytes, or entries for a folder), as two little-endian u64, then the name.
fn describe_as(kind: Kind, size: u64, name: &str) -> Vec<u8> {
    let kind = if kind == Kind::Dir { KIND_DIR } else { KIND_FILE };
    let mut out = Vec::with_capacity(16 + name.len());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(name.as_bytes());
    out
}

fn describe(fs: &RamFs, id: NodeId, name: &str) -> Result<Vec<u8>, Error> {
    let info = fs.info(id)?;
    Ok(describe_as(info.kind, info.size, name))
}

/// Size as `info` and `list` report it: bytes for a file, entries for a folder.
fn disk_size(mount: usize, node: &fat::Node) -> Result<u64, Error> {
    match node.kind {
        fat::Kind::File => Ok(node.size),
        fat::Kind::Dir => Ok(mounts::list(mount, node)?.len() as u64),
    }
}

/// Entry `index` of an open folder: kind, size and name (16 + name bytes) into the buffer.
/// Returns the bytes written, or 0 past the last entry.
pub fn list(handle: u64, index: u64, buf: u64, len: u64) -> Result<i64, Error> {
    let f = get(handle)?;
    if f.kind != Kind::Dir {
        return Err(Error::NotADir);
    }
    let entry = match f.place {
        Place::Memory { node, stamp } => fs::with(|fs| {
            check(fs, node, stamp)?;
            match fs.entry(node, index)? {
                Some((name, id)) => describe(fs, id, name).map(Some),
                None => Ok(None),
            }
        })?,
        Place::Disk { mount, node } => {
            let all = mounts::list(mount, &node)?;
            match usize::try_from(index).ok().and_then(|i| all.get(i)) {
                Some(e) => Some(describe_as(kind_of(e.node.kind), disk_size(mount, &e.node)?, &e.name)),
                None => None,
            }
        }
    };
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
    let out = match f.place {
        Place::Memory { node, stamp } => fs::with(|fs| {
            check(fs, node, stamp)?;
            describe(fs, node, "")
        })?,
        Place::Disk { mount, node } => describe_as(f.kind, disk_size(mount, &node)?, ""),
    };
    copy_to_user(buf, &out).ok_or(Error::BadAddress)?;
    Ok(0)
}
