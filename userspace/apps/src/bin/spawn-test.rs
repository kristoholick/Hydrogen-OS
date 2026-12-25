//! Checks programs starting programs (Phase 5.5).
//!
//! Started without arguments (by the kernel or from the shell): the parent, which runs every check below and exits 0
//! if all are fine. Started by itself, the second argument says what to do:
//! `exit N`, `check-args …`, `crash`, `nest N`, `orphan`, `sleep-exit MS N`, `hold FILE`,
//! `steal PID`, `arg-number`.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use libhydrogen::process::{Status, pack_args, spawn, spawn_raw, wait};
use libhydrogen::{arg, args, fs, getpid, println, sleep_ms, sys, tell};

libhydrogen::entry!(main);

const ME: &str = "/boot/apps/spawn-test";
/// What `check-args` must receive after its own path and "check-args".
const TRICKY: [&str; 5] = ["one", "two words", "", "ünïcödé ✓", "-x=1"];

fn main() -> i32 {
    let list: Vec<&str> = args().collect();
    if list.len() < 2 {
        return match parent() {
            Ok(()) => {
                if libhydrogen::started_by_program() {
                    libhydrogen::screenln!("spawn-test: all checks passed");
                }
                0
            }
            Err(why) => {
                tell!("spawn-test FAILED: {}", why);
                1
            }
        };
    }
    let num = |i: usize| list.get(i).and_then(|s| s.parse::<i64>().ok()).unwrap_or(-999);
    match list.get(1).copied().unwrap_or("") {
        "exit" => num(2) as i32,
        "check-args" => {
            let rest = &list[2..];
            let long = "x".repeat(200);
            let ok = list[0] == ME && rest.len() == TRICKY.len() + 1 && rest[..5] == TRICKY && rest[5] == long;
            if !ok {
                println!("spawn-test: check-args got {:?}", list);
            }
            if ok { 0 } else { 1 }
        }
        "crash" => {
            // SAFETY: none, on purpose: the kernel must stop this program.
            unsafe { core::ptr::write_volatile(8 as *mut u64, 1) };
            0
        }
        "nest" => match spawn(ME, &["exit", list[2]]).and_then(wait) {
            Ok(Status::Exited(c)) => c + 1,
            _ => -1,
        },
        "orphan" => match spawn(ME, &["sleep-exit", "300", "7"]) {
            Ok(_) => 0, // and never waits
            Err(_) => 1,
        },
        "sleep-exit" => {
            sleep_ms(num(2) as u64);
            num(3) as i32
        }
        "hold" => {
            while fs::info(list.get(2).copied().unwrap_or("/")).is_err() {
                sleep_ms(10);
            }
            3
        }
        "steal" => match wait(num(2) as u64) {
            Err(sys::NO_SUCH_CHILD) => 0,
            other => {
                println!("spawn-test: waiting for another's child gave {:?}", other);
                1
            }
        },
        "arg-number" => arg() as i32,
        other => {
            println!("spawn-test: unknown role {:?}", other);
            100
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

fn run(args: &[&str]) -> Result<Status, i64> {
    spawn(ME, args).and_then(wait)
}

fn parent() -> Result<(), String> {
    // Use the whole process table before the orphan test starts a grandchild.
    limit()?;
    basics()?;
    println!("spawn-test: children got their arguments; exit codes and crashes came back");
    refusals()?;
    println!("spawn-test: missing, broken and wrongly given programs refused");
    from_tmp()?;
    println!("spawn-test: a program copied into /tmp runs; damaged copies are refused");
    waiting()?;
    println!("spawn-test: only the parent can wait, once per child");
    Ok(())
}

fn basics() -> Result<(), String> {
    for code in [0, 42, -1, i32::MAX, i32::MIN] {
        let s = code.to_string();
        check!(run(&["exit", &s]) == Ok(Status::Exited(code)), "exit {code}: {:?}", run(&["exit", &s]));
    }
    let long = "x".repeat(200);
    let mut tricky: Vec<&str> = alloc::vec!["check-args"];
    tricky.extend(TRICKY);
    tricky.push(&long);
    check!(run(&tricky) == Ok(Status::Exited(0)), "arguments did not arrive exactly");
    check!(run(&["crash"]) == Ok(Status::Killed), "a crashing child: {:?}", run(&["crash"]));
    check!(run(&["nest", "5"]) == Ok(Status::Exited(6)), "a grandchild: {:?}", run(&["nest", "5"]));
    check!(run(&["arg-number"]) == Ok(Status::Exited(0)), "the start number of a spawned program");
    check!(run(&["orphan"]) == Ok(Status::Exited(0)), "a child that leaves its own child behind");
    // Several at once, waited for in another order.
    let kids: Vec<u64> = (0..5).map(|i| spawn(ME, &["sleep-exit", &(50 * (5 - i)).to_string(), &i.to_string()])).collect::<Result<_, _>>().map_err(|e| format!("spawn: {e}"))?;
    for (i, &k) in kids.iter().enumerate() {
        check!(wait(k) == Ok(Status::Exited(i as i32)), "child {i} of 5");
    }
    Ok(())
}

fn refusals() -> Result<(), String> {
    let err = |path: &str| spawn(path, &["exit", "1"]).err().unwrap_or(0);
    for (path, want) in [
        ("/boot/apps/nope", sys::NOT_FOUND),
        ("/boot/apps", sys::IS_A_DIR),
        ("/boot/hello.txt", sys::BAD_FILE),
        ("/boot/about/hydrogen.txt", sys::BAD_FILE),
        ("boot/apps/spawn-test", sys::BAD_PATH),
        ("/boot/apps/../apps/spawn-test", sys::BAD_PATH),
        ("", sys::BAD_PATH),
    ] {
        check!(err(path) == want, "spawn {path:?}: {} instead of {want}", err(path));
    }
    // Arguments must each end with a 0 byte and be UTF-8; sizes are limited.
    let raw = |packed: &[u8]| spawn_raw(ME, packed).err().unwrap_or(0);
    check!(raw(b"no-end") == sys::BAD_ARGS, "arguments without the last 0 byte");
    check!(raw(b"\xff\xfe\0") == sys::BAD_ARGS, "arguments that are not UTF-8");
    check!(raw(&[b'a'; 4097]) == sys::TOO_LONG, "4097 bytes of arguments");
    check!(raw(&[0; 65]) == sys::TOO_LONG, "65 arguments");
    check!(pack_args(["a\0b"]) == Err(sys::BAD_ARGS), "a 0 byte inside an argument");
    let full = pack_args((0..63).map(|_| "x")).unwrap();
    let pid = spawn_raw(ME, &[ME.as_bytes(), b"\0", &full].concat());
    check!(pid.is_ok(), "64 arguments: {pid:?}");
    check!(wait(pid.unwrap()) == Ok(Status::Exited(100)), "64 arguments: the child");
    for bad in [0, 8, 0xffff_ffff_8000_0000, u64::MAX - 3] {
        // SAFETY: `spawn` only reads; these addresses are not ours.
        let r = unsafe { sys::call4(sys::SPAWN, bad, 10, 0, 0) };
        check!(r == sys::BAD_ADDRESS, "path at {bad:#x}: {r}");
        // SAFETY: as above.
        let r = unsafe { sys::call4(sys::SPAWN, ME.as_ptr() as u64, ME.len() as u64, bad, 16) };
        check!(r == sys::BAD_ADDRESS, "arguments at {bad:#x}: {r}");
    }
    Ok(())
}

fn from_tmp() -> Result<(), String> {
    let me = fs::read(ME).map_err(|e| format!("read {ME}: {e}"))?;
    fs::write("/tmp/copy", &me).map_err(|e| format!("{e}"))?;
    check!(spawn("/tmp/copy", &["exit", "9"]).and_then(wait) == Ok(Status::Exited(9)), "running /tmp/copy");
    fs::write("/tmp/half", &me[..me.len() / 2]).map_err(|e| format!("{e}"))?;
    check!(spawn("/tmp/half", &[]) == Err(sys::BAD_FILE), "half a program");
    let mut wrong = me.clone();
    wrong[0] = b'X';
    fs::write("/tmp/wrong", &wrong).map_err(|e| format!("{e}"))?;
    check!(spawn("/tmp/wrong", &[]) == Err(sys::BAD_FILE), "a program with a broken header");
    fs::write("/tmp/empty", b"").map_err(|e| format!("{e}"))?;
    check!(spawn("/tmp/empty", &[]) == Err(sys::BAD_FILE), "an empty file");
    Ok(())
}

fn waiting() -> Result<(), String> {
    for pid in [getpid(), 0, 1, 1 << 40, u64::MAX] {
        check!(wait(pid) == Err(sys::NO_SUCH_CHILD), "wait for {pid}, not a child");
    }
    let child = spawn(ME, &["exit", "5"]).map_err(|e| format!("{e}"))?;
    // SAFETY: only bad addresses: nothing is written, and the child stays waitable.
    let r = unsafe { sys::call4(sys::WAIT, child, 0xffff_ffff_8000_0000, 0, 0) };
    check!(r == sys::BAD_ADDRESS, "wait into the kernel: {r}");
    check!(wait(child) == Ok(Status::Exited(5)), "wait after a refused wait");
    check!(wait(child) == Err(sys::NO_SUCH_CHILD), "a second wait for the same child");
    // A sibling can't wait for my child.
    let held = spawn(ME, &["hold", "/tmp/release-a"]).map_err(|e| format!("{e}"))?;
    let pid = held.to_string();
    check!(run(&["steal", &pid]) == Ok(Status::Exited(0)), "a sibling waited for my child");
    fs::write("/tmp/release-a", b"").map_err(|e| format!("{e}"))?;
    check!(wait(held) == Ok(Status::Exited(3)), "my held child after the sibling tried");
    Ok(())
}

fn limit() -> Result<(), String> {
    // The kernel runs at most 32; this program and a shell that started it are two of them.
    let room = 32 - libhydrogen::process::list().map_err(|e| format!("process list: {e}"))?.len();
    let mut held = Vec::new();
    let refused = loop {
        match spawn(ME, &["hold", "/tmp/release-b"]) {
            Ok(pid) => held.push(pid),
            Err(e) => break e,
        }
        check!(held.len() <= 100, "never refused");
    };
    let n = held.len();
    fs::write("/tmp/release-b", b"").map_err(|e| format!("release: {e}"))?;
    // Wait for the children to exit without collecting their statuses. Keeping
    // an unbounded number of exit records must not be possible.
    let start = libhydrogen::uptime_ms();
    loop {
        let list = libhydrogen::process::list().map_err(|e| format!("process list: {e}"))?;
        if !list.iter().any(|p| held.contains(&p.pid)) { break; }
        check!(libhydrogen::uptime_ms() - start < 10_000, "held children still running");
        sleep_ms(10);
    }
    check!(spawn(ME, &["exit", "8"]) == Err(sys::TOO_MANY), "uncollected statuses escaped the limit");
    let first = held.pop().ok_or_else(|| format!("no children"))?;
    check!(wait(first) == Ok(Status::Exited(3)), "first status");
    check!(run(&["exit", "8"]) == Ok(Status::Exited(8)), "wait did not free a slot");
    println!("spawn-test: exit records stay bounded and wait frees a slot");
    for pid in held {
        check!(wait(pid) == Ok(Status::Exited(3)), "a held child after the release");
    }
    check!(refused == sys::TOO_MANY, "refused with {refused}, not TOO_MANY");
    check!(n == room, "{n} children before the limit, not {room}");
    println!("spawn-test: {} children ran at once, the next one was refused (too many); all ended", n);
    Ok(())
}
