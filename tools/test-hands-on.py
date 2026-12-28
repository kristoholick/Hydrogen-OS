"""Use the system as a person would: every shell command and program, then the desktop.

    python3 tools/test-hands-on.py shell      (build/hardware-shell.iso)
    python3 tools/test-hands-on.py desktop    (build/hydrogen.iso)

Everything is typed on an emulated USB keyboard or done with the emulated mouse, and judged by
what reaches the screen. WSL only; only image files and a private Ethernet peer."""
from pathlib import Path
import re
import sys
import time

sys.path.insert(0, str(Path(__file__).parent))
sys.dont_write_bytecode = True
from guest import Guest, Peer

SOUND = ["-audiodev", "none,id=snd", "-device", "ich9-intel-hda", "-device", "hda-output,audiodev=snd"]
failures = []


def check(ok, what, got=""):
    print(("ok:   " if ok else "FAIL: ") + what, flush=True)
    if not ok:
        failures.append(what)
        print("      got:", repr(got)[:1500])


def fnv1a(data):
    h = 0xcbf29ce484222325
    for b in data:
        h = (h ^ b) * 0x100000001b3 & (1 << 64) - 1
    return h


# What is typed, and what must be on the screen before the next prompt (all of it).
COMMANDS = [
    ("help", ["Commands:", "ls [folder ...]", "Programs: abuse-test crash-test"]),
    ("pwd", ["/"]),
    ("ls", ["  boot/", "  tmp/"]),
    ("ls /tmp", ["(empty)"]),
    ("ls /boot /tmp", ["/boot:", "  hello.txt", "/tmp:", "(empty)"]),
    ("ls /boot/hello.txt /nope", ["101 bytes", "ls: /nope: not found"]),
    ("cd /boot/about", []),
    ("pwd", ["/boot/about"]),
    ("cat hydrogen.txt ../hello.txt", ["It is not Linux", "Hello from Hydrogen's boot files."]),
    ("cat /boot", ["cat: /boot: is a folder"]),
    ("cat", ["cat: which file?"]),
    ("cd ../../..", []),
    ("pwd", ["/"]),
    ("cd /boot/hello.txt", ["not a folder"]),
    ("echo \"two  spaces\" a\"b c\"d", ["two  spaces ab cd"]),
    ("echo !@#$%^&*()_+-={}[]|\\:;'<>,.?/~`", ["!@#$%^&*()_+-={}[]|\\:;'<>,.?/~`"]),
    ("echo \"open", ["missing closing \""]),
    ("\"\"", ["no such command or program: \"\""]),
    ("nosuch", ["no such command or program: nosuch"]),
    ("uptime", ["up 0 min"]),
    ("ps", ["PID PARENT  NAME", "0  shell"]),
    ("/boot", ["/boot: is a folder"]),
    ("boot/hello.txt", ["boot/hello.txt: not a program"]),
    ("hello-a", ["A1", "A5"]),
    ("boot/apps/hello-b", ["B1", "B5"]),
    ("memory-check", ["constants, variables and stack are fine"]),
    ("memory-test", ["program memory is fine"]),
    ("file-test", ["file-test: all checks passed"]),
    ("file-test nonsense", ["usage: file-test", "ended with code 1"]),
    ("spawn-test", ["spawn-test: all checks passed"]),
    ("spawn-test", ["spawn-test: all checks passed"]),  # again, with its files still in /tmp
    ("spawn-test exit 7", ["spawn-test: ended with code 7"]),
    ("abuse-test", ["abuse-test: every bad request was refused"]),
    ("crash-test", ["usage: crash-test NUMBER", "ended with code 99"]),
    ("crash-test 3", ["crash-test: stopped by the kernel"]),
    ("crash-test 18", ["crash-test: stopped by the kernel"]),
    ("shell", ["Hydrogen shell. Type help"]),
    ("exit", ["bye"]),  # the inner one
    ("stars 5 5", ["stars: use it as", "ended with code 1"]),
    ("screen-test refuse", []),
    ("screen-test crash", ["screen-test: stopped by the kernel"]),
    ("tone", ["tone: played 500 Hz stereo"]),
    ("net", ["DHCP address 10.7.0.42"]),
    ("net dns hydrogen.test", ["DNS hydrogen.test -> 10.7.0.1"]),
    ("net dns 10.7.0.1", ["DNS 10.7.0.1 -> 10.7.0.1"]),
    ("net dns invalid.test", ["net: no adapter or DNS answer"]),
    ("net get hydrogen.test", ["HTTP/1.0 200 OK", "Hello from Hydrogen!", "Received 79 bytes"]),
    ("net nonsense", ["net: usage:"]),
]


def shell():
    for nic in ["virtio-net", "e1000", "rtl8139"]:
        with Guest("build/hardware-shell.iso", f"build/hands-on/net-{nic}", SOUND, nic) as g:
            g.shell()
            if nic == "virtio-net":
                every_command(g)
            # Bigger than the receive buffer, so its ring wraps in the middle of a read.
            for i in range(3):
                at = g.mark()
                out = g.run("net get hydrogen.test /large", 30)
                want = f"net: {len(Peer.LARGE)} bytes, fnv1a {fnv1a(Peer.LARGE):016x}"
                check(want in g.since(at), f"{nic}: a {len(Peer.LARGE)} byte download arrives intact ({i + 1})", out)


def every_command(g):
    for line, wanted in COMMANDS:
        out = g.run(line, 60)
        missing = [w for w in wanted if w not in out]
        check(not missing and (wanted or not out.strip()), f"{line}", out)
    # Everything the desktop would need must still be there: nobody was left running.
    out = g.run("ps")
    check(len(out.splitlines()) == 2, "only the shell is left running", out)
    # The mouse must not disturb what is being typed.
    g.run("clear")
    g.type("echo mo")
    g.shot("mouse-before")
    for _ in range(5):
        g.monitor("mouse_move 20 10")
        time.sleep(.05)
    g.monitor("mouse_button 1")
    time.sleep(.05)
    g.monitor("mouse_button 0")
    time.sleep(.3)
    g.shot("mouse-after")
    check((g.out / "mouse-before.png").read_bytes() == (g.out / "mouse-after.png").read_bytes(),
          "moving and clicking the mouse leaves the shell's screen alone")
    check("mouse" in g.run("use"), "the line typed around it is whole")


def desktop():
    size = "1280x800"
    hits = {}
    for line in Path(f"build/visual/{size}/ui/hits").read_text().splitlines():
        name, i, *box = line.split()
        hits[name, int(i)] = [int(n) for n in box]
    with Guest("build/hydrogen.iso", "build/hands-on/desktop", SOUND, size=size) as g:
        g.wait("desktop ready realm=1", seconds=85)
        at = [640, 400]

        def same(a, b):
            return (g.out / f"{a}.png").read_bytes() == (g.out / f"{b}.png").read_bytes()

        def key(code, expect):
            start = g.mark()
            g.key(code)
            try:
                g.wait(expect, start, 6)
            except AssertionError as e:
                check(False, f"key {code}: {expect}", str(e))
            time.sleep(.12)

        def click(name, i, expect):
            x, y, w, h = hits[name, i]
            x, y = x + w // 2, y + h // 2
            dx, dy = x - at[0], y - at[1]
            while dx or dy:
                sx, sy = max(-100, min(100, dx)), max(-100, min(100, dy))
                g.monitor(f"mouse_move {sx} {sy}")
                time.sleep(.03)
                dx, dy = dx - sx, dy - sy
            at[:] = x, y
            time.sleep(.1)
            start = g.mark()
            g.monitor("mouse_button 1")
            time.sleep(.06)
            g.monitor("mouse_button 0")
            try:
                g.wait(expect, start, 6)
                check(True, f"click {name} {i}: {expect}")
            except AssertionError as e:
                check(False, f"click {name} {i}: {expect}", str(e))
            time.sleep(.15)

        # Kernel messages belong in the log, not across the desktop.
        time.sleep(.5)
        g.shot("aether")
        start = g.mark()
        g.monitor("device_add usb-kbd,bus=x1.0,id=late")
        g.wait("keyboard .* ready", start)
        g.monitor("device_del late")
        g.wait("device removed", start)
        time.sleep(.3)
        g.shot("aether-usb")
        check(same("aether", "aether-usb"), "plugging a USB device in and out leaves the desktop alone")

        for i in range(8):
            click("album", i, f"album={i} ")
        click("rail", 3, "app=0 realm=1 path=/ ")
        key("ret", "path=/boot ")
        key("down", "selected=1")
        key("down", "selected=2")
        key("down", "path=/boot rows=4 selected=3")
        key("ret", "path=/boot/ui ")
        for i in range(1, 10):
            key("down", f"selected={i}$|selected={i}\n")
        g.shot("second-page")
        key("backspace", "path=/boot rows=4 selected=3")
        check(True, "going up a folder lands on the folder just left")
        key("ret", "path=/boot/ui ")
        # A licence text: longer than the old preview, and with non-ASCII characters
        rows = int(g.wait(r"path=/boot/ui rows=(\d+)", 0).group(1))
        names = rows  # the listing is sorted; find "licenses" by walking to it
        for i in range(1, names):
            key("down", f"selected={i}\n")
            if i == LICENSES:
                break
        key("ret", "path=/boot/ui/licenses rows=3 ")
        start = g.mark()
        key("ret", r"path=/boot/ui/licenses/cinzel.txt rows=\d+")
        lines = int(re.search(r"cinzel.txt rows=(\d+)", g.since(start)).group(1))
        text = Path("tools/visual/licenses/cinzel.txt").read_text().splitlines()
        check(lines > len(text), f"the preview shows the whole {len(text)}-line text, long lines folded", lines)
        g.shot("preview")
        key("esc", "shown realm=1")

        # Closing the files in Aether also leaves the Keep's Archive page.
        key("e", "shown realm=2")
        key("c", "tab=1")
        key("q", "shown realm=1")
        click("rail", 0, "shown realm=1 .*tab=0")
        key("q", "shown realm=0")

        # A note longer than one line stays readable while it is typed.
        key("right", "card=1")
        key("ret", "app=1")
        note = "the quick brown fox jumps over the lazy dog and runs far away into the dark forest at night"
        g.type(note)
        time.sleep(.5)
        g.shot("note-1")
        g.type(" again")
        time.sleep(.5)
        g.shot("note-2")
        check(not same("note-1", "note-2"), "text past the first line of a note is shown")
        key("ret", "app=1")
        key("esc", "shown realm=0")

        for i in [4, 5, 6]:
            click(f"card{[1, 4, 5][i - 4]}", i, f"card={i} ")
        click("card6", 6, "app=6 realm=0")
        key("esc", "shown realm=0")
        click("open", 1, "app=12 realm=0")
        key("esc", "shown realm=0")
        click("nav0", 2, "shown realm=2")
        for i in [0, 1, 3, 4, 5, 6, 7, 8, 10]:
            click("slot", i, f"app={i} realm=2")
            key("esc", "shown realm=2")
        for i in [1, 2, 0]:
            click("tabs", i, f"tab={i}")
        # As fast as a person can press, both ways
        start = g.mark()
        for code in "qqeeqeqe":
            g.key(code)
        g.wait(r"(shown realm=2[^$]*){3}", start, 12)
        g.shot("keep")

        # Out to the shell and back, twice; the note and the screens survive.
        for i in range(2):
            start = g.mark()
            g.key("f12")
            g.wait(r"desktop ended Exited\(0\)", start)
            g.wait(r"screen\] /> ", start)
            out = g.run("cat /tmp/note.txt")
            check(out == note + " again", f"the note is in its file ({i + 1})", out)
            # A game in between, left with Esc and then with Ctrl+Alt+Esc.
            start = g.mark()
            g.type("stars\n")
            g.wait(r"stars: \d+ pictures in", start)
            g.key(["esc", "ctrl-alt-esc"][i])
            g.wait(r"screen\] /> ", start)
            check(["a second", "closed with"][i] in g.since(start), f"a game runs and ends ({i + 1})", g.since(start))
            start = g.mark()
            g.type("exit\n")
            g.wait("desktop ready realm=1", start, 30)
            time.sleep(.5)
            g.shot(f"aether-back-{i}")
            check(same("aether", f"aether-back-{i}"), f"exit goes back to an unchanged desktop ({i + 1})")


names = sorted(["licenses", "1600x1000", "1280x800", "1920x1080", "desktop"]
               + [p.name for p in Path("build/visual/1600x1000/ui").iterdir()])
names = [n for n in names if n != "1600x1000"]
LICENSES = names.index("licenses")

for part in sys.argv[1:] or ["shell", "desktop"]:
    {"shell": shell, "desktop": desktop}[part]()
print("PASS" if not failures else f"FAILED: {len(failures)}\n  " + "\n  ".join(failures))
sys.exit(bool(failures))
