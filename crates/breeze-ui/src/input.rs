use super::*;
use std::ops::Range;

pub(super) struct Editor {
    pub path: Option<PathBuf>,
    pub text: String,
    marked: Option<Range<usize>>,
    pub all: bool,
}

impl Editor {
    fn selection(&self) -> Range<usize> {
        let len = self.text.encode_utf16().count();
        (if self.all { 0 } else { len })..len
    }
}

impl Library {
    pub(super) fn edit(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.stop_motion(cx);
        let text = path
            .as_ref()
            .map(|p| self.name(p))
            .unwrap_or_else(|| self.query.clone());
        self.editor = Some(Editor {
            path,
            text,
            marked: None,
            all: true,
        });
        cx.notify();
    }
    pub(super) fn commit(&mut self, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.take() {
            if let Some(path) = ed.path {
                let name = ed.text.trim().to_owned();
                self.change(cx, move |c| {
                    if name.is_empty() {
                        c.names.remove(&path);
                    } else {
                        c.names.insert(path, name);
                    }
                });
            } else {
                self.query = ed.text;
            }
        }
        cx.notify();
    }
    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stroke = &event.keystroke;
        let ctrl = stroke.modifiers.control;
        match (ctrl, stroke.key.as_str()) {
            (true, "f") => self.edit(None, cx),
            (true, "o") => self.pick(stroke.modifiers.shift, cx),
            (_, "escape") => {
                if self.editor.take().is_none() {
                    self.query.clear();
                    self.settings = false;
                }
                self.stop_motion(cx);
            }
            _ if self.editor.is_some() => {
                let ed = self.editor.as_mut().unwrap();
                if ed.marked.is_some() {
                    return;
                }
                match (ctrl, stroke.key.as_str()) {
                    (true, "a") => ed.all = true,
                    (true, "v") => {
                        if let Some(s) = cx.read_from_clipboard().and_then(|c| c.text()) {
                            self.replace_text_in_range(None, &s, window, cx);
                        }
                    }
                    (_, "enter") => self.commit(cx),
                    (_, "backspace" | "delete") => {
                        if ed.all {
                            ed.text.clear();
                        } else {
                            ed.text.pop();
                        }
                        ed.all = false;
                    }
                    _ => return,
                }
            }
            (false, "space") => self.send(Request::Pause(!self.state.config.paused), cx),
            (true, "n") => self.send(Request::Next, cx),
            (false, "enter") => {
                if let Some(p) = self
                    .state
                    .config
                    .library
                    .iter()
                    .find(|p| self.matches(p))
                    .cloned()
                {
                    self.apply(p, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn editor_row(&self, cx: &Context<Self>) -> impl IntoElement {
        let ed = self.editor.as_ref().unwrap();
        let entity = cx.entity();
        let focus = self.focus.clone().unwrap();
        let rename = ed.path.is_some();
        let input = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
            },
        )
        .absolute()
        .size_full();
        div()
            .flex()
            .gap_2()
            .items_center()
            .flex_none()
            .child(if rename {
                "显示名称"
            } else {
                "搜索壁纸"
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(0x45be99))
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .truncate()
                            .when(ed.all, |d| d.bg(rgba(0x56cfa966)))
                            .child(if ed.text.is_empty() {
                                if rename {
                                    "清空后保存可恢复文件名".to_owned()
                                } else {
                                    "输入文件名或别名…".to_owned()
                                }
                            } else {
                                format!("{}│", ed.text)
                            }),
                    )
                    .child(input),
            )
            .child(self.button(
                "save",
                if rename { "保存" } else { "完成" },
                true,
                cx,
                Self::commit,
            ))
            .child(self.button("cancel", "取消", false, cx, |u, _| u.editor = None))
    }
}

impl EntityInputHandler for Library {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let bytes: Vec<_> = self.editor.as_ref()?.text.encode_utf16().collect();
        let text = String::from_utf16_lossy(bytes.get(r.clone())?);
        *actual = Some(r);
        Some(text)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.editor.as_ref()?.selection(),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.editor.as_ref()?.marked.clone()
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if let Some(ed) = &mut self.editor {
            ed.marked = None;
        }
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = &mut self.editor else { return };
        let r = range.or(ed.marked.take()).unwrap_or_else(|| ed.selection());
        let mut data: Vec<_> = ed.text.encode_utf16().collect();
        if data.get(r.clone()).is_none() {
            return;
        }
        data.splice(r, text.replace(['\n', '\r'], "").encode_utf16());
        ed.text = String::from_utf16_lossy(&data);
        ed.all = false;
        self.stop_motion(cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_text_in_range(r, text, window, cx);
        if let Some(ed) = &mut self.editor {
            let end = ed.text.encode_utf16().count();
            ed.marked =
                (!text.is_empty()).then_some(end.saturating_sub(text.encode_utf16().count())..end);
        }
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.editor.as_ref()?.selection().end)
    }
}
