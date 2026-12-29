mod input;
mod motion;
mod preview;
mod view;

use breeze_common::{Config, Mode, Request, State, request};
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc, sync::Arc};

pub fn run() -> anyhow::Result<()> {
    let error = Rc::new(RefCell::new(None));
    let output = error.clone();
    Application::new().run(move |cx| {
        cx.on_window_closed(|cx| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1016.), px(710.)),
                cx,
            ))),
            window_min_size: Some(size(px(780.), px(520.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Breeze Wallpaper".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        if let Err(e) = cx.open_window(options, |window, cx| {
            cx.new(|cx| {
                let mut ui = Library {
                    dark: matches!(
                        window.appearance(),
                        WindowAppearance::Dark | WindowAppearance::VibrantDark
                    ),
                    ..Default::default()
                };
                let focus = cx.focus_handle();
                focus.focus(window);
                ui.focus = Some(focus);
                ui.send(Request::Get, cx);
                Library::watch(cx);
                ui
            })
        }) {
            *output.borrow_mut() = Some(e);
            cx.quit();
        } else {
            cx.activate(true);
        }
    });
    error.take().map_or(Ok(()), Err)
}

#[derive(Default)]
struct Library {
    focus: Option<FocusHandle>,
    editor: Option<input::Editor>,
    query: String,
    favorites_only: bool,
    settings: bool,
    motion: motion::Motion,
    state: State,
    screen: String,
    dark: bool,
    busy: bool,
    connected: bool,
    revision: u64,
    message: String,
    previews: HashMap<PathBuf, Option<Arc<RenderImage>>>,
}

fn assign(config: &mut Config, screen: &str, path: PathBuf) -> anyhow::Result<()> {
    match config.mode {
        Mode::Mirror | Mode::Span => config.shared = Some(path),
        Mode::Independent => {
            anyhow::ensure!(!screen.is_empty(), "未检测到目标屏幕，请刷新");
            config.screens.insert(screen.to_owned(), path);
        }
    }
    config.paused = false;
    Ok(())
}

fn collect_paths(input: Vec<PathBuf>) -> anyhow::Result<(Vec<PathBuf>, usize)> {
    let mut paths = Vec::new();
    let mut skipped = 0;
    for path in input {
        if !path.is_absolute() {
            skipped += 1;
            continue;
        }
        if path.is_dir() {
            let mut files = Vec::new();
            for entry in path.read_dir()? {
                let file = entry?.path();
                if breeze_common::is_supported(&file) && file.is_file() {
                    files.push(file);
                }
            }
            files.sort();
            paths.extend(files);
        } else if breeze_common::is_supported(&path) && path.is_file() {
            paths.push(path);
        } else {
            skipped += 1;
        }
    }
    Ok((paths, skipped))
}

fn execute(
    operation: Request,
    screen: String,
    mut request: impl FnMut(Request) -> anyhow::Result<State>,
) -> anyhow::Result<(State, String)> {
    if let Request::Import(input) = operation {
        let (paths, skipped) = collect_paths(input)?;
        let first = paths
            .first()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("请选择本地 MP4、JPG 或 PNG 文件"))?;
        let mut state = request(Request::Import(paths))?;
        let result = assign(&mut state.config, &screen, first)
            .and_then(|_| request(Request::Set(state.config)));
        return match result {
            Ok(s) => Ok((
                s,
                if skipped == 0 {
                    "已导入".into()
                } else {
                    format!("已导入，跳过 {skipped} 项")
                },
            )),
            Err(e) => Ok((request(Request::Get)?, format!("已导入，应用失败 · {e}"))),
        };
    }
    let message = match operation {
        Request::Remove(_) => "已移除记录，原文件保留",
        Request::Get => "",
        _ => "已更新",
    };
    Ok((request(operation)?, message.into()))
}

impl Library {
    fn sync(&mut self, state: State, cx: &mut Context<Self>) {
        if !state.monitors.iter().any(|m| m.id == self.screen) {
            self.screen = state
                .monitors
                .first()
                .map(|m| m.id.clone())
                .unwrap_or_default();
        }
        let changed = self.state.config.library != state.config.library;
        self.state = state;
        self.connected = true;
        if changed {
            self.stop_motion(cx);
            self.load_previews(cx);
        }
        cx.notify();
    }

    fn watch(cx: &Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor
                    .timer(std::time::Duration::from_millis(
                        if this
                            .read_with(cx, |ui, _| ui.state.pending)
                            .unwrap_or(false)
                        {
                            150
                        } else {
                            1500
                        },
                    ))
                    .await;
                let Ok(revision) = this.update(cx, |ui, _| (!ui.busy).then_some(ui.revision))
                else {
                    break;
                };
                let Some(revision) = revision else { continue };
                let result = executor.spawn(async { request(Request::Get) }).await;
                let _ = this.update(cx, |ui, cx| {
                    // A user action issued during the read takes precedence.
                    if ui.revision != revision {
                        return;
                    }
                    match result {
                        Ok(state) if !ui.connected || ui.state != state => {
                            if !ui.connected {
                                ui.message.clear();
                            }
                            ui.sync(state, cx);
                        }
                        Err(e) if ui.connected => {
                            ui.connected = false;
                            ui.message = format!("{e:#}");
                            cx.notify();
                        }
                        _ => {}
                    }
                });
            }
        })
        .detach();
    }

    fn send(&mut self, op: Request, cx: &mut Context<Self>) {
        if self.busy {
            self.message = "正在处理，请稍后重试".into();
            cx.notify();
            return;
        }
        let screen = self.screen.clone();
        self.busy = true;
        self.revision += 1;
        self.message.clear();
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { execute(op, screen, request) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |ui, cx| {
                ui.busy = false;
                match result {
                    Ok((state, message)) => {
                        ui.message = message;
                        ui.sync(state, cx);
                    }
                    Err(e) => {
                        ui.message = format!("{e:#}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_previews(&mut self, cx: &mut Context<Self>) {
        let paths = &self.state.config.library;
        self.previews.retain(|p, _| paths.contains(p));
        for path in paths {
            if self.previews.contains_key(path) {
                continue;
            }
            self.previews.insert(path.clone(), None);
            let path = path.clone();
            let task = cx
                .background_executor()
                .spawn(async move { (preview::thumbnail(&path), path) });
            cx.spawn(async move |this, cx| {
                let (image, path) = task.await;
                let _ = this.update(cx, |ui, cx| {
                    if let Some(slot) = ui.previews.get_mut(&path) {
                        *slot = image;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn pick(&mut self, folder: bool, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: true,
            prompt: Some(
                if folder {
                    "导入文件夹"
                } else {
                    "选择 MP4、JPG 或 PNG"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let result = dialog.await;
            let _ = this.update(cx, |ui, cx| match result {
                Ok(Ok(Some(paths))) => ui.send(Request::Import(paths), cx),
                Ok(Ok(None)) => (),
                _ => {
                    ui.message = "无法打开选择器，请拖入文件".into();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, Mode, PathBuf, Request, State, assign, execute};

    #[test]
    #[ignore = "Requires a Windows graphics session and BREEZE_UI_TEST_MP4"]
    fn windows_preview_and_render() {
        use breeze_common::{Monitor, PausePolicy};
        use gpui::{AppContext, Application, WindowOptions};
        let path = PathBuf::from(std::env::var_os("BREEZE_UI_TEST_MP4").unwrap());
        let preview = super::preview::thumbnail(&path).expect("Shell MP4 thumbnail");
        let mut state = State::default();
        state.monitors = ["A", "B"]
            .map(|id| Monitor {
                id: id.into(),
                visible: id == "B",
            })
            .to_vec();
        state.config.mode = Mode::Independent;
        state.config.pause = PausePolicy::All;
        state.config.autostart = true;
        let paths = vec![PathBuf::from("invalid.txt"), path.clone(), path.clone()];
        let mut calls = 0;
        execute(Request::Import(paths), "B".into(), |op| {
            calls += 1;
            match op {
                Request::Import(files) => {
                    assert_eq!(files, [path.clone(), path.clone()]);
                    state.config.library = vec![path.clone()];
                }
                Request::Set(config) => state.config = config,
                _ => panic!("unexpected operation"),
            }
            Ok(state.clone())
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(state.config.screens["B"], path);
        assert_eq!(state.config.pause, PausePolicy::All);
        assert!(state.config.autostart);
        let completed = std::rc::Rc::new(std::cell::Cell::new(false));
        let checked = completed.clone();
        Application::new().run(move |cx| {
            for dark in [false, true] {
                let options = WindowOptions {
                    show: false,
                    focus: false,
                    ..Default::default()
                };
                cx.open_window(options, |_, cx| {
                    cx.new(|cx| {
                        let mut ui = super::Library {
                            settings: dark,
                            state: state.clone(),
                            screen: "B".into(),
                            dark,
                            connected: true,
                            previews: [(path.clone(), Some(preview.clone()))].into(),
                            ..Default::default()
                        };
                        if dark {
                            ui.edit(None, cx);
                        } else {
                            let path = path.clone();
                            let checked = checked.clone();
                            let executor = cx.background_executor().clone();
                            ui.hover_card(&path, true, cx);
                            cx.spawn(async move |this, cx| {
                                use std::time::Duration;
                                executor.timer(Duration::from_millis(160)).await;
                                let delayed = this
                                    .update(cx, |ui, _| ui.motion.frame.is_none())
                                    .unwrap_or(false);
                                for _ in 0..80 {
                                    executor.timer(Duration::from_millis(60)).await;
                                    if this
                                        .update(cx, |ui, cx| {
                                            if ui.motion.frame.is_none() {
                                                return false;
                                            }
                                            ui.hover_card(&path, false, cx);
                                            checked.set(
                                                delayed
                                                    && ui.motion.frame.is_none()
                                                    && ui.motion.path.is_none(),
                                            );
                                            true
                                        })
                                        .unwrap_or(true)
                                    {
                                        break;
                                    }
                                }
                                executor.timer(Duration::from_millis(240)).await;
                                let stopped = this
                                    .update(cx, |ui, _| {
                                        ui.motion.frame.is_none() && ui.motion.path.is_none()
                                    })
                                    .unwrap_or(false);
                                checked.set(checked.get() && stopped);
                                let _ = cx.update(|cx| cx.quit());
                            })
                            .detach();
                        }
                        ui
                    })
                })
                .unwrap();
            }
        });
        assert!(completed.get(), "hover did not start and stop");
    }

    #[test]
    #[ignore = "Requires Windows Shell and BREEZE_UI_TEST_MP4"]
    fn folder_static_previews_and_settings() {
        use breeze_common::{Fit, PausePolicy};
        use std::fs;
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!(".preview-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                for name in ["01.jpg", "02.PNG", "03.MP4", "skip.txt"] {
                    let _ = fs::remove_file(self.0.join(name));
                }
                let _ = fs::remove_dir(&self.0);
            }
        }
        let _fixture = Fixture(dir.clone());
        let files = ["01.jpg", "02.PNG", "03.MP4"].map(|name| dir.join(name));
        for path in &files[..2] {
            image::RgbImage::from_pixel(320, 180, image::Rgb([36, 180, 144]))
                .save(path)
                .unwrap();
        }
        fs::copy(std::env::var_os("BREEZE_UI_TEST_MP4").unwrap(), &files[2]).unwrap();
        fs::write(dir.join("skip.txt"), "unsupported").unwrap();
        let (import, _) = super::collect_paths(vec![dir.clone()]).unwrap();
        assert_eq!(import, files);
        for image in &files[..2] {
            assert!(breeze_common::is_image(image));
            assert!(super::preview::thumbnail(image).is_some());
        }
        let mut state = State::default();
        for (fps, fit) in [(24, Fit::Fill), (30, Fit::Fit), (60, Fit::Stretch)] {
            let c = &mut state.config;
            c.mode = Mode::Span;
            c.library = files.to_vec();
            c.fps = fps;
            c.fit = fit;
            c.pause = PausePolicy::Never;
            c.pause_on_battery = true;
            c.pause_on_saver = true;
            c.favorites.insert(files[1].clone());
            c.names.insert(files[1].clone(), "夜空".into());
            c.disabled_screens.insert("virtual".into());
            let mut expected = c.clone();
            expected.shared = Some(files[0].clone());
            let (result, _) = execute(Request::Import(vec![dir.clone()]), "virtual".into(), |op| {
                match op {
                    Request::Import(paths) => assert_eq!(paths, files),
                    Request::Set(config) => state.config = config,
                    _ => panic!("unexpected operation"),
                }
                Ok(state.clone())
            })
            .unwrap();
            assert_eq!(result.config, expected);
        }
    }

    #[test]
    fn search_alias_filename_favorites_and_span() {
        let mut ui = super::Library::default();
        let file = PathBuf::from("Lake.JPG");
        ui.state.config.names.insert(file.clone(), "薄荷湖".into());
        ui.query = "薄荷".into();
        assert!(ui.matches(&file));
        ui.query = "lake".into();
        assert!(ui.matches(&file));
        ui.favorites_only = true;
        assert!(!ui.matches(&file));
        let c = &mut ui.state.config;
        c.favorites.insert(file.clone());
        c.mode = Mode::Span;
        c.disabled_screens.insert("B".into());
        assign(c, "B", file.clone()).unwrap();
        assert_eq!(c.shared.as_ref(), Some(&file));
        assert!(c.screens.is_empty() && c.disabled_screens.contains("B"));
        assert!(ui.matches(&file));
    }

    #[test]
    fn invalid_drop_does_not_contact_engine() {
        let paths = vec![
            PathBuf::from("relative.mp4"),
            std::env::current_exe().unwrap(),
        ];
        assert!(
            execute(Request::Import(paths), String::new(), |_| panic!(
                "unexpected IPC"
            ))
            .is_err()
        );
    }

    #[test]
    fn remove_only_forwards_a_reference() {
        let path = std::env::current_exe().unwrap();
        execute(Request::Remove(path.clone()), String::new(), |op| {
            assert!(matches!(op,Request::Remove(p) if p==path));
            Ok(State::default())
        })
        .unwrap();
        assert!(path.is_file());
    }

    #[test]
    fn mirror_resumes_without_replacing_screen_choices() {
        let mut config = Config {
            paused: true,
            ..Default::default()
        };
        config.screens.insert("a".into(), "old.mp4".into());
        assign(&mut config, "a", "new.mp4".into()).unwrap();
        assert!(!config.paused);
        assert_eq!(config.shared, Some("new.mp4".into()));
        assert_eq!(config.screens["a"], PathBuf::from("old.mp4"));
    }

    #[test]
    fn independent_requires_target_and_only_updates_that_screen() {
        let mut config = Config {
            mode: Mode::Independent,
            paused: true,
            ..Default::default()
        };
        assert!(assign(&mut config, "", "a.mp4".into()).is_err());
        assert!(config.paused && config.screens.is_empty());
        assign(&mut config, "a", "a.mp4".into()).unwrap();
        assign(&mut config, "b", "b.mp4".into()).unwrap();
        assert_eq!(config.screens["a"], PathBuf::from("a.mp4"));
        assert_eq!(config.screens["b"], PathBuf::from("b.mp4"));
        assert_eq!(config.shared, None);
    }
}
