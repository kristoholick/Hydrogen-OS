//! Boot keyboard reports (8 bytes: modifier bits, a reserved byte, up to six keys held down) into
//! keys going down and up, with a US layout.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Enter,
    Escape,
    Backspace,
    Tab,
    Left,
    Right,
    Up,
    Down,
    /// Anything else, by its USB usage code.
    Other(u8),
}

/// A key going down or up. `usage` is the key itself (its USB usage code): the same for both,
/// whatever Shift did in between.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Change {
    pub usage: u8,
    pub down: bool,
    /// What typing it means, with Shift as it is now.
    pub key: Key,
}

/// Ctrl, Shift, Alt and the logo key, left then right: usage codes from here, in the order of
/// their bits in a report.
pub const MODIFIERS: u8 = 0xe0;
pub const TAB: u8 = 0x2b;

const LEFT_SHIFT: u8 = 1 << 1;
const RIGHT_SHIFT: u8 = 1 << 5;
/// "Too many keys at once": the report says nothing about which.
const ROLLOVER: u8 = 1;

fn key(usage: u8, shift: bool) -> Key {
    const DIGITS: &[u8; 10] = b"1234567890";
    const DIGITS_SHIFTED: &[u8; 10] = b"!@#$%^&*()";
    // usages 0x2d..=0x38
    const SIGNS: &[u8; 12] = b"-=[]\\#;'`,./";
    const SIGNS_SHIFTED: &[u8; 12] = b"_+{}|~:\"~<>?";
    match usage {
        0x04..=0x1d => {
            let c = (b'a' + usage - 0x04) as char;
            Key::Char(if shift { c.to_ascii_uppercase() } else { c })
        }
        0x1e..=0x27 => Key::Char((if shift { DIGITS_SHIFTED } else { DIGITS })[(usage - 0x1e) as usize] as char),
        0x28 => Key::Enter,
        0x29 => Key::Escape,
        0x2a => Key::Backspace,
        0x2b => Key::Tab,
        0x2c => Key::Char(' '),
        0x2d..=0x38 => Key::Char((if shift { SIGNS_SHIFTED } else { SIGNS })[(usage - 0x2d) as usize] as char),
        0x4f => Key::Right,
        0x50 => Key::Left,
        0x51 => Key::Down,
        0x52 => Key::Up,
        other => Key::Other(other),
    }
}

/// Remembers the keys held down, to tell what changed.
#[derive(Default)]
pub struct Keyboard {
    modifiers: u8,
    held: [u8; 6],
}

impl Keyboard {
    /// Call `changed` for every key that went up or down since the previous report: first those
    /// let go, then the modifiers, then those pressed. Reports that are too short or say "too
    /// many keys" change nothing.
    pub fn report(&mut self, r: &[u8], mut changed: impl FnMut(Change)) {
        let Some(r) = r.get(..8) else { return };
        if r[2..8].contains(&ROLLOVER) {
            return;
        }
        let shift = r[0] & (LEFT_SHIFT | RIGHT_SHIFT) != 0;
        let mut now = [0u8; 6];
        now.copy_from_slice(&r[2..8]);
        let mut tell = |usage, down| changed(Change { usage, down, key: key(usage, shift) });
        // A broken keyboard may name a key twice: `[..i]` keeps that from counting twice.
        for (i, &usage) in self.held.iter().enumerate() {
            if usage >= 4 && !now.contains(&usage) && !self.held[..i].contains(&usage) {
                tell(usage, false);
            }
        }
        for bit in 0..8 {
            if (self.modifiers ^ r[0]) >> bit & 1 != 0 {
                tell(MODIFIERS + bit, r[0] >> bit & 1 != 0);
            }
        }
        for (i, &usage) in now.iter().enumerate() {
            if usage >= 4 && !self.held.contains(&usage) && !now[..i].contains(&usage) {
                tell(usage, true);
            }
        }
        (self.modifiers, self.held) = (r[0], now);
    }

    /// The keyboard is gone: let go of everything that was held.
    pub fn release_all(&mut self, changed: impl FnMut(Change)) {
        self.report(&[0; 8], changed);
    }
}
