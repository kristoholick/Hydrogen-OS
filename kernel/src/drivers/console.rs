//! The kernel log on the screen, because a real PC has no serial window to look at.
//!
//! Lines are written one below the other; at the bottom the next one starts again at the top, and
//! the line after the newest is kept blank so the eye can find the end. No scrolling: on real
//! graphics memory moving the whole screen is slow (it may be uncached) and would keep interrupts
//! off for long.

use super::framebuffer::{FB, Rgb};
use crate::sync::IrqMutex;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

const GLYPH: usize = 8;
const MAX_COLS: usize = 256;
const BACKGROUND: Rgb = Rgb::hex(0x070709);
const TEXT: Rgb = Rgb::hex(0xC8C2B4);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Area {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    pub scale: usize,
}

struct Console {
    area: Area,
    cols: usize,
    rows: usize,
    row: usize,
    col: usize,
    /// Characters of the current row (for reading back).
    line: [u8; MAX_COLS],
    /// The current row holds a program's text (which need not end with a newline).
    program_row: bool,
}

static CONSOLE: IrqMutex<Option<Console>> = IrqMutex::new(None);
/// Set by the panic handler: from then on the crash screen owns the display.
static STOPPED: AtomicBool = AtomicBool::new(false);

impl Console {
    fn cell(&self, row: usize, col: usize) -> (usize, usize) {
        let s = GLYPH * self.area.scale;
        (self.area.x + col * s, self.area.y + row * (s + self.area.scale))
    }

    fn clear_row(&self, fb: &mut super::framebuffer::Framebuffer, row: usize) {
        let (x, y) = self.cell(row, 0);
        fb.fill_rect(x, y, self.cols * GLYPH * self.area.scale, (GLYPH + 1) * self.area.scale, BACKGROUND);
    }

    fn new_line(&mut self, fb: &mut super::framebuffer::Framebuffer) {
        self.row = (self.row + 1) % self.rows;
        self.col = 0;
        self.line = [b' '; MAX_COLS];
        self.program_row = false;
        self.clear_row(fb, self.row);
        self.clear_row(fb, (self.row + 1) % self.rows);
    }

    /// Empty the whole console; the next text starts at the top.
    fn clear(&mut self, fb: &mut super::framebuffer::Framebuffer) {
        for row in 0..self.rows {
            self.clear_row(fb, row);
        }
        self.row = 0;
        self.col = 0;
        self.line = [b' '; MAX_COLS];
        self.program_row = false;
    }

    fn put(&mut self, fb: &mut super::framebuffer::Framebuffer, c: char) {
        match c {
            '\n' => return self.new_line(fb),
            '\r' => return,
            _ => {}
        }
        if self.col == self.cols {
            self.new_line(fb);
        }
        let c = if c.is_ascii() && !c.is_ascii_control() { c } else { '?' };
        let (x, y) = self.cell(self.row, self.col);
        fb.draw_char(x, y, c, self.area.scale, TEXT);
        self.line[self.col] = c as u8;
        self.col += 1;
    }
}

/// Show the log in `area` of the screen, starting empty at the top.
pub fn show_in(area: Area) {
    let s = GLYPH * area.scale;
    let cols = (area.width / s).min(MAX_COLS);
    let rows = area.height / (s + area.scale);
    let mut console = CONSOLE.lock();
    if cols < 20 || rows < 3 {
        *console = None;
        return;
    }
    let c = Console { area, cols, rows, row: 0, col: 0, line: [b' '; MAX_COLS], program_row: false };
    if let Some(fb) = FB.lock().as_mut() {
        fb.fill_rect(area.x, area.y, cols * s, rows * (s + area.scale), BACKGROUND);
    }
    *console = Some(c);
}

/// The whole screen, with a margin; text larger on big screens.
pub fn full_screen_area(width: usize, height: usize) -> Area {
    let scale = if height >= 1000 { 2 } else { 1 };
    Area { x: 8, y: 8, width: width.saturating_sub(16), height: height.saturating_sub(16), scale }
}

struct Writer<'a>(&'a mut Console, &'a mut super::framebuffer::Framebuffer);

impl fmt::Write for Writer<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            self.0.put(self.1, c);
        }
        Ok(())
    }
}

/// Called for every kernel log message. Starts on a new row if a program's unfinished line
/// (a prompt, say) is in the way.
pub fn print(args: fmt::Arguments) {
    with(|c, fb| {
        if c.program_row && c.col > 0 {
            c.new_line(fb);
        }
        let _ = fmt::Write::write_fmt(&mut Writer(c, fb), args);
    });
}

fn with(f: impl FnOnce(&mut Console, &mut super::framebuffer::Framebuffer)) {
    if STOPPED.load(Ordering::Relaxed) {
        return;
    }
    let mut console = CONSOLE.lock();
    let Some(c) = console.as_mut() else { return };
    let mut fb = FB.lock();
    let Some(fb) = fb.as_mut() else { return };
    f(c, fb);
}

/// A program's text, as it is (no tag, need not end with a newline). Form feed (`\x0c`) clears
/// the console; other control characters than newline show as `?`.
pub fn print_program(text: &str) {
    with(|c, fb| {
        for ch in text.chars() {
            if ch == '\x0c' {
                c.clear(fb);
                continue;
            }
            c.put(fb, ch);
            c.program_row = true;
        }
    });
}

/// Take back the last character of the current row (backspace while typing).
pub fn erase_last() {
    with(|c, fb| {
        if c.col > 0 {
            c.col -= 1;
            c.line[c.col] = b' ';
            let (x, y) = c.cell(c.row, c.col);
            let s = GLYPH * c.area.scale;
            fb.fill_rect(x, y, s, s, BACKGROUND);
        }
    });
}

/// For the panic handler: stop drawing, take no locks.
pub fn stop() {
    STOPPED.store(true, Ordering::Relaxed);
}

/// What the screen shows in the row before the current one (the last finished line), decoded
/// from the pixels. For the self-test: proves the text really is on the screen.
pub fn read_back_last_line(out: &mut [u8; MAX_COLS]) -> usize {
    let console = CONSOLE.lock();
    let Some(c) = console.as_ref() else { return 0 };
    let fb = FB.lock();
    let Some(fb) = fb.as_ref() else { return 0 };
    let row = (c.row + c.rows - 1) % c.rows;
    read_row(c, fb, row, out)
}

/// Every row of the console as the pixels show it, oldest first (trailing spaces cut).
pub fn screen_rows() -> Vec<String> {
    let console = CONSOLE.lock();
    let Some(c) = console.as_ref() else { return Vec::new() };
    let fb = FB.lock();
    let Some(fb) = fb.as_ref() else { return Vec::new() };
    let mut out = [0u8; MAX_COLS];
    (1..=c.rows)
        .map(|i| {
            let n = read_row(c, fb, (c.row + i) % c.rows, &mut out);
            String::from_utf8_lossy(&out[..n]).into_owned()
        })
        .collect()
}

fn read_row(c: &Console, fb: &super::framebuffer::Framebuffer, row: usize, out: &mut [u8; MAX_COLS]) -> usize {
    let scale = c.area.scale;
    let mut n = 0;
    for col in 0..c.cols {
        let (x, y) = c.cell(row, col);
        let mut bits = [0u8; 8];
        for (r, b) in bits.iter_mut().enumerate() {
            for k in 0..8 {
                if fb.get(x + k * scale, y + r * scale) == Some(TEXT) {
                    *b |= 1 << k;
                }
            }
        }
        out[col] = super::framebuffer::glyph_of(&bits).unwrap_or(b'?');
        n = col + 1;
    }
    while n > 0 && out[n - 1] == b' ' {
        n -= 1;
    }
    n
}
