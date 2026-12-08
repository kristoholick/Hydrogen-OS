//! Checks programs starting programs (Phase 5.5), using `spawn-test` (see its source).

use super::elf::file;
use crate::mm::{heap, pmm};
use crate::proc::{self, ExitStatus};
use crate::{fs, kprintln, sched, time};

/// Remove everything the programs left in /tmp.
fn clear_tmp() {
    for (path, _, _) in fs::walk("/tmp").into_iter().rev() {
        fs::with(|f| f.remove(&path)).expect("remove from /tmp");
    }
}

pub fn run() {
    let snapshot = || {
        let h = heap::stats();
        (pmm::stats().free_frames, h.live, h.bytes_in_use, sched::thread_count(), proc::family_counts())
    };
    clear_tmp();
    let mut before = None;
    // Twice: lists the kernel keeps for reuse reach their full size in the first round.
    for round in 0..2 {
        if round == 1 {
            before = Some(snapshot());
        }
        let family = proc::family_counts();
        let pid = proc::spawn_elf("spawn-test", file("spawn-test"), 0).expect("cannot start spawn-test");
        assert_eq!(proc::wait(pid, 60_000), ExitStatus::Exited(0), "spawn-test found a problem");
        // The orphaned grandchild (300 ms) ends by itself; then nothing of the family is left.
        let start = time::uptime_ms();
        while proc::family_counts() != family {
            assert!(time::uptime_ms() - start < 10_000, "family left over: {:?} instead of {:?}", proc::family_counts(), family);
            sched::sleep_ms(10);
        }
        clear_tmp();
        if round == 0 {
            kprintln!("[hydrogen] selftest spawn: ok (programs started programs from /boot and /tmp, with arguments; exit codes, crashes, refusals and the limit all right)");
            kprintln!("[hydrogen] selftest spawn: ok (an orphaned grandchild ended by itself; no status or link left behind)");
        }
    }
    // Threads may still be on their way out: wait until the counts settle.
    let start = time::uptime_ms();
    while snapshot() != before.unwrap() && time::uptime_ms() - start < 2000 {
        sched::sleep_ms(10);
    }
    assert_eq!(snapshot(), before.unwrap(), "leak: (free frames, heap blocks, heap bytes, threads, family) changed");
    kprintln!("[hydrogen] selftest spawn: ok (nothing leaked over a second round)");
}
