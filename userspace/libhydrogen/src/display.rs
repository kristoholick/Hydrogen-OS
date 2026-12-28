//! The whole screen for one program (a game). It draws each picture in its own memory and then
//! shows it in one go. The text comes back when `Screen` is dropped or the program ends.
//!
//! ```ignore
//! let keys = libhydrogen::input::Keys::take()?;
//! let screen = libhydrogen::display::Screen::take(&keys)?;
//! screen.show(&picture, 320, 200)?; // enlarged to fit, black around it
//! ```

use crate::input::Keys;
use crate::sys;

pub struct Screen<'a> {
    pub width: usize,
    pub height: usize,
    _keys: &'a Keys,
}

impl<'a> Screen<'a> {
    /// Only the program that has the raw keys can have the screen.
    pub fn take(keys: &'a Keys) -> Result<Self, i64> {
        let r = sys::plain(35, 1, 0);
        if r < 0 {
            return Err(r);
        }
        let size = sys::plain(23, 0, 0);
        if size < 0 {
            return Err(size);
        }
        Ok(Self { width: size as u32 as usize, height: (size >> 32) as usize, _keys: keys })
    }

    /// Show a `w` x `h` picture (0x00RRGGBB, row by row), as large as fits without changing its
    /// shape. At most 4096 either way.
    pub fn show(&self, picture: &[u32], w: usize, h: usize) -> Result<(), i64> {
        if w.checked_mul(h) != Some(picture.len()) {
            return Err(sys::BAD_ARGS);
        }
        let r = sys::plain(36, picture.as_ptr() as u64, (h as u64) << 32 | w as u64);
        if r < 0 { Err(r) } else { Ok(()) }
    }
}

impl Drop for Screen<'_> {
    fn drop(&mut self) {
        sys::plain(35, 0, 0);
    }
}
