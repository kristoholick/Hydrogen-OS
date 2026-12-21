"""Synthetic USB HID gamepad over a private socketpair. No host device access."""
import json
import os
from pathlib import Path
import socket
from struct import pack, unpack
import subprocess
import tempfile
import time

report = bytes.fromhex("05 01 09 05 a1 01 85 07 15 81 25 7f 75 08 95 02 09 30 09 31 81 02 "
                       "15 00 25 07 75 04 95 01 09 39 81 42 81 03 05 09 19 01 29 08 25 01 75 01 95 08 81 02 c0")
device = bytes.fromhex("12 01 00 02 00 00 00 40 34 12 78 56 00 01 00 00 00 01")
config = (bytes.fromhex("09 02 22 00 01 01 00 80 32 09 04 00 00 01 03 00 00 00 09 21 11 01 00 01 22")
          + pack("<H", len(report)) + bytes.fromhex("07 05 81 03 08 00 08"))
out = Path("build/test-gamepad")
out.mkdir(exist_ok=True)
host, guest = socket.socketpair()
guest.setblocking(False)
host.settimeout(8)
accel, cpu = ("kvm","host") if os.access("/dev/kvm",os.W_OK) else ("tcg","max")
log = tempfile.NamedTemporaryFile()
cmd = ["timeout","135","qemu-system-x86_64","-accel",accel,"-cpu",cpu,"-M","q35","-m","512M",
       "-bios","/usr/share/ovmf/OVMF.fd","-display","none","-no-reboot","-nic","none","-qmp","stdio",
       "-cdrom","build/hydrogen.iso","-device","qemu-xhci,id=x1","-device","usb-kbd,bus=x1.0",
       "-serial","file:"+log.name,"-D",str(out/"qemu.log"),"-d","cpu_reset,guest_errors",
       "-chardev",f"socket,id=pad,fd={guest.fileno()}","-device","usb-redir,chardev=pad,bus=x1.0"]
p = subprocess.Popen(cmd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,pass_fds=[guest.fileno()])
guest.close()
def qmp(op,**args):
    print(json.dumps({"execute":op,"arguments":args}),file=p.stdin,flush=True)
    while True:
        r=json.loads(p.stdout.readline())
        if "event" not in r:
            assert "return" in r,r
            return

def send(kind,data,seq=0):
    host.sendall(pack("<IIQ" if kind else "<III",kind,len(data),seq)+data)

def read(n):
    result=b""
    while len(result)<n:
        chunk=host.recv(n-len(result))
        if not chunk:
            raise EOFError("virtual USB peer closed")
        result+=chunk
    return result

def recv():
    kind,length=unpack("<II",read(8))
    seq=int.from_bytes(read(8 if kind else 4),"little")
    assert length<=4096
    return kind,seq,read(length)

def wait(text,offset=0,limit=8):
    end=time.monotonic()+limit
    while time.monotonic()<end and p.poll() is None:
        if text.encode() in Path(log.name).read_bytes()[offset:]:
            print(text)
            return
        time.sleep(.04)
    raise AssertionError(text+" missing\n"+str(Path(log.name).read_bytes()[-600:]))

def attach():
    assert recv()[0]==0
    send(0,pack("<64sI",b"Hydrogen test pad",0x72))
    send(4,pack("<I32s32s32s32s",1,b"",b"\x03",b"",b""))
    types=bytearray([255]*32)
    types[0]=types[16]=0
    types[17]=3
    intervals=bytearray(32)
    intervals[17]=8
    sizes=[0]*32
    sizes[0]=sizes[16]=64
    sizes[17]=8
    send(5,types+intervals+bytes(32)+pack("<32H",*sizes))
    send(1,pack("<4B3H",1,0,0,0,0x1234,0x5678,0x0100))
    configured=0
    for _ in range(32):
        kind,seq,data=recv()
        print("USB request",kind,data.hex())
        if kind==100:
            ep,req,typ,_,val,idx,n=unpack("<4B3H",data)
            assert req==6
            body={0x100:device,0x200:config,0x2200:report}[val][:n]
            send(kind,pack("<4B3H",ep,req,typ,0,val,idx,len(body))+body,seq)
        elif kind in (6,7):
            if kind==6:
                configured=data[0]
            send(8,bytes([0,configured]),seq)
        elif kind==15:
            send(17,b"\0"+data,seq)
            return
        else:
            assert kind==3,kind
    raise AssertionError("no interrupt endpoint")

def press(button,expect):
    start=os.stat(log.name).st_size
    for value in [button,button,0]:
        send(103,pack("<BBH5B",0x81,0,5,7,0,0,8,value))
        time.sleep(.06)
    wait(expect,start)
    time.sleep(.25)
    assert Path(log.name).read_bytes()[start:].count(expect.encode())==1

try:
    assert "QMP" in json.loads(p.stdout.readline())
    qmp("qmp_capabilities")
    wait("desktop ready realm=1",limit=85)
    attach()
    wait("gamepad 1234:5678")
    press(16,"shown realm=0")
    press(1,"app=0 realm=0 path=/ ")
    press(2,"shown realm=0")
    press(32,"shown realm=1")
    press(1,"shown realm=1")
    send(2,b"")
    wait("device removed")
    qmp("screendump",filename=str(out/"frame.png"),format="png")
    qmp("human-monitor-command",**{"command-line":"sendkey f12 60"})
    wait("screen] /> ")
    print("PASS HID gamepad hotplug, shoulder buttons, confirm, cancel, disconnect")
finally:
    if p.poll() is None:
        qmp("quit")
    p.wait(timeout=10)
    (out/"serial.log").write_bytes(Path(log.name).read_bytes())
    host.close()
    log.close()
