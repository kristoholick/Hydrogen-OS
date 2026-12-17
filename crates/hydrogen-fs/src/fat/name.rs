//! VFAT names arrive in reverse order before the short entry, sometimes across sectors.
//! Keep only a bounded run of slots. A malformed run must never rename another file.

use crate::{partition::{Result, word}, path};
use alloc::{string::String, vec::Vec};

#[derive(Default)]
pub(super) struct LongName {
    units: Vec<u16>,
    next: u8,
    checksum: u8,
}

impl LongName {
    #[cfg(feature = "disk-write")]
    pub fn slots(&self) -> usize { self.units.len() / 13 }

    pub fn pending(&self) -> bool {
        !self.units.is_empty()
    }

    pub fn push(&mut self, e: &[u8]) -> Result<()> {
        let n = e[0] & !0x40;
        if !(1..=20).contains(&n) || e[12] != 0 || word(e, 26) != 0 {
            return Err("invalid long name slot");
        }
        if e[0] & 0x40 != 0 {
            if self.pending() {
                return Err("orphaned long name");
            }
            self.units.resize(n as usize * 13, 0);
            self.next = n;
            self.checksum = e[13];
        }
        if n != self.next || self.checksum != e[13] {
            return Err("long name out of sequence");
        }
        self.next -= 1;
        let start = self.next as usize * 13;
        for (i, off) in [1,3,5,7,9,14,16,18,20,22,24,28,30].into_iter().enumerate() {
            self.units[start + i] = word(e, off);
        }
        Ok(())
    }

    pub fn finish(&mut self, e: &[u8], alias: &str) -> Result<String> {
        if !self.pending() {
            return Ok(String::from(alias));
        }
        let sum = e[..11].iter().fold(0u8, |a, b| a.rotate_right(1).wrapping_add(*b));
        if self.next != 0 || self.checksum != sum {
            return Err("long name checksum or sequence");
        }
        let units = core::mem::take(&mut self.units);
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        if end == 0 || end > 255 || end <= units.len() - 13 || units[..end].contains(&0xffff)
            || units.iter().skip(end + 1).any(|&u| u != 0xffff)
        {
            return Err("invalid long name length or padding");
        }
        let name = String::from_utf16(&units[..end]).map_err(|_| "invalid UTF-16")?;
        if !path::valid_name(&name) || name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
            || name.ends_with([' ', '.'])
        {
            return Err("invalid long name");
        }
        Ok(name)
    }
}

pub(super) fn short(e: &[u8]) -> Result<String> {
    let mut name = String::new();
    for (part, mask) in [(&e[..8], 8), (&e[8..11], 16)] {
        let len = part.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
        if mask == 8 && len == 0 {
            return Err("empty short name");
        }
        if mask == 16 && len > 0 {
            name.push('.');
        }
        for &b in &part[..len] {
            if !b.is_ascii_graphic() || b"\"*+,./:;<=>?[\\]|".contains(&b) {
                return Err("unsupported short name");
            }
            name.push(if e[12] & mask != 0 { b.to_ascii_lowercase() } else { b } as char);
        }
    }
    Ok(name)
}
