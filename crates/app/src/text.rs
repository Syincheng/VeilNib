//! A change to the editor invalidates all derived values. Review positions are
//! original UTF-8 byte ranges. Only the editor adapter crosses UTF-16 coordinates.
use super::{
    Studio,
    frame::{choice, label, primary, tool},
    icons::glyph,
    runtime::{Mode, failure},
    settings::{Format, Outcome, Preferences, home},
    style::{Palette, row},
};
use gpui::{
    Context, Div, Entity, EntityInputHandler, FontWeight, HighlightStyle, InteractiveText,
    ListAlignment, ListState, ScrollStrategy, StyledText, UniformListScrollHandle, Window, div,
    list, prelude::*, px, uniform_list,
};
use gpui_component::{
    Disableable,
    input::{Input, InputEvent, InputState, RopeExt},
    resizable::{h_resizable, resizable_panel},
};
use privacy_redaction::{
    Decision, DetectionSource as Source, MAX_BYTES, ReviewSession, SensitiveKind as Kind,
};
use std::ops::Range;

pub(super) const EXAMPLE: &str = concat!(
    "来访预约确认\n\n您好，以下为本次来访登记信息。\n\n",
    "访客姓名：\u{79e6}\u{82e5}\u{68e0}\n所在单位：云岚虚构技术研究院\n",
    "联系电话：139",
    "0000",
    "0001\n电子邮箱：visit",
    "@",
    "paperlab.invalid\n\n",
    "请在抵达时到一楼前台登记。\n如需变更预约，请提前回复本邮件。"
);

pub struct Desk {
    pub editor: Entity<InputState>,
    pub review: Option<Review>,
    pub editing: bool,
    pub revealed: bool,
    pub revision: u64,
    running: bool,
    selected: Option<usize>,
    details: bool,
    manual_kind: Kind,
    hits: UniformListScrollHandle,
    original: ListState,
    result: ListState,
}

struct Mark {
    decision: Decision,
    source: String,
    active: bool,
    suggested: bool,
    output: Range<usize>,
}
pub struct Review {
    pub session: ReviewSession<'static>,
    marks: Vec<Mark>,
    left: Vec<Range<usize>>,
    right: Vec<Range<usize>>,
    style: Format,
    pending: usize,
}
enum Change {
    SetFormat(Format),
    Toggle(usize),
    Add(Range<usize>, Kind),
    Revise(usize, Range<usize>, Kind),
}

// Bound the paragraph layout that GPUI needs to shape for very long inputs.
// Very long physical lines may wrap to a new visual block. No source bytes change.
fn blocks(text: &str) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (pos, c) in text.char_indices() {
        if c == '\n' || pos - start >= 1024 {
            let end = pos + if c == '\n' { 1 } else { 0 };
            parts.push(start..end);
            start = end;
        }
    }
    if start < text.len() {
        parts.push(start..text.len())
    }
    parts
}
fn source_label(source: Source) -> &'static str {
    match source {
        Source::Magpie => "Magpie",
        Source::PrivacyFilter => "Privacy Filter",
        Source::Manual => "手动",
        Source::Model => "模型",
        Source::Rule => "规则",
        Source::Dictionary => "词典",
        Source::Business => "编号规则",
        Source::Regex => "正则",
    }
}
impl Review {
    fn new(session: ReviewSession<'static>, style: Format) -> Outcome<Self> {
        let report = session.report();
        let marks = session
            .decisions()
            .iter()
            .map(|d| {
                let mut names = Vec::new();
                if let Some(region) = d.detected.and_then(|i| report.regions.get(i)) {
                    for &i in &region.contributors {
                        let name = source_label(report.candidates[i].source);
                        if !names.contains(&name) {
                            names.push(name)
                        }
                    }
                }
                Mark {
                    decision: d.clone(),
                    source: names.join(" + "),
                    active: true,
                    suggested: false,
                    output: 0..0,
                }
            })
            .collect();
        let left = blocks(session.original());
        let mut review = Self {
            session,
            marks,
            left,
            right: Vec::new(),
            style,
            pending: 0,
        };
        review.sync_hints()?;
        review.refresh()?;
        Ok(review)
    }
    /// Only suggest uncovered portions. A low-score observation never
    /// changes the output or blocks an explicit selection by the reviewer.
    fn sync_hints(&mut self) -> Outcome<()> {
        self.marks.retain(|m| !m.suggested || m.active);
        let low = &self.session.report().below_threshold;
        let regions = privacy_redaction::fuse(self.session.original(), low).map_err(failure)?;
        let mut extra = Vec::new();
        for region in regions {
            let score = region
                .contributors
                .iter()
                .filter_map(|&i| low[i].confidence)
                .reduce(f32::max);
            let mut add = |range: Range<usize>| {
                if !range.is_empty() {
                    extra.push(Mark {
                        decision: Decision {
                            range,
                            kind: region.kind,
                            detected: None,
                        },
                        source: score.map_or_else(
                            || "模型建议".to_string(),
                            |p| format!("模型建议 · {:.0}%", p * 100.),
                        ),
                        active: false,
                        suggested: true,
                        output: 0..0,
                    });
                }
            };
            let mut cursor = region.start;
            let start = self
                .marks
                .partition_point(|m| m.decision.range.end <= cursor);
            for m in &self.marks[start..] {
                if m.decision.range.start >= region.end {
                    break;
                }
                add(cursor..m.decision.range.start);
                cursor = cursor.max(m.decision.range.end);
            }
            add(cursor..region.end);
        }
        self.marks.extend(extra);
        self.marks.sort_unstable_by_key(|m| m.decision.range.start);
        Ok(())
    }

    fn refresh(&mut self) -> Outcome<()> {
        self.pending = self
            .marks
            .iter()
            .filter(|m| m.suggested && !m.active)
            .count();
        let output = self.session.render(self.style.style()).map_err(failure)?;
        self.right = blocks(output);
        let mut ranges = self.session.output_ranges().map_err(failure)?.iter();
        let mut in_cursor = 0;
        let mut out_cursor = 0;
        for mark in &mut self.marks {
            let r = &mark.decision.range;
            if r.start < in_cursor {
                return Err("人工标记重叠，请重新识别");
            }
            out_cursor += r.start - in_cursor;
            mark.output = if mark.active {
                ranges.next().ok_or("标记与结果不一致")?.clone()
            } else {
                out_cursor..out_cursor + r.len()
            };
            in_cursor = r.end;
            out_cursor = mark.output.end;
        }
        if ranges.next().is_some() {
            return Err("标记与结果不一致");
        }
        Ok(())
    }

    fn edit(&mut self, change: Change) -> Outcome<Option<usize>> {
        let ix = match &change {
            Change::Revise(i, _, _) => Some(*i),
            _ => None,
        };
        let target = match change {
            Change::SetFormat(style) => {
                self.style = style;
                None
            }
            Change::Toggle(i) => {
                let mark = self.marks.get(i).ok_or("标记已失效")?;
                let index = self.marks[..i].iter().filter(|v| v.active).count();
                if mark.active {
                    self.session.exclude(index).map_err(failure)?
                } else {
                    self.session
                        .add(mark.decision.range.clone(), mark.decision.kind)
                        .map_err(failure)?
                }
                self.marks[i].active = !mark.active;
                Some(i)
            }
            Change::Add(range, kind) | Change::Revise(_, range, kind) => {
                if self.marks.iter().enumerate().any(|(i, m)| {
                    Some(i) != ix
                        && (!m.suggested || m.active)
                        && m.decision.range.start < range.end
                        && range.start < m.decision.range.end
                }) {
                    return Err("选区与现有标记重叠，可使用「调整范围」替换选中标记");
                }
                if let Some(i) = ix {
                    if !self.marks.get(i).is_some_and(|m| m.active) {
                        return Err("请先启用要调整的标记");
                    }
                    let index = self.marks[..i].iter().filter(|m| m.active).count();
                    self.session
                        .revise(index, range.clone(), kind)
                        .map_err(failure)?;
                    self.marks.remove(i);
                } else {
                    self.session.add(range.clone(), kind).map_err(failure)?;
                }
                let at = range.start;
                let pos = self.marks.partition_point(|m| m.decision.range.start < at);
                self.marks.insert(
                    pos,
                    Mark {
                        decision: Decision {
                            range,
                            kind,
                            detected: None,
                        },
                        source: "手动".to_owned(),
                        active: true,
                        suggested: false,
                        output: 0..0,
                    },
                );
                self.sync_hints()?;
                Some(self.marks.partition_point(|m| m.decision.range.start < at))
            }
        };
        self.refresh()?;
        Ok(target)
    }
}

impl Desk {
    pub fn new(value: &str, w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let editor = cx.new(|cx| {
            InputState::new(w, cx)
                .multi_line(true)
                .soft_wrap(true)
                .searchable(true)
                .placeholder("在此输入或粘贴需要脱敏的文本…")
                .default_value(value.to_owned())
        });
        cx.subscribe(&editor, |s, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && editor == s.text.editor {
                let running = s.text.running;
                s.text.invalidate();
                if running {
                    s.cancel()
                }
                s.notice = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            editor,
            review: None,
            editing: true,
            revealed: false,
            revision: 0,
            running: false,
            selected: None,
            details: true,
            manual_kind: Kind::Custom,
            hits: UniformListScrollHandle::default(),
            original: ListState::new(0, ListAlignment::Top, px(180.)),
            result: ListState::new(0, ListAlignment::Top, px(180.)),
        }
    }
    pub fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.review = None;
        self.selected = None;
        self.editing = true;
        self.revealed = false;
    }
    fn accept(&mut self, review: Review) {
        self.revision = self.revision.wrapping_add(1);
        self.original.reset(review.left.len());
        self.result.reset(review.right.len());
        self.review = Some(review);
        self.editing = false;
        self.revealed = false;
        self.running = false;
    }
    pub(super) fn current(&self, cx: &gpui::App) -> Option<&Review> {
        let review = self.review.as_ref()?;
        (self.editor.read(cx).text() == review.session.original()).then_some(review)
    }
    pub fn status(&self, prefs: &Preferences, mode: Mode) -> String {
        if self.revealed {
            return "正在显示还原后的原文，复制与导出已暂停".into();
        }
        if mode == Mode::Rules {
            return "仅使用规则，可能遗漏姓名和地址等非结构化信息".into();
        }
        if !prefs.disabled.is_empty() {
            return format!("已关闭 {} 类识别，请复核未遮盖内容", prefs.disabled.len());
        }
        if prefs.format == Format::Partial {
            return "部分掩码会保留可识别字符，请谨慎分享".into();
        }
        if let Some(r) = &self.review {
            let low = r.pending;
            if low != 0 {
                return format!("有 {low} 处低分候选未遮盖，可在明细中定位并补遮");
            }
            if r.session.decisions().is_empty() {
                return "没有选中任何遮盖范围，零命中不代表安全".into();
            }
            return "点击高亮内容可定位明细，请在复制或导出前复核".into();
        }
        "会话仅保留在内存中，单次最多 1 MiB".into()
    }
    fn select(&mut self, i: usize) {
        let Some(mark) = self.review.as_ref().and_then(|r| r.marks.get(i)) else {
            return;
        };
        let r = self.review.as_ref().unwrap();
        self.selected = Some(i);
        self.manual_kind = mark.decision.kind;
        self.hits.scroll_to_item(i, ScrollStrategy::Center);
        self.original.scroll_to_reveal_item(
            r.left
                .partition_point(|v| v.end <= mark.decision.range.start),
        );
        if !self.revealed {
            self.result
                .scroll_to_reveal_item(r.right.partition_point(|v| v.end <= mark.output.start))
        }
    }
}

impl Studio {
    pub fn recognize(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if self.text.editor.read(cx).text().len() > MAX_BYTES {
            self.fail("文本超过 1 MiB，请分段后再试", cx);
            return;
        }
        let value = self.text.editor.read(cx).value();
        if value.trim().is_empty() {
            self.fail("请先输入文本", cx);
            return;
        }
        self.text.invalidate();
        let revision = self.text.revision;
        let style = self.prefs.format;
        self.text.running = true;
        self.task(
            "正在识别文本",
            w,
            cx,
            move |processor, paths, job| {
                let report = processor.detect(paths, &value, job)?;
                job.check()?;
                let session =
                    ReviewSession::from_owned(value.to_string(), report).map_err(failure)?;
                let review = Review::new(session, style)?;
                job.check()?;
                Ok(review)
            },
            move |s, result, window, cx| {
                s.text.running = false;
                if s.text.revision != revision {
                    return;
                }
                match result {
                    Ok(r) if s.text.editor.read(cx).text() == r.session.original() => {
                        s.text.accept(r);
                        if s.page == super::Page::Text {
                            s.focus.focus(window)
                        }
                    }
                    Ok(_) => s.text.invalidate(),
                    Err(m) => s.fail(m, cx),
                }
            },
        )
    }
    fn change(&mut self, change: Change, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if let Change::SetFormat(fmt) = change {
            self.prefs.format = fmt;
            self.persist(cx)
        }
        let Some(mut review) = self.text.review.take() else {
            return;
        };
        let revision = self.text.revision;
        self.text.running = true;
        self.task(
            "正在更新结果",
            w,
            cx,
            move |_, _, job| {
                job.check()?;
                let result = review.edit(change);
                if review.session.output().is_err() {
                    return Err("无法更新标记，请重新识别");
                }
                Ok((review, result))
            },
            move |s, result, w, cx| {
                s.text.running = false;
                if s.text.revision != revision {
                    return;
                }
                match result {
                    Ok((review, selection)) => {
                        s.prefs.format = review.style;
                        s.text.accept(review);
                        match selection {
                            Ok(i) => {
                                if let Some(i) = i.or(s.text.selected) {
                                    s.text.select(i)
                                }
                            }
                            Err(m) => s.fail(m, cx),
                        }
                        if s.page == super::Page::Text {
                            s.focus.focus(w)
                        }
                    }
                    Err(m) => {
                        s.text.invalidate();
                        s.fail(m, cx)
                    }
                }
            },
        );
    }
    fn toggle_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.text.review.is_none() {
            return;
        }
        self.text.editing = !self.text.editing;
        if self.text.editing {
            let mark = self
                .text
                .selected
                .and_then(|i| self.text.review.as_ref()?.marks.get(i));
            self.text.editor.update(cx, |e, cx| {
                if let Some(mark) = mark {
                    let pos = e.text().offset_to_position(mark.decision.range.start);
                    e.set_cursor_position(pos, w, cx)
                } else {
                    e.focus(w, cx)
                }
            })
        } else {
            self.focus.focus(w)
        }
        cx.notify()
    }
    fn adjust(&mut self, revise: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.text.current(cx).is_none() || !self.text.editing {
            return;
        }
        let range = self.text.editor.update(cx, |e, cx| {
            let r = e.selected_text_range(false, w, cx)?.range;
            Some(e.text().offset_utf16_to_offset(r.start)..e.text().offset_utf16_to_offset(r.end))
        });
        let Some(range) = range.filter(|r| !r.is_empty()) else {
            self.fail("请先在原始文本中选取需要遮盖的内容", cx);
            return;
        };
        let kind = self.text.manual_kind;
        let change = if revise {
            let Some(i) = self.text.selected else {
                self.fail("请先在明细中选择一项", cx);
                return;
            };
            Change::Revise(i, range, kind)
        } else {
            Change::Add(range, kind)
        };
        self.change(change, w, cx)
    }
    pub fn copy_result(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.text.revealed {
            return;
        }
        let Some(review) = self.text.current(cx) else {
            self.fail("内容已变化，请先重新识别", cx);
            return;
        };
        if review.session.decisions().is_empty() {
            self.fail("尚无遮盖范围，请先添加标记", cx);
            return;
        }
        if review.session.output().is_ok_and(|v| self.board.copy(v)) {
            self.say("已复制脱敏结果到剪贴板", cx)
        } else {
            self.fail("复制失败，请稍后重试", cx)
        }
    }
    fn restore(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(review) = self.text.current(cx) else {
            return;
        };
        if self.text.revealed {
            self.text.result.reset(review.right.len());
            self.text.revealed = false;
            self.notice = None;
        } else {
            if review
                .session
                .output()
                .and_then(|out| review.session.restore(out))
                .is_err()
            {
                self.fail("仅能还原当前会话的完整占位符结果", cx);
                return;
            }
            self.text.result.reset(review.left.len());
            self.text.revealed = true;
            self.notice = None;
        }
        cx.notify()
    }
    pub fn save_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.text.revealed {
            return;
        }
        if !self
            .text
            .current(cx)
            .is_some_and(|r| !r.session.decisions().is_empty())
        {
            self.fail("请先识别并复核遮盖范围", cx);
            return;
        }
        let revision = self.text.revision;
        let rx = cx.prompt_for_new_path(&home().join("Downloads"), Some("脱敏副本.txt"));
        cx.spawn_in(w, async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let _ = this.update_in(cx, |s, w, cx| {
                    if revision == s.text.revision {
                        s.export_text_to(path, w, cx)
                    } else {
                        s.fail("内容已变化，已取消导出", cx)
                    }
                });
            }
        })
        .detach()
    }
    pub fn export_text_to(
        &mut self,
        path: std::path::PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy()
            || self.text.revealed
            || !self
                .text
                .current(cx)
                .is_some_and(|r| !r.session.decisions().is_empty())
        {
            return;
        }
        let Some(review) = self.text.review.take() else {
            return;
        };
        let revision = self.text.revision;
        self.task(
            "正在写入新文件",
            w,
            cx,
            move |_, _, job| {
                let result = job
                    .check()
                    .and_then(|()| review.session.export_new(&path).map_err(failure));
                Ok((review, result))
            },
            move |s, res, _, cx| {
                if let Ok((review, result)) = res {
                    if s.text.revision == revision {
                        s.text.review = Some(review)
                    }
                    match result {
                        Ok(()) => s.say("已导出 UTF-8 文本副本", cx),
                        Err(m) => s.fail(m, cx),
                    }
                }
            },
        )
    }
    pub fn set_input(&mut self, value: &str, w: &mut Window, cx: &mut Context<Self>) {
        if value.len() > MAX_BYTES {
            self.fail("输入超过 1 MiB，请分段处理", cx);
            return;
        }
        let revision = self.text.revision.wrapping_add(1);
        self.text = Desk::new(value, w, cx);
        self.text.revision = revision;
        self.notice = None;
        self.text.editor.update(cx, |e, cx| e.focus(w, cx));
        cx.notify()
    }
    fn use_example(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let run = |s: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            s.set_input(EXAMPLE, w, cx);
            s.recognize(w, cx)
        };
        if self.text.editor.read(cx).text().len() == 0 {
            run(self, w, cx)
        } else {
            self.prompt(
                "载入虚构示例？",
                "这将清除当前文本及其还原映射。",
                "载入示例",
                w,
                cx,
                run,
            )
        }
    }
}

impl Studio {
    pub fn text_tools(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let busy = self.busy();
        let empty = self.text.editor.read(cx).text().len() == 0;
        let ready = self.text.review.is_some();
        let example = tool(p, cx, "example", "note", "载入示例")
            .disabled(busy)
            .on_click(cx.listener(|s, _, w, cx| s.use_example(w, cx)));
        let run = primary(
            p,
            cx,
            "run",
            "scan",
            if ready {
                "重新识别"
            } else {
                "开始脱敏"
            },
        )
        .disabled(empty || busy)
        .tooltip("识别并生成脱敏结果  ⌘↩")
        .on_click(cx.listener(|s, _, w, cx| s.recognize(w, cx)));
        row()
            .gap(px(6.))
            .child(self.control(example))
            .child(
                tool(p, cx, "clear", "clear", "")
                    .disabled(busy || empty)
                    .tooltip("清空文本和还原映射")
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.prompt(
                            "清空文本？",
                            "原文、结果和本次还原映射都会被清除。",
                            "清空",
                            w,
                            cx,
                            |s, w, cx| s.set_input("", w, cx),
                        )
                    })),
            )
            .child(div().h(px(18.)).w(px(1.)).bg(p.line).mx(px(6.)))
            .child(self.control(run))
    }

    fn highlighter(
        &self,
        right: bool,
        ix: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(review) = &self.text.review else {
            return div().into_any_element();
        };
        let output = right && !self.text.revealed;
        let parts = if output { &review.right } else { &review.left };
        let Some(part) = parts.get(ix) else {
            return div().into_any_element();
        };
        let text = if output {
            review.session.output().unwrap_or("")
        } else {
            review.session.original()
        };
        let visible = text[part.clone()].trim_end_matches(['\r', '\n']);
        let end = part.start + visible.len();
        let mut spans = Vec::new();
        let mut paints = Vec::new();
        let mut rows = Vec::new();
        let region = |m: &Mark| {
            if output {
                m.output.clone()
            } else {
                m.decision.range.clone()
            }
        };
        let start = review
            .marks
            .partition_point(|m| region(m).end <= part.start);
        for (i, m) in review.marks.iter().enumerate().skip(start) {
            let r = region(m);
            if r.start >= end {
                break;
            }
            let interval = r.start.max(part.start) - part.start..r.end.min(end) - part.start;
            if interval.is_empty() {
                continue;
            }
            let selected = self.text.selected == Some(i);
            let (fg, bg) = if selected {
                (gpui::white(), p.action)
            } else if m.suggested && !m.active {
                if p.dark {
                    (gpui::rgb(0xf1ce91).into(), gpui::rgb(0x493c28).into())
                } else {
                    (gpui::rgb(0x835411).into(), gpui::rgb(0xfaf0d9).into())
                }
            } else if !m.active {
                (p.muted, p.track)
            } else if output {
                (p.accent, p.soft)
            } else if p.dark {
                (gpui::rgb(0xc3dbff).into(), gpui::rgb(0x30435e).into())
            } else {
                (gpui::rgb(0x315785).into(), gpui::rgb(0xe6effc).into())
            };
            paints.push((
                interval.clone(),
                HighlightStyle {
                    color: Some(fg),
                    background_color: Some(bg),
                    font_weight: Some(FontWeight::MEDIUM),
                    ..Default::default()
                },
            ));
            rows.push(i);
            spans.push(interval);
        }
        let text = StyledText::new(visible.to_string()).with_highlights(paints);
        let node = InteractiveText::new(
            (
                if right {
                    "output-block"
                } else {
                    "source-block"
                },
                ix,
            ),
            text,
        )
        .on_click(
            spans,
            cx.processor(move |s, index: usize, _, cx| {
                if let Some(&i) = rows.get(index) {
                    s.text.details = true;
                    s.text.select(i);
                    cx.notify()
                }
            }),
        );
        div()
            .w_full()
            .min_h(px(if self.prefs.large_text { 31. } else { 27. }))
            .child(node)
            .into_any_element()
    }

    fn preview_list(&self, right: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let state = if right {
            self.text.result.clone()
        } else {
            self.text.original.clone()
        };
        let list = list(
            state,
            cx.processor(move |s, i, _, cx| s.highlighter(right, i, p, cx)),
        )
        .size_full();
        div()
            .size_full()
            .px(px(20.))
            .py(px(14.))
            .text_size(px(if self.prefs.large_text { 17. } else { 15. }))
            .line_height(px(if self.prefs.large_text { 31. } else { 27. }))
            .child(list)
    }

    fn original_panel(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let chars = self.text.editor.read(cx).text().len_chars();
        let paste = tool(p, cx, "paste", "paste", "粘贴")
            .disabled(self.busy())
            .on_click(cx.listener(|s, _, w, cx| {
                if let Some(value) = s.board.read() {
                    s.set_input(&value, w, cx)
                } else {
                    s.fail("剪贴板中没有文本", cx)
                }
            }));
        let edit = tool(
            p,
            cx,
            "edit",
            "edit",
            if self.text.editing {
                "返回复核"
            } else {
                "编辑原文"
            },
        )
        .disabled(self.busy())
        .on_click(cx.listener(|s, _, w, cx| s.toggle_edit(w, cx)));
        let head = p
            .bar()
            .px(px(18.))
            .h(px(48.))
            .child(p.heading("note", "原始文本"))
            .child(
                row()
                    .gap(px(6.))
                    .when(chars != 0, |v| v.child(label(p, format!("{chars} 字"))))
                    .when(chars == 0, |v| v.child(self.control(paste)))
                    .when(self.text.review.is_some(), |v| v.child(self.control(edit))),
            );
        let content = if self.text.editing {
            div().size_full().child(
                Input::new(&self.text.editor)
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false)
                    .text_size(px(if self.prefs.large_text { 17. } else { 15. }))
                    .line_height(px(if self.prefs.large_text { 31. } else { 27. }))
                    .text_color(p.ink)
                    .px(px(20.))
                    .py(px(14.))
                    .h_full(),
            )
        } else {
            self.preview_list(false, p, cx)
        };
        let mut panel = div()
            .size_full()
            .bg(p.paper)
            .flex()
            .flex_col()
            .child(head)
            .child(div().flex_1().min_h_0().child(content));
        if !self.text.editing && self.text.review.is_some() {
            panel = panel.child(
                row()
                    .px(px(18.))
                    .h(px(41.))
                    .border_t_1()
                    .border_color(p.line)
                    .child(label(
                        p,
                        if self.text.review.as_ref().is_some_and(|r| r.pending > 0) {
                            "蓝色已标记，黄色待复核"
                        } else {
                            "点击高亮定位，编辑原文可手动标记"
                        },
                    )),
            );
        }
        if self.text.editing && self.text.review.is_some() {
            let kind = crate::settings::name(self.text.manual_kind);
            let rotate = tool(p, cx, "mark-type", "down", kind)
                .tooltip("切换标记类别")
                .on_click(cx.listener(|s, _, _, cx| {
                    let kinds = crate::settings::TYPES;
                    let next = (kinds
                        .iter()
                        .position(|k| k.0 == s.text.manual_kind)
                        .unwrap_or(0)
                        + 1)
                        % kinds.len();
                    s.text.manual_kind = kinds[next].0;
                    cx.notify()
                }));
            panel = panel.child(
                row()
                    .h(px(41.))
                    .px(px(12.))
                    .border_t_1()
                    .border_color(p.line)
                    .child(rotate)
                    .child(div().flex_1())
                    .child(
                        self.control(
                            tool(p, cx, "mark-add", "add", "标记选区")
                                .on_click(cx.listener(|s, _, w, cx| s.adjust(false, w, cx))),
                        ),
                    )
                    .child(
                        tool(p, cx, "revise", "scan", "调整范围")
                            .disabled(self.text.selected.is_none())
                            .on_click(cx.listener(|s, _, w, cx| s.adjust(true, w, cx))),
                    ),
            );
        }
        panel
    }
    fn result_panel(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let style = self.prefs.format;
        let mut switch = p.track();
        for (id, name, fmt) in [
            ("mask", "全掩码", Format::Mask),
            ("tokens", "占位符", Format::Placeholders),
            ("partial", "部分", Format::Partial),
        ] {
            let btn = choice(p, cx, id, name, style == fmt)
                .disabled(self.busy())
                .on_click(cx.listener(move |s, _, w, cx| {
                    if s.prefs.format != fmt {
                        s.change(Change::SetFormat(fmt), w, cx)
                    }
                }));
            switch = switch.child(self.control(btn))
        }
        let heading = if self.text.revealed {
            "已还原原文"
        } else {
            "脱敏结果"
        };
        let head = p
            .bar()
            .px(px(17.))
            .h(px(48.))
            .child(p.heading("shield", heading))
            .child(switch);
        let body = if self.text.review.is_some() {
            self.preview_list(true, p, cx)
        } else {
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(13.))
                .items_center()
                .justify_center()
                .child(
                    row()
                        .size(px(54.))
                        .rounded(px(17.))
                        .justify_center()
                        .bg(p.soft)
                        .child(glyph("shield", 29., p.accent)),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .child(if self.text.running {
                            "正在本机处理…"
                        } else {
                            "等待识别"
                        }),
                )
                .child(label(
                    p,
                    if self.text.running {
                        "完成后可逐项复核"
                    } else {
                        "脱敏后的文本将在这里显示"
                    },
                ))
        };
        let ready = self
            .text
            .review
            .as_ref()
            .is_some_and(|r| !r.session.decisions().is_empty())
            && !self.busy();
        let restore = tool(
            p,
            cx,
            "restore",
            "reset",
            if self.text.revealed {
                "返回结果"
            } else {
                "还原"
            },
        )
        .disabled(!ready || style != Format::Placeholders)
        .tooltip("仅还原此会话的占位符结果")
        .on_click(cx.listener(|s, _, _, cx| s.restore(cx)));
        let copy = tool(p, cx, "copy", "copy", "复制")
            .disabled(!ready || self.text.revealed)
            .tooltip("复制脱敏结果  ⇧⌘C")
            .on_click(cx.listener(|s, _, _, cx| s.copy_result(cx)));
        let export = tool(p, cx, "export", "export", "导出")
            .disabled(!ready || self.text.revealed)
            .on_click(cx.listener(|s, _, w, cx| s.save_text(w, cx)));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.paper)
            .child(head)
            .child(div().flex_1().min_h_0().child(body))
            .child(
                row()
                    .px(px(12.))
                    .h(px(41.))
                    .border_t_1()
                    .border_color(p.line)
                    .child(self.control(restore))
                    .child(div().flex_1())
                    .child(self.control(copy))
                    .child(export),
            )
    }
    fn hits(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let Some(r) = &self.text.review else {
            return div();
        };
        let total = r.marks.len();
        let count = r.session.decisions().len();
        let mut summary = format!("已标记 {count} 处");
        if r.pending > 0 {
            summary.push_str(&format!("  ·  待复核 {} 处", r.pending))
        }
        if total > count + r.pending {
            summary.push_str(&format!("  ·  排除 {} 处", total - count - r.pending))
        }
        let anchor = self
            .text
            .selected
            .map_or(0, |i| i.saturating_add(1).min(total));
        let next = (anchor..total)
            .chain(0..anchor)
            .find(|&i| r.marks[i].suggested && !r.marks[i].active);
        let header = row()
            .id("hit-toggle")
            .cursor_pointer()
            .h(px(43.))
            .px(px(18.))
            .gap(px(9.))
            .child(glyph(
                if self.text.details { "down" } else { "next" },
                14.,
                p.muted,
            ))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("命中明细"))
            .child(label(p, summary))
            .when_some(next, |row, index| {
                row.child(
                    self.control(tool(p, cx, "next-hint", "next", "定位待复核").on_click(
                        cx.listener(move |s, _, _, cx| {
                            cx.stop_propagation();
                            s.text.details = true;
                            s.text.editing = false;
                            s.text.select(index);
                            cx.notify()
                        }),
                    )),
                )
            })
            .child(div().flex_1())
            .child(label(p, "位置按原文 UTF-8 字节计"))
            .on_click(cx.listener(|s, _, _, cx| {
                s.text.details = !s.text.details;
                cx.notify()
            }));
        let mut area = div()
            .flex_shrink_0()
            .bg(p.paper)
            .border_t_1()
            .border_color(p.line)
            .child(header);
        if self.text.details && total > 0 {
            let rows = uniform_list(
                "matches",
                total,
                cx.processor(move |s, r: Range<usize>, _, cx| {
                    r.map(|i| s.hit_row(i, p, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(self.text.hits.clone())
            .w_full()
            .h(px((total.min(4) * 36) as f32));
            area = area.child(rows).pb(px(8.));
        }
        area
    }

    fn hit_row(&self, i: usize, p: Palette, cx: &mut Context<Self>) -> Div {
        let Some(mark) = self.text.review.as_ref().and_then(|r| r.marks.get(i)) else {
            return div().h(px(36.));
        };
        let d = &mark.decision;
        let active = mark.active;
        let selected = self.text.selected == Some(i);
        let line = row()
            .id(("hit-line", i))
            .h(px(36.))
            .pl(px(19.))
            .gap(px(16.))
            .flex_1()
            .cursor_pointer()
            .child(label(p, format!("{:02}", i + 1)).w(px(23.)))
            .child(div().w(px(112.)).child(p.badge(d.kind)))
            .child(label(p, mark.source.clone()).w(px(149.)).truncate())
            .child(label(p, format!("{} – {}", d.range.start, d.range.end)).flex_1())
            .child(
                label(
                    p,
                    if active {
                        "已标记"
                    } else if mark.suggested {
                        "待复核"
                    } else {
                        "已排除"
                    },
                )
                .w(px(63.))
                .text_color(if active { p.accent } else { p.muted }),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.text.select(i);
                cx.notify()
            }));
        let toggle = tool(
            p,
            cx,
            ("exclude-hit", i),
            if active { "cross" } else { "add" },
            if active {
                "排除"
            } else if mark.suggested {
                "补遮"
            } else {
                "恢复"
            },
        )
        .disabled(self.busy())
        .on_click(cx.listener(move |s, _, w, cx| s.change(Change::Toggle(i), w, cx)));
        row()
            .h(px(36.))
            .w_full()
            .pr(px(12.))
            .when(selected, |v| v.bg(p.soft))
            .when(!selected, |v| v.hover(|v| v.bg(p.shell)))
            .child(line)
            .child(self.control(toggle))
    }
    pub fn text_body(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let editor = h_resizable("text-split")
            .child(
                resizable_panel()
                    .size_range(px(286.)..px(2400.))
                    .child(self.original_panel(p, cx)),
            )
            .child(
                resizable_panel()
                    .size_range(px(338.)..px(2400.))
                    .child(self.result_panel(p, cx)),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.paper)
            .child(div().flex_1().min_h_0().child(editor))
            .child(self.hits(p, cx))
    }
}
