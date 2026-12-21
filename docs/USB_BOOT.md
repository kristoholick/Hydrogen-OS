# Trying Hydrogen on a real PC from a USB stick

This starts Hydrogen on a real computer **without installing anything**. The image used has **no disk
drivers at all**, so Hydrogen cannot read or change the PC's own disks. Take the stick out and restart,
and the PC is exactly as before.

You do every step yourself; Claude never writes to a real disk (docs/SAFETY.md).

## What you need
- A USB stick of 1 GB or more. **Everything on it is erased.**
- The [Phase 8 desktop image](PHASE8.md) is `build/pc/hydrogen-no-disks.iso`.
  The older `build/hydrogen-no-disks.iso` is the shell-only diagnostic image.
  Only the builds without disk drivers are intended for this test. Follow
  [the owner safeguards](SAFETY.md#4b-the-owners-desktop-target-machine-since-2026-11-25)
  before a physical boot.
- **Rufus** (free, from rufus.ie) on the Windows PC.
- A PC that can start in **UEFI** mode (most PCs from 2012 on). Hydrogen does not start on very old
  BIOS-only PCs.

## 1. Write the stick (on Windows)
1. Unplug every other USB drive, so only the stick is there.
2. Start Rufus. Under **Device**, pick the stick and check that its **size** is the stick's size.
   If you are not sure it is the stick, stop.
3. **Boot selection** → SELECT → choose `hydrogen-no-disks.iso`.
4. Click START. Rufus asks how to write the image: choose **"Write in DD Image mode"**, then OK.
5. Rufus warns that the stick will be erased: OK. Wait until it says READY, then close Rufus.
6. Windows may now say the stick needs formatting or cannot be read. **Click Cancel. Do not format.**
   That is normal: Windows does not know this layout.

## 2. Start the PC from the stick
1. Put the stick into the PC that you want to try it on and switch it on (or restart it).
2. Right away, press the **boot menu key** a few times. Common ones: F12 (Dell, Lenovo, Acer), F11 (MSI,
   ASRock), F8 (ASUS), F9 (HP), Esc. The PC's start screen often shows it.
3. Pick the entry with the stick's name that starts with **UEFI:**.
4. If the PC says **"Secure Boot violation"** or similar: Hydrogen is not signed, so Secure Boot blocks it.
   Switching Secure Boot off is a firmware setting, your call; do it only on a spare PC, and you can switch
   it back on afterwards. On the owner's main desktop SAFETY.md says nothing in the firmware is changed.

## 3. What you should see
1. Limine starts the kernel and Hydrogen checks the hardware.
2. The desktop build requests 1920×1080 and opens Aether. Try Q and E to
   switch realms, then F12 to enter the shell. Unsupported display sizes
   and the shell-only diagnostic build go directly to `Hydrogen shell. Type help to see the commands.` and `/>`.
3. Type on the keyboard: `help`, `ls /boot`, `cat /boot/hello.txt`, `ps`, `uptime`.

4. In the desktop build, try `tone` for a quiet stereo test and `net`
   for a DHCP lease if a trusted wired network is connected.

## 4. Record the result
Take a **photo of the screen** (and note the PC's make and model), whatever happens:
- It works: which commands worked, and did the keyboard work?
- It stops with red text (a crash screen): the photo of that screen is the most useful thing.
- Nothing happens, or the PC starts Windows instead: say which entries the boot menu showed.

## 5. Afterwards
Take out the stick and restart: the PC starts as before. To use the stick for files again, format it in
Windows (right-click it in File Explorer → Format).
