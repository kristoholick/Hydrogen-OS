"""Held keys and input delay (make test-input). WSL only; emulated keyboards in QEMU.

Runs the `keys` program on three emulated controllers at once: interrupts by MSI-X, by MSI, and
none at all (then the driver has to look by itself)."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import random
import re
import sys
import time

sys.path.insert(0, str(Path(__file__).parent))
sys.dont_write_bytecode = True
from guest import Guest

W, A, SPACE, UP, CTRL, SHIFT, ESC = 26, 4, 44, 82, 224, 225, 41
CONTROLLERS = [("msix", "qemu-xhci,msi=off,msix=on", "interrupts by MSI-X"),
               ("msi", "qemu-xhci,msi=on,msix=off", "interrupts by MSI"),
               ("none", "qemu-xhci,msi=off,msix=off", "no interrupts (looking every 10 ms)")]


def run(name, usb, kind):
    out = []

    def check(ok, what, got=""):
        out.append((ok, f"{name}: {what}" + ("" if ok else f"\n      got: {str(got)[-900:]}")))

    with Guest("build/hardware-shell.iso", f"build/test-input/{name}", nic=None, usb=usb) as g:
        g.shell()
        check(kind in g.since(0), f"the controller runs with {kind}", re.findall("usb: xHCI.*", g.since(0)))

        def events(at, count, seconds=3):
            """The next `count` changes `keys` reports after `at`: (key, down, age)."""
            end = time.monotonic() + seconds
            while True:
                found = re.findall(r"keys: (\d+) (down|up) age (\d+) us\n", g.since(at))
                if len(found) >= count or time.monotonic() > end:
                    return [(int(k), d == "down", int(age)) for k, d, age in found]
                time.sleep(.005)

        def start():
            at = g.mark()
            g.type("keys\n")
            g.wait("Press and hold", at)

        start()
        # Walk forward, run, strafe, fire: each key goes down and up exactly once, in order.
        script = [("w", 1), ("shift", 1), ("a", 1), ("a", 0), ("ctrl", 1), ("spc", 1), ("shift", 0), ("up", 1),
                  ("ctrl", 0), ("w", 0), ("up", 0), ("spc", 0)]
        codes = {"w": W, "shift": SHIFT, "a": A, "ctrl": CTRL, "spc": SPACE, "up": UP}
        at = g.mark()
        for key, down in script:
            g.press(key, bool(down))
            time.sleep(.03)
        got = [(k, d) for k, d, _ in events(at, len(script))]
        check(got == [(codes[k], bool(d)) for k, d in script], "12 changes with up to 5 keys held arrive in order", got)
        check("held: W + Shift + A\n" in g.since(at) and g.since(at).rstrip().endswith("held: nothing"),
              "the program knows what is held", g.since(at))

        at = g.mark()
        g.press("w", True)
        time.sleep(1)
        got = events(at, 1)
        check([e[:2] for e in got] == [(W, True)], "a key held for a second is reported once", got)

        # Pull the keyboard out with W still held.
        g.monitor("device_del kbd")
        got = events(at, 2)
        check([e[:2] for e in got] == [(W, True), (W, False)], "pulling the keyboard out lets the key go", got)
        at = g.mark()
        g.monitor("device_add usb-kbd,bus=x1.0,id=kbd2")
        g.wait("keyboard .* ready", at)
        time.sleep(.3)

        # Delay from the hardware's report to the program, at random moments.
        # Without interrupts one report is taken every 10 ms, so a key takes 20 to go down and up: faster than that, QEMU's keyboard
        # has to throw some away.
        pause = .03 if "no interrupts" in kind else .012
        rnd = random.Random(7)
        at = g.mark()
        for i in range(150):
            g.press("a", i % 2 == 0)
            time.sleep(pause + rnd.random() * .02)
        got = events(at, 150)
        ages = sorted(age for _, _, age in got)
        check([(k, d) for k, d, _ in got] == [(A, i % 2 == 0) for i in range(150)], "150 quick changes all arrive in order", len(ages))
        if ages:
            text = f"typical {ages[len(ages) // 2]} us, 95% within {ages[len(ages) * 95 // 100]} us, worst {ages[-1]} us"
            limit = 2000 if "no interrupts" not in kind else 25_000
            check(ages[len(ages) * 95 // 100] < limit, f"hardware to program: {text}", ages[-20:])
        check("an interrupt did not arrive" not in g.since(0), "no interrupt went missing")

        # Afterwards the keys belong to the shell again, however the program ended.
        at = g.mark()
        g.key("esc")
        g.wait(r"screen\] bye", at)
        g.wait(r"screen\] /> ", at)
        check(g.run("echo typed Text!") == "typed Text!", "typing works again after the program")
        out3 = g.run("keys forget")
        check("ended with code 3" in out3 and g.run("echo still here") == "still here",
              "a program that ends without giving the keys back does not keep them", out3)
        start()
        g.shot("keys")
        g.key("esc")
        g.wait(r"screen\] /> ", at + 1)
        time.sleep(.3)
        check("0  shell" in g.run("ps"), "a second run ends cleanly too")
    return out


with ThreadPoolExecutor() as pool:
    results = [r for part in pool.map(lambda c: run(*c), CONTROLLERS) for r in part]
for ok, what in results:
    print(("ok:   " if ok else "FAIL: ") + what)
bad = sum(not ok for ok, _ in results)
print("PASS" if not bad else f"FAILED: {bad}")
sys.exit(bool(bad))
