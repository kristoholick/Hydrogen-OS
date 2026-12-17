//! Scratch images only. Stage a bounded edit, mount its proposed contents through the
//! ordinary reader, then commit. The caller serializes access to the device and index.
//! Rollback handles reported I/O errors, not power loss.

use super::*;
use crate::path;

pub trait WritableDisk: Disk {
    /// One whole sector. The driver independently enforces scratch identity and bounds.
    fn write_sector(&mut self, lba: u64, bytes: &[u8]) -> Result<()>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum WriteError {
    Denied, InvalidName, NoSpace, Io,
}
use WriteError::*;
type Edit<T> = core::result::Result<T, WriteError>;

#[derive(Default, Clone, Copy)]
pub(super) struct Location {
    pub parent: usize,
    pub end: usize, // one past the short entry, in 32-byte slots
    pub count: usize, // includes preceding long name slots
    pub attr: u8,
}

struct Page {
    original: Vec<u8>,
    bytes: Vec<u8>,
}

struct Change<'a, D> {
    disk: &'a mut D,
    l: &'a Layout,
    pages: BTreeMap<u64, Page>, // relative to the partition, including undo data
    next: u32,
    free_delta: i32,
}

impl<D: Disk> Disk for Change<'_, D> {
    fn sector_size(&self) -> usize { self.l.size }
    fn sectors(&self) -> u64 { self.disk.sectors() }
    fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<()> {
        if out.len() != self.l.size { return Err("expected a single FAT sector"); }
        let at = lba.checked_sub(self.l.part.start).ok_or("outside partition")?;
        if let Some(page) = self.pages.get(&at) {
            out.copy_from_slice(&page.bytes);
            Ok(())
        } else {
            self.l.part.read(self.disk, at, out)
        }
    }
}

fn put(b: &mut [u8], at: usize, n: u32) {
    b[at..at+4].copy_from_slice(&n.to_le_bytes());
}

impl<'a, D: WritableDisk> Change<'a, D> {
    fn new(disk: &'a mut D, l: &'a Layout) -> Edit<Self> {
        if disk.sector_size() != l.size || l.part.start == 0 || l.mirror.is_none() {
            return Err(Denied);
        }
        let mut edit = Self { disk, l, pages: BTreeMap::new(), next: 2, free_delta: 0 };
        // Do not modify dirty volumes or ones with a recorded hard error.
        if edit.link(1)? != 0x0fff_ffff { return Err(Denied); }
        Ok(edit)
    }

    fn page(&mut self, at: u64) -> Edit<&mut [u8]> {
        let full = self.pages.len() >= (1024 * 1024 / self.l.size);
        let page = match self.pages.entry(at) {
            alloc::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            alloc::collections::btree_map::Entry::Vacant(e) => {
                if full { return Err(NoSpace); }
                let mut original = vec![0; self.l.size];
                self.l.part.read(self.disk, at, &mut original).map_err(|_| Io)?;
                e.insert(Page { bytes: original.clone(), original })
            }
        };
        Ok(&mut page.bytes)
    }

    fn fat_page(&mut self, c: u32) -> Edit<(u64, u64, usize)> {
        let offset = c as usize * 4;
        let sector = (offset / self.l.size) as u64;
        let a = self.l.fat + sector;
        let b = self.l.mirror.ok_or(Denied)? + sector;
        if !self.pages.contains_key(&a) {
            self.page(a)?;
            self.page(b)?;
            if self.pages[&a].bytes != self.pages[&b].bytes { return Err(Io); }
        }
        Ok((a, b, offset % self.l.size))
    }

    fn link(&mut self, c: u32) -> Edit<u32> {
        let (a, _, offset) = self.fat_page(c)?;
        Ok(dword(&self.pages[&a].bytes, offset) & 0x0fff_ffff)
    }

    fn set_link(&mut self, c: u32, next: u32) -> Edit<()> {
        let (a, b, offset) = self.fat_page(c)?;
        for at in [a, b] {
            let page = self.page(at)?;
            let reserved = dword(page, offset) & 0xf000_0000;
            put(page, offset, reserved | next);
        }
        Ok(())
    }

    fn grow(&mut self, chain: &mut Vec<u32>) -> Edit<()> {
        while self.next <= self.l.last {
            let c = self.next;
            self.next += 1;
            if self.link(c)? != 0 { continue; }
            self.set_link(c, 0x0fff_ffff)?;
            if let Some(&tail) = chain.last() { self.set_link(tail, c)?; }
            for i in 0..self.l.spc {
                self.page(self.l.sector(c) + i)?.fill(0);
            }
            self.free_delta -= 1;
            chain.push(c);
            return Ok(());
        }
        Err(NoSpace)
    }

    fn free(&mut self, chain: &[u32]) -> Edit<()> {
        for &c in chain {
            self.set_link(c, 0)?;
            self.free_delta += 1;
        }
        Ok(())
    }

    fn fsinfo(&mut self) -> Edit<()> {
        if self.free_delta == 0 { return Ok(()); }
        let boot = self.page(0)?;
        let info = u64::from(word(boot, 48));
        let backup = u64::from(word(boot, 50));
        if matches!(info, 0 | 0xffff) { return Ok(()); }
        let delta = self.free_delta;
        let max = self.l.last - 1;
        for at in [info, backup + info] {
            if at != info && matches!(backup, 0 | 0xffff) { break; }
            if at >= self.l.fat || at == backup { return Err(Io); }
            let page = self.page(at)?;
            // mformat can leave the optional backup FSInfo sector blank.
            if at != info && page.iter().all(|&b| b == 0) { continue; }
            if dword(page, 0) != 0x4161_5252 || dword(page, 484) != 0x6141_7272
                || dword(page, 508) != 0xaa55_0000
            {
                return Err(Io);
            }
            let free = dword(page, 488);
            if free != u32::MAX {
                let count = free.checked_add_signed(delta).filter(|&n| n <= max).ok_or(Io)?;
                put(page, 488, count);
            }
            put(page, 492, u32::MAX); // no next-free hint
        }
        Ok(())
    }

    fn commit(mut self, poisoned: &mut bool) -> Edit<()> {
        self.fsinfo()?;
        let part = self.l.part;
        Volume::mount(&mut self, part).map_err(|_| Io)?;
        self.pages.retain(|_, p| p.bytes != p.original);
        for (&at, p) in &self.pages {
            // page() has already checked the entire range through Partition::read.
            if at == 0 || self.disk.write_sector(part.start + at, &p.bytes).is_err() {
                // A failed request may have changed its sector. Restore that one too.
                for (&undo, old) in self.pages.range(..=at).rev() {
                    if undo == 0 || self.disk.write_sector(part.start + undo, &old.original).is_err() {
                        *poisoned = true;
                    }
                }
                return Err(Io);
            }
        }
        Ok(())
    }

    fn slot(&mut self, chain: &[u32], i: usize) -> Edit<&mut [u8]> {
        let per = self.l.size / 32;
        let sector = (i / per) as u64;
        let c = chain[(sector / self.l.spc) as usize];
        let off = (i % per) * 32;
        Ok(&mut self.page(self.l.sector(c) + sector % self.l.spc)?[off..off+32])
    }

    fn erase(&mut self, chain: &[u32], loc: Location) -> Edit<()> {
        for i in loc.end - loc.count..loc.end {
            self.slot(chain, i)?[0] = 0xe5;
        }
        Ok(())
    }

    fn insert(&mut self, chain: &mut Vec<u32>, entries: &[[u8; 32]]) -> Edit<usize> {
        let slots = self.l.spc as usize * self.l.size / 32;
        let mut run = 0;
        let mut end = false;
        for i in 0.. {
            if i == chain.len() * slots { self.grow(chain)?; }
            let first = self.slot(chain, i)?[0];
            end |= first == 0;
            run = if end || first == 0xe5 { run + 1 } else { 0 };
            if run == entries.len() {
                let after = i + 1;
                for (n, e) in entries.iter().enumerate() {
                    self.slot(chain, after - run + n)?.copy_from_slice(e);
                }
                // Never expose stale bytes beyond the old end marker.
                if end && after < chain.len() * slots { self.slot(chain, after)?[0] = 0; }
                return Ok(after);
            }
        }
        unreachable!()
    }
}

// Generate a collision-free short alias and preserve the spelling with VFAT slots.
fn entries(dir: &Node, name: &str, mut short: [u8; 32]) -> Edit<(String, Vec<[u8; 32]>)> {
    if !path::valid_name(name) || name.contains(['\\', ':', '*', '?', '"', '<', '>', '|', '\u{ffff}'])
        || name.ends_with([' ', '.'])
    {
        return Err(InvalidName);
    }
    if dir.names.contains_key(&name.to_ascii_lowercase()) { return Err(Denied); }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    short[..11].fill(b' ');
    short[12] = 0;
    let alias = if !stem.is_empty() && stem.len() <= 8 && ext.len() <= 3
        && stem.bytes().chain(ext.bytes()).all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        short[..stem.len()].copy_from_slice(stem.as_bytes());
        short[8..8+ext.len()].copy_from_slice(ext.as_bytes());
        short[..11].make_ascii_uppercase();
        name.to_ascii_uppercase()
    } else {
        let alias = (1..=2*MAX_NODES).map(|n| alloc::format!("H~{n:06}"))
            .find(|s| !dir.names.contains_key(&s.to_ascii_lowercase())).ok_or(NoSpace)?;
        short[..8].copy_from_slice(alias.as_bytes());
        alias
    };
    let mut slots = Vec::new();
    if name != alias {
        let sum = short[..11].iter().fold(0u8, |a, b| a.rotate_right(1).wrapping_add(*b));
        let units: Vec<_> = name.encode_utf16().collect();
        for (i, group) in units.chunks(13).enumerate().rev() {
            let mut e = [0u8; 32];
            e[0] = (i + 1) as u8 | if slots.is_empty() { 0x40 } else { 0 };
            e[11] = 15;
            e[13] = sum;
            for (j, off) in [1,3,5,7,9,14,16,18,20,22,24,28,30].into_iter().enumerate() {
                let unit = group.get(j).copied().unwrap_or(if j == group.len() { 0 } else { 0xffff });
                e[off..off+2].copy_from_slice(&unit.to_le_bytes());
            }
            slots.push(e);
        }
    }
    slots.push(short);
    Ok((alias, slots))
}

impl Volume {
    pub fn can_edit(&self, disk: &mut impl WritableDisk) -> bool {
        !self.poisoned && Change::new(disk, &self.layout).is_ok()
    }

    pub fn writable_file(&self, id: NodeId) -> Edit<()> {
        if self.info(id).is_none_or(|info| info.kind != Kind::File) || self.nodes[id].location.attr & 1 != 0 {
            return Err(Denied);
        }
        Ok(())
    }

    pub fn create(&mut self, disk: &mut impl WritableDisk, parent: NodeId, name: &str) -> Edit<NodeId> {
        if self.nodes.len() >= MAX_NODES { return Err(NoSpace); }
        self.place(disk, parent, name, None)
    }

    pub fn rename(&mut self, disk: &mut impl WritableDisk, id: NodeId, name: &str) -> Edit<()> {
        self.writable_file(id)?;
        self.place(disk, self.nodes[id].location.parent, name, Some(id)).map(|_| ())
    }

    fn place(&mut self, disk: &mut impl WritableDisk, parent: NodeId, name: &str, old: Option<NodeId>) -> Edit<NodeId> {
        if self.info(parent).is_none_or(|info| info.kind != Kind::Dir) { return Err(Denied); }
        let dir = &self.nodes[parent];
        let depth = dir.depth + 1;
        if depth > DEPTH_MAX { return Err(InvalidName); }
        let mut edit = Change::new(disk, &self.layout)?;
        let mut chain = dir.chain.clone();
        let mut short = [0u8; 32];
        if let Some(id) = old {
            let loc = self.nodes[id].location;
            short.copy_from_slice(edit.slot(&chain, loc.end - 1)?);
            edit.erase(&chain, loc)?;
        } else {
            short[11] = 0x20;
            // No wall clock yet. Use the FAT epoch (1 Jan 1980) for the three dates.
            for at in [16, 18, 24] { short[at] = 0x21; }
        }
        let (alias, slots) = entries(dir, name, short)?;
        let end = edit.insert(&mut chain, &slots)?;
        edit.commit(&mut self.poisoned)?;

        // Node numbers never move, even if directory entries change position on disk.
        let id = old.unwrap_or(self.nodes.len());
        if old.is_none() {
            self.nodes.push(Node::new(String::new(), Info { kind: Kind::File, size: 0 }, 0, depth));
        }
        self.nodes[id].name = String::from(name);
        self.nodes[id].location = Location { parent, end, count: slots.len(), attr: short[11] };
        let mut children = core::mem::take(&mut self.nodes[parent].children);
        if old.is_none() { children.push(id); }
        children.sort_unstable_by(|&a, &b| self.nodes[a].name.cmp(&self.nodes[b].name));
        let dir = &mut self.nodes[parent];
        dir.chain = chain;
        dir.info.size = children.len() as u64;
        dir.children = children;
        dir.names.retain(|_, v| *v != id);
        dir.names.insert(alias.to_ascii_lowercase(), id);
        dir.names.insert(name.to_ascii_lowercase(), id);
        Ok(id)
    }

    pub fn delete(&mut self, disk: &mut impl WritableDisk, id: NodeId) -> Edit<()> {
        self.writable_file(id)?;
        let node = &self.nodes[id];
        let loc = node.location;
        let mut edit = Change::new(disk, &self.layout)?;
        edit.erase(&self.nodes[loc.parent].chain, loc)?;
        edit.free(&node.chain)?;
        edit.commit(&mut self.poisoned)?;
        let dir = &mut self.nodes[loc.parent];
        dir.names.retain(|_, v| *v != id);
        dir.children.retain(|&v| v != id);
        dir.info.size -= 1;
        self.nodes[id].name.clear(); // tombstone: stale handles cannot reach a replacement
        self.nodes[id].chain = Vec::new();
        Ok(())
    }

    pub fn truncate(&mut self, disk: &mut impl WritableDisk, id: NodeId) -> Edit<()> {
        self.update(disk, id, 0, &[], true)
    }

    pub fn write(&mut self, disk: &mut impl WritableDisk, id: NodeId, pos: u64, data: &[u8]) -> Edit<()> {
        self.update(disk, id, pos, data, false)
    }

    fn update(&mut self, disk: &mut impl WritableDisk, id: NodeId, pos: u64, data: &[u8], cut: bool) -> Edit<()> {
        self.writable_file(id)?;
        if !cut && data.is_empty() { return Ok(()); }
        let l = &self.layout;
        let node = &self.nodes[id];
        let mut chain = node.chain.clone();
        let mut edit = Change::new(disk, l)?;
        let size = if cut {
            edit.free(&chain)?;
            chain.clear();
            0
        } else {
            let end = pos.checked_add(data.len() as u64).filter(|&v| v <= u32::MAX as u64).ok_or(NoSpace)?;
            let need = end.div_ceil(l.spc * l.size as u64);
            while (chain.len() as u64) < need { edit.grow(&mut chain)?; }
            // Clear gaps even inside a partially used old cluster.
            let mut cursor = node.info.size.min(pos);
            while cursor < end {
                let sector = cursor / l.size as u64;
                let c = chain[(sector / l.spc) as usize];
                let page = edit.page(l.sector(c) + sector % l.spc)?;
                let off = (cursor % l.size as u64) as usize;
                let stop = if cursor < pos { pos } else { end };
                let n = (l.size - off).min((stop - cursor) as usize);
                if cursor < pos {
                    page[off..off+n].fill(0);
                } else {
                    let from = (cursor - pos) as usize;
                    page[off..off+n].copy_from_slice(&data[from..from+n]);
                }
                cursor += n as u64;
            }
            node.info.size.max(end)
        };
        let loc = node.location;
        let short = edit.slot(&self.nodes[loc.parent].chain, loc.end - 1)?;
        let start = chain.first().copied().unwrap_or(0);
        short[11] |= 0x20;
        short[20..22].copy_from_slice(&((start >> 16) as u16).to_le_bytes());
        short[26..28].copy_from_slice(&(start as u16).to_le_bytes());
        put(short, 28, size as u32);
        edit.commit(&mut self.poisoned)?;
        let node = &mut self.nodes[id];
        node.info.size = size;
        node.start = start;
        node.chain = chain;
        Ok(())
    }
}
