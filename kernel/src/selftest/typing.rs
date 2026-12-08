//! Checks typing and screen text for programs (Phase 5.4), using `typing` (see its source). The
//! keys are put into the keyboard queue as if typed; `make test-console` types on a real (QEMU)
//! USB keyboard instead.

use super::elf::file;
use crate::drivers::{console, keyboard};
use crate::mm::{heap, pmm};
use crate::proc::{self, ExitStatus, Pid};
use crate::{kprintln, sched, time, tty};
use alloc::vec::Vec;
use hydrogen_usb::keyboard::Key;

fn run_test(mode: u64) -> Pid {
    proc::spawn_elf("typing", file("typing"), mode).expect("cannot start typing")
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let start = time::uptime_ms();
    while !f() {
        assert!(time::uptime_ms() - start < 20_000, "{what}: not within 20 s");
        sched::sleep_ms(5);
    }
}

/// Type `keys` for program `pid`, once it is waiting for a line, and wait until they are read.
fn type_line(pid: Pid, keys: &[Key]) {
    wait_until("the program never asked for a line", || {
        assert!(sched::is_alive(pid), "typing ended before reading all its lines");
        tty::reader() == pid
    });
    for chunk in keys.chunks(100) {
        for &k in chunk {
            keyboard::inject(k);
        }
        wait_until("typed keys were not read", || keyboard::waiting() == 0);
    }
}

fn chars(s: &str) -> impl Iterator<Item = Key> + '_ {
    s.chars().map(Key::Char)
}

/// The keys for `typing`'s script, line by line.
fn script() -> Vec<Vec<Key>> {
    let enter = |mut v: Vec<Key>| {
        v.push(Key::Enter);
        v
    };
    alloc::vec![
        enter(chars("abc").chain([Key::Backspace]).chain(chars("d")).collect()),
        enter(Vec::new()),
        enter([Key::Backspace, Key::Backspace, Key::Char('x')].into()),
        enter(core::iter::repeat_n(Key::Char('y'), 300).collect()),
        enter(chars("abcdefghij").collect()),
        enter([Key::Tab, Key::Left, Key::Up, Key::Escape, Key::Other(0x65), Key::Char('z')].into()),
    ]
}

pub fn run() {
    let snapshot = || {
        let h = heap::stats();
        (pmm::stats().free_frames, h.live, h.bytes_in_use, sched::thread_count())
    };
    assert_eq!(keyboard::waiting(), 0, "keys were waiting before the test");
    let mut before = None;
    for round in 0..2 {
        if round == 1 {
            before = Some(snapshot()); // the key queue and the console have their full size now
        }
        let pid = run_test(1);
        for keys in script() {
            type_line(pid, &keys);
        }
        assert_eq!(proc::wait(pid, 20_000), ExitStatus::Exited(0), "typing got the wrong lines");
        let rows = console::screen_rows();
        for want in ["typing: screen text works", "abd", "abcdefgh", "z"] {
            assert!(rows.iter().any(|r| r == want), "the screen does not show {want:?}");
        }
        assert!(!rows.iter().any(|r| r.starts_with("abc") && r != "abcdefgh"), "Backspace left the c on the screen");
        if round == 0 {
            kprintln!("[hydrogen] selftest typing: ok (6 typed lines arrived exactly; Backspace, the length limit and other keys handled; the screen shows them)");
        }

        // One reader at a time.
        let first = run_test(2);
        wait_until("the first reader never asked", || tty::reader() == first);
        assert_eq!(proc::wait(run_test(3), 20_000), ExitStatus::Exited(0), "a second reader was not told busy");
        type_line(first, &chars("done").chain([Key::Enter]).collect::<Vec<_>>());
        assert_eq!(proc::wait(first, 20_000), ExitStatus::Exited(0), "the first reader lost its line");
        assert_eq!(tty::reader(), 0, "nobody reads, yet the keyboard is taken");
        if round == 0 {
            kprintln!("[hydrogen] selftest typing: ok (a second reader hears busy; the first still gets its line)");
        }
    }
    assert_eq!(snapshot(), before.unwrap(), "leak: (free frames, heap blocks, heap bytes, threads) changed");
    kprintln!("[hydrogen] selftest typing: ok (nothing leaked over a second round)");
}

/// After boot: `typing` asks for lines on the screen until somebody types "exit". In test
/// builds the screen is then read back from the pixels, for `make test-console`.
pub fn start_after_boot(check: bool) {
    let pid = match proc::spawn_elf("typing", file("typing"), 0) {
        Ok(pid) => pid,
        Err(e) => return kprintln!("[hydrogen] typing: cannot start ({:?})", e),
    };
    WATCHED.store(pid, core::sync::atomic::Ordering::Relaxed);
    if check {
        sched::spawn("typing-watch", watch);
    }
}

static WATCHED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn watch() {
    let pid = WATCHED.load(core::sync::atomic::Ordering::Relaxed);
    let status = proc::wait(pid, u64::MAX / 4000);
    for row in console::screen_rows().iter().filter(|r| r.contains("you typed:") || r.starts_with("> ") || *r == "bye") {
        kprintln!("[hydrogen] screen shows: {}", row);
    }
    kprintln!("[hydrogen] typing ended: {:?}", status);
}
