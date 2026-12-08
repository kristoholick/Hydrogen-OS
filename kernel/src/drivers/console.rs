//! Text on the screen: the kernel log, and programs' text (the shell). A real PC has no serial
//! window to look at.
//!
//! Lines are written one below the other; when the bottom is reached everything moves up one row,
//! like any terminal. The characters are kept in a grid in memory and moving up redraws them from
//! there: the screen's own memory is only written, never read back (on real graphics memory reading
//! is slow, it may be uncached). Rows that did not change are not redrawn.

use super::framebuffer::{FB, Framebuffer, Rgb};
use crate::sync::IrqMutex;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

const GLYPH: usize = 8;
const MAX_COLS: usize = 256;
/// Enough for 2160 lines at scale 2 (120 rows).
const MAX_ROWS: usize = 160;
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
    active: bool,
    area: Area,
    cols: usize,
    rows: usize,
    row: usize,
    col: usize,
    /// What each row shows; `lens` says how many cells of it may hold something.
    grid: [[u8; MAX_COLS]; MAX_ROWS],
    lens: [usize; MAX_ROWS],
    /// The current row holds a program's text (which need not end with a newline).
    program_row: bool,
}

/// A static, not built on a stack: the grid is 40 KiB.
static CONSOLE: IrqMutex<Console> = IrqMutex::new(Console {
    active: false,
    area: Area { x: 0, y: 0, width: 0, height: 0, scale: 1 },
    cols: 0,
    rows: 0,
    row: 0,
    col: 0,
    grid: [[b' '; MAX_COLS]; MAX_ROWS],
    lens: [0; MAX_ROWS],
    program_row: false,
});
/// Set by the panic handler: from then on the crash screen owns the display.
static STOPPED: AtomicBool = AtomicBool::new(false);

impl Console {
    fn cell(&self, row: usize, col: usize) -> (usize, usize) {
        let s = GLYPH * self.area.scale;
        (self.area.x + col * s, self.area.y + row * (s + self.area.scale))
    }

    /// Paint the first `cells` cells of a row with the background.
    fn blank(&self, fb: &mut Framebuffer, row: usize, cells: usize) {
        if cells > 0 {
            let (x, y) = self.cell(row, 0);
            fb.fill_rect(x, y, cells * GLYPH * self.area.scale, (GLYPH + 1) * self.area.scale, BACKGROUND);
        }
    }

    /// Draw a row from the grid, over `cells` cells (enough to cover what was there before).
    fn draw_row(&self, fb: &mut Framebuffer, row: usize, cells: usize) {
        self.blank(fb, row, cells);
        for col in 0..self.lens[row] {
            let ch = self.grid[row][col];
            if ch != b' ' {
                let (x, y) = self.cell(row, col);
                fb.draw_char(x, y, ch as char, self.area.scale, TEXT);
            }
        }
    }

    /// Everything moves up one row; the bottom row becomes empty.
    fn scroll(&mut self, fb: &mut Framebuffer) {
        let last = self.rows - 1;
        for r in 0..last {
            let (old, new) = (self.lens[r], self.lens[r + 1]);
            if old == new && self.grid[r][..old] == self.grid[r + 1][..new] {
                continue; // the same text (often two empty rows): nothing to draw
            }
            self.grid[r] = self.grid[r + 1];
            self.lens[r] = new;
            self.draw_row(fb, r, old.max(new));
        }
        self.blank(fb, last, self.lens[last]);
        self.grid[last] = [b' '; MAX_COLS];
        self.lens[last] = 0;
    }

    fn new_line(&mut self, fb: &mut Framebuffer) {
        if self.row + 1 < self.rows {
            self.row += 1;
        } else {
            self.scroll(fb);
        }
        self.col = 0;
        self.program_row = false;
    }

    /// Empty the whole console; the next text starts at the top.
    fn clear(&mut self, fb: &mut Framebuffer) {
        for row in 0..self.rows {
            self.blank(fb, row, self.lens[row]);
            self.grid[row] = [b' '; MAX_COLS];
            self.lens[row] = 0;
        }
        self.row = 0;
        self.col = 0;
        self.program_row = false;
    }

    fn put(&mut self, fb: &mut Framebuffer, c: char) {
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
        self.grid[self.row][self.col] = c as u8;
        self.col += 1;
        self.lens[self.row] = self.lens[self.row].max(self.col);
    }
}

/// Show the text in `area` of the screen, starting empty at the top.
pub fn show_in(area: Area) {
    let s = GLYPH * area.scale;
    let cols = (area.width / s).min(MAX_COLS);
    let rows = (area.height / (s + area.scale)).min(MAX_ROWS);
    let mut c = CONSOLE.lock();
    c.active = cols >= 20 && rows >= 3;
    if !c.active {
        return;
    }
    (c.area, c.cols, c.rows, c.row, c.col, c.program_row) = (area, cols, rows, 0, 0, false);
    for r in 0..MAX_ROWS {
        c.grid[r] = [b' '; MAX_COLS];
        c.lens[r] = 0;
    }
    if let Some(fb) = FB.lock().as_mut() {
        fb.fill_rect(area.x, area.y, cols * s, rows * (s + area.scale), BACKGROUND);
    }
}

/// The whole screen, with a margin; text larger on big screens.
pub fn full_screen_area(width: usize, height: usize) -> Area {
    let scale = if height >= 1000 { 2 } else { 1 };
    Area { x: 8, y: 8, width: width.saturating_sub(16), height: height.saturating_sub(16), scale }
}

struct Writer<'a>(&'a mut Console, &'a mut Framebuffer);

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

fn with(f: impl FnOnce(&mut Console, &mut Framebuffer)) {
    if STOPPED.load(Ordering::Relaxed) {
        return;
    }
    let mut console = CONSOLE.lock();
    if !console.active {
        return;
    }
    let mut fb = FB.lock();
    let Some(fb) = fb.as_mut() else { return };
    f(&mut *console, fb);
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
            let (row, col) = (c.row, c.col);
            c.grid[row][col] = b' ';
            c.lens[row] = col;
            let (x, y) = c.cell(row, col);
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
    let c = CONSOLE.lock();
    if !c.active || c.row == 0 {
        return 0;
    }
    let fb = FB.lock();
    let Some(fb) = fb.as_ref() else { return 0 };
    read_row(&c, fb, c.row - 1, out)
}

/// Every row of the console as the pixels show it, top to bottom (= oldest first), trailing
/// spaces cut.
pub fn screen_rows() -> Vec<String> {
    let c = CONSOLE.lock();
    if !c.active {
        return Vec::new();
    }
    let fb = FB.lock();
    let Some(fb) = fb.as_ref() else { return Vec::new() };
    let mut out = [0u8; MAX_COLS];
    (0..c.rows)
        .map(|row| {
            let n = read_row(&c, fb, row, &mut out);
            String::from_utf8_lossy(&out[..n]).into_owned()
        })
        .collect()
}

fn read_row(c: &Console, fb: &Framebuffer, row: usize, out: &mut [u8; MAX_COLS]) -> usize {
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
