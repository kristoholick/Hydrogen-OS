//! The boot archive: POSIX `ustar` (what `tar --format=ustar` writes).
//!
//! Untrusted input. The whole archive is checked before anything is handed out, so a damaged
//! archive changes nothing. Only plain files and folders are accepted; links, devices, and the
//! GNU and pax extensions are refused rather than half understood.

use crate::path;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

const BLOCK: usize = 512;
/// Most entries one archive may have.
pub const MAX_ENTRIES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Dir,
}

/// One file or folder. `path` is relative (`apps/hello`), without a trailing `/`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry<'a> {
    pub path: String,
    pub kind: Kind,
    pub data: &'a [u8],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// Shorter than its own headers say (`at` = offset of the header).
    Truncated { at: usize },
    BadChecksum { at: usize },
    /// Not a POSIX ustar header.
    NotUstar { at: usize },
    /// A size or checksum that is not a plain octal number.
    BadNumber { at: usize },
    /// A name that is not a valid relative path (`..`, `/` at the start, `//`, control
    /// characters, not UTF-8, …).
    BadName { at: usize },
    /// A kind of entry we do not take (the type letter): links, devices, extensions.
    Unsupported { at: usize, kind: u8 },
    /// The same path twice, or a file where a folder is needed.
    Duplicate { at: usize },
    /// Bytes other than zeros after the end marker.
    TrailingData { at: usize },
    TooMany,
}

/// Check the whole archive and list what is in it.
pub fn entries(archive: &[u8]) -> Result<Vec<Entry<'_>>, Error> {
    let mut out = Vec::new();
    let mut seen = Seen::default();
    let mut at = 0;
    loop {
        let header = archive.get(at..at + BLOCK).ok_or(Error::Truncated { at })?;
        if header.iter().all(|&b| b == 0) {
            // End marker. What follows may only be padding.
            if archive[at..].iter().any(|&b| b != 0) {
                return Err(Error::TrailingData { at });
            }
            return Ok(out);
        }
        let stored = octal(&header[148..156]).ok_or(Error::BadNumber { at })?;
        let sum: u64 = header.iter().enumerate().map(|(i, &b)| if (148..156).contains(&i) { 0x20 } else { b as u64 }).sum();
        if stored != sum {
            return Err(Error::BadChecksum { at });
        }
        if &header[257..263] != b"ustar\0" || &header[263..265] != b"00" {
            return Err(Error::NotUstar { at });
        }
        let size = octal(&header[124..136]).ok_or(Error::BadNumber { at })?;
        let kind = match header[156] {
            b'0' | 0 => Kind::File,
            b'5' => Kind::Dir,
            other => return Err(Error::Unsupported { at, kind: other }),
        };
        if kind == Kind::Dir && size != 0 {
            return Err(Error::BadNumber { at });
        }
        let path = name(header, kind).ok_or(Error::BadName { at })?;
        let start = at + BLOCK;
        let end = usize::try_from(size).ok().and_then(|s| start.checked_add(s)).ok_or(Error::Truncated { at })?;
        let next = end.div_ceil(BLOCK) * BLOCK;
        if next > archive.len() {
            return Err(Error::Truncated { at });
        }
        seen.add(&path, kind).ok_or(Error::Duplicate { at })?;
        out.push(Entry { path, kind, data: &archive[start..end] });
        if out.len() > MAX_ENTRIES {
            return Err(Error::TooMany);
        }
        at = next;
    }
}

/// An octal number: optional leading spaces, at least one digit, then only NULs or spaces.
fn octal(field: &[u8]) -> Option<u64> {
    let field = &field[field.iter().take_while(|&&b| b == b' ').count()..];
    let digits = field.iter().take_while(|b| (b'0'..=b'7').contains(b)).count();
    if digits == 0 || field[digits..].iter().any(|&b| b != 0 && b != b' ') {
        return None;
    }
    field[..digits].iter().try_fold(0u64, |n, &d| n.checked_mul(8)?.checked_add((d - b'0') as u64))
}

/// A text field: everything up to the first NUL.
fn text(field: &[u8]) -> Option<&str> {
    let len = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    core::str::from_utf8(&field[..len]).ok()
}

/// `prefix/name`, checked as a relative path; one trailing `/` only on folders.
fn name(header: &[u8], kind: Kind) -> Option<String> {
    let (name, prefix) = (text(&header[0..100])?, text(&header[345..500])?);
    let mut full = String::new();
    if !prefix.is_empty() {
        full.push_str(prefix);
        full.push('/');
    }
    full.push_str(name);
    if kind == Kind::Dir {
        full = String::from(full.strip_suffix('/').unwrap_or(&full));
    }
    path::relative(&full).ok()?;
    Some(full)
}

/// What the archive has named so far: every path with its kind (folders also when only
/// implied by a file inside them), and the paths that had an entry of their own.
#[derive(Default)]
struct Seen {
    kinds: BTreeMap<String, Kind>,
    listed: BTreeSet<String>,
}

impl Seen {
    /// Note `path`; `None` if it had an entry already, or if it or one of its folders is
    /// already known as the other kind.
    fn add(&mut self, path: &str, kind: Kind) -> Option<()> {
        for (i, _) in path.match_indices('/') {
            if *self.kinds.entry(String::from(&path[..i])).or_insert(Kind::Dir) == Kind::File {
                return None;
            }
        }
        if !self.listed.insert(String::from(path)) || *self.kinds.entry(String::from(path)).or_insert(kind) != kind {
            return None;
        }
        Some(())
    }
}
