use super::{
    Studio,
    frame::{choice, group, label, line, tool},
    icons::glyph,
    models::{Manifest, Package},
    runtime::Mode,
    settings::{self, Appearance, Quality, TYPES, TextLimit},
    style::{Palette, row},
};
use gpui::{Context, Div, Entity, FontWeight, PathPromptOptions, Window, div, prelude::*, px};
use gpui_component::{
    Disableable,
    input::{Input, InputState},
};
use privacy_redaction::{Rules, SensitiveKind as Kind};
pub fn editor(
    placeholder: &'static str,
    w: &mut Window,
    cx: &mut Context<Studio>,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(w, cx)
            .multi_line(true)
            .soft_wrap(true)
            .placeholder(placeholder)
    })
}
fn sheet(p: Palette) -> Div {
    group()
        .w_full()
        .max_w(px(800.))
        .px(px(34.))
        .py(px(26.))
        .gap(px(21.))
        .bg(p.paper)
}
fn scroll(p: Palette, id: &'static str, node: Div) -> Div {
    div().size_full().bg(p.paper).child(
        div()
            .id(id)
            .overflow_y_scroll()
            .size_full()
            .child(div().flex().w_full().justify_center().child(node)),
    )
}
fn box_group(p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .bg(p.shell.opacity(0.68))
        .border_1()
        .border_color(p.line)
}
fn heading(name: &'static str) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(14.))
        .child(name)
}
fn setting(
    p: Palette,
    title: &'static str,
    sub: impl Into<String>,
    right: impl IntoElement,
) -> Div {
    row()
        .min_h(px(61.))
        .px(px(17.))
        .py(px(10.))
        .gap(px(18.))
        .justify_between()
        .child(
            group()
                .gap(px(3.))
                .flex_1()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(label(p, sub)),
        )
        .child(right)
}
fn rule_field(name: &'static str, state: &Entity<InputState>, p: Palette) -> Div {
    group().flex_1().min_w_0().child(heading(name)).child(
        div()
            .bg(p.shell)
            .border_1()
            .border_color(p.line)
            .rounded(px(9.))
            .overflow_hidden()
            .child(
                Input::new(state)
                    .bordered(false)
                    .appearance(false)
                    .p(px(12.))
                    .text_size(px(14.))
                    .h(px(105.)),
            ),
    )
}
impl Studio {
    pub fn reload(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.reset_results(w, cx);
        self.task(
            "正在校验和加载",
            w,
            cx,
            |processor, paths, job| {
                job.check()?;
                processor.load(paths)?;
                if job.cancelled() {
                    processor.engine = None
                }
                job.check()
            },
            |s, result, _, cx| match result {
                Ok(()) => s.say("引擎已加载", cx),
                Err(m) => s.fail(m, cx),
            },
        )
    }
    pub(super) fn switch_mode(&mut self, mode: Mode, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if mode == self.processor.mode && mode != Mode::Magpie && self.processor.engine.is_some() {
            return;
        }
        self.processor.mode = mode;
        self.reload(w, cx)
    }
    pub(super) fn install(&mut self, download: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.reset_results(w, cx);
        self.task(
            if download {
                "正在下载并校验"
            } else {
                "正在校验本地副本"
            },
            w,
            cx,
            move |_, paths, job| {
                paths.install(download, |n, total| {
                    job.update(n as usize, total as usize);
                    !job.cancelled()
                })
            },
            |s, res, w, cx| match res {
                Ok(()) => s.reload(w, cx),
                Err(m) => s.fail(m, cx),
            },
        );
    }
    fn remove_model(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.prompt(
            "移除本地安装副本？",
            "仅删除此应用下载或复制的权重。应用内置模型保持不变。当前结果将失效。",
            "移除副本",
            w,
            cx,
            |s, w, cx| {
                s.reset_results(w, cx);
                s.task(
                    "正在移除副本",
                    w,
                    cx,
                    |_, paths, _| paths.remove(),
                    |s, res, _, cx| match res {
                        Ok(()) => s.say("本地副本已移除", cx),
                        Err(m) => s.fail(m, cx),
                    },
                )
            },
        )
    }
    pub fn model_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let manifest = Manifest::current();
        let local = self.processor.mode == Mode::Local;
        let busy = self.busy();
        let installed = self.paths.installed();
        let copy = self.paths.managed().symlink_metadata().is_ok();
        let state = if copy {
            "已安装副本"
        } else if self.paths.bundled {
            "应用内置"
        } else {
            "开发环境"
        };
        let details = format!(
            "v{}  ·  INT8  ·  {:.1} MB  ·  {}",
            manifest.version,
            manifest.bytes() as f64 / 1_000_000.,
            if installed {
                state
            } else {
                "未安装或不完整"
            }
        );
        let badge = if self.busy() {
            "正在处理"
        } else if local && self.processor.engine.is_some() {
            "已加载"
        } else if !installed {
            "需修复"
        } else {
            "未加载"
        };
        let acceleration = self.paths.encoder().is_some();
        let backend = if acceleration {
            let cpu = self.processor.cpu_only;
            let mut buttons = p.track();
            for (key, label, only) in [
                ("auto-backend", "自动", false),
                ("cpu-backend", "仅 CPU", true),
            ] {
                let button = choice(p, cx, key, label, cpu == only)
                    .disabled(busy || !local)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if s.processor.cpu_only == only && s.processor.engine.is_some() {
                            return;
                        }
                        s.prefs.cpu_only = only;
                        s.processor.cpu_only = only;
                        s.persist(cx);
                        s.reload(w, cx)
                    }));
                buttons = buttons.child(self.control(button));
            }
            buttons
        } else {
            label(p, "CPU").text_color(p.ink)
        };
        let backend_hint = if acceleration {
            if self.processor.cpu_only {
                "ONNX Runtime 1.32.0 · 所有文本使用 CPU"
            } else {
                "短文本使用 CPU，超过 510 个词元使用 Core ML"
            }
        } else {
            "ONNX Runtime 1.32.0  ·  仅在本机处理"
        };
        let badge = if !busy
            && local
            && let Some(used) = self.processor.backend()
        {
            format!("已加载 · {used}")
        } else {
            badge.to_owned()
        };
        let model=box_group(p)
            .child(row().px(px(17.)).py(px(18.)).gap(px(14.))
                .child(row().size(px(45.)).justify_center().bg(p.soft).rounded(px(12.)).child(glyph("cpu",25.,p.accent)))
                .child(group().flex_1().gap(px(4.)).child(heading("AstrLink Guard")).child(label(p,details)))
                .child(label(p,badge).text_color(p.accent)))
            .child(line(p)).child(setting(p,"本地推理",backend_hint,backend))
            .child(line(p)).child(setting(p,"模型文件","安装前核对固定版本、长度和 SHA-256",if copy{
                row().child(tool(p,cx,"delete-model","clear","移除副本").disabled(busy).on_click(cx.listener(|s,_,w,cx|s.remove_model(w,cx))))
            }else{
                row().child(tool(p,cx,"clone-model","copy","安装本机副本").disabled(!installed||busy)
                    .on_click(cx.listener(|s,_,w,cx|s.install(false,w,cx))))
                    .child(tool(p,cx,"download-model","download","下载…").disabled(busy).on_click(cx.listener(|s,_,w,cx|{
                        s.prompt("下载 AstrLink Guard 0.1.3？","将从 Hugging Face 下载约 39 MB 的公开权重。下载过程中不会发送文档内容。","下载",w,cx,|s,w,cx|s.install(true,w,cx))
                    })))
            }));
        let switch = p
            .track()
            .child(
                self.control(
                    choice(p, cx, "mode-local", "AstrLink Guard", local)
                        .disabled(busy)
                        .on_click(cx.listener(|s, _, w, cx| s.switch_mode(Mode::Local, w, cx))),
                ),
            )
            .child(
                self.control(
                    choice(
                        p,
                        cx,
                        "mode-rules",
                        "纯规则",
                        self.processor.mode == Mode::Rules,
                    )
                    .disabled(busy)
                    .on_click(cx.listener(|s, _, w, cx| s.switch_mode(Mode::Rules, w, cx))),
                ),
            );
        let active = self.processor.mode == Mode::Magpie;
        let bridge_status = if let Some(s) = self.processor.magpie {
            format!(
                "已连接 {} · {} · 上游 OCR {}",
                s.model,
                if s.running { "运行中" } else { "已安装" },
                s.reader
            )
        } else {
            format!("仅连接本机 {}  ·  可选", crate::magpie::ADDRESS)
        };
        let connect=tool(p,cx,"connect","key",if active{"重新连接"}else{"连接并使用…"}).disabled(busy)
            .on_click(cx.listener(|s,_,w,cx|{
                s.prompt("本次会话改用本机 Magpie？","文本和 OCR 识别出的文字将交给本机 127.0.0.1:3430 的 Magpie 服务预览。请确认服务来源和隐私设置可信。原图片和 PDF 不会发送。","连接并使用",w,cx,|s,w,cx|s.switch_mode(Mode::Magpie,w,cx))
            }));
        let bridge = box_group(p)
            .child(setting(p, "Magpie", bridge_status, self.control(connect)))
            .child(line(p))
            .child(
                label(
                    p,
                    format!(
                        "在「钥匙串访问」中添加密码项目，名称为 {}，账户为 {}，密码使用 Web Key。",
                        crate::magpie::SERVICE,
                        crate::magpie::ADDRESS
                    ),
                )
                .px(px(17.))
                .py(px(11.)),
            );
        let body = sheet(p)
            .child(
                group()
                    .child(heading("识别引擎"))
                    .child(box_group(p).child(setting(
                        p,
                        self.processor.mode.title(),
                        "切换引擎后需重新识别和复核，原始内容保留",
                        switch,
                    ))),
            )
            .child(
                group().child(heading("模型与运行库")).child(
                    model
                        .child(line(p))
                        .child(self.optional_row(Package::Filter, p, cx)),
                ),
            )
            .child(
                group().child(heading("文字识别")).child(
                    box_group(p)
                        .child(setting(
                            p,
                            "Apple Vision",
                            "系统内置 · 简体中文与英文",
                            self.control(
                                choice(
                                    p,
                                    cx,
                                    "vision-use",
                                    if self.processor.use_paddle {
                                        "使用"
                                    } else {
                                        "使用中"
                                    },
                                    !self.processor.use_paddle,
                                )
                                .disabled(busy)
                                .on_click(cx.listener(|s, _, w, cx| s.select_ocr(false, w, cx))),
                            ),
                        ))
                        .child(line(p))
                        .child(self.optional_row(Package::Paddle, p, cx)),
                ),
            )
            .child(group().child(heading("本机服务")).child(bridge))
            .child(label(
                p,
                "纯规则模式不加载模型，可能遗漏姓名、地址等内容。模型不可用时不会自动降级。",
            ));
        scroll(p, "model-scroll", body)
    }

    pub fn rules_action(&mut self, trial: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let words = self.words.read(cx).value();
        let patterns = self.patterns.read(cx).value();
        let test = self.test.read(cx).value();
        let disabled = self.prefs.disabled.clone();
        if trial && test.is_empty() {
            self.fail("请先输入测试文本", cx);
            return;
        }
        let draft = (words.clone(), patterns.clone(), test.clone());
        self.task(
            "正在验证规则",
            w,
            cx,
            move |_, _, job| {
                let cfg = settings::compile_rules(&words, &patterns)?;
                job.check()?;
                let mut summary = Vec::new();
                if trial {
                    let mut candidates = Rules::new(cfg.clone())
                        .map_err(super::runtime::failure)?
                        .detect(&test)
                        .map_err(super::runtime::failure)?;
                    candidates.retain(|v| !disabled.contains(&v.kind));
                    let regions = privacy_redaction::fuse(&test, &candidates)
                        .map_err(super::runtime::failure)?;
                    for hit in regions.iter().take(12) {
                        summary.push(format!(
                            "{} [{}–{})",
                            settings::name(hit.kind),
                            hit.start,
                            hit.end
                        ));
                    }
                    if regions.len() > 12 {
                        summary.push(format!("共 {} 处", regions.len()))
                    }
                }
                job.check()?;
                Ok((cfg, summary))
            },
            move |s, res, w, cx| {
                if draft.0 != s.words.read(cx).value()
                    || draft.1 != s.patterns.read(cx).value()
                    || (trial && draft.2 != s.test.read(cx).value())
                {
                    s.fail("输入已更改，请重新验证", cx);
                    return;
                }
                match res {
                    Err(m) => s.fail(m, cx),
                    Ok((cfg, summary)) => {
                        if trial {
                            s.trial = Some(if summary.is_empty() {
                                "未匹配到规则".into()
                            } else {
                                summary.join("   ")
                            });
                        } else {
                            let n = cfg.dictionary.len();
                            let m = cfg.patterns.len();
                            s.processor.config = cfg;
                            s.reset_results(w, cx);
                            s.say(
                                format!("已在本次会话应用 {n} 个词条和 {m} 条正则，请重新识别"),
                                cx,
                            )
                        }
                    }
                }
            },
        )
    }
    fn toggle_kind(&mut self, kind: Kind, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if !self.prefs.disabled.remove(&kind) {
            self.prefs.disabled.insert(kind);
        }
        self.processor.disabled = self.prefs.disabled.iter().copied().collect();
        self.reset_results(w, cx);
        self.persist(cx)
    }
    pub fn rule_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let toggles = row()
            .flex_wrap()
            .gap(px(7.))
            .children(TYPES.iter().enumerate().map(|(ix, &(kind, name))| {
                let active = !self.prefs.disabled.contains(&kind);
                row()
                    .id(("category", ix))
                    .px(px(11.))
                    .h(px(29.))
                    .gap(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .bg(if active { p.soft } else { p.track })
                    .text_color(if active { p.accent } else { p.muted })
                    .child(glyph(
                        if active { "check" } else { "add" },
                        14.,
                        if active { p.accent } else { p.muted },
                    ))
                    .child(name)
                    .on_click(cx.listener(move |s, _, w, cx| s.toggle_kind(kind, w, cx)))
            }));
        let body=sheet(p)
            .child(group().child(heading("识别类别")).child(toggles).child(label(p,"点击启用或关闭。类别选择会保留，变更后需重新识别。")))
            .child(line(p))
            .child(group().child(row().gap(px(16.)).child(rule_field("自定义词典",&self.words,p)).child(rule_field("正则表达式",&self.patterns,p)))
                .child(label(p,"每行一项。使用「类别名称＋全角冒号＋内容」指定类型，省略类别时归为自定义。点击「应用规则」生效。")))
            .child(group().child(rule_field("测试文本",&self.test,p)).child(label(p,self.trial.clone().unwrap_or_else(||"只测试规则与词典，结果按原文 UTF-8 字节位置显示。".into())).text_color(p.accent)));
        scroll(p, "rules-scroll", body)
    }
    pub fn preference_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut appearance = p.track();
        for (id, label, mode) in [
            ("system", "跟随系统", Appearance::System),
            ("light", "浅色", Appearance::Light),
            ("dark", "深色", Appearance::Dark),
        ] {
            appearance = appearance.child(self.control(
                choice(p, cx, id, label, self.prefs.appearance == mode).on_click(cx.listener(
                    move |s, _, w, cx| {
                        s.prefs.appearance = mode;
                        s.prefs.apply(Some(w), cx);
                        s.persist(cx)
                    },
                )),
            ));
        }
        let mut quality = p.track();
        for (id, q) in [
            ("150", Quality::Compact),
            ("300", Quality::Standard),
            ("450", Quality::Fine),
        ] {
            quality = quality.child(
                choice(p, cx, id, id, self.prefs.quality == q)
                    .disabled(self.busy())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.prefs.quality = q;
                        s.persist(cx)
                    })),
            );
        }
        let mut text_limit = p.track();
        for (id, limit) in [
            ("text-limit-mib", TextLimit::OneMiB),
            ("text-limit-gb", TextLimit::OneGb),
        ] {
            text_limit = text_limit.child(
                choice(p, cx, id, limit.label(), self.prefs.text_limit == limit)
                    .disabled(self.busy())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.prefs.text_limit = limit;
                        s.persist(cx)
                    })),
            );
        }
        let large = self.prefs.large_text;
        let jpeg = self.prefs.use_jpeg;
        let body = sheet(p)
            .child(
                group().child(heading("外观")).child(
                    box_group(p)
                        .child(setting(p, "外观模式", "跟随系统或指定窗口配色", appearance))
                        .child(line(p))
                        .child(setting(
                            p,
                            "正文字号",
                            "应用于文本输入与预览",
                            p.track()
                                .child(choice(p, cx, "normal", "标准", !large).on_click(
                                    cx.listener(|s, _, _, cx| {
                                        s.prefs.large_text = false;
                                        s.persist(cx)
                                    }),
                                ))
                                .child(choice(p, cx, "large", "大号", large).on_click(
                                    cx.listener(|s, _, _, cx| {
                                        s.prefs.large_text = true;
                                        s.persist(cx)
                                    }),
                                )),
                        )),
                ),
            )
            .child(
                group()
                    .child(heading("文本处理"))
                    .child(box_group(p).child(setting(
                        p,
                        "文本大小上限",
                        "按 UTF-8 字节计算，修改后立即生效",
                        text_limit,
                    ))),
            )
            .child(
                group().child(heading("导出默认值")).child(
                    box_group(p)
                        .child(setting(
                            p,
                            "图片格式",
                            "PNG 无损，JPEG 会重新压缩",
                            p.track()
                                .child(choice(p, cx, "png", "PNG", !jpeg).on_click(cx.listener(
                                    |s, _, _, cx| {
                                        s.prefs.use_jpeg = false;
                                        s.persist(cx)
                                    },
                                )))
                                .child(choice(p, cx, "jpeg", "JPEG", jpeg).on_click(cx.listener(
                                    |s, _, _, cx| {
                                        s.prefs.use_jpeg = true;
                                        s.persist(cx)
                                    },
                                ))),
                        ))
                        .child(line(p))
                        .child(setting(
                            p,
                            "PDF 分辨率",
                            "单位 DPI，只影响下次打开的文档",
                            quality,
                        )),
                ),
            )
            .child(
                group()
                    .child(heading("快捷键"))
                    .child(box_group(p).child(setting(
                        p,
                        "重新识别   ⌘↩",
                        "复制结果   ⇧⌘C      导出副本   ⇧⌘S",
                        label(p, "取消任务   ⌘."),
                    ))),
            )
            .child(
                group()
                    .child(heading("隐私与数据"))
                    .child(label(
                        p,
                        "关闭窗口即释放本次会话。已复制的信息可能由系统或其他剪贴板工具保留。",
                    ))
                    .child(
                        row().child(
                            tool(p, cx, "clear-memory", "clear", "清除本次会话…")
                                .disabled(self.busy())
                                .on_click(cx.listener(|s, _, w, cx| s.clear(w, cx))),
                        ),
                    ),
            );
        scroll(p, "settings-scroll", body)
    }
}

impl Studio {
    pub fn select_ocr(&mut self, paddle: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if self.processor.use_paddle == paddle && (!paddle || self.processor.paddle.is_some()) {
            return;
        }
        self.image.stage.release(w);
        self.pdf.invalidate(w);
        if let Some(previous) = self.processor.paddle.take() {
            cx.background_spawn(async move { drop(previous) }).detach();
        }
        self.processor.use_paddle = paddle;
        if !paddle {
            self.say("已使用 Apple Vision，请重新识别已打开的图片或 PDF", cx);
            return;
        }
        self.task(
            "正在校验 PaddleOCR",
            w,
            cx,
            |processor, paths, job| {
                job.check()?;
                processor.load_ocr(paths)?;
                if job.cancelled() {
                    processor.paddle = None
                }
                job.check()
            },
            |s, r, _, cx| match r {
                Ok(()) => s.say("已加载 PaddleOCR，自动遮盖将扩大至整行", cx),
                Err(m) => s.fail(m, cx),
            },
        );
    }
    pub fn setup_package(
        &mut self,
        pkg: Package,
        from: Option<std::path::PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.task(
            if from.is_some() {
                "正在导入并校验"
            } else {
                "正在下载并校验"
            },
            w,
            cx,
            move |_, paths, job| {
                paths.install_package(pkg, from.as_deref(), |n, total| {
                    job.update(n as usize, total as usize);
                    !job.cancelled()
                })
            },
            |s, res, _, cx| match res {
                Ok(()) => s.say("文件校验通过，点击「使用」加载此模型", cx),
                Err(m) => s.fail(m, cx),
            },
        )
    }
    fn import_package(&mut self, pkg: Package, w: &mut Window, cx: &mut Context<Self>) {
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("导入模型目录".into()),
        });
        cx.spawn_in(w, async move |this, cx| {
            if let Ok(Ok(Some(mut selected))) = response.await
                && let Some(path) = selected.pop()
            {
                let _ = this.update_in(cx, |s, w, cx| s.setup_package(pkg, Some(path), w, cx));
            }
        })
        .detach()
    }
    fn remove_optional(&mut self, pkg: Package, w: &mut Window, cx: &mut Context<Self>) {
        self.prompt(
            "移除可选模型？",
            "仅移除本应用托管的这一版本。使用中的引擎和相关复核将失效，请重新选择。",
            "移除",
            w,
            cx,
            move |s, w, cx| {
                if pkg == Package::Filter && s.processor.mode == Mode::Filter {
                    s.reset_results(w, cx)
                }
                if pkg == Package::Paddle && s.processor.use_paddle {
                    if let Some(previous) = s.processor.paddle.take() {
                        cx.background_spawn(async move { drop(previous) }).detach();
                    }
                    s.image.stage.release(w);
                    s.pdf.invalidate(w);
                }
                s.task(
                    "正在移除模型",
                    w,
                    cx,
                    move |_, paths, _| paths.remove_package(pkg),
                    |s, r, _, cx| match r {
                        Ok(()) => s.say("已移除本机托管的可选版本", cx),
                        Err(m) => s.fail(m, cx),
                    },
                )
            },
        );
    }

    fn optional_row(&self, pkg: Package, p: Palette, cx: &mut Context<Self>) -> Div {
        let data = pkg.manifest();
        let folder = self.paths.directory(pkg);
        let present = folder.symlink_metadata().is_ok();
        let installed = data.available(&folder);
        let busy = self.busy();
        let (active, loaded, slug, question, detail) = match pkg {
            Package::Filter => (
                self.processor.mode == Mode::Filter,
                self.processor.mode == Mode::Filter && self.processor.engine.is_some(),
                "use-filter",
                "下载 OpenAI Privacy Filter？",
                "从 OpenAI 的 Hugging Face 仓库下载约 1.65 GB 的量化模型和分词器。推理仅在本机进行，不会发送文档。",
            ),
            Package::Paddle => (
                self.processor.use_paddle,
                self.processor.paddle.is_some(),
                "use-paddle",
                "下载 PP-OCRv6 small？",
                "从 PaddlePaddle 的 Hugging Face 仓库下载约 31 MB，核对模型和字典的固定版本与摘要。",
            ),
            Package::Guard => unreachable!(),
        };
        let title = match pkg {
            Package::Filter => "OpenAI Privacy Filter",
            Package::Paddle => "PaddleOCR",
            Package::Guard => "AstrLink Guard",
        };
        let state = if loaded {
            "已加载"
        } else if active && !busy {
            "当前不可用，请重新加载或切换"
        } else if installed {
            "已安装"
        } else if present {
            "需修复"
        } else {
            "未安装"
        };
        let hint = format!(
            "{} · {:.1} MB · CPU · {state}",
            data.version,
            data.bytes() as f64 / 1e6
        );
        let controls = if present {
            let activate = choice(p, cx, slug, if loaded { "使用中" } else { "使用" }, active)
                .disabled(busy || !installed)
                .on_click(cx.listener(move |s, _, w, cx| match pkg {
                    Package::Paddle => s.select_ocr(true, w, cx),
                    Package::Filter => s.switch_mode(Mode::Filter, w, cx),
                    Package::Guard => (),
                }));
            row().gap(px(5.)).child(self.control(activate)).child(
                tool(p, cx, ("remove-opt", pkg as usize), "clear", "")
                    .tooltip("移除本版本")
                    .disabled(busy)
                    .on_click(cx.listener(move |s, _, w, cx| s.remove_optional(pkg, w, cx))),
            )
        } else {
            row()
                .gap(px(3.))
                .child(
                    tool(p, cx, ("opt-import", pkg as usize), "folder", "导入")
                        .disabled(busy)
                        .on_click(cx.listener(move |s, _, w, cx| s.import_package(pkg, w, cx))),
                )
                .child(
                    tool(p, cx, ("opt-download", pkg as usize), "download", "下载…")
                        .disabled(busy)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.prompt(question, detail, "下载", w, cx, move |s, w, cx| {
                                s.setup_package(pkg, None, w, cx)
                            })
                        })),
                )
        };
        setting(p, title, hint, controls)
    }
}
