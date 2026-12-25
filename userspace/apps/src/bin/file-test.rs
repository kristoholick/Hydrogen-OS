//! Checks files for programs (Phase 5.3).
//!
//! Argument 0: everything that must work and everything that must be refused; leaves
//! `/tmp/file-test-<pid>` with a known line, and ends with files still open. Exit code 0 = all
//! fine, otherwise the failed check.
//! 1: "intruder": no handle number works here, though another program has files open.
//! 2: "holder": opens three files, waits for the intruder, then checks they still work.
//! 3: "stale": keeps `/tmp/stale` open while the kernel removes it and puts another file in its
//! place; the handle must not reach the new file.
//! 4: "cut": writes big files and cuts them to nothing again; the kernel checks the memory came back.
//! 5: "low memory": waits for `/tmp/go`, when other programs hold all the memory; then writes until
//! refused.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use libhydrogen::fs::{self, CHUNK, CREATE, File, Kind, MAX_OPEN, READ, TRUNCATE, WRITE};
use libhydrogen::{arg, getpid, println, sleep_ms, sys};

libhydrogen::entry!(main);

/// The same file as `/boot/hello.txt`, built into this program to compare.
const HELLO: &[u8] = include_bytes!("../../../../boot/files/hello.txt");
/// What mode 0 leaves in its file in `/tmp`, for the kernel to check.
pub const LEFT_BEHIND: &[u8] = b"file-test was here\n";
const INTRUDER_DONE: &str = "/tmp/intruder-done";

/// Raw open, to pass paths that are not `&str` and odd addresses.
fn open_raw(ptr: u64, len: u64, flags: u64) -> i64 {
    // SAFETY: `open` only reads.
    unsafe { sys::call4(sys::OPEN, ptr, len, flags, 0) }
}

fn open_err(path: &str, flags: u64) -> i64 {
    File::open(path, flags).err().unwrap_or(0)
}

/// Raw calls on any handle, writing only into `scratch`.
fn read_raw(handle: u64, buf: u64, len: u64) -> i64 {
    // SAFETY: callers pass a buffer of theirs that no Rust value uses, or a bad address.
    unsafe { sys::call4(sys::READ, handle, buf, len, 0) }
}

fn on_handle(call: u64, handle: u64, scratch: &mut [u8; 512]) -> i64 {
    let p = scratch.as_mut_ptr() as u64;
    // SAFETY: anything written goes into `scratch` (at most its length).
    unsafe {
        match call {
            sys::READ => sys::call4(sys::READ, handle, p, 512, 0),
            sys::WRITE => sys::call4(sys::WRITE, handle, p, 5, 0),
            sys::LIST => sys::call4(sys::LIST, handle, 0, p, 512),
            sys::INFO => sys::call4(sys::INFO, handle, p, 0, 0),
            other => sys::call4(other, handle, 0, 0, 0), // SEEK, CLOSE
        }
    }
}

const HANDLE_CALLS: [u64; 6] = [sys::READ, sys::WRITE, sys::LIST, sys::INFO, sys::SEEK, sys::CLOSE];

fn main() -> i32 {
    let r = match arg() {
        0 if libhydrogen::args().nth(1) == Some("fat") => disk_files(),
        0 if libhydrogen::args().nth(1) == Some("save") => scratch(true),
        0 if libhydrogen::args().nth(1) == Some("verify") => scratch(false),
        0 if libhydrogen::args().nth(1).is_some() => Err(String::from("usage: file-test [fat | save | verify]")),
        0 => everything(),
        1 => intruder(),
        2 => holder(),
        3 => stale(),
        4 => cut(),
        5 => low_memory(),
        _ => Err(String::from("unknown mode")),
    };
    match r {
        Ok(()) => {
            if libhydrogen::started_by_program() {
                libhydrogen::screenln!("file-test: all checks passed");
            }
            0
        }
        Err(why) => {
            libhydrogen::tell!("file-test FAILED: {}", why);
            1
        }
    }
}

macro_rules! check {
    ($cond:expr, $($what:tt)*) => {
        if !$cond {
            return Err(format!("line {}: {}", line!(), format_args!($($what)*)));
        }
    };
}

/// Copied to a FAT image by tools/make-fat.py and run there by the shell.
fn disk_files() -> Result<(), String> {
    let program = libhydrogen::args().next().unwrap_or("");
    let root = program.strip_suffix("/probe").ok_or_else(|| format!("unexpected path {program}"))?;
    let dir = fs::list(root).map_err(|e| format!("list: {e}"))?;
    let names: Vec<_> = dir.iter().map(|e| e.name.as_str()).collect();
    check!(names == ["data.bin", "docs", "probe"], "disk listing: {names:?}");
    check!(dir[0].size == 70_003 && dir[1].kind == Kind::Dir && dir[1].size == 1, "disk sizes");
    let roots = fs::list("/").map_err(|e| format!("root: {e}"))?;
    check!(roots.iter().any(|e| e.name == &root[1..] && e.size == 3 && e.kind == Kind::Dir), "mount missing");
    let path = format!("{root}/DATA.BIN");
    let mut f = File::open(&path, READ).map_err(|e| format!("open: {e}"))?;
    let bytes = f.read_to_end().map_err(|e| format!("read: {e}"))?;
    check!(bytes.len() == 70_003 && bytes.iter().enumerate().all(|(i, &v)| v == (i * 17 + i / 509) as u8),
        "different data on disk");
    let mut sample = [0; 83];
    for at in [0usize, 501, 4091, 65_532, 69_999, 70_003] {
        let n = sample.len().min(bytes.len() - at);
        check!(f.seek(at as u64).is_ok() && f.read(&mut sample) == Ok(n)
            && sample[..n] == bytes[at..at+n], "seek at {at}");
    }
    check!(f.seek(u64::MAX).is_ok() && f.read(&mut sample) == Ok(0), "past EOF");
    check!(f.write(b"no") == Err(sys::NOT_ALLOWED), "write on read-only handle");
    for flags in [WRITE, WRITE | TRUNCATE, WRITE | READ] {
        check!(open_err(&path, flags) == sys::NOT_ALLOWED, "opened writable");
    }
    check!(fs::write(&format!("{root}/new"), b"x") == Err(sys::NOT_ALLOWED), "created on disk");
    check!(fs::info(&format!("{path}/x")) == Err(sys::NOT_A_DIR), "file treated as folder");
    libhydrogen::screenln!("FAT32 probe passed on {} (70003 bytes, seek, EOF, read-only)", root);
    Ok(())
}

fn scratch(save: bool) -> Result<(), String> {
    let old = "/disk0/docs/work.bin";
    let new = "/disk0/docs/Saved payload.bin";
    let gone = "/disk0/docs/Long file name.txt";
    let mut expected: Vec<_> = (0..70_003usize).map(|i| (i * 13 + i / 257) as u8).collect();
    for disk in 1..=3 {
        let path = format!("/disk{disk}/docs/Long file name.txt");
        check!(fs::read(&path).is_ok() && fs::write(&path, b"no") == Err(sys::NOT_ALLOWED), "guard {disk}");
    }
    if save {
        check!(fs::write(old, &expected).is_ok(), "multi-call write");
        let mut f = File::open(old, READ | WRITE).map_err(|e| format!("reopen: {e}"))?;
        check!(fs::rename(old, gone) == Err(sys::NOT_ALLOWED), "replace");
        check!(fs::rename(old, "/disk1/work.bin") == Err(sys::NOT_ALLOWED), "cross mount");
        check!(fs::delete("/boot/hello.txt") == Err(sys::NOT_ALLOWED), "boot");
        check!(fs::rename(old, new).is_ok(), "rename");
        check!(f.seek(510).is_ok() && f.write(b"patch") == Ok(5), "overwrite via original handle");
        check!(f.seek(71_000).is_ok() && f.write(b"end") == Ok(3), "extend");
        check!(f.seek(u64::MAX).is_ok() && f.write(b"x") == Err(sys::NO_SPACE), "overflow");
        let mut stale = File::open(gone, READ | WRITE).map_err(|e| format!("existing: {e}"))?;
        check!(fs::delete(gone).is_ok(), "delete");
        check!(fs::write("/disk0/docs/note.txt", b"longer contents").is_ok(), "reuse");
        check!(stale.write(b"x") == Err(sys::BAD_HANDLE) && stale.info() == Err(sys::BAD_HANDLE), "stale");
        check!(fs::write("/disk0/docs/note.txt", b"saved\n").is_ok(), "truncate");
    } else {
        check!(fs::write(new, b"no") == Err(sys::NOT_ALLOWED), "normal build writable");
    }
    expected[510..515].copy_from_slice(b"patch");
    expected.resize(71_000, 0);
    expected.extend_from_slice(b"end");
    check!(fs::read(new).as_ref() == Ok(&expected), "payload");
    check!(fs::read("/disk0/docs/NOTE.TXT").as_deref() == Ok(&b"saved\n"[..]), "note");
    check!(fs::info(gone) == Err(sys::NOT_FOUND) && fs::info(old) == Err(sys::NOT_FOUND), "old name");
    check!(fs::list("/disk0/docs").is_ok_and(|v| v.len() == 2), "contents");
    libhydrogen::screenln!("FAT32 scratch {} passed", if save { "save" } else { "reboot" });
    Ok(())
}

fn everything() -> Result<(), String> {
    reading()?;
    println!("file-test: read /boot/hello.txt ({} bytes) and listed /boot, /boot/apps and /", HELLO.len());
    refusals()?;
    println!("file-test: bad paths, flags, handles and buffers refused; /boot can't be changed");
    writing()?;
    println!("file-test: wrote, read back, grew and cut a file in /tmp");
    table_limit()?;
    println!("file-test: {} open files at most; closed handles are reused", MAX_OPEN);
    // Leave a known line, and end with files open: the kernel must close them.
    let path = format!("/tmp/file-test-{}", getpid());
    fs::write(&path, LEFT_BEHIND).map_err(|e| format!("leaving {path}: {e}"))?;
    for p in ["/boot/hello.txt", "/boot", &path] {
        core::mem::forget(File::open(p, READ).map_err(|e| format!("{p}: {e}"))?);
    }
    println!("file-test: all checks passed; ending with 3 files open");
    Ok(())
}

fn reading() -> Result<(), String> {
    check!(fs::read("/boot/hello.txt").as_deref() == Ok(HELLO), "whole /boot/hello.txt differs");
    // In small pieces, then nothing more at the end.
    let mut f = File::open("/boot/hello.txt", READ).map_err(|e| format!("open: {e}"))?;
    let (mut got, mut piece) = (Vec::new(), [0u8; 7]);
    loop {
        match f.read(&mut piece) {
            Ok(0) => break,
            Ok(n) => got.extend_from_slice(&piece[..n]),
            Err(e) => return Err(format!("read: {e}")),
        }
    }
    check!(got == HELLO, "read in pieces differs");
    check!(f.read(&mut piece) == Ok(0), "read past the end");
    check!(f.seek(6).is_ok() && f.read(&mut piece) == Ok(7) && piece == HELLO[6..13], "seek then read");
    check!(f.seek(1 << 40).is_ok() && f.read(&mut piece) == Ok(0), "read far past the end");
    check!(f.info() == Ok(fs::Info { kind: Kind::File, size: HELLO.len() as u64 }), "info: {:?}", f.info());
    check!(fs::info("/boot/apps").map(|i| i.kind) == Ok(Kind::Dir), "info of a folder");

    let boot = fs::list("/boot").map_err(|e| format!("list /boot: {e}"))?;
    let names: Vec<_> = boot.iter().map(|e| (e.name.as_str(), e.kind)).collect();
    let mut expected = Vec::from([("about", Kind::Dir), ("apps", Kind::Dir), ("hello.txt", Kind::File)]);
    if fs::info("/boot/ui/desktop").is_ok_and(|f| f.kind == Kind::File && f.size > 1000) {
        expected.push(("ui", Kind::Dir));
    }
    check!(names == expected, "/boot: {names:?}");
    check!(boot[2].size == HELLO.len() as u64 && boot[0].size == 1, "sizes in /boot");
    let apps = fs::list("/boot/apps").map_err(|e| format!("list /boot/apps: {e}"))?;
    check!(apps.iter().all(|e| e.kind == Kind::File && e.size > 1000), "/boot/apps holds programs only");
    for want in ["file-test", "hello-a", "memory-test"] {
        check!(apps.iter().any(|e| e.name == want), "{want} not in /boot/apps");
    }
    check!(apps.windows(2).all(|w| w[0].name < w[1].name), "/boot/apps not in name order");
    let root: Vec<_> = fs::list("/").map_err(|e| format!("list /: {e}"))?.into_iter().map(|e| e.name).collect();
    check!(root.first().is_some_and(|s| s == "boot") && root.last().is_some_and(|s| s == "tmp")
        && root[1..root.len()-1].iter().enumerate().all(|(i, s)| *s == format!("disk{i}")), "/: {root:?}");
    Ok(())
}

fn refusals() -> Result<(), String> {
    for (path, want) in [
        ("boot/hello.txt", sys::BAD_PATH),
        ("", sys::BAD_PATH),
        ("/boot/../boot/hello.txt", sys::BAD_PATH),
        ("/boot/./hello.txt", sys::BAD_PATH),
        ("/boot//hello.txt", sys::BAD_PATH),
        ("/boot/hello.txt/", sys::BAD_PATH),
        ("/boot/hel\nlo.txt", sys::BAD_PATH),
        ("/boot/hel\0lo.txt", sys::BAD_PATH),
        ("/nope", sys::NOT_FOUND),
        ("/boot/HELLO.TXT", sys::NOT_FOUND),
        ("/boot/hello.txt/more", sys::NOT_A_DIR),
    ] {
        check!(open_err(path, READ) == want, "open {path:?}: {} instead of {want}", open_err(path, READ));
    }
    let not_utf8 = [b'/', 0xff, 0xfe];
    check!(open_raw(not_utf8.as_ptr() as u64, 3, READ) == sys::BAD_PATH, "a path that is not UTF-8");
    let long = "/a".repeat(2100);
    check!(open_err(&long, READ) == sys::TOO_LONG, "a 4200-byte path");
    check!(open_raw(long.as_ptr() as u64, u64::MAX, READ) == sys::TOO_LONG, "a path of length u64::MAX");
    for bad in [0, 8, 0xffff_ffff_8000_0000, u64::MAX - 3] {
        check!(open_raw(bad, 10, READ) == sys::BAD_ADDRESS, "path at {bad:#x}");
    }
    for flags in [0, 16, CREATE, TRUNCATE, READ | CREATE, u64::MAX] {
        check!(open_err("/tmp/x", flags) == sys::BAD_FLAGS, "flags {flags:#x}");
    }
    // Nothing outside /tmp can be changed, and nothing is made there.
    for (path, flags) in [
        ("/boot/hello.txt", WRITE),
        ("/boot/hello.txt", READ | WRITE | TRUNCATE),
        ("/boot/apps/file-test", WRITE),
        ("/boot/new", WRITE | CREATE),
        ("/new", WRITE | CREATE),
        ("/tmp", WRITE),
        ("/boot", WRITE),
    ] {
        check!(open_err(path, flags) == sys::NOT_ALLOWED, "open {path} with {flags:#x}: {}", open_err(path, flags));
    }
    check!(fs::read("/boot/hello.txt").as_deref() == Ok(HELLO), "/boot/hello.txt changed");
    check!(open_err("/boot/new", READ) == sys::NOT_FOUND && open_err("/new", READ) == sys::NOT_FOUND, "a file was made");

    // What a handle was opened for, and what it is.
    let mut file = File::open("/boot/hello.txt", READ).map_err(|e| format!("{e}"))?;
    let dir = File::open("/boot", READ).map_err(|e| format!("{e}"))?;
    let mut scratch = [0u8; 512];
    check!(file.write(b"x") == Err(sys::NOT_ALLOWED), "write on a read-only handle");
    check!(on_handle(sys::LIST, file.handle(), &mut scratch) == sys::NOT_A_DIR, "list a file");
    check!(on_handle(sys::READ, dir.handle(), &mut scratch) == sys::IS_A_DIR, "read a folder");
    check!(on_handle(sys::WRITE, dir.handle(), &mut scratch) == sys::IS_A_DIR, "write a folder");
    check!(on_handle(sys::SEEK, dir.handle(), &mut scratch) == sys::IS_A_DIR, "seek in a folder");

    // Buffers that are not ours (or not writable) are refused, and nothing moves.
    let code = main as fn() -> i32 as usize as u64;
    for bad in [0, 0x1000, code, 0xffff_ffff_8000_0000, 0xffff_8000_0000_0000, u64::MAX - 3] {
        check!(read_raw(file.handle(), bad, 16) == sys::BAD_ADDRESS, "read into {bad:#x}");
        // SAFETY: only bad addresses: nothing is written.
        check!(unsafe { sys::call4(sys::INFO, file.handle(), bad, 0, 0) } == sys::BAD_ADDRESS, "info into {bad:#x}");
        // SAFETY: as above.
        check!(unsafe { sys::call4(sys::LIST, dir.handle(), 0, bad, 512) } == sys::BAD_ADDRESS, "list into {bad:#x}");
    }
    let mut first = [0u8; 5];
    check!(file.read(&mut first) == Ok(5) && first == HELLO[..5], "a refused read moved the position");
    // A length far beyond the buffer: the kernel moves only what the file has (96 bytes here).
    check!(read_raw(file.handle(), scratch.as_mut_ptr() as u64, u64::MAX) == HELLO.len() as i64 - 5, "read with length u64::MAX");
    check!(scratch[..HELLO.len() - 5] == HELLO[5..], "read with length u64::MAX: contents");
    check!(on_handle(sys::LIST, dir.handle(), &mut scratch) == 16 + 5, "list: \"about\" is 21 bytes");
    // SAFETY: at most 20 bytes into `scratch`.
    check!(unsafe { sys::call4(sys::LIST, dir.handle(), 0, scratch.as_mut_ptr() as u64, 20) } == sys::TOO_LONG, "list into 20 bytes");
    let end = dir.info().map_err(|e| format!("info /boot: {e}"))?.size;
    // SAFETY: the 512-byte output buffer is held exclusively here.
    check!(unsafe { sys::call4(sys::LIST, dir.handle(), end, scratch.as_mut_ptr() as u64, 512) } == 0, "list past the end");
    let mut w = File::open("/tmp/refusals", WRITE | CREATE).map_err(|e| format!("{e}"))?;
    check!(w.read(&mut first) == Err(sys::NOT_ALLOWED), "read on a write-only handle");
    // SAFETY: `write` only reads; these addresses are not ours.
    check!(unsafe { sys::call4(sys::WRITE, w.handle(), 0xffff_ffff_8000_0000, 8, 0) } == sys::BAD_ADDRESS, "write from the kernel");
    check!(w.info().map(|i| i.size) == Ok(0), "a refused write changed the file");
    drop(w);

    // Handles that are closed or were never given out.
    let h = file.handle();
    drop(file);
    for call in HANDLE_CALLS {
        check!(on_handle(call, h, &mut scratch) == sys::BAD_HANDLE, "call {call} on a closed handle");
    }
    for h in [dir.handle() + 1, MAX_OPEN as u64, 1000, 1 << 40, u64::MAX] {
        for call in HANDLE_CALLS {
            check!(on_handle(call, h, &mut scratch) == sys::BAD_HANDLE, "call {call} on handle {h}");
        }
    }
    check!(dir.close() == Ok(()), "close");
    Ok(())
}

fn writing() -> Result<(), String> {
    let path = format!("/tmp/writing-{}", getpid());
    let mut f = File::open(&path, READ | WRITE | CREATE).map_err(|e| format!("create: {e}"))?;
    check!(f.write(b"hello, files") == Ok(12), "write");
    let mut back = [0u8; 32];
    check!(f.seek(0).is_ok() && f.read(&mut back) == Ok(12) && back[..12] == *b"hello, files", "read back");
    check!(f.seek(100).is_ok() && f.write(b"x") == Ok(1), "write past the end");
    check!(f.info().map(|i| i.size) == Ok(101), "size after the gap");
    check!(f.seek(12).is_ok() && f.read(&mut back) == Ok(32) && back.iter().all(|&b| b == 0), "the gap is zeros");
    check!(f.seek(7).is_ok() && f.write(b"FILES").is_ok(), "overwrite");
    check!(f.seek(0).is_ok() && f.read(&mut back[..12]) == Ok(12) && back[..12] == *b"hello, FILES", "overwritten");
    drop(f);
    check!(fs::info(&path).map(|i| i.size) == Ok(101), "size after closing");
    check!(fs::read(&path).map(|d| d.len()) == Ok(101), "read after closing");
    // Opening without CREATE doesn't make; TRUNCATE cuts.
    check!(open_err("/tmp/missing", READ | WRITE) == sys::NOT_FOUND, "opened a missing file");
    check!(open_err("/tmp/missing", READ) == sys::NOT_FOUND, "a file was made");
    check!(open_err("/tmp/no-folder/x", WRITE | CREATE) == sys::NOT_FOUND, "made a file in a missing folder");
    check!(open_err(&format!("{path}/x"), WRITE | CREATE) == sys::NOT_A_DIR, "made a file inside a file");
    let f = File::open(&path, WRITE | TRUNCATE).map_err(|e| format!("truncate: {e}"))?;
    check!(f.info().map(|i| i.size) == Ok(0), "truncate");
    drop(f);

    // Big writes and reads go CHUNK bytes per call.
    let big: Vec<u8> = (0..200_000u32).map(|i| (i * 7 + i / 251) as u8).collect();
    let mut f = File::open(&path, READ | WRITE | TRUNCATE).map_err(|e| format!("{e}"))?;
    check!(f.write(&big) == Ok(CHUNK), "one big write takes {CHUNK} bytes");
    check!(f.write_all(&big[CHUNK..]).is_ok(), "write the rest");
    let mut buf = alloc::vec![0u8; big.len()];
    check!(f.seek(0).is_ok() && f.read(&mut buf) == Ok(CHUNK), "one big read gives {CHUNK} bytes");
    check!(f.seek(0).is_ok() && f.read_to_end().as_deref() == Ok(&big[..]), "200,000 bytes read back");
    check!(f.seek(1 << 40).is_ok() && f.write(b"x") == Err(sys::NO_SPACE), "a write at 1 TiB");
    check!(f.info().map(|i| i.size) == Ok(big.len() as u64), "a refused write changed the size");
    drop(f);
    check!(fs::write(&path, b"short").is_ok() && fs::read(&path).as_deref() == Ok(&b"short"[..]), "replace");
    let tmp: Vec<_> = fs::list("/tmp").map_err(|e| format!("{e}"))?.into_iter().map(|e| e.name).collect();
    check!(tmp.iter().any(|n| *n == path[5..]), "{path} not listed in /tmp: {tmp:?}");
    Ok(())
}

fn table_limit() -> Result<(), String> {
    let mut open = Vec::new();
    for i in 0..MAX_OPEN {
        let f = File::open("/boot/hello.txt", READ).map_err(|e| format!("open number {i}: {e}"))?;
        check!(f.handle() == i as u64, "handle {} instead of {i}", f.handle());
        open.push(f);
    }
    check!(open_err("/boot/hello.txt", READ) == sys::TOO_MANY_OPEN, "open number {}", MAX_OPEN + 1);
    check!(open_err("/tmp/never", WRITE | CREATE) == sys::TOO_MANY_OPEN, "create with a full table");
    check!(open_err("/tmp/never", READ) == sys::TOO_MANY_OPEN, "still full");
    drop(open.remove(10));
    let again = File::open("/boot/hello.txt", READ).map_err(|e| format!("reopen: {e}"))?;
    check!(again.handle() == 10, "the free handle 10 was not reused ({})", again.handle());
    drop(again);
    drop(open);
    check!(open_err("/tmp/never", READ) == sys::NOT_FOUND, "a refused create made a file");
    let f = File::open("/boot", READ).map_err(|e| format!("{e}"))?;
    check!(f.handle() == 0, "after closing all, the first handle is {}", f.handle());
    Ok(())
}

/// No handle number works in a program that has opened nothing, while the holder has three open.
fn intruder() -> Result<(), String> {
    let mut scratch = [0u8; 512];
    for h in (0..MAX_OPEN as u64 + 8).chain([1000, 1 << 40, u64::MAX]) {
        for call in HANDLE_CALLS {
            check!(on_handle(call, h, &mut scratch) == sys::BAD_HANDLE, "call {call} on handle {h} worked here");
        }
    }
    println!("file-test: none of another program's handles work here");
    fs::write(INTRUDER_DONE, b"").map_err(|e| format!("{e}"))?;
    Ok(())
}

fn holder() -> Result<(), String> {
    let mut hello = File::open("/boot/hello.txt", READ).map_err(|e| format!("{e}"))?;
    let boot = File::open("/boot", READ).map_err(|e| format!("{e}"))?;
    let path = format!("/tmp/holder-{}", getpid());
    let mut mine = File::open(&path, READ | WRITE | CREATE).map_err(|e| format!("{e}"))?;
    check!((hello.handle(), boot.handle(), mine.handle()) == (0, 1, 2), "handles 0, 1, 2");
    check!(mine.write(b"held") == Ok(4), "write");
    println!("file-test: holding 3 handles");
    let mut waited = 0;
    while File::open(INTRUDER_DONE, READ).is_err() {
        check!(waited < 20_000, "the intruder did not finish");
        sleep_ms(10);
        waited += 10;
    }
    check!(hello.read_to_end().as_deref() == Ok(HELLO), "handle 0 after the intruder");
    check!(boot.entry(0).map(|e| e.map(|e| e.name)) == Ok(Some(String::from("about"))), "handle 1 after the intruder");
    check!(mine.write(b" on").is_ok() && mine.seek(0).is_ok(), "handle 2 after the intruder");
    check!(mine.read_to_end().as_deref() == Ok(&b"held on"[..]), "handle 2 contents");
    println!("file-test: all 3 handles still work after the intruder");
    Ok(())
}

fn cut() -> Result<(), String> {
    let block = alloc::vec![7u8; CHUNK];
    for i in 0..8 {
        let path = format!("/tmp/cut-{i}");
        let mut f = File::open(&path, WRITE | CREATE).map_err(|e| format!("create: {e}"))?;
        for _ in 0..64 {
            check!(f.write_all(&block).is_ok(), "write {path}");
        }
        drop(File::open(&path, WRITE | TRUNCATE).map_err(|e| format!("cut: {e}"))?);
        check!(fs::info(&path).map(|i| i.size) == Ok(0), "{path} is not empty");
    }
    Ok(())
}

fn low_memory() -> Result<(), String> {
    let block = alloc::vec![7u8; CHUNK];
    let mut f = File::open("/tmp/low", WRITE | CREATE).map_err(|e| format!("create: {e}"))?;
    let mut waited = 0;
    while fs::info("/tmp/go").is_err() {
        check!(waited < 30_000, "the kernel never said go");
        sleep_ms(10);
        waited += 10;
    }
    let mut total = 0;
    loop {
        match f.write(&block) {
            Ok(n) => total += n,
            Err(sys::NO_SPACE) => break,
            Err(e) => return Err(format!("write: {e}")),
        }
    }
    println!("file-test: low on memory, /tmp took {} KiB more and then said it is full", total / 1024);
    Ok(())
}

fn stale() -> Result<(), String> {
    let f = File::open("/tmp/stale", READ | WRITE | CREATE).map_err(|e| format!("{e}"))?;
    let mut scratch = [0u8; 512];
    check!(on_handle(sys::WRITE, f.handle(), &mut scratch) == 5, "write");
    check!(on_handle(sys::SEEK, f.handle(), &mut scratch) == 0, "seek");
    println!("file-test: holding /tmp/stale open");
    let mut waited = 0;
    while File::open("/tmp/go", READ).is_err() {
        check!(waited < 20_000, "the kernel never said go");
        sleep_ms(10);
        waited += 10;
    }
    for call in [sys::READ, sys::WRITE, sys::INFO, sys::SEEK] {
        check!(on_handle(call, f.handle(), &mut scratch) == sys::BAD_HANDLE, "call {call} reached whatever is in the removed file's place");
    }
    check!(f.close() == Ok(()), "a stale handle can still be closed");
    println!("file-test: a handle to a removed file works no more, though another file took its place");
    Ok(())
}
