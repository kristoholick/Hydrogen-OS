//! The session's compositor is the only process that may present pixels or
//! consume raw input. No framebuffer address is ever mapped into user space.
use crate::arch::x86_64::space;
use crate::drivers::framebuffer::FB;
use crate::sync::IrqMutex;
use crate::syscall::Error;
use crate::{proc, sched};
use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicBool, Ordering};
use hydrogen_usb::keyboard::Key;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static INPUT: IrqMutex<VecDeque<u64>> = IrqMutex::new(VecDeque::new());

pub fn enable(on: bool) {
    INPUT.lock().clear();
    ACTIVE.store(on, Ordering::Release);
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

fn push(value: u64) {
    let mut queue = INPUT.lock();
    if queue.len() == 256 {
        queue.pop_front();
    }
    queue.push_back(value);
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

// 23 = dimensions, 24 = poll event, 25 = present BGRX (pointer, xy, wh, stride in pixels).
pub fn call(number: u64, a: [u64; 6]) -> Result<i64, Error> {
    if !active()
        || proc::parent_of(sched::current_id()) != Some(proc::KERNEL)
        || proc::current_name().as_str() != "desktop"
    {
        return Err(Error::NotAllowed);
    }
    if number == 24 {
        return Ok(INPUT.lock().pop_front().unwrap_or(0) as i64);
    }
    let (width, height) = FB
        .lock()
        .as_ref()
        .map(|f| (f.width, f.height))
        .ok_or(Error::NotAllowed)?;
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
