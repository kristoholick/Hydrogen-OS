//! Partition tables (Phase 5.7): GPT, MBR, or none (a file system over the whole disk, as
//! `mformat` makes by default and many USB sticks are). Read-only, untrusted input: every
//! partition must lie inside the disk and not overlap another, GPT checksums must match.
//!
//! Only the primary GPT is read. If it is damaged the table is refused rather than guessed
//! (the backup copy at the end of the disk could be added later).

use crate::ReadAt;
use crate::fat;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    Io,
    /// No partition table and no file system on the whole disk.
    NoTable,
    /// A table that does not add up (says what).
    Damaged(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scheme {
    /// No table: one file system over the whole disk.
    Whole,
    Mbr,
    Gpt,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The whole disk (no table).
    Whole,
    /// MBR type byte.
    Mbr(u8),
    /// GPT "Microsoft basic data" (FAT, exFAT, NTFS).
    BasicData,
    /// GPT EFI system partition (FAT).
    EfiSystem,
    /// Any other GPT type.
    OtherGpt,
}

impl Kind {
    /// Could hold FAT32 by its type? (Reading still checks the boot sector.)
    pub fn may_be_fat(self) -> bool {
        match self {
            Kind::Whole | Kind::BasicData | Kind::EfiSystem => true,
            // FAT32 (CHS / LBA), their hidden forms, EFI system
            Kind::Mbr(t) => matches!(t, 0x0B | 0x0C | 0x1B | 0x1C | 0xEF),
            Kind::OtherGpt => false,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Partition {
    /// 1 = first entry of the table (the place in the table, as other systems count).
    pub number: usize,
    pub first_lba: u64,
    pub sectors: u64,
    pub kind: Kind,
    /// GPT partition name ("" for MBR).
    pub name: String,
}

const BASIC_DATA: [u8; 16] = [0xA2, 0xA0, 0xD0, 0xEB, 0xE5, 0xB9, 0x33, 0x44, 0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7];
const EFI_SYSTEM: [u8; 16] = [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B];
/// Most GPT entries read (the usual table has 128).
const GPT_ENTRIES_MAX: u64 = 1024;

fn u32_at(b: &[u8], at: usize) -> u64 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as u64
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut x = [0u8; 8];
    x.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(x)
}

/// CRC-32 (IEEE 802.3), as GPT uses.
pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |mut c, &b| {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
        c
    })
}

/// Find the partitions of a disk of `sectors` sectors of `sector_size` bytes.
pub fn scan(dev: &mut impl ReadAt, sector_size: u64, sectors: u64) -> Result<(Scheme, Vec<Partition>), Error> {
    if !matches!(sector_size, 512 | 1024 | 2048 | 4096) || sectors < 2 {
        return Err(Error::NoTable);
    }
    let mut first = vec![0u8; sector_size as usize];
    dev.read_at(0, &mut first).map_err(|_| Error::Io)?;
    if fat::looks_like_fat32(&first[..512]) {
        let whole = Partition { number: 1, first_lba: 0, sectors, kind: Kind::Whole, name: String::new() };
        return Ok((Scheme::Whole, vec![whole]));
    }
    if first[510] != 0x55 || first[511] != 0xAA {
        return Err(Error::NoTable);
    }
    let raw: Vec<&[u8]> = (0..4).map(|i| &first[446 + 16 * i..462 + 16 * i]).collect();
    if raw.iter().any(|e| e[0] != 0x00 && e[0] != 0x80) {
        return Err(Error::Damaged("MBR entry with a bad boot flag"));
    }
    if raw.iter().any(|e| e[4] == 0xEE) {
        return gpt(dev, sector_size, sectors).map(|p| (Scheme::Gpt, p));
    }
    let mut parts = Vec::new();
    for (i, e) in raw.iter().enumerate() {
        let (kind, start, count) = (e[4], u32_at(e, 8), u32_at(e, 12));
        if kind == 0 || count == 0 {
            continue;
        }
        if start == 0 {
            return Err(Error::Damaged("MBR partition starts at sector 0"));
        }
        parts.push(Partition { number: i + 1, first_lba: start, sectors: count, kind: Kind::Mbr(kind), name: String::new() });
    }
    check_layout(&parts, sectors)?;
    Ok((Scheme::Mbr, parts))
}

/// Inside the disk, and no two overlapping.
fn check_layout(parts: &[Partition], sectors: u64) -> Result<(), Error> {
    for p in parts {
        if p.first_lba.checked_add(p.sectors).is_none_or(|end| end > sectors) {
            return Err(Error::Damaged("partition reaches past the end of the disk"));
        }
    }
    for (i, a) in parts.iter().enumerate() {
        for b in &parts[i + 1..] {
            if a.first_lba < b.first_lba + b.sectors && b.first_lba < a.first_lba + a.sectors {
                return Err(Error::Damaged("partitions overlap"));
            }
        }
    }
    Ok(())
}

fn gpt(dev: &mut impl ReadAt, sector_size: u64, sectors: u64) -> Result<Vec<Partition>, Error> {
    let mut h = vec![0u8; sector_size as usize];
    dev.read_at(sector_size, &mut h).map_err(|_| Error::Io)?;
    if &h[..8] != b"EFI PART" {
        return Err(Error::Damaged("protective MBR, but no GPT header"));
    }
    let size = u32_at(&h, 12);
    if !(92..=sector_size).contains(&size) {
        return Err(Error::Damaged("GPT header size"));
    }
    let stored = u32_at(&h, 16) as u32;
    let mut copy = h[..size as usize].to_vec();
    copy[16..20].fill(0);
    if crc32(&copy) != stored {
        return Err(Error::Damaged("GPT header checksum"));
    }
    let (my_lba, first_usable, last_usable) = (u64_at(&h, 24), u64_at(&h, 40), u64_at(&h, 48));
    let (entries_lba, count, entry_size) = (u64_at(&h, 72), u32_at(&h, 80), u32_at(&h, 84));
    if my_lba != 1 || first_usable > last_usable || last_usable >= sectors {
        return Err(Error::Damaged("GPT header layout"));
    }
    if count > GPT_ENTRIES_MAX || !(128..=4096).contains(&entry_size) || !entry_size.is_power_of_two() {
        return Err(Error::Damaged("GPT entry count or size"));
    }
    let bytes = count * entry_size;
    let array_sectors = bytes.div_ceil(sector_size);
    if entries_lba < 2 || entries_lba.checked_add(array_sectors).is_none_or(|end| end > sectors) {
        return Err(Error::Damaged("GPT entries outside the disk"));
    }
    let mut array = vec![0u8; bytes as usize];
    dev.read_at(entries_lba * sector_size, &mut array).map_err(|_| Error::Io)?;
    if crc32(&array) != u32_at(&h, 88) as u32 {
        return Err(Error::Damaged("GPT entries checksum"));
    }
    let mut parts = Vec::new();
    for (i, e) in array.chunks_exact(entry_size as usize).enumerate() {
        let kind = &e[..16];
        if kind.iter().all(|&b| b == 0) {
            continue; // unused
        }
        let (first, last) = (u64_at(e, 32), u64_at(e, 40));
        if first > last || first < first_usable || last > last_usable {
            return Err(Error::Damaged("GPT partition outside the usable area"));
        }
        let units: Vec<u16> = e[56..128].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
        let name = char::decode_utf16(units).map(|c| c.unwrap_or('?')).filter(|c| !c.is_control()).collect();
        let kind = if kind == BASIC_DATA {
            Kind::BasicData
        } else if kind == EFI_SYSTEM {
            Kind::EfiSystem
        } else {
            Kind::OtherGpt
        };
        parts.push(Partition { number: i + 1, first_lba: first, sectors: last - first + 1, kind, name });
    }
    check_layout(&parts, sectors)?;
    Ok(parts)
}
