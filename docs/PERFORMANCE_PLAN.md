# Plan: everyday features and gaming speed (PROPOSED 2026-12-25)

**Status (2026-12-28):** the owner chose the way to a first open-source game (DOOM). **G2 Quick input and
full-screen drawing for a program (from G5): done in QEMU.** The rest waits for its own OK, one step at a time.
Next on the way to DOOM: a small C library (new), then the game itself, without sound first. The game's code and data are other people's work under free licences: a separate add-on, not part of
Hydrogen, and nothing is downloaded without asking.

**Owner's request (2026-12-25):** useful features and programs like those of Windows 11, and a system
optimized for gaming.

**How the Windows part works.** The Windows 11 files are not decompiled and none of their code is copied:
the licence forbids it and Hydrogen stays original (same decision as 2026-11-25 and 2026-12-11). The features
below are common to every desktop system and are written from scratch.

## 1. What slows games down today (from the code)

| Limit | Where | Effect |
|---|---|---|
| The CPU's fast math (SSE/AVX) is off for programs | Decision 22, `arch/x86_64/cpu.rs` | All decimal math is done in software. Bad for anything 3D |
| One CPU core is used | `sched/` | 11 of the target PC's 12 threads do nothing |
| A program has one thread | `proc/` | Game logic, drawing and sound cannot run side by side |
| ~~Keyboard and mouse are checked every 10 ms, the desktop looks every 5 ms~~ **fixed (G2)** | `drivers/xhci.rs`, `desktop/src/main.rs` | A key took 31 ms on average to show on the desktop, now 2 ms |
| ~~Programs hear "key pressed", never "key released"~~ **fixed (G2)** | `input.rs` | Holding W to walk was impossible |
| Every pixel is copied by the CPU, without waiting for the screen | `display.rs` | Tearing, and a ceiling on frame rate |
| Sound plays one finished piece at a time and the program waits | `drivers/hda.rs` | No music with effects over it |

## 2. Steps for speed (each with its own tests and measurements before and after)

| Step | What gets built | Pass means |
|---|---|---|
| **G1 Fast math** | SSE/AVX for programs, saved and restored per thread; programs built for speed | Registers never mix between programs; a math benchmark shows the gain |
| **G2 Quick input** ✅ | USB interrupts instead of polling, a program wakes on input, key-up events | Key to program in under 2 ms in QEMU; held keys work |
| **G3 All cores** | Start the other CPU cores, one queue per core, safe locks | The whole suite passes on 1, 2 and 12 cores; work spreads across them |
| **G4 Threads** | Several threads per program, waiting on each other without burning CPU | A benchmark with 4 threads runs close to 4 times as fast |
| **G5 Full-screen games** (partly ✅) | ✅ A program can own the screen and hands over whole pictures, 60 a second. Open: waiting for the monitor's refresh, which needs a graphics driver | No torn frames in a recorded test; frame times logged |
| **G6 Sound stream** | Continuous sound and a mixer | Music and effects together with no gaps in the recording |
| **G7 First game** | A small original game that uses all of it, with a frame-time display | 60 frames per second at 1920x1080 in QEMU, slowest frames reported |

**Graphics card.** Using the Radeon chip itself is a very large project of its own: it needs AMD's firmware files
and a driver that takes far more work than G1 to G7 together. Until then everything is drawn by the CPU. That suits
2D and simple 3D games. **Windows games will not run**; that needs a Windows-compatible layer, which is out of scope
(ARCHITECTURE.md section 8).

## 3. Steps for everyday features

| Step | What gets built |
|---|---|
| **E1 Better typing** | Key repeat, Caps Lock, number pad; in the shell: earlier commands with the up arrow, Tab to complete names |
| **E2 File work** | New folder, copy, move, rename and delete in `/tmp`, in the shell and in The Archive |
| **E3 Task manager** | Astrolabe shows CPU and memory per program, live, and can end one |
| **E4 Clock and calendar** | Real date and time in Hourglass and in the shell |
| **E5 Small programs** | Calculator, a real text editor (Scriptorium), picture viewer (Lanternlight), a sound player (The Bard) |
| **E6 Search and settings** | Find files by name; Codex settings that really change something |

The three home screens stay exactly as approved. Where a step would make a fixed label live (such as the clock),
it is shown to the owner first.

## 4. Suggested order

**E1, G1, G2** first: small, safe and felt right away. Then **E2, E3** (useful daily), then **G3, G4** (the big speed
step and the riskiest one, because every lock in the kernel has to be checked), then **G5 to G7** and the rest of E.

## 5. Safety
QEMU only, with image files. No disk writing on real hardware. The second USB boot on the real PC is separate and
still worth doing first: it shows whether keyboard, mouse, sound and network work there at all.
