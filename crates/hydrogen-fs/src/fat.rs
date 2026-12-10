//! FAT32, read-only (Phase 5.7). Untrusted input: the disk may be damaged or made to hurt us,
//! so every number from it is checked before use, cluster chains are bounded (no endless
//! loops), and anything that does not add up is an error, never a panic.
//!
//! There is no write code in this module at all.
//!
//! The FAT type is decided by the layout of the boot sector (no FAT16 fields, root folder in a
//! cluster), as Linux does, not by the cluster count: small FAT32 test disks made by mtools
//! have fewer clusters than the Microsoft rule wants.
//!
//! Names: long names (VFAT, UTF-16, checked against their short name's checksum) when present,
//! otherwise the 8.3 short name (with the Windows NT lower-case flags). A long name that is not
//! a valid Hydrogen name (`path::valid_name`) falls back to the short name; an entry with
//! neither is left out, so every listed name can be opened.

use crate::ReadAt;
use crate::path;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// The disk could not be read there.
    Io,
    /// Not a FAT32 file system (says what did not fit).
    NotFat(&'static str),
    /// A FAT32 file system, but damaged (says where).
    Damaged(&'static str),
    NotFound,
    NotADir,
    IsADir,
    BadPath,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Dir,
}

/// Where a file or folder is: enough to read it again (FAT32 here is read-only, so this
/// stays true for as long as the disk is there).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Node {
    pub kind: Kind,
    /// Bytes (files); 0 for folders.
    pub size: u64,
    /// First cluster; 0 only for empty files.
    cluster: u32,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub name: String,
    pub node: Node,
}

/// Folders larger than this are damaged (the FAT format allows 65,536 entries of 32 bytes).
const DIR_MAX: u64 = 65_536 * 32;
const END_OF_CHAIN: u32 = 0x0FFF_FFF8;
const BAD_CLUSTER: u32 = 0x0FFF_FFF7;

#[derive(Clone, Debug)]
pub struct Volume {
    /// Bytes from the start of the volume to the FAT in use.
    fat: u64,
    /// Bytes from the start of the volume to cluster 2.
    data: u64,
    cluster_size: u64,
    /// Clusters 2 ..= clusters + 1 exist.
    clusters: u32,
    root: u32,
    label: String,
}

fn u16_at(b: &[u8], at: usize) -> u64 {
    u16::from_le_bytes([b[at], b[at + 1]]) as u64
}

fn u32_at(b: &[u8], at: usize) -> u64 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as u64
}

/// Does this 512-byte sector look like a FAT32 boot sector? (For telling a disk without a
/// partition table from one with: every check `Volume::open` makes on the sector alone.)
pub fn looks_like_fat32(sector: &[u8]) -> bool {
    parse_boot(sector, u64::MAX).is_ok()
}

struct Boot {
    bytes_per_sector: u64,
    cluster_size: u64,
    reserved: u64,
    fats: u64,
    active_fat: u64,
    fat_sectors: u64,
    total_sectors: u64,
    root: u32,
}

fn parse_boot(b: &[u8], len: u64) -> Result<Boot, Error> {
    if b.len() < 512 {
        return Err(Error::NotFat("boot sector too short"));
    }
    if b[510] != 0x55 || b[511] != 0xAA {
        return Err(Error::NotFat("no boot sector signature"));
    }
    if !(b[0] == 0xEB || b[0] == 0xE9) {
        return Err(Error::NotFat("no jump instruction at the start"));
    }
    let bytes_per_sector = u16_at(b, 11);
    if !matches!(bytes_per_sector, 512 | 1024 | 2048 | 4096) {
        return Err(Error::NotFat("sector size"));
    }
    let per_cluster = b[13] as u64;
    if !per_cluster.is_power_of_two() || per_cluster * bytes_per_sector > 64 * 1024 {
        return Err(Error::NotFat("cluster size"));
    }
    let reserved = u16_at(b, 14);
    let fats = b[16] as u64;
    if reserved == 0 || !(1..=2).contains(&fats) {
        return Err(Error::NotFat("reserved sectors or number of FATs"));
    }
    // FAT32 layout: no fixed root folder, no 16-bit FAT size, version 0.0
    if u16_at(b, 17) != 0 || u16_at(b, 22) != 0 || u32_at(b, 36) == 0 || u16_at(b, 42) != 0 {
        return Err(Error::NotFat("not FAT32 (FAT12/16, or an unknown version)"));
    }
    let total_sectors = match u16_at(b, 19) {
        0 => u32_at(b, 32),
        n => n,
    };
    let fat_sectors = u32_at(b, 36);
    let flags = u16_at(b, 40);
    // bit 7: only one FAT is in use, the one in bits 0-3
    let active_fat = if flags & 0x80 != 0 { flags & 0xF } else { 0 };
    if active_fat >= fats {
        return Err(Error::NotFat("active FAT does not exist"));
    }
    let root = u32_at(b, 44) as u32;
    if total_sectors.checked_mul(bytes_per_sector).is_none_or(|bytes| bytes > len) {
        return Err(Error::NotFat("bigger than its partition"));
    }
    Ok(Boot {
        bytes_per_sector,
        cluster_size: per_cluster * bytes_per_sector,
        reserved,
        fats,
        active_fat,
        fat_sectors,
        total_sectors,
        root,
    })
}

impl Volume {
    /// Check the boot sector of the volume that starts at offset 0 of `dev` and is `len` bytes long.
    pub fn open(dev: &mut impl ReadAt, len: u64) -> Result<Self, Error> {
        let mut b = [0u8; 512];
        dev.read_at(0, &mut b).map_err(|_| Error::Io)?;
        let boot = parse_boot(&b, len)?;
        let bps = boot.bytes_per_sector;
        let fat_bytes = boot.fat_sectors * bps;
        let data_sector = boot.reserved + boot.fats * boot.fat_sectors;
        if data_sector >= boot.total_sectors {
            return Err(Error::NotFat("no room left for data"));
        }
        let clusters = (boot.total_sectors - data_sector) * bps / boot.cluster_size;
        // cluster numbers are 28 bits, and the FAT must have an entry for each (+2 reserved)
        if clusters == 0 || clusters > 0x0FFF_FFF5 || (clusters + 2) * 4 > fat_bytes {
            return Err(Error::NotFat("cluster count does not fit the FAT"));
        }
        let clusters = clusters as u32;
        let v = Volume {
            fat: (boot.reserved + boot.active_fat * boot.fat_sectors) * bps,
            data: data_sector * bps,
            cluster_size: boot.cluster_size,
            clusters,
            root: boot.root,
            label: label(&b[71..82]),
        };
        if !v.valid(boot.root) {
            return Err(Error::NotFat("root folder cluster outside the volume"));
        }
        Ok(v)
    }

    /// The volume label from the boot sector ("" if none).
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn cluster_size(&self) -> u64 {
        self.cluster_size
    }

    /// Bytes of room for files (all clusters, used or not).
    pub fn capacity(&self) -> u64 {
        self.clusters as u64 * self.cluster_size
    }

    pub fn root(&self) -> Node {
        Node { kind: Kind::Dir, size: 0, cluster: self.root }
    }

    fn valid(&self, cluster: u32) -> bool {
        (2..self.clusters.saturating_add(2)).contains(&cluster)
    }

    /// The cluster after `cluster`, or `None` at the end of the chain.
    fn next(&self, dev: &mut impl ReadAt, cluster: u32) -> Result<Option<u32>, Error> {
        let mut e = [0u8; 4];
        dev.read_at(self.fat + cluster as u64 * 4, &mut e).map_err(|_| Error::Io)?;
        let next = u32::from_le_bytes(e) & 0x0FFF_FFFF;
        match next {
            n if n >= END_OF_CHAIN => Ok(None),
            BAD_CLUSTER => Err(Error::Damaged("chain runs into a bad cluster")),
            n if self.valid(n) => Ok(Some(n)),
            0 => Err(Error::Damaged("chain runs into a free cluster")),
            _ => Err(Error::Damaged("chain leaves the volume")),
        }
    }

    fn cluster_offset(&self, cluster: u32) -> u64 {
        self.data + (cluster as u64 - 2) * self.cluster_size
    }

    /// Read a whole folder's bytes (bounded, so a looping chain ends with an error).
    fn dir_bytes(&self, dev: &mut impl ReadAt, node: &Node) -> Result<Vec<u8>, Error> {
        if node.kind != Kind::Dir {
            return Err(Error::NotADir);
        }
        if !self.valid(node.cluster) {
            return Err(Error::Damaged("folder starts outside the volume"));
        }
        let max = (DIR_MAX / self.cluster_size).max(1);
        let mut out = Vec::new();
        let mut cluster = Some(node.cluster);
        let mut count = 0;
        while let Some(c) = cluster {
            count += 1;
            if count > max {
                return Err(Error::Damaged("folder too big (or its chain loops)"));
            }
            let start = out.len();
            out.resize(start + self.cluster_size as usize, 0);
            dev.read_at(self.cluster_offset(c), &mut out[start..]).map_err(|_| Error::Io)?;
            // a 0 byte as first name byte ends the folder: no need to read further
            if out[start..].chunks_exact(32).any(|e| e[0] == 0) {
                break;
            }
            cluster = self.next(dev, c)?;
        }
        Ok(out)
    }

    /// Everything in a folder, in the order on disk (`.` and `..` left out).
    pub fn list(&self, dev: &mut impl ReadAt, dir: &Node) -> Result<Vec<Entry>, Error> {
        Ok(parse_dir(&self.dir_bytes(dev, dir)?)
            .into_iter()
            // a folder must start inside the volume; a non-empty file too (checked again on read)
            .filter(|e| e.node.kind == Kind::File && e.node.size == 0 || self.valid(e.node.cluster))
            .collect())
    }

    /// Find a path (`/` = the root folder). Names are compared ignoring ASCII case, as FAT does.
    pub fn lookup(&self, dev: &mut impl ReadAt, p: &str) -> Result<Node, Error> {
        let names = path::split(p).map_err(|_| Error::BadPath)?;
        self.lookup_names(dev, &names)
    }

    pub fn lookup_names(&self, dev: &mut impl ReadAt, names: &[&str]) -> Result<Node, Error> {
        let mut node = self.root();
        for name in names {
            if node.kind != Kind::Dir {
                return Err(Error::NotADir);
            }
            node = self
                .list(dev, &node)?
                .into_iter()
                .find(|e| e.name.eq_ignore_ascii_case(name))
                .ok_or(Error::NotFound)?
                .node;
        }
        Ok(node)
    }

    /// Read from `offset` of a file into `buf`; returns how many bytes (0 at or past the end).
    pub fn read(&self, dev: &mut impl ReadAt, file: &Node, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        if file.kind != Kind::File {
            return Err(Error::IsADir);
        }
        if offset >= file.size || buf.is_empty() {
            return Ok(0);
        }
        let want = (file.size - offset).min(buf.len() as u64) as usize;
        if !self.valid(file.cluster) {
            return Err(Error::Damaged("file starts outside the volume"));
        }
        // a file cannot use more clusters than exist: walking further means the chain loops
        let needed = file.size.div_ceil(self.cluster_size);
        if needed > self.clusters as u64 {
            return Err(Error::Damaged("file bigger than the volume"));
        }
        let mut index = offset / self.cluster_size;
        let mut cluster = file.cluster;
        for _ in 0..index {
            cluster = self.next(dev, cluster)?.ok_or(Error::Damaged("file's chain is shorter than its size"))?;
        }
        let mut done = 0;
        let mut within = offset % self.cluster_size;
        loop {
            let n = ((self.cluster_size - within) as usize).min(want - done);
            dev.read_at(self.cluster_offset(cluster) + within, &mut buf[done..done + n]).map_err(|_| Error::Io)?;
            done += n;
            if done == want {
                return Ok(done);
            }
            within = 0;
            index += 1;
            if index >= needed {
                return Err(Error::Damaged("file's chain is shorter than its size"));
            }
            cluster = self.next(dev, cluster)?.ok_or(Error::Damaged("file's chain is shorter than its size"))?;
        }
    }
}

fn label(raw: &[u8]) -> String {
    let s: String = raw.iter().map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '?' }).collect();
    let s = String::from(s.trim_end());
    if s == "NO NAME" { String::new() } else { s }
}

/// Checksum of an 8.3 name, as stored in its long-name entries.
pub fn short_checksum(short: &[u8]) -> u8 {
    short.iter().fold(0u8, |sum, &b| sum.rotate_right(1).wrapping_add(b))
}

/// The 8.3 name as text, or `None` if it holds bytes a name can't have.
fn short_name(e: &[u8]) -> Option<String> {
    let mut raw = [0u8; 11];
    raw.copy_from_slice(&e[..11]);
    if raw[0] == 0x05 {
        raw[0] = 0xE5; // a real 0xE5 first byte, stored as 0x05 (0xE5 means "deleted")
    }
    if raw.iter().any(|&c| c < 0x20) {
        return None;
    }
    let text = |part: &[u8], lower: bool| -> String {
        let s: String = part
            .iter()
            .map(|&c| match c {
                0x20..=0x7e if lower => (c as char).to_ascii_lowercase(),
                0x20..=0x7e => c as char,
                _ => '?', // an OEM code page character: no way to know which
            })
            .collect();
        String::from(s.trim_end_matches(' '))
    };
    let flags = e[12];
    let base = text(&raw[..8], flags & 0x08 != 0);
    let ext = text(&raw[8..], flags & 0x10 != 0);
    if base.is_empty() {
        return None;
    }
    Some(if ext.is_empty() { base } else { alloc::format!("{base}.{ext}") })
}

/// Long name being collected from the entries before a short entry.
struct LongName {
    parts: Vec<[u16; 13]>,
    /// The sequence number the next entry must have (they come last part first).
    expect: u8,
    checksum: u8,
}

impl LongName {
    fn finish(self, short: &[u8]) -> Option<String> {
        if self.expect != 0 || self.checksum != short_checksum(&short[..11]) {
            return None;
        }
        let units: Vec<u16> = self.parts.iter().rev().flatten().copied().take_while(|&u| u != 0).collect();
        char::decode_utf16(units).collect::<Result<String, _>>().ok()
    }
}

fn long_part(e: &[u8]) -> [u16; 13] {
    let mut out = [0u16; 13];
    let at = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
    for (o, &i) in out.iter_mut().zip(at.iter()) {
        *o = u16::from_le_bytes([e[i], e[i + 1]]);
    }
    out
}

/// The entries of a folder's bytes. Broken long names fall back to the short name; entries
/// whose name is not a valid Hydrogen name are left out.
pub fn parse_dir(bytes: &[u8]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut long: Option<LongName> = None;
    for e in bytes.chunks_exact(32) {
        match e[0] {
            0x00 => break, // end of the folder
            0xE5 => {
                long = None; // deleted
                continue;
            }
            _ => {}
        }
        let attr = e[11];
        if attr & 0x3F == 0x0F {
            let seq = e[0];
            let part = long_part(e);
            if seq & 0x40 != 0 {
                let n = seq & 0x1F;
                long = (1..=20).contains(&n).then(|| LongName { parts: vec![part], expect: n - 1, checksum: e[13] });
            } else if let Some(l) = long.as_mut().filter(|l| l.expect != 0 && seq == l.expect && e[13] == l.checksum) {
                l.parts.push(part);
                l.expect -= 1;
            } else {
                long = None; // out of order: forget it, the short name still works
            }
            continue;
        }
        let collected = long.take();
        if attr & 0x08 != 0 {
            continue; // the volume label (or something odd): not a file
        }
        if e[..11] == *b".          " || e[..11] == *b"..         " {
            continue;
        }
        // the long name if it is usable here, else the short one; neither: leave the entry out
        let long = collected.and_then(|l| l.finish(e)).filter(|n| path::valid_name(n));
        let Some(name) = long.or_else(|| short_name(e).filter(|n| path::valid_name(n))) else { continue };
        let dir = attr & 0x10 != 0;
        let cluster = ((u16_at(e, 20) << 16) | u16_at(e, 26)) as u32 & 0x0FFF_FFFF;
        let node = Node {
            kind: if dir { Kind::Dir } else { Kind::File },
            size: if dir { 0 } else { u32_at(e, 28) },
            cluster,
        };
        out.push(Entry { name, node });
    }
    out
}
