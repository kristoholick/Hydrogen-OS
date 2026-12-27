//! Typing and screen text (Phase 5.4).
//!
//! Argument 0: started by the kernel after boot: asks for a line, shows it back, again and again;
//! "exit" ends it. (The shell takes its place in step 5.6.)
//! 1: self-test: bad arguments are refused, then the lines the kernel types (see
//! `kernel/src/selftest/console.rs`) must arrive exactly. Exit code 0 = all fine.
//! 2: reads one line, which must be "done". 3: asks for a line while mode 2 is reading: must hear
//! "busy", and must not get the raw keys either.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use libhydrogen::console::{self, LINE_MAX};
use libhydrogen::{arg, println, screen, screenln, sys};

libhydrogen::entry!(main);

fn main() -> i32 {
    let r = match arg() {
        0 => interactive(),
        1 => scripted(),
        2 => expect_line("done"),
        3 => match console::read_line(&mut [0; 16]) {
            Err(sys::BUSY) => match libhydrogen::input::Keys::take() {
                Err(sys::BUSY) => Ok(()),
                _ => Err(String::from("took the keys away from the program that is reading a line")),
            },
            other => Err(format!("a second reader got {other:?} instead of busy")),
        },
        _ => Err(String::from("unknown mode")),
    };
    match r {
        Ok(()) => 0,
        Err(why) => {
            println!("typing FAILED: {}", why);
            1
        }
    }
}

fn interactive() -> Result<(), String> {
    screenln!("Hydrogen: type a line and press Enter (\"exit\" ends this).");
    let mut buf = [0u8; LINE_MAX];
    loop {
        screen!("> ");
        let line = console::read_line(&mut buf).map_err(|e| format!("read_line: {e}"))?;
        println!("typing: got \"{}\" ({} characters)", line, line.len());
        if line == "exit" {
            screenln!("bye");
            return Ok(());
        }
        screenln!("you typed: {}", line);
    }
}

fn expect_line(want: &str) -> Result<(), String> {
    let mut buf = [0u8; 64];
    let got = console::read_line(&mut buf).map_err(|e| format!("read_line: {e}"))?;
    if got == want { Ok(()) } else { Err(format!("got {got:?}, expected {want:?}")) }
}

macro_rules! check {
    ($cond:expr, $($what:tt)*) => {
        if !$cond {
            return Err(format!("line {}: {}", line!(), format_args!($($what)*)));
        }
    };
}

/// What the kernel types, in order, and the buffer each is read into.
const SCRIPT: [(&str, usize); 7] = [
    ("abd", 64),       // a b c Backspace d
    ("", 64),          // Enter alone
    ("x", 64),         // Backspace twice on nothing, then x
    ("y", 300),        // 300 times y: only LINE_MAX arrive
    ("abcdefgh", 8),   // a to j into 8 bytes
    ("z", 64),         // Tab, arrows, Escape, an unknown key, then z
    ("www", 300),      // 220 times w (more than one row of the screen), all but 3 taken back
];

fn scripted() -> Result<(), String> {
    // SAFETY: a screen write only reads.
    let write = |ptr: u64, len: u64| unsafe { sys::call(sys::SCREEN_WRITE, ptr, len) };
    // SAFETY (the `unsafe` blocks below): `read_line` into bad buffers is refused before
    // anything is written.
    for bad in [0, 0x1000, 0xffff_ffff_8000_0000, u64::MAX - 3] {
        check!(write(bad, 8) == sys::BAD_ADDRESS, "screen write from {bad:#x}");
        check!(unsafe { sys::call(sys::READ_LINE, bad, 8) } == sys::BAD_ADDRESS, "read_line into {bad:#x}");
    }
    let code = main as fn() -> i32 as usize as u64;
    check!(unsafe { sys::call(sys::READ_LINE, code, 8) } == sys::BAD_ADDRESS, "read_line into our code");
    let long = [b'a'; 5000];
    check!(write(long.as_ptr() as u64, 5000) == sys::TOO_LONG, "5000 bytes at once");
    check!(console::write("") == Ok(()), "empty text");
    check!(console::write("typing: screen text works\n") == Ok(()), "screen text");
    println!("typing: bad buffers and lengths refused");

    let mut buf = [0u8; 300];
    for (i, &(want, size)) in SCRIPT.iter().enumerate() {
        let got = console::read_line(&mut buf[..size]).map_err(|e| format!("line {}: read_line: {e}", i + 1))?;
        let ok = if want == "y" { got.len() == LINE_MAX && got.bytes().all(|b| b == b'y') } else { got == want };
        check!(ok, "typed line {} arrived as {got:?} ({} characters)", i + 1, got.len());
        println!("typing: line {} arrived exactly ({} characters)", i + 1, got.len());
    }
    // Nothing more is waiting: the bytes after the line were left alone.
    check!(buf[LINE_MAX..].iter().all(|&b| b == 0), "bytes after the longest line were written");
    Ok(())
}
