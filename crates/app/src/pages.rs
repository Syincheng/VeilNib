use crate::{
    Studio,
    frame::{label, primary, tool},
    icons::glyph,
    style::{Palette, row},
};
use gpui::{
    Bounds, Context, Div, FontWeight, canvas, div, fill, point, prelude::*, px, rgb, size,
    uniform_list,
};
use gpui_component::Disableable;
use std::ops::Range;

impl Studio {
    pub fn pdf_status(&self) -> String {
        let Some(src) = self.pdf.source.as_ref() else {
            return "支持文字、扫描与混合 PDF。新副本仅保留页面图像。".into();
        };
        let total = src.count();
        let n = self.pdf.confirmed();
        let Some(leaf) = self.pdf.leaves.get(self.pdf.current) else {
            return "设置已改变，请重新处理此 PDF".into();
        };
        if let Some(err) = leaf.error {
            return format!("第 {} 页未完成  ·  {err}", self.pdf.current + 1);
        }
        let extra = if leaf.annotations > 0 {
            format!("   ·   请核对 {} 处批注或表单", leaf.annotations)
        } else {
            String::new()
        };
        let rotation = if leaf.rotation != 0 {
            format!("   ·   已校正 {}°", leaf.rotation)
        } else {
            String::new()
        };
        let detail = self
            .pdf
            .stage
            .page
            .as_ref()
            .map(|p| {
                let s = p.scan();
                if s.uncertain > 0 {
                    format!("  ·  {} 处低分候选未遮盖", s.uncertain)
                } else {
                    format!("  ·  {} {} ms", s.engine, s.ocr_ms)
                }
            })
            .unwrap_or_default();
        format!(
            "已复核 {n} / {total} 页   ·   {} DPI   ·   {:.0} × {:.0} pt{rotation}{detail}{extra}",
            src.dpi(),
            leaf.size[0],
            leaf.size[1]
        )
    }
    pub fn pdf_tools(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let busy = self.busy();
        let present = self.pdf.source.is_some();
        let open = tool(p, cx, "pdf-open", "folder", "打开 PDF")
            .disabled(busy)
            .tooltip("打开 PDF  ⌘O")
            .on_click(cx.listener(|s, _, w, cx| s.choose_file(w, cx)));
        let retry = tool(p, cx, "pdf-retry", "reset", "重新识别")
            .disabled(busy || !present)
            .on_click(cx.listener(|s, _, w, cx| s.retry_pdf(w, cx)));
        let save = primary(p, cx, "save-pdf", "export", "导出副本")
            .disabled(busy || !self.pdf.ready())
            .on_click(cx.listener(|s, _, w, cx| s.save_pdf(w, cx)));
        row().gap(px(5.)).child(open).when(present, |el| {
            el.child(self.control(retry)).child(self.control(save))
        })
    }

    pub fn empty_pdf(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let present = self.pdf.source.is_some();
        let error = self.pdf.leaves.get(self.pdf.current).and_then(|l| l.error);
        let title = if error.is_some() {
            "本页处理失败"
        } else if present {
            "请重新处理此文档"
        } else {
            "拖入一份 PDF"
        };
        let hint = error.unwrap_or(if present {
            "识别配置有变化，需重新逐页处理"
        } else {
            "扫描件与文字版均可，每一页都需复核。导出后文字不可搜索。"
        });
        let button = primary(
            p,
            cx,
            "open-or-retry",
            if present { "reset" } else { "folder" },
            if present { "重试" } else { "选择 PDF" },
        )
        .disabled(self.busy())
        .on_click(cx.listener(|s, _, w, cx| s.retry_pdf(w, cx)));
        div()
            .h_full()
            .flex_1()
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
                            .child(glyph("pdf", 31., p.accent)),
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
    pub fn thumbnails(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let n = self.pdf.leaves.len();
        let current = self.pdf.current;
        let before = tool(p, cx, "previous", "back", "")
            .tooltip("上一页  [")
            .size(px(24.))
            .px_0()
            .disabled(self.busy() || current == 0)
            .on_click(
                cx.listener(|s, _, w, cx| s.navigate(s.pdf.current.saturating_sub(1), w, cx)),
            );
        let after = tool(p, cx, "following", "next", "")
            .tooltip("下一页  ]")
            .size(px(24.))
            .px_0()
            .disabled(self.busy() || current + 1 >= n)
            .on_click(cx.listener(|s, _, w, cx| s.navigate(s.pdf.current + 1, w, cx)));
        let pages = uniform_list(
            "pdf-page-list",
            n,
            cx.processor(move |s, range: Range<usize>, _, cx| {
                range.map(|i| s.thumbnail(i, p, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.pdf.navigator.clone())
        .size_full();
        div()
            .h_full()
            .w(px(116.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(p.paper)
            .border_r_1()
            .border_color(p.line)
            .child(
                row()
                    .h(px(46.))
                    .justify_between()
                    .px(px(6.))
                    .border_b_1()
                    .border_color(p.line)
                    .child(self.control(before))
                    .child(label(p, format!("{}/{n}", current + 1)).text_size(px(11.5)))
                    .child(self.control(after)),
            )
            .child(div().flex_1().min_h_0().py(px(6.)).child(pages))
    }
    fn thumbnail(&self, i: usize, p: Palette, cx: &mut Context<Self>) -> Div {
        let Some(leaf) = self.pdf.leaves.get(i) else {
            return div().h(px(116.));
        };
        let active = i == self.pdf.current;
        let review = self.pdf.page(i);
        let checked = review.is_some_and(|v| v.confirmed());
        let status = if leaf.error.is_some() {
            "失败"
        } else if checked {
            "已复核"
        } else {
            "待复核"
        };
        let tint = if leaf.error.is_some() {
            rgb(if p.dark { 0xffb595 } else { 0xa34a2c }).into()
        } else if checked {
            p.accent
        } else {
            p.muted
        };
        let mut content = div().size(px(74.)).flex().items_center().justify_center();
        if let (Some(texture), Some(page)) = (&leaf.thumb, review) {
            let (w, h) = page.size();
            let ratio = 74. / w.max(h) as f32;
            let image = texture.clone();
            let marks = page.marks().iter().map(|m| m.rect).collect::<Vec<_>>();
            let paint = canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    let _ = window.paint_image(b, Default::default(), image, 0, false);
                    for r in marks {
                        let origin = point(
                            b.origin.x + px(r.x0 as f32 * ratio),
                            b.origin.y + px(r.y0 as f32 * ratio),
                        );
                        let wh = size(
                            px((r.width() as f32 * ratio).max(1.)),
                            px((r.height() as f32 * ratio).max(1.)),
                        );
                        window.paint_quad(fill(Bounds::new(origin, wh), rgb(0x19232c)));
                    }
                },
            )
            .w(px(w as f32 * ratio))
            .h(px(h as f32 * ratio));
            content = content.child(paint)
        } else {
            content = content.child(glyph("info", 18., tint))
        }
        let tile = div()
            .id(("pdf-page", i))
            .w_full()
            .h(px(108.))
            .pt(px(6.))
            .gap(px(3.))
            .flex()
            .flex_col()
            .items_center()
            .bg(if active { p.soft } else { p.shell })
            .rounded(px(8.))
            .cursor_pointer()
            .when(active, |el| {
                el.border_1().border_color(p.accent.opacity(0.65))
            })
            .when(!active, |el| el.hover(|v| v.bg(p.track)))
            .child(content)
            .child(
                label(p, format!("{}  ·  {status}", i + 1))
                    .text_size(px(11.5))
                    .text_color(tint),
            )
            .on_click(cx.listener(move |s, _, w, cx| s.navigate(i, w, cx)));
        div().h(px(116.)).px(px(9.)).pt(px(4.)).child(tile)
    }
}
