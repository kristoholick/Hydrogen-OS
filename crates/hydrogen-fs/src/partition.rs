//! Read-only, whole-sector access. Validate the entire table, including partitions we skip.
//! Accept MBR primary and logical partitions, or GPT with matching primary and backup copies.

use alloc::{vec, vec::Vec};

pub type Result<T> = core::result::Result<T, &'static str>;

pub trait Disk {
    fn sector_size(&self) -> usize;
    fn sectors(&self) -> u64;
    fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Mbr,
    Gpt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partition {
    pub scheme: Scheme,
    pub start: u64,
    pub sectors: u64,
}

impl Partition {
    pub(crate) fn read(&self, disk: &mut impl Disk, offset: u64, out: &mut [u8]) -> Result<()> {
        let size = sector_size(disk)?;
        let count = (out.len() / size) as u64;
        if count == 0 || out.len() % size != 0 || offset >= self.sectors || count > self.sectors - offset
            || self.start >= disk.sectors() || self.sectors > disk.sectors() - self.start
        {
            return Err("read outside partition");
        }
        disk.read(self.start + offset, out)
    }
}

pub(crate) fn sector_size(disk: &impl Disk) -> Result<usize> {
    match disk.sector_size() {
        n @ (512 | 1024 | 2048 | 4096) => Ok(n),
        _ => Err("unsupported sector size"),
    }
}

// Only used with fixed offsets into records whose minimum sizes have already been checked.
pub(crate) fn word(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

pub(crate) fn dword(b: &[u8], i: usize) -> u32 {
    word(b, i) as u32 | (word(b, i + 2) as u32) << 16
}

fn qword(b: &[u8], i: usize) -> u64 {
    dword(b, i) as u64 | (dword(b, i + 4) as u64) << 32
}

fn check_range(ranges: &mut Vec<(u64, u64)>, first: u64, last: u64) -> Result<()> {
    if first > last || ranges.iter().any(|&(a, b)| a <= last && first <= b) {
        return Err("invalid or overlapping partitions");
    }
    ranges.push((first, last));
    Ok(())
}

/// Only partitions whose type could contain FAT32 are returned. Never treat a broken GPT as MBR.
pub fn scan(disk: &mut impl Disk) -> Result<Vec<Partition>> {
    let size = sector_size(disk)?;
    if disk.sectors() == 0 {
        return Err("empty disk");
    }
    let mut mbr = vec![0; size];
    disk.read(0, &mut mbr)?;
    let mut found = Vec::new();
    if word(&mbr, 510) != 0xaa55 {
        return Ok(found);
    }
    let mut ranges = Vec::new();
    let mut protective = false;
    let mut container = None;
    for e in mbr[446..510].chunks_exact(16) {
        let ty = e[4];
        if ty == 0 {
            continue;
        }
        let start = dword(e, 8) as u64;
        let sectors = dword(e, 12) as u64;
        if !matches!(e[0], 0 | 0x80) || start == 0 || sectors == 0 || start + sectors > disk.sectors() {
            return Err("invalid MBR entry");
        }
        check_range(&mut ranges, start, start + sectors - 1)?;
        if ty == 0xee {
            if start != 1 || sectors != (disk.sectors() - 1).min(u32::MAX as u64) {
                return Err("invalid protective MBR");
            }
            protective = true;
        } else if extended(ty) {
            if container.replace((start, sectors)).is_some() {
                return Err("multiple extended partitions");
            }
        } else if matches!(ty, 0x0b | 0x0c | 0xef) {
            found.push(Partition { scheme: Scheme::Mbr, start, sectors });
        }
    }
    if protective {
        if ranges.len() != 1 {
            return Err("hybrid MBR");
        }
        return gpt(disk, size);
    }
    if let Some((start, sectors)) = container {
        logical(disk, start, sectors, &mut found)?;
    }
    Ok(found)
}

fn extended(ty: u8) -> bool {
    matches!(ty, 0x05 | 0x0f | 0x85)
}

/// The logical partition is relative to its EBR, but the next EBR is relative to the
/// original extended partition. All offsets and lengths on disk are u32, widened before use.
fn logical(disk: &mut impl Disk, base: u64, len: u64, found: &mut Vec<Partition>) -> Result<()> {
    let mut buf = vec![0; sector_size(disk)?];
    let mut ranges = Vec::new();
    let mut at = base;
    for _ in 0..128 {
        // Also reject loops and links into the middle of a previous logical partition.
        check_range(&mut ranges, at, at)?;
        disk.read(at, &mut buf)?;
        if word(&buf, 510) != 0xaa55 || buf[482] != 0 || buf[498] != 0 {
            return Err("invalid extended boot record");
        }
        let ty = buf[450];
        let start = at + dword(&buf, 454) as u64;
        let sectors = dword(&buf, 458) as u64;
        if !matches!(buf[446], 0 | 0x80) || ty == 0 || extended(ty) || ty == 0xee
            || sectors == 0 || start + sectors > base + len
        {
            return Err("invalid logical partition");
        }
        check_range(&mut ranges, start, start + sectors - 1)?;
        if matches!(ty, 0x0b | 0x0c | 0xef) {
            found.push(Partition { scheme: Scheme::Mbr, start, sectors });
        }
        if buf[466] == 0 {
            return Ok(());
        }
        at = base + dword(&buf, 470) as u64;
        let span = dword(&buf, 474) as u64;
        if !extended(buf[466]) || span == 0 || at + span > base + len {
            return Err("invalid extended partition link");
        }
    }
    Err("too many logical partitions")
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb8_8320 } else { 0 };
        }
    }
    !crc
}

fn header(disk: &mut impl Disk, size: usize, at: u64, other: u64) -> Result<Vec<u8>> {
    let mut h = vec![0; size];
    disk.read(at, &mut h)?;
    let len = dword(&h, 12) as usize;
    let want = dword(&h, 16);
    h[16..20].fill(0);
    if &h[..8] != b"EFI PART" || dword(&h, 8) != 0x10000 || !(92..=size).contains(&len)
        || dword(&h, 20) != 0 || qword(&h, 24) != at || qword(&h, 32) != other
        || crc32(&h[..len]) != want
    {
        return Err("invalid GPT header");
    }
    Ok(h)
}

// GUIDs in their on-disk byte order: Microsoft basic data and EFI system partition.
const BASIC: [u8; 16] = [0xa2,0xa0,0xd0,0xeb,0xe5,0xb9,0x33,0x44,0x87,0xc0,0x68,0xb6,0xb7,0x26,0x99,0xc7];
const ESP: [u8; 16] = [0x28,0x73,0x2a,0xc1,0x1f,0xf8,0xd2,0x11,0xba,0x4b,0x00,0xa0,0xc9,0x3e,0xc9,0x3b];

fn gpt(disk: &mut impl Disk, size: usize) -> Result<Vec<Partition>> {
    let end = disk.sectors() - 1;
    let h = header(disk, size, 1, end)?;
    let backup = header(disk, size, end, 1)?;
    let (first, last) = (qword(&h, 40), qword(&h, 48));
    let (a, b) = (qword(&h, 72), qword(&backup, 72));
    let (count, stride) = (dword(&h, 80) as usize, dword(&h, 84) as usize);
    if h[40..72] != backup[40..72] || h[80..92] != backup[80..92] || first > last
        || count == 0 || count > 1024 || !matches!(stride, 128 | 256 | 512 | 1024)
    {
        return Err("invalid GPT geometry");
    }
    let len = count * stride;
    let sectors = len.div_ceil(size) as u64;
    if a < 2 || a >= first || sectors > first - a || b <= last || b >= end || sectors > end - b {
        return Err("GPT table outside reserved area");
    }
    let mut data = vec![0; sectors as usize * size];
    disk.read(a, &mut data)?;
    if crc32(&data[..len]) != dword(&h, 88) {
        return Err("GPT entry checksum");
    }
    let mut copy = vec![0; data.len()];
    disk.read(b, &mut copy)?;
    if copy[..len] != data[..len] {
        return Err("GPT copies disagree");
    }
    let mut ranges = Vec::new();
    let mut found = Vec::new();
    for entry in data[..len].chunks_exact(stride) {
        let ty = &entry[..16];
        if ty == [0; 16] {
            continue;
        }
        let (start, stop) = (qword(entry, 32), qword(entry, 40));
        if start < first || stop > last {
            return Err("GPT partition outside usable area");
        }
        check_range(&mut ranges, start, stop)?;
        if ty == BASIC || ty == ESP {
            found.push(Partition { scheme: Scheme::Gpt, start, sectors: stop - start + 1 });
        }
    }
    Ok(found)
}
