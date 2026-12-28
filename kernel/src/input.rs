//! Keys and pointer movements on their way to the one program that has the input: the desktop
//! while it runs, or a program that asked for the raw keys (a game). It hears about every key
//! going down *and* up, so it knows what is held, and it is woken as soon as something happens.
//!
//! When nobody has the input, keys are typed text for `tty` (the shell).
//!
//! Ctrl+Alt+Esc closes the program that has the raw keys, whatever it is doing: it may have the
//! whole screen and hang, and then nothing else would help.

use crate::sched::Signal;
use crate::sync::IrqMutex;
use crate::syscall::Error;
use crate::{display, proc, sched, time, tty};
use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use hydrogen_usb::keyboard::{Change, Key, MODIFIERS, TAB};

/// The program that has the raw keys (0 = none).
static OWNER: AtomicU64 = AtomicU64::new(0);
/// Events nobody has fetched yet, each with the cycle count when the hardware reported it.
static QUEUE: IrqMutex<VecDeque<(u64, u64)>> = IrqMutex::new(VecDeque::new());
static ARRIVED: Signal = Signal::new();
/// When the hardware reported what is being handled now.
static REPORTED: AtomicU64 = AtomicU64::new(0);
const KEEP: usize = 256;
/// Ctrl, Shift, Alt and Logo keys held now, one bit each from `MODIFIERS` on.
static HELD: AtomicU8 = AtomicU8::new(0);
const CTRL: u8 = 0x11;
const ALT: u8 = 0x44;
/// The program that Ctrl+Alt+Esc was pressed on (0 = none). It ends itself, in the timer
/// interrupt or at the end of its system call.
static CLOSING: AtomicU64 = AtomicU64::new(0);

const DOWN: u64 = 1 << 8;

/// The USB driver says since when the reports it is about to hand over have been waiting.
pub fn reported_at(cycles: u64) {
    REPORTED.store(cycles, Ordering::Relaxed);
}

pub fn push(value: u64) {
    let mut queue = QUEUE.lock();
    if queue.len() == KEEP {
        queue.pop_front();
    }
    queue.push_back((value, REPORTED.load(Ordering::Relaxed)));
    drop(queue);
    ARRIVED.notify();
}

pub fn clear() {
    QUEUE.lock().clear();
}

/// Has the user asked to close the current program?
pub fn closing() -> bool {
    let pid = CLOSING.load(Ordering::Relaxed);
    pid != 0 && pid == sched::current_id()
}

/// A key went down or up on some keyboard.
pub fn keyboard(c: Change) {
    if (MODIFIERS..MODIFIERS + 8).contains(&c.usage) {
        let bit = 1 << (c.usage - MODIFIERS);
        if c.down { HELD.fetch_or(bit, Ordering::Relaxed) } else { HELD.fetch_and(!bit, Ordering::Relaxed) };
    }
    let held = HELD.load(Ordering::Relaxed);
    if c.down && c.key == Key::Escape && held & CTRL != 0 && held & ALT != 0 {
        // A pid is never used again, so one that ended meanwhile does no harm.
        CLOSING.store(OWNER.load(Ordering::Relaxed), Ordering::Relaxed);
    }
    if !display::active() && OWNER.load(Ordering::Relaxed) != 0 {
        let text = match c.key {
            Key::Char(ch) => ch as u64,
            Key::Enter => 10,
            Key::Tab => 9,
            Key::Backspace => 8,
            Key::Escape => 27,
            _ => 0,
        };
        return push(c.usage as u64 | if c.down { DOWN } else { 0 } | text << 16);
    }
    if c.down && c.usage < MODIFIERS {
        crate::drivers::keyboard::pressed(c.key);
    } else if !c.down && c.usage == TAB {
        display::tab_up();
    }
}

/// Wait up to `ms` milliseconds for the next event of the caller. 0 if none came.
/// The desktop gets its own encoding (see `display`). Others: USB usage code in bits 0-7, bit 8 =
/// went down, the character it types in bits 16-31, and in bits 32-62 how many microseconds ago
/// the hardware reported it.
fn wait(ms: u64) -> Result<i64, Error> {
    let desktop = display::is_desktop();
    if !desktop && OWNER.load(Ordering::Relaxed) != sched::current_id() {
        return Err(Error::NotAllowed);
    }
    let end = time::uptime_ms().saturating_add(ms);
    loop {
        if let Some((value, since)) = QUEUE.lock().pop_front() {
            if desktop {
                return Ok(value as i64);
            }
            let age = time::tsc().saturating_sub(since).saturating_mul(1000) / time::tsc_per_ms().max(1);
            return Ok((value | age.min(i32::MAX as u64) << 32) as i64);
        }
        let now = time::uptime_ms();
        if now >= end || closing() {
            return Ok(0);
        }
        ARRIVED.wait(end - now);
    }
}

/// Take the raw keys, or give them back. One program at a time, and not while another one is
/// reading a typed line.
fn take(on: bool) -> Result<i64, Error> {
    let me = sched::current_id();
    if display::active() {
        return Err(Error::NotAllowed);
    }
    if !on {
        release(me);
        return Ok(0);
    }
    if tty::reader() != 0 {
        return Err(Error::Busy);
    }
    match OWNER.compare_exchange(0, me, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => clear(),
        Err(owner) if owner == me => {}
        Err(_) => return Err(Error::Busy),
    }
    Ok(0)
}

/// Is a program using the raw keys now?
pub fn taken() -> bool {
    OWNER.load(Ordering::Relaxed) != 0
}

/// Has `pid` the raw keys?
pub fn owns(pid: u64) -> bool {
    pid != 0 && OWNER.load(Ordering::Relaxed) == pid
}

/// Also called when a program ends, however it ends. The screen goes back with the keys, and
/// before them, so that nobody else can ask for it in between.
pub fn release(pid: u64) {
    if owns(pid) {
        display::end_game();
        clear();
        OWNER.store(0, Ordering::SeqCst);
    }
}

/// Sleep for a program. One that has the raw keys looks up now and then: it may have to close.
pub fn sleep(ms: u64) {
    if !owns(sched::current_id()) {
        sched::sleep_ms(ms);
        return;
    }
    let end = time::uptime_ms().saturating_add(ms);
    loop {
        let left = end.saturating_sub(time::uptime_ms());
        sched::sleep_ms(left.min(100));
        if left <= 100 || closing() {
            return;
        }
    }
}

/// 33 = wait for an event (milliseconds), 34 = take (1) or give back (0) the raw keys.
pub fn call(number: u64, a: u64) -> Result<i64, Error> {
    if proc::is_fuzz() {
        return Err(Error::NotAllowed); // random programs would wait for ever
    }
    match number {
        33 => wait(a),
        _ => take(a != 0),
    }
}
