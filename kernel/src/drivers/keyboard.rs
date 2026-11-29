//! Keys pressed on any keyboard. Kept in a queue for whoever reads input (the shell, Phase 5), and
//! logged, so that tests can see them.

use crate::kprintln;
use crate::sync::IrqMutex;
use alloc::collections::VecDeque;
use hydrogen_usb::keyboard::Key;

static KEYS: IrqMutex<VecDeque<Key>> = IrqMutex::new(VecDeque::new());
const KEEP: usize = 256;

pub fn pressed(k: Key) {
    match k {
        Key::Char(c) => kprintln!("[hydrogen] keyboard: '{}'", c),
        other => kprintln!("[hydrogen] keyboard: {:?}", other),
    }
    let mut q = KEYS.lock();
    if q.len() == KEEP {
        q.pop_front(); // nobody is reading: forget the oldest
    }
    q.push_back(k);
}

#[allow(dead_code)] // read by the shell (Phase 5)
pub fn next() -> Option<Key> {
    KEYS.lock().pop_front()
}
