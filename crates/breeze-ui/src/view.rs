use super::*;
use breeze_common::{Fit, PausePolicy};

const MINT: u32 = 0x70e5ba;
const INK: u32 = 0x103c32;

fn brand_icon() -> Arc<Image> {
    static ICON: std::sync::OnceLock<Arc<Image>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("breeze.png").to_vec(),
        ))
    })
    .clone()
}

fn row() -> Div {
    div().flex().items_center().gap_2()
}
fn column() -> Div {
    div().flex().flex_col()
}

impl Library {
    pub(super) fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        selected: bool,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label: SharedString = label.into();
        let base = if self.dark { 0x2a3937 } else { 0xeaf1ef };
        row()
            .id(id)
            .justify_center()
            .flex_none()
            .px_3()
            .h(px(34.))
            .rounded_lg()
            .cursor_pointer()
            .bg(rgb(if selected { MINT } else { base }))
            .when(selected, |b| b.text_color(rgb(INK)))
            .hover(|b| b.bg(rgb(0x9cefd1)).text_color(rgb(INK)))
            .child(label)
            .on_click(cx.listener(move |ui, _, _, cx| {
                action(ui, cx);
                cx.notify();
            }))
    }

    pub(super) fn change(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Config)) {
        if !self.connected {
            self.send(Request::Get, cx);
            return;
        }
        let mut config = self.state.config.clone();
        edit(&mut config);
        self.send(Request::Set(config), cx);
    }
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        let (canvas, panel, text, muted, line, tint) = if self.dark {
            (0x111918, 0x1c2726, 0xeffaf6, 0xa3b8b2, 0x30413e, 0x203f36)
        } else {
            (0xf4f8f7, 0xffffff, 0x172e29, 0x536c65, 0xdce8e4, 0xd9f8eb)
        };
        let c = &self.state.config;
        let mirror = c.mode != Mode::Independent;
        let active = if mirror {
            c.shared.as_ref()
        } else {
            c.screens.get(&self.screen)
        };
        let muted_label = || div().text_color(rgb(muted)).text_size(px(13.));
        let header = row()
            .justify_between()
            .flex_none()
            .child(
                row()
                    .gap_3()
                    .child(img(brand_icon()).size(px(40.)))
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Breeze"),
                    )
                    .child(muted_label().child("动态壁纸")),
            )
            .child(
                row()
                    .child(self.button("refresh", "刷新", false, cx, |u, cx| {
                        u.send(Request::Get, cx)
                    }))
                    .child(self.button(
                        "theme",
                        if self.dark { "浅色" } else { "深色" },
                        false,
                        cx,
                        |u, _| u.dark = !u.dark,
                    ))
                    .child(self.button(
                        "pause",
                        if c.paused {
                            "继续播放"
                        } else {
                            "暂停播放"
                        },
                        c.paused,
                        cx,
                        |u, cx| u.send(Request::Pause(!u.state.config.paused), cx),
                    )),
            );
        let mut targets = row()
            .flex_wrap()
            .child(muted_label().w(px(76.)).child("显示模式"))
            .child(
                self.button("mirror", "复制", c.mode == Mode::Mirror, cx, |u, cx| {
                    u.change(cx, |c| c.mode = Mode::Mirror)
                }),
            )
            .child(
                self.button("span", "跨屏", c.mode == Mode::Span, cx, |u, cx| {
                    u.change(cx, |c| c.mode = Mode::Span)
                }),
            )
            .child(self.button("separate", "独立", !mirror, cx, |u, cx| {
                u.change(cx, |c| c.mode = Mode::Independent)
            }));
        if mirror {
            targets = targets.child(muted_label().ml_2().child(format!(
                "共用壁纸  ·  {} 台显示器",
                self.state.monitors.len()
            )));
        } else {
            for (i, m) in self.state.monitors.iter().enumerate() {
                let id = m.id.clone();
                let label = format!(
                    "{} · {}",
                    id.trim_start_matches(r"\\.\"),
                    if m.visible { "可见" } else { "遮挡" }
                );
                targets = targets.child(self.button(
                    ("monitor", i),
                    label,
                    id == self.screen,
                    cx,
                    move |u, _| u.screen = id.clone(),
                ));
            }
        }
        let mut settings = row()
            .flex_wrap()
            .child(muted_label().w(px(76.)).child("遮挡暂停"));
        for (policy, name) in [
            (PausePolicy::PerScreen, "仅被遮挡屏幕"),
            (PausePolicy::All, "全部暂停"),
            (PausePolicy::Never, "关闭"),
        ] {
            settings =
                settings.child(
                    self.button(name, name, c.pause == policy, cx, move |u, cx| {
                        u.change(cx, |c| c.pause = policy)
                    }),
                );
        }
        settings = settings.child(div().flex_1()).child(self.button(
            "autostart",
            if c.autostart {
                "开机启动 · 开"
            } else {
                "开机启动 · 关"
            },
            c.autostart,
            cx,
            |u, cx| u.change(cx, |c| c.autostart = !c.autostart),
        ));
        let mut controls = column()
            .gap_3()
            .p_4()
            .rounded_xl()
            .bg(rgb(panel))
            .border_1()
            .border_color(rgb(line))
            .flex_none()
            .child(targets)
            .child(settings);

        if self.settings {
            controls = controls.child(self.advanced(cx));
        }
        let empty = c.library.is_empty();
        let upload = row()
            .flex_none()
            .justify_between()
            .px_6()
            .rounded_xl()
            .h(px(if empty { 144. } else { 84. }))
            .bg(linear_gradient(
                115.,
                linear_color_stop(rgb(tint), 0.),
                linear_color_stop(rgb(panel), 1.),
            ))
            .child(
                column()
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("拖入视频、图片或文件夹"),
                    )
                    .child(muted_label().child("MP4 / JPG / PNG   ·   批量导入后应用首项")),
            )
            .child(
                row()
                    .child(self.button("folder", "导入文件夹", false, cx, |u, cx| {
                        u.pick(true, cx)
                    }))
                    .child(
                        self.button("pick", "＋  选择文件", true, cx, |u, cx| {
                            u.pick(false, cx)
                        })
                        .h(px(42.))
                        .px_5(),
                    ),
            );
        let mut grid = div().flex().flex_wrap().gap(px(16.)).w_full().flex_none();
        let available = f32::from(window.viewport_size().width) - 52.;
        let columns = ((available + 16.) / 250.).floor().max(1.);
        let width = ((available + 16.) / columns - 16.).floor();
        for (i, path) in c.library.iter().enumerate() {
            if !self.matches(path) {
                continue;
            }
            let selected = if mirror {
                !self.state.applied.is_empty() && self.state.applied.values().all(|v| v == path)
            } else {
                self.state.applied.get(&self.screen) == Some(path)
            };
            let name = self.name(path);
            let apply = path.clone();
            let hover = path.clone();
            let remove = path.clone();
            let rename = path.clone();
            let favorite = path.clone();
            let reveal = path.clone();
            let starred = c.favorites.contains(path);
            let live = self.motion.path.as_ref() == Some(path);
            let mut cover = row()
                .id(("cover", i))
                .w_full()
                .h(px(width * 0.56))
                .justify_center()
                .relative()
                .overflow_hidden()
                .cursor_pointer()
                .bg(linear_gradient(
                    140.,
                    linear_color_stop(rgb(0x397c78), 0.),
                    linear_color_stop(rgb(0x202944), 1.),
                ))
                .on_hover(cx.listener(move |u, over: &bool, _, cx| u.hover_card(&hover, *over, cx)))
                .on_click(cx.listener(move |u, _, _, cx| u.apply(apply.clone(), cx)));
            let frame = if live {
                self.motion.frame.as_ref()
            } else {
                None
            };
            if let Some(image) = frame.or_else(|| self.previews.get(path).and_then(Option::as_ref))
            {
                cover = cover.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover));
            } else {
                cover = cover.child(div().text_2xl().text_color(rgb(MINT)).child("▷"));
            }
            cover = cover.child(
                div()
                    .absolute()
                    .left_3()
                    .bottom_3()
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .bg(if selected {
                        rgb(MINT)
                    } else {
                        rgba(0x12201ecc)
                    })
                    .text_color(rgb(if selected { INK } else { 0xffffff }))
                    .child(if frame.is_some() {
                        "预览中"
                    } else if selected {
                        "已应用"
                    } else {
                        "点击应用"
                    }),
            );
            grid = grid.child(
                column()
                    .w(px(width))
                    .flex_none()
                    .rounded_xl()
                    .overflow_hidden()
                    .bg(rgb(panel))
                    .border_1()
                    .border_color(rgb(if selected { MINT } else { line }))
                    .hover(|s| s.border_color(rgb(MINT)))
                    .child(cover)
                    .child(
                        column()
                            .p_2()
                            .gap_1()
                            .child(
                                row()
                                    .child(div().flex_1().min_w_0().truncate().child(name))
                                    .child(
                                        self.button(
                                            ("star", i),
                                            if starred { "★" } else { "☆" },
                                            starred,
                                            cx,
                                            move |u, cx| {
                                                u.change(cx, |c| {
                                                    if !c.favorites.remove(&favorite) {
                                                        c.favorites.insert(favorite.clone());
                                                    }
                                                });
                                            },
                                        )
                                        .h(px(26.))
                                        .px_2(),
                                    ),
                            )
                            .child(
                                row()
                                    .justify_between()
                                    .gap_1()
                                    .child(
                                        self.button(
                                            ("rename", i),
                                            "重命名",
                                            false,
                                            cx,
                                            move |u, cx| u.edit(Some(rename.clone()), cx),
                                        )
                                        .text_xs()
                                        .px_2()
                                        .h(px(28.)),
                                    )
                                    .child(
                                        self.button(
                                            ("reveal", i),
                                            "文件位置",
                                            false,
                                            cx,
                                            move |_, cx| cx.reveal_path(&reveal),
                                        )
                                        .text_xs()
                                        .px_2()
                                        .h(px(28.)),
                                    )
                                    .child(
                                        self.button(
                                            ("remove", i),
                                            "移除",
                                            false,
                                            cx,
                                            move |u, cx| {
                                                u.send(Request::Remove(remove.clone()), cx)
                                            },
                                        )
                                        .text_xs()
                                        .px_2()
                                        .h(px(28.)),
                                    ),
                            ),
                    ),
            );
        }
        let count = c.library.iter().filter(|p| self.matches(p)).count();
        if count == 0 && !empty {
            grid = grid.child(muted_label().child("没有匹配项，请调整搜索或收藏筛选。"));
        }
        let monitored = self
            .state
            .monitors
            .iter()
            .filter(|m| (mirror || m.id == self.screen) && !c.disabled_screens.contains(&m.id));
        let obscured = monitored.clone().filter(|m| !m.visible).count();
        let status = if self.busy {
            "处理中…"
        } else if !self.connected {
            "未连接"
        } else if self.state.error.is_some() {
            "应用失败"
        } else if self.state.pending {
            "正在准备首帧…"
        } else if active.is_some_and(|p| breeze_common::is_image(p))
            && monitored.clone().count() > 0
        {
            "静态壁纸"
        } else if c.paused {
            "手动暂停"
        } else if self.state.monitors.is_empty() {
            "未检测到屏幕"
        } else if monitored.clone().count() == 0 {
            "屏幕已禁用"
        } else if active.is_none() {
            "未设置壁纸"
        } else if c.pause == PausePolicy::All
            && self
                .state
                .monitors
                .iter()
                .any(|m| !m.visible && !c.disabled_screens.contains(&m.id))
            || c.pause == PausePolicy::PerScreen && obscured == monitored.count()
        {
            "遮挡暂停"
        } else if c.pause == PausePolicy::PerScreen && obscured > 0 {
            "部分屏幕暂停"
        } else {
            "已启用"
        };
        column()
            .id("library")
            .track_focus(&focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .bg(rgb(canvas))
            .font_family("Microsoft YaHei UI")
            .text_color(rgb(text))
            .text_size(px(14.))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.border_2().border_color(rgb(MINT)))
            .on_drop(cx.listener(|u, files: &ExternalPaths, _, cx| {
                u.send(Request::Import(files.paths().to_vec()), cx)
            }))
            .child(div().px_6().py_4().child(header))
            .when(self.editor.is_some(), |root| {
                root.child(div().px_6().pb_3().child(self.editor_row(cx)))
            })
            .child(
                column()
                    .id("content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .pb_5()
                    .gap_4()
                    .child(controls)
                    .child(upload)
                    .child(
                        row()
                            .justify_between()
                            .flex_none()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("壁纸库   {count}")),
                            )
                            .child(
                                row()
                                    .child(self.button(
                                        "search",
                                        if self.query.is_empty() {
                                            "搜索  Ctrl+F"
                                        } else {
                                            "修改搜索"
                                        },
                                        !self.query.is_empty(),
                                        cx,
                                        |u, cx| u.edit(None, cx),
                                    ))
                                    .when(!self.query.is_empty(), |r| {
                                        r.child(self.button(
                                            "clear",
                                            "清除",
                                            false,
                                            cx,
                                            |u, cx| {
                                                u.query.clear();
                                                u.editor = None;
                                                u.stop_motion(cx);
                                            },
                                        ))
                                    })
                                    .child(self.button(
                                        "favorites",
                                        "收藏",
                                        self.favorites_only,
                                        cx,
                                        |u, cx| {
                                            u.favorites_only = !u.favorites_only;
                                            u.stop_motion(cx);
                                        },
                                    ))
                                    .child(self.button("next", "下一张", false, cx, |u, cx| {
                                        u.send(Request::Next, cx)
                                    }))
                                    .child(self.button(
                                        "settings",
                                        "设置",
                                        self.settings,
                                        cx,
                                        |u, _| u.settings = !u.settings,
                                    )),
                            ),
                    )
                    .child(grid),
            )
            .child(
                row()
                    .flex_none()
                    .border_t_1()
                    .border_color(rgb(line))
                    .bg(rgb(panel))
                    .px_6()
                    .py_3()
                    .child(
                        div()
                            .size_2()
                            .rounded_full()
                            .bg(rgb(if self.connected && !c.paused {
                                0x32bf90
                            } else {
                                muted
                            })),
                    )
                    .child(status)
                    .child(
                        muted_label().flex_1().truncate().child(
                            self.state
                                .error
                                .clone()
                                .unwrap_or_else(|| self.message.clone()),
                        ),
                    )
                    .child(muted_label().child("移除仅删记录  ·  关闭窗口后后台继续运行")),
            )
    }
}

impl Library {
    pub(super) fn name(&self, path: &std::path::Path) -> String {
        self.state
            .config
            .names
            .get(path)
            .cloned()
            .unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
    }
    pub(super) fn matches(&self, path: &std::path::Path) -> bool {
        let query = self
            .editor
            .as_ref()
            .filter(|ed| ed.path.is_none())
            .map(|ed| ed.text.as_str())
            .unwrap_or(&self.query)
            .trim()
            .to_lowercase();
        (!self.favorites_only || self.state.config.favorites.contains(path))
            && (query.is_empty()
                || self.name(path).to_lowercase().contains(&query)
                || path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&query))
    }
    pub(super) fn apply(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let mut config = self.state.config.clone();
        match assign(&mut config, &self.screen, path) {
            Ok(()) => self.send(Request::Set(config), cx),
            Err(e) => {
                self.message = e.to_string();
                cx.notify();
            }
        }
    }
    fn advanced(&self, cx: &Context<Self>) -> Div {
        let c = &self.state.config;
        let label = |s: &'static str| div().w(px(76.)).child(s);
        let mut display = row().flex_wrap().child(label("帧率"));
        for rate in [24, 30, 60] {
            display = display.child(self.button(
                ("fps", rate as usize),
                format!("{rate} fps"),
                c.fps == rate,
                cx,
                move |u, cx| u.change(cx, |c| c.fps = rate),
            ));
        }
        display = display.child(div().ml_3().child("缩放"));
        for (mode, name) in [
            (Fit::Fill, "填充"),
            (Fit::Fit, "适应"),
            (Fit::Stretch, "拉伸"),
        ] {
            display = display.child(self.button(name, name, c.fit == mode, cx, move |u, cx| {
                u.change(cx, |c| c.fit = mode)
            }));
        }
        let energy = row()
            .flex_wrap()
            .child(label("电源策略"))
            .child(self.button(
                "battery",
                if c.pause_on_battery {
                    "电池暂停 · 开"
                } else {
                    "电池暂停 · 关"
                },
                c.pause_on_battery,
                cx,
                |u, cx| u.change(cx, |c| c.pause_on_battery = !c.pause_on_battery),
            ))
            .child(self.button(
                "saver",
                if c.pause_on_saver {
                    "节能暂停 · 开"
                } else {
                    "节能暂停 · 关"
                },
                c.pause_on_saver,
                cx,
                |u, cx| u.change(cx, |c| c.pause_on_saver = !c.pause_on_saver),
            ));
        let mut outputs = row().flex_wrap().child(label("屏幕开关"));
        for (i, m) in self.state.monitors.iter().enumerate() {
            let id = m.id.clone();
            let enabled = !c.disabled_screens.contains(&id);
            outputs = outputs.child(self.button(
                ("enabled", i),
                format!(
                    "{} · {}",
                    id.trim_start_matches(r"\\.\"),
                    if enabled { "开" } else { "关" }
                ),
                enabled,
                cx,
                move |u, cx| {
                    u.change(cx, |c| {
                        if !c.disabled_screens.remove(&id) {
                            c.disabled_screens.insert(id.clone());
                        }
                    })
                },
            ));
        }
        column().gap_3().child(display).child(energy).child(outputs)
            .child(div().text_xs().child("含虚拟屏，关闭后保留壁纸选择。   Ctrl+O 选文件   ·   Ctrl+Shift+O 选目录   ·   空格 暂停   ·   Ctrl+N 下一张"))
    }
}
