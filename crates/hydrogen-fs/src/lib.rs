//! File-system pieces that need no hardware, so `cargo test` can check them on the host:
//!
//! - [`path`]: what a valid path looks like.
//! - [`tar`]: reads the boot archive (POSIX `ustar`). Untrusted input: every number is checked,
//!   anything unusual is refused.
//! - [`ramfs`]: folders and files in memory. Files from the archive are not copied until
//!   they are changed.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod fat;
pub mod partition;
pub mod path;
pub mod ramfs;
pub mod tar;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod disk_tests;
