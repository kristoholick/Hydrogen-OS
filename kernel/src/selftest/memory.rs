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
    low_memory();
}

/// While other programs hold everything they can get, neither writing files to memory nor
/// starting a big program may use up what the kernel keeps for itself.
fn low_memory() {
    const NEAR: u64 = KERNEL_RESERVE + (2 << 20);
    let free = || pmm::stats().free_frames as u64 * 4096;
    if free() > 8 * MEMORY_LIMIT {
        return; // a big machine: these few programs cannot use it up
    }
    // The writer first, while there is room for it: it opens its file and waits for the go.
    let writer = proc::spawn_elf("file-test", file("file-test"), 5).expect("cannot start file-test");
    while crate::fs::with(|f| f.lookup("/tmp/low")).is_err() {
        assert!(sched::is_alive(writer), "file-test ended before it began");
        sched::sleep_ms(5);
    }
    let mut holders = Vec::new();
    while free() > NEAR {
        assert!(holders.len() < 10, "the memory never ran low");
        holders.push(run_test(4));
        // it holds what it could get once the amount has stopped changing
        let mut last = 0;
        while last != free() {
            last = free();
            sched::sleep_ms(50);
        }
    }
    let make = |path: &str| {
        crate::fs::with(|f| f.create_file(path, alloc::borrow::Cow::Borrowed(b""))).expect("signal file");
    };
    make("/tmp/go");
    let mut lowest = free();
    while sched::is_alive(writer) {
        lowest = lowest.min(free());
        sched::sleep_ms(1);
    }
    assert_eq!(proc::wait(writer, 1000), ExitStatus::Exited(0), "file-test found a problem");
    // The file is still there: what it took can be seen even if it all happened between two looks.
    lowest = lowest.min(free());
    // 8 MiB more than its file holds: fits only by taking half of the kernel's reserve.
    let big = proc::spawn_elf("big", &with_extra_memory(file("hello-a"), 8 << 20), 0);
    make("/tmp/release");
    for pid in holders {
        assert_eq!(proc::wait(pid, 20_000), ExitStatus::Exited(0));
    }
    for path in ["/tmp/low", "/tmp/go", "/tmp/release"] {
        crate::fs::with(|f| f.remove(path)).expect("clean up /tmp");
    }
    assert!(lowest + (1 << 20) >= KERNEL_RESERVE, "files left the kernel only {} KiB", lowest >> 10);
    assert!(big.is_err(), "a big program was started from the kernel's reserve");
    kprintln!("[hydrogen] selftest program memory: ok (files and big programs are refused when memory is low; {} MiB stayed free)", lowest >> 20);
}

/// The same program, but its last segment asks for `extra` more bytes of (zeroed) memory.
fn with_extra_memory(file: &[u8], extra: u64) -> Vec<u8> {
    let mut out = file.to_vec();
    let word = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let half = |b: &[u8], at: usize| u16::from_le_bytes(b[at..at + 2].try_into().unwrap()) as usize;
    let (table, size, count) = (word(&out, 32) as usize, half(&out, 54), half(&out, 56));
    let last = (0..count)
        .map(|i| table + i * size)
        .filter(|&h| out[h..h + 4] == [1, 0, 0, 0]) // to be loaded
        .max_by_key(|&h| word(&out, h + 16))
        .expect("no segment");
    let bytes = word(&out, last + 40) + extra;
    out[last + 40..last + 48].copy_from_slice(&bytes.to_le_bytes());
    out
}
