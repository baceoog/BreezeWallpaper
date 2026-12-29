#![windows_subsystem = "windows"]
mod scene;
mod startup;
mod still;
mod tray;
use anyhow::{Result, bail};
use breeze::Targets;
use breeze_common::*;
use std::{
    collections::BTreeMap,
    env, fs,
    path::PathBuf,
    process::{Child, Command},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, SetWindowRgn};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn main() {
    if let Err(e) = run() {
        tray::alert(&format!("{e:#}"));
    }
}
fn run() -> Result<()> {
    match env::args_os()
        .nth(1)
        .and_then(|a| a.into_string().ok())
        .as_deref()
    {
        Some("--engine") => engine(),
        Some("--ui")
            if env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--child")) =>
        {
            breeze_ui::run()
        }
        None | Some("--ui") => {
            if request(Request::Show).is_ok() {
                return Ok(());
            }
            Command::new(env::current_exe()?).arg("--engine").spawn()?;
            for _ in 0..100 {
                thread::sleep(Duration::from_millis(80));
                if request(Request::Show).is_ok() {
                    return Ok(());
                }
            }
            bail!("无法连接 Breeze 引擎")
        }
        _ => bail!("支持 --engine 或 --ui"),
    }
}
#[derive(Default)]
struct Ui(Option<Child>);
impl Ui {
    fn show(&mut self) -> Result<()> {
        if let Some(child) = &mut self.0
            && child.try_wait()?.is_none()
        {
            tray::window(child.id(), false);
            return Ok(());
        }
        self.0 = Some(
            Command::new(env::current_exe()?)
                .args(["--ui", "--child"])
                .spawn()?,
        );
        Ok(())
    }
}
impl Drop for Ui {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0
            && matches!(child.try_wait(), Ok(None))
        {
            tray::window(child.id(), true);
        }
    }
}
fn energy_pause(config: &Config) -> bool {
    if !config.pause_on_battery && !config.pause_on_saver {
        return false;
    }
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe {
        GetSystemPowerStatus(&mut status) != 0
            && breeze::power_pause(
                config,
                status.ACLineStatus == 0,
                status.SystemStatusFlag == 1,
            )
    }
}

type Call = (Request, mpsc::Sender<Response>);

// Hiding a platform window would make the next refresh show it again.
// An empty region leaves the desktop visible on screens without a selection.
fn update_regions(
    previous: &mut BTreeMap<isize, bool>,
    outputs: &[(String, isize, bool)],
    groups: &BTreeMap<PathBuf, Targets>,
) {
    let mut current = BTreeMap::new();
    for &(_, handle, _) in outputs {
        if handle == 0 {
            continue;
        }
        let active = groups.values().flatten().any(|&(h, _)| h == handle);
        if previous.get(&handle) != Some(&active) {
            unsafe {
                let mut pid = 0;
                GetWindowThreadProcessId(handle as _, &mut pid);
                if pid != std::process::id() {
                    continue;
                }
                let region = if active {
                    std::ptr::null_mut()
                } else {
                    CreateRectRgn(0, 0, 0, 0)
                };
                if SetWindowRgn(handle as _, region, 1) == 0 {
                    if !region.is_null() {
                        DeleteObject(region);
                    }
                    continue;
                }
            }
        }
        current.insert(handle, active);
    }
    *previous = current;
}

fn engine() -> Result<()> {
    let mut server = match ipc::Server::bind(&pipe_name()?) {
        Ok(s) => s,
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.raw_os_error() == Some(5)) =>
        {
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let isolated = ipc::isolation()?;
    let dir = if let Some((_, dir)) = &isolated {
        dir.clone()
    } else {
        PathBuf::from(
            env::var_os("LOCALAPPDATA").ok_or_else(|| anyhow::anyhow!("缺少 LOCALAPPDATA"))?,
        )
        .join("Breeze")
    };
    fs::create_dir_all(&dir)?;
    let path = dir.join("config.json");
    let mut state = State {
        config: breeze::load(&path)?,
        ..Default::default()
    };
    let sandbox = isolated.is_some().then(scene::Sandbox::new).transpose()?;
    let mut desktop = sandbox
        .is_none()
        .then(breeze_platform::Desktop::new)
        .transpose()?;
    let mut tray = tray::Tray::new()?;
    let mut ui = Ui::default();
    let mut renderer = scene::Renderer::default();
    let mut saved = state.config.clone();
    let mut outputs = vec![];
    let mut layout = scene::Layout::new();
    let mut blocked = false;
    let (tx, rx) = mpsc::channel::<Call>();
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        loop {
            let mut exit = false;
            let result = server.serve_one(|req| {
                exit = matches!(req, Request::Exit);
                let (reply, response) = mpsc::channel();
                tx.send((req, reply)).map_err(|_| "引擎已退出")?;
                response.recv().map_err(|_| "引擎已退出")?
            });
            if exit {
                let _ = done.send(());
                break;
            }
            if result.is_err() {
                thread::sleep(Duration::from_millis(20));
            }
        }
    });
    let mut refresh = Instant::now();
    loop {
        renderer.collect();
        let scan = Instant::now() >= refresh;
        if scan {
            let (next, rects) = if let Some(sandbox) = &sandbox {
                sandbox.outputs()
            } else {
                let desktop = desktop.as_mut().unwrap();
                let next = desktop.outputs();
                let rects = next
                    .iter()
                    .zip(desktop.screens())
                    .map(|((_, h, _), s)| (*h, (s.x, s.y, s.width, s.height)))
                    .collect();
                (next, rects)
            };
            if rects != layout {
                blocked = false;
            }
            layout = rects;
            outputs = next;
            state.monitors = outputs
                .iter()
                .map(|(id, _, visible)| Monitor {
                    id: id.clone(),
                    visible: *visible,
                })
                .collect();
            refresh = Instant::now() + Duration::from_millis(500);
        }
        if (scan || state.pending) && !blocked {
            if outputs.is_empty() || outputs.iter().any(|o| o.1 == 0) {
                renderer.stop();
                state.applied.clear();
                state.pending = true;
            } else {
                let desired = state.config.clone();
                let result = renderer.refresh(&mut state, &outputs, &layout, || {
                    if desired != saved {
                        let changed = desired.autostart != saved.autostart;
                        if changed {
                            anyhow::ensure!(sandbox.is_none(), "隔离模式禁止修改开机项");
                            startup::set(desired.autostart)?;
                        }
                        if let Err(e) = breeze::save(&path, &desired) {
                            if changed {
                                let _ = startup::set(saved.autostart);
                            }
                            return Err(e);
                        }
                        saved = desired;
                    }
                    Ok(())
                });
                if let Err(e) = result {
                    renderer.cancel();
                    blocked = state.config == saved;
                    state.config = saved.clone();
                    state.pending = false;
                    state.error = Some(format!("{e:#}"));
                }
            }
        }
        let action = tray.poll(state.config.paused);
        let call = if let Some(req) = action {
            Some((req, None))
        } else {
            rx.try_recv().ok().map(|(req, r)| (req, Some(r)))
        };
        if let Some((req, reply)) = call {
            let exit = matches!(req, Request::Exit);
            let result = (|| -> Result<State> {
                match req {
                    Request::Show => ui.show()?,
                    Request::Get | Request::Exit => {}
                    other => {
                        let next = breeze::update(&state.config, other)?;
                        state.pending = true;
                        state.error = None;
                        blocked = false;
                        state.config = next;
                        refresh = Instant::now();
                    }
                }
                Ok(state.clone())
            })();
            if let Some(reply) = reply {
                let _ = reply.send(result.map_err(|e| format!("{e:#}")));
                if exit {
                    let _ = finished.recv_timeout(Duration::from_secs(1));
                }
            } else if let Err(e) = result {
                tray::alert(&e.to_string());
            }
            if exit {
                break;
            }
        }
        unsafe {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 50, QS_ALLINPUT);
        }
    }
    drop(ui);
    renderer.stop();
    while renderer.collect() {
        tray.poll(state.config.paused);
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}
