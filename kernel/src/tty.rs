//! Typing and screen text for programs (Phase 5.4).
//!
//! `write` puts a program's text on the screen console (a copy, tagged with the program, goes to
//! the serial log for tests). `read_line` waits for a line typed on any keyboard: characters are
//! shown as they are typed, Backspace takes the last one back, Enter ends the line; other keys
//! are ignored. Only one program reads at a time; another one asking meanwhile hears `Busy`.

use crate::arch::x86_64::space::{copy_from_user, copy_to_user};
use crate::drivers::{console, keyboard};
use crate::syscall::Error;
use crate::{klogln, proc, sched};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use hydrogen_usb::keyboard::Key;

/// Longest typed line, in characters (= bytes: only ASCII can be typed).
pub const LINE_MAX: u64 = 255;
/// Most text one `write` takes, in bytes.
pub const WRITE_MAX: u64 = 4096;
/// A waiting reader is woken by a key; it looks again after this long anyway.
const LOOK_MS: u64 = 1000;

/// The pid of the program reading a line now, 0 if none.
static READER: AtomicU64 = AtomicU64::new(0);

/// Who is reading a line now (for the self-test).
pub fn reader() -> u64 {
    READER.load(Ordering::SeqCst)
}

/// Put text on the screen; returns its length.
pub fn write(ptr: u64, len: u64) -> Result<i64, Error> {
    if len > WRITE_MAX {
        return Err(Error::TooLong);
    }
    let mut bytes = alloc::vec![0; len as usize];
    copy_from_user(ptr, &mut bytes).ok_or(Error::BadAddress)?;
    if proc::is_fuzz() {
        return Ok(len as i64);
    }
    let text = String::from_utf8_lossy(&bytes);
    console::print_program(&text);
    let (name, pid) = (proc::current_name(), sched::current_id());
    for piece in text.split('\n').filter(|p| !p.is_empty()) {
        let clean: String = piece.replace('\x0c', "[screen cleared]").chars().map(|c| if c.is_control() { '?' } else { c }).collect();
        klogln!("[{} {} screen] {}", name.as_str(), pid, clean);
    }
    Ok(len as i64)
}

/// Clears `READER` when the read ends, however it ends.
struct Reading;

impl Drop for Reading {
    fn drop(&mut self) {
        READER.store(0, Ordering::SeqCst);
    }
}

/// Wait for a typed line and copy it (without the Enter) into the program's buffer; its length.
/// At most `min(len, LINE_MAX)` characters are taken; more typed keys are ignored.
pub fn read_line(buf: u64, len: u64) -> Result<i64, Error> {
    let max = len.min(LINE_MAX) as usize;
    // A bad buffer is refused at once, not after somebody typed a whole line.
    copy_to_user(buf, &alloc::vec![0; max]).ok_or(Error::BadAddress)?;
    if proc::is_fuzz() {
        return Ok(0); // random programs would wait for ever
    }
    if crate::input::taken() {
        return Err(Error::Busy); // the keys go to a program that took them
    }
    READER.compare_exchange(0, sched::current_id(), Ordering::SeqCst, Ordering::SeqCst).map_err(|_| Error::Busy)?;
    let _reading = Reading;
    let mut line: Vec<u8> = Vec::with_capacity(max);
    loop {
        match keyboard::next() {
            None => {
                keyboard::TYPED.wait(LOOK_MS);
            }
            Some(Key::Enter) => break,
            Some(Key::Backspace) => {
                if line.pop().is_some() {
                    console::erase_last();
                }
            }
            Some(Key::Char(c)) if line.len() < max && (c.is_ascii_graphic() || c == ' ') => {
                line.push(c as u8);
                let mut tmp = [0; 4];
                console::print_program(c.encode_utf8(&mut tmp));
            }
            Some(_) => {}
        }
    }
    console::print_program("\n");
    copy_to_user(buf, &line).ok_or(Error::BadAddress)?;
    Ok(line.len() as i64)
}
