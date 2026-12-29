use super::*;
use anyhow::{Context, ensure};
use std::ptr::{null, null_mut};
use windows_sys::{Win32::Graphics::Gdi::*, core::w};

type Rect = (i32, i32, i32, i32);
pub type Outputs = Vec<(String, isize, bool)>;
pub type Layout = BTreeMap<isize, Rect>;

struct Window(isize);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(self.0 as _) != 0 {
                DestroyWindow(self.0 as _);
            }
        }
    }
}

pub struct Sandbox(Vec<Window>);
impl Sandbox {
    pub fn new() -> Result<Self> {
        let mut windows = vec![];
        for i in 0..2 {
            let title = if i == 0 {
                w!("Breeze.TEST-1")
            } else {
                w!("Breeze.TEST-2")
            };
            unsafe {
                let h = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    title,
                    WS_POPUP | WS_CLIPCHILDREN,
                    -24000 + 640 * i,
                    -24000,
                    640,
                    360,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                );
                ensure!(!h.is_null(), "测试宿主创建失败");
                windows.push(Window(h as _));
                ShowWindow(h, SW_SHOWNOACTIVATE);
            }
        }
        Ok(Self(windows))
    }
    pub fn outputs(&self) -> (Outputs, Layout) {
        let mut outputs = vec![];
        let mut layout = Layout::new();
        for (i, w) in self.0.iter().enumerate() {
            outputs.push((format!("TEST-{}", i + 1), w.0, i == 0));
            layout.insert(w.0, (640 * i as i32, 0, 640, 360));
        }
        (outputs, layout)
    }
}

#[derive(PartialEq, Eq)]
struct Plan {
    hosts: BTreeMap<isize, (String, Rect, PathBuf)>,
    settings: (u32, Fit, bool),
}
impl Plan {
    fn new(config: &Config, outputs: &Outputs, layout: &Layout) -> Self {
        let mut hosts = BTreeMap::new();
        for (path, targets) in breeze::routes(config, outputs) {
            for (h, _) in targets {
                if let Some(rect) = layout.get(&h)
                    && let Some((id, _, _)) = outputs.iter().find(|o| o.1 == h)
                {
                    hosts.insert(h, (id.clone(), *rect, path.clone()));
                }
            }
        }
        let video = hosts.values().any(|(_, _, p)| !is_image(p));
        Self {
            hosts,
            settings: (
                if video { config.fps } else { 0 },
                config.fit,
                config.mode == Mode::Span,
            ),
        }
    }
}

struct Player {
    tx: mpsc::Sender<Targets>,
    last: Targets,
    ready: mpsc::Receiver<()>,
    started: bool,
    handle: thread::JoinHandle<Result<()>>,
}
impl Player {
    fn start(
        path: PathBuf,
        mut targets: Targets,
        (fps, fit, span): (u32, Fit, bool),
    ) -> Result<Self> {
        // Even an occluded or manually paused target gets one initial frame.
        for target in &mut targets {
            target.1 = true;
        }
        let (tx, rx) = mpsc::channel();
        let (notify, ready) = mpsc::channel();
        tx.send(targets.clone())?;
        let handle = thread::Builder::new().spawn(move || {
            breeze_media::run_notified(path, rx, fps, fit.as_str(), span, move || {
                let _ = notify.send(());
            })
        })?;
        Ok(Self {
            tx,
            last: targets,
            ready,
            started: false,
            handle,
        })
    }
}

struct Scene {
    plan: Plan,
    windows: BTreeMap<isize, Window>,
    players: BTreeMap<PathBuf, Player>,
    stills: still::Stills,
    since: Instant,
    images_ready: bool,
}
impl Scene {
    fn new(plan: Plan) -> Result<Self> {
        let mut windows = BTreeMap::new();
        for (&parent, (_, (_, _, w, h), _)) in &plan.hosts {
            // An HWND belongs to one renderer for its entire lifetime. Never mix
            // a flip-model swap chain with GDI, even after releasing the chain.
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    null(),
                    WS_CHILD | WS_DISABLED | WS_CLIPSIBLINGS,
                    0,
                    0,
                    *w,
                    *h,
                    parent as _,
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            ensure!(!hwnd.is_null(), "创建壁纸子窗口失败");
            windows.insert(parent, Window(hwnd as _));
        }
        Ok(Self {
            plan,
            windows,
            players: BTreeMap::new(),
            stills: Default::default(),
            since: Instant::now(),
            images_ready: false,
        })
    }
    fn outputs(&self, outputs: &Outputs) -> Outputs {
        outputs
            .iter()
            .filter_map(|(id, h, v)| Some((id.clone(), self.windows.get(h)?.0, *v)))
            .collect()
    }
    fn check_players(&mut self) -> Result<()> {
        if let Some(path) = self
            .players
            .iter()
            .find(|(_, p)| p.handle.is_finished())
            .map(|(k, _)| k.clone())
        {
            let p = self.players.remove(&path).unwrap();
            p.handle
                .join()
                .map_err(|_| anyhow::anyhow!("视频线程异常"))?
                .context("视频播放失败")?;
            bail!("视频提前退出");
        }
        Ok(())
    }
    fn prepare(&mut self, c: &Config, outputs: &Outputs) -> Result<bool> {
        ensure!(
            self.since.elapsed() < Duration::from_secs(15),
            "等待首帧超时"
        );
        self.check_players()?;
        let mut groups = breeze::routes(c, &self.outputs(outputs));
        if !self.images_ready {
            let rects = self
                .windows
                .iter()
                .map(|(parent, w)| (w.0, self.plan.hosts[parent].1))
                .collect();
            self.images_ready =
                self.stills
                    .sync(&mut groups, &rects, c.fit, c.mode == Mode::Span)?;
        } else {
            groups.retain(|path, _| !is_image(path));
        }
        let mut ready = self.images_ready;
        for (path, targets) in groups {
            if !self.players.contains_key(&path) {
                self.players.insert(
                    path.clone(),
                    Player::start(path.clone(), targets, self.plan.settings)?,
                );
            }
            let player = self.players.get_mut(&path).unwrap();
            player.started |= player.ready.try_recv().is_ok();
            ready &= player.started;
        }
        Ok(ready)
    }
    fn playback(&mut self, c: &Config, outputs: &Outputs) {
        if self.players.is_empty() {
            return;
        }
        let power = energy_pause(c);
        for (path, mut targets) in breeze::routes(c, &self.outputs(outputs)) {
            if let Some(p) = self.players.get_mut(&path) {
                if power {
                    for t in &mut targets {
                        t.1 = false;
                    }
                }
                if targets != p.last && p.tx.send(targets.clone()).is_ok() {
                    p.last = targets;
                }
            }
        }
    }
    fn show(&self) -> Result<()> {
        for w in self.windows.values() {
            unsafe {
                ensure!(
                    SetWindowPos(
                        w.0 as _,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
                    ) != 0,
                    "显示首帧失败"
                );
                UpdateWindow(w.0 as _);
            }
        }
        Ok(())
    }
    fn retire(&self) {
        for w in self.windows.values() {
            unsafe {
                ShowWindow(w.0 as _, SW_HIDE);
            }
        }
        for p in self.players.values() {
            let _ = p.tx.send(vec![]);
        }
    }
}

#[derive(Default)]
pub struct Renderer {
    current: Option<Scene>,
    pending: Option<Scene>,
    retiring: Vec<Scene>,
    regions: BTreeMap<isize, bool>,
}
impl Renderer {
    fn retire(&mut self, scene: Scene) {
        scene.retire();
        if !scene.players.is_empty() {
            self.retiring.push(scene);
        }
    }
    pub fn cancel(&mut self) {
        if let Some(scene) = self.pending.take() {
            self.retire(scene);
        }
    }
    pub fn collect(&mut self) -> bool {
        // Keep the hidden HWND alive until its worker can no longer call Present.
        self.retiring
            .retain(|scene| scene.players.values().any(|p| !p.handle.is_finished()));
        !self.retiring.is_empty()
    }
    pub fn stop(&mut self) {
        self.cancel();
        if let Some(scene) = self.current.take() {
            self.retire(scene);
        }
    }
    pub fn refresh(
        &mut self,
        state: &mut State,
        outputs: &Outputs,
        layout: &Layout,
        commit: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let c = &state.config;
        let plan = Plan::new(c, outputs, layout);
        if self.pending.as_ref().is_some_and(|p| p.plan != plan) {
            self.cancel();
        }
        if self.current.as_ref().is_some_and(|s| s.plan == plan) {
            let current = self.current.as_mut().unwrap();
            if let Err(e) = current.check_players() {
                self.stop();
                state.applied.clear();
                return Err(e);
            }
            commit()?;
            current.playback(c, outputs);
            state.pending = false;
            return Ok(());
        }
        if self.pending.is_none() {
            let mut next = Scene::new(plan)?;
            if let Some(current) = &self.current {
                next.stills = current.stills.reuse();
            }
            self.pending = Some(next);
        }
        let scene = self.pending.as_mut().unwrap();
        state.pending = true;
        if !scene.prepare(c, outputs)? {
            return Ok(());
        }
        scene.playback(c, outputs);
        scene.show()?;
        commit()?;
        update_regions(&mut self.regions, outputs, &breeze::routes(c, outputs));
        let scene = self.pending.take().unwrap();
        state.applied = scene
            .plan
            .hosts
            .values()
            .map(|(id, _, path)| (id.clone(), path.clone()))
            .collect();
        state.pending = false;
        if let Some(old) = self.current.replace(scene) {
            self.retire(old);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_targets_keep_same_scene_and_span_changes_layout() {
        let outputs = vec![("a".into(), 1, true), ("b".into(), 2, false)];
        let layout = Layout::from([(1, (0, 0, 10, 10)), (2, (10, 0, 10, 10))]);
        let mut c = Config {
            shared: Some("demo.mp4".into()),
            ..Default::default()
        };
        let plan = Plan::new(&c, &outputs, &layout);
        assert_eq!(plan.hosts.len(), 2);
        c.paused = true;
        assert!(Plan::new(&c, &outputs, &layout) == plan);
        c.mode = Mode::Span;
        assert!(Plan::new(&c, &outputs, &layout) != plan);
        c.disabled_screens.insert("b".into());
        assert_eq!(Plan::new(&c, &outputs, &layout).hosts.len(), 1);
    }

    #[test]
    fn stale_and_failed_frames_never_replace_committed_pair() {
        let dir = env::current_dir()
            .unwrap()
            .join(format!("target/scene-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.png");
        let second = dir.join("second.jpg");
        let bad = dir.join("bad.jpg");
        image::RgbImage::from_pixel(16, 16, image::Rgb([255, 0, 0]))
            .save(&first)
            .unwrap();
        image::RgbImage::from_pixel(16, 16, image::Rgb([0, 0, 255]))
            .save(&second)
            .unwrap();
        fs::write(&bad, b"broken").unwrap();
        let desktop = Sandbox::new().unwrap();
        let (outputs, layout) = desktop.outputs();
        let mut renderer = Renderer::default();
        let mut state = State::default();
        state.config.paused = true;
        state.config.shared = Some(first.clone());
        let settle = |renderer: &mut Renderer, state: &mut State| -> Result<()> {
            for _ in 0..200 {
                renderer.refresh(state, &outputs, &layout, || Ok(()))?;
                if !state.pending {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(5));
            }
            bail!("timed out")
        };
        settle(&mut renderer, &mut state).unwrap();
        let hwnd = renderer.current.as_ref().unwrap().windows[&outputs[0].1].0;
        assert_eq!(state.applied.len(), 2);
        state.config.shared = Some(second.clone());
        renderer
            .refresh(&mut state, &outputs, &layout, || Ok(()))
            .unwrap();
        assert!(state.pending);
        state.config.shared = Some(first.clone());
        settle(&mut renderer, &mut state).unwrap();
        assert!(renderer.pending.is_none());
        state.config.shared = Some(bad.clone());
        assert!(settle(&mut renderer, &mut state).is_err());
        renderer.cancel();
        assert_eq!(
            renderer.current.as_ref().unwrap().windows[&outputs[0].1].0,
            hwnd
        );
        assert!(state.applied.values().all(|p| p == &first));
        state.config.shared = Some(second.clone());
        settle(&mut renderer, &mut state).unwrap();
        assert!(state.applied.values().all(|p| p == &second));
        assert_ne!(
            renderer.current.as_ref().unwrap().windows[&outputs[0].1].0,
            hwnd
        );
        for file in [first, second, bad] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
}
