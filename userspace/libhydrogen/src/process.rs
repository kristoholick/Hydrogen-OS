//! Starting other programs and waiting for them (Phase 5.5).
//!
//! ```ignore
//! let child = libhydrogen::process::spawn("/boot/apps/hello-a", &["hi"])?;
//! let status = libhydrogen::process::wait(child)?; // Status::Exited(code) or Status::Killed
//! ```

use crate::sys;
use alloc::vec::Vec;

/// Most bytes of arguments (path included, each with its 0 byte) and most arguments.
pub const ARGS_MAX: usize = 4096;
pub const ARGS_COUNT_MAX: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Exited(i32),
    /// Stopped by the kernel for doing something it must not.
    Killed,
    /// The user closed it with Ctrl+Alt+Esc.
    Closed,
}

/// Arguments as the kernel takes them: each string followed by a 0 byte.
pub fn pack_args<'a>(args: impl IntoIterator<Item = &'a str>) -> Result<Vec<u8>, i64> {
    let mut out = Vec::new();
    for a in args {
        if a.as_bytes().contains(&0) {
            return Err(sys::BAD_ARGS);
        }
        out.extend_from_slice(a.as_bytes());
        out.push(0);
    }
    Ok(out)
}

/// Start the program at `path`; it gets `path` and then `args` as its arguments. Returns its
/// number, to `wait` for.
pub fn spawn(path: &str, args: &[&str]) -> Result<u64, i64> {
    let packed = pack_args(core::iter::once(path).chain(args.iter().copied()))?;
    spawn_raw(path, &packed)
}

/// `spawn` with arguments already packed (see `pack_args`), exactly as given.
pub fn spawn_raw(path: &str, packed: &[u8]) -> Result<u64, i64> {
    // SAFETY: `spawn` only reads the path and the arguments.
    let r = unsafe { sys::call4(sys::SPAWN, path.as_ptr() as u64, path.len() as u64, packed.as_ptr() as u64, packed.len() as u64) };
    if r < 0 { Err(r) } else { Ok(r as u64) }
}

/// A running program, as `list` gives it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Info {
    pub pid: u64,
    /// `None` once nobody can wait for it any more (its parent has ended).
    pub parent: Option<u64>,
    pub name: alloc::string::String,
}

/// Every program running now, by number.
pub fn list() -> Result<Vec<Info>, i64> {
    let mut buf = alloc::vec![0u8; 8192];
    // SAFETY: the kernel writes at most `buf.len()` bytes into `buf`.
    let r = unsafe { sys::call4(sys::PROCESSES, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0) };
    if r < 0 {
        return Err(r);
    }
    let text = core::str::from_utf8(&buf[..r as usize]).map_err(|_| sys::BAD_ADDRESS)?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, ' ');
            let pid = parts.next()?.parse().ok()?;
            let parent = parts.next()?.parse().ok();
            Some(Info { pid, parent, name: parts.next()?.into() })
        })
        .collect())
}

/// Wait until a program this one started has ended. Each child can be waited for once.
pub fn wait(pid: u64) -> Result<Status, i64> {
    let mut b = [0u8; 16];
    // SAFETY: the kernel writes 16 bytes into `b`.
    let r = unsafe { sys::call4(sys::WAIT, pid, b.as_mut_ptr() as u64, 0, 0) };
    if r < 0 {
        return Err(r);
    }
    let kind = u64::from_le_bytes(b[..8].try_into().unwrap());
    let code = i64::from_le_bytes(b[8..].try_into().unwrap());
    Ok(match kind {
        0 => Status::Exited(code as i32),
        2 => Status::Closed,
        _ => Status::Killed,
    })
}
