//! Boot-time self-checks. Each one either logs "ok" or panics with what went wrong,
//! which the headless tests turn into a pass/fail.

mod bootfiles;
mod elf;
mod files;
#[cfg(feature = "fuzz-user")]
pub mod fuzz;
mod isolation;
mod memory;
mod spawn;
mod typing;
mod user;

use crate::arch::x86_64::rtc;
use crate::mm::{heap, pmm, vmm};
use crate::{kprintln, sched, time};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::format;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use x86_64::PhysAddr;
use x86_64::structures::paging::PageTableFlags as F;

pub fn physical_memory() {
    // Reserve the list's own heap memory first: growing the heap takes frames from the PMM
    // too, and those must not be mistaken for a leak.
    let mut frames: Vec<u64> = Vec::with_capacity(1000);
    let before = pmm::stats().free_frames;
    frames.extend((0..1000).map(|_| pmm::alloc_frame().expect("out of frames").as_u64()));
    frames.sort_unstable();
    let n = frames.len();
    frames.dedup();
    assert_eq!(frames.len(), n, "PMM handed out the same frame twice");
    assert!(frames.iter().all(|f| f % 4096 == 0 && *f != 0), "bad frame address");
    for f in &frames {
        pmm::free_frame(PhysAddr::new(*f));
    }
    assert_eq!(pmm::stats().free_frames, before, "frames leaked");
    kprintln!("[hydrogen] selftest pmm: ok (1000 frames allocated, unique, all returned)");
}

pub fn paging() {
    let frame = pmm::alloc_frame().expect("out of frames").as_u64();
    vmm::map_page(vmm::SCRATCH_VIRT, frame, F::PRESENT | F::WRITABLE | F::NO_EXECUTE);
    assert_eq!(vmm::translate(vmm::SCRATCH_VIRT), Some(frame));
    let via_page = vmm::SCRATCH_VIRT as *mut u64;
    let via_hhdm = (vmm::hhdm() + frame) as *const u64;
    // SAFETY: SCRATCH_VIRT was just mapped to `frame`, which is also visible through the
    // direct map; both pointers are aligned and nothing else uses this frame.
    let seen = unsafe {
        via_page.write_volatile(0x5161_4C5F_4B45_4550);
        via_hhdm.read_volatile()
    };
    assert_eq!(seen, 0x5161_4C5F_4B45_4550, "two mappings of one frame disagree");
    assert_eq!(vmm::unmap_page(vmm::SCRATCH_VIRT), Some(frame));
    assert_eq!(vmm::translate(vmm::SCRATCH_VIRT), None, "page still mapped after unmap");
    pmm::free_frame(PhysAddr::new(frame));
    kprintln!("[hydrogen] selftest paging: ok (map, alias check, unmap)");
}

pub fn heap() {
    let base = heap::stats();
    {
        let mut v: Vec<u64> = Vec::new();
        for i in 0..10_000u64 {
            v.push(i);
        }
        assert_eq!(v.iter().sum::<u64>(), 10_000 * 9_999 / 2);

        let b = Box::new([7u8; 2048]);
        assert!(b.iter().all(|&x| x == 7));

        let s: String = format!("{} kernel, heap at {:#x}", "Hydrogen", vmm::HEAP_START);
        assert!(s.starts_with("Hydrogen kernel"));

        let mut map = BTreeMap::new();
        for i in 0..1000u32 {
            map.insert(i, i * i);
        }
        assert_eq!(map.get(&999), Some(&998_001));

        let big = alloc::vec![0xA5u8; 1 << 20]; // 1 MiB: takes the whole-page path
        assert_eq!(big[(1 << 20) - 1], 0xA5);
    }
    let after = heap::stats();
    assert_eq!(after.live, base.live, "heap allocations leaked");
    assert_eq!(after.bytes_in_use, base.bytes_in_use, "heap bytes leaked");
    // Over the kernel's lifetime far more than the 1 GiB heap region is allocated and freed again.
    for _ in 0..1100 {
        let big = alloc::vec![1u8; 1 << 20];
        core::hint::black_box(&big);
    }
    assert_eq!(heap::stats().bytes_in_use, base.bytes_in_use, "heap bytes leaked");
    kprintln!("[hydrogen] selftest heap: ok (1.1 GiB allocated and freed again, addresses reused)");
    kprintln!("[hydrogen] selftest heap: ok (Vec 10k, Box, String, BTreeMap 1k, 1 MiB buffer; no leaks)");
}

/// Two kernel threads take turns (cooperative yield). Each appends "A1", "B1", ... to a shared
/// trace; the boot thread waits until both have exited and checks the exact order.
pub fn threads() {
    use crate::sync::IrqMutex;

    static TRACE: IrqMutex<String> = IrqMutex::new(String::new());
    const STEPS: u32 = 3;

    fn worker(tag: char) {
        for i in 1..=STEPS {
            let id = sched::current_id();
            kprintln!("[hydrogen] thread {} (id {}): step {}", tag, id, i);
            let mut t = TRACE.lock();
            if !t.is_empty() {
                t.push(' ');
            }
            t.push(tag);
            t.push_str(&format!("{}", i));
            drop(t);
            sched::yield_now();
        }
    }

    let a = sched::spawn("thread-a", || worker('A'));
    let b = sched::spawn("thread-b", || worker('B'));
    let mut rounds = 0u32;
    while sched::is_alive(a) || sched::is_alive(b) {
        sched::yield_now();
        rounds += 1;
        assert!(rounds < 1000, "threads never finished");
    }
    let trace = TRACE.lock().clone();
    assert_eq!(trace, "A1 B1 A2 B2 A3 B3", "threads did not alternate");
    kprintln!("[hydrogen] selftest threads: ok ({}; 2 threads on 16 KiB guarded stacks, both exited)", trace);
}

/// The timer takes the CPU away from threads that never give it up (Phase 3.2).
pub fn preemption() {
    locks_mask_interrupts();
    clock_while_printing();
    screen_scrolls();
    preempt_endless_loops();
    preempt_state_intact();
    preempt_no_leaks();
    preempt_idle();
}

/// First programs outside the kernel (Phase 3.3).
pub fn user() {
    user::run();
}

/// Program files shipped as boot modules (Phase 3.4).
pub fn elf() {
    elf::run();
}

/// Misbehaving programs hurt only themselves (Phase 3.5).
pub fn isolation() {
    isolation::run();
}

/// The boot archive: checked, unpacked, damaged copies refused (Phase 5.2).
pub fn boot_files() {
    bootfiles::run();
}

/// Programs get extra memory and give it back (Phase 5.1).
pub fn program_memory() {
    memory::run();
}

/// Programs open, read, write and list files (Phase 5.3).
pub fn files() {
    files::run();
}

/// Programs read typed lines and write to the screen (Phase 5.4).
pub fn typing() {
    typing::run();
}

/// Programs start programs and wait for them (Phase 5.5).
pub fn spawn() {
    spawn::run();
}


/// Wait (asleep) until the threads are gone.
fn join(ids: &[sched::ThreadId]) {
    let start = time::ticks();
    while ids.iter().any(|&id| sched::is_alive(id)) {
        assert!(time::ticks() - start < 500, "threads did not finish within 5 s");
        sched::sleep_ms(10);
    }
}

/// A thread must never be preempted while holding a lock, and must get its interrupts back.
fn locks_mask_interrupts() {
    use crate::sync::IrqMutex;
    use x86_64::instructions::interrupts::are_enabled;
    static OUTER: IrqMutex<()> = IrqMutex::new(());
    static INNER: IrqMutex<()> = IrqMutex::new(());
    assert!(are_enabled());
    let outer = OUTER.lock();
    assert!(!are_enabled(), "a held lock left interrupts on");
    drop(INNER.lock());
    assert!(!are_enabled(), "releasing an inner lock turned interrupts back on");
    drop(outer);
    assert!(are_enabled(), "releasing the last lock left interrupts off");
    kprintln!("[hydrogen] selftest preempt: ok (locks mask interrupts, also when nested)");
}

/// Run `f` and compare the timer interrupts that arrived with the time that passed: (interrupts, ticks).
fn clock_during(f: impl FnOnce()) -> (u64, u64) {
    // Time comes from the steady clock; the timer interrupts must keep up with it.
    let now = || (time::interrupts(), time::ticks());
    sched::sleep_ms(10); // line up with a tick
    let (i0, t0) = now();
    f();
    let (i1, t1) = now();
    (i1 - i0, t1 - t0)
}

/// Like `clock_during`, and fails if the clock loses time in three attempts in a row. A busy host
/// can pause the virtual CPU for longer than a tick now and then (one port write took up to 14 ms
/// when measured); a kernel that blocks the timer loses time in every attempt.
fn keeps_time(mut f: impl FnMut()) -> (u64, u64) {
    for attempt in 1..=3 {
        let (counted, real) = clock_during(&mut f);
        if counted.abs_diff(real) <= 2 + real / 50 {
            return (counted, real);
        }
        kprintln!("[hydrogen] clock check, attempt {} of 3: {} ticks counted, {} real", attempt, counted, real);
    }
    panic!("something stops the clock");
}

/// Time keeps going when timer interrupts are lost (Phase 4.2): interrupts are blocked for 300 ms on
/// purpose, then time, the interrupt count and sleeping are checked.
pub fn clock() {
    if !time::steady() {
        kprintln!("[hydrogen] selftest clock: skipped (this CPU has no steady cycle counter; time counts interrupts)");
        return;
    }
    check_elapsed(10, time::uptime_ms, 1);
    // Counted inside the blocked time: counting before blocking let a normal tick slip in between
    // whenever the host paused the CPU there (seen once in test-no-disks, 2026-12-08).
    let (got_through, passed) = x86_64::instructions::interrupts::without_interrupts(|| {
        let i0 = time::interrupts();
        let passed = check_elapsed(300, time::ticks, 1000 / time::HZ as u64);
        (time::interrupts() - i0, passed)
    });
    assert_eq!(got_through, 0, "timer interrupts got through while they were blocked");
    // Switch between tick boundaries so the test also catches sub-tick regressions.
    if time::uptime_ms() % (1000 / time::HZ as u64) == 0 {
        check_elapsed(2, time::uptime_ms, 1);
    }
    let start = time::tsc();
    let before = time::uptime_ms();
    x86_64::instructions::interrupts::without_interrupts(|| time::use_tsc(time::tsc_per_ms()));
    let after = time::uptime_ms();
    let limit = time::tsc().wrapping_sub(start).div_ceil(time::tsc_per_ms());
    assert!(after >= before && after - before <= limit, "switching clocks moved time from {before} to {after}");
    check_elapsed(50, time::uptime_ms, 1);
    kprintln!("[hydrogen] selftest clock: ok (300 ms without timer interrupts: {} ticks passed, {} timer interrupts got through)", passed, got_through);
}

/// Bracket both samples with raw cycle counts. A virtual CPU can be paused even
/// with interrupts masked, so check the actual interval, including any overshoot.
fn check_elapsed(ms: u64, read: fn() -> u64, unit_ms: u64) -> u64 {
    let rate = time::tsc_per_ms();
    let outer = time::tsc();
    let first = read();
    let start = time::tsc();
    while time::tsc().wrapping_sub(start) < ms * rate { core::hint::spin_loop(); }
    let inner = time::tsc().wrapping_sub(start);
    let elapsed = read().checked_sub(first).expect("clock went backwards");
    let total = time::tsc().wrapping_sub(outer);
    let min = inner / (rate * unit_ms);
    let max = total.div_ceil(rate * unit_ms);
    assert!((min..=max).contains(&elapsed), "clock advanced {elapsed} units of {unit_ms} ms, expected {min}..={max}");
    elapsed
}

/// The log appears on the screen: the last line is read back from the pixels.
pub fn screen_log() {
    use crate::drivers::console;
    let text = "[hydrogen] screen log: check 4711 ABC xyz ~!@#";
    kprintln!("{}", text);
    let mut seen = [0u8; 256];
    let n = console::read_back_last_line(&mut seen);
    let seen = core::str::from_utf8(&seen[..n]).unwrap_or("?");
    assert_eq!(seen, text, "the screen does not show the log line");
    kprintln!("[hydrogen] selftest screen log: ok (last line read back from the pixels)");
}

/// More lines than the screen holds: everything moves up, the newest line is just above the
/// (empty) current row, the oldest that still fits is at the top. Scrolling must not stop the
/// clock.
fn screen_scrolls() {
    use crate::drivers::console;
    let rows = console::screen_rows().len();
    if rows == 0 {
        return kprintln!("[hydrogen] selftest screen scroll: skipped (no screen)");
    }
    let total = rows + 5;
    let line = |i: usize| alloc::format!("[hydrogen] scroll check {} of {}", i, total);
    keeps_time(|| {
        for i in 1..=total {
            kprintln!("{}", line(i));
        }
    });
    let seen = console::screen_rows();
    assert_eq!(seen.len(), rows);
    assert_eq!(seen[rows - 1], "", "the current row is not empty");
    for (k, got) in seen[..rows - 1].iter().enumerate() {
        assert_eq!(*got, line(total - (rows - 2 - k)), "row {} of {} after scrolling", k, rows);
    }
    kprintln!("[hydrogen] selftest screen scroll: ok ({} rows; {} lines printed, all rows in order, the clock kept time)", rows, total);
}

/// Printing must not hold interrupts off long enough to lose timer ticks. Compares the tick
/// counter with the CPU's own cycle counter, first while quiet, then while printing.
fn clock_while_printing() {
    let (counted, real) = keeps_time(|| {
        for i in 1..=6 {
            kprintln!("[hydrogen] clock check, line {} of 6: printing must not stop the clock", i);
        }
    });
    kprintln!("[hydrogen] selftest preempt: ok (clock kept time while printing: {} ticks counted, {} by cycle counter)", counted, real);
}

/// Three threads spin without ever yielding. The boot thread must still get to run, must wake
/// from sleep on time (with three rivals, queueing behind them would be 2+ ticks late), and the
/// three must share the CPU fairly.
fn preempt_endless_loops() {
    static STOP: AtomicBool = AtomicBool::new(false);
    fn spin() {
        while !STOP.load(Ordering::Relaxed) {
            core::hint::spin_loop();
        }
    }
    let a = sched::spawn("spin-a", spin);
    let b = sched::spawn("spin-b", spin);
    let c = sched::spawn("spin-c", spin);
    let began = time::ticks();
    for ms in [10u64, 50, 100, 250] {
        let t0 = time::ticks();
        let late = sched::sleep_ms(ms);
        let took = time::ticks() - t0;
        assert!(took >= ms / 10, "sleep({ms}) woke early: {took} ticks");
        assert!(late <= 1, "sleep({ms}) woke {late} ticks late");
        kprintln!("[hydrogen] sleep({} ms) took {} ticks of 10 ms, {} late", ms, took, late);
    }
    let total = time::ticks() - began;
    let got = [a, b, c].map(|id| sched::cpu_ticks(id).unwrap());
    assert!(got.iter().all(|&t| t >= total / 5), "unfair: {got:?} of {total} ticks");
    STOP.store(true, Ordering::Relaxed);
    join(&[a, b, c]);
    kprintln!("[hydrogen] selftest preempt: ok (3 threads in endless loops got {:?} of {} ticks; sleeper still on time)", got, total);
}

/// Four threads compute and allocate without yielding, each comparing every result with the
/// answer computed undisturbed. A register, stack or heap block mixed up by a forced switch
/// would change an answer.
fn preempt_state_intact() {
    static EXPECTED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    static ROUNDS: AtomicU64 = AtomicU64::new(0);
    static WRONG: AtomicU64 = AtomicU64::new(0);
    static SHARED_CPU: AtomicU64 = AtomicU64::new(0);

    #[inline(never)]
    fn work(seed: u64) -> u64 {
        let mut r = [seed; 12];
        let mut list: Vec<u64> = Vec::new();
        for i in 0..200u64 {
            for k in 0..12 {
                let mixed = r[(k + 5) % 12] ^ i;
                r[k] = r[k].wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(mixed).rotate_left(k as u32 + 1);
            }
            list.push(r[(i % 12) as usize]);
        }
        let text = format!("{:x}", r[3]);
        list.iter().chain(&r).fold(text.len() as u64, |a, &x| a.rotate_left(7) ^ x)
    }
    fn worker(n: usize) {
        let end = time::ticks() + 40;
        while time::ticks() < end {
            if work(n as u64 + 1) != EXPECTED[n].load(Ordering::Relaxed) {
                WRONG.fetch_add(1, Ordering::Relaxed);
            }
            ROUNDS.fetch_add(1, Ordering::Relaxed);
        }
        // ran in at least 3 separate slices, so it was interrupted and resumed
        let slices = sched::cpu_ticks(sched::current_id()).unwrap();
        SHARED_CPU.fetch_add((slices >= 3) as u64, Ordering::Relaxed);
    }
    for (n, e) in EXPECTED.iter().enumerate() {
        e.store(x86_64::instructions::interrupts::without_interrupts(|| work(n as u64 + 1)), Ordering::Relaxed);
    }
    join(&[
        sched::spawn("work-0", || worker(0)),
        sched::spawn("work-1", || worker(1)),
        sched::spawn("work-2", || worker(2)),
        sched::spawn("work-3", || worker(3)),
    ]);
    let (rounds, wrong) = (ROUNDS.load(Ordering::Relaxed), WRONG.load(Ordering::Relaxed));
    assert_eq!(wrong, 0, "{wrong} of {rounds} results corrupted by thread switches");
    assert_eq!(SHARED_CPU.load(Ordering::Relaxed), 4, "some worker was hardly preempted: test proved nothing");
    kprintln!("[hydrogen] selftest preempt: ok (4 threads, {} results under forced switches, 0 wrong)", rounds);
}

/// Memory of finished threads comes back: 50 threads leave no trace.
fn preempt_no_leaks() {
    fn short_life() {
        let s = format!("thread {}", sched::current_id());
        sched::sleep_ms(10); // be switched away and back while owning heap data
        assert!(s.starts_with("thread"));
    }
    fn fifty() {
        for _ in 0..5 {
            let ids: [_; 10] = core::array::from_fn(|_| sched::spawn("short", short_life));
            join(&ids);
        }
    }
    let snapshot = || {
        let h = heap::stats();
        (pmm::stats().free_frames, h.live, h.bytes_in_use, sched::thread_count())
    };
    fifty(); // warm-up: lists and page tables that are kept for reuse reach their full size
    let before = snapshot();
    fifty();
    assert_eq!(snapshot(), before, "leak: (free frames, heap blocks, heap bytes, threads) changed");
    kprintln!("[hydrogen] selftest preempt: ok (50 threads started and finished, no memory leaked)");
}

/// With every thread asleep, the idle thread (which halts the CPU) gets the time.
fn preempt_idle() {
    let before = sched::cpu_ticks(sched::IDLE).unwrap();
    sched::sleep_ms(200);
    let idle = sched::cpu_ticks(sched::IDLE).unwrap() - before;
    assert!((19..=22).contains(&idle), "idle thread got {idle} ticks of about 20");
    kprintln!("[hydrogen] selftest preempt: ok (idle thread took {} ticks while all others slept)", idle);
}

/// Count timer ticks across one second of the CMOS real-time clock — an independent clock,
/// so this checks the APIC calibration rather than trusting it. Returns ticks counted.
pub fn timer_vs_rtc() -> Option<u64> {
    let wait_edge = |limit: u64| -> Option<u64> {
        let start = time::ticks();
        let s = rtc::seconds();
        while rtc::seconds() == s {
            if time::ticks() - start > limit {
                return None;
            }
            core::hint::spin_loop();
        }
        Some(time::ticks())
    };
    let t0 = wait_edge(300)?; // line up with the start of a fresh RTC second
    let t1 = wait_edge(300)?;
    Some(t1 - t0)
}

/// A thread that waits for a signal: never misses one, gives up in time, and gets the CPU ahead
/// of threads that never stop computing.
pub fn signals() {
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
    static GO: sched::Signal = sched::Signal::new();
    static GIVEN_AT: AtomicU64 = AtomicU64::new(0);
    static WOKEN_AFTER: AtomicU64 = AtomicU64::new(0);
    static STOP: AtomicBool = AtomicBool::new(false);

    GO.notify();
    GO.notify();
    assert!(GO.wait(1000), "a signal given before the wait was lost");
    let start = time::uptime_ms();
    assert!(!GO.wait(50), "a signal was counted twice");
    let took = time::uptime_ms() - start;
    assert!(took >= 50, "gave up after {took} ms instead of 50");

    let busy = || while !STOP.load(SeqCst) { core::hint::spin_loop() };
    let rivals: [_; 3] = core::array::from_fn(|_| sched::spawn("busy", busy));
    let waiter = sched::spawn("waiter", || {
        while !STOP.load(SeqCst) {
            if GO.wait(1000) {
                WOKEN_AFTER.store((time::tsc() - GIVEN_AT.load(SeqCst)).max(1), SeqCst);
            }
        }
    });
    let mut times = alloc::vec::Vec::new();
    for _ in 0..20 {
        sched::sleep_ms(10);
        WOKEN_AFTER.store(0, SeqCst);
        GIVEN_AT.store(time::tsc(), SeqCst);
        GO.notify();
        while WOKEN_AFTER.load(SeqCst) == 0 {
            sched::sleep_ms(1);
        }
        times.push(WOKEN_AFTER.load(SeqCst) * 1000 / time::tsc_per_ms().max(1));
    }
    STOP.store(true, SeqCst);
    GO.notify();
    while rivals.iter().chain([&waiter]).any(|&id| sched::is_alive(id)) {
        sched::sleep_ms(5);
    }
    times.sort_unstable();
    // The middle one: the host may pause the virtual CPU now and then. A tick is 10,000 us.
    if time::steady() {
        assert!(times[10] < 2000, "woken only after {} us with 3 busy threads around", times[10]);
    }
    kprintln!("[hydrogen] selftest signals: ok (none lost, none counted twice; woken after {} us, worst {} us, next to 3 busy threads)", times[10], times[19]);
}
