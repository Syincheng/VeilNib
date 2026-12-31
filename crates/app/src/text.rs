//! A change to the editor invalidates all derived values. Review positions are
//! original UTF-8 byte ranges. Only the editor adapter crosses UTF-16 coordinates.
use super::{
    Page, Studio,
    frame::{choice, label, tool},
    history::Summary,
    icons::glyph,
    runtime::{Mode, failure},
    settings::{Format, Outcome, Preferences, home},
    style::{Palette, row},
    text_format::TextFormat,
};
use gpui::{
    AnyElement, AnyWindowHandle, ClickEvent, Context, Div, Entity, EntityInputHandler, FontWeight,
    HighlightStyle, ListAlignment, ListOffset, ListState, Pixels, ScrollStrategy, SharedString,
    StyledText, Task, UniformListScrollHandle, Window, div, list, prelude::*, px, uniform_list,
};
use gpui_component::{
    Disableable,
    input::{Input, InputEvent, InputState, RopeExt},
    resizable::{h_resizable, resizable_panel, v_resizable},
};
use privacy_redaction::{
    Decision, DetectionSource as Source, ReviewSession, SensitiveKind as Kind,
};
use ropey::{LineType, Rope};
use std::{ops::Range, time::Duration};
use unicode_segmentation::UnicodeSegmentation;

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
    auto_timer: Option<Task<()>>,
    auto_ready: Option<bool>,
    pub(super) history_index: Option<usize>,
    selected: Option<usize>,
    details: bool,
    manual_kind: Kind,
    pub(super) file_format: Option<TextFormat>,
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
impl Mark {
    fn range(&self, output: bool) -> &Range<usize> {
        if output {
            &self.output
        } else {
            &self.decision.range
        }
    }
}

struct Block {
    bytes: Range<usize>,
    line: usize,
}

pub struct Review {
    pub session: ReviewSession<'static>,
    original_text: Rope,
    marks: Vec<Mark>,
    left: Vec<Block>,
    right: Vec<Block>,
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
fn blocks(text: &str) -> Vec<Block> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut line = 1;
    for (pos, c) in text.char_indices() {
        if c == '\n' || pos - start >= 1024 {
            let end = pos + if c == '\n' { 1 } else { 0 };
            parts.push(Block {
                bytes: start..end,
                line,
            });
            start = end;
            line += usize::from(c == '\n');
        }
    }
    if !text.is_empty() {
        parts.push(Block {
            bytes: start..text.len(),
            line,
        });
    }
    parts
}

fn block_at(blocks: &[Block], offset: usize) -> usize {
    blocks
        .partition_point(|b| b.bytes.start <= offset)
        .saturating_sub(1)
}
fn hit_position(text: &Rope, range: &Range<usize>) -> (String, String) {
    let position = |byte| {
        let line = text.byte_to_line_idx(byte, LineType::LF);
        let start = text.line_to_byte_idx(line, LineType::LF);
        let column = text.byte_to_char_idx(byte) - text.byte_to_char_idx(start) + 1;
        let newline = matches!(text.get_char(byte), Ok('\r' | '\n'));
        (line + 1, column, newline)
    };
    let last_byte = text.char_to_byte_idx(text.byte_to_char_idx(range.end) - 1);
    let (first_line, first_column, first_newline) = position(range.start);
    let (last_line, last_column, last_newline) = position(last_byte);
    let lines = if first_line == last_line {
        format!("第 {first_line} 行")
    } else {
        format!("第 {first_line}–{last_line} 行")
    };
    let endpoint = |column, newline| {
        if newline {
            "行末换行".to_owned()
        } else {
            format!("第 {column} 字")
        }
    };
    let columns = match (first_line == last_line, first_newline, last_newline) {
        (true, true, true) => "行末换行".to_owned(),
        (true, false, false) if first_column != last_column => {
            format!("第 {first_column}–{last_column} 字")
        }
        (true, false, false) => endpoint(first_column, false),
        _ => format!(
            "{} → {}",
            endpoint(first_column, first_newline),
            endpoint(last_column, last_newline),
        ),
    };
    (lines, columns)
}

fn hit_table_row(cells: [AnyElement; 7]) -> Div {
    let widths = [
        Some(42.),
        Some(100.),
        Some(112.),
        Some(108.),
        None,
        Some(62.),
        Some(65.),
    ];
    row()
        .w_full()
        .px(px(18.))
        .gap(px(12.))
        .children(cells.into_iter().zip(widths).map(|(cell, width)| {
            let container = div().min_w_0().child(cell);
            match width {
                Some(width) => container.w(px(width)).flex_shrink_0(),
                None => container.flex_1(),
            }
        }))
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
    fn blocks(&self, output: bool) -> &[Block] {
        if output { &self.right } else { &self.left }
    }

    fn body(&self, output: bool) -> &str {
        if output {
            self.session.output().unwrap_or("")
        } else {
            self.session.original()
        }
    }

    fn mark_index(&self, output: bool, offset: usize) -> usize {
        self.marks
            .partition_point(|m| m.range(output).end <= offset)
    }

    fn corresponding_offset(&self, output: bool, offset: usize) -> usize {
        let i = self.mark_index(output, offset);
        if let Some(mark) = self.marks.get(i)
            && mark.active
            && mark.range(output).contains(&offset)
        {
            return mark.range(!output).start;
        }
        match i.checked_sub(1).and_then(|i| self.marks.get(i)) {
            Some(mark) => mark.range(!output).end + (offset - mark.range(output).end),
            None => offset,
        }
    }

    fn word_to_mark(
        &self,
        output: bool,
        i: usize,
        offset: usize,
        block: Range<usize>,
    ) -> Option<Range<usize>> {
        let start = i.checked_sub(1).map_or(block.start, |i| {
            self.marks[i].range(output).end.max(block.start)
        });
        let end = self
            .marks
            .get(i)
            .map_or(block.end, |mark| mark.range(output).start.min(block.end));
        self.body(output)
            .get(start..end)?
            .unicode_word_indices()
            .find_map(|(local, word)| {
                let word_start = start + local;
                if (word_start..word_start + word.len()).contains(&offset) {
                    let source = if output {
                        self.corresponding_offset(true, word_start)
                    } else {
                        word_start
                    };
                    return Some(source..source + word.len());
                }
                None
            })
    }

    fn new(session: ReviewSession<'static>, original_text: Rope, style: Format) -> Outcome<Self> {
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
            original_text,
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
    pub fn new(value: impl Into<SharedString>, w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let editor = cx.new(|cx| {
            InputState::new(w, cx)
                .multi_line(true)
                .soft_wrap(true)
                .searchable(true)
                .placeholder("输入文本，或拖入文本、图片、PDF…")
                .default_value(value)
        });
        let window = w.window_handle();
        cx.subscribe(&editor, move |s, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && editor == s.text.editor {
                let running = s.text.running;
                s.text.invalidate();
                if running {
                    s.cancel()
                }
                s.notice = None;
                s.schedule_text(false, window, cx);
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
            auto_timer: None,
            auto_ready: None,
            history_index: None,
            selected: None,
            details: true,
            manual_kind: Kind::Custom,
            file_format: None,
            hits: UniformListScrollHandle::default(),
            original: ListState::new(0, ListAlignment::Top, px(180.)),
            result: ListState::new(0, ListAlignment::Top, px(180.)),
        }
    }
    pub fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.cancel_auto();
        self.review = None;
        self.selected = None;
        self.editing = true;
        self.revealed = false;
    }
    pub(super) fn cancel_auto(&mut self) {
        self.auto_timer = None;
        self.auto_ready = None;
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
        format!("会话仅保留在内存中，文本上限 {}", prefs.text_limit.label())
    }
    fn select(&mut self, i: usize, clicked_result: Option<bool>) {
        let Some(mark) = self.review.as_ref().and_then(|r| r.marks.get(i)) else {
            return;
        };
        let r = self.review.as_ref().unwrap();
        self.selected = Some(i);
        self.manual_kind = mark.decision.kind;
        self.hits.scroll_to_item(i, ScrollStrategy::Center);
        if clicked_result != Some(false) {
            self.original
                .scroll_to_reveal_item(block_at(&r.left, mark.decision.range.start));
        }
        if clicked_result != Some(true) {
            let offset = if self.revealed {
                mark.decision.range.start
            } else {
                mark.output.start
            };
            self.result
                .scroll_to_reveal_item(block_at(r.blocks(!self.revealed), offset));
        }
    }

    fn sync_preview(&self, from_result: bool) {
        let Some(review) = &self.review else { return };
        if self.editing {
            return;
        }
        let (from, to) = if from_result {
            (&self.result, &self.original)
        } else {
            (&self.original, &self.result)
        };
        let from_output = from_result && !self.revealed;
        let Some(block) = review
            .blocks(from_output)
            .get(from.logical_scroll_top().item_ix)
        else {
            return;
        };
        let offset = if self.revealed {
            block.bytes.start
        } else {
            review.corresponding_offset(from_output, block.bytes.start)
        };
        let i = block_at(review.blocks(!from_result && !self.revealed), offset);
        if to.logical_scroll_top().item_ix != i {
            to.scroll_to(ListOffset {
                item_ix: i,
                offset_in_item: px(0.),
            });
        }
    }
}

impl Studio {
    pub(super) fn schedule_text(
        &mut self,
        show_review: bool,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.text.cancel_auto();
        if self.text.editor.read(cx).text().len() == 0 {
            self.text.history_index = None;
            return;
        }
        let revision = self.text.revision;
        let debounce = cx.background_executor().timer(Duration::from_millis(500));
        self.text.auto_timer = Some(cx.spawn(async move |studio, cx| {
            debounce.await;
            let _ = window.update(cx, |_, w, cx| {
                let _ = studio.update(cx, |s, cx| {
                    if s.text.revision == revision {
                        s.text.auto_ready = Some(show_review);
                        s.try_auto_text(w, cx);
                    }
                });
            });
        }));
    }

    pub(super) fn try_auto_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Text
            && !self.busy()
            && !self.import_dialog
            && let Some(show_review) = self.text.auto_ready.take()
        {
            self.recognize(show_review, w, cx);
        }
    }

    pub fn recognize(&mut self, show_review: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if self
            .text
            .editor
            .update(cx, |e, cx| e.marked_text_range(w, cx).is_some())
        {
            self.schedule_text(show_review, w.window_handle(), cx);
            return;
        }
        let input = self.text.editor.read(cx).text().clone();
        if let Err(message) = self.prefs.text_limit.check(input.len()) {
            self.fail(message, cx);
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
                job.check()?;
                let value = input.to_string();
                if value.trim().is_empty() {
                    return Ok(None);
                }
                let report = processor.detect(paths, &value, job)?;
                job.check()?;
                let session = ReviewSession::from_owned(value, report).map_err(failure)?;
                let review = Review::new(session, input, style)?;
                job.check()?;
                Ok(Some(review))
            },
            move |s, result, window, cx| {
                s.text.running = false;
                if s.text.revision != revision {
                    return;
                }
                match result {
                    Ok(Some(r)) if s.text.editor.read(cx).text() == r.session.original() => {
                        let summary = Summary::Text {
                            marks: r.marks.len(),
                        };
                        let index = s.record_history(summary, s.text.history_index, cx);
                        s.text.history_index = Some(index);
                        s.text.accept(r);
                        s.text.editing = !show_review;
                        if show_review && s.page == Page::Text {
                            s.focus.focus(window)
                        }
                    }
                    Ok(Some(_)) => s.text.invalidate(),
                    Ok(None) => {}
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
                                    s.text.select(i, None)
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
    fn click_preview(
        &mut self,
        right: bool,
        block_index: usize,
        local: usize,
        double: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let Some(review) = &self.text.review else {
            return;
        };
        let output = right && !self.text.revealed;
        let Some(block) = review.blocks(output).get(block_index) else {
            return;
        };
        let offset = block.bytes.start + local;
        if !block.bytes.contains(&offset) {
            return;
        }
        let i = review.mark_index(output, offset);
        if review
            .marks
            .get(i)
            .is_some_and(|m| m.range(output).contains(&offset))
        {
            self.text.details = true;
            if double {
                self.change(Change::Toggle(i), w, cx);
            } else {
                self.text.select(i, Some(right));
                cx.notify();
            }
        } else if double
            && let Some(range) = review.word_to_mark(output, i, offset, block.bytes.clone())
        {
            self.text.details = true;
            self.change(Change::Add(range, Kind::Custom), w, cx);
        }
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
    pub fn set_input(&mut self, value: SharedString, w: &mut Window, cx: &mut Context<Self>) {
        if let Err(message) = self.prefs.text_limit.check(value.len()) {
            self.fail(message, cx);
            return;
        }
        let revision = self.text.revision.wrapping_add(1);
        self.text = Desk::new(value, w, cx);
        self.text.revision = revision;
        self.material_name = None;
        self.notice = None;
        if self.page == Page::Text {
            self.text.editor.update(cx, |e, cx| e.focus(w, cx));
        }
        self.schedule_text(true, w.window_handle(), cx);
        cx.notify()
    }
    fn format_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(format) = self.text.file_format else {
            return;
        };
        if self.busy() {
            return;
        }
        let revision = self.text.revision;
        let run = move |s: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            if s.text.revision == revision {
                s.run_text_format(format, w, cx);
            }
        };
        if self.text.review.is_some() {
            self.prompt(
                "格式化当前原文？",
                "如果正文有变化，需要重新脱敏。当前标记和还原映射会清除。",
                "格式化",
                w,
                cx,
                run,
            );
        } else {
            run(self, w, cx);
        }
    }
    fn run_text_format(&mut self, format: TextFormat, w: &mut Window, cx: &mut Context<Self>) {
        let input = self.text.editor.read(cx).text().clone();
        let limit = self.prefs.text_limit;
        if let Err(message) = limit.check(input.len()) {
            self.fail(message, cx);
            return;
        }
        let revision = self.text.revision;
        self.task(
            "正在格式化原文",
            w,
            cx,
            move |_, _, job| {
                job.check()?;
                let formatted = format.format(&input.to_string())?;
                job.check()?;
                if let Some(value) = &formatted {
                    limit.check(value.len())?;
                }
                Ok(formatted)
            },
            move |s, result, w, cx| {
                if s.text.revision != revision {
                    return;
                }
                match result {
                    Ok(Some(value)) => {
                        let focus = s.page == Page::Text;
                        s.text.editor.update(cx, |editor, cx| {
                            let end = editor.text().offset_to_offset_utf16(editor.text().len());
                            editor.replace_text_in_range(Some(0..end), &value, w, cx);
                            if focus {
                                editor.focus(w, cx);
                            }
                        });
                    }
                    Ok(None) => s.say("原文已经格式化", cx),
                    Err(message) => s.fail(message, cx),
                }
            },
        );
    }
    fn use_example(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let run = |s: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            s.set_input(EXAMPLE.into(), w, cx);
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
        let example = tool(p, cx, "example", "note", "载入示例")
            .disabled(busy)
            .on_click(cx.listener(|s, _, w, cx| s.use_example(w, cx)));
        row()
            .gap(px(6.))
            .child(self.control(example))
            .child(
                tool(p, cx, "clear", "clear", "")
                    .disabled(busy || self.import_dialog || self.material_label(cx).is_none())
                    .tooltip("清除当前材料")
                    .on_click(cx.listener(|s, _, w, cx| s.clear_material(w, cx))),
            )
            .when(self.text.file_format.is_some(), |row| {
                row.child(
                    tool(p, cx, "format-text", "text", "格式化")
                        .disabled(busy || empty)
                        .tooltip("格式化原文，可用 ⌘Z 撤销")
                        .on_click(cx.listener(|s, _, w, cx| s.format_input(w, cx))),
                )
            })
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
        let parts = review.blocks(output);
        let Some(part) = parts.get(ix) else {
            return div().into_any_element();
        };
        let visible = review.body(output)[part.bytes.clone()].trim_end_matches(['\r', '\n']);
        let end = part.bytes.start + visible.len();
        let mut paints = Vec::new();
        let start = review.mark_index(output, part.bytes.start);
        for (i, m) in review.marks.iter().enumerate().skip(start) {
            let r = m.range(output);
            if r.start >= end {
                break;
            }
            let start = part.bytes.start;
            let interval = r.start.max(start) - start..r.end.min(end) - start;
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
                interval,
                HighlightStyle {
                    color: Some(fg),
                    background_color: Some(bg),
                    font_weight: Some(FontWeight::MEDIUM),
                    ..Default::default()
                },
            ));
        }
        let text = StyledText::new(visible.to_string()).with_highlights(paints);
        let layout = text.layout().clone();
        let revision = self.text.revision;
        let revealed = self.text.revealed;
        let body = div()
            .id((
                if right {
                    "output-block"
                } else {
                    "source-block"
                },
                ix,
            ))
            .flex_1()
            .min_w_0()
            .px(px(14.))
            .child(text)
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                if s.text.revision == revision
                    && s.text.revealed == revealed
                    && e.standard_click()
                    && let Some(position) = e.mouse_position()
                    && let Ok(local) = layout.index_for_position(position)
                {
                    s.click_preview(right, ix, local, e.click_count() == 2, w, cx);
                }
            }));
        let digits = parts.last().map_or(1, |b| b.line.ilog10() + 1);
        let line = if ix == 0 || parts[ix - 1].line != part.line {
            part.line.to_string()
        } else {
            String::new()
        };
        let gutter = div()
            .flex_shrink_0()
            .w(px(18. + 7. * digits as f32))
            .px(px(7.))
            .text_right()
            .text_size(px(11.))
            .text_color(p.muted)
            .bg(p.shell)
            .child(line);
        let row = div()
            .flex()
            .w_full()
            .min_h(px(if self.prefs.large_text { 31. } else { 27. }));
        if right {
            row.child(gutter).child(body).into_any_element()
        } else {
            row.child(body).child(gutter).into_any_element()
        }
    }

    fn preview_list(&self, right: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let state = if right {
            self.text.result.clone()
        } else {
            self.text.original.clone()
        };
        let studio = cx.weak_entity();
        state.set_scroll_handler(move |_, w, cx| {
            let studio = studio.clone();
            // GPUI still owns the list's mutable scroll state during this callback.
            w.defer(cx, move |_, cx| {
                let _ = studio.update(cx, |s, cx| {
                    s.text.sync_preview(right);
                    cx.notify();
                });
            });
        });
        let list = list(
            state,
            cx.processor(move |s, i, _, cx| s.highlighter(right, i, p, cx)),
        )
        .size_full();
        div()
            .size_full()
            .py(px(14.))
            .text_size(px(if self.prefs.large_text { 17. } else { 15. }))
            .line_height(px(if self.prefs.large_text { 31. } else { 27. }))
            .child(list)
    }

    fn original_panel(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let input = self.text.editor.read(cx).text();
        let chars = input.len_chars();
        let lines = input.len_lines(LineType::LF);
        let heading = if self.material_label(cx).is_some() {
            "原始文本"
        } else {
            "原始内容"
        };
        let edit = tool(
            p,
            cx,
            "edit",
            "edit",
            if self.text.editing {
                "查看复核"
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
            .child(p.heading("note", heading))
            .child(
                row()
                    .gap(px(6.))
                    .when(chars != 0, |v| {
                        v.child(label(p, format!("{lines} 行 · {chars} 字")))
                    })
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
                            "双击可排除、恢复或补标"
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
                            "等待自动识别"
                        }),
                )
                .child(label(
                    p,
                    if self.text.running {
                        "完成后可逐项复核"
                    } else {
                        "输入、粘贴或导入后自动识别"
                    },
                ))
        };
        let ready = self
            .text
            .review
            .as_ref()
            .is_some_and(|r| !r.session.decisions().is_empty())
            && !self.busy();
        let lines = self
            .text
            .review
            .as_ref()
            .and_then(|r| r.blocks(!self.text.revealed).last())
            .map_or(0, |block| block.line);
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
                    .when(lines != 0, |v| v.child(label(p, format!("{lines} 行"))))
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
            summary.push_str(&format!("  ·  已排除 {} 处", total - count - r.pending))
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
                            s.text.select(index, None);
                            cx.notify()
                        }),
                    )),
                )
            })
            .child(div().flex_1())
            .child(label(p, "位置按原文行内字符计"))
            .on_click(cx.listener(|s, _, _, cx| {
                s.text.details = !s.text.details;
                cx.notify()
            }));
        let area = div()
            .flex()
            .flex_col()
            .bg(p.paper)
            .child(header.flex_shrink_0());
        if !self.text.details || total == 0 {
            return area.flex_shrink_0().border_t_1().border_color(p.line);
        }
        let headings = [
            "序号",
            "敏感类型",
            "识别来源",
            "原文行号",
            "行内位置",
            "状态",
            "操作",
        ];
        let columns = hit_table_row(headings.map(|name| label(p, name).into_any_element()))
            .h(px(32.))
            .flex_shrink_0()
            .bg(p.shell)
            .border_b_1()
            .border_color(p.line);
        let rows = uniform_list(
            "matches",
            total,
            cx.processor(move |s, r: Range<usize>, _, cx| {
                r.map(|i| s.hit_row(i, p, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.text.hits.clone())
        .size_full();
        area.size_full()
            .child(columns)
            .child(div().flex_1().min_h_0().child(rows))
    }

    fn hit_row(&self, i: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(review) = self.text.review.as_ref() else {
            return div().h(px(36.)).into_any_element();
        };
        let Some(mark) = review.marks.get(i) else {
            return div().h(px(36.)).into_any_element();
        };
        let d = &mark.decision;
        let active = mark.active;
        let selected = self.text.selected == Some(i);
        let (lines, columns) = hit_position(&review.original_text, &d.range);
        let status = if active {
            "已标记"
        } else if mark.suggested {
            "待复核"
        } else {
            "已排除"
        };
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
        .on_click(cx.listener(move |s, _, w, cx| {
            cx.stop_propagation();
            s.change(Change::Toggle(i), w, cx);
        }));
        hit_table_row([
            label(p, (i + 1).to_string()).into_any_element(),
            p.badge(d.kind).into_any_element(),
            label(p, mark.source.clone()).truncate().into_any_element(),
            label(p, lines).truncate().into_any_element(),
            label(p, columns).truncate().into_any_element(),
            label(p, status)
                .text_color(if active { p.accent } else { p.muted })
                .into_any_element(),
            self.control(toggle).into_any_element(),
        ])
        .id(("hit-line", i))
        .h(px(36.))
        .border_b_1()
        .border_color(p.line)
        .cursor_pointer()
        .when(selected, |v| v.bg(p.soft))
        .when(!selected, |v| v.hover(|v| v.bg(p.shell)))
        .on_click(cx.listener(move |s, _, _, cx| {
            s.text.select(i, None);
            cx.notify()
        }))
        .into_any_element()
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
        let panel = div().size_full().flex().flex_col().bg(p.paper);
        let total = self
            .text
            .review
            .as_ref()
            .map_or(0, |review| review.marks.len());
        let hits = self.hits(p, cx);
        if self.text.details && total != 0 {
            let initial_height = px(75. + 36. * total.min(4) as f32);
            panel.child(
                v_resizable("text-review-split")
                    .with_state(&self.text_details_split)
                    .child(
                        resizable_panel()
                            .size_range(px(160.)..Pixels::MAX)
                            .child(editor),
                    )
                    .child(
                        resizable_panel()
                            .size(initial_height)
                            .size_range(px(112.)..Pixels::MAX)
                            .child(hits),
                    ),
            )
        } else {
            panel
                .child(div().flex_1().min_h_0().child(editor))
                .child(hits)
        }
    }
}
