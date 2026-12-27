use alloc::{format, vec, vec::Vec};
use core::sync::atomic::{AtomicUsize, Ordering};
use libhydrogen::{fs, println, sys, uptime_ms};

// Select once before decoding the first layer. Standalone images have
// just the primary pack. All packs share the three fonts.
static PACK: AtomicUsize = AtomicUsize::new(0);
const PREFIX: [&str; 3] = ["", "1280x800/", "1920x1080/"];
pub fn select_pack(w: usize, h: usize) {
    let index = match (w, h) {
        (1280, 800) => 1,
        (1920, 1080) => 2,
        _ => return,
    };
    if fs::info(&format!("/boot/ui/{}hits", PREFIX[index])).is_ok() {
        PACK.store(index, Ordering::Relaxed);
    }
}

pub fn load(name: &str) -> Vec<u8> {
    let prefix = match name {
        "sans" | "serif" | "title" => "",
        _ => PREFIX[PACK.load(Ordering::Relaxed)],
    };
    let mut f = fs::File::open(&format!("/boot/ui/{prefix}{name}"), fs::READ)
        .expect("missing desktop asset");
    let size = f.info().unwrap().size as usize;
    assert!(size <= 16 * 1024 * 1024);
    let mut data = vec![0; size];
    let mut at = 0;
    while at < size {
        let n = f.read(&mut data[at..]).unwrap();
        assert!(n > 0);
        at += n;
    }
    data
}

fn pair(x: usize, y: usize) -> u64 {
    (y as u64) << 32 | x as u64
}
pub fn dimensions() -> (usize, usize) {
    // SAFETY: both display queries return integers only.
    let v = unsafe { sys::call(23, 0, 0) };
    assert!(v > 0);
    (v as u32 as usize, (v >> 32) as usize)
}
/// The next key or pointer event, waiting up to `ms` milliseconds for it. 0 if none came.
pub fn event(ms: u64) -> u64 {
    // SAFETY: waiting never takes a pointer.
    let n = unsafe { sys::call(33, ms, 0) };
    assert!(n >= 0);
    n as u64
}

#[derive(Clone)]
pub struct Surface {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Surface {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            px: vec![0; w * h],
        }
    }
    pub fn layer(&mut self, name: &str) {
        let file = load(name);
        let x = u16::from_le_bytes([file[0], file[1]]) as usize;
        let y = u16::from_le_bytes([file[2], file[3]]) as usize;
        let header = qoi::decode_header(&file[4..]).unwrap();
        let (w, h) = (header.width as usize, header.height as usize);
        assert!(x + w <= self.w && y + h <= self.h && header.channels == qoi::Channels::Rgba);
        let (_, pixels) = qoi::decode_to_vec(&file[4..]).unwrap();
        for (row, src) in pixels.chunks_exact(w * 4).enumerate() {
            let p = (y + row) * self.w + x;
            for (dst, bytes) in self.px[p..p + w].iter_mut().zip(src.as_chunks::<4>().0) {
                if bytes[3] != 0 {
                    *dst = u32::from_le_bytes(*bytes);
                }
            }
        }
    }
    pub fn layers(&mut self, names: &[&str]) {
        for name in names {
            self.layer(name);
        }
    }
    pub fn present(&self, x: usize, y: usize, w: usize, h: usize) {
        assert!(x + w <= self.w && y + h <= self.h);
        let ptr = self.px[y * self.w + x..].as_ptr();
        // SAFETY: the checked rectangle is readable for the duration of the copy;
        // the kernel can only read it and does not keep the pointer.
        let result = unsafe { sys::call4(25, ptr as u64, pair(x, y), pair(w, h), self.w as u64) };
        assert_eq!(result, 0);
    }
    pub fn full(&self) {
        self.present(0, 0, self.w, self.h);
    }
    // Keep a shadow of the last presented frame. Submit only changed spans,
    // coalescing rows into bands so pointer moves don't copy the whole screen.
    pub fn damage(&self, front: &mut Self) {
        for top in (0..self.h).step_by(32) {
            let bottom = (top + 32).min(self.h);
            let (mut left, mut right) = (self.w, 0);
            for y in top..bottom {
                let row = y * self.w..(y + 1) * self.w;
                let a = &self.px[row.clone()];
                let b = &mut front.px[row];
                if a == b {
                    continue;
                }
                let start = a.iter().zip(&*b).position(|(p, q)| p != q).unwrap();
                let end = a.iter().zip(&*b).rposition(|(p, q)| p != q).unwrap() + 1;
                b[start..end].copy_from_slice(&a[start..end]);
                left = left.min(start);
                right = right.max(end);
            }
            if right > left {
                self.present(left, top, right - left, bottom - top);
            }
        }
    }
    pub fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        let end = self.w.min(x + w);
        if end <= x {
            return;
        }
        for j in y..self.h.min(y + h) {
            self.px[j * self.w + x..j * self.w + end].fill(color | 0xff000000);
        }
    }
    // The cursor lives only on the front buffer. Ordinary motion restores and
    // replaces two tiny rectangles without decoding layers or drawing text.
    pub fn restore_cursor(&mut self, clean: &Self, x: usize, y: usize) {
        let width = 12.min(self.w - x);
        let height = 18.min(self.h - y);
        for j in y..y + height {
            let start = j * self.w + x;
            self.px[start..start + width].copy_from_slice(&clean.px[start..start + width]);
        }
        self.present(x, y, width, height);
    }
    pub fn cursor(&mut self, x: usize, y: usize) {
        for i in 0..18 {
            let w = if i < 12 { 1 + i * 3 / 4 } else { 18 - i };
            self.rect(x, y + i, w + 2, 1, 0x151319);
            if i > 0 && i < 17 {
                self.rect(x + 1, y + i, w, 1, 0xf7f2e8);
            }
        }
        self.present(x, y, 12.min(self.w - x), 18.min(self.h - y));
    }
    // Strided presentation can read the two visible slices in place. This
    // eliminates a third framebuffer and the per-frame staging copy.
    fn strip(&self, source: usize, dest: usize, width: usize) {
        if width == 0 {
            return;
        }
        assert!(source + width <= self.w && dest + width <= self.w);
        let ptr = self.px[source..].as_ptr();
        // SAFETY: each row has at least width readable pixels at source.
        // The kernel reads synchronously and never retains the pointer.
        let rc = unsafe {
            sys::call4(
                25,
                ptr as u64,
                pair(dest, 0),
                pair(width, self.h),
                self.w as u64,
            )
        };
        assert_eq!(rc, 0);
    }
    pub fn slide(&mut self, to: &Self, forward: bool) {
        let (w, h) = (self.w, self.h);
        assert_eq!((w, h), (to.w, to.h));
        let start = uptime_ms();
        let mut worst = 0;
        let mut first = 0;
        // 26 distinct submissions, cubic ease-out. Time from the first copy
        // through the final framebuffer write, including the pacing delays.
        const FRAMES: usize = 26;
        for frame in 1..=FRAMES {
            while uptime_ms() - start < (frame as u64 - 1) * 16 {
                core::hint::spin_loop();
            }
            let begin = uptime_ms();
            let remain = FRAMES - frame;
            let distance =
                w - w * remain * remain * (2 * FRAMES - remain) / (FRAMES * FRAMES * FRAMES);
            let (a, b, cut) = if forward {
                (&*self, to, distance)
            } else {
                (to, &*self, w - distance)
            };
            a.strip(cut, 0, w - cut);
            b.strip(0, w - cut, cut);
            if frame == 1 {
                first = uptime_ms();
            }
            worst = worst.max(uptime_ms() - begin);
        }
        // Keep the clean back surface for cursor restoration after a switch.
        self.px.copy_from_slice(&to.px);
        let elapsed = uptime_ms() - start;
        println!(
            "slide {w}x{h} frames={FRAMES} elapsed_ms={elapsed} worst_copy_ms={worst} fps={}",
            (FRAMES as u64 - 1) * 1000 / (uptime_ms() - first).max(1)
        );
    }
}
