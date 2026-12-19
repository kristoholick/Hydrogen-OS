//! Linear framebuffer handed over by the bootloader (UEFI GOP), plus tiny 2D helpers.
//! Phase 6 replaces the drawing code with the real compositor.

use crate::sync::IrqMutex;
use font8x8::legacy::BASIC_LEGACY;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const fn hex(v: u32) -> Self {
        Self((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    pub fn mix(self, other: Rgb, t_256: u32) -> Rgb {
        let m = |a: u8, b: u8| ((a as u32 * (256 - t_256) + b as u32 * t_256) >> 8) as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }
}

pub struct Framebuffer {
    base: *mut u8,
    pub width: usize,
    pub height: usize,
    pitch: usize,
    shifts: (u8, u8, u8),
}

// SAFETY: the framebuffer memory is a plain MMIO/RAM region with no thread affinity;
// all access goes through the `FB` mutex.
unsafe impl Send for Framebuffer {}

/// The character whose 8x8 pattern this is, if any.
pub fn glyph_of(bits: &[u8; 8]) -> Option<u8> {
    (32u8..127).find(|&c| BASIC_LEGACY[c as usize] == *bits)
}

pub static FB: IrqMutex<Option<Framebuffer>> = IrqMutex::new(None);

/// Test build `slow-screen` only: make drawing as slow as on the owner's desktop with uncached
/// screen memory. From a photo of its boot, each new line (a full redraw of the screen) blocked
/// the clock for about 55 ms; at QEMU's 1280 x 800 a full redraw writes about 1 million pixels,
/// so each pixel write waits about 55 ns. Shows code that keeps interrupts off while drawing.
#[inline]
fn slow_screen(pixels: usize) {
    #[cfg(feature = "slow-screen")]
    {
        // SAFETY: reading the time-stamp counter has no side effects.
        let start = unsafe { core::arch::x86_64::_rdtsc() };
        let cycles = pixels as u64 * 165; // 55 ns at 3 GHz
        // SAFETY: as above.
        while unsafe { core::arch::x86_64::_rdtsc() } - start < cycles {}
    }
    let _ = pixels;
}

impl Framebuffer {
    /// # Safety
    /// `base` must point to a mapped, writable framebuffer of at least `pitch * height`
    /// bytes in 32-bpp format, valid for the rest of the kernel's life.
    pub unsafe fn new(base: *mut u8, width: usize, height: usize, pitch: usize, shifts: (u8, u8, u8)) -> Self {
        Self { base, width, height, pitch, shifts }
    }

    #[inline]
    fn encode(&self, c: Rgb) -> u32 {
        ((c.0 as u32) << self.shifts.0) | ((c.1 as u32) << self.shifts.1) | ((c.2 as u32) << self.shifts.2)
    }

    #[inline]
    pub fn put(&mut self, x: usize, y: usize, c: Rgb) {
        if x >= self.width || y >= self.height {
            return;
        }
        let px = self.encode(c);
        // SAFETY: x < width and y < height, so the 4-byte write lies inside the
        // `pitch * height` region guaranteed by `new`.
        unsafe { (self.base.add(y * self.pitch + x * 4) as *mut u32).write_volatile(px) };
        slow_screen(1);
    }

    /// The colour at (x, y), as far as the pixel format holds it.
    pub fn get(&self, x: usize, y: usize) -> Option<Rgb> {
        if x >= self.width || y >= self.height {
            return None;
        }
        // SAFETY: as in `put`.
        let px = unsafe { (self.base.add(y * self.pitch + x * 4) as *const u32).read_volatile() };
        let ch = |s: u8| (px >> s) as u8;
        Some(Rgb(ch(self.shifts.0), ch(self.shifts.1), ch(self.shifts.2)))
    }

    /// Clipped to the screen once, then written row by row, left to right (writes in address
    /// order are what write-combining memory gathers best).
    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: Rgb) {
        let (x_end, y_end) = (x.saturating_add(w).min(self.width), y.saturating_add(h).min(self.height));
        if x >= x_end || y >= y_end {
            return;
        }
        let px = self.encode(c);
        for yy in y..y_end {
            // SAFETY: x < x_end <= width and yy < height, so the row's pixels x..x_end lie inside
            // the `pitch * height` region guaranteed by `new`.
            let row = unsafe { self.base.add(yy * self.pitch + x * 4) as *mut u32 };
            for i in 0..x_end - x {
                // SAFETY: i < x_end - x, see above.
                unsafe { row.add(i).write_volatile(px) };
            }
            slow_screen(x_end - x);
        }
    }

    /// One row from the compositor, in little-endian BGRX format.
    pub fn blit(&mut self, x: usize, y: usize, pixels: &[u32]) {
        if y >= self.height || x >= self.width || pixels.len() > self.width - x { return; }
        if self.shifts == (16, 8, 0) {
            // SAFETY: destination is within one checked row, source is a disjoint
            // readable slice. The ABI keeps DF clear. The MMIO writes are observable.
            unsafe {
                core::arch::asm!("rep movsd",
                    inout("rdi") self.base.add(y * self.pitch + x * 4) => _,
                    inout("rsi") pixels.as_ptr() => _,
                    inout("rcx") pixels.len() => _,
                    options(nostack, preserves_flags));
            }
        } else {
            for (i, color) in pixels.iter().enumerate() {
                self.put(x + i, y, Rgb::hex(*color));
            }
        }
    }

    /// Vertical gradient over the whole screen.
    pub fn gradient(&mut self, top: Rgb, bottom: Rgb) {
        for y in 0..self.height {
            let c = top.mix(bottom, (y * 256 / self.height.max(1)) as u32);
            self.fill_rect(0, y, self.width, 1, c);
        }
    }

    pub fn hline(&mut self, x: usize, y: usize, w: usize, c: Rgb) {
        self.fill_rect(x, y, w, 1, c);
    }

    pub fn vline(&mut self, x: usize, y: usize, h: usize, c: Rgb) {
        self.fill_rect(x, y, 1, h, c);
    }

    /// Hairline that fades out towards both ends (the Keep's divider style).
    pub fn fade_line(&mut self, x: usize, y: usize, w: usize, c: Rgb, bg: Rgb) {
        for i in 0..w {
            let d = (i as i64 - w as i64 / 2).unsigned_abs() as u32;
            let t = (d * 256 / (w as u32 / 2).max(1)).min(256);
            self.put(x + i, y, c.mix(bg, t));
        }
    }

    /// Small filled diamond centred on (cx, cy).
    pub fn diamond(&mut self, cx: usize, cy: usize, r: usize, c: Rgb) {
        for dy in 0..=r {
            let half = r - dy;
            self.hline(cx - half, cy - dy, half * 2 + 1, c);
            self.hline(cx - half, cy + dy, half * 2 + 1, c);
        }
    }

    pub fn draw_char(&mut self, x: usize, y: usize, ch: char, scale: usize, c: Rgb) {
        let idx = if (ch as u32) < 128 { ch as usize } else { b'?' as usize };
        for (row, bits) in BASIC_LEGACY[idx].iter().enumerate() {
            for col in 0..8 {
                if bits & (1 << col) != 0 {
                    self.fill_rect(x + col * scale, y + row * scale, scale, scale, c);
                }
            }
        }
    }

    pub fn draw_text(&mut self, x: usize, y: usize, s: &str, scale: usize, c: Rgb) {
        for (i, ch) in s.chars().enumerate() {
            self.draw_char(x + i * 8 * scale, y, ch, scale, c);
        }
    }

    pub fn text_width(s: &str, scale: usize) -> usize {
        s.chars().count() * 8 * scale
    }

    pub fn draw_text_centered(&mut self, y: usize, s: &str, scale: usize, c: Rgb) {
        let w = Self::text_width(s, scale);
        self.draw_text(self.width.saturating_sub(w) / 2, y, s, scale, c);
    }
}
