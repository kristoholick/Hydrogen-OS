//! Checks files for programs (Phase 5.3), using `file-test` (see its source).

use super::elf::file;
use crate::mm::{heap, pmm};
use crate::proc::{self, ExitStatus};
use crate::{fs, kprintln, sched};
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

fn run_test(mode: u64) -> proc::Pid {
    proc::spawn_elf("file-test", file("file-test"), mode).expect("cannot start file-test")
}

/// Contents of a file the programs made (`None` if it isn't there).
fn contents(path: &str) -> Option<Vec<u8>> {
    fs::with(|f| {
        let id = f.lookup(path).ok()?;
        let mut data = alloc::vec![0; f.info(id).ok()?.size as usize];
        f.read(id, 0, &mut data).ok()?;
        Some(data)
    })
}

/// Remove everything the programs left in /tmp (they can't remove files yet).
fn clear_tmp() -> usize {
    let names: Vec<String> = fs::walk("/tmp").into_iter().map(|(path, _, _)| path).collect();
    for path in names.iter().rev() {
        fs::with(|f| f.remove(path)).expect("remove from /tmp");
    }
    names.len()
}

pub fn run() {
    let snapshot = || {
        let h = heap::stats();
        (pmm::stats().free_frames, h.live, h.bytes_in_use, sched::thread_count(), fs::with(|f| f.usage()))
    };
    clear_tmp();
    let mut before = None;
    // Twice: lists the kernel keeps for reuse reach their full size in the first round.
    for round in 0..2 {
        if round == 1 {
            before = Some(snapshot());
        }
        let pid = run_test(0);
        assert_eq!(proc::wait(pid, 30_000), ExitStatus::Exited(0), "file-test found a problem");
        let left = contents(&alloc::format!("/tmp/file-test-{pid}"));
        assert_eq!(left.as_deref(), Some(&b"file-test was here\n"[..]), "the file file-test wrote is wrong");
        let boot_hello = fs::archive_file("/boot/hello.txt").expect("/boot/hello.txt changed or is gone");
        assert!(boot_hello.starts_with(b"Hello from Hydrogen"), "/boot/hello.txt changed");
        if round == 0 {
            kprintln!("[hydrogen] selftest files: ok (a program read, listed and wrote files; bad paths, flags, handles and buffers refused)");
        }

        // A program holds three files open while another tries every handle number.
        let holder = run_test(2);
        let made = alloc::format!("/tmp/holder-{holder}");
        let start = crate::time::uptime_ms();
        while contents(&made).is_none() {
            assert!(crate::time::uptime_ms() - start < 20_000, "the holder never opened its files");
            sched::sleep_ms(5);
        }
        let intruder = run_test(1);
        assert_eq!(proc::wait(intruder, 30_000), ExitStatus::Exited(0), "a handle worked in another program");
        assert_eq!(proc::wait(holder, 30_000), ExitStatus::Exited(0), "the holder's files stopped working");
        assert_eq!(contents(&made).as_deref(), Some(&b"held on"[..]), "the holder's file is wrong");
        if round == 0 {
            kprintln!("[hydrogen] selftest files: ok (no handle works in another program; the owner's kept working)");
        }

        // A file is removed while a program has it open, and another takes its slot.
        let stale = run_test(3);
        let start = crate::time::uptime_ms();
        while contents("/tmp/stale").as_deref() != Some(&[0u8; 5][..]) {
            assert!(crate::time::uptime_ms() - start < 20_000, "the stale test never wrote its file");
            sched::sleep_ms(5);
        }
        let reused = fs::with(|f| {
            let old = f.lookup("/tmp/stale").expect("stale");
            f.remove("/tmp/stale").expect("remove");
            let new = f.create_file("/tmp/fresh", Cow::Owned(b"new contents".to_vec())).expect("fresh");
            f.create_file("/tmp/go", Cow::Owned(Vec::new())).expect("go");
            old == new
        });
        assert!(reused, "the test needs the removed file's slot to be reused");
        assert_eq!(proc::wait(stale, 30_000), ExitStatus::Exited(0), "a handle to a removed file still worked");
        assert_eq!(contents("/tmp/fresh").as_deref(), Some(&b"new contents"[..]), "the new file was changed through an old handle");
        if round == 0 {
            kprintln!("[hydrogen] selftest files: ok (a handle to a removed file stops working, even when its slot is reused)");
        }
        clear_tmp();
        // Big files cut to nothing must give their memory back, not only their size.
        let free = pmm::stats().free_frames;
        assert_eq!(proc::wait(run_test(4), 30_000), ExitStatus::Exited(0), "file-test found a problem");
        let kept = free.saturating_sub(pmm::stats().free_frames) * 4;
        assert!(kept < 1024, "8 empty files still hold {kept} KiB");
        if round == 0 {
            kprintln!("[hydrogen] selftest files: ok (files cut to nothing give their memory back)");
        }
        clear_tmp();
    }
    assert_eq!(snapshot(), before.unwrap(), "leak: (free frames, heap blocks, heap bytes, threads, fs usage) changed");
    kprintln!("[hydrogen] selftest files: ok (programs ended with files open; nothing leaked over a second round)");
}
