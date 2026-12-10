//! File-system pieces that need no hardware, so `cargo test` can check them on the host:
//!
//! - [`path`]: what a valid path looks like.
//! - [`tar`]: reads the boot archive (POSIX `ustar`). Untrusted input: every number is checked,
//!   anything unusual is refused.
//! - [`ramfs`]: folders and files in memory. Files from the archive are not copied until
//!   they are changed.
//! - [`part`]: partition tables (GPT, MBR, none). Untrusted input.
//! - [`fat`]: FAT32, read-only. Untrusted input.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod fat;
pub mod part;
pub mod path;
pub mod ramfs;
pub mod tar;

/// Something bytes can be read from at any offset: a disk, a partition, or (in tests) a slice.
pub trait ReadAt {
    /// Fill all of `buf` with the bytes at `offset`, or fail (also when it reaches past the end).
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), ()>;
}

impl ReadAt for &[u8] {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), ()> {
        let start = usize::try_from(offset).map_err(|_| ())?;
        let end = start.checked_add(buf.len()).ok_or(())?;
        buf.copy_from_slice(self.get(start..end).ok_or(())?);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod fat_tests;
