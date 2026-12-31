use crate::{
    icons::glyph,
    style::{Palette, row},
    *,
};
use gpui::{Div, ElementId, ExternalPaths, FontWeight, MouseButton, Render, div, px, rgb};
use gpui_component::{
    Disableable, Icon, TitleBar,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    tooltip::Tooltip,
};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEventType};

// Leave equal space on both sides of the system's three window controls.
pub(super) const WINDOW_BUTTON_INSET: f32 = 18.;
const COMPACT_WIDTH: f32 = 2. * WINDOW_BUTTON_INSET + 60.;
const STATUS_HEIGHT: f32 = 39.;
const WORKBENCH_TITLE: &str = "脱敏工作台";

fn drag_titlebar(window: &Window) {
    if window.is_fullscreen() || window.default_prevented() {
        return;
    }
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    if let Some(event) = NSApplication::sharedApplication(main_thread).currentEvent()
        && event.r#type() == NSEventType::LeftMouseDown
        && let Some(native_window) = event.window(main_thread)
    {
        // GPUI's start_window_move has no macOS implementation in this version.
        native_window.performWindowDragWithEvent(&event);
    }
}

pub fn tool(
    p: Palette,
    cx: &App,
    id: impl Into<ElementId>,
    icon: &'static str,
    label: &'static str,
) -> Button {
    let style = ButtonCustomVariant::new(cx)
        .color(gpui::transparent_black())
        .foreground(p.ink)
        .hover(p.track.opacity(0.8))
        .active(p.track)
        .shadow(false);
    let mut b = Button::new(id)
        .custom(style)
        .h(px(29.))
        .rounded(px(7.))
        .px(px(9.))
        .text_size(px(13.))
        .text_color(p.ink);
    if !label.is_empty() {
        b = b.label(label)
    }
    if !icon.is_empty() {
        b = b.icon(Icon::default().path(icon).size(px(15.)))
    }
    b
}
pub fn primary(
    p: Palette,
    cx: &App,
    id: impl Into<ElementId>,
    icon: &'static str,
    label: &'static str,
) -> Button {
    let style = ButtonCustomVariant::new(cx)
        .color(p.action)
        .foreground(rgb(0xffffff).into())
        .hover(rgb(0x1d675e).into())
        .active(rgb(0x135248).into())
        .shadow(false);
    tool(p, cx, id, icon, label)
        .custom(style)
        .px(px(14.))
        .h(px(31.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xffffff))
}
pub fn line(p: Palette) -> Div {
    div().flex_shrink_0().h(px(1.)).w_full().bg(p.line)
}
pub fn label(p: Palette, text: impl Into<String>) -> Div {
    div()
        .text_color(p.muted)
        .text_size(px(12.5))
        .line_height(px(19.))
        .child(text.into())
}
pub fn group() -> Div {
    div().flex().flex_col().gap(px(10.))
}
pub fn choice(
    p: Palette,
    cx: &App,
    id: &'static str,
    title: &'static str,
    selected: bool,
) -> Button {
    p.segment(cx, id, title, None, selected)
}
impl Studio {
    pub fn control(&self, node: impl IntoElement) -> Div {
        div().flex().flex_shrink_0().child(node)
    }
    fn nav_row(&self, page: Page, p: Palette, cx: &mut Context<Self>) -> Div {
        let workbench = page == Page::Text;
        let active = if workbench {
            self.page.is_workbench()
        } else {
            self.page == page
        };
        let compact = self.prefs.compact_sidebar;
        let (title, icon) = if workbench {
            (WORKBENCH_TITLE, "shield")
        } else {
            page.info()
        };
        let selected = if p.dark { rgb(0x314b47) } else { rgb(0xdcebe7) };
        self.control(
            row()
                .id(("sidebar-page", page as usize))
                .h(px(37.))
                .rounded(px(8.))
                .w(px(if compact { 46. } else { 165. }))
                .when(compact, |el| el.justify_center())
                .when(!compact, |el| el.gap(px(11.)).px(px(12.)))
                .cursor_pointer()
                .when(active, |el| {
                    el.bg(selected)
                        .text_color(p.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |el| el.hover(|v| v.bg(p.track.opacity(0.6))))
                .child(glyph(icon, 18., if active { p.accent } else { p.muted }))
                .when(!compact, |el| el.child(title))
                .tooltip(move |w, cx| Tooltip::new(title).build(w, cx))
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.go(if workbench { s.material } else { page }, w, cx)
                })),
        )
    }
    fn rail_width(&self) -> f32 {
        if self.prefs.compact_sidebar {
            COMPACT_WIDTH
        } else {
            191.
        }
    }
    fn sidebar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let compact = self.prefs.compact_sidebar;
        let heading = |name: &'static str| {
            label(p, name)
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(11.5))
                .pl(px(12.))
                .mb(px(3.))
        };
        let current = if self.busy() {
            "正在处理"
        } else if self.processor.mode == runtime::Mode::Rules {
            "仅规则"
        } else if self.processor.mode == runtime::Mode::Magpie {
            "Magpie 回环"
        } else if self.processor.engine.is_some() {
            "本地引擎就绪"
        } else {
            "本机处理"
        };
        let navigation = div()
            .flex()
            .flex_col()
            .flex_1()
            .pt(px(15.))
            .px(px(12.))
            .gap(px(3.))
            .when(compact, |el| el.items_center())
            .when(!compact, |el| {
                el.child(
                    row()
                        .h(px(33.))
                        .gap(px(9.))
                        .pl(px(8.))
                        .mb(px(19.))
                        .child(
                            row()
                                .justify_center()
                                .size(px(26.))
                                .bg(p.action)
                                .rounded(px(8.))
                                .child(glyph("shield", 18., rgb(0xffffff).into())),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(15.))
                                .child(TITLE),
                        ),
                )
                .child(heading("工作区"))
            })
            .child(self.nav_row(Page::Text, p, cx))
            .child(self.nav_row(Page::History, p, cx))
            .child(div().h(px(18.)))
            .when(!compact, |el| el.child(heading("偏好设置")))
            .child(self.nav_row(Page::Models, p, cx))
            .child(self.nav_row(Page::Rules, p, cx))
            .child(self.nav_row(Page::Preferences, p, cx));
        let toggle = tool(p, cx, "sidebar-toggle", "sidebar", "")
            .tooltip(if compact {
                "展开侧边栏  ⌃⌘S"
            } else {
                "收起侧边栏  ⌃⌘S"
            })
            .on_click(cx.listener(|s, _, _, cx| s.toggle_sidebar(cx)));
        let footer = row()
            .flex_shrink_0()
            .h(px(STATUS_HEIGHT))
            .when(compact, |el| el.justify_center())
            .when(!compact, |el| el.gap(px(8.)).px(px(23.)))
            .child(glyph("lock", 16., p.accent))
            .when(!compact, |el| el.child(label(p, current)));
        div()
            .w(px(self.rail_width()))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(p.shell)
            .child(navigation)
            .child(
                row()
                    .h(px(34.))
                    .flex_shrink_0()
                    .when(compact, |el| el.justify_center())
                    .when(!compact, |el| el.px(px(14.)))
                    .child(toggle),
            )
            .child(footer)
    }
    fn toolbar(&self, p: Palette, cx: &mut Context<Self>) -> TitleBar {
        let compact = self.prefs.compact_sidebar;
        let workbench = self.page.is_workbench();
        let material = self.material_label(cx);
        let title = if workbench {
            WORKBENCH_TITLE
        } else {
            self.page.info().0
        };
        let actions = match self.page {
            Page::Pdf => self.pdf_tools(p, cx),
            Page::Image => self.art_tools(p, cx),
            Page::Text => self.text_tools(p, cx),
            Page::History => self.history_tools(p, cx),
            Page::Rules => row()
                .gap(px(6.))
                .child(
                    tool(p, cx, "try", "scan", "测试规则")
                        .disabled(self.busy())
                        .on_click(cx.listener(|s, _, w, cx| s.rules_action(true, w, cx))),
                )
                .child(
                    primary(p, cx, "apply", "check", "应用规则")
                        .disabled(self.busy())
                        .on_click(cx.listener(|s, _, w, cx| s.rules_action(false, w, cx))),
                ),
            Page::Models => row().child(
                tool(p, cx, "reload", "reset", "重新加载")
                    .disabled(self.busy())
                    .on_click(cx.listener(|s, _, w, cx| s.reload(w, cx))),
            ),
            Page::Preferences => row().child(
                tool(p, cx, "clear-all", "clear", "清除会话")
                    .disabled(self.busy())
                    .on_click(cx.listener(|s, _, w, cx| s.clear(w, cx))),
            ),
        };
        let mut tools = row().flex_shrink_0().gap(px(6.));
        if workbench {
            let disabled = self.busy() || self.import_dialog;
            tools = tools
                .when(self.page != Page::Text, |el| {
                    el.child(
                        tool(p, cx, "workbench-clear", "clear", "")
                            .tooltip("清除当前材料")
                            .disabled(disabled)
                            .on_click(cx.listener(|s, _, w, cx| s.clear_material(w, cx))),
                    )
                })
                .child(
                    tool(p, cx, "workbench-open", "folder", "打开文件")
                        .tooltip("打开文本、图片或 PDF  ⌘O")
                        .disabled(disabled)
                        .on_click(cx.listener(|s, _, w, cx| s.choose_file(w, cx))),
                )
                .child(
                    tool(p, cx, "workbench-paste", "paste", "")
                        .tooltip("粘贴文本或图片  ⌘V")
                        .disabled(disabled)
                        .on_click(cx.listener(|s, _, w, cx| s.paste_material(w, cx))),
                )
                .when(self.page != Page::Text, |el| {
                    el.child(
                        tool(p, cx, "workbench-text", "edit", "新建文本")
                            .disabled(disabled)
                            .on_click(cx.listener(|s, _, w, cx| s.new_text(w, cx))),
                    )
                });
        }
        TitleBar::new()
            .h(px(55.))
            .pl_0()
            .bg(p.shell)
            .border_0()
            .child(div().w(px(self.rail_width())).flex_shrink_0().h_full())
            .child(
                row()
                    .flex_1()
                    .h_full()
                    .gap(px(12.))
                    .px(px(20.))
                    .bg(p.paper)
                    .border_b_1()
                    .border_color(p.line)
                    .when(compact, |el| el.pl(px(12.)))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .flex_shrink_0()
                            .child(title),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .min_w_0()
                            .flex_1()
                            .when_some(material, |el, kind| {
                                el.child(label(p, kind).flex_shrink_0())
                                    .when_some(self.material_name.clone(), |el, name| {
                                        el.child(label(p, name).min_w_0().truncate())
                                    })
                            }),
                    )
                    .when(workbench, |el| el.child(tools))
                    .child(actions),
            )
    }
    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.prefs.compact_sidebar = !self.prefs.compact_sidebar;
        self.persist(cx)
    }

    fn status(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let status = row()
            .flex_shrink_0()
            .h(px(STATUS_HEIGHT))
            .px(px(19.))
            .gap(px(7.))
            .text_size(px(12.))
            .text_color(p.muted)
            .border_t_1()
            .border_color(p.line)
            .bg(p.paper);
        if let Some(job) = &self.job {
            return status
                .child(glyph("scan", 15., p.accent))
                .child(job.status())
                .child(div().flex_1())
                .child(
                    tool(p, cx, "cancel-job", "cross", "取消")
                        .disabled(job.cancelled())
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.cancel();
                            cx.notify()
                        })),
                );
        }
        if let Some((msg, error)) = &self.notice {
            let color = if *error {
                rgb(if p.dark { 0xffb595 } else { 0xa34a2c }).into()
            } else {
                p.accent
            };
            return status
                .text_color(color)
                .child(glyph(if *error { "info" } else { "check" }, 15., color))
                .child(div().flex_1().truncate().child(msg.clone()))
                .child(tool(p, cx, "dismiss", "cross", "").on_click(cx.listener(
                    |s, _, _, cx| {
                        s.notice = None;
                        cx.notify()
                    },
                )));
        }
        let detail = match self.page {
            Page::Pdf => self.pdf_status(),
            Page::Image => self.art_status(),
            Page::Text => self.text.status(&self.prefs, self.processor.mode),
            Page::History => "本机记录处理时间、材料类型和识别数量".into(),
            Page::Rules => "词典与正则仅保留在当前会话".into(),
            Page::Models => "模型文件在本机校验，处理文档时不会下载".into(),
            Page::Preferences => "偏好设置保存在本机".into(),
        };
        status
            .child(glyph("info", 14., p.muted))
            .child(div().flex_1().truncate().child(detail))
            .child(self.processor.description())
    }
}

impl Render for Studio {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let body = match self.page {
            Page::Pdf | Page::Image => self.art_body(p, cx),
            Page::Text => self.text_body(p, cx),
            Page::History => self.history_view(p, cx),
            Page::Models => self.model_view(p, cx),
            Page::Rules => self.rule_view(p, cx),
            Page::Preferences => self.preference_view(p, cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.shell)
            .text_color(p.ink)
            .text_size(px(13.5))
            .track_focus(&self.focus)
            .on_action(cx.listener(|s, _: &WorkbenchPage, w, cx| s.go(s.material, w, cx)))
            .on_action(cx.listener(|s, _: &OpenFile, w, cx| {
                if s.page.is_workbench() {
                    s.choose_file(w, cx)
                }
            }))
            .on_action(cx.listener(|s, _: &ConfirmPage, w, cx| {
                if matches!(s.page, Page::Image | Page::Pdf) {
                    s.confirm_page(w, cx)
                }
            }))
            .when(self.page.is_workbench(), |el| {
                el.capture_action(cx.listener(|s, _: &input::Paste, w, cx| {
                    if s.page == Page::Text
                        && s.text.editing
                        && !s.board.has_text()
                        && let Some(bytes) = s.board.image()
                    {
                        cx.stop_propagation();
                        s.import_clipboard_image(bytes, w, cx);
                    }
                }))
                .on_action(cx.listener(|s, _: &input::Paste, w, cx| s.paste_material(w, cx)))
            })
            .when(matches!(self.page, Page::Image | Page::Pdf), |el| {
                el.key_context("Artwork")
                    .on_modifiers_changed(|_, w, _| w.refresh())
                    .on_action(
                        cx.listener(|s, _: &input::Undo, _, cx| {
                            s.edit_stage(stage::Edit::Undo, cx)
                        }),
                    )
                    .on_action(
                        cx.listener(|s, _: &input::Redo, _, cx| {
                            s.edit_stage(stage::Edit::Redo, cx)
                        }),
                    )
                    .on_key_down(cx.listener(|s, e, w, cx| s.art_key(e, w, cx)))
            })
            .on_action(cx.listener(|s, _: &Run, w, cx| s.perform(w, cx)))
            .on_action(cx.listener(|s, _: &CopyResult, _, cx| {
                if s.page == Page::Text {
                    s.copy_result(cx)
                }
            }))
            .on_action(cx.listener(|s, _: &Settings, w, cx| s.go(Page::Preferences, w, cx)))
            .on_action(cx.listener(|s, _: &ToggleSidebar, _, cx| s.toggle_sidebar(cx)))
            .on_action(cx.listener(|s, _: &Export, w, cx| s.export(w, cx)))
            .on_action(cx.listener(|s, _: &ClearSession, w, cx| s.clear(w, cx)))
            .on_action(cx.listener(|s, _: &CancelTask, _, cx| {
                s.cancel();
                cx.notify()
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .on_mouse_down(MouseButton::Left, |event, window, _| {
                        if event.click_count == 1 {
                            drag_titlebar(window);
                        }
                    })
                    .child(self.toolbar(p, cx)),
            )
            .child(
                row().flex_1().min_h_0().child(self.sidebar(p, cx)).child(
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .when(self.page.is_workbench(), |el| {
                                    el.on_drop(cx.listener(|s, files: &ExternalPaths, w, cx| {
                                        s.accept_paths(files.paths(), w, cx)
                                    }))
                                })
                                .child(body),
                        )
                        .child(self.status(p, cx)),
                ),
            )
    }
}
