//! A small ship among the stars: the first program that draws the whole screen, with its frame
//! rate in the corner. Arrow keys or WASD steer, Shift goes faster, Esc ends it.
//!
//! `stars` shows 60 pictures a second. `stars fast` shows as many as it can, `stars 640 400`
//! draws larger pictures.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use libhydrogen::display::Screen;
use libhydrogen::input::{Keys, code};
use libhydrogen::{println, screenln, sys, uptime_ms, wait_until};

libhydrogen::entry!(main);

const FPS: u64 = 60;
/// Positions are counted in 256ths of a pixel.
const ONE: i32 = 256;
/// 3 x 5 pixels each, the top row in the highest bits.
const DIGITS: [u16; 10] =
    [0b111_101_101_101_111, 0b010_110_010_010_111, 0b111_001_111_100_111, 0b111_001_111_001_111, 0b101_101_111_001_001,
     0b111_100_111_001_111, 0b111_100_111_101_111, 0b111_001_010_010_010, 0b111_101_111_101_111, 0b111_101_111_001_111];
/// The ship, seen from above, flying right. `#` hull, `o` window, `=` wing.
const SHIP: [&str; 11] = [
    "===         ",
    " ====       ",
    "  =====     ",
    " #######    ",
    "#########o  ",
    "#########oo#",
    "#########o  ",
    " #######    ",
    "  =====     ",
    " ====       ",
    "===         ",
];

struct Picture {
    w: i32,
    h: i32,
    px: Vec<u32>,
}

impl Picture {
    fn dot(&mut self, x: i32, y: i32, color: u32) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.px[(y * self.w + x) as usize] = color;
        }
    }

    /// A lit ball: brighter towards the upper left, dark at the far edge.
    fn planet(&mut self, cx: i32, cy: i32, r: i32) {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy >= r * r {
                    continue;
                }
                let light = (r * 5 / 4 - (dx + dy) * 3 / 4).clamp(r / 6, r * 2) as u32 * 110 / r as u32;
                let band = if (dy + r + dx / 6) / 7 % 2 == 0 { 12 } else { 0 };
                let shade = |full: u32| (full * light / 220).min(255);
                self.dot(cx + dx, cy + dy, shade(200 + band) << 16 | shade(120 + band) << 8 | shade(90));
            }
        }
    }

    fn number(&mut self, x: i32, y: i32, value: u64) {
        let mut digits = [0; 6];
        let (mut n, mut value) = (0, value.min(999_999));
        while n == 0 || value > 0 {
            digits[n] = value as usize % 10;
            value /= 10;
            n += 1;
        }
        for (place, &d) in digits[..n].iter().rev().enumerate() {
            for bit in 0..15 {
                if DIGITS[d] >> (14 - bit) & 1 != 0 {
                    self.dot(x + place as i32 * 4 + bit % 3, y + bit / 3, 0xf0d890);
                }
            }
        }
    }
}

struct Star {
    x: i32,
    y: i32,
    /// 1 = far away, 3 = near.
    near: i32,
}

/// Numbers that look random (xorshift), the same in every run.
struct Dice(u32);

impl Dice {
    fn below(&mut self, n: i32) -> i32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 % n as u32) as i32
    }
}

fn main() -> i32 {
    let args: Vec<&str> = libhydrogen::args().skip(1).collect();
    let fast = args.contains(&"fast");
    let sizes: Vec<i32> = args.iter().filter_map(|a| a.parse().ok()).collect();
    let (w, h) = match sizes[..] {
        [] => (320, 200),
        [w, h] if (64..=1920).contains(&w) && (64..=1200).contains(&h) => (w, h),
        _ => {
            screenln!("stars: use it as: stars [fast] [width height], from 64 64 to 1920 1200");
            return 1;
        }
    };
    let keys = match Keys::take() {
        Ok(k) => k,
        Err(sys::BUSY) => {
            screenln!("stars: another program is using the keyboard");
            return 1;
        }
        Err(e) => {
            screenln!("stars: no raw keys here ({})", e);
            return 1;
        }
    };
    let screen = match Screen::take(&keys) {
        Ok(s) => s,
        Err(e) => {
            screenln!("stars: cannot have the screen ({})", e);
            return 1;
        }
    };

    let mut dice = Dice(0x5eed_1234);
    let mut stars: Vec<Star> =
        (0..w * h / 400).map(|i| Star { x: dice.below(w) * ONE, y: dice.below(h), near: 1 + i % 3 }).collect();
    let mut picture = Picture { w, h, px: vec![0; (w * h) as usize] };
    let (mut x, mut y, mut vx, mut vy) = (w / 4 * ONE, h / 2 * ONE, 0, 0);
    let mut held = [false; 256];
    let start = uptime_ms();
    // When the next picture is due, in 60ths of a millisecond, so that 60 of them take exactly a second.
    let mut due = start * FPS;
    // The pictures shown so far, the longest time between two; the same for the running second.
    let (mut shown, mut longest, mut rate) = (0u64, 0, 0);
    let (mut second, mut in_second, mut longest_now, mut last) = (start, 0, 0, start);
    'flying: loop {
        while let Ok(Some(e)) = keys.next(0) {
            held[e.code as usize] = e.down;
            if e.down && e.code == code::ESCAPE {
                break 'flying;
            }
        }
        let any = |codes: [u8; 2]| codes.iter().any(|&c| held[c as usize]) as i32;
        const W: u8 = code::A + 22;
        const S: u8 = code::A + 18;
        const D: u8 = code::A + 3;
        let push = if any([code::LEFT_SHIFT, code::RIGHT_SHIFT]) != 0 { 40 } else { 20 };
        vx += (any([code::RIGHT, D]) - any([code::LEFT, code::A])) * push - vx / 16;
        vy += (any([code::DOWN, S]) - any([code::UP, W])) * push - vy / 16;
        x = (x + vx).clamp(8 * ONE, (w - 8) * ONE);
        y = (y + vy).clamp(8 * ONE, (h - 8) * ONE);

        for (row, line) in picture.px.chunks_exact_mut(w as usize).enumerate() {
            line.fill(0x04040c + (row as i32 * 20 / h) as u32 * 0x01_00_01);
        }
        for s in &mut stars {
            s.x -= s.near * (60 + vx / 8).max(20);
            if s.x < 0 {
                (s.x, s.y) = (w * ONE - 1, dice.below(h));
            }
            for tail in 0..s.near {
                picture.dot(s.x / ONE + tail, s.y, [0x505868, 0x9098b0, 0xf0f0ff][s.near as usize - 1]);
            }
        }
        picture.planet(w * 3 / 4 - x / ONE / 16, h / 3 - y / ONE / 16, h / 6);
        let (left, top) = (x / ONE - 6, y / ONE - 5);
        for (dy, line) in SHIP.iter().enumerate() {
            for (dx, c) in line.bytes().enumerate() {
                let color = match c {
                    b'#' => 0xc8ccd8,
                    b'=' => 0xb04038,
                    b'o' => 0x60c8f0,
                    _ => continue,
                };
                picture.dot(left + dx as i32, top + dy as i32, color);
            }
        }
        for flame in 0..4 + dice.below(4) + vx.max(0) / 80 {
            for dy in -1..=1 {
                if dy == 0 || flame < 3 {
                    picture.dot(left - 1 - flame, top + 5 + dy, if flame < 3 { 0xffe080 } else { 0xe06020 });
                }
            }
        }
        picture.number(4, 4, rate);

        if !fast {
            due += 1000;
            let now = uptime_ms() * FPS;
            if now > due + 100 * FPS {
                due = now; // far behind: go on from here instead of rushing to catch up
            }
            wait_until(due.div_ceil(FPS));
        }
        if let Err(e) = screen.show(&picture.px, w as usize, h as usize) {
            drop(screen);
            screenln!("stars: cannot show the picture ({})", e);
            return 1;
        }
        let now = uptime_ms();
        shown += 1;
        in_second += 1;
        longest_now = longest_now.max(now - last);
        last = now;
        if now - second >= 1000 {
            rate = in_second * 1000 / (now - second);
            println!("stars: {} pictures in {} ms, longest wait {} ms", in_second, now - second, longest_now);
            longest = longest.max(longest_now);
            (second, in_second, longest_now) = (now, 0, 0);
        }
    }
    let ms = (last - start).max(1);
    drop(screen);
    let tenths = shown * 10_000 / ms;
    screenln!("stars: {} pictures in {}.{} seconds, {}.{} a second, longest wait {} ms", shown, ms / 1000,
        ms % 1000 / 100, tenths / 10, tenths % 10, longest.max(longest_now));
    0
}
