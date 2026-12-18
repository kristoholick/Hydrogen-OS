"""Deliberately break real boot evidence. A partial or later failed boot must not pass."""
from pathlib import Path
import runpy
import sys

check = runpy.run_path(str(Path(__file__).with_name("check-boot.py")))["check"]
log = Path(sys.argv[1]).read_text(errors="replace")
marker = "[hydrogen] phase 5 boot complete"
panic = "[hydrogen] PANIC at test:1:1: injected\n[hydrogen] halted\n"
fault = log.split("[hydrogen] shell: started")[0] + panic

for sample, status, expected_panic in [(log, "shell-ready", False), (fault, "panic", True)]:
    error = check(sample, status, expected_panic)
    if error:
        sys.exit(f"[test] FAIL: valid baseline rejected ({error})")

cases = {
    "old boot message": (log.replace("phase 5 boot", "phase 4 boot"), "shell-ready", False),
    "boot repeated": (log + "\n" + marker, "shell-ready", False),
    "missing shell": (log.replace("shell: started", "shell: missing"), "shell-ready", False),
    "different shell": (log.replace("screen] /> ", "screen] ? "), "shell-ready", False),
    "late panic": (log + "\n" + panic, "shell-ready", False),
    "timer error": (log.replace("timer ok", "timer check FAILED"), "shell-ready", False),
    "timeout": (log, "timeout", False),
    "unexpected exit": (log, "qemu-exited", False),
    "monitor failure": (log, "monitor-failed", False),
    "panic on normal boot": (fault, "panic", False),
    "no expected panic": (log, "shell-ready", True),
    "incomplete panic": (fault.replace("[hydrogen] halted", ""), "panic", True),
}
for label, args in cases.items():
    if not check(*args):
        sys.exit(f"[test] FAIL: accepted {label}")
print(f"[test] ok: rejected {len(cases)} deliberately broken boot logs and outcomes")
