//! Shared document review controls. The render layer can never authorize an export on its own.
use crate::{
    Page, Studio,
    frame::{label, line, primary, tool},
    icons::glyph,
    settings::name,
    stage::{Edit, Stage},
    style::{Palette, row},
};
use gpui::{
    Context, CursorStyle, Div, ExternalPaths, FontWeight, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollWheelEvent, Window, div, prelude::*, px,
    uniform_list,
};
use gpui_component::Disableable;
use std::ops::Range;

impl Studio {
    pub fn stage(&self) -> &Stage {
        if self.page == Page::Pdf {
            &self.pdf.stage
        } else {
            &self.image.stage
        }
    }
    pub fn stage_mut(&mut self) -> &mut Stage {
        if self.page == Page::Pdf {
            &mut self.pdf.stage
        } else {
            &mut self.image.stage
        }
    }
    pub fn art_status(&self) -> String {
        let stage = self.stage();
        if stage.original {
            return "当前显示未遮盖的原图，返回结果预览后可确认复核".into();
        }
        let Some(page) = stage.page.as_ref() else {
            return "仅在本机处理，原文件不会被修改".into();
        };
        let scan = page.scan();
        let (w, h) = page.size();
        let detail = if self.image.orientation > 1 {
            "  ·  已校正方向"
        } else {
            ""
        };
        let note = if scan.uncertain > 0 {
            format!("  ·  {} 处低分候选未自动遮盖", scan.uncertain)
        } else {
            String::new()
        };
        format!(
            "{w} × {h} px{detail}   ·   {}   ·   {} 行   ·   {} ms{note}",
            scan.engine, scan.lines, scan.ocr_ms
        )
    }
    pub fn edit_stage(&mut self, edit: Edit, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.notice = None;
        self.stage_mut().edit(edit);
        cx.notify()
    }
    pub fn art_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.platform || k.modifiers.alt || k.modifiers.control {
            return;
        }
        if self.page == Page::Pdf {
            match k.key.as_str() {
                "pageup" | "[" => {
                    self.navigate(self.pdf.current.saturating_sub(1), w, cx);
                    return;
                }
                "pagedown" | "]" => {
                    self.navigate(self.pdf.current + 1, w, cx);
                    return;
                }
                _ => (),
            }
        }
        let step = if k.modifiers.shift { 10 } else { 1 };
        let edit = match k.key.as_str() {
            "backspace" | "delete" => Edit::Delete,
            "escape" => Edit::Escape,
            "left" => Edit::Move(-step, 0),
            "right" => Edit::Move(step, 0),
            "up" => Edit::Move(0, -step),
            "down" => Edit::Move(0, step),
            "h" => Edit::Pan,
            "b" => Edit::Draw,
            "0" => Edit::Fit,
            "=" | "+" => Edit::Zoom(1.25),
            "-" => Edit::Zoom(0.8),
            "o" => Edit::Compare,
            _ => return,
        };
        self.edit_stage(edit, cx)
    }
    pub fn confirm_page(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.stage().original || self.stage().dirty() {
            return;
        }
        if !self.stage().displayed.get() {
            self.fail("当前页面未成功显示，请重新打开后复核", cx);
            return;
        }
        if self.page == Page::Image && self.stage().count() == 0 {
            self.fail("请先手动补遮需要保护的内容", cx);
            return;
        }
        if let Some(p) = &mut self.stage_mut().page {
            p.confirm(!p.confirmed());
            self.notice = None;
            cx.notify()
        }
    }
    pub fn art_tools(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let busy = self.busy();
        let present = self.image.source.is_some();
        let open = tool(p, cx, "art-open", "folder", "打开图片")
            .tooltip("打开本机文件  ⌘O")
            .disabled(busy)
            .on_click(cx.listener(|s, _, w, cx| s.choose_file(w, cx)));
        let paste = tool(p, cx, "art-paste", "paste", "粘贴")
            .tooltip("从剪贴板导入  ⌘V")
            .disabled(busy)
            .on_click(cx.listener(|s, _, w, cx| s.paste_image(w, cx)));
        let retry = tool(p, cx, "art-retry", "reset", "重新识别")
            .disabled(busy || !present)
            .on_click(cx.listener(|s, _, w, cx| s.perform(w, cx)));
        let save = primary(p, cx, "save-art", "export", "导出副本")
            .disabled(busy || !self.image.ready())
            .on_click(cx.listener(|s, _, w, cx| s.export(w, cx)));
        row()
            .gap(px(5.))
            .child(open)
            .child(self.control(paste))
            .when(present, |el| {
                el.child(self.control(retry)).child(self.control(save))
            })
    }
    fn empty_art(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        if self.page == Page::Pdf {
            return self.empty_pdf(p, cx);
        }
        let retry = self.image.source.is_some();
        let title = if retry {
            "图片尚未完成识别"
        } else {
            "拖入一张图片"
        };
        let hint = if retry {
            "检查当前模型，或重新选择图片"
        } else {
            "支持 PNG、JPEG，也可以使用 ⌘V 粘贴截图"
        };
        let button = primary(
            p,
            cx,
            "open-or-retry",
            if retry { "reset" } else { "folder" },
            if retry {
                "重新识别"
            } else {
                "选择图片"
            },
        )
        .disabled(self.busy())
        .on_click(cx.listener(|s, _, w, cx| s.perform(w, cx)));
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.paper)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .pb(px(52.))
                    .child(
                        row()
                            .justify_center()
                            .size(px(66.))
                            .bg(p.soft)
                            .rounded(px(20.))
                            .mb(px(9.))
                            .child(glyph("image", 31., p.accent)),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(18.))
                            .child(title),
                    )
                    .child(label(p, hint).mb(px(12.)))
                    .child(button),
            )
    }
    fn editing_tools(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let stage = self.stage();
        let button = |id, icon, title: &'static str, edit, active, enabled| {
            let b = tool(p, cx, id, icon, "")
                .size(px(29.))
                .px_0()
                .tooltip(title)
                .disabled(!enabled || self.busy())
                .on_click(cx.listener(move |s, _, _, cx| s.edit_stage(edit, cx)));
            self.control(
                div()
                    .rounded(px(7.))
                    .when(active, |el| el.bg(p.track))
                    .child(b),
            )
        };
        let view = tool(
            p,
            cx,
            "show-original",
            if stage.original { "shield" } else { "eye" },
            if stage.original { "结果" } else { "原图" },
        )
        .disabled(self.busy())
        .tooltip("切换原图与遮盖预览  O")
        .on_click(cx.listener(|s, _, _, cx| s.edit_stage(Edit::Compare, cx)));
        let can_undo = stage.page.as_ref().is_some_and(|v| v.can_undo());
        let can_redo = stage.page.as_ref().is_some_and(|v| v.can_redo());
        let divider = || div().h(px(16.)).w(px(1.)).mx(px(4.)).bg(p.line);
        row()
            .h(px(46.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(2.))
            .bg(p.paper)
            .border_b_1()
            .border_color(p.line)
            .child(button(
                "draw",
                "scan",
                "框选遮盖  B",
                Edit::Draw,
                !stage.pan,
                true,
            ))
            .child(button(
                "pan",
                "hand",
                "平移画布  H",
                Edit::Pan,
                stage.pan,
                true,
            ))
            .child(divider())
            .child(button(
                "zoom-out",
                "minus",
                "缩小  −",
                Edit::Zoom(0.8),
                false,
                true,
            ))
            .child(button("fit", "fit", "适合窗口  0", Edit::Fit, false, true))
            .child(button(
                "zoom-in",
                "add",
                "放大  +",
                Edit::Zoom(1.25),
                false,
                true,
            ))
            .child(divider())
            .child(button(
                "undo-mark",
                "reset",
                "撤销  ⌘Z",
                Edit::Undo,
                false,
                can_undo,
            ))
            .child(button(
                "redo-mark",
                "redo",
                "重做  ⇧⌘Z",
                Edit::Redo,
                false,
                can_redo,
            ))
            .child(div().flex_1())
            .child(self.control(view))
    }

    fn region_row(&self, i: usize, p: Palette, cx: &mut Context<Self>) -> Div {
        let Some(m) = self.stage().page.as_ref().and_then(|v| v.marks().get(i)) else {
            return div().h(px(56.));
        };
        let r = m.rect;
        let kind = m.kind.map_or("手动遮盖", name);
        let score = if m.edited && m.kind.is_some() {
            "已调整".into()
        } else if m.fallback {
            "整行".into()
        } else {
            m.confidence
                .map(|v| format!("{:.0}%", v * 100.))
                .unwrap_or_default()
        };
        let active = self.stage().selected == Some(i);
        let entry = row()
            .id(("region", i))
            .h(px(52.))
            .w_full()
            .gap(px(10.))
            .px(px(9.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(active, |el| el.bg(p.soft))
            .when(!active, |el| el.hover(|v| v.bg(p.shell)))
            .child(label(p, format!("{:02}", i + 1)).text_color(if active {
                p.accent
            } else {
                p.muted
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(px(1.))
                    .child(
                        row()
                            .justify_between()
                            .child(div().font_weight(FontWeight::MEDIUM).child(kind))
                            .child(label(p, score)),
                    )
                    .child(
                        label(p, format!("{} × {} px", r.width(), r.height())).text_size(px(11.5)),
                    ),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.stage_mut().select(i);
                cx.notify()
            }));
        div().h(px(56.)).px(px(10.)).pt(px(2.)).child(entry)
    }
    fn inspector(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let stage = self.stage();
        let Some(page) = &stage.page else {
            return div();
        };
        let scan = page.scan();
        let count = stage.count();
        let selected = stage.selected.is_some();
        let remove = tool(p, cx, "remove-mark", "clear", "")
            .size(px(28.))
            .px_0()
            .disabled(!selected || self.busy())
            .tooltip("移除所选区域  ⌫")
            .on_click(cx.listener(|s, _, _, cx| s.edit_stage(Edit::Delete, cx)));
        let reviewed = stage.confirmed();
        let confirm = if reviewed {
            tool(p, cx, "confirm", "check", "已复核，撤回确认")
        } else {
            primary(p, cx, "confirm", "check", "确认已复核")
        };
        let confirm = confirm
            .disabled(
                self.busy()
                    || stage.dirty()
                    || stage.original
                    || (self.page == Page::Image && count == 0),
            )
            .on_click(cx.listener(|s, _, w, cx| s.confirm_page(w, cx)));
        let mut panel = div()
            .flex()
            .flex_col()
            .h_full()
            .w(px(222.))
            .flex_shrink_0()
            .bg(p.paper)
            .border_l_1()
            .border_color(p.line)
            .child(
                row()
                    .h(px(46.))
                    .gap(px(7.))
                    .flex_shrink_0()
                    .px(px(15.))
                    .border_b_1()
                    .border_color(p.line)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("敏感区域"))
                    .child(label(p, count.to_string()))
                    .child(div().flex_1())
                    .child(self.control(remove)),
            );
        if count == 0 {
            panel = panel.child(div().flex_1().p(px(16.)).child(label(
                p,
                if scan.lines == 0 {
                    "OCR 未读到文字，检查图片方向、清晰度和手写内容。"
                } else {
                    "未自动识别到敏感区域，请逐项检查并手动补遮。"
                },
            )))
        } else {
            let rows = uniform_list(
                "regions",
                count,
                cx.processor(move |s, r: Range<usize>, _, cx| {
                    r.map(|i| s.region_row(i, p, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(stage.list.clone())
            .size_full();
            panel = panel.child(div().flex_1().min_h_0().py(px(9.)).child(rows))
        }
        let score = scan
            .lowest
            .map(|v| format!("最低 OCR 置信度 {:.0}%", v * 100.))
            .unwrap_or("OCR 未读到文字".into());
        let warning = if scan.unread > 0 {
            "存在未能识别的文字块，请手动检查并补遮。"
        } else if page.marks().iter().any(|m| m.fallback) {
            "部分位置已扩大至整行，请核对遮盖范围。"
        } else if count == 0 {
            "零命中仍可能包含敏感信息。"
        } else if selected {
            "拖动调整位置，拖动四角改变大小。按住 ⇧ 可另画一框。"
        } else {
            "请检查低分文字和未遮盖内容，拖动补画遗漏区域。"
        };
        panel.child(line(p)).child(
            div()
                .flex()
                .flex_col()
                .p(px(15.))
                .gap(px(9.))
                .child(label(p, score).text_color(p.ink))
                .child(label(p, warning))
                .child(
                    row()
                        .pt(px(5.))
                        .justify_center()
                        .child(self.control(confirm)),
                ),
        )
    }

    fn finish_drag(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.busy() || !self.stage().dirty() {
            return;
        }
        if !self.stage_mut().finish(e.position) {
            self.fail("框选无效或区域数量超出限制", cx)
        }
        cx.notify()
    }
    fn workspace(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let stage = self.stage();
        let cursor = if stage.pan {
            if stage.dirty() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            }
        } else {
            CursorStyle::Crosshair
        };
        let viewport = div()
            .id("canvas-drag")
            .flex_1()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .bg(p.canvas)
            .cursor(cursor)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    if s.busy() {
                        return;
                    }
                    s.focus.focus(w);
                    s.notice = None;
                    s.stage_mut().begin(e.position, e.modifiers.shift);
                    cx.notify()
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if !s.busy() && s.stage().dirty() {
                    s.stage_mut().track(e.position);
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, e, _, cx| s.finish_drag(e, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, e, _, cx| s.finish_drag(e, cx)),
            )
            .on_scroll_wheel(cx.listener(|s, e: &ScrollWheelEvent, _, cx| {
                let d = e.delta.pixel_delta(px(18.));
                if e.modifiers.platform {
                    s.edit_stage(
                        Edit::Zoom((f32::from(d.y) * 0.004).clamp(-0.4, 0.4).exp()),
                        cx,
                    )
                } else {
                    s.stage_mut().scroll(d);
                    cx.notify()
                }
            }))
            .child(stage.canvas());
        div()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .min_w_0()
            .child(self.editing_tools(p, cx))
            .child(viewport)
    }
    pub fn art_body(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut body = row().size_full().overflow_hidden();
        if self.page == Page::Pdf && !self.pdf.leaves.is_empty() {
            body = body.child(self.thumbnails(p, cx))
        }
        if self.stage().page.is_some() {
            body = body
                .child(self.workspace(p, cx))
                .child(self.inspector(p, cx));
        } else {
            body = body.child(self.empty_art(p, cx))
        }
        div().size_full().child(
            div()
                .id("document-drop")
                .size_full()
                .on_drop(cx.listener(|s, files: &ExternalPaths, w, cx| {
                    s.accept_paths(files.paths(), w, cx)
                }))
                .child(body),
        )
    }
}
