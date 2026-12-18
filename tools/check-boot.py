"""Validate final serial output even if the VM stopped after printing expected text."""
from pathlib import Path
import re
import sys


def check(log, status, panic):
    expected = "panic" if panic else "shell-ready"
    if status != expected:
        return f"VM stopped with {status}, expected {expected}"
    lines = log.splitlines()
    panics = [line for line in lines if line.startswith("[hydrogen] PANIC at ")]
    if len(panics) != int(panic):
        return f"unexpected panic count {len(panics)}"
    for line in lines:
        if line.startswith(("[hydrogen] timer check FAILED", "[hydrogen] boot failed")):
            return line
    marker = "[hydrogen] phase 5 boot complete"
    if lines.count(marker) != int(not panic):
        return "incorrect number of Phase 5 boot messages"
    if panic:
        if "[hydrogen] halted" not in lines:
            return "panic did not finish"
        return None
    started = re.search(r"^\[hydrogen\] shell: started \(pid (\d+)\)$", "\n".join(lines), re.M)
    if not started or lines.index(started[0]) > lines.index(marker):
        return "boot completed without starting the shell"
    if f"[shell {started[1]} screen] /> " not in lines:
        return "first shell did not reach its prompt"
    return None


if __name__ == "__main__":
    out = Path(sys.argv[1])
    error = check((out / "serial.log").read_text(errors="replace"), sys.argv[2], sys.argv[3] == "1")
    if error:
        sys.exit(f"[test] FAIL: {error}")
    if not (out / "frame.png").is_file() or not (out / "qemu.log").is_file():
        sys.exit("[test] FAIL: missing screenshot or QEMU log")
