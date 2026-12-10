//! Partition tables and FAT32 against disks made by mtools (`tools/make-fat-disk.py`): an
//! independent writer, so these tests check our reader, not our own idea of the format.
//! Needs python3 and mtools (installed on both build PCs, see docs/SAFETY.md).

use crate::ReadAt;
use crate::fat::{self, Error, Kind, Node, Volume};
use crate::part::{self, Scheme};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

struct Disks {
    src: PathBuf,
    gpt: Vec<u8>,
    mbr4k: Vec<u8>,
    whole: Vec<u8>,
    looped: Vec<u8>,
    cut: Vec<u8>,
    freed: Vec<u8>,
    /// What the tool says the kernel must log for `src` mounted at `/d`.
    expect: String,
}

fn tool(args: &[&str]) -> String {
    let out = Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/make-fat-disk.py"))
        .args(args)
        .output()
        .expect("python3 is needed for the FAT tests");
    assert!(out.status.success(), "make-fat-disk.py {args:?} failed (is mtools installed?): {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn disks() -> &'static Disks {
    static D: OnceLock<Disks> = OnceLock::new();
    D.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("hydrogen-fat-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = |n: &str| dir.join(n).to_str().unwrap().to_string();
        tool(&["tree", &p("src")]);
        let make = |name: &str, extra: &[&str]| {
            let mut args = vec!["disk", &*Box::leak(p(name).into_boxed_str()), "--src"];
            let src = Box::leak(p("src").into_boxed_str());
            args.push(src);
            args.extend_from_slice(extra);
            tool(&args);
            std::fs::read(p(name)).unwrap()
        };
        let d = Disks {
            gpt: make("gpt.img", &["--layout", "gpt", "--size-mib", "4", "--label", "GPT DISK"]),
            mbr4k: make("mbr4k.img", &["--layout", "mbr", "--size-mib", "6", "--sector", "4096", "--label", "MBR4K"]),
            whole: make("whole.img", &["--layout", "whole", "--size-mib", "2"]),
            looped: make("loop.img", &["--layout", "whole", "--size-mib", "2", "--damage", "loop:big.bin"]),
            cut: make("cut.img", &["--layout", "whole", "--size-mib", "2", "--damage", "cut:big.bin"]),
            freed: make("free.img", &["--layout", "whole", "--size-mib", "2", "--damage", "free:big.bin"]),
            expect: tool(&["expect", &p("src"), "/d"]),
            src: dir.join("src"),
        };
        d
    })
}

/// A partition of an in-memory disk.
struct Slice<'a> {
    disk: &'a [u8],
    start: u64,
    len: u64,
}

impl ReadAt for Slice<'_> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), ()> {
        if offset.checked_add(buf.len() as u64).is_none_or(|end| end > self.len) {
            return Err(());
        }
        let mut d = self.disk;
        d.read_at(self.start + offset, buf)
    }
}

/// The one FAT32 volume on a disk image.
fn volume(disk: &[u8], sector: u64) -> (Scheme, Slice<'_>, Volume) {
    let mut d = disk;
    let (scheme, parts) = part::scan(&mut d, sector, disk.len() as u64 / sector).expect("partition table");
    assert_eq!(parts.len(), 1);
    let mut s = Slice { disk, start: parts[0].first_lba * sector, len: parts[0].sectors * sector };
    let len = s.len;
    let v = Volume::open(&mut s, len).expect("FAT32 volume");
    (scheme, s, v)
}

fn read_all(v: &Volume, dev: &mut impl ReadAt, n: &Node) -> Result<Vec<u8>, Error> {
    let mut out = vec![0; n.size as usize];
    let got = v.read(dev, n, 0, &mut out)?;
    assert_eq!(got, out.len());
    Ok(out)
}

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// The same lines the kernel logs (and `make-fat-disk.py expect` prints), sorted.
fn walk(v: &Volume, dev: &mut impl ReadAt, at: &str, node: &Node, out: &mut Vec<String>, depth: usize) -> Result<(), Error> {
    for e in v.list(dev, node)? {
        let p = format!("{at}/{}", e.name);
        match e.node.kind {
            Kind::Dir => {
                out.push(format!("folder {p}"));
                if depth < 32 {
                    walk(v, dev, &p, &e.node, out, depth + 1)?;
                }
            }
            Kind::File => {
                let data = read_all(v, dev, &e.node)?;
                out.push(format!("file {p} {} bytes fnv1a {:016x}", data.len(), fnv1a(&data)));
            }
        }
    }
    Ok(())
}

fn listing(disk: &[u8], sector: u64) -> (Scheme, String) {
    let (scheme, mut s, v) = volume(disk, sector);
    let mut out = Vec::new();
    walk(&v, &mut s, "/d", &v.root(), &mut out, 0).expect("walk");
    out.sort();
    (scheme, out.join("\n") + "\n")
}

#[test]
fn every_layout_shows_exactly_what_mtools_wrote() {
    let d = disks();
    assert_eq!(listing(&d.gpt, 512), (Scheme::Gpt, d.expect.clone()));
    assert_eq!(listing(&d.mbr4k, 4096), (Scheme::Mbr, d.expect.clone()));
    assert_eq!(listing(&d.whole, 512), (Scheme::Whole, d.expect.clone()));
    // the listing really covers everything: long, Unicode, upper-case and empty names are in it
    for name in ["A long file name, with spaces.txt", "\u{fc}ber-\u{e9}t\u{e9}-\u{65e5}\u{672c}.txt", "README.TXT", "empty.txt 0 bytes", "file number 39.txt"] {
        assert!(d.expect.contains(name), "{name} missing from the expected listing");
    }
}

#[test]
fn partition_details() {
    let d = disks();
    let mut g = &d.gpt[..];
    let (_, parts) = part::scan(&mut g, 512, d.gpt.len() as u64 / 512).unwrap();
    assert_eq!((parts[0].number, parts[0].first_lba, parts[0].kind, parts[0].name.as_str()), (1, 2048, part::Kind::BasicData, "Hydrogen test"));
    assert!(parts[0].kind.may_be_fat());
    let mut m = &d.mbr4k[..];
    let (_, parts) = part::scan(&mut m, 4096, d.mbr4k.len() as u64 / 4096).unwrap();
    assert_eq!((parts[0].first_lba, parts[0].kind), (256, part::Kind::Mbr(0x0C)));
    assert_eq!(volume(&d.gpt, 512).2.label(), "GPT DISK");
    assert_eq!(volume(&d.whole, 512).2.label(), "HYDROGEN");
}

#[test]
fn reads_in_any_piece_size_and_offset() {
    let d = disks();
    let (_, mut s, v) = volume(&d.gpt, 512);
    let truth = std::fs::read(d.src.join("big.bin")).unwrap();
    let node = v.lookup(&mut s, "/big.bin").unwrap();
    assert_eq!(node.size, truth.len() as u64);
    for piece in [1usize, 7, 511, 512, 513, 4096, 65_536, truth.len() + 10] {
        let mut got = Vec::new();
        let mut buf = vec![0; piece];
        loop {
            let n = v.read(&mut s, &node, got.len() as u64, &mut buf).unwrap();
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
        }
        assert_eq!(got, truth, "piece size {piece}");
    }
    // past the end: nothing, not an error
    assert_eq!(v.read(&mut s, &node, truth.len() as u64, &mut buf_of(10)), Ok(0));
    assert_eq!(v.read(&mut s, &node, u64::MAX, &mut buf_of(10)), Ok(0));
}

fn buf_of(n: usize) -> Vec<u8> {
    vec![0; n]
}

#[test]
fn lookups() {
    let d = disks();
    let (_, mut s, v) = volume(&d.whole, 512);
    assert_eq!(v.lookup(&mut s, "/").unwrap(), v.root());
    let leaf = v.lookup(&mut s, "/deep/a/b/c/leaf.txt").unwrap();
    assert_eq!(read_all(&v, &mut s, &leaf).unwrap(), b"Four folders down.\n");
    // FAT ignores case
    assert_eq!(v.lookup(&mut s, "/DEEP/A/b/C/LEAF.TXT").unwrap(), leaf);
    assert_eq!(v.lookup(&mut s, "/readme.txt").unwrap(), v.lookup(&mut s, "/README.TXT").unwrap());
    assert_eq!(v.lookup(&mut s, "/nope"), Err(Error::NotFound));
    assert_eq!(v.lookup(&mut s, "/notes.txt/x"), Err(Error::NotADir));
    assert_eq!(v.lookup(&mut s, "/deep//a"), Err(Error::BadPath));
    assert_eq!(v.lookup(&mut s, "deep"), Err(Error::BadPath));
    let deep = v.lookup(&mut s, "/deep").unwrap();
    assert_eq!(v.read(&mut s, &deep, 0, &mut buf_of(4)), Err(Error::IsADir));
    let notes = v.lookup(&mut s, "/notes.txt").unwrap();
    assert_eq!(v.list(&mut s, &notes), Err(Error::NotADir));
    let empty = v.lookup(&mut s, "/empty.txt").unwrap();
    assert_eq!((empty.size, v.read(&mut s, &empty, 0, &mut buf_of(4))), (0, Ok(0)));
    let many = v.lookup(&mut s, "/many").unwrap();
    assert_eq!(v.list(&mut s, &many).unwrap().len(), 40);
}

#[test]
fn broken_chains_are_errors_not_hangs() {
    let d = disks();
    for (img, why) in [(&d.cut, "file's chain is shorter than its size"), (&d.freed, "chain runs into a free cluster")] {
        let (_, mut s, v) = volume(img, 512);
        let big = v.lookup(&mut s, "/big.bin").unwrap();
        let mut buf = vec![0; big.size as usize];
        assert_eq!(v.read(&mut s, &big, 0, &mut buf), Err(Error::Damaged(why)));
        // the rest of the disk still reads
        let notes = v.lookup(&mut s, "/notes.txt").unwrap();
        assert!(read_all(&v, &mut s, &notes).unwrap().starts_with(b"Hello from a FAT32 disk."));
    }
    // A chain that loops back from its middle: reading still ends (it never goes past the
    // file's size), but the second half repeats the first. Known limit: not detected.
    let (_, mut s, v) = volume(&d.looped, 512);
    let big = v.lookup(&mut s, "/big.bin").unwrap();
    let got = read_all(&v, &mut s, &big).unwrap();
    assert_ne!(got, std::fs::read(d.src.join("big.bin")).unwrap());
}

#[test]
fn damaged_tables_are_refused() {
    let d = disks();
    let scan = |img: &[u8], sector: u64| {
        let mut r = img;
        part::scan(&mut r, sector, img.len() as u64 / sector).map(|(s, _)| s)
    };
    let broken = |img: &[u8], at: usize, value: u8| {
        let mut v = img.to_vec();
        v[at] = value;
        v
    };
    assert_eq!(scan(&broken(&d.gpt, 512 + 20, 1), 512), Err(part::Error::Damaged("GPT header checksum")));
    assert_eq!(scan(&broken(&d.gpt, 512 + 3, b'X'), 512), Err(part::Error::Damaged("protective MBR, but no GPT header")));
    assert_eq!(scan(&broken(&d.gpt, 1024 + 40, 0x01), 512), Err(part::Error::Damaged("GPT entries checksum")));
    assert_eq!(scan(&broken(&d.mbr4k, 446, 0x12), 4096), Err(part::Error::Damaged("MBR entry with a bad boot flag")));
    // MBR partition reaching past the end, and two overlapping ones
    let mut past = d.mbr4k.clone();
    past[446 + 12..446 + 16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(scan(&past, 4096), Err(part::Error::Damaged("partition reaches past the end of the disk")));
    let mut twice = d.mbr4k.clone();
    twice.copy_within(446..462, 462);
    assert_eq!(scan(&twice, 4096), Err(part::Error::Damaged("partitions overlap")));
    assert_eq!(scan(&vec![0u8; 1 << 20], 512), Err(part::Error::NoTable));
    // a disk read that fails is reported as such
    let mut short = &d.gpt[..600];
    assert_eq!(part::scan(&mut short, 512, d.gpt.len() as u64 / 512).map(|(s, _)| s), Err(part::Error::Io));
    // FAT boot sector checks
    let mut s = &d.whole[..];
    assert!(Volume::open(&mut s, 1024).is_err(), "a volume bigger than its partition");
    for (at, value, why) in [(12, 0x03, "sector size"), (13, 3, "cluster size"), (22, 1, "not FAT32 (FAT12/16, or an unknown version)"), (510, 0, "no boot sector signature")] {
        let img = broken(&d.whole, at, value);
        let mut r = &img[..];
        assert_eq!(Volume::open(&mut r, img.len() as u64).unwrap_err(), Error::NotFat(why));
    }
}

#[test]
fn folder_entries() {
    fn short(name: &[u8; 11], attr: u8, case: u8, cluster: u32, size: u32) -> [u8; 32] {
        let mut e = [0u8; 32];
        e[..11].copy_from_slice(name);
        e[11] = attr;
        e[12] = case;
        e[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        e[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        e[28..32].copy_from_slice(&size.to_le_bytes());
        e
    }
    fn long(seq: u8, sum: u8, text: &str) -> [u8; 32] {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        if units.len() < 13 {
            units.push(0);
        }
        units.resize(13, 0xFFFF);
        let mut e = [0u8; 32];
        e[0] = seq;
        e[11] = 0x0F;
        e[13] = sum;
        for (u, at) in units.iter().zip([1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]) {
            e[at..at + 2].copy_from_slice(&u.to_le_bytes());
        }
        e
    }
    let sum = fat::short_checksum(b"LONGNA~1TXT");
    let names = |entries: &[[u8; 32]]| fat::parse_dir(&entries.concat()).into_iter().map(|e| e.name).collect::<Vec<_>>();
    let s = short(b"LONGNA~1TXT", 0x20, 0, 5, 3);
    // a long name in two parts, last part first
    assert_eq!(names(&[long(0x42, sum, "ame.txt"), long(1, sum, "a-very-long-n"), s]), ["a-very-long-name.txt"]);
    // wrong checksum, parts out of order, a missing part: the short name is used
    assert_eq!(names(&[long(0x41, sum ^ 1, "x.txt"), s]), ["LONGNA~1.TXT"]);
    assert_eq!(names(&[long(1, sum, "a"), long(0x42, sum, "b"), s]), ["LONGNA~1.TXT"]);
    assert_eq!(names(&[long(0x42, sum, "name.txt"), s]), ["LONGNA~1.TXT"]);
    // lower-case flags, 0x05 for a real 0xE5, deleted entries, label, dot entries, end marker
    let mut e5 = short(b"\x05ABC    TXT", 0x20, 0, 6, 1);
    e5[0] = 0x05;
    let entries = [
        short(b".          ", 0x10, 0, 2, 0),
        short(b"..         ", 0x10, 0, 0, 0),
        short(b"VOLUME     ", 0x08, 0, 0, 0),
        short(b"\xE5GONE   TXT", 0x20, 0, 7, 1),
        short(b"NOTES   TXT", 0x20, 0x18, 8, 1),
        short(b"MIXED   TXT", 0x20, 0x08, 9, 1),
        e5,
        short(b"BAD\x01    TXT", 0x20, 0, 10, 1),
        [0u8; 32],
        short(b"AFTER   END", 0x20, 0, 11, 1),
    ];
    assert_eq!(names(&entries), ["notes.txt", "mixed.TXT", "\u{3f}ABC.TXT"]);
    // a long name that is not a valid Hydrogen name falls back to the short one; "/" is not allowed
    assert_eq!(names(&[long(0x41, sum, "a/b"), s]), ["LONGNA~1.TXT"]);
}

/// 20,000 randomly damaged disks: every call must end with a result (no panic, no hang).
#[test]
fn random_damage() {
    let d = disks();
    let mut seed: u64 = std::env::var("FUZZ_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0x5eed_fa73);
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut img = d.gpt.clone();
    let (mut mounted, mut refused) = (0, 0);
    for _ in 0..20_000 {
        // most damage where the structures are: tables, boot sector, FATs, the first folders
        let changes: Vec<(usize, u8)> = (0..1 + next() % 8)
            .map(|_| {
                // GPT (first 17 KiB), boot sector, FATs and first folders, or anywhere
                let at = match next() % 4 {
                    0 => next() as usize % (34 * 512),
                    1 => (1 << 20) + next() as usize % 512,
                    2 => (1 << 20) + next() as usize % (160 << 10),
                    _ => next() as usize % img.len(),
                };
                let old = img[at];
                img[at] = next() as u8;
                (at, old)
            })
            .collect();
        let mut r = &img[..];
        let scanned = part::scan(&mut r, 512, img.len() as u64 / 512);
        if scanned.is_err() {
            refused += 1;
        }
        if let Ok((_, parts)) = scanned {
            for p in parts {
                let mut s = Slice { disk: &img, start: p.first_lba * 512, len: p.sectors * 512 };
                let len = s.len;
                match Volume::open(&mut s, len) {
                    Ok(v) => {
                        mounted += 1;
                        let _ = walk(&v, &mut s, "/d", &v.root(), &mut Vec::new(), 0);
                        let _ = v.lookup(&mut s, "/many/file number 39.txt");
                    }
                    Err(_) => refused += 1,
                }
            }
        }
        for (at, old) in changes.into_iter().rev() {
            img[at] = old;
        }
    }
    assert_eq!(img, d.gpt, "the test changed its own disk");
    assert!(mounted > 1000 && refused > 100, "the damage was too mild or too strong: {mounted} mounted, {refused} refused");
}
