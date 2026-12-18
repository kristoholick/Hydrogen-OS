//! Time since boot.
//!
//! The timer interrupt (100 Hz) drives the scheduler, but time itself is read from the CPU's cycle
//! counter (TSC) once it has been measured against the PIT: an interrupt that is lost (interrupts
//! off too long, or a paused virtual CPU) would otherwise lose time for good. CPUs whose counter is
//! not steady fall back to counting interrupts.

use core::sync::atomic::{AtomicU64, Ordering};

pub const HZ: u32 = 100;
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static USER_TICKS: AtomicU64 = AtomicU64::new(0);
/// Cycles per tick; 0 = time is counted in interrupts.
static TSC_PER_TICK: AtomicU64 = AtomicU64::new(0);
/// Cycle count that corresponds to tick 0.
static TSC_ZERO: AtomicU64 = AtomicU64::new(0);

pub(crate) fn tsc() -> u64 {
    // SAFETY: rdtsc exists on every x86-64 CPU and has no side effects.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Called from the timer interrupt; `user` = it interrupted a program in ring 3.
pub fn on_tick(user: bool) {
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    if user {
        USER_TICKS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Is the cycle counter safe to keep time with? It must run at a fixed rate whatever the CPU's
/// speed or sleep state ("invariant TSC"); hypervisors provide such a counter too.
pub fn tsc_is_steady() -> bool {
    let invariant = core::arch::x86_64::__cpuid(0x8000_0000).eax >= 0x8000_0007
        && core::arch::x86_64::__cpuid(0x8000_0007).edx & (1 << 8) != 0;
    let hypervisor = core::arch::x86_64::__cpuid(1).ecx & (1 << 31) != 0;
    invariant || hypervisor
}

/// Called with interrupts disabled. Keep fractional ticks across a rate change.
/// Sample the counter once so the time spent switching also counts.
pub fn use_tsc(tsc_per_ms: u64) {
    let per_tick = tsc_per_ms * 1000 / HZ as u64;
    if per_tick == 0 {
        return;
    }
    let now = tsc();
    let elapsed = match TSC_PER_TICK.load(Ordering::Relaxed) {
        0 => interrupts().wrapping_mul(per_tick),
        previous => {
            let cycles = now.wrapping_sub(TSC_ZERO.load(Ordering::Relaxed));
            (u128::from(cycles) * u128::from(per_tick) / u128::from(previous)) as u64
        }
    };
    TSC_ZERO.store(now.wrapping_sub(elapsed), Ordering::Relaxed);
    TSC_PER_TICK.store(per_tick, Ordering::Relaxed);
}

/// Cycles per millisecond, as measured at boot (0 = no steady clock).
pub fn tsc_per_ms() -> u64 {
    TSC_PER_TICK.load(Ordering::Relaxed) * HZ as u64 / 1000
}

pub fn steady() -> bool {
    TSC_PER_TICK.load(Ordering::Relaxed) != 0
}

/// Ticks (1/HZ s) since boot.
pub fn ticks() -> u64 {
    match TSC_PER_TICK.load(Ordering::Relaxed) {
        0 => INTERRUPTS.load(Ordering::Relaxed),
        per_tick => tsc().wrapping_sub(TSC_ZERO.load(Ordering::Relaxed)) / per_tick,
    }
}

pub fn uptime_ms() -> u64 {
    match TSC_PER_TICK.load(Ordering::Relaxed) {
        0 => ticks() * 1000 / HZ as u64,
        per_tick => tsc().wrapping_sub(TSC_ZERO.load(Ordering::Relaxed)) / (per_tick * HZ as u64 / 1000),
    }
}

/// Timer interrupts received. Falls behind `ticks()` when interrupts are blocked or lost.
pub fn interrupts() -> u64 {
    INTERRUPTS.load(Ordering::Relaxed)
}

/// Ticks that arrived while a program was running in ring 3.
pub fn user_ticks() -> u64 {
    USER_TICKS.load(Ordering::Relaxed)
}
