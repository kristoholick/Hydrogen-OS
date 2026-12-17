//! Sparse disks let the tests exercise real FAT32 cluster counts without large fixtures.
//! Any request beyond the simulated device fails the test, even on a damaged input.
use super::fat::Volume;
use super::partition::{Disk, Partition, Result, Scheme, scan};
use super::ramfs::Kind;
use std::collections::BTreeMap;

const PART: Partition = Partition { scheme: Scheme::Mbr, start: 8, sectors: 70_000 };
const FAT: u64 = 8 + 32;
const DATA: u64 = FAT + 2 * 550;
const END: u32 = 0x0fff_ffff;

#[derive(Clone, Default)]
struct Image {
    blocks: BTreeMap<u64, [u8; 512]>,
    fault: Option<u64>,
    reads: usize,
    capacity: Option<u64>,
    #[cfg(feature = "disk-write")]
    writes: usize,
    #[cfg(feature = "disk-write")]
    fail_write: Option<usize>,
}

impl Image {
    fn block(&mut self, n: u64) -> &mut [u8; 512] {
        self.blocks.entry(n).or_insert([0; 512])
    }

    fn link(&mut self, cluster: usize, next: u32) {
        for page in [FAT, FAT + 550] {
            put32(self.block(page), cluster * 4, next);
        }
    }
}

impl Disk for Image {
    fn sector_size(&self) -> usize { 512 }
    fn sectors(&self) -> u64 { self.capacity.unwrap_or(80_000) }
    fn read(&mut self, at: u64, out: &mut [u8]) -> Result<()> {
        assert!(out.len() % 512 == 0 && !out.is_empty());
        assert!(at < self.sectors() && at + (out.len() / 512) as u64 <= self.sectors());
        self.reads += 1;
        for (n, chunk) in out.chunks_exact_mut(512).enumerate() {
            let sector = at + n as u64;
            if self.fault == Some(sector) { return Err("I/O"); }
            chunk.copy_from_slice(self.blocks.get(&sector).unwrap_or(&[0; 512]));
        }
        Ok(())
    }
}

#[cfg(feature = "disk-write")]
mod write_tests;

fn put32(b: &mut [u8], off: usize, n: u32) {
    b[off..off + 4].copy_from_slice(&n.to_le_bytes());
}

fn put64(b: &mut [u8], off: usize, n: u64) {
    b[off..off + 8].copy_from_slice(&n.to_le_bytes());
}

fn image() -> Image {
    let mut d = Image::default();
    let m = d.block(0);
    m[510..].copy_from_slice(&[0x55, 0xaa]);
    m[450] = 12;
    put32(m, 454, 8);
    put32(m, 458, 70_000);
    let b = d.block(8);
    b[510..].copy_from_slice(&[0x55, 0xaa]);
    b[12] = 2;
    b[13] = 1;
    b[14] = 32;
    b[16] = 2;
    b[21] = 0xf8;
    put32(b, 32, 70_000);
    put32(b, 36, 550);
    put32(b, 44, 2);
    for (c, next) in [(0, END - 7), (1, END), (2, END), (3, 0xf000_0009), (9, END)] {
        d.link(c, next);
    }
    let dir = d.block(DATA);
    dir[..11].copy_from_slice(b"NOTE    TXT");
    dir[26] = 3;
    put32(dir, 28, 518);
    dir[32..43].copy_from_slice(b"EMPTY      ");
    d.block(DATA + 1).fill(b'.');
    d.block(DATA + 7)[..6].copy_from_slice(b"abcdef");
    d
}

#[test]
fn mbr_bounds_and_overlap() {
    let mut d = image();
    assert_eq!(scan(&mut d).unwrap(), [PART]);
    d.block(0)[450] = 7; // unrelated partition
    assert!(scan(&mut d).unwrap().is_empty());
    d.block(0)[466] = 11;
    put32(d.block(0), 470, 70007);
    put32(d.block(0), 474, 500);
    assert!(scan(&mut d).is_err());
    put32(d.block(0), 470, 70008);
    assert_eq!(scan(&mut d).unwrap()[0].start, 70008);
    put32(d.block(0), 474, u32::MAX);
    assert!(scan(&mut d).is_err());
    let before = d.reads;
    for offset in [69_999, 70_000, u64::MAX] {
        assert!(PART.read(&mut d, offset, &mut [0; 1024]).is_err());
    }
    assert_eq!(before, d.reads);
}

#[test]
fn extended_mbr_links_are_relative_to_container() {
    let mut d = image();
    d.block(0)[450] = 0x0f;
    for at in [8, 108, 208] {
        let e = d.block(at);
        e.fill(0);
        e[510..].copy_from_slice(&[0x55, 0xaa]);
        e[450] = 11;
        put32(e, 454, 2);
        put32(e, 458, 98);
        if at != 208 {
            e[466] = 5;
            put32(e, 470, at as u32 - 8 + 100);
            put32(e, 474, 100);
        }
    }
    let starts: Vec<_> = scan(&mut d).unwrap().into_iter().map(|p| p.start).collect();
    assert_eq!(starts, [10, 110, 210]);
    for offset in [0, 2, 100, 69_901, u32::MAX] {
        put32(d.block(108), 470, offset);
        assert!(scan(&mut d).is_err());
    }
}

// Independent bit-at-a-time reference using the forward polynomial.
fn crc(data: &[u8]) -> u32 {
    let mut r = !0u32;
    for b in data {
        r ^= (b.reverse_bits() as u32) << 24;
        for _ in 0..8 {
            r = (r << 1) ^ if r >> 31 != 0 { 0x04c1_1db7 } else { 0 };
        }
    }
    !r.reverse_bits()
}

fn gpt() -> Image {
    let mut d = image();
    // The MBR fixture's boot sector at LBA 8 is inside the GPT array (LBAs 2..33).
    d.blocks.remove(&8);
    d.block(0)[450] = 0xee;
    put32(d.block(0), 454, 1);
    put32(d.block(0), 458, 79999);
    let table = d.block(2);
    table[..16].copy_from_slice(&[0x28,0x73,0x2a,0xc1,0x1f,0xf8,0xd2,0x11,0xba,0x4b,0,0xa0,0xc9,0x3e,0xc9,0x3b]);
    table[16] = 1;
    put64(table, 32, 2048);
    put64(table, 40, 72047);
    seal_gpt(&mut d);
    d
}

fn seal_gpt(d: &mut Image) {
    let mut entries = vec![0; 16384];
    d.read(2, &mut entries).unwrap();
    let checksum = crc(&entries);
    for (i, page) in entries.chunks_exact(512).enumerate() {
        d.block(79967 + i as u64).copy_from_slice(page);
    }
    for (at, other, table) in [(1,79999,2), (79999,1,79967)] {
        let h = d.block(at);
        h[..8].copy_from_slice(b"EFI PART");
        put32(h, 8, 0x10000);
        put32(h, 12, 92);
        put32(h, 16, 0);
        put64(h, 24, at);
        put64(h, 32, other);
        put64(h, 40, 34);
        put64(h, 48, 79966);
        put64(h, 72, table);
        put32(h, 80, 128);
        put32(h, 84, 128);
        put32(h, 88, checksum);
        let sum = crc(&h[..92]);
        put32(h, 16, sum);
    }
}

#[test]
fn gpt_both_headers_tables_and_bounds() {
    let mut d = gpt();
    assert_eq!(scan(&mut d).unwrap(), [Partition { scheme: Scheme::Gpt, start: 2048, sectors: 70000 }]);
    for block in [1, 2, 79967, 79999] {
        let mut bad = d.clone();
        bad.block(block)[57] ^= 1;
        assert!(scan(&mut bad).is_err(), "damaged {block}");
    }
    // Isolate each checksum check from the comparison of the two copies.
    let mut bad = d.clone();
    bad.block(1)[16] ^= 1;
    assert_eq!(scan(&mut bad), Err("invalid GPT header"));
    let mut bad = d.clone();
    bad.block(2)[57] ^= 1;
    bad.block(79967)[57] ^= 1;
    assert_eq!(scan(&mut bad), Err("GPT entry checksum"));
    for (off, v) in [(32,33), (40,79967), (40,u64::MAX), (32,74000)] {
        let mut bad = d.clone();
        put64(bad.block(2), off, v);
        seal_gpt(&mut bad);
        assert!(scan(&mut bad).is_err());
    }
    let e = d.block(2);
    e.copy_within(0..128, 128);
    seal_gpt(&mut d);
    assert!(scan(&mut d).is_err());
}

#[test]
fn fragmented_reads_empty_files_and_io_errors() {
    let mut d = image();
    let v = Volume::mount(&mut d, PART).unwrap();
    assert_eq!(v.entry(0, 0).unwrap().0, "EMPTY");
    assert_eq!(v.info(0).unwrap().kind, Kind::Dir);
    assert_eq!(v.entry(0, 1).unwrap().0, "NOTE.TXT");
    assert!(v.entry(0, u64::MAX).is_none());
    let file = v.lookup(&["nOtE.TxT"]).unwrap();
    assert_eq!(v.info(file).unwrap().size, 518);
    let mut buf = [0; 12];
    assert_eq!(v.read(&mut d, file, 509, &mut buf), Ok(9));
    assert_eq!(&buf[..9], b"...abcdef");
    assert_eq!(v.read(&mut d, file, u64::MAX, &mut buf), Ok(0));
    assert_eq!(v.read(&mut d, v.lookup(&["empty"]).unwrap(), 0, &mut buf), Ok(0));
    assert!(v.read(&mut d, 0, 0, &mut buf).is_err());
    d.fault = Some(DATA + 7);
    assert_eq!(v.read(&mut d, file, 512, &mut buf), Err("I/O"));
}

#[test]
fn multiple_sectors_per_cluster_and_one_fat() {
    let mut d = image();
    d.capacity = Some(150_000);
    let part = Partition { sectors: 135_000, ..PART };
    let b = d.block(8);
    b[13] = 2;
    b[16] = 1;
    put32(b, 32, part.sectors as u32);
    put32(b, 36, 1100);
    // Data still starts at DATA. Each cluster now contains two sectors.
    put32(d.block(DATA), 28, 1030);
    d.block(DATA + 2).fill(1);
    d.block(DATA + 3).fill(2);
    d.block(DATA + 14).fill(3);
    d.fault = Some(FAT + 550); // the old mirror must not be touched
    let v = Volume::mount(&mut d, part).unwrap();
    let id = v.lookup(&["note.txt"]).unwrap();
    let mut buf = [0; 530];
    assert_eq!(v.read(&mut d, id, 510, &mut buf), Ok(520));
    assert_eq!(&buf[..2], &[1; 2]);
    assert_eq!(&buf[2..514], &[2; 512]);
    assert_eq!(&buf[514..520], &[3; 6]);
    assert_eq!(&buf[520..], &[0; 10]);
}

#[test]
fn nested_directories_stop_at_the_path_limit() {
    let mut d = image();
    for i in 0..crate::path::DEPTH_MAX {
        let cluster = i + 2;
        d.link(cluster, END);
        let sector = d.block(DATA + i as u64);
        sector.fill(0);
        sector[..11].copy_from_slice(b"DIR        ");
        sector[11] = 16;
        sector[26] = (cluster + 1) as u8;
    }
    assert_eq!(Volume::mount(&mut d, PART).err(), Some("FAT directory limit"));
    d.block(DATA + crate::path::DEPTH_MAX as u64 - 1).fill(0);
    let volume = Volume::mount(&mut d, PART).unwrap();
    let leaf = volume.lookup(&["dir"; crate::path::DEPTH_MAX - 1]).unwrap();
    assert_eq!(volume.info(leaf).unwrap().size, 0);
}

#[test]
fn rejects_bad_geometry_and_tables() {
    for (off, value) in [(12,0), (13,0), (13,3), (14,0), (16,0), (16,3), (17,1), (21,0), (22,1),
                         (40,0x82), (42,1), (44,1), (510,0)] {
        let mut d = image();
        d.block(8)[off] = value;
        assert!(Volume::mount(&mut d, PART).is_err(), "field {off}");
    }
    for (off, value) in [(32,70001), (32,4096), (36,1), (36,u32::MAX), (44,70000)] {
        let mut d = image();
        put32(d.block(8), off, value);
        assert!(Volume::mount(&mut d, PART).is_err());
        assert_eq!(d.reads, 1, "bad geometry reached the FAT");
    }
    let mut disagree = image();
    disagree.block(FAT + 550)[12] ^= 1;
    assert_eq!(Volume::mount(&mut disagree, PART).err(), Some("FAT copies disagree"));
    let mut d = image();
    d.block(FAT)[0] = 0;
    assert!(Volume::mount(&mut d, PART).is_err());
    d.block(8)[40] = 0x81; // mirroring disabled, active copy 1
    assert!(Volume::mount(&mut d, PART).is_ok());
    for block in [8, FAT + 550, DATA] {
        d.fault = Some(block);
        assert!(Volume::mount(&mut d, PART).is_err());
    }
}

#[test]
fn refuses_bad_chains_and_aliases() {
    for (at, next) in [(2,2), (3,0), (3,1), (3,3), (3,END), (3,69999), (3,0x0fff_fff7),
                       (9,3), (9,2), (9,10)] {
        let mut d = image();
        d.link(at, next);
        assert!(Volume::mount(&mut d, PART).is_err(), "link {at} to {next}");
    }
    for (attr, cluster, size) in [(0,3,518), (16,2,0), (16,0,0), (16,4,123)] {
        let mut d = image();
        let dir = d.block(DATA);
        dir[43] = attr;
        dir[58] = cluster;
        put32(dir, 60, size);
        assert!(Volume::mount(&mut d, PART).is_err());
    }
    let mut d = image();
    d.block(DATA)[32..43].copy_from_slice(b"NOTE    TXT");
    assert!(Volume::mount(&mut d, PART).is_err());
}

fn long_image() -> Image {
    let mut d = image();
    // The order-2 slot is the last entry of one cluster, the rest in the next.
    d.link(2, 4);
    d.link(4, END);
    let first = *d.block(DATA);
    for slot in d.block(DATA).chunks_exact_mut(32) {
        slot[0] = 0xe5;
    }
    d.block(DATA + 2)[32..64].copy_from_slice(&first[..32]);
    let sum = first[..11].iter().fold(0u8, |s, b| s.rotate_right(1).wrapping_add(*b));
    let mut units: Vec<u16> = "Check a 🐉 name.txt".encode_utf16().chain([0]).collect();
    units.resize(26, 0xffff);
    for (at, offset, n) in [(DATA, 480, 0x42), (DATA + 2, 0, 1)] {
        let slot = &mut d.block(at)[offset..offset + 32];
        slot[0] = n;
        slot[11] = 15;
        slot[13] = sum;
        let start = if n == 1 { 0 } else { 13 };
        for (i, off) in [1,3,5,7,9,14,16,18,20,22,24,28,30].into_iter().enumerate() {
            slot[off..off + 2].copy_from_slice(&units[start + i].to_le_bytes());
        }
    }
    d
}

#[test]
fn long_names_across_clusters() {
    let mut d = long_image();
    let volume = Volume::mount(&mut d, PART).unwrap();
    let name = volume.entry(0, 0).unwrap().0;
    assert_eq!(name, "Check a 🐉 name.txt");
    assert_eq!(volume.lookup(&[name]).unwrap(), volume.lookup(&["note.txt"]).unwrap());
    // All long slots agree with one another, but the short entry has been replaced.
    let mut changed = d.clone();
    changed.block(DATA + 2)[32] = b'V';
    assert_eq!(Volume::mount(&mut changed, PART).err(), Some("long name checksum or sequence"));
    for (at, pos, value) in [(DATA,480,0x55), (DATA,493,0), (DATA,511,1),
                             (DATA+2,0,2), (DATA+2,1,b'/'), (DATA+2,13,42), (DATA+2,2,0xd8)] {
        let mut bad = d.clone();
        bad.block(at)[pos] = value;
        assert!(Volume::mount(&mut bad, PART).is_err(), "accepted {at} byte {pos}");
    }
}

#[test]
fn damaged_tables_directories_and_boot_sectors() {
    let mut seed = 0x7925_1298_1736_87adu64;
    let mut rand = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let base = long_image();
    let mut accepted = 0;
    for _ in 0..20_000 {
        let mut d = base.clone();
        for _ in 0..1 + rand() % 4 {
            let (lba, offset, len) = [(0,446,66), (8,11,48), (FAT,0,48),
                (DATA,480,32), (DATA+2,0,96)][rand() % 5];
            let at = offset + rand() % len;
            let value = rand() as u8;
            d.block(lba)[at] = value;
            if lba == FAT {
                d.block(lba + 550)[at] = value;
            }
        }
        let Ok(parts) = scan(&mut d) else { continue };
        for p in parts {
            if let Ok(v) = Volume::mount(&mut d, p) {
                accepted += 1;
                for i in 0..v.info(0).unwrap().size {
                    let (name, info) = v.entry(0, i).unwrap();
                    let node = v.lookup(&[name]).unwrap();
                    assert_eq!(v.info(node), Some(info));
                    if info.kind == Kind::File {
                        let mut data = [0; 600];
                        assert_eq!(v.read(&mut d, node, 0, &mut data), Ok(info.size.min(600) as usize));
                    }
                }
            }
        }
    }
    assert!((1000..18000).contains(&accepted), "not enough diversity: {accepted}");
    let base = gpt();
    for i in 0..2000 {
        let mut d = base.clone();
        let lba = [1,2,79967,79999][rand() % 4];
        d.block(lba)[rand() % 92] ^= 1 << (rand() % 8);
        if i % 4 == 0 && lba == 1 {
            let h = d.block(1);
            put32(h, 16, 0);
            let sum = crc(&h[..92]);
            put32(h, 16, sum);
        }
        if let Ok(parts) = scan(&mut d) {
            assert!(parts.iter().all(|p| p.start >= 34 && p.start + p.sectors <= 79967));
        }
    }
}
