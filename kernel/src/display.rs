//! Who may put pixels on the screen: the session's desktop, or, while that is not running, the
//! one program that has the raw keys and asked for the screen too (a game). The desktop presents
//! parts of the screen; a game shows whole pictures of any size, which are enlarged here to fit.
//! No framebuffer address is ever mapped into user space.
use crate::arch::x86_64::space;
use crate::drivers::console;
use crate::drivers::framebuffer::{FB, Rgb};
use crate::sync::IrqMutex;
use crate::syscall::Error;
use crate::input::push;
use crate::{input, proc, sched};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use hydrogen_usb::keyboard::Key;

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The program that has the raw keys has the screen as well.
static GAME: AtomicBool = AtomicBool::new(false);
/// How large its last picture came out, to know when the black around it has to be redrawn.
static SHOWN: IrqMutex<(usize, usize)> = IrqMutex::new((0, 0));
/// Largest picture, in either direction.
const PICTURE_MAX: usize = 4096;

pub fn enable(on: bool) {
    input::clear();
    ACTIVE.store(on, Ordering::Release);
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Is the calling process the session's desktop, and does it have the screen?
pub fn is_desktop() -> bool {
    active()
        && proc::parent_of(sched::current_id()) == Some(proc::KERNEL)
        && proc::current_name().as_str() == "desktop"
}

pub fn key(k: Key) {
    push(match k {
        Key::Char(c) => c as u64,
        Key::Enter => 13,
        Key::Escape => 27,
        Key::Backspace => 8,
        Key::Tab => 9,
        Key::Left => 256,
        Key::Right => 257,
        Key::Up => 258,
        Key::Down => 259,
        Key::Other(code) => 512 + code as u64,
    });
}

pub fn tab_up() {
    if active() {
        push(260);
    }
}

pub fn pointer(x: i64, y: i64, action: u8) {
    if active() {
        push((action as u64) << 32 | (y as u16 as u64) << 16 | x as u16 as u64);
    }
}

/// The largest size with the shape of a `w` x `h` picture that fits a `width` x `height` screen.
fn fit(w: usize, h: usize, width: usize, height: usize) -> (usize, usize) {
    if w * height <= h * width {
        ((w * height / h).max(1), height)
    } else {
        (width, (h * width / w).max(1))
    }
}

/// Paint everything outside a centred `w` x `h` picture black, one row per lock.
fn black_around(w: usize, h: usize, width: usize, height: usize) {
    let (left, top) = ((width - w) / 2, (height - h) / 2);
    let black = Rgb::hex(0);
    for y in 0..height {
        if let Some(fb) = FB.lock().as_mut() {
            if (top..top + h).contains(&y) {
                fb.fill_rect(0, y, left, 1, black);
                fb.fill_rect(left + w, y, width - left - w, 1, black);
            } else {
                fb.fill_rect(0, y, width, 1, black);
            }
        }
    }
}

fn screen_size() -> Result<(usize, usize), Error> {
    FB.lock().as_ref().map(|f| (f.width, f.height)).ok_or(Error::NotAllowed)
}

/// Does the caller have the screen for its pictures?
fn is_game() -> bool {
    GAME.load(Ordering::Acquire) && input::owns(sched::current_id())
}

/// The text comes back as it was, with what was written meanwhile. Also called when the program
/// ends, however it ends.
pub fn end_game() {
    if GAME.swap(false, Ordering::AcqRel) {
        console::come_back();
    }
}

/// 35 = take (1) or give back (0) the screen. Only for the program that has the raw keys, so
/// there is never more than one.
pub fn take(on: bool) -> Result<i64, Error> {
    if active() || !input::owns(sched::current_id()) {
        return Err(Error::NotAllowed);
    }
    let (width, height) = screen_size()?;
    if !on {
        end_game();
    } else if !GAME.load(Ordering::Acquire) {
        console::step_aside();
        GAME.store(true, Ordering::Release);
        *SHOWN.lock() = (0, 0);
        black_around(0, 0, width, height);
    }
    Ok(0)
}

/// 36 = show a whole picture (pointer to BGRX pixels without gaps, wh), as large as fits without
/// changing its shape. Nothing is drawn unless all of it can be read.
pub fn show(ptr: u64, size: u64) -> Result<i64, Error> {
    if !is_game() {
        return Err(Error::NotAllowed);
    }
    let (width, height) = screen_size()?;
    let (w, h) = (size as u32 as usize, (size >> 32) as usize);
    if w == 0 || h == 0 || w > PICTURE_MAX || h > PICTURE_MAX || ptr & 3 != 0 {
        return Err(Error::BadArgs);
    }
    let (out_w, out_h) = fit(w, h, width, height);
    let (left, top) = ((width - out_w) / 2, (height - out_h) / 2);
    let columns: Vec<u16> = (0..out_w).map(|x| (x * w / out_w) as u16).collect();
    let mut row: Vec<u32> = Vec::with_capacity(w);
    let mut line: Vec<u32> = alloc::vec![0; out_w];
    let mut y = 0; // of `row` in the picture
    space::read_pixels(ptr, w * h, |_, mut pixels| {
        while !pixels.is_empty() {
            let n = pixels.len().min(w - row.len());
            row.extend_from_slice(&pixels[..n]);
            pixels = &pixels[n..];
            if row.len() < w {
                break;
            }
            for (to, &from) in line.iter_mut().zip(&columns) {
                *to = row[from as usize];
            }
            // Screen rows whose place in the picture, rounded down, is this row.
            for out_y in (y * out_h).div_ceil(h)..((y + 1) * out_h).div_ceil(h) {
                if let Some(fb) = FB.lock().as_mut() {
                    fb.blit(left, top + out_y, &line);
                }
            }
            row.clear();
            y += 1;
        }
    })
    .ok_or(Error::BadAddress)?;
    let before = core::mem::replace(&mut *SHOWN.lock(), (out_w, out_h));
    if before != (out_w, out_h) {
        black_around(out_w, out_h, width, height);
    }
    Ok(0)
}

// 23 = dimensions (for a game too), 24 = poll event (33 waits for one, see `input`), 25 = present BGRX (pointer, xy, wh, stride in pixels).
pub fn call(number: u64, a: [u64; 6]) -> Result<i64, Error> {
    if !(is_desktop() || number == 23 && is_game()) {
        return Err(Error::NotAllowed);
    }
    if number == 24 {
        return input::call(33, 0);
    }
    let (width, height) = screen_size()?;
    if number == 23 {
        return Ok(((height << 32) | width) as i64);
    }
    let pair = |v: u64| (v as u32 as usize, (v >> 32) as usize);
    let (x, y) = pair(a[1]);
    let (w, h) = pair(a[2]);
    let stride = a[3] as usize;
    if w == 0
        || h == 0
        || x + w > width
        || y + h > height
        || stride < w
        || stride > width
        || a[0] & 3 != 0
    {
        return Err(Error::BadArgs);
    }
    // Validate the entire source before drawing. The process is single-threaded.
    // Only lock the device for one page at a time, even on uncached hardware.
    space::read_pixels(a[0], (h - 1) * stride + w, |mut offset, mut pixels| {
        let mut guard = FB.lock();
        let fb = guard.as_mut().unwrap();
        while !pixels.is_empty() {
            let col = offset % stride;
            let n = pixels.len().min(stride - col);
            if col < w {
                fb.blit(x + col, y + offset / stride, &pixels[..n.min(w - col)]);
            }
            pixels = &pixels[n..];
            offset += n;
        }
    })
    .ok_or(Error::BadAddress)?;
    Ok(0)
}
