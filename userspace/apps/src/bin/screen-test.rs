//! For `make test-screen`: everything a program can do right or wrong with the whole screen.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::vec::Vec;
use libhydrogen::display::Screen;
use libhydrogen::input::{Keys, code};
use libhydrogen::process::{self, Status};
use libhydrogen::{println, screenln, sleep_ms, sys};

libhydrogen::entry!(main);

const ME: &str = "/boot/apps/screen-test";

fn call(number: u64, a: u64, b: u64) -> i64 {
    // SAFETY: only used for calls 23, 25, 35 and 36, which never write into this program's memory.
    unsafe { sys::call(number, a, b) }
}

/// Every pixel its own colour, so that one in the wrong place cannot go unnoticed.
fn pattern(w: usize, h: usize) -> Vec<u32> {
    (0..w * h).map(|i| ((i % w * 5) as u32 & 255) << 16 | ((i / w * 3) as u32 & 255) << 8 | (i % w / 51 * 16 + i / w / 85) as u32 & 255).collect()
}

fn size(w: u64, h: u64) -> u64 {
    h << 32 | w
}

fn refusals() -> i32 {
    let mut bad = 0;
    let mut check = |what: &str, got: i64, want: i64| {
        bad += (got != want) as i32;
        println!("{}: {} ({})", if got == want { "right" } else { "WRONG" }, what, got);
    };
    let px = pattern(320, 200);
    let at = px.as_ptr() as u64;
    check("no screen without the keys", call(35, 1, 0), sys::NOT_ALLOWED);
    check("no picture without the screen", call(36, at, size(320, 200)), sys::NOT_ALLOWED);
    let Ok(keys) = Keys::take() else { return 100 };
    check("no picture with the keys only", call(36, at, size(320, 200)), sys::NOT_ALLOWED);
    check("no screen size with the keys only", call(23, 0, 0), sys::NOT_ALLOWED);
    let Ok(screen) = Screen::take(&keys) else { return 101 };
    check("a good picture", call(36, at, size(320, 200)), 0);
    check("taking the screen twice", call(35, 1, 0), 0);
    check("no width", call(36, at, size(0, 200)), sys::BAD_ARGS);
    check("no height", call(36, at, size(320, 0)), sys::BAD_ARGS);
    check("too wide", call(36, at, size(4097, 1)), sys::BAD_ARGS);
    check("too high", call(36, at, size(1, 4097)), sys::BAD_ARGS);
    check("huge", call(36, at, u64::MAX), sys::BAD_ARGS);
    check("a crooked address", call(36, at + 2, size(16, 16)), sys::BAD_ARGS);
    check("no memory there", call(36, 0x7000_0000_0000, size(16, 16)), sys::BAD_ADDRESS);
    check("address 0", call(36, 0, size(16, 16)), sys::BAD_ADDRESS);
    check("the kernel's memory", call(36, 0xffff_ffff_8000_0000, size(16, 16)), sys::BAD_ADDRESS);
    check("memory that ends too soon", call(36, at, size(4096, 4096)), sys::BAD_ADDRESS);
    check("the desktop's drawing call", call(25, at, 0), sys::NOT_ALLOWED);
    let second = process::spawn(ME, &["second"]).and_then(process::wait);
    check("a second program gets nothing", (second != Ok(Status::Exited(0))) as i64, 0);
    check("still ours", call(36, at, size(320, 200)), 0);
    drop(screen);
    check("no picture after giving it back", call(36, at, size(320, 200)), sys::NOT_ALLOWED);
    bad
}

/// Started while another program has the screen.
fn second() -> i32 {
    let px = [0u32; 16];
    let got = [Keys::take().err(), Some(call(35, 1, 0)), Some(call(35, 0, 0)), Some(call(36, px.as_ptr() as u64, size(4, 4))), Some(call(23, 0, 0))];
    println!("second: {:?}", got);
    (got != [Some(sys::BUSY), Some(sys::NOT_ALLOWED), Some(sys::NOT_ALLOWED), Some(sys::NOT_ALLOWED), Some(sys::NOT_ALLOWED)]) as i32
}

fn talk() {
    for i in 1..=5 {
        screenln!("line {} of the text, written by a program", i);
    }
}

fn main() -> i32 {
    let args: Vec<&str> = libhydrogen::args().skip(1).collect();
    let mode = args.first().copied().unwrap_or("");
    let number = |i: usize| args.get(i).and_then(|a| a.parse::<usize>().ok()).unwrap_or(0);
    match mode {
        "refuse" => return refusals(),
        "second" => return second(),
        "nap" => {
            sleep_ms(4000);
            return 0;
        }
        "plain" => {
            talk();
            return 0;
        }
        "game!" | "picture" | "crash" | "forget" | "freeze" | "sleep" | "wait" | "keys" => {}
        _ => {
            screenln!("screen-test: used by make test-screen (try: stars)");
            return 1;
        }
    }
    let keys = Keys::take().expect("the keys");
    let screen = Screen::take(&keys).expect("the screen");
    if mode == "picture" {
        // Several sizes one after the other; any key goes on to the next.
        for size in args[1..].chunks(2) {
            let (w, h) = (size[0].parse().unwrap(), size[1].parse().unwrap());
            screen.show(&pattern(w, h), w, h).expect("a picture");
            talk(); // must not show on the picture
            println!("showing {} x {}", w, h);
            while !keys.next(60_000).is_ok_and(|e| e.is_some_and(|e| e.down && e.code == code::SPACE)) {}
        }
        return 0;
    }
    screen.show(&pattern(320, 200), 320, 200).expect("a picture");
    if mode == "game!" {
        talk(); // unseen until the screen is given back
        return 0;
    }
    println!("ready to {}", mode);
    sleep_ms(number(1) as u64);
    match mode {
        // SAFETY: none: there is no memory at address 16. The kernel stops the program here.
        "crash" => unsafe { core::ptr::write_volatile(16 as *mut u32, 1) },
        "forget" => {
            core::mem::forget(screen);
            core::mem::forget(keys);
        }
        "freeze" => loop {
            core::hint::spin_loop();
        },
        "sleep" => sleep_ms(3_600_000),
        "wait" => {
            let _ = process::spawn(ME, &["nap"]).and_then(process::wait);
        }
        _ => while keys.next(3_600_000).is_ok() {},
    }
    println!("{}", format!("{mode}: went on"));
    0
}
