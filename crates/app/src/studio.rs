//! VeilNib desktop application.
mod artwork;
mod book;
mod clipboard;
mod frame;
mod history;
mod icons;
mod magpie;
mod models;
mod options;
mod pages;
mod pictures;
mod runtime;
mod settings;
mod stage;
mod style;
mod text;
mod text_file;
mod text_format;
mod workbench;

use gpui::{
    App, Application, Bounds, Context, Entity, FocusHandle, KeyBinding, Menu, MenuItem,
    PromptLevel, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, point, prelude::*,
    px, size,
};
use gpui_component::{
    Root,
    input::{self, InputState},
    resizable::ResizableState,
};
use models::Locations;
use runtime::{Job, Processor};
use settings::{Message, Preferences};
use std::sync::Arc;

const TITLE: &str = include_str!("../productName.txt").trim_ascii();
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum Page {
    Text,
    Image,
    Pdf,
    History,
    Models,
    Rules,
    Preferences,
}
impl Page {
    fn info(self) -> (&'static str, &'static str) {
        match self {
            Self::Pdf => ("PDF 脱敏", "pdf"),
            Self::Image => ("图片脱敏", "image"),
            Self::Text => ("文本脱敏", "text"),
            Self::History => ("脱敏历史", "list"),
            Self::Models => ("模型管理", "cpu"),
            Self::Rules => ("脱敏规则", "tune"),
            Self::Preferences => ("设置", "gear"),
        }
    }
    fn material_name(self) -> Option<&'static str> {
        match self {
            Self::Text => Some("文本"),
            Self::Image => Some("图片"),
            Self::Pdf => Some("PDF"),
            _ => None,
        }
    }
    fn is_workbench(self) -> bool {
        self.material_name().is_some()
    }
}

actions!(
    studio,
    [
        Quit,
        Run,
        Settings,
        Export,
        CopyResult,
        ClearSession,
        CancelTask,
        ToggleSidebar,
        WorkbenchPage,
        OpenFile,
        ConfirmPage
    ]
);

struct Studio {
    page: Page,
    material: Page,
    material_name: Option<String>,
    import_dialog: bool,
    focus: FocusHandle,
    prefs: Preferences,
    paths: Locations,
    processor: Processor,
    job: Option<Arc<Job>>,
    notice: Option<(String, bool)>,
    board: clipboard::Board,
    text: text::Desk,
    text_details_split: Entity<ResizableState>,
    history: history::History,
    image: pictures::Picture,
    pdf: book::Book,
    words: Entity<InputState>,
    patterns: Entity<InputState>,
    test: Entity<InputState>,
    trial: Option<String>,
}

impl Studio {
    fn new(
        paths: Locations,
        prefs: Preferences,
        warning: Option<Message>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let processor = Processor {
            cpu_only: prefs.cpu_only,
            disabled: prefs.disabled.iter().copied().collect(),
            ..Default::default()
        };
        let text = text::Desk::new("", window, cx);
        let (history, warning) = match history::History::load(&paths.data) {
            Ok(history) => (history, warning),
            Err(error) => (history::History::default(), warning.or(Some(error))),
        };
        let words = options::editor("机构：青山示例团队", window, cx);
        let patterns = options::editor("业务编号：ABC-[0-9]{6}", window, cx);
        let test = options::editor("输入一段文字，在本机验证上述规则…", window, cx);
        for editor in [&words, &patterns, &test] {
            cx.subscribe(editor, |s, _, event: &input::InputEvent, cx| {
                if matches!(event, input::InputEvent::Change) {
                    s.trial = None;
                    cx.notify()
                }
            })
            .detach()
        }
        cx.observe_window_appearance(window, |s, w, cx| s.prefs.apply(Some(w), cx))
            .detach();
        cx.on_next_frame(window, |s, w, cx| {
            s.text.editor.update(cx, |e, cx| e.focus(w, cx));
        });
        Self {
            page: Page::Text,
            material: Page::Text,
            material_name: None,
            import_dialog: false,
            focus: cx.focus_handle(),
            prefs,
            paths,
            processor,
            job: None,
            notice: warning.map(|v| (v.into(), true)),
            board: clipboard::Board::new(),
            text,
            text_details_split: cx.new(|_| ResizableState::default()),
            history,
            words,
            patterns,
            test,
            trial: None,
            image: Default::default(),
            pdf: Default::default(),
        }
    }

    fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.image.stage.hide();
        self.pdf.stage.hide();
        self.page = page;
        self.notice = None;
        self.text.revealed = false;
        self.focus.focus(window);
        if page == Page::Text && self.text.editing {
            self.text.editor.update(cx, |e, cx| e.focus(window, cx));
        }
        self.try_auto_text(window, cx);
        cx.notify()
    }
    fn fail(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some((msg.into(), true));
        cx.notify()
    }
    fn say(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some((msg.into(), false));
        cx.notify()
    }
    fn persist(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.prefs.save(&self.paths.data) {
            self.fail(e, cx)
        }
        cx.notify()
    }
    fn reset_results(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(engine) = self.processor.engine.take() {
            cx.background_spawn(async move { drop(engine) }).detach();
        }
        self.processor.magpie = None;
        self.text.invalidate();
        self.schedule_text(false, w.window_handle(), cx);
        self.image.stage.release(w);
        self.pdf.invalidate(w);
        self.trial = None;
        cx.notify()
    }
    fn prompt(
        &mut self,
        title: Message,
        detail: Message,
        action: Message,
        window: &mut Window,
        cx: &mut Context<Self>,
        yes: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let rx = window.prompt(
            PromptLevel::Warning,
            title,
            Some(detail),
            &[action, "取消"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(0) = rx.await {
                let _ = this.update_in(cx, |s, w, cx| {
                    if !s.busy() {
                        yes(s, w, cx)
                    }
                });
            }
        })
        .detach();
    }
    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.prompt(
            "清除本次会话？",
            "将移除窗口内的原文、识别结果、还原映射和临时规则。已导出文件和系统剪贴板不受影响。",
            "清除会话",
            window,
            cx,
            |s, w, cx| {
                s.clear_memory(w, cx);
                s.go(s.page, w, cx);
                s.say("会话已清除", cx)
            },
        )
    }

    fn clear_memory(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.image.clear(w);
        self.pdf.clear(w);
        self.material = Page::Text;
        if self.page.is_workbench() {
            self.page = Page::Text;
        }
        self.set_input("".into(), w, cx);
        let fresh = Processor {
            environment: std::mem::take(&mut self.processor.environment),
            cpu_only: self.prefs.cpu_only,
            disabled: self.prefs.disabled.iter().copied().collect(),
            ..Default::default()
        };
        let old = std::mem::replace(&mut self.processor, fresh);
        cx.background_spawn(async move { drop(old) }).detach();
        self.trial = None;
        self.words = options::editor("每行一个词条", w, cx);
        self.patterns = options::editor("每行一条表达式", w, cx);
        self.test = options::editor("输入一段文字进行验证…", w, cx);
        for editor in [&self.words, &self.patterns, &self.test] {
            cx.subscribe(editor, |s, _, event: &input::InputEvent, cx| {
                if matches!(event, input::InputEvent::Change) {
                    s.trial = None;
                    cx.notify()
                }
            })
            .detach()
        }
    }
    fn perform(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        match self.page {
            Page::Pdf => self.retry_pdf(window, cx),
            Page::Image => self.retry_image(window, cx),
            Page::Text => self.recognize(true, window, cx),
            Page::Rules => self.rules_action(true, window, cx),
            Page::Models => self.reload(window, cx),
            Page::History | Page::Preferences => (),
        }
    }
    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        match self.page {
            Page::Text => self.save_text(window, cx),
            Page::Image => self.save_picture(window, cx),
            Page::Pdf => self.save_pdf(window, cx),
            _ => (),
        }
    }
}

fn main() {
    // Prevent panic diagnostics from printing document fragments.
    std::panic::set_hook(Box::new(|_| eprintln!("STUDIO_FAILURE")));
    Application::new()
        .with_assets(icons::Glyphs)
        .run(|cx: &mut App| {
            gpui_component::init(cx);
            let paths = Locations::discover();
            let (prefs, warning) = match Preferences::load(&paths.data) {
                Ok(v) => (v, paths.cleanup().err()),
                Err(m) => (Preferences::default(), Some(m)),
            };
            prefs.apply(None, cx);
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.on_window_closed(|cx| cx.quit()).detach();
            cx.bind_keys([
                KeyBinding::new("cmd-q", Quit, None),
                KeyBinding::new("cmd-,", Settings, None),
                KeyBinding::new("cmd-enter", Run, None),
                KeyBinding::new("cmd-shift-c", CopyResult, None),
                KeyBinding::new("cmd-shift-s", Export, None),
                KeyBinding::new("cmd-shift-backspace", ClearSession, None),
                KeyBinding::new("cmd-.", CancelTask, None),
                KeyBinding::new("cmd-1", WorkbenchPage, None),
                KeyBinding::new("cmd-ctrl-s", ToggleSidebar, None),
                KeyBinding::new("cmd-o", OpenFile, None),
                KeyBinding::new("cmd-v", input::Paste, None),
                KeyBinding::new("cmd-z", input::Undo, Some("Artwork")),
                KeyBinding::new("cmd-shift-z", input::Redo, Some("Artwork")),
                KeyBinding::new("cmd-shift-enter", ConfirmPage, Some("Artwork")),
            ]);
            cx.set_menus(vec![
                Menu {
                    name: TITLE.into(),
                    items: vec![
                        MenuItem::action("设置…", Settings),
                        MenuItem::separator(),
                        MenuItem::action(format!("退出 {TITLE}"), Quit),
                    ],
                },
                Menu {
                    name: "工作台".into(),
                    items: vec![
                        MenuItem::action("脱敏工作台", WorkbenchPage),
                        MenuItem::action("打开文件…", OpenFile),
                        MenuItem::action("确认复核", ConfirmPage),
                        MenuItem::action("切换侧边栏", ToggleSidebar),
                        MenuItem::separator(),
                        MenuItem::action("重新处理", Run),
                        MenuItem::action("取消任务", CancelTask),
                        MenuItem::action("复制脱敏结果", CopyResult),
                        MenuItem::action("导出副本…", Export),
                        MenuItem::separator(),
                        MenuItem::action("清除会话…", ClearSession),
                    ],
                },
                Menu {
                    name: "编辑".into(),
                    items: vec![
                        MenuItem::action("撤销", input::Undo),
                        MenuItem::action("重做", input::Redo),
                        MenuItem::separator(),
                        MenuItem::action("剪切", input::Cut),
                        MenuItem::action("复制", input::Copy),
                        MenuItem::action("粘贴", input::Paste),
                        MenuItem::action("全选", input::SelectAll),
                    ],
                },
            ]);
            let bounds = Bounds::centered(None, size(px(1160.), px(740.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(960.), px(615.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(TITLE.into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(frame::WINDOW_BUTTON_INSET), px(20.))),
                }),
                ..Default::default()
            };
            let result = cx.open_window(options, |window, cx| {
                window.set_window_title(TITLE);
                let view = cx.new(|cx| Studio::new(paths, prefs, warning, window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            });
            if result.is_err() {
                eprintln!("VEILNIB_WINDOW_UNAVAILABLE");
                cx.quit();
                return;
            }
            cx.activate(true);
        })
}
