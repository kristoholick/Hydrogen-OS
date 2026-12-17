//! FAT32. Build a bounded index before publishing a volume.
//! Only directory data and cluster numbers are kept. File bytes come from the disk on demand.

mod name;
#[cfg(feature = "disk-write")]
mod write;
#[cfg(feature = "disk-write")]
pub use write::{WritableDisk, WriteError};

use crate::partition::{Disk, Partition, Result, dword, sector_size, word};
use crate::path::DEPTH_MAX;
use crate::ramfs::{Info, Kind, NodeId};
use alloc::{collections::{BTreeMap, BTreeSet}, string::String, vec, vec::Vec};
use name::LongName;

// Limit both work and heap consumption even for valid-looking hostile metadata.
const MAX_NODES: usize = 8192;
const MAX_CHAIN_TOTAL: usize = 131_072;
const MAX_METADATA_READS: usize = 32_768;

struct Layout {
    part: Partition,
    size: usize,
    spc: u64,
    data: u64,
    fat: u64,
    mirror: Option<u64>,
    last: u32,
}

impl Layout {
    fn parse(disk: &mut impl Disk, part: Partition) -> Result<(Self, u32, u8)> {
        let size = sector_size(disk)?;
        let mut b = vec![0; size];
        part.read(disk, 0, &mut b)?;
        let spc = b[13] as u64;
        let reserved = word(&b, 14) as u64;
        let copies = b[16] as u64;
        let total = dword(&b, 32) as u64;
        let len = dword(&b, 36) as u64;
        let flags = word(&b, 40);
        let root = dword(&b, 44);
        if word(&b, 510) != 0xaa55 || word(&b, 11) as usize != size || !spc.is_power_of_two()
            || reserved == 0 || !matches!(copies, 1 | 2) || word(&b, 17) != 0 || word(&b, 19) != 0
            || word(&b, 22) != 0 || len == 0 || word(&b, 42) != 0 || total > part.sectors
            || !matches!(b[21], 0xf0 | 0xf8..=0xff)
        {
            return Err("invalid FAT32 boot sector");
        }
        let data = reserved + copies * len;
        let clusters = total.saturating_sub(data) / spc;
        if !(65_525..=0x0fff_ffee).contains(&clusters) || (clusters + 2) * 4 > len * size as u64
            || root < 2 || root as u64 > clusters + 1
        {
            return Err("invalid FAT32 geometry");
        }
        let active = if flags & 0x80 == 0 { 0 } else { (flags & 15) as u64 };
        if active >= copies {
            return Err("invalid active FAT");
        }
        let fat = reserved + active * len;
        let mirror = (copies == 2 && flags & 0x80 == 0).then_some(reserved + len);
        Ok((Self { part, size, spc, data, fat, mirror, last: clusters as u32 + 1 }, root, b[21]))
    }

    fn sector(&self, cluster: u32) -> u64 {
        self.data + (cluster as u64 - 2) * self.spc
    }
}

struct Reader<'a, D> {
    disk: &'a mut D,
    layout: Layout,
    seen: BTreeSet<u32>,
    cache: Vec<u8>,
    cached: Option<u64>,
    budget: usize,
}

impl<D: Disk> Reader<'_, D> {
    fn metadata(&mut self, at: u64, buf: &mut [u8]) -> Result<()> {
        self.budget = self.budget.checked_sub(1).ok_or("FAT metadata limit")?;
        self.layout.part.read(self.disk, at, buf)
    }

    fn fat(&mut self, cluster: u32) -> Result<u32> {
        let offset = u64::from(cluster) * 4;
        let page = offset / self.layout.size as u64;
        if self.cached != Some(page) {
            let mut buf = vec![0; self.layout.size];
            self.metadata(self.layout.fat + page, &mut buf)?;
            if let Some(mirror) = self.layout.mirror {
                let mut other = vec![0; self.layout.size];
                self.metadata(mirror + page, &mut other)?;
                if buf != other {
                    return Err("FAT copies disagree");
                }
            }
            self.cache = buf;
            self.cached = Some(page);
        }
        Ok(dword(&self.cache, (offset % self.layout.size as u64) as usize) & 0x0fff_ffff)
    }

    // One visited set for the whole volume catches loops, cross-linked files and directory cycles.
    fn chain(&mut self, mut c: u32, info: Info) -> Result<Vec<u32>> {
        let mut chain = Vec::new();
        let need = info.size.div_ceil(self.layout.spc * self.layout.size as u64);
        if info.kind == Kind::File && need == 0 && c == 0 {
            return Ok(chain);
        }
        loop {
            if c < 2 || c > self.layout.last || self.seen.len() >= MAX_CHAIN_TOTAL || !self.seen.insert(c) {
                return Err("invalid or repeated FAT cluster");
            }
            chain.push(c);
            if info.kind == Kind::File && chain.len() as u64 > need {
                return Err("long FAT chain");
            }
            c = self.fat(c)?;
            if c >= 0x0fff_fff8 {
                break;
            }
        }
        if info.kind == Kind::File && chain.len() as u64 != need {
            return Err("short FAT chain");
        }
        Ok(chain)
    }

    fn directory(&mut self, nodes: &mut Vec<Node>, id: usize, depth: usize) -> Result<()> {
        let mut sector = vec![0; self.layout.size];
        let mut long = LongName::default();
        let mut children = Vec::new();
        let mut names = BTreeMap::new();
        #[cfg(feature = "disk-write")]
        let mut slot = 0;
        'dir: for i in 0..nodes[id].chain.len() {
            let first = self.layout.sector(nodes[id].chain[i]);
            for offset in 0..self.layout.spc {
                self.metadata(first + offset, &mut sector)?;
                for e in sector.chunks_exact(32) {
                    #[cfg(feature = "disk-write")]
                    { slot += 1; }
                    if e[0] == 0 {
                        break 'dir;
                    }
                    if e[0] == 0xe5 {
                        long = LongName::default();
                        continue;
                    }
                    let attr = e[11];
                    if attr == 0x0f {
                        long.push(e)?;
                        continue;
                    }
                    if attr & 0xc0 != 0 || attr & 0x18 == 0x18 {
                        return Err("invalid FAT attributes");
                    }
                    if attr & 8 != 0 || &e[..11] == b".          " || &e[..11] == b"..         " {
                        if long.pending() || attr & 0x18 == 0 {
                            return Err("invalid special entry");
                        }
                        continue; // never follow on-disk dot links or expose volume labels
                    }
                    if nodes.len() >= MAX_NODES || depth >= DEPTH_MAX {
                        return Err("FAT directory limit");
                    }
                    let alias = name::short(e)?;
                    #[cfg(feature = "disk-write")]
                    let location = write::Location { parent: id, end: slot, count: 1 + long.slots(), attr };
                    let name = long.finish(e, &alias)?;
                    let child = nodes.len();
                    for key in [alias.to_ascii_lowercase(), name.to_ascii_lowercase()] {
                        if names.insert(key, child).is_some_and(|old| old != child) {
                            return Err("ambiguous FAT name");
                        }
                    }
                    let kind = if attr & 16 != 0 { Kind::Dir } else { Kind::File };
                    let size = dword(e, 28) as u64;
                    if kind == Kind::Dir && size != 0 {
                        return Err("nonzero FAT directory size");
                    }
                    let cluster = (word(e, 20) as u32) << 16 | word(e, 26) as u32;
                    nodes.push(Node::new(name, Info { kind, size }, cluster, depth + 1));
                    #[cfg(feature = "disk-write")]
                    { nodes[child].location = location; }
                    children.push(child);
                }
            }
        }
        if long.pending() {
            return Err("unfinished long name");
        }
        children.sort_unstable_by(|&a, &b| nodes[a].name.cmp(&nodes[b].name));
        nodes[id].info.size = children.len() as u64;
        nodes[id].children = children;
        nodes[id].names = names;
        Ok(())
    }
}

struct Node {
    #[cfg(feature = "disk-write")]
    location: write::Location,
    name: String,
    info: Info,
    start: u32,
    depth: usize,
    chain: Vec<u32>,
    children: Vec<usize>,
    names: BTreeMap<String, usize>,
}

impl Node {
    fn new(name: String, info: Info, start: u32, depth: usize) -> Self {
        Self {
            #[cfg(feature = "disk-write")]
            location: write::Location::default(),
            name, info, start, depth, chain: Vec::new(), children: Vec::new(), names: BTreeMap::new(),
        }
    }
}

pub struct Volume {
    #[cfg(feature = "disk-write")]
    poisoned: bool,
    layout: Layout,
    nodes: Vec<Node>,
}

impl Volume {
    pub fn mount(disk: &mut impl Disk, part: Partition) -> Result<Self> {
        let (layout, root, media) = Layout::parse(disk, part)?;
        let mut reader = Reader {
            disk, layout, seen: BTreeSet::new(), cache: Vec::new(), cached: None, budget: MAX_METADATA_READS,
        };
        if reader.fat(0)? != 0x0fff_ff00 | u32::from(media) || reader.fat(1)? & 0x03ff_ffff != 0x03ff_ffff {
            return Err("invalid reserved FAT entries");
        }
        let mut nodes = vec![Node::new(String::new(), Info { kind: Kind::Dir, size: 0 }, root, 1)];
        // Iterate instead of recursing on the kernel stack.
        let mut id = 0;
        while id < nodes.len() {
            let info = nodes[id].info;
            let depth = nodes[id].depth;
            nodes[id].chain = reader.chain(nodes[id].start, info)?;
            if info.kind == Kind::Dir {
                reader.directory(&mut nodes, id, depth)?;
            }
            id += 1;
        }
        Ok(Self {
            #[cfg(feature = "disk-write")]
            poisoned: false,
            layout: reader.layout, nodes,
        })
    }

    pub fn lookup(&self, path: &[&str]) -> core::result::Result<NodeId, crate::ramfs::Error> {
        use crate::ramfs::Error;
        let mut id = 0;
        for name in path {
            let dir = &self.nodes[id];
            if dir.info.kind != Kind::Dir {
                return Err(Error::NotADir);
            }
            id = *dir.names.get(&name.to_ascii_lowercase()).ok_or(Error::NotFound)?;
        }
        Ok(id)
    }

    pub fn info(&self, id: NodeId) -> Option<Info> {
        #[cfg(feature = "disk-write")]
        if self.poisoned || (id != 0 && self.nodes.get(id)?.name.is_empty()) {
            return None;
        }
        self.nodes.get(id).map(|n| n.info)
    }

    pub fn entry(&self, dir: NodeId, index: u64) -> Option<(&str, Info)> {
        #[cfg(feature = "disk-write")]
        self.info(dir)?;
        let id = *self.nodes.get(dir)?.children.get(usize::try_from(index).ok()?)?;
        let node = &self.nodes[id];
        Some((&node.name, node.info))
    }

    pub fn read(&self, disk: &mut impl Disk, id: NodeId, pos: u64, out: &mut [u8]) -> Result<usize> {
        #[cfg(feature = "disk-write")]
        self.info(id).ok_or("stale FAT handle")?;
        let node = self.nodes.get(id).ok_or("bad FAT node")?;
        let l = &self.layout;
        if node.info.kind != Kind::File || disk.sector_size() != l.size {
            return Err("invalid FAT read");
        }
        let count = node.info.size.saturating_sub(pos).min(out.len() as u64) as usize;
        let mut done = 0;
        let mut scratch = vec![0; l.size];
        while done < count {
            let offset = pos + done as u64;
            let block = offset / l.size as u64;
            let within = (offset % l.size as u64) as usize;
            let cluster = node.chain[(block / l.spc) as usize];
            let sector = l.sector(cluster) + block % l.spc;
            let n = (count - done).min(l.size - within);
            if n == l.size {
                l.part.read(disk, sector, &mut out[done..done + n])?;
            } else {
                l.part.read(disk, sector, &mut scratch)?;
                out[done..done + n].copy_from_slice(&scratch[within..within + n]);
            }
            done += n;
        }
        Ok(count)
    }
}
