"""run.py <sandbox from prepare.py> <video.mp4> <photo.jpg>"""
import ctypes as c
import hashlib
import json
import msvcrt
import os
from pathlib import Path
import secrets
import struct
import subprocess as sp
import sys
import tempfile
import time
from contextlib import contextmanager

work, video, image = [Path(x).resolve(strict=True) for x in sys.argv[1:]]
bins = work/"target/debug"
if hashlib.sha256((bins/"Breeze.exe").read_bytes()).hexdigest()!=(work/"private.sha256").read_text():
    raise RuntimeError("sandbox binary changed")
assert "BreezePixelTest-" in (work/"crates/breeze-platform/src/shell.rs").read_text(encoding="utf8")
assert "BreezePixel." in (work/"crates/breeze-common/src/ipc.rs").read_text(encoding="utf8")
u = c.windll.user32
u.FindWindowW.restype = c.c_void_p
failures = []

@contextmanager
def engine():
    token = secrets.token_hex(12)
    folder = Path(tempfile.mkdtemp(dir=work))
    env = dict(os.environ, LOCALAPPDATA=str(folder), APPDATA=str(folder), TEMP=str(folder), TMP=str(folder), PIXEL_TOKEN=token)
    proc = sp.Popen([bins/"Breeze.exe","--engine"], env=env, cwd=folder)
    def ipc(req="Get"):
        for _ in range(100):
            if proc.poll() is not None:
                raise RuntimeError("test process exited")
            try:
                pipe = open(r"\\.\pipe\BreezePixel."+token,"r+b",buffering=0)
                break
            except OSError:
                time.sleep(.05)
        else:
            raise TimeoutError("private IPC unavailable")
        with pipe:
            pid = c.c_ulong()
            handle = c.c_void_p(msvcrt.get_osfhandle(pipe.fileno()))
            if not c.windll.kernel32.GetNamedPipeServerProcessId(handle,c.byref(pid)) or pid.value != proc.pid:
                raise RuntimeError("unexpected pipe owner")
            data = json.dumps(req,ensure_ascii=False).encode()
            pipe.write(struct.pack("<I",len(data))+data)
            return json.loads(pipe.read(struct.unpack("<I",pipe.read(4))[0]))
    def sample():
        h = u.FindWindowW(None,"BreezePixelTest-"+token)
        assert h
        data = sp.check_output([bins/"probe.exe",str(h),str(proc.pid),token],env=env,cwd=folder,timeout=8)
        assert len(data)==2*78*43*3, len(data)
        return data[:len(data)//2],data[len(data)//2:]
    try:
        assert "Ok" in ipc()
        yield ipc,sample,folder
    finally:
        if proc.poll() is None:
            try:
                ipc("Exit")
                proc.wait(6)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()

def mae(a,b):
    return round(sum(abs(x-y) for x,y in zip(a,b))/len(a),2)

def mean(p):
    return [round(sum(p[i::3])*3/len(p),1) for i in range(3)]

def baseline(path):
    with engine() as (ipc,sample,_):
        assert "Ok" in ipc({"Import":[str(path)]})
        for _ in range(20):
            time.sleep(.45)
            a,b=sample()
            if _==2: print("panels",ipc()["Ok"]["monitors"],mean(a),mean(b),flush=True)
            if max(a)-min(a)>50 and mae(a,b)<4:
                print("baseline",path.suffix,mean(a),mean(b),"pair MAE",mae(a,b),flush=True)
                return a
        raise RuntimeError(("no baseline",path,mean(a),mean(b)))

def report(name,passed,details):
    print("PASS" if passed else "FAIL",name,details,flush=True)
    if not passed:
        failures.append(name)

def run():
    refs=[baseline(video),baseline(image)]
    assert mae(*refs)>40
    with engine() as (ipc,sample,folder):
        bad=folder/"broken.jpg"
        bad.write_bytes(b"not a jpeg")
        assert "Ok" in ipc({"Import":[str(video),str(image)]})
        def choose(path):
            config=ipc()["Ok"]["config"]
            config["shared"]=str(path)
            return ipc({"Set":config})
        def check(name,path,panels=(0,1)):
            start=time.monotonic()
            while True:
                time.sleep(.35)
                pixels=sample()
                distances=[[mae(frame,r) for r in refs] for frame in pixels]
                i=int(path==image)
                good=all(distances[n][i]<12 for n in panels)
                elapsed=time.monotonic()-start
                if (good and elapsed>=1.2) or elapsed>6:
                    break
            status=ipc()["Ok"]
            state=status["config"]["shared"]
            if "applied" in status:
                good &= not status["pending"] and sorted(status["applied"].values())==[str(path)]*2
                if not name.startswith("failure"):
                    good &= not status["error"]
                if status.get("error"):
                    print("engine:",status["error"],flush=True)
            disk=json.loads((folder/"Breeze/config.json").read_text(encoding="utf8"))["shared"]
            report(name,good and state==disk==str(path),f"{elapsed:.2f}s [video,JPG] MAE={distances}, state={Path(state or '').name}, disk={Path(disk or '').name}")
            return pixels
        check("video",video)
        for i in range(2):
            for path in (image,video):
                choose(path)
                check(f"cycle {i+1} {path.suffix}",path)
        for path in (image,video,image,video,image):
            choose(path)
            time.sleep(.075)
        check("rapid last JPG",image)
        for path in (video,image,video,image,video):
            choose(path)
            time.sleep(.075)
        check("rapid last MP4",video)
        flag=folder/"occluded"
        flag.touch()
        time.sleep(.8)
        choose(image)
        check("one visible JPG",image,(0,))
        flag.unlink()
        check("both visible JPG",image)
        bad_video=folder/"broken.mp4"
        bad_video.write_bytes(b"not an mp4")
        imported=ipc({"Import":[str(bad_video)]})
        result=choose(bad_video) if "Ok" in imported else imported
        time.sleep(2)
        check("failure retains JPG and state",image)
        report("video failure surfaced",bool(result.get("Err") or ipc()["Ok"].get("error")),"")
        choose(video)
        check("both video",video)
        imported=ipc({"Import":[str(bad)]})
        result=choose(bad) if "Ok" in imported else imported
        print("bad input response",result.get("Err","accepted"),flush=True)
        time.sleep(2)
        a=check("failure retains video and state",video)
        report("image failure surfaced",bool(result.get("Err") or ipc()["Ok"].get("error")),"")
        time.sleep(.7)
        b=sample()
        changes=[mae(x,y) for x,y in zip(a,b)]
        report("video still moving",min(changes)>0.05,changes)
    if failures:
        raise SystemExit("Failed: "+", ".join(failures))

if __name__=="__main__":
    run()
