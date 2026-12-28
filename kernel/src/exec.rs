//! Programs starting programs (Phase 5.5): `spawn` loads a program file (from any folder) and
//! starts it with arguments; `wait` gives the caller one of its children's exit status.
//!
//! Arguments arrive as one block of UTF-8 strings, each ending with a 0 byte; by convention the
//! first is the program's path. The child finds the same block at the top of its stack.

use crate::arch::x86_64::space::{copy_from_user, copy_to_user};
use crate::proc::{self, ExitStatus, ARGS_COUNT_MAX, ARGS_MAX, KERNEL_RESERVE};
use crate::syscall::Error;
use crate::{sched, vfs};
use hydrogen_mm::PAGE_SIZE;

/// Free memory a new program needs on top of the kernel's reserve (its stack, page tables and
/// a small program; a bigger one fails cleanly while being mapped).
const SPAWN_ROOM: u64 = 4 << 20;
/// How often a waiting parent looks.
const POLL_MS: u64 = 10;

/// Start the program at `path` with `args`; returns its pid.
pub fn spawn(path_ptr: u64, path_len: u64, args_ptr: u64, args_len: u64) -> Result<i64, Error> {
    let path = vfs::read_path(path_ptr, path_len)?;
    if args_len > ARGS_MAX as u64 {
        return Err(Error::TooLong);
    }
    let mut args = alloc::vec![0; args_len as usize];
    copy_from_user(args_ptr, &mut args).ok_or(Error::BadAddress)?;
    let count = args.iter().filter(|&&b| b == 0).count();
    if count > ARGS_COUNT_MAX {
        return Err(Error::TooLong);
    }
    if args.last().is_some_and(|&b| b != 0) || core::str::from_utf8(&args).is_err() {
        return Err(Error::BadArgs);
    }
    if proc::is_fuzz() {
        return Err(Error::NotAllowed); // random programs must not multiply
    }
    if proc::at_capacity() {
        return Err(Error::TooMany);
    }
    let file = vfs::load(&path)?;
    let free = crate::mm::pmm::stats().free_frames as u64 * PAGE_SIZE as u64;
    if free < KERNEL_RESERVE + SPAWN_ROOM {
        return Err(Error::NoMemory);
    }
    let name = path.rsplit('/').next().unwrap_or("?");
    let pid = proc::spawn_program(name, &file, 0, &args, sched::current_id()).map_err(|e| match e {
        proc::SpawnError::File(_) => Error::BadFile,
        proc::SpawnError::Memory(_) => Error::NoMemory,
        proc::SpawnError::TooMany => Error::TooMany,
    })?;
    Ok(pid as i64)
}

/// The programs running now, one per line: "pid parent name" (parent `-` if nobody can wait for
/// it any more), by pid. Returns the bytes written.
pub fn processes(buf: u64, len: u64) -> Result<i64, Error> {
    use core::fmt::Write;
    let mut text = alloc::string::String::new();
    for (pid, name) in sched::processes() {
        let _ = match proc::parent_of(pid) {
            Some(parent) => writeln!(text, "{} {} {}", pid, parent, name.as_str()),
            None => writeln!(text, "{} - {}", pid, name.as_str()),
        };
    }
    if text.len() as u64 > len {
        return Err(Error::TooLong);
    }
    copy_to_user(buf, text.as_bytes()).ok_or(Error::BadAddress)?;
    Ok(text.len() as i64)
}

/// Wait until child `pid` has ended; its status goes into 16 bytes at `out`: kind (0 = exited,
/// 1 = killed, 2 = closed by the user) and exit code, as two little-endian u64.
pub fn wait(pid: u64, out: u64) -> Result<i64, Error> {
    let me = sched::current_id();
    if !proc::is_child(pid, me) {
        return Err(Error::NoSuchChild);
    }
    // A bad buffer is refused at once, and the child can still be waited for.
    copy_to_user(out, &[0; 16]).ok_or(Error::BadAddress)?;
    let status = loop {
        if let Some(s) = proc::take_status(pid) {
            break s;
        }
        if crate::input::closing() {
            return Err(Error::NoSuchChild); // never seen: the caller ends now
        }
        sched::sleep_ms(POLL_MS);
    };
    let (kind, code): (u64, i64) = match status {
        ExitStatus::Exited(c) => (0, c as i64),
        ExitStatus::Killed(_) => (1, 0),
        ExitStatus::Closed => (2, 0),
    };
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&kind.to_le_bytes());
    bytes[8..].copy_from_slice(&code.to_le_bytes());
    // The program's own memory: still there, it is waiting in this call.
    copy_to_user(out, &bytes).ok_or(Error::BadAddress)?;
    Ok(0)
}
