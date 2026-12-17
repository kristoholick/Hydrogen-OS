//! Files and folders (Phase 5.3). Paths are absolute, like `/boot/hello.txt`; there is no
//! current folder yet. Outside the scratch test build only `/tmp` is writable (lost at reboot).
//!
//! ```ignore
//! let text = libhydrogen::fs::read("/boot/hello.txt")?;
//! for e in libhydrogen::fs::list("/boot")? { println!("{} {}", e.name, e.size); }
//! ```
//!
//! Errors are the kernel's negative numbers (`sys::NOT_FOUND`, …).

use crate::sys;
use alloc::string::String;
use alloc::vec::Vec;

pub const READ: u64 = 1;
pub const WRITE: u64 = 2;
/// Make the file (empty) if it isn't there. Needs `WRITE`.
pub const CREATE: u64 = 4;
/// Cut the file to 0 bytes when opening. Needs `WRITE`.
pub const TRUNCATE: u64 = 8;
/// Open files a program may have at once.
pub const MAX_OPEN: usize = 64;
/// Most bytes one `read` or `write` call moves.
pub const CHUNK: usize = 64 * 1024;
/// Longest name in a folder, in bytes.
pub const NAME_MAX: usize = 255;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Dir,
}

/// Size is in bytes for a file, in entries for a folder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Info {
    pub kind: Kind,
    pub size: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: u64,
}

fn result(r: i64) -> Result<u64, i64> {
    if r < 0 { Err(r) } else { Ok(r as u64) }
}

/// QEMU scratch build only. Both paths must have the same parent.
pub fn rename(from: &str, to: &str) -> Result<(), i64> {
    // SAFETY: rename reads the two paths and does not write to program memory.
    let r = unsafe {
        sys::call4(sys::RENAME, from.as_ptr() as u64, from.len() as u64, to.as_ptr() as u64, to.len() as u64)
    };
    result(r).map(|_| ())
}

/// QEMU scratch build only. Remove a file, invalidating open handles to it.
pub fn delete(path: &str) -> Result<(), i64> {
    result(sys::plain(sys::DELETE, path.as_ptr() as u64, path.len() as u64)).map(|_| ())
}

/// Kind and size as the kernel writes them: two little-endian u64.
fn info_from(b: &[u8]) -> Info {
    let word = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    Info { kind: if word(0) == 2 { Kind::Dir } else { Kind::File }, size: word(8) }
}

/// An open file or folder. Closed when dropped.
pub struct File {
    handle: u64,
}

impl File {
    /// Open with `READ`, `WRITE`, `CREATE`, `TRUNCATE` (combined with `|`). Folders are opened
    /// with `READ` to list them.
    pub fn open(path: &str, flags: u64) -> Result<File, i64> {
        // SAFETY: `open` only reads the path.
        let handle = result(unsafe { sys::call4(sys::OPEN, path.as_ptr() as u64, path.len() as u64, flags, 0) })?;
        Ok(File { handle })
    }

    /// The kernel's number for this file (meaningful only in this program).
    pub fn handle(&self) -> u64 {
        self.handle
    }

    /// Read from the current position; how many bytes (0 at the end, at most `CHUNK`).
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, i64> {
        // SAFETY: the kernel writes at most `buf.len()` bytes, into `buf`, which we hold mutably.
        result(unsafe { sys::call4(sys::READ, self.handle, buf.as_mut_ptr() as u64, buf.len() as u64, 0) }).map(|n| n as usize)
    }

    /// Everything from the current position to the end.
    pub fn read_to_end(&mut self) -> Result<Vec<u8>, i64> {
        let mut out = Vec::new();
        let mut buf = alloc::vec![0; 4096];
        loop {
            match self.read(&mut buf)? {
                0 => return Ok(out),
                n => out.extend_from_slice(&buf[..n]),
            }
        }
    }

    /// Write at the current position; how many bytes were taken (at most `CHUNK`).
    pub fn write(&mut self, data: &[u8]) -> Result<usize, i64> {
        // SAFETY: `write` only reads the buffer.
        result(unsafe { sys::call4(sys::WRITE, self.handle, data.as_ptr() as u64, data.len() as u64, 0) }).map(|n| n as usize)
    }

    pub fn write_all(&mut self, mut data: &[u8]) -> Result<(), i64> {
        while !data.is_empty() {
            let n = self.write(data)?;
            data = &data[n..];
        }
        Ok(())
    }

    /// Move to `pos` bytes from the start (past the end is allowed: writing there fills the gap
    /// with zeros).
    pub fn seek(&mut self, pos: u64) -> Result<(), i64> {
        result(sys::plain(sys::SEEK, self.handle, pos)).map(|_| ())
    }

    pub fn info(&self) -> Result<Info, i64> {
        let mut b = [0u8; 16];
        // SAFETY: the kernel writes 16 bytes into `b`.
        result(unsafe { sys::call4(sys::INFO, self.handle, b.as_mut_ptr() as u64, 0, 0) })?;
        Ok(info_from(&b))
    }

    /// Entry `index` of an open folder (in name order), or `None` past the last one.
    pub fn entry(&self, index: u64) -> Result<Option<Entry>, i64> {
        let mut b = [0u8; 16 + NAME_MAX];
        // SAFETY: the kernel writes at most `b.len()` bytes into `b`.
        let n = result(unsafe { sys::call4(sys::LIST, self.handle, index, b.as_mut_ptr() as u64, b.len() as u64) })? as usize;
        if n == 0 {
            return Ok(None);
        }
        let Info { kind, size } = info_from(&b);
        Ok(Some(Entry { name: String::from_utf8_lossy(&b[16..n]).into_owned(), kind, size }))
    }

    /// Close now and hear about errors (dropping closes too, silently).
    pub fn close(self) -> Result<(), i64> {
        let handle = self.handle;
        core::mem::forget(self);
        result(sys::plain(sys::CLOSE, handle, 0)).map(|_| ())
    }
}

impl Drop for File {
    fn drop(&mut self) {
        sys::plain(sys::CLOSE, self.handle, 0);
    }
}

/// The whole file.
pub fn read(path: &str) -> Result<Vec<u8>, i64> {
    File::open(path, READ)?.read_to_end()
}

/// Make or replace a file under `/tmp` with `data`.
pub fn write(path: &str, data: &[u8]) -> Result<(), i64> {
    File::open(path, WRITE | CREATE | TRUNCATE)?.write_all(data)
}

/// Every entry of a folder, in name order.
pub fn list(path: &str) -> Result<Vec<Entry>, i64> {
    let dir = File::open(path, READ)?;
    let mut out = Vec::new();
    while let Some(e) = dir.entry(out.len() as u64)? {
        out.push(e);
    }
    Ok(out)
}

pub fn info(path: &str) -> Result<Info, i64> {
    File::open(path, READ)?.info()
}
