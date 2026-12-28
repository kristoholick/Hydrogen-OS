"""One program with the whole screen (make test-screen). WSL only; emulated screens in QEMU.

    python3 tools/test-screen.py [pictures] [speed] [1920x1080 ...]    (everything unless told)

Pictures of several shapes are compared pixel by pixel with what this file works out by itself."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import sys
import time

sys.path.insert(0, str(Path(__file__).parent))
sys.dont_write_bytecode = True
from guest import Guest

SCREENS = ["1280x800", "1600x1000", "1920x1080"]
# DOOM's size, an old monitor's, the screen's own, tall, tiny, larger than the screen.
PICTURES = [(320, 200), (640, 480), None, (90, 300), (1, 1), (2000, 1100)]
results = []


def expected(w, h, width, height):
    """The rows of the screen with screen-test's pattern on it, as large as fits, black around."""
    if w * height <= h * width:
        out_w, out_h = max(w * height // h, 1), height
    else:
        out_w, out_h = width, max(h * width // w, 1)
    left, top = (width - out_w) // 2, (height - out_h) // 2
    columns = [x * w // out_w for x in range(out_w)]

    def row(y):
        line = b"".join(bytes((x * 5 & 255, y * 3 & 255, x // 51 * 16 + y // 85 & 255)) for x in columns)
        return bytes(3 * left) + line + bytes(3 * (width - left - out_w))

    source = {y: row(y) for y in {y * h // out_h for y in range(out_h)}}
    empty = bytes(3 * width)
    return [empty] * top + [source[y * h // out_h] for y in range(out_h)] + [empty] * (height - top - out_h)


def colors(rows):
    return {bytes(row[i:i + 3]) for row in rows for i in range(0, len(row), 3)}


def run(size):
    out = []
    width, height = map(int, size.split("x"))

    def check(ok, what, got=""):
        out.append((bool(ok), f"{size}: {what}" + ("" if ok else f"\n      got: {str(got)[-900:]}")))

    def picture(g, name):
        """The rows of the screen, three bytes a pixel."""
        g.shot(name)  # to look at
        file = g.out / f"{name}.ppm"
        g.qmp("screendump", filename=str(file))
        magic, dimensions, depth, pixels = file.read_bytes().split(b"\n", 3)
        file.unlink()
        assert (magic, dimensions, depth) == (b"P6", f"{width} {height}".encode(), b"255"), (magic, dimensions, depth)
        return [pixels[y * width * 3:(y + 1) * width * 3] for y in range(height)]

    with Guest("build/hardware-shell.iso", f"build/test-screen/{size}", nic=None, size=size) as g:
        g.shell()

        sizes = [p or (width, height) for p in PICTURES]
        at = g.mark()
        g.type("screen-test picture " + " ".join(f"{w} {h}" for w, h in sizes) + "\n")
        for w, h in sizes:
            g.wait(f"showing {w} x {h}\n", at)
            seen = picture(g, f"{w}x{h}")
            wrong = [y for y, (a, b) in enumerate(zip(seen, expected(w, h, width, height), strict=True)) if a != b]
            check(not wrong, f"a {w} x {h} picture is right in every pixel, whatever is written meanwhile", f"wrong rows {wrong[:9]}...")
            g.key("spc")
        g.wait(r"screen\] /> ", at)

        text = g.run("screen-test refuse")
        said = re.findall(r"\] (right|WRONG): (.*)", g.since(at))
        check(len(said) == 20 and all(r == "right" for r, _ in said) and "code" not in text,
              "20 wrong and right requests are answered as they should", [s for s in said if s[0] != "right"] or text)

        # The text is as if the game had never had the screen, with what it wrote meanwhile. Only
        # the last letter of the command differs, so only pixels in that one row of text may.
        looks = []
        for mode in ("plain", "game!"):
            g.run("ls /boot")
            g.run("clear")
            said = g.run("screen-test " + mode)
            check(said.count("of the text") == 5, f"{mode} writes its 5 lines", said)
            time.sleep(.2)
            looks.append(picture(g, "text-" + mode.strip("!")))
        differs = [y for y, (a, b) in enumerate(zip(*looks, strict=True)) if a != b]
        letter = 8 * (2 if height >= 1000 else 1)
        check(differs and differs[-1] - differs[0] < letter and len(colors(looks[1])) == 2,
              "all text is back after a game, with what it wrote", differs)

        def back(what, end):
            """The shell answers, types and shows text again."""
            check(end, f"{what}: the shell says so", end)
            check(g.run("echo Still here!") == "Still here!", f"{what}: typing works")
            check(len(colors(picture(g, "after"))) == 2, f"{what}: only text on the screen")

        back("a crash", "stopped by the kernel" in g.run("screen-test crash"))
        back("ending without giving it back", "code" not in g.run("screen-test forget"))
        for mode in ("freeze", "sleep", "wait", "keys"):
            at = g.mark()
            g.type(f"screen-test {mode}\n")
            g.wait(f"ready to {mode}", at)
            time.sleep(.3)
            began = time.monotonic()
            for k in ("ctrl", "alt", "esc"):
                g.press(k, True)
                time.sleep(.03)
            g.wait(r"screen\] /> ", at, 5)
            took = time.monotonic() - began
            for k in ("esc", "alt", "ctrl"):
                g.press(k, False)
                time.sleep(.03)
            said = g.since(at)
            back(f"Ctrl+Alt+Esc in '{mode}'", "closed with Ctrl+Alt+Esc" in said and "went on" not in said)
            check(took < 1, f"Ctrl+Alt+Esc in '{mode}' takes less than a second", took)
        # Without a game it does nothing, and Esc alone or with one of the two does not close one.
        g.key("ctrl-alt-esc", pause=.2)
        check(g.run("echo fine") == "fine", "Ctrl+Alt+Esc in the shell does nothing")
        at = g.mark()
        g.type("screen-test keys\n")
        g.wait("ready to keys", at)
        for k in ("esc", "ctrl-esc", "alt-esc", "ctrl-alt-a"):
            g.key(k, pause=.15)
        check("closed" not in g.since(at), "Esc, Ctrl+Esc and Alt+Esc do not close a game", g.since(at))
        g.key("ctrl-alt-esc", pause=.15)
        g.wait(r"screen\] /> ", at)
        names = re.findall(r"^\S+ +\d+ +\S+  (\S+)|^ +\d+ +\S+  (\S+)", g.run("ps"), re.M)
        check("shell" in str(names) and "screen-test" not in str(names).replace("nap", ""), "nothing is left running", names)
    return out


def speed(size):
    """Frames per second, with nothing else going on."""
    out = []
    with Guest("build/hardware-shell.iso", f"build/test-screen/speed-{size}", nic=None, size=size) as g:
        g.shell()
        for command, seconds in (("stars", 5), ("stars fast", 2), ("stars fast " + size.replace("x", " "), 2)):
            at = g.mark()
            g.type(command + "\n")
            g.wait(r"stars: \d+ pictures in", at)
            g.press("right", True)
            time.sleep(seconds)
            g.press("right", False)
            g.key("esc")
            said = g.wait(r"screen\] stars: (\d+) pictures in [\d.]+ seconds, ([\d.]+) a second, longest wait (\d+) ms", at)
            g.wait(r"screen\] /> ", at)
            rate, longest = float(said[2]), int(said[3])
            ok = 59 <= rate <= 61 and longest <= 25 if command == "stars" else rate >= 60
            out.append((ok, f"{size}: {command}: {rate} pictures a second, longest wait {longest} ms"))
        # A look at it, apart from the measuring: QEMU stops the guest while it saves a picture.
        at = g.mark()
        g.type("stars\n")
        g.wait(r"stars: \d+ pictures in", at)
        g.shot("stars")
        g.key("esc")
        g.wait(r"screen\] /> ", at)
    return out


parts = [p for p in ("pictures", "speed") if p in sys.argv] or ["pictures", "speed"]
SCREENS = [s for s in SCREENS if s in sys.argv] or SCREENS
if "pictures" in parts:
    with ThreadPoolExecutor() as pool:
        results += [r for part in pool.map(run, SCREENS) for r in part]
if "speed" in parts:
    for size in SCREENS:
        results += speed(size)
for ok, what in results:
    print(("ok:   " if ok else "FAIL: ") + what)
bad = sum(not ok for ok, _ in results)
assert results, "nothing was tested"
print("PASS" if not bad else f"FAILED: {bad}")
sys.exit(bool(bad))
