//! Checks the boot archive and the file system in memory (Phase 5.2). The archive reader itself is
//! tested in depth on the host (`crates/hydrogen-fs`); this checks the kernel's copy of it on
//! the real archive.

use crate::{boot, fs, kprintln};
use alloc::borrow::Cow;
use alloc::vec::Vec;
use hydrogen_fs::ramfs::{self, UnpackError};
use hydrogen_fs::tar::{self, Error, Kind};

/// Write the checksum of the 512-byte header at the start of `h` (after editing it).
fn reseal(h: &mut [u8]) {
    h[148..156].fill(b' ');
    let sum: u32 = h[..512].iter().map(|&b| b as u32).sum();
    let digits = alloc::format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(digits.as_bytes());
}

pub fn run() {
    let archive = boot::module(fs::ARCHIVE).expect("the boot archive is missing");
    let entries = tar::entries(archive).expect("the boot archive is damaged");
    let first_file = entries.iter().find(|e| e.kind == Kind::File).expect("no files");
    let file_at = first_file.data.as_ptr() as usize - archive.as_ptr() as usize - 512;

    let damaged = |at: usize, edit: &dyn Fn(&mut [u8])| {
        let mut a = archive.to_vec();
        edit(&mut a[at..at + 512]);
        tar::entries(&a).err()
    };
    assert_eq!(damaged(0, &|h| h[0] ^= 1), Some(Error::BadChecksum { at: 0 }));
    let link = |h: &mut [u8]| {
        h[156] = b'2';
        reseal(h)
    };
    assert_eq!(damaged(0, &link), Some(Error::Unsupported { at: 0, kind: b'2' }));
    let escape = |h: &mut [u8]| {
        h[..100].fill(0);
        h[..12].copy_from_slice(b"../../escape");
        reseal(h)
    };
    assert_eq!(damaged(0, &escape), Some(Error::BadName { at: 0 }));
    let huge = |h: &mut [u8]| {
        h[124..136].copy_from_slice(b"77777777777\0");
        reseal(h)
    };
    assert_eq!(damaged(file_at, &huge), Some(Error::Truncated { at: file_at }));
    assert!(matches!(tar::entries(&archive[..archive.len() / 2]), Err(Error::Truncated { .. })));
    kprintln!("[hydrogen] selftest boot files: ok ({} entries checked; 5 kinds of damage refused)", entries.len());

    fs::with(|f| {
        let before = f.usage();
        assert_eq!(f.unpack("/boot", archive), Err(UnpackError::Fs(ramfs::Error::Exists)));
        assert_eq!(f.usage(), before, "a refused unpack changed something");

        // A file that starts as archive contents is copied on its first change; the archive stays.
        let original = fs::fnv1a(first_file.data);
        let id = f.create_file("/tmp/copy", Cow::Borrowed(first_file.data)).expect("create");
        assert_eq!(f.usage().0, before.0, "nothing copied yet");
        f.write(id, 0, b"changed").expect("write");
        let mut back = Vec::from([0u8; 7]);
        f.read(id, 0, &mut back).expect("read");
        assert_eq!(back, b"changed");
        assert_eq!(fs::fnv1a(first_file.data), original, "the archive itself changed");
        f.remove("/tmp/copy").expect("remove");
        assert_eq!(f.usage(), before, "memory not given back");
    });
    kprintln!("[hydrogen] selftest boot files: ok (unpacking twice refused; files are copied only when changed)");
}
