//! Boot keyboard reports (8 bytes: modifier bits, a reserved byte, up to six keys held down) into
//! key presses, with a US layout.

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

/// Remembers the keys held down, to tell new presses from keys still held.
#[derive(Default)]
pub struct Keyboard {
    held: [u8; 6],
}

impl Keyboard {
    pub fn tab_held(&self) -> bool {
        self.held.contains(&0x2b)
    }

    /// Call `pressed` for every key that went down since the previous report. Reports that are
    /// too short or say "too many keys" change nothing.
    pub fn report(&mut self, r: &[u8], mut pressed: impl FnMut(Key)) {
        let Some(r) = r.get(..8) else { return };
        if r[2..8].contains(&ROLLOVER) {
            return;
        }
        let shift = r[0] & (LEFT_SHIFT | RIGHT_SHIFT) != 0;
        for &usage in &r[2..8] {
            if usage >= 4 && !self.held.contains(&usage) {
                pressed(key(usage, shift));
            }
        }
        self.held.copy_from_slice(&r[2..8]);
    }
}

#[test]
fn tab_hold_survives_rollover_and_other_keys_until_release() {
    let mut keyboard = Keyboard::default();
    let mut presses = 0;
    for report in [[0,0,0x2b,0,0,0,0,0], [0,0,1,1,1,1,1,1], [0,0,0x4f,0x2b,0,0,0,0]] {
        keyboard.report(&report, |key| presses += usize::from(key == Key::Tab));
        assert!(keyboard.tab_held());
    }
    keyboard.report(&[0; 8], |_| panic!());
    assert!(!keyboard.tab_held());
    assert_eq!(presses, 1);
}
