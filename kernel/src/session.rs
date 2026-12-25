//! After boot the shell runs (Phase 5.6); when it ends (`exit`, or a crash) a new one starts.
//! If it keeps ending right after starting, the kernel stops trying and says so. On images with
//! the desktop that comes first: leaving it (F12) gives a shell, and `exit` there goes back.

use crate::drivers::console;
use crate::proc::ExitStatus;
use crate::{fs, klogln, kprintln, proc, sched, time};
use core::sync::atomic::{AtomicBool, Ordering};

const PROGRAM: &str = "/boot/apps/shell";
/// Ends this soon after starting count as "right after starting".
const QUICK_MS: u64 = 2000;
const QUICK_LIMIT: u32 = 3;

/// Test builds: each time the shell ends, what the screen shows is read back from the pixels
/// into the serial log (for `make test-shell`).
static DUMP_SCREEN: AtomicBool = AtomicBool::new(false);

pub fn start(dump_screen: bool) {
    DUMP_SCREEN.store(dump_screen, Ordering::Relaxed);
    sched::spawn("session", keep);
}

/// Run the desktop until it ends. True if it was there and the user left it on purpose, so that
/// it makes sense to come back to it.
fn desktop() -> bool {
    let Some(file) = fs::archive_file("/boot/ui/desktop") else { return false };
    crate::display::enable(true);
    let status = match proc::spawn_elf("desktop", file, 0) {
        Ok(pid) => {
            let status = proc::wait(pid, u64::MAX / 4000);
            klogln!("[hydrogen] desktop ended {:?}", status);
            Some(status)
        }
        Err(e) => {
            klogln!("[hydrogen] desktop failed {:?}", e);
            None
        }
    };
    crate::display::enable(false);
    console::reclaim();
    status == Some(ExitStatus::Exited(0))
}

fn keep() {
    let mut desktop_works = desktop();
    let mut quick = 0;
    let mut first = true;
    loop {
        let Some(file) = fs::archive_file(PROGRAM) else {
            return kprintln!("[hydrogen] shell: {} is missing", PROGRAM);
        };
        let pid = match proc::spawn_elf("shell", file, 0) {
            Ok(pid) => pid,
            Err(e) => return kprintln!("[hydrogen] shell: cannot start ({:?})", e),
        };
        klogln!("[hydrogen] shell: started (pid {})", pid);
        // A missing or broken shell must never count as a successful boot. Later
        // launches (including an intentional exit) are part of the same session.
        if first {
            klogln!("[hydrogen] phase 5 boot complete");
            first = false;
        }
        let started = time::uptime_ms();
        let status = proc::wait(pid, u64::MAX / 4000);
        if DUMP_SCREEN.load(Ordering::Relaxed) {
            for row in console::screen_rows().iter().filter(|r| !r.is_empty()) {
                klogln!("[hydrogen] screen shows: {}", row);
            }
        }
        if desktop_works && status == ExitStatus::Exited(0) {
            klogln!("[hydrogen] shell ended; back to the desktop");
            desktop_works = desktop();
            quick = 0;
            continue;
        }
        quick = if time::uptime_ms() - started < QUICK_MS { quick + 1 } else { 0 };
        if quick >= QUICK_LIMIT {
            return kprintln!("[hydrogen] shell: ended {} times right after starting; not starting it again", QUICK_LIMIT);
        }
        kprintln!("[hydrogen] shell ended ({:?}); starting a new one", status);
    }
}
