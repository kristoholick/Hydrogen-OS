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
use alloc::vec::Vec;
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

/// Memory about to be taken for programs or their files. Only given while the kernel's reserve
/// stays whole, counting what others were promised and have not taken yet. Drop it once the
/// memory has been taken.
pub struct Promise(u64);

impl Promise {
    pub fn new(bytes: u64) -> Option<Self> {
        let promised = PROMISED.fetch_add(bytes, Ordering::SeqCst).saturating_add(bytes);
        let promise = Promise(bytes); // from here on dropping it takes the promise back
        let free = crate::mm::pmm::stats().free_frames as u64 * PAGE_SIZE as u64;
        (free >= KERNEL_RESERVE.saturating_add(promised)).then_some(promise)
    }
}

impl Drop for Promise {
    fn drop(&mut self) {
        PROMISED.fetch_sub(self.0, Ordering::SeqCst);
    }
}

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
    /// Where its arguments are (address, length), on the top of its stack; (0, 0) if none.
    args: (u64, u64),
    /// Bytes of extra memory the program has now (changed only by its own thread).
    memory: AtomicU64,
    /// Its open files (used only by its own thread; closed when the process is freed).
    pub files: IrqMutex<crate::vfs::Handles>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitStatus {
    Exited(i32),
    Killed(&'static str),
    /// The user pressed Ctrl+Alt+Esc.
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpawnError {
    File(hydrogen_elf::Error),
    Memory(MapError),
    TooMany,
}

impl From<MapError> for SpawnError {
    fn from(e: MapError) -> Self {
        Self::Memory(e)
    }
}

/// Who started whom, and how finished processes ended until their parent `wait`s for them.
struct Family {
    /// Child -> parent (`KERNEL` for processes the kernel started). A child whose parent has
    /// ended is removed: nobody can wait for it any more, so its status is not kept.
    parents: BTreeMap<Pid, Pid>,
    exits: BTreeMap<Pid, ExitStatus>,
    /// Processes started and not yet ended.
    live: usize,
}

/// The parent of processes started by the kernel itself.
pub const KERNEL: Pid = 0;
/// A process keeps its slot until it is waited for, or until both it and its
/// parent have exited. Orphans still running count even without a parent link.
const MAX_PROCESSES: usize = 32;

impl Family {
    fn full(&self) -> bool {
        self.live + self.exits.len() >= MAX_PROCESSES
    }
}
/// Most bytes of arguments, and most arguments, a program can be given.
pub const ARGS_MAX: usize = 4096;
pub const ARGS_COUNT_MAX: usize = 64;

static FAMILY: IrqMutex<Family> = IrqMutex::new(Family { parents: BTreeMap::new(), exits: BTreeMap::new(), live: 0 });

/// (parent links, statuses kept, live processes), for the self-tests.
pub fn family_counts() -> (usize, usize, usize) {
    let f = FAMILY.lock();
    (f.parents.len(), f.exits.len(), f.live)
}

/// Start a program given as plain machine code (runs from its first byte).
pub fn spawn_flat(name: &str, code: &[u8]) -> Result<Pid, SpawnError> {
    let mut space = AddressSpace::new().ok_or(MapError::OutOfMemory)?;
    for v in (CODE_BASE..CODE_BASE + code.len() as u64).step_by(PAGE_SIZE) {
        space.map(v, Access { write: false, exec: true })?;
    }
    space.fill(CODE_BASE, code)?;
    start(name, space, CODE_BASE, 0, &[], KERNEL)
}

/// Start a program from an ELF file (untrusted). `arg` is handed to it in a register; real
/// command lines come with the shell.
pub fn spawn_elf(name: &str, file: &[u8], arg: u64) -> Result<Pid, SpawnError> {
    spawn_program(name, file, arg, &[], KERNEL)
}

/// Start a program from an ELF file for `parent`, with `args` (already checked) on its stack.
pub fn spawn_program(name: &str, file: &[u8], arg: u64, args: &[u8], parent: Pid) -> Result<Pid, SpawnError> {
    assert!(args.len() <= ARGS_MAX);
    let program = Program::parse(file, &LIMITS).map_err(SpawnError::File)?;
    // Its pages, its stack and page tables (each segment may need a few of its own).
    let size: u64 = program.segments().map(|s| s.pages().end - s.pages().start + 4 * PAGE_SIZE as u64).sum();
    let _promise = Promise::new(size + size / 512 + STACK_SIZE + 8 * PAGE_SIZE as u64).ok_or(MapError::OutOfMemory)?;
    let mut space = AddressSpace::new().ok_or(MapError::OutOfMemory)?;
    for s in program.segments() {
        for v in s.pages().step_by(PAGE_SIZE) {
            space.map(v, Access { write: s.write, exec: s.exec })?;
        }
        space.fill(s.addr, s.data)?;
    }
    start(name, space, program.entry, arg, args, parent)
}

fn start(name: &str, mut space: AddressSpace, entry: u64, arg: u64, args: &[u8], parent: Pid) -> Result<Pid, SpawnError> {
    for v in (STACK_BASE..STACK_BASE + STACK_SIZE).step_by(PAGE_SIZE) {
        space.map(v, Access { write: true, exec: false })?;
    }
    // The arguments sit at the very top of the stack; the stack grows down from just below them.
    let top = STACK_BASE + STACK_SIZE;
    let (stack_top, args) = if args.is_empty() {
        (top, (0, 0))
    } else {
        let at = (top - args.len() as u64) & !15;
        space.fill(at, args)?;
        (at, (at, args.len() as u64))
    };
    let name = crate::fmtbuf!(32, "{}", name);
    let process = Process {
        name, space, entry, stack_top, arg, args,
        memory: AtomicU64::new(0),
        files: IrqMutex::new(crate::vfs::Handles::new()),
    };
    // With the family locked (interrupts off) the child can't run, let alone end, before its
    // parent is written down.
    let mut f = FAMILY.lock();
    // Another parent may have started a child while this one loaded its file.
    // Check and claim the slot under the same lock.
    if parent != KERNEL && f.full() {
        return Err(SpawnError::TooMany);
    }
    let pid = sched::spawn_process("user", first_run, Box::new(process));
    f.parents.insert(pid, parent);
    f.live += 1;
    Ok(pid)
}

/// Kernel side of a new process's thread: go to ring 3 and never come back this way.
fn first_run() {
    let (entry, stack_top, arg, args) = sched::with_process(|p| (p.entry, p.stack_top, p.arg, p.args)).expect("not a process");
    enter_user(entry, stack_top, arg, args)
}

/// Fast refusal before loading a potentially large program from disk.
pub fn at_capacity() -> bool {
    FAMILY.lock().full()
}

/// Who started `pid` (`KERNEL` for the kernel), while somebody may still wait for it.
pub fn parent_of(pid: Pid) -> Option<Pid> {
    FAMILY.lock().parents.get(&pid).copied()
}

/// Whether `child` was started by `parent` and not waited for yet.
pub fn is_child(child: Pid, parent: Pid) -> bool {
    FAMILY.lock().parents.get(&child) == Some(&parent)
}

/// How `child` ended, if it has (then it is forgotten: one answer per child).
pub fn take_status(child: Pid) -> Option<ExitStatus> {
    let mut f = FAMILY.lock();
    let status = f.exits.remove(&child)?;
    f.parents.remove(&child);
    Some(status)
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
    // + a page table or three per request
    let promise = Promise::new(bytes + 3 * PAGE_SIZE as u64);
    let mapped = if promise.is_none() {
        Err(MemoryError::NoMemory)
    } else {
        space::map_active(addr, pages).map_err(|e| match e {
            MapError::OutOfMemory => MemoryError::NoMemory,
            _ => MemoryError::BadAddress,
        })
    };
    let left = match mapped {
        Err(MemoryError::NoMemory) if promise.is_some() => 0, // ran out
        _ => crate::mm::pmm::stats().free_frames as u64 * PAGE_SIZE as u64,
    };
    LOWEST_FREE.fetch_min(left, Ordering::Relaxed);
    drop(promise);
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
    // The log only, not the screen: the shell runs programs all the time.
    crate::klogln!("[hydrogen] process {} (pid {}) exited with code {}", current_name().as_str(), sched::current_id(), code);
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

/// End the current process because the user pressed Ctrl+Alt+Esc.
pub fn close_current() -> ! {
    crate::klogln!("[hydrogen] process {} (pid {}) closed with Ctrl+Alt+Esc", current_name().as_str(), sched::current_id());
    finish(ExitStatus::Closed)
}

/// Nothing that owns heap memory may be alive on the caller's stack: it is thrown away.
fn finish(status: ExitStatus) -> ! {
    let me = sched::current_id();
    crate::input::release(me);
    #[cfg(feature = "network")]
    crate::net::release(me);
    {
        let mut f = FAMILY.lock();
        f.live -= 1;
        // Children of this process can't be waited for any more: forget the ended ones' status
        // and the links of the others (their status won't be kept when they end).
        let children: Vec<Pid> = f.parents.iter().filter(|&(_, &p)| p == me).map(|(&c, _)| c).collect();
        for c in children {
            f.parents.remove(&c);
            f.exits.remove(&c);
        }
        if f.parents.contains_key(&me) {
            f.exits.insert(me, status);
        }
    }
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
    take_status(pid).expect("process ended without a status")
}
