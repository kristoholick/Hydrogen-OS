#!/usr/bin/env bash
set -euo pipefail
out=build/test-hda
mkdir -p "$out"
export QEMU_EXTRA="-device qemu-xhci,id=x1 -device usb-kbd,bus=x1.0
 -audiodev wav,id=snd,path=$out/pcm.wav,out.frequency=48000
 -device ich9-intel-hda -device hda-output,audiodev=snd"
export TIMEOUT=80 MONITOR_DELAY=0.14
MONITOR=$(python3 tools/sendkeys.py 'tone<ret>tone<ret>')
export MONITOR
bash tools/test-boot.sh build/hardware-shell.iso "$out" "48000 Hz stereo" "tone: played 500 Hz stereo"
python3 - <<'PY'
from pathlib import Path
import wave, struct
out=Path("build/test-hda")
assert (out/"serial.log").read_bytes().count(b"tone: played 500 Hz stereo")==2
with wave.open(str(out/"pcm.wav")) as w:
    assert (w.getframerate(),w.getnchannels(),w.getsampwidth())==(48000,2,2)
    data=list(struct.iter_unpack("<hh",w.readframes(w.getnframes())))
assert data and all(l==r for l,r in data)
samples=[l for l,r in data]
peak=max(map(abs,samples))
assert 100 < peak < 32000, peak
active=[i for i,x in enumerate(samples) if abs(x)>peak//10]
starts=[active[0]]+[b for a,b in zip(active,active[1:]) if b-a>1000]
assert len(starts)==2, starts
for i in starts:
    block=samples[i+1024:i+8224]
    count=sum(a<=0<b for a,b in zip(block,block[1:]))
    assert 73<=count<=77, count
print("PASS HDA two 500 Hz stereo tones, peak",peak)
PY
