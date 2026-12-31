//! One background task owns the inference session. Cancellation never returns a partial result.
use crate::{
    Studio,
    models::Locations,
    settings::{Message, Outcome},
};
use gpui::{Context, Timer, Window, prelude::*};
use privacy_redaction::{
    Detection, Engine, EngineError, Progress, RedactionEngine, RuleConfig, SensitiveKind,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Local,
    Rules,
    Magpie,
    Filter,
}
impl Mode {
    pub fn title(self) -> &'static str {
        match self {
            Self::Local => "AstrLink Guard",
            Self::Rules => "纯规则",
            Self::Magpie => "Magpie · 回环",
            Self::Filter => "Privacy Filter",
        }
    }
}

#[derive(Default)]
pub struct Processor {
    pub environment: privacy_redaction::InferenceRuntime,
    pub engine: Option<Box<dyn RedactionEngine>>,
    pub magpie: Option<crate::magpie::Status>,
    pub config: RuleConfig,
    pub disabled: Vec<SensitiveKind>,
    pub mode: Mode,
    pub use_paddle: bool,
    pub cpu_only: bool,
    pub paddle: Option<privacy_document::paddle::Paddle>,
}
impl Processor {
    pub fn backend(&self) -> Option<&'static str> {
        let engine = self.engine.as_ref()?;
        match self.mode {
            Mode::Local if engine.uses_native_core_ml() => Some("Core ML"),
            Mode::Local | Mode::Filter => Some("CPU"),
            _ => None,
        }
    }
    pub fn description(&self) -> String {
        let title = self.mode.title();
        self.backend().map_or_else(
            || title.to_owned(),
            |active| format!("{title}  ·  {active}"),
        )
    }

    pub fn load(&mut self, paths: &Locations) -> Outcome<()> {
        if self.engine.is_none() {
            self.magpie = None;
            let mut engine = match self.mode {
                Mode::Filter => {
                    let dir = paths.directory(crate::models::Package::Filter);
                    let model = privacy_redaction::PrivacyFilter::load(
                        &dir,
                        &paths.runtime,
                        &mut self.environment,
                        self.config.clone(),
                        &self.disabled,
                    )
                    .map_err(
                        |_| "Privacy Filter 校验或加载失败，请检查模型文件或切回 AstrLink Guard",
                    )?;
                    self.engine = Some(Box::new(model));
                    return Ok(());
                }
                Mode::Magpie => {
                    let remote =
                        crate::magpie::Adapter::connect(self.config.clone(), &self.disabled)
                            .map_err(failure)?;
                    self.magpie = Some(remote.status);
                    self.engine = Some(Box::new(remote));
                    return Ok(());
                }
                Mode::Local => {
                    if !self.cpu_only
                        && let Some(program) = paths.encoder()
                    {
                        Engine::adaptive_at(
                            self.config.clone(),
                            &paths.active(),
                            &paths.runtime,
                            &mut self.environment,
                            &program,
                        )
                    } else {
                        Engine::local_at(
                            self.config.clone(),
                            &paths.active(),
                            &paths.runtime,
                            &mut self.environment,
                        )
                    }
                }
                Mode::Rules => Engine::rules_only(self.config.clone()),
            }
            .map_err(failure)?;
            engine.set_disabled(&self.disabled);
            self.engine = Some(Box::new(engine));
        }
        Ok(())
    }
    pub fn detect(&mut self, paths: &Locations, text: &str, job: &Job) -> Outcome<Detection> {
        self.detect_inner(paths, text, job, true)
    }
    pub fn detect_quiet(&mut self, paths: &Locations, text: &str, job: &Job) -> Outcome<Detection> {
        self.detect_inner(paths, text, job, false)
    }
    fn detect_inner(
        &mut self,
        paths: &Locations,
        text: &str,
        job: &Job,
        windows: bool,
    ) -> Outcome<Detection> {
        job.check()?;
        self.load(paths)?;
        let result = self
            .engine
            .as_mut()
            .ok_or("引擎未加载")?
            .detect_with(text, &mut |p| {
                if windows && let Progress::Windows { completed, total } = p {
                    job.update(completed, total)
                }
                !job.cancelled()
            });
        if (result.is_err() && self.mode == Mode::Magpie)
            || matches!(
                result,
                Err(EngineError::CoreMlUnavailable
                    | EngineError::RuntimeUnavailable
                    | EngineError::ModelUnavailable)
            )
        {
            self.engine = None;
            self.magpie = None;
        }
        result.map_err(failure)
    }
}

pub fn failure(e: EngineError) -> Message {
    match e {
        EngineError::AdapterOffline => "无法连接本机 Magpie，请确认服务已启动或切回本地模型",
        EngineError::AdapterAuth => "Magpie 鉴权失败，请检查钥匙串中的专用凭证",
        EngineError::AdapterOff => "Magpie 遮盖或模型未启用，请切回本地识别",
        EngineError::AdapterResponse => "Magpie 接口不匹配或无法精确对齐，已停止生成结果",
        EngineError::Cancelled => "已取消本次处理",
        EngineError::ModelUnavailable => "模型缺失或校验失败，请在「模型管理」中修复后重试",
        EngineError::CoreMlUnavailable => {
            "Core ML 校验或推理失败，未生成结果。请在「模型管理」中选择 CPU 后重试"
        }
        EngineError::RuntimeUnavailable => "运行库缺失或校验失败，请检查应用完整性",
        EngineError::CandidateLimit => "识别候选超过 65,536 个，请分段处理",
        EngineError::TokenLimit => "模型词元过于密集，请分段处理",
        EngineError::TextLimit => "文本超过 1 GB，请分段处理",
        EngineError::ExportExists => "同名文件已存在，请换一个文件名",
        EngineError::ExportFailed => "导出失败，请检查目标目录和剩余空间",
        EngineError::Unlocated(_) | EngineError::WindowGap => "无法确认全部位置，已停止生成结果",
        EngineError::RestoreConflict | EngineError::NoOutput => {
            "当前结果无法还原，请核对会话和占位符"
        }
        EngineError::InvalidEdit => "选区与现有标记重叠或位置无效",
        _ => "本次识别失败，请检查引擎和规则后重试",
    }
}
pub struct Job {
    label: Message,
    cancel: AtomicBool,
    done: AtomicUsize,
    total: AtomicUsize,
}
impl Job {
    pub fn new(label: Message) -> Self {
        Self {
            label,
            cancel: false.into(),
            done: 0.into(),
            total: 0.into(),
        }
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed)
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn check(&self) -> Outcome<()> {
        if self.cancelled() {
            Err("已取消本次处理")
        } else {
            Ok(())
        }
    }
    pub fn update(&self, done: usize, total: usize) {
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }
    pub fn status(&self) -> String {
        if self.cancelled() {
            return "正在取消…".into();
        }
        let total = self.total.load(Ordering::Relaxed);
        let done = self.done.load(Ordering::Relaxed);
        if total == 0 {
            format!("{}…", self.label)
        } else if total > 10000 {
            format!("{}  {}%", self.label, done.saturating_mul(100) / total)
        } else {
            format!("{}  {done} / {total}", self.label)
        }
    }
}

impl Studio {
    pub fn task<T: Send + 'static>(
        &mut self,
        label: Message,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Processor, &Locations, &Job) -> Outcome<T> + Send + 'static,
        finish: impl FnOnce(&mut Studio, Outcome<T>, &mut Window, &mut Context<Studio>) + 'static,
    ) {
        if self.busy() {
            return;
        }
        let placeholder = Processor {
            mode: self.processor.mode,
            use_paddle: self.processor.use_paddle,
            cpu_only: self.processor.cpu_only,
            ..Default::default()
        };
        let mut processor = std::mem::replace(&mut self.processor, placeholder);
        let job = Arc::new(Job::new(label));
        self.job = Some(job.clone());
        self.notice = None;
        let paths = self.paths.clone();
        let timer = job.clone();
        let work = cx.background_spawn(async move {
            let result = run(&mut processor, &paths, &job);
            (processor, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (processor, result) = work.await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.processor = processor;
                s.job = None;
                finish(s, result, window, cx);
                s.try_auto_text(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(120)).await;
                if !this
                    .update(cx, |s, cx| {
                        let running = s.job.as_ref().is_some_and(|j| Arc::ptr_eq(&timer, j));
                        if running {
                            cx.notify()
                        }
                        running
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        cx.notify()
    }
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn cancel(&mut self) {
        self.text.cancel_auto();
        if let Some(job) = &self.job {
            job.cancel()
        }
    }
}
impl Drop for Studio {
    fn drop(&mut self) {
        self.cancel()
    }
}
