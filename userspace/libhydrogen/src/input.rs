//! Raw keys, for games and anything else that needs to know what is held down. While a program
//! has them, nobody else gets typed text; they go back when it drops `Keys` or ends.
//!
//! ```ignore
//! let keys = libhydrogen::input::Keys::take()?;
//! while let Some(e) = keys.next(1000)? { println!("{} {}", e.code, e.down); }
//! ```

use crate::sys;

/// Usage codes of some keys (USB HID usage tables, page 7). Letters start at `A`, in order.
pub mod code {
    pub const A: u8 = 0x04;
    pub const ENTER: u8 = 0x28;
    pub const ESCAPE: u8 = 0x29;
    pub const BACKSPACE: u8 = 0x2a;
    pub const TAB: u8 = 0x2b;
    pub const SPACE: u8 = 0x2c;
    pub const RIGHT: u8 = 0x4f;
    pub const LEFT: u8 = 0x50;
    pub const DOWN: u8 = 0x51;
    pub const UP: u8 = 0x52;
    pub const LEFT_CTRL: u8 = 0xe0;
    pub const LEFT_SHIFT: u8 = 0xe1;
    pub const LEFT_ALT: u8 = 0xe2;
    pub const LEFT_LOGO: u8 = 0xe3;
    pub const RIGHT_CTRL: u8 = 0xe4;
    pub const RIGHT_SHIFT: u8 = 0xe5;
    pub const RIGHT_ALT: u8 = 0xe6;
    pub const RIGHT_LOGO: u8 = 0xe7;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyEvent {
    /// The key itself, whatever it types: the same when it goes down and up.
    pub code: u8,
    /// It went down (or else up). A held key does not repeat.
    pub down: bool,
    /// The character it types with Shift as it is now, if any.
    pub ch: Option<char>,
    /// How long ago the hardware reported it, in microseconds.
    pub age_us: u32,
}

pub struct Keys(());

impl Keys {
    /// `Err(sys::BUSY)` if another program has them or is reading a typed line.
    pub fn take() -> Result<Self, i64> {
        let r = sys::plain(34, 1, 0);
        if r < 0 { Err(r) } else { Ok(Self(())) }
    }

    /// Wait up to `ms` milliseconds for the next key going down or up.
    pub fn next(&self, ms: u64) -> Result<Option<KeyEvent>, i64> {
        let r = sys::plain(33, ms, 0);
        if r <= 0 {
            return if r < 0 { Err(r) } else { Ok(None) };
        }
        let ch = (r >> 16) as u16 as u32;
        Ok(Some(KeyEvent {
            code: r as u8,
            down: r & 1 << 8 != 0,
            ch: char::from_u32(ch).filter(|_| ch != 0),
            age_us: (r >> 32) as u32,
        }))
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        sys::plain(34, 0, 0);
    }
}
