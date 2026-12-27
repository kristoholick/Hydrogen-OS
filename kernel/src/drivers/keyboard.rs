//! Keys pressed on any keyboard. Kept in a queue for whoever reads input (`tty`), and logged to
//! the serial port (not the screen), so that tests can see them.

use crate::klogln;
use crate::sync::IrqMutex;
use alloc::collections::VecDeque;
use hydrogen_usb::keyboard::Key;

/// Wakes whoever waits for a typed line.
pub static TYPED: crate::sched::Signal = crate::sched::Signal::new();
static KEYS: IrqMutex<VecDeque<Key>> = IrqMutex::new(VecDeque::new());
const KEEP: usize = 256;

pub fn pressed(k: Key) {
    if crate::display::active() {
        return crate::display::key(k);
    }
    queue(k);
    match k {
        Key::Char(c) => klogln!("[hydrogen] keyboard: '{}'", c),
        other => klogln!("[hydrogen] keyboard: {:?}", other),
    }
}

/// Self-test only: as if typed, but not logged (tests of real typing compare the log).
pub fn inject(k: Key) {
    queue(k);
}

/// Keys waiting to be read.
pub fn waiting() -> usize {
    KEYS.lock().len()
}

fn queue(k: Key) {
    let mut q = KEYS.lock();
    if q.len() == KEEP {
        q.pop_front(); // nobody is reading: forget the oldest
    }
    q.push_back(k);
    drop(q);
    TYPED.notify();
}

pub fn next() -> Option<Key> {
    KEYS.lock().pop_front()
}
