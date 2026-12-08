#!/usr/bin/env python3
"""usage: tools/sendkeys.py '<text>'

Prints QEMU monitor commands (`sendkey ...;`) that type the text on a US keyboard, for
test-boot.sh's MONITOR. `<ret>` (or a real newline) is Enter, `<bs>` is Backspace."""
import sys

NAMED = {" ": "spc", ".": "dot", "/": "slash", "-": "minus", "=": "equal", ",": "comma",
         ";": "semicolon", "'": "apostrophe", "\n": "ret"}
SHIFTED = {"\"": "apostrophe", "!": "1", "_": "minus", ":": "semicolon", "?": "slash", "+": "equal"}


def keys(text):
    i = 0
    while i < len(text):
        for token, key in (("<ret>", "ret"), ("<bs>", "backspace")):
            if text.startswith(token, i):
                yield key
                i += len(token)
                break
        else:
            c = text[i]
            i += 1
            if c.isascii() and c.islower() or c.isdigit():
                yield c
            elif c.isascii() and c.isupper():
                yield "shift-" + c.lower()
            elif c in NAMED:
                yield NAMED[c]
            elif c in SHIFTED:
                yield "shift-" + SHIFTED[c]
            else:
                sys.exit(f"sendkeys.py: no key for {c!r}")


print("".join(f"sendkey {k};" for k in keys(sys.argv[1])))
