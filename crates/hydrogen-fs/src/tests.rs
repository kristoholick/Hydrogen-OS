use crate::path::{self, PathError};
use crate::ramfs::{self, Info, Kind, RamFs};
use crate::tar::{self, Entry, Error};
use std::borrow::Cow;

/// Made by GNU tar (`--format=ustar`), see the 5.2 notes in docs/CHAT_MEMORY.md.
static SAMPLE: &[u8] = include_bytes!("../testdata/sample.tar");
const LONG: &str = "long-folder-name-number-one/long-folder-name-number-two/long-folder-name-number-three";

// ---------- a small archive writer for hand-made cases ----------

fn header(name: &str, prefix: &str, kind: u8, size: u64) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..108].copy_from_slice(b"0000644\0");
    h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    h[136..148].copy_from_slice(b"00000000000\0");
    h[156] = kind;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    seal(&mut h);
    h
}

/// Write the checksum for the header's current contents.
fn seal(h: &mut [u8]) {
    h[148..156].fill(b' ');
    let sum: u32 = h[..512].iter().map(|&b| b as u32).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}

fn file(name: &str, data: &[u8]) -> Vec<u8> {
    let mut v = header(name, "", b'0', data.len() as u64).to_vec();
    v.extend_from_slice(data);
    v.resize(v.len().div_ceil(512) * 512, 0);
    v
}

fn dir(name: &str) -> Vec<u8> {
    header(name, "", b'5', 0).to_vec()
}

fn archive(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut v: Vec<u8> = parts.concat();
    v.extend_from_slice(&[0; 1024]);
    v
}

fn err(parts: &[Vec<u8>]) -> Error {
    tar::entries(&archive(parts)).unwrap_err()
}

// ---------- paths ----------

#[test]
fn paths() {
    assert_eq!(path::split("/").unwrap(), Vec::<&str>::new());
    assert_eq!(path::split("/boot/apps/hello").unwrap(), ["boot", "apps", "hello"]);
    assert_eq!(path::split("boot"), Err(PathError::NotAbsolute));
    assert_eq!(path::split(""), Err(PathError::NotAbsolute));
    for bad in ["//", "/a//b", "/a/", "/./a", "/a/..", "/a\nb", "/a\0b", "/\u{7f}"] {
        assert_eq!(path::split(bad), Err(PathError::BadName), "{bad:?}");
    }
    let long = "x".repeat(255);
    assert!(path::split(&format!("/{long}")).is_ok());
    assert_eq!(path::split(&format!("/{long}x")), Err(PathError::BadName));
    assert!(path::split(&"/a".repeat(32)).is_ok());
    assert_eq!(path::split(&"/a".repeat(33)), Err(PathError::TooDeep));
    assert!(path::split("/Übung/日本語 file.txt").is_ok()); // any text except control characters
}

// ---------- the archive reader ----------

#[test]
fn archive_made_by_gnu_tar() {
    let e = tar::entries(SAMPLE).unwrap();
    let list: Vec<(&str, tar::Kind, usize)> = e.iter().map(|e| (e.path.as_str(), e.kind, e.data.len())).collect();
    let long_file = format!("{LONG}/long-file-name-that-goes-on.txt");
    assert_eq!(
        list,
        [
            ("dir", tar::Kind::Dir, 0),
            ("dir/empty", tar::Kind::File, 0),
            ("dir/sub", tar::Kind::Dir, 0),
            ("dir/sub/data.bin", tar::Kind::File, 1000),
            ("exact.bin", tar::Kind::File, 512),
            ("long-folder-name-number-one", tar::Kind::Dir, 0),
            ("long-folder-name-number-one/long-folder-name-number-two", tar::Kind::Dir, 0),
            (LONG, tar::Kind::Dir, 0),
            (long_file.as_str(), tar::Kind::File, 5), // name split into prefix + name
            ("readme.txt", tar::Kind::File, 27),
        ]
    );
    assert_eq!(e[3].data, (0..1000).map(|i| (i % 251) as u8).collect::<Vec<_>>());
    assert_eq!(e[4].data, [b'x'; 512]);
    assert_eq!(e[8].data, b"deep\n");
    assert_eq!(e[9].data, b"Hello from a test archive.\n");
}

#[test]
fn small_archives() {
    assert_eq!(tar::entries(&[0; 512]).unwrap(), []);
    assert_eq!(tar::entries(&[0; 10240]).unwrap(), []); // padded to tar's usual 10 KiB
    let a = archive(&[file("a", b"1"), dir("d/"), file("d/b", b"22")]);
    let e = tar::entries(&a).unwrap();
    assert_eq!(e[2], Entry { path: "d/b".into(), kind: tar::Kind::File, data: b"22" });
    // old-style plain files have type 0 instead of '0'
    let a = archive(&[header("z", "", 0, 0).to_vec()]);
    assert_eq!(tar::entries(&a).unwrap()[0].kind, tar::Kind::File);
}

#[test]
fn cut_short_anywhere() {
    assert_eq!(tar::entries(&[]), Err(Error::Truncated { at: 0 }));
    for len in 1..SAMPLE.len() {
        let r = tar::entries(&SAMPLE[..len]);
        // The archive is 10 KiB because tar pads it; cutting only padding is fine.
        let only_padding_cut = SAMPLE[len..].iter().all(|&b| b == 0) && r.is_ok();
        assert!(only_padding_cut || matches!(r, Err(Error::Truncated { .. })), "{len}: {r:?}");
    }
    // A file whose data runs past the end.
    let mut a = file("a", &[7; 600]);
    a.truncate(512 + 600);
    assert_eq!(tar::entries(&a), Err(Error::Truncated { at: 0 }));
}

#[test]
fn damaged_headers() {
    let mut h = header("a", "", b'0', 0);
    h[0] = b'b'; // contents changed, checksum not
    assert_eq!(tar::entries(&archive(&[h.to_vec()])), Err(Error::BadChecksum { at: 0 }));

    let mut h = header("a", "", b'0', 0);
    h[257..263].copy_from_slice(b"ustar ");
    h[263..265].copy_from_slice(b" \0"); // GNU's own format
    seal(&mut h);
    assert_eq!(tar::entries(&archive(&[h.to_vec()])), Err(Error::NotUstar { at: 0 }));

    for size in [&b"0000000001x\0"[..], b"           \0", b"\x80\0\0\0\0\0\0\0\0\0\0\x05", b"99999999999\0", b"00000000001x"] {
        let mut h = header("a", "", b'0', 0);
        h[124..136].copy_from_slice(size);
        seal(&mut h);
        assert_eq!(tar::entries(&archive(&[h.to_vec()])), Err(Error::BadNumber { at: 0 }), "{size:?}");
    }
    // Leading spaces and a space instead of NUL are fine.
    let mut h = header("a", "", b'0', 0);
    h[124..136].copy_from_slice(b"         0 \0");
    seal(&mut h);
    assert!(tar::entries(&archive(&[h.to_vec()])).is_ok());

    let mut h = header("a", "", b'0', 0);
    h[148..156].copy_from_slice(b"zzzzzzz\0");
    assert_eq!(tar::entries(&archive(&[h.to_vec()])), Err(Error::BadNumber { at: 0 }));

    // Folder with contents.
    assert_eq!(err(&[header("d/", "", b'5', 1).to_vec(), vec![0; 512]]), Error::BadNumber { at: 0 });
    // The second entry is the broken one.
    let mut h = header("b", "", b'0', 0);
    h[0] = b'c';
    assert_eq!(err(&[file("a", b"x"), h.to_vec()]), Error::BadChecksum { at: 1024 });
}

#[test]
fn bad_names() {
    for name in ["", "/etc/passwd", "../up", "a/../../up", "a//b", "./a", "a/.", "a\nb", "a\x1bb", "d//"] {
        assert_eq!(err(&[file(name, b"")]), Error::BadName { at: 0 }, "{name:?}");
    }
    let mut h = header("a", "", b'0', 0);
    h[0] = 0xff; // not UTF-8
    seal(&mut h);
    assert_eq!(err(&[h.to_vec()]), Error::BadName { at: 0 });
    // A file name may not end in '/', only a folder's.
    assert_eq!(err(&[file("a/", b"")]), Error::BadName { at: 0 });
    // Prefix and name are joined: "../" may not hide in either.
    assert_eq!(err(&[header("x", "..", b'0', 0).to_vec()]), Error::BadName { at: 0 });
    assert_eq!(tar::entries(&archive(&[header("x", "p/q", b'0', 0).to_vec()])).unwrap()[0].path, "p/q/x");
    let deep = vec!["d"; 33].join("/");
    assert_eq!(err(&[file(&deep, b"")]), Error::BadName { at: 0 });
}

#[test]
fn unsupported_kinds() {
    // hard link, symbolic link, character and block device, FIFO, pax, GNU long name, contiguous
    for kind in [b'1', b'2', b'3', b'4', b'6', b'x', b'g', b'L', b'K', b'7', b'S'] {
        assert_eq!(err(&[header("a", "", kind, 0).to_vec()]), Error::Unsupported { at: 0, kind }, "{}", kind as char);
    }
}

#[test]
fn duplicates_and_conflicts() {
    assert_eq!(err(&[file("a", b"1"), file("a", b"2")]), Error::Duplicate { at: 1024 });
    assert_eq!(err(&[dir("d/"), dir("d/")]), Error::Duplicate { at: 512 });
    assert_eq!(err(&[file("a", b""), file("a/b", b"")]), Error::Duplicate { at: 512 }); // file used as folder
    assert_eq!(err(&[file("a/b", b""), file("a", b"")]), Error::Duplicate { at: 512 }); // folder used as file
    assert_eq!(err(&[file("a/b", b""), file("a/b/c", b"")]), Error::Duplicate { at: 512 });
    // A folder may be named after its contents (tar does not promise an order).
    assert!(tar::entries(&archive(&[file("d/x", b""), dir("d/")])).is_ok());
}

#[test]
fn trailing_data_and_limits() {
    let mut a = archive(&[file("a", b"1")]);
    a.push(1);
    assert_eq!(tar::entries(&a), Err(Error::TrailingData { at: 1024 }));
    let many: Vec<Vec<u8>> = (0..=tar::MAX_ENTRIES).map(|i| header(&format!("f{i}"), "", b'0', 0).to_vec()).collect();
    assert_eq!(tar::entries(&archive(&many)), Err(Error::TooMany));
    assert!(tar::entries(&archive(&many[..tar::MAX_ENTRIES])).is_ok());
}

/// Random damage must never panic, and whatever is still accepted must be sound.
#[test]
fn random_damage() {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut rnd = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut accepted = 0;
    for round in 0..200_000 {
        let mut a = SAMPLE.to_vec();
        for _ in 0..1 + rnd() % 4 {
            let at = (rnd() % 6144) as usize; // headers and data, not just padding
            a[at] = if rnd() % 3 == 0 { [0, b'0', b'/', b'.', 0xff][(rnd() % 5) as usize] } else { rnd() as u8 };
        }
        if round % 2 == 0 {
            seal_all(&mut a); // also get past the checksum
        }
        if rnd() % 8 == 0 {
            a.truncate((rnd() % a.len() as u64) as usize);
        }
        let Ok(entries) = tar::entries(&a) else { continue };
        accepted += 1;
        for e in &entries {
            assert!(path::relative(&e.path).is_ok(), "{:?}", e.path);
            let start = e.data.as_ptr() as usize - a.as_ptr() as usize;
            assert!(start % 512 == 0 && start + e.data.len() <= a.len());
            assert!(e.kind == tar::Kind::File || e.data.is_empty());
        }
        let mut paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        paths.sort();
        assert!(paths.windows(2).all(|w| w[0] != w[1]), "duplicate accepted");
    }
    assert!(accepted > 10_000, "only {accepted} accepted: test proves little");
}

/// Recompute every header checksum (a header is any block whose type field looks like one).
fn seal_all(a: &mut [u8]) {
    for block in a.chunks_mut(512) {
        if block.len() == 512 && block[257..262] == *b"ustar" {
            seal(block);
        }
    }
}

// ---------- the file system in memory ----------

fn fs() -> RamFs {
    RamFs::new(1 << 20, 100)
}

#[test]
fn folders_and_files() {
    let mut f = fs();
    let d = f.create_dir("/docs").unwrap();
    let a = f.create_file("/docs/a.txt", Cow::Owned(b"hello".to_vec())).unwrap();
    assert_eq!(f.lookup("/docs"), Ok(d));
    assert_eq!(f.lookup("/docs/a.txt"), Ok(a));
    assert_eq!(f.lookup("/"), Ok(RamFs::ROOT));
    assert_eq!(f.info(a), Ok(Info { kind: Kind::File, size: 5 }));
    assert_eq!(f.info(d), Ok(Info { kind: Kind::Dir, size: 1 }));
    assert_eq!(f.list(RamFs::ROOT).unwrap(), [("docs".to_string(), d)]);

    assert_eq!(f.lookup("/nope"), Err(ramfs::Error::NotFound));
    assert_eq!(f.lookup("/docs/a.txt/x"), Err(ramfs::Error::NotADir));
    assert_eq!(f.lookup("docs"), Err(ramfs::Error::BadPath(PathError::NotAbsolute)));
    assert_eq!(f.create_dir("/docs"), Err(ramfs::Error::Exists));
    assert_eq!(f.create_dir("/"), Err(ramfs::Error::Exists));
    assert_eq!(f.create_dir("/x/y"), Err(ramfs::Error::NotFound));
    assert_eq!(f.create_dir("/docs/a.txt/y"), Err(ramfs::Error::NotADir));
    assert_eq!(f.create_file("/docs/a.txt", Cow::Borrowed(b"")), Err(ramfs::Error::Exists));
    assert_eq!(f.list(a), Err(ramfs::Error::NotADir));
    assert_eq!(f.read(d, 0, &mut [0; 4]), Err(ramfs::Error::IsADir));
    assert_eq!(f.info(999), Err(ramfs::Error::BadNode));
}

#[test]
fn reading_and_writing() {
    let mut f = fs();
    let a = f.create_file("/a", Cow::Owned(b"hello".to_vec())).unwrap();
    let mut buf = [0; 8];
    assert_eq!(f.read(a, 1, &mut buf), Ok(4));
    assert_eq!(&buf[..4], b"ello");
    assert_eq!(f.read(a, 5, &mut buf), Ok(0));
    assert_eq!(f.read(a, u64::MAX, &mut buf), Ok(0));
    assert_eq!(f.write(a, 3, b"p!"), Ok(2));
    assert_eq!(f.write(a, 8, b"x"), Ok(1)); // a gap is filled with zeros
    let mut all = [0; 16];
    assert_eq!(f.read(a, 0, &mut all), Ok(9));
    assert_eq!(&all[..9], b"help!\0\0\0x");
    f.set_size(a, 2).unwrap();
    assert_eq!(f.info(a).unwrap().size, 2);
    assert_eq!(f.usage(), (2, 2));
    assert_eq!(f.write(a, u64::MAX, b"x"), Err(ramfs::Error::NoSpace));
}

#[test]
fn archive_files_are_copied_only_when_changed() {
    static DATA: &[u8] = b"from the archive";
    let mut f = fs();
    let a = f.create_file("/a", Cow::Borrowed(DATA)).unwrap();
    assert_eq!(f.usage().0, 0);
    assert_eq!(f.archive_data(a), Some(DATA));
    f.write(a, 0, b"FROM").unwrap();
    assert_eq!(f.archive_data(a), None);
    assert_eq!(DATA, b"from the archive"); // the archive itself is untouched
    let mut buf = [0; 16];
    f.read(a, 0, &mut buf).unwrap();
    assert_eq!(&buf, b"FROM the archive");
    assert_eq!(f.usage().0, 16);
}

#[test]
fn removing() {
    let mut f = fs();
    f.create_dir("/d").unwrap();
    f.create_file("/d/a", Cow::Owned(vec![1; 100])).unwrap();
    assert_eq!(f.remove("/d"), Err(ramfs::Error::NotEmpty));
    assert_eq!(f.remove("/"), Err(ramfs::Error::NotEmpty));
    assert_eq!(f.remove("/d/b"), Err(ramfs::Error::NotFound));
    f.remove("/d/a").unwrap();
    assert_eq!(f.usage(), (0, 2));
    f.remove("/d").unwrap();
    assert_eq!(f.usage(), (0, 1));
    assert_eq!(f.lookup("/d"), Err(ramfs::Error::NotFound));
    // A removed node's number is not usable any more, and the slot is reused.
    let gone = f.create_dir("/e").unwrap();
    f.remove("/e").unwrap();
    assert_eq!(f.info(gone), Err(ramfs::Error::BadNode));
    assert_eq!(f.stamp(gone), Err(ramfs::Error::BadNode));
    assert_eq!(f.create_dir("/f"), Ok(gone));
}

#[test]
fn stamps_tell_reused_numbers_apart() {
    let mut f = fs();
    let a = f.create_file("/a", Cow::Owned(vec![])).unwrap();
    let first = f.stamp(a).unwrap();
    assert_eq!(f.stamp(a), Ok(first)); // the same while the file lives
    f.write(a, 0, b"changed").unwrap();
    assert_eq!(f.stamp(a), Ok(first)); // changes to contents keep it
    f.remove("/a").unwrap();
    let b = f.create_file("/b", Cow::Owned(vec![])).unwrap();
    assert_eq!(b, a, "the slot is reused");
    assert_ne!(f.stamp(b).unwrap(), first);
    let c = f.create_dir("/c").unwrap();
    assert!(f.stamp(c).unwrap() > f.stamp(b).unwrap());
    assert_ne!(f.stamp(RamFs::ROOT).unwrap(), f.stamp(c).unwrap());
}

#[test]
fn folder_entries_one_at_a_time() {
    let mut f = fs();
    f.create_dir("/d").unwrap();
    let d = f.lookup("/d").unwrap();
    assert_eq!(f.entry(d, 0), Ok(None));
    let z = f.create_file("/d/z", Cow::Owned(vec![1])).unwrap();
    let a = f.create_dir("/d/a").unwrap();
    assert_eq!(f.entry(d, 0), Ok(Some(("a", a))));
    assert_eq!(f.entry(d, 1), Ok(Some(("z", z))));
    assert_eq!(f.entry(d, 2), Ok(None));
    assert_eq!(f.entry(d, u64::MAX), Ok(None));
    assert_eq!(f.entry(z, 0), Err(ramfs::Error::NotADir));
    assert_eq!(f.entry(9999, 0), Err(ramfs::Error::BadNode));
    let listed: Vec<_> = f.list(d).unwrap();
    for (i, (name, id)) in listed.iter().enumerate() {
        assert_eq!(f.entry(d, i as u64), Ok(Some((name.as_str(), *id))));
    }
}

#[test]
fn limits() {
    let mut f = RamFs::new(100, 4);
    let a = f.create_file("/a", Cow::Owned(vec![0; 60])).unwrap();
    assert_eq!(f.create_file("/b", Cow::Owned(vec![0; 41])), Err(ramfs::Error::NoSpace));
    assert_eq!(f.lookup("/b"), Err(ramfs::Error::NotFound));
    assert_eq!(f.write(a, 60, &[1; 41]), Err(ramfs::Error::NoSpace));
    assert_eq!(f.info(a).unwrap().size, 60); // unchanged
    assert_eq!(f.write(a, 60, &[1; 40]), Ok(40));
    assert_eq!(f.set_size(a, 101), Err(ramfs::Error::NoSpace));
    f.set_size(a, 10).unwrap();
    assert_eq!(f.usage(), (10, 2));
    f.create_dir("/d").unwrap();
    f.create_file("/b", Cow::Borrowed(b"free")).unwrap(); // archive contents cost no bytes
    assert_eq!(f.create_dir("/e"), Err(ramfs::Error::NoSpace)); // 4 nodes with the root
}

#[test]
fn unpacking() {
    let mut f = RamFs::new(0, 100); // borrowed contents need no bytes at all
    f.create_dir("/boot").unwrap();
    assert_eq!(f.unpack("/boot", SAMPLE), Ok((5, 5)));
    let id = f.lookup(&format!("/boot/{LONG}/long-file-name-that-goes-on.txt")).unwrap();
    assert_eq!(f.archive_data(id), Some(&b"deep\n"[..]));
    assert_eq!(f.info(f.lookup("/boot/dir/sub/data.bin").unwrap()).unwrap().size, 1000);
    assert_eq!(f.list(f.lookup("/boot").unwrap()).unwrap().iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        ["dir", "exact.bin", "long-folder-name-number-one", "readme.txt"]);
    // Only into an empty folder.
    assert_eq!(f.unpack("/boot", SAMPLE), Err(ramfs::UnpackError::Fs(ramfs::Error::Exists)));
    assert_eq!(f.unpack("/nope", SAMPLE), Err(ramfs::UnpackError::Fs(ramfs::Error::NotFound)));
}

#[test]
fn unpacking_is_all_or_nothing() {
    static BROKEN: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let broken = BROKEN.get_or_init(|| {
        let mut a = SAMPLE.to_vec();
        let last = (0..a.len()).step_by(512).filter(|&i| a[i + 257..i + 262] == *b"ustar").last().unwrap();
        a[last + 156] = b'2'; // the last entry becomes a symbolic link
        seal(&mut a[last..last + 512]);
        a
    });
    let mut f = fs();
    let before = f.usage();
    assert!(matches!(f.unpack("/", broken), Err(ramfs::UnpackError::Archive(Error::Unsupported { kind: b'2', .. }))));
    assert_eq!(f.usage(), before);
    assert_eq!(f.list(RamFs::ROOT).unwrap(), []);
    // Not enough room for all of it: refused before anything is added.
    let mut small = RamFs::new(0, 10);
    assert_eq!(small.unpack("/", SAMPLE), Err(ramfs::UnpackError::Fs(ramfs::Error::NoSpace)));
    assert_eq!(small.usage(), (0, 1));
    // Too deep where it would go.
    let mut deep = RamFs::new(0, 100);
    let mut at = String::new();
    for _ in 0..30 {
        at.push_str("/d");
        deep.create_dir(&at).unwrap();
    }
    assert_eq!(deep.unpack(&at, SAMPLE), Err(ramfs::UnpackError::Fs(ramfs::Error::BadPath(PathError::TooDeep))));
}

#[test]
fn ramfs_cut_files_give_their_memory_back() {
    let mut f = RamFs::new(64 << 20, 10);
    let a = f.create_file("/a", Cow::Owned(Vec::new())).unwrap();
    f.write(a, 0, &vec![1; 1 << 20]).unwrap();
    f.set_size(a, 0).unwrap();
    assert_eq!((f.usage().0, f.set_aside(a)), (0, 0));
    f.write(a, 0, b"again").unwrap();
    assert_eq!(f.read(a, 0, &mut [0; 8]), Ok(5));
}

#[test]
fn ramfs_says_what_a_write_needs() {
    let mut f = RamFs::new(64 << 20, 10);
    let a = f.create_file("/a", Cow::Owned(Vec::new())).unwrap();
    let chunk = vec![7u8; 65_536];
    let (mut moves, mut at) = (0, 0u64);
    while at < 40 << 20 {
        let needs = f.write_needs(a, at, chunk.len()).unwrap();
        let before = f.set_aside(a);
        f.write(a, at, &chunk).unwrap();
        // what was announced is what happened
        assert_eq!(f.set_aside(a), if needs == 0 { before } else { needs });
        assert!(needs <= at as usize + chunk.len() + (4 << 20));
        moves += usize::from(needs > 0);
        at += chunk.len() as u64;
    }
    assert!(moves < 20, "{moves} moves for 640 pieces");
    assert_eq!(f.info(a).unwrap().size, at);
    // an archive file is copied as a whole on the first write
    let b = f.create_file("/b", Cow::Borrowed(b"archive")).unwrap();
    assert_eq!((f.write_needs(b, 2, 1), f.write_needs(b, 7, 3)), (Ok(7), Ok(10)));
    assert_eq!(f.write_needs(b, u64::MAX, 2), Err(ramfs::Error::NoSpace));
    assert_eq!(f.write_needs(RamFs::ROOT, 0, 1), Err(ramfs::Error::IsADir));
}
