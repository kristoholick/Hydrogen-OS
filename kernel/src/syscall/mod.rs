//! System calls: what programs can ask the kernel to do. CPU-independent; the entry code is in
//! `arch`. The numbers are Hydrogen's own.

use crate::arch::x86_64::space::copy_from_user;
use crate::{exec, proc, sched, time, tty, vfs};
use alloc::string::String;
use alloc::vec::Vec;

const LOG: u64 = 0;
const EXIT: u64 = 1;
const YIELD: u64 = 2;
const SLEEP: u64 = 3;
const GETPID: u64 = 4;
const UPTIME_MS: u64 = 5;
const MEMORY_MAP: u64 = 6;
const MEMORY_UNMAP: u64 = 7;
const MEMORY_IN_USE: u64 = 8;
const OPEN: u64 = 9;
const CLOSE: u64 = 10;
const READ: u64 = 11;
const WRITE: u64 = 12;
const SEEK: u64 = 13;
const LIST: u64 = 14;
const INFO: u64 = 15;
const SCREEN_WRITE: u64 = 16;
const READ_LINE: u64 = 17;
const SPAWN: u64 = 18;
const WAIT: u64 = 19;
const PROCESSES: u64 = 20;

/// Longest text one `log` call takes, in bytes.
const LOG_MAX: u64 = 1024;

/// Errors are returned as negative numbers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(i64)]
pub enum Error {
    NoSuchCall = -1,
    BadAddress = -2,
    TooLong = -3,
    NoMemory = -4,
    OverLimit = -5,
    NotFound = -6,
    NotADir = -7,
    IsADir = -8,
    BadPath = -9,
    BadHandle = -10,
    NoSpace = -11,
    TooManyOpen = -12,
    NotAllowed = -13,
    BadFlags = -14,
    /// Another program is reading typed text now.
    Busy = -15,
    /// Not a program this machine can run (or damaged).
    BadFile = -16,
    /// Not a child of the caller (or already waited for).
    NoSuchChild = -17,
    /// Too many programs running already.
    TooMany = -18,
    /// Arguments not in the expected form (each ends with a 0 byte; UTF-8).
    BadArgs = -19,
    #[cfg(feature = "network")]
    TimedOut = -21,
    #[cfg(feature = "network")]
    Connection = -22,
    #[cfg(not(feature = "no-disks"))]
    Io = -20,
}

impl From<proc::MemoryError> for Error {
    fn from(e: proc::MemoryError) -> Self {
        match e {
            proc::MemoryError::BadAddress => Self::BadAddress,
            proc::MemoryError::OverLimit => Self::OverLimit,
            proc::MemoryError::NoMemory => Self::NoMemory,
        }
    }
}

/// Runs on the calling thread's kernel stack with interrupts on and no lock held.
pub fn dispatch(number: u64, a: [u64; 6]) -> i64 {
    let result = match number {
        LOG => log(a[0], a[1]),
        EXIT => proc::exit_current(a[0] as i32),
        YIELD => {
            sched::yield_now();
            Ok(0)
        }
        SLEEP => {
            // random code asks for random times: do not wait for those
            crate::input::sleep(if proc::is_fuzz() { a[0] % 20 } else { a[0] });
            Ok(0)
        }
        GETPID => Ok(sched::current_id() as i64),
        UPTIME_MS => Ok(time::uptime_ms() as i64),
        MEMORY_MAP => proc::map_memory(a[0], a[1]).map(|_| 0).map_err(Error::from),
        MEMORY_UNMAP => proc::unmap_memory(a[0], a[1]).map(|_| 0).map_err(Error::from),
        MEMORY_IN_USE => Ok(proc::memory_in_use() as i64),
        OPEN => vfs::open(a[0], a[1], a[2]),
        CLOSE => vfs::close(a[0]),
        READ => vfs::read(a[0], a[1], a[2]),
        WRITE => vfs::write(a[0], a[1], a[2]),
        SEEK => vfs::seek(a[0], a[1]),
        LIST => vfs::list(a[0], a[1], a[2], a[3]),
        INFO => vfs::info(a[0], a[1]),
        SCREEN_WRITE => tty::write(a[0], a[1]),
        READ_LINE => tty::read_line(a[0], a[1]),
        SPAWN => exec::spawn(a[0], a[1], a[2], a[3]),
        WAIT => exec::wait(a[0], a[1]),
        PROCESSES => exec::processes(a[0], a[1]),
        23..=25 => crate::display::call(number, a),
        33 | 34 => crate::input::call(number, a[0]),
        35 => crate::display::take(a[0] != 0),
        36 => crate::display::show(a[0], a[1]),
        #[cfg(feature = "network")]
        26..=31 => crate::net::call(number, a),
        #[cfg(feature = "full")]
        32 => crate::drivers::hda::play(a[0], a[1]),
        #[cfg(all(feature = "disk-write", not(feature = "no-disks")))]
        21 => vfs::change_name(a[0], a[1], Some((a[2], a[3]))),
        #[cfg(all(feature = "disk-write", not(feature = "no-disks")))]
        22 => vfs::change_name(a[0], a[1], None),
        _ => Err(Error::NoSuchCall),
    };
    if crate::input::closing() {
        proc::close_current();
    }
    result.unwrap_or_else(|e| e as i64)
}

/// Write text to the system log. Every line is tagged with the program's name and number and
/// control characters are replaced, so a program cannot forge the kernel's own log lines.
fn log(ptr: u64, len: u64) -> Result<i64, Error> {
    if len > LOG_MAX {
        return Err(Error::TooLong);
    }
    let mut bytes: Vec<u8> = alloc::vec![0; len as usize];
    copy_from_user(ptr, &mut bytes).ok_or(Error::BadAddress)?;
    if proc::is_fuzz() {
        return Ok(len as i64);
    }
    let name = proc::current_name();
    let pid = sched::current_id();
    // The serial log only: the screen belongs to the shell (programs write there with call 16).
    for line in String::from_utf8_lossy(&bytes).lines() {
        let clean: String = line.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
        crate::klogln!("[{} {}] {}", name.as_str(), pid, clean);
    }
    Ok(len as i64)
}
