use super::*;
use crate::fat::{WritableDisk, WriteError::*};
use crate::partition::dword;

impl WritableDisk for Image {
    fn write_sector(&mut self, at: u64, data: &[u8]) -> Result<()> {
        assert!(at > PART.start && at < PART.start + PART.sectors && at < self.sectors());
        assert_eq!(data.len(), 512);
        self.writes += 1;
        // Simulate an ambiguous completion: bytes changed before the error was reported.
        self.block(at).copy_from_slice(data);
        if self.fail_write == Some(self.writes) || self.fail_write == Some(0) {
            return Err("write failed");
        }
        Ok(())
    }
}

fn mount(d: &mut Image) -> Volume {
    Volume::mount(d, PART).unwrap()
}

fn read(d: &mut Image, v: &Volume, name: &str) -> Vec<u8> {
    let id = v.lookup(&[name]).unwrap();
    let mut out = vec![0; v.info(id).unwrap().size as usize];
    assert_eq!(v.read(d, id, 0, &mut out), Ok(out.len()));
    out
}

#[test]
fn fragmented_overwrite_holes_and_reuse() {
    let mut d = image();
    d.block(DATA + 7)[6..].fill(0xcd);
    d.block(DATA + 2).fill(0xaa);
    let mut v = mount(&mut d);
    let id = v.lookup(&["note.txt"]).unwrap();
    v.write(&mut d, id, 510, b"test").unwrap();
    v.write(&mut d, id, 1200, b"x").unwrap();
    let mut expected = vec![b'.'; 510];
    expected.extend_from_slice(b"testcdef");
    expected.resize(1200, 0);
    expected.push(b'x');
    assert_eq!(read(&mut d, &v, "NOTE.TXT"), expected);
    assert_eq!(dword(d.block(FAT), 9*4), 4);
    let mut v = mount(&mut d);
    assert_eq!(read(&mut d, &v, "NOTE.TXT"), expected);
    v.truncate(&mut d, id).unwrap();
    assert_eq!(dword(d.block(FAT), 3*4), 0xf000_0000);
    assert_eq!(dword(d.block(FAT), 9*4), 0);
    assert_eq!(dword(d.block(FAT), 4*4), 0);
    assert_eq!(d.block(FAT).to_owned(), *d.block(FAT + 550));
    v.delete(&mut d, id).unwrap();
    let new = v.create(&mut d, 0, "note.txt").unwrap();
    assert_ne!(new, id);
    assert!(v.info(id).is_none());
    assert!(v.write(&mut d, id, 0, b"bad").is_err());
    v.write(&mut d, new, 10, b"ok").unwrap();
    let v = mount(&mut d);
    assert_eq!(read(&mut d, &v, "NOTE.TXT"), b"\0\0\0\0\0\0\0\0\0\0ok");
}

#[test]
fn long_names_across_directory_growth() {
    let mut d = image();
    // Slot 2 ends the directory. Bytes beyond it can still look like a live file.
    d.block(DATA)[96..107].copy_from_slice(b"GHOST   TXT");
    let mut v = mount(&mut d);
    let temp = v.create(&mut d, 0, "TEMP").unwrap();
    assert!(mount(&mut d).lookup(&["ghost.txt"]).is_err());
    v.delete(&mut d, temp).unwrap();
    let old = v.lookup(&["empty"]).unwrap();
    let long = "x".repeat(255);
    let id = v.create(&mut d, 0, &long).unwrap();
    assert_eq!(v.lookup(&["h~000001"]), Ok(id));
    assert_eq!(v.create(&mut d, 0, "H~000001"), Err(Denied));
    let second = v.create(&mut d, 0, "Second file.📁").unwrap();
    assert_eq!(v.lookup(&["H~000002"]), Ok(second));
    assert_eq!(v.lookup(&["empty"]), Ok(old));
    let check = mount(&mut d);
    assert!(check.lookup(&[&long]).is_ok());
    assert!(check.lookup(&["Second file.📁"]).is_ok());
    v.rename(&mut d, id, "0123456789abc").unwrap(); // exactly 13 UTF-16 units
    v.write(&mut d, id, 0, b"new").unwrap();
    v.delete(&mut d, second).unwrap();
    let check = mount(&mut d);
    assert!(check.lookup(&[&long]).is_err());
    assert!(check.lookup(&["H~000002"]).is_err());
    assert_eq!(read(&mut d, &check, "0123456789abc"), b"new");
}

#[test]
fn failures_before_commit_leave_disk_untouched() {
    let mut d = image();
    d.block(DATA)[11] = 1;
    let mut v = mount(&mut d);
    for name in ["", ".", "..", "a/", "bad?", "bad.", "bad ", "a:b", "\u{ffff}", &"a".repeat(256)] {
        assert_eq!(v.create(&mut d, 0, name), Err(InvalidName));
    }
    for id in [0, 1, usize::MAX] {
        assert_eq!(v.truncate(&mut d, id), Err(Denied));
        assert_eq!(v.delete(&mut d, id), Err(Denied));
        assert_eq!(v.rename(&mut d, id, "foo"), Err(Denied));
    }
    assert_eq!(v.rename(&mut d, 2, "Note.txt"), Err(Denied));
    assert_eq!(v.write(&mut d, 2, u64::MAX, &[]), Ok(()));
    assert_eq!(v.write(&mut d, 2, u64::MAX, b"x"), Err(NoSpace));
    assert_eq!(v.write(&mut d, 2, 2 << 20, b"x"), Err(NoSpace));
    d.fault = Some(DATA + 2);
    assert_eq!(v.write(&mut d, 2, 0, b"x"), Err(Io));
    d.fault = None;
    d.block(FAT+550)[21] = 1;
    assert_eq!(v.write(&mut d, 2, 0, b"x"), Err(Io));
    assert_eq!(d.writes, 0);
}

#[test]
fn full_dirty_and_corrupt_images() {
    let mut d = image();
    assert!(mount(&mut d).can_edit(&mut d));
    d.block(8)[40] = 0x80; // active FAT only
    assert!(!mount(&mut d).can_edit(&mut d));
    d.block(8)[40] = 0;
    d.link(1, END & !(1 << 27));
    assert!(!mount(&mut d).can_edit(&mut d));
    assert_eq!(mount(&mut d).create(&mut d, 0, "x"), Err(Denied));
    d.link(1, END);
    for at in [FAT, FAT+550] {
        d.block(at)[40..].fill(0xff);
        for i in 1..550 { d.block(at+i).fill(0xff); }
    }
    for c in 4..9 { d.link(c, END); }
    let mut v = mount(&mut d);
    assert_eq!(v.write(&mut d, 2, 0, b"more"), Err(NoSpace));
    d.block(8)[48] = 32; // points inside the FAT
    assert_eq!(v.truncate(&mut d, 1), Err(Io));
    d.block(8)[48] = 1; // invalid signatures
    assert_eq!(v.truncate(&mut d, 1), Err(Io));
    assert_eq!(d.writes, 0);
}

#[test]
fn writes_across_sectors_and_clusters_clear_old_bytes() {
    let mut d = image();
    d.capacity = Some(150_000);
    let part = Partition { sectors: 135_000, ..PART };
    d.block(8)[13] = 2;
    put32(d.block(8), 32, part.sectors as u32);
    put32(d.block(DATA), 28, 1030);
    for n in 4..8 { d.block(DATA + n).fill(0x55); }
    let mut v = Volume::mount(&mut d, part).unwrap();
    let id = v.lookup(&["empty"]).unwrap();
    v.write(&mut d, id, 500, &[7; 700]).unwrap();
    let v = Volume::mount(&mut d, part).unwrap();
    let mut expected = vec![0; 500];
    expected.resize(1200, 7);
    assert_eq!(read(&mut d, &v, "empty"), expected);
    assert!(d.block(DATA+7).iter().all(|&b| b == 0));
}

#[test]
fn repeated_edits_match_an_independent_model_after_remount() {
    let mut d = image();
    let mut v = mount(&mut d);
    let mut state = 0xfac7_1258u32;
    let mut rand = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as usize
    };
    let mut model = BTreeMap::<String, Vec<u8>>::new();
    for step in 0..1000 {
        let key = format!("file number {}.dat", rand() % 24);
        if let Some(bytes) = model.get_mut(&key) {
            let id = v.lookup(&[&key]).unwrap();
            match rand() % 6 {
                0 => {
                    v.delete(&mut d, id).unwrap();
                    model.remove(&key);
                }
                1 => {
                    v.truncate(&mut d, id).unwrap();
                    bytes.clear();
                }
                2 => {
                    let dest = format!("file number {}.dat", rand() % 24);
                    if !model.contains_key(&dest) {
                        v.rename(&mut d, id, &dest).unwrap();
                        let bytes = model.remove(&key).unwrap();
                        model.insert(dest, bytes);
                    }
                }
                _ => {
                    let at = rand() % 3000;
                    let piece = vec![rand() as u8; 1 + rand() % 800];
                    v.write(&mut d, id, at as u64, &piece).unwrap();
                    bytes.resize(bytes.len().max(at+piece.len()), 0);
                    bytes[at..at+piece.len()].copy_from_slice(&piece);
                }
            }
        } else {
            v.create(&mut d, 0, &key).unwrap();
            model.insert(key, Vec::new());
        }
        if step % 25 == 24 {
            let check = mount(&mut d);
            for volume in [&v, &check] {
                assert_eq!(volume.info(0).unwrap().size as usize, model.len() + 2);
                for (name, bytes) in &model {
                    assert_eq!(&read(&mut d, volume, name), bytes);
                }
            }
        }
    }
}

#[test]
fn fsinfo_copies_follow_allocations() {
    let mut d = image();
    d.block(8)[48] = 1;
    d.block(8)[50] = 6;
    for at in [9, 15] {
        let b = d.block(at);
        for (off, n) in [(0, 0x4161_5252), (484, 0x6141_7272), (488, 68865), (508, 0xaa55_0000)] {
            put32(b, off, n);
        }
    }
    let mut v = mount(&mut d);
    v.write(&mut d, 2, 512, b"x").unwrap();
    for at in [9, 15] { assert_eq!(dword(d.block(at), 488), 68863); }
    v.delete(&mut d, 2).unwrap();
    for at in [9, 15] { assert_eq!(dword(d.block(at), 488), 68865); }
}

#[test]
fn every_commit_failure_restores_or_disables_the_volume() {
    let mut base = image();
    let mut v = mount(&mut base);
    // Overwrite needs no allocations. Only revalidating the staged mount reads the BPB.
    base.fault = Some(PART.start);
    assert_eq!(v.write(&mut base, 1, 0, b"bad"), Err(Io));
    assert_eq!(base.writes, 0);
    base.fault = None;
    base.block(DATA+2);
    base.block(DATA+3);
    let mut success = base.clone();
    mount(&mut success).write(&mut success, 2, 0, &[7; 800]).unwrap();
    assert_eq!(success.writes, 5);
    for n in 1..=success.writes {
        let mut d = base.clone();
        let mut v = mount(&mut d);
        d.fail_write = Some(n);
        assert_eq!(v.write(&mut d, 2, 0, &[7; 800]), Err(Io));
        assert_eq!(d.blocks, base.blocks);
        assert_eq!(v.info(2).unwrap().size, 0);
        assert_eq!(v.write(&mut d, 2, 0, b"retry"), Ok(()));
    }
    let mut v = mount(&mut base);
    base.fail_write = Some(0);
    assert_eq!(v.delete(&mut base, 1), Err(Io));
    assert_eq!(v.info(1), None);
    assert!(v.read(&mut base, 1, 0, &mut [0; 1]).is_err());
    assert!(v.create(&mut base, 0, "x").is_err());
}
