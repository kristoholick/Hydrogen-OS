//! Tiny runtime for Hydrogen programs: start-up, system calls, printing, memory (`alloc` works:
//! `Vec`, `String`, `Box`, `BTreeMap`), files (`fs`), the screen and typed lines (`console`).
//!
//! ```ignore
//! #![no_std]
//! #![no_main]
//! libhydrogen::entry!(main);
//! fn main() -> i32 { libhydrogen::println!("hi"); 0 }
//! ```

#![no_std]

use core::fmt;

extern crate alloc;

pub mod console;
pub mod fs;
mod heap;
use core::sync::atomic::{AtomicU64, Ordering};

pub mod sys {
    //! Raw system calls. What they do: `kernel/src/syscall/mod.rs`.

    pub const LOG: u64 = 0;
    pub const EXIT: u64 = 1;
    pub const YIELD: u64 = 2;
    pub const SLEEP: u64 = 3;
    pub const GETPID: u64 = 4;
    pub const UPTIME_MS: u64 = 5;
    pub const MEMORY_MAP: u64 = 6;
    pub const MEMORY_UNMAP: u64 = 7;
    pub const MEMORY_IN_USE: u64 = 8;
    pub const OPEN: u64 = 9;
    pub const CLOSE: u64 = 10;
    pub const READ: u64 = 11;
    pub const WRITE: u64 = 12;
    pub const SEEK: u64 = 13;
    pub const LIST: u64 = 14;
    pub const INFO: u64 = 15;
    pub const SCREEN_WRITE: u64 = 16;
    pub const READ_LINE: u64 = 17;

    pub const NO_SUCH_CALL: i64 = -1;
    pub const BAD_ADDRESS: i64 = -2;
    pub const TOO_LONG: i64 = -3;
    pub const NO_MEMORY: i64 = -4;
    pub const OVER_LIMIT: i64 = -5;
    pub const NOT_FOUND: i64 = -6;
    pub const NOT_A_DIR: i64 = -7;
    pub const IS_A_DIR: i64 = -8;
    pub const BAD_PATH: i64 = -9;
    pub const BAD_HANDLE: i64 = -10;
    pub const NO_SPACE: i64 = -11;
    pub const TOO_MANY_OPEN: i64 = -12;
    pub const NOT_ALLOWED: i64 = -13;
    pub const BAD_FLAGS: i64 = -14;
    pub const BUSY: i64 = -15;

    /// Any system call with up to two arguments.
    ///
    /// # Safety
    /// As for `call4`.
    pub unsafe fn call(number: u64, a: u64, b: u64) -> i64 {
        // SAFETY: passed on to the caller.
        unsafe { call4(number, a, b, 0, 0) }
    }

    /// A system call that never writes into this program's memory nor takes any away.
    pub(crate) fn plain(number: u64, a: u64, b: u64) -> i64 {
        debug_assert!(!matches!(number, READ | LIST | INFO | READ_LINE | MEMORY_UNMAP));
        // SAFETY: such a call only reads memory (the kernel checks the addresses).
        unsafe { call4(number, a, b, 0, 0) }
    }

    /// Any system call with up to four arguments. The kernel checks every address it is given.
    ///
    /// # Safety
    /// `READ`, `LIST`, `INFO` and `READ_LINE` write into the buffer they are given and `MEMORY_UNMAP` takes
    /// pages away: no Rust value may live there (the safe wrappers in `fs` and `memory` take
    /// care of this). Other calls only read memory.
    pub unsafe fn call4(number: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
        let result: i64;
        // SAFETY: `syscall` overwrites only rax, rcx and r11, all declared here; memory may be
        // read and written (no `nomem`/`readonly`), so the compiler keeps buffers up to date.
        unsafe {
            core::arch::asm!(
                "syscall",
                inlateout("rax") number => result,
                in("rdi") a,
                in("rsi") b,
                in("rdx") c,
                in("r10") d,
                lateout("rcx") _,
                lateout("r11") _,
                options(nostack)
            )
        };
        result
    }
}

pub mod memory {
    //! Extra memory from the kernel, in whole pages. Normally used through `alloc` (`Vec`, …);
    //! the raw calls are for tests and special cases.

    use crate::sys;

    pub const PAGE: u64 = 4096;
    /// The region where pages can be asked for (the heap lives at its start).
    pub const START: u64 = 0x10_0000_0000;
    pub const END: u64 = START + (1 << 30);
    /// Most a program may have at once.
    pub const LIMIT: u64 = 128 * 1024 * 1024;

    fn result(r: i64) -> Result<(), i64> {
        if r < 0 { Err(r) } else { Ok(()) }
    }

    /// Fresh zeroed pages (read + write, not executable) at `addr`. All or nothing.
    pub fn map(addr: u64, pages: u64) -> Result<(), i64> {
        result(sys::plain(sys::MEMORY_MAP, addr, pages))
    }

    /// Give pages back. All of them must be in use, or nothing happens.
    pub fn unmap(addr: u64, pages: u64) -> Result<(), i64> {
        // SAFETY: none (kept safe since Phase 5.1): pages still in use make the program fault
        // and be stopped by the kernel; the heap only gives back pages it no longer uses.
        result(unsafe { sys::call(sys::MEMORY_UNMAP, addr, pages) })
    }

    /// Bytes this program has from `map` now.
    pub fn in_use() -> u64 {
        sys::plain(sys::MEMORY_IN_USE, 0, 0) as u64
    }
}

static ARG: AtomicU64 = AtomicU64::new(0);

#[doc(hidden)]
pub fn set_arg(arg: u64) {
    ARG.store(arg, Ordering::Relaxed);
}

/// The number the program was started with (until there are real command lines).
pub fn arg() -> u64 {
    ARG.load(Ordering::Relaxed)
}

/// Write text to the system log. Returns the number of bytes, or a negative error.
pub fn log(text: &str) -> i64 {
    sys::plain(sys::LOG, text.as_ptr() as u64, text.len() as u64)
}

pub fn exit(code: i32) -> ! {
    sys::plain(sys::EXIT, code as u64, 0);
    unreachable!()
}

pub fn yield_now() {
    sys::plain(sys::YIELD, 0, 0);
}

pub fn sleep_ms(ms: u64) {
    sys::plain(sys::SLEEP, ms, 0);
}

pub fn getpid() -> u64 {
    sys::plain(sys::GETPID, 0, 0) as u64
}

pub fn uptime_ms() -> u64 {
    sys::plain(sys::UPTIME_MS, 0, 0) as u64
}

/// One `println!` becomes one `log` call; longer text is cut off.
struct Line {
    buf: [u8; 512],
    len: usize,
}

impl fmt::Write for Line {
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
    let mut line = Line { buf: [0; 512], len: 0 };
    let _ = fmt::Write::write_fmt(&mut line, args);
    sys::plain(sys::LOG, line.buf.as_ptr() as u64, line.len as u64);
}

#[macro_export]
macro_rules! println {
    ($($arg:tt)*) => { $crate::print(format_args!($($arg)*)) };
}

/// Names the program's main function: `fn() -> i32`, whose result is the exit code.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        // The kernel jumps here with rsp 16-byte aligned; `call` gives main the alignment the
        // ABI expects.
        core::arch::global_asm!(
            ".section .text._start, \"ax\"",
            ".global _start",
            "_start:",
            "    xor ebp, ebp",
            "    call {start}", // rdi = start argument
            "    ud2",
            start = sym start,
        );
        extern "C" fn start(arg: u64) -> ! {
            $crate::set_arg(arg);
            $crate::exit($main())
        }
    };
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("panic: {}", info);
    exit(101)
}
