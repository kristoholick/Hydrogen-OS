//! Shows every key going down and up, and which ones are held: to try a keyboard, and to check
//! that games will hear what they need. Esc ends it.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use libhydrogen::input::{KeyEvent, Keys, code};
use libhydrogen::{println, screenln, sys};

libhydrogen::entry!(main);

fn name(code: u8, ch: Option<char>) -> String {
    match code {
        code::ENTER => "Enter".into(),
        code::ESCAPE => "Esc".into(),
        code::BACKSPACE => "Backspace".into(),
        code::TAB => "Tab".into(),
        code::SPACE => "Space".into(),
        code::RIGHT => "Right".into(),
        code::LEFT => "Left".into(),
        code::DOWN => "Down".into(),
        code::UP => "Up".into(),
        code::LEFT_CTRL | code::RIGHT_CTRL => "Ctrl".into(),
        code::LEFT_SHIFT | code::RIGHT_SHIFT => "Shift".into(),
        code::LEFT_ALT | code::RIGHT_ALT => "Alt".into(),
        code::LEFT_LOGO | code::RIGHT_LOGO => "Logo".into(),
        _ => ch.map_or_else(|| format!("key {code}"), |c| c.to_ascii_uppercase().into()),
    }
}

fn main() -> i32 {
    let keys = match Keys::take() {
        Ok(k) => k,
        Err(sys::BUSY) => {
            screenln!("keys: another program is using the keyboard");
            return 1;
        }
        Err(e) => {
            screenln!("keys: no raw keys here ({})", e);
            return 1;
        }
    };
    if libhydrogen::args().nth(1) == Some("forget") {
        // For the test: end without giving the keys back, as a crash would.
        core::mem::forget(keys);
        return 3;
    }
    screenln!("Press and hold some keys. Esc ends this.");
    let mut held: Vec<(u8, String)> = Vec::new();
    loop {
        let KeyEvent { code, down, ch, age_us } = match keys.next(60_000) {
            Ok(Some(e)) => e,
            Ok(None) => continue,
            Err(e) => {
                screenln!("keys: {}", e);
                return 1;
            }
        };
        println!("keys: {} {} age {} us", code, if down { "down" } else { "up" }, age_us); // for the test
        if down {
            held.push((code, name(code, ch)));
        } else {
            let before = held.len();
            held.retain(|k| k.0 != code);
            if held.len() == before {
                continue; // the Enter that started this program, say: pressed before it had the keys
            }
            if code == code::ESCAPE {
                screenln!("bye");
                return 0;
            }
        }
        let list: Vec<&str> = held.iter().map(|k| k.1.as_str()).collect();
        screenln!("held: {}", if list.is_empty() { "nothing".into() } else { list.join(" + ") });
    }
}
