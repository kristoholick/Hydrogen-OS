//! Text on the screen: the kernel log, and programs' text (the shell). A real PC has no serial
//! window to look at.
//!
//! Lines are written one below the other; when the bottom is reached everything moves up one row,
//! like any terminal. The characters are kept in a grid in memory. Moving up only changes the
//! grid and marks the rows that changed; they are then redrawn **one row at a time**, with the
//! lock (and so interrupts) released in between. On a real PC drawing is slow, writing to the
//! graphics card, and redrawing a whole screen in one go kept the timer blocked for tens of
//! milliseconds (seen on the owner's desktop, 2026-12-11). The screen's memory is only written,
//! never read back, except by the self-tests.

use super::framebuffer::{FB, Framebuffer, Rgb};
use crate::sync::IrqMutex;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

const GLYPH: usize = 8;
/// A tab moves on to the next multiple of this many columns.
const TAB: usize = 8;
const MAX_COLS: usize = 256;
/// Enough for 2160 lines at scale 2 (120 rows).
const MAX_ROWS: usize = 160;
const BACKGROUND: Rgb = Rgb::hex(0x070709);
/// Text dirty flags cannot describe a graphical desktop. Erase the whole surface
/// when switching back to the shell, releasing the interrupt lock between rows.
pub fn reclaim() {
    let Some((w,h)) = FB.lock().as_ref().map(|fb| (fb.width, fb.height)) else { return };
    for y in 0..h {
        if let Some(fb) = FB.lock().as_mut() {
            fb.fill_rect(0, y, w, 1, BACKGROUND);
        }
    }
    show_in(full_screen_area(w, h));
}

/// A game takes the screen: stop drawing, but keep the text.
pub fn step_aside() {
    CONSOLE.lock().away = true;
}

/// The game is over: all text again, with what was written meanwhile.
pub fn come_back() {
    let size = FB.lock().as_ref().map(|fb| (fb.width, fb.height));
    let Some((w, h)) = size else { return };
    for y in 0..h {
        if let Some(fb) = FB.lock().as_mut() {
            fb.fill_rect(0, y, w, 1, BACKGROUND);
        }
    }
    {
        let mut c = CONSOLE.lock();
        c.away = false;
        for row in 0..MAX_ROWS {
            c.drawn[row] = 0;
            c.dirty[row] = c.lens[row] > 0;
        }
    }
    flush();
}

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
    /// What each row should show; `lens` says how many cells of it may hold something.
    grid: [[u8; MAX_COLS]; MAX_ROWS],
    lens: [usize; MAX_ROWS],
    /// Rows whose pixels don't match the grid yet, and how many cells of each row may have
    /// something drawn on the screen right now.
    dirty: [bool; MAX_ROWS],
    drawn: [usize; MAX_ROWS],
    /// The current row holds a program's text (which need not end with a newline).
    program_row: bool,
    /// The row continues the one above it, because the text was too long for one row.
    continued: [bool; MAX_ROWS],
    /// A game has the screen: text goes into the grid only, and is drawn when it is back.
    away: bool,
}

/// A static, not built on a stack: the grids are 40 KiB.
static CONSOLE: IrqMutex<Console> = IrqMutex::new(Console {
    active: false,
    area: Area { x: 0, y: 0, width: 0, height: 0, scale: 1 },
    cols: 0,
    rows: 0,
    row: 0,
    col: 0,
    grid: [[b' '; MAX_COLS]; MAX_ROWS],
    lens: [0; MAX_ROWS],
    dirty: [false; MAX_ROWS],
    drawn: [0; MAX_ROWS],
    program_row: false,
    continued: [false; MAX_ROWS],
    away: false,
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

    /// Make a row's pixels match the grid.
    fn draw_row(&mut self, fb: &mut Framebuffer, row: usize) {
        self.blank(fb, row, self.drawn[row].max(self.lens[row]));
        for col in 0..self.lens[row] {
            let ch = self.grid[row][col];
            if ch != b' ' {
                let (x, y) = self.cell(row, col);
                fb.draw_char(x, y, ch as char, self.area.scale, TEXT);
            }
        }
        self.drawn[row] = self.lens[row];
        self.dirty[row] = false;
    }

    /// Everything moves up one row; the bottom row becomes empty. Only the grid changes here;
    /// rows that now differ are marked for `flush`.
    fn scroll(&mut self) {
        let last = self.rows - 1;
        for r in 0..last {
            let (old, new) = (self.lens[r], self.lens[r + 1]);
            if old != new || self.grid[r][..old] != self.grid[r + 1][..new] {
                self.grid[r] = self.grid[r + 1];
                self.lens[r] = new;
                self.dirty[r] = true;
            }
            self.continued[r] = self.continued[r + 1];
        }
        self.grid[last] = [b' '; MAX_COLS];
        self.lens[last] = 0;
        self.dirty[last] |= self.drawn[last] > 0;
    }

    fn new_line(&mut self) {
        if self.row + 1 < self.rows {
            self.row += 1;
        } else {
            self.scroll();
        }
        self.col = 0;
        self.program_row = false;
        self.continued[self.row] = false;
    }

    /// Empty the whole console; the next text starts at the top.
    fn clear(&mut self) {
        for row in 0..self.rows {
            self.grid[row] = [b' '; MAX_COLS];
            self.lens[row] = 0;
            self.dirty[row] |= self.drawn[row] > 0;
            self.continued[row] = false;
        }
        self.row = 0;
        self.col = 0;
        self.program_row = false;
    }

    fn put(&mut self, fb: &mut Framebuffer, c: char) {
        match c {
            '\n' => return self.new_line(),
            '\r' => return,
            '\t' => {
                for _ in 0..TAB - self.col % TAB {
                    self.put(fb, ' ');
                }
                return;
            }
            _ => {}
        }
        if self.col == self.cols {
            self.new_line();
            self.continued[self.row] = true;
        }
        let c = if c.is_ascii() && !c.is_ascii_control() { c } else { '?' };
        let (row, col) = (self.row, self.col);
        self.grid[row][col] = c as u8;
        self.col += 1;
        self.lens[row] = self.lens[row].max(self.col);
        if self.away {
            return;
        }
        let (x, y) = self.cell(row, col);
        fb.draw_char(x, y, c, self.area.scale, TEXT);
        self.drawn[row] = self.drawn[row].max(self.col);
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
        c.dirty[r] = false;
        c.drawn[r] = 0;
        c.continued[r] = false;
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
            c.new_line();
        }
        let _ = fmt::Write::write_fmt(&mut Writer(c, fb), args);
    });
    flush();
}

/// Runs `f` with the console and the screen locked (interrupts off): keep it short. Does nothing
/// while the desktop has the screen: messages would be drawn across it (`reclaim` starts the
/// console afresh afterwards; the serial log has everything).
fn with<R>(f: impl FnOnce(&mut Console, &mut Framebuffer) -> R) -> Option<R> {
    if STOPPED.load(Ordering::Relaxed) || crate::display::active() {
        return None;
    }
    let mut console = CONSOLE.lock();
    if !console.active {
        return None;
    }
    let mut fb = FB.lock();
    let fb = fb.as_mut()?;
    Some(f(&mut *console, fb))
}

/// Redraw the rows marked as changed, one row per lock, so interrupts get through in between.
/// Whoever prints next also helps; rows changed meanwhile are simply drawn too.
fn flush() {
    while with(|c, fb| match (0..c.rows).find(|&r| c.dirty[r] && !c.away) {
        Some(r) => {
            c.draw_row(fb, r);
            true
        }
        None => false,
    }) == Some(true)
    {}
}

/// A program's text, as it is (no tag, need not end with a newline). Form feed (`\x0c`) clears
/// the console; other control characters than newline show as `?`.
pub fn print_program(text: &str) {
    with(|c, fb| {
        for ch in text.chars() {
            if ch == '\x0c' {
                c.clear();
                continue;
            }
            c.put(fb, ch);
            c.program_row = true;
        }
    });
    flush();
}

/// Take back the last character (backspace while typing), also across the end of a row.
pub fn erase_last() {
    with(|c, fb| {
        if c.col == 0 && c.continued[c.row] && c.row > 0 {
            c.continued[c.row] = false;
            c.row -= 1;
            c.col = c.cols;
        }
        if c.col > 0 {
            c.col -= 1;
            let (row, col) = (c.row, c.col);
            c.grid[row][col] = b' ';
            c.lens[row] = col;
            if c.away {
                return;
            }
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

/// How fast this screen is: redraws every row (the same text again, so nothing visibly changes)
/// and returns (rows, total microseconds, longest single row in microseconds). For the boot log,
/// so a photo of a real PC's screen tells how fast its graphics memory is.
pub fn measure(tsc_per_ms: u64) -> Option<(usize, u64, u64)> {
    let rows = with(|c, _| c.rows)?;
    let us = |cycles: u64| cycles * 1000 / tsc_per_ms.max(1);
    let (mut total, mut longest) = (0, 0);
    for r in 0..rows {
        // SAFETY (rdtsc): reading the time-stamp counter has no side effects.
        let t0 = unsafe { core::arch::x86_64::_rdtsc() };
        with(|c, fb| {
            c.drawn[r] = c.cols; // blank the whole row, the slowest case
            c.draw_row(fb, r);
        })?;
        // SAFETY: as above.
        let cycles = unsafe { core::arch::x86_64::_rdtsc() } - t0;
        total += cycles;
        longest = longest.max(cycles);
    }
    Some((rows, us(total), us(longest)))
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
