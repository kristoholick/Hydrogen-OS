//! Checks extra memory for programs (Phase 5.1), using `memory-test` (see its source).

use super::elf::file;
use crate::mm::{heap, pmm};
use crate::proc::{self, ExitStatus, KERNEL_RESERVE, MEMORY_LIMIT};
use crate::{kprintln, sched};
use alloc::vec::Vec;

fn run_test(mode: u64) -> proc::Pid {
    proc::spawn_elf("memory-test", file("memory-test"), mode).expect("cannot start memory-test")
}

pub fn run() {
    let snapshot = || {
        let h = heap::stats();
        (pmm::stats().free_frames, h.live, h.bytes_in_use, sched::thread_count())
    };
    let before = snapshot();

    let pids = [run_test(0), run_test(0)];
    for pid in pids {
        assert_eq!(proc::wait(pid, 20_000), ExitStatus::Exited(0), "memory-test found a problem");
    }
    kprintln!("[hydrogen] selftest program memory: ok (two copies at once, each with its own heap)");

    for mode in [1, 2] {
        assert_eq!(proc::wait(run_test(mode), 5000), ExitStatus::Killed("PAGE FAULT"), "memory-test {mode} was not stopped");
    }
    kprintln!("[hydrogen] selftest program memory: ok (pages given back and heap code can't be used)");

    // Five greedy copies at once. Whether the machine runs low depends on its memory; it must
    // be refused cleanly either way, and the kernel keeps its reserve.
    const COPIES: u64 = 5;
    let free = pmm::stats().free_frames as u64 * 4096;
    proc::lowest_free_seen();
    let pids: Vec<_> = (0..COPIES).map(|_| run_test(3)).collect();
    let codes: Vec<_> = pids.into_iter().map(|pid| proc::wait(pid, 20_000)).collect();
    let lowest = proc::lowest_free_seen();
    // Page tables of requests running at the same time are not counted in advance: a few pages.
    assert!(lowest + (1 << 20) >= KERNEL_RESERVE, "programs left the kernel only {} KiB", lowest >> 10);
    if free < COPIES * MEMORY_LIMIT {
        assert!(lowest < KERNEL_RESERVE + (8 << 20), "the copies stopped {} MiB before the reserve", lowest.saturating_sub(KERNEL_RESERVE) >> 20);
    }
    let low = codes.iter().filter(|&&c| c == ExitStatus::Exited(0)).count();
    let limit = codes.iter().filter(|&&c| c == ExitStatus::Exited(1)).count();
    assert_eq!(low + limit, codes.len(), "a greedy copy failed: {codes:?}");
    if free > COPIES * MEMORY_LIMIT + (32 << 20) {
        assert_eq!(low, 0, "{} MiB free, yet a copy was told the machine is low", free >> 20);
    }
    kprintln!("[hydrogen] selftest program memory: ok ({} greedy copies: {} stopped at the limit, {} because memory ran low; {} MiB were free, never less than {} MiB)",
        COPIES, limit, low, free >> 20, lowest >> 20);
    drop(codes); // counted below otherwise

    assert_eq!(snapshot(), before, "leak: (free frames, heap blocks, heap bytes, threads) changed");
    kprintln!("[hydrogen] selftest program memory: ok (all memory came back)");
}
