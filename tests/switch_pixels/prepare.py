"""Build a private source copy. Run from the project's Rust environment."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

here = Path(__file__).resolve().parent
root = Path(sys.argv[1]).resolve() if len(sys.argv)>1 else here.parents[1]
work = Path(tempfile.mkdtemp(prefix="breeze-pixel-"))
print("Sandbox", work, flush=True)
for name in ("Cargo.toml","Cargo.lock"):
    shutil.copyfile(root/name,work/name)
for name in ("breeze","breeze-media","breeze-platform","breeze-common"):
    dst = work/"crates"/name
    src = root/"crates"/name
    shutil.copytree(src/"src",dst/"src")
    shutil.copyfile(src/"Cargo.toml",dst/"Cargo.toml")
os.chdir(work/"crates")

def patch(file, start, end, replacement):
    p = Path(file)
    text = p.read_text(encoding="utf8")
    a = text.index(start)
    b = text.index(end,a+len(start)) if end else a+len(start)
    p.write_text(text[:a]+replacement+text[b:],encoding="utf8")

patch("breeze/Cargo.toml",'"dep:breeze-ui",',None,'')
patch("breeze/Cargo.toml",'breeze-ui=',"\n",'')
patch("breeze/src/main.rs","breeze_ui::run()",None,'bail!("no UI in sandbox")')
patch("breeze/src/main.rs",'#![windows_subsystem = "windows"]',None,"")
Path("breeze/src/startup.rs").write_text('pub fn set(_:bool)->anyhow::Result<()>{anyhow::bail!("no startup in sandbox")}',encoding="utf8")
shutil.copyfile(here/"tray.rs","breeze/src/tray.rs")
patch("breeze-common/src/ipc.rs",'pub fn pipe_name() -> Result<String> {',"\n}",
      r'pub fn pipe_name() -> Result<String> { Ok(format!(r"\\.\pipe\BreezePixel.{}",std::env::var("PIXEL_TOKEN")?))')
patch("breeze-platform/src/shell.rs","pub(super) fn discover()", "const MARKER:",(here/"host.rs").read_text()+"\n")
patch("breeze-platform/src/lib.rs","let mut monitors: Vec<Monitor>", "monitors\n            .iter()\n            .zip(play)",'''
        let host=shell::discover();
        let monitors:Vec<_>=(0..2).map(|i| Monitor{screen:Screen{
            id:format!("panel-{i}"), name:format!("panel-{i}"),device:format!("test-{i}"),
            x:24+320*i,y:48,width:320,height:180,primary:i==0
        },work:RECT::default()}).collect();
        self.layout=monitors.iter().map(|m|m.screen.clone()).collect();
        self.surfaces.retain(|w| Some(w.host)==host && w.valid());
        let play=[true,!std::path::Path::new("occluded").exists()];
        ''')
Path("probe/src").mkdir(parents=True)
shutil.copyfile(here/"probe.rs","probe/src/main.rs")
shutil.copyfile(here/"probe.toml","probe/Cargo.toml")
env=dict(os.environ,TEMP=str(work),TMP=str(work),CARGO_TARGET_DIR=str(work/"target"))
subprocess.run(["cargo","build","--offline","-p","breeze","-p","probe"],cwd=work,env=env,check=True)
manifest=here.parents[1]/"crates/breeze/compatibility.manifest"
exe=work/"target/debug/Breeze.exe"
subprocess.run(["mt.exe","-nologo","-manifest",manifest,f"-outputresource:{exe};#1"],cwd=work,env=env,check=True)
import hashlib
(work/"private.sha256").write_text(hashlib.sha256(exe.read_bytes()).hexdigest())
print("Ready",work)
