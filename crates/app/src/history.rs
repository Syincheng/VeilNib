use crate::{
    Studio,
    frame::{label, tool},
    settings::{Outcome, private_dir, write_private},
    style::{Palette, row},
};
use chrono::{Local, TimeZone};
use gpui::{Context, Div, FontWeight, Window, div, prelude::*, px, uniform_list};
use gpui_component::Disableable;
use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::Path};

const FILE_NAME: &str = "redactionHistory.json";
const WRITE_ERROR: &str = "脱敏历史保存失败，请检查文件权限";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Summary {
    Text { marks: usize },
    Image { marks: usize },
    Pdf { pages: usize, failed: usize },
}

impl Summary {
    fn display(self) -> (&'static str, String) {
        match self {
            Self::Text { marks } => ("文本", format!("{marks} 处识别候选")),
            Self::Image { marks } => ("图片", format!("{marks} 处识别区域")),
            Self::Pdf { pages, failed: 0 } => ("PDF", format!("{pages} 页已识别")),
            Self::Pdf { pages, failed } => (
                "PDF",
                format!(
                    "{} / {pages} 页已识别，{failed} 页失败",
                    pages.saturating_sub(failed)
                ),
            ),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    time: i64,
    summary: Summary,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct History(Vec<Entry>);

impl History {
    pub fn load(dir: &Path) -> Outcome<Self> {
        const ERROR: &str = "无法读取脱敏历史，请检查历史文件";
        private_dir(dir)?;
        let path = dir.join(FILE_NAME);
        let info = match fs::symlink_metadata(&path) {
            Ok(info) => info,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(ERROR),
        };
        if !info.is_file() {
            return Err(ERROR);
        }
        serde_json::from_slice(&fs::read(path).map_err(|_| ERROR)?).map_err(|_| ERROR)
    }

    fn save(&self, dir: &Path) -> Outcome<()> {
        let body = serde_json::to_vec(self).map_err(|_| WRITE_ERROR)?;
        write_private(dir, FILE_NAME, &body, WRITE_ERROR)
    }

    fn record(&mut self, summary: Summary, index: Option<usize>) -> (usize, bool) {
        if let Some(index) = index
            && let Some(entry) = self.0.get_mut(index)
        {
            let changed = entry.summary != summary;
            entry.summary = summary;
            return (index, changed);
        }
        let index = self.0.len();
        self.0.push(Entry {
            time: Local::now().timestamp(),
            summary,
        });
        (index, true)
    }
}

impl Studio {
    pub(super) fn record_history(
        &mut self,
        summary: Summary,
        index: Option<usize>,
        cx: &mut Context<Self>,
    ) -> usize {
        let (index, changed) = self.history.record(summary, index);
        if changed && let Err(message) = self.history.save(&self.paths.data) {
            self.fail(message, cx);
        }
        index
    }

    pub(super) fn history_tools(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        row().child(
            tool(p, cx, "clear-history", "clear", "清空历史…")
                .disabled(self.history.0.is_empty() || self.busy())
                .on_click(cx.listener(|s, _, w, cx| s.clear_history(w, cx))),
        )
    }

    fn clear_history(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.prompt(
            "清空脱敏历史？",
            "将删除这台设备上的脱敏记录，导出的文件仍可在原目录查看。",
            "清空历史",
            w,
            cx,
            |s, _, cx| {
                let history = History::default();
                match history.save(&s.paths.data) {
                    Ok(()) => {
                        s.history = history;
                        s.text.history_index = None;
                        s.say("脱敏历史已清空", cx);
                    }
                    Err(message) => s.fail(message, cx),
                }
            },
        );
    }

    pub(super) fn history_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let count = self.history.0.len();
        let view = div()
            .size_full()
            .bg(p.paper)
            .flex()
            .flex_col()
            .px(px(24.))
            .py(px(15.));
        if count == 0 {
            return view
                .items_center()
                .justify_center()
                .child(label(p, "完成识别后，记录会显示在这里"));
        }
        let rows = uniform_list(
            "history-rows",
            count,
            cx.processor(move |s, indices: std::ops::Range<usize>, _, _| {
                let entries = &s.history.0;
                indices
                    .filter_map(|index| entries.iter().rev().nth(index))
                    .map(|entry| {
                        let (kind, detail) = entry.summary.display();
                        let time = Local.timestamp_opt(entry.time, 0).single().map_or_else(
                            || "—".into(),
                            |time| time.format("%Y-%m-%d %H:%M").to_string(),
                        );
                        row()
                            .h(px(42.))
                            .px(px(12.))
                            .border_b_1()
                            .border_color(p.line)
                            .child(div().w(px(90.)).font_weight(FontWeight::MEDIUM).child(kind))
                            .child(label(p, detail).flex_1())
                            .child(label(p, time).w(px(142.)))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full();
        view.child(
            row()
                .h(px(34.))
                .px(px(12.))
                .bg(p.shell)
                .child(label(p, "类型").w(px(90.)))
                .child(label(p, "识别结果").flex_1())
                .child(label(p, "首次识别时间").w(px(142.))),
        )
        .child(div().flex_1().min_h_0().child(rows))
    }
}
