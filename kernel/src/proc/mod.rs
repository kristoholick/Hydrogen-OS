//! User processes: a program running in ring 3 with its own memory.
//!
//! A process has exactly one thread, and its number (pid) is that thread's id. The thread owns
//! the process; when it has exited, the next thread to run frees both (see `sched::reap`).

use crate::arch::x86_64::space::{self, Access, AddressSpace, MapError, USER_END, USER_START};
use crate::arch::x86_64::syscall::enter_user;
use crate::fmtbuf::FmtBuf;
use crate::sync::IrqMutex;
use crate::{kprintln, sched, time};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};
use hydrogen_elf::{Limits, Program};
use hydrogen_mm::PAGE_SIZE;

pub type Pid = sched::ThreadId;
/// Fixed size, so a name can be copied out without touching the heap.
pub type Name = FmtBuf<32>;

const CODE_BASE: u64 = 0x40_0000;
const STACK_BASE: u64 = 0x7fff_ffe0_0000; // the page below stays unmapped: guard page
const STACK_SIZE: u64 = 64 * 1024;

/// Where a program may ask for extra memory (its heap), and how much it may have at once.
pub const MEMORY_START: u64 = 0x10_0000_0000;
pub const MEMORY_END: u64 = MEMORY_START + (1 << 30);
pub const MEMORY_LIMIT: u64 = 128 * 1024 * 1024;
/// Memory the kernel keeps for itself: programs are refused before free memory drops below this.
pub const KERNEL_RESERVE: u64 = 16 * 1024 * 1024;
/// Bytes being mapped right now. Counted before the check, so programs asking at the same time
/// can't all pass it and dig into the reserve together.
static PROMISED: AtomicU64 = AtomicU64::new(0);
/// Least free memory right after a request (0 if one found none at all), for the self-test.
static LOWEST_FREE: AtomicU64 = AtomicU64::new(u64::MAX);

/// What a program file may ask for. It must stay below the memory region, so that a program
/// can never hand back the pages its code and data live on.
const LIMITS: Limits = Limits {
    machine: hydrogen_elf::X86_64,
    start: USER_START,
    end: MEMORY_START,
    max_memory: 64 * 1024 * 1024,
};
const _: () = assert!(MEMORY_END < STACK_BASE - PAGE_SIZE as u64 && STACK_BASE + STACK_SIZE <= USER_END);

pub struct Process {
    pub name: Name,
    pub space: AddressSpace,
    entry: u64,
    stack_top: u64,
    arg: u64,
    /// Bytes of extra memory the program has now (changed only by its own thread).
    memory: AtomicU64,
    /// Its open files (used only by its own thread; closed when the process is freed).
    pub files: IrqMutex<crate::vfs::Handles>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitStatus {
    Exited(i32),
    Killed(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpawnError {
    File(hydrogen_elf::Error),
    Memory(MapError),
}

impl From<MapError> for SpawnError {
    fn from(e: MapError) -> Self {
        Self::Memory(e)
    }
}

/// How finished processes ended, until somebody `wait`s for them.
static EXITS: IrqMutex<BTreeMap<Pid, ExitStatus>> = IrqMutex::new(BTreeMap::new());

/// Start a program given as plain machine code (runs from its first byte).
pub fn spawn_flat(name: &str, code: &[u8]) -> Result<Pid, SpawnError> {
    let mut space = AddressSpace::new().ok_or(MapError::OutOfMemory)?;
    for v in (CODE_BASE..CODE_BASE + code.len() as u64).step_by(PAGE_SIZE) {
        space.map(v, Access { write: false, exec: true })?;
    }
    space.fill(CODE_BASE, code)?;
    start(name, space, CODE_BASE, 0)
}

/// Start a program from an ELF file (untrusted). `arg` is handed to it in a register; real
/// command lines come with the shell.
pub fn spawn_elf(name: &str, file: &[u8], arg: u64) -> Result<Pid, SpawnError> {
    let program = Program::parse(file, &LIMITS).map_err(SpawnError::File)?;
    let mut space = AddressSpace::new().ok_or(MapError::OutOfMemory)?;
    for s in program.segments() {
        for v in s.pages().step_by(PAGE_SIZE) {
            space.map(v, Access { write: s.write, exec: s.exec })?;
        }
        space.fill(s.addr, s.data)?;
    }
    start(name, space, program.entry, arg)
}

fn start(name: &str, mut space: AddressSpace, entry: u64, arg: u64) -> Result<Pid, SpawnError> {
    for v in (STACK_BASE..STACK_BASE + STACK_SIZE).step_by(PAGE_SIZE) {
        space.map(v, Access { write: true, exec: false })?;
    }
    let name = crate::fmtbuf!(32, "{}", name);
    let process = Process { name, space, entry, stack_top: STACK_BASE + STACK_SIZE, arg, memory: AtomicU64::new(0), files: IrqMutex::new(crate::vfs::Handles::new()) };
    Ok(sched::spawn_process("user", first_run, Box::new(process)))
}

/// Kernel side of a new process's thread: go to ring 3 and never come back this way.
fn first_run() {
    let (entry, stack_top, arg) = sched::with_process(|p| (p.entry, p.stack_top, p.arg)).expect("not a process");
    enter_user(entry, stack_top, arg)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MemoryError {
    /// Not page-aligned, outside the memory region, already in use (map) or not in use (unmap).
    BadAddress,
    /// The program would have more than `MEMORY_LIMIT`.
    OverLimit,
    /// The machine is running low.
    NoMemory,
}

/// Give the current process `pages` fresh zeroed pages at `addr` (read + write, not executable).
pub fn map_memory(addr: u64, pages: u64) -> Result<(), MemoryError> {
    let bytes = region(addr, pages)?;
    let have = sched::with_process(|p| p.memory.load(Ordering::Relaxed)).ok_or(MemoryError::BadAddress)?;
    if have + bytes > MEMORY_LIMIT {
        return Err(MemoryError::OverLimit);
    }
    let promised = PROMISED.fetch_add(bytes, Ordering::SeqCst) + bytes;
    let free = crate::mm::pmm::stats().free_frames as u64 * PAGE_SIZE as u64;
    // + a page table or three per request
    let mapped = if free < KERNEL_RESERVE + promised + 3 * PAGE_SIZE as u64 {
        Err(MemoryError::NoMemory)
    } else {
        space::map_active(addr, pages).map_err(|e| match e {
            MapError::OutOfMemory => MemoryError::NoMemory,
            _ => MemoryError::BadAddress,
        })
    };
    let left = match mapped {
        Err(MemoryError::NoMemory) if free >= KERNEL_RESERVE + promised + 3 * PAGE_SIZE as u64 => 0, // ran out
        _ => crate::mm::pmm::stats().free_frames as u64 * PAGE_SIZE as u64,
    };
    LOWEST_FREE.fetch_min(left, Ordering::Relaxed);
    PROMISED.fetch_sub(bytes, Ordering::SeqCst);
    mapped?;
    sched::with_process(|p| p.memory.fetch_add(bytes, Ordering::Relaxed));
    Ok(())
}

/// Least free memory seen right after a program's request since the last call (then forgotten).
pub fn lowest_free_seen() -> u64 {
    LOWEST_FREE.swap(u64::MAX, Ordering::Relaxed)
}

/// Take `pages` pages at `addr` back from the current process. All must be in use.
pub fn unmap_memory(addr: u64, pages: u64) -> Result<(), MemoryError> {
    let bytes = region(addr, pages)?;
    space::unmap_active(addr, pages).map_err(|_| MemoryError::BadAddress)?;
    sched::with_process(|p| p.memory.fetch_sub(bytes, Ordering::Relaxed));
    Ok(())
}

/// Bytes of extra memory the current process has.
pub fn memory_in_use() -> u64 {
    sched::with_process(|p| p.memory.load(Ordering::Relaxed)).unwrap_or(0)
}

/// Checks `addr..addr + pages` lies in the memory region; its size in bytes.
fn region(addr: u64, pages: u64) -> Result<u64, MemoryError> {
    let bytes = pages.checked_mul(PAGE_SIZE as u64).ok_or(MemoryError::BadAddress)?;
    let end = addr.checked_add(bytes).ok_or(MemoryError::BadAddress)?;
    if addr % PAGE_SIZE as u64 != 0 || addr < MEMORY_START || end > MEMORY_END {
        return Err(MemoryError::BadAddress);
    }
    Ok(bytes)
}

pub fn current_name() -> Name {
    sched::with_process(|p| p.name).unwrap_or_default()
}

/// Fuzz build only: programs named "fuzz" may use 3 timer ticks and print nothing.
#[cfg(feature = "fuzz-user")]
pub fn over_time_limit() -> bool {
    is_fuzz() && sched::cpu_ticks(sched::current_id()).is_some_and(|t| t >= 3)
}

pub fn is_fuzz() -> bool {
    cfg!(feature = "fuzz-user") && current_name().as_str() == "fuzz"
}

/// End the current process. Its memory is freed by the next thread that runs.
pub fn exit_current(code: i32) -> ! {
    if is_fuzz() {
        finish(ExitStatus::Exited(code));
    }
    kprintln!("[hydrogen] process {} (pid {}) exited with code {}", current_name().as_str(), sched::current_id(), code);
    finish(ExitStatus::Exited(code))
}

/// End the current process because it did something it must not. `details` is only logged.
pub fn kill_current(why: &'static str, details: fmt::Arguments) -> ! {
    if is_fuzz() {
        finish(ExitStatus::Killed(why));
    }
    kprintln!("[hydrogen] process {} (pid {}) KILLED: {}{}", current_name().as_str(), sched::current_id(), why, details);
    finish(ExitStatus::Killed(why))
}

/// Nothing that owns heap memory may be alive on the caller's stack: it is thrown away.
fn finish(status: ExitStatus) -> ! {
    EXITS.lock().insert(sched::current_id(), status);
    sched::exit()
}

/// Sleep until the process is completely gone (memory freed too), then say how it ended.
/// Panics after `limit_ms`; meant for the boot-time checks.
pub fn wait(pid: Pid, limit_ms: u64) -> ExitStatus {
    let start = time::ticks();
    while sched::is_alive(pid) {
        assert!((time::ticks() - start) * 1000 / time::HZ as u64 <= limit_ms, "process {pid} did not end in time");
        sched::sleep_ms(10);
    }
    EXITS.lock().remove(&pid).expect("process ended without a status")
}
