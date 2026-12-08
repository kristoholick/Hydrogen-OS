//! The screen and the keyboard (Phase 5.4). `println!` goes to the system log; `screenln!`
//! goes to the screen, where people look.
//!
//! ```ignore
//! libhydrogen::screen!("name? ");
//! let mut buf = [0u8; 64];
//! let name = libhydrogen::console::read_line(&mut buf)?;
//! libhydrogen::screenln!("hello, {}", name);
//! ```

use crate::sys;
use core::fmt;

/// Longest line `read_line` takes.
pub const LINE_MAX: usize = 255;

/// Put text on the screen (it need not end with a newline). Longer than 4096 bytes: an error.
pub fn write(text: &str) -> Result<(), i64> {
    if text.is_empty() {
        return Ok(()); // `""` points nowhere in particular, and there is nothing to show
    }
    let r = sys::plain(sys::SCREEN_WRITE, text.as_ptr() as u64, text.len() as u64);
    if r < 0 { Err(r) } else { Ok(()) }
}

/// Empty the screen's text area; what comes next starts at the top.
pub fn clear() {
    let _ = write("\x0c");
}

/// Wait for a line typed on the keyboard (shown as it is typed; Backspace works) and return
/// it, without the Enter. At most `buf.len()` (and `LINE_MAX`) characters are taken.
/// `Err(sys::BUSY)` if another program is reading a line now.
pub fn read_line(buf: &mut [u8]) -> Result<&str, i64> {
    // SAFETY: the kernel writes at most `buf.len()` bytes, into `buf`, which we hold mutably.
    let r = unsafe { sys::call4(sys::READ_LINE, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0) };
    if r < 0 {
        return Err(r);
    }
    // Only ASCII can be typed, so this is valid UTF-8.
    core::str::from_utf8(&buf[..r as usize]).map_err(|_| sys::BAD_ADDRESS)
}

/// Text for one `write`; longer text is cut off.
struct Text {
    buf: [u8; 1024],
    len: usize,
}

impl fmt::Write for Text {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            let mut tmp = [0; 4];
            let b = c.encode_utf8(&mut tmp).as_bytes();
            let Some(room) = self.buf.get_mut(self.len..self.len + b.len()) else { break };
            room.copy_from_slice(b);
            self.len += b.len();
        }
        Ok(())
    }
}

#[doc(hidden)]
pub fn print(args: fmt::Arguments) {
    let mut t = Text { buf: [0; 1024], len: 0 };
    let _ = fmt::Write::write_fmt(&mut t, args);
    if t.len > 0 {
        sys::plain(sys::SCREEN_WRITE, t.buf.as_ptr() as u64, t.len as u64);
    }
}

/// Like `print!`, onto the screen.
#[macro_export]
macro_rules! screen {
    ($($arg:tt)*) => { $crate::console::print(format_args!($($arg)*)) };
}

/// Like `println!`, onto the screen.
#[macro_export]
macro_rules! screenln {
    () => { $crate::console::print(format_args!("\n")) };
    ($($arg:tt)*) => { $crate::console::print(format_args!("{}\n", format_args!($($arg)*))) };
}
