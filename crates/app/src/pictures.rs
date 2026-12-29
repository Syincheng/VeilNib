use crate::{
    Page, Studio,
    models::Locations,
    runtime::{Job, Processor},
    settings::{Message, Outcome, home},
    stage::{Stage, texture},
};
use gpui::{Context, PathPromptOptions, Window};
use privacy_document::{
    PageReview, RgbImage,
    ocr::{self, Vision},
    picture::{self, Codec},
    raster,
};
use std::{path::PathBuf, sync::Arc};

#[derive(Default)]
pub struct Picture {
    pub stage: Stage,
    pub source: Option<Arc<RgbImage>>,
    pub orientation: u8,
}
impl Picture {
    pub fn clear(&mut self, w: &mut Window) {
        self.stage.release(w);
        self.source = None;
    }
    pub fn ready(&self) -> bool {
        self.source.is_some()
            && self.stage.displayed.get()
            && self.stage.confirmed()
            && self.stage.count() != 0
            && !self.stage.dirty()
            && !self.stage.original
    }
}

pub enum Input {
    File(PathBuf),
    Paste(Vec<u8>),
    Retry(Arc<RgbImage>, u8),
}

impl Processor {
    pub fn load_ocr(&mut self, paths: &Locations) -> Outcome<()> {
        if self.use_paddle && self.paddle.is_none() {
            let dir = paths.directory(crate::models::Package::Paddle);
            self.paddle = Some(
                privacy_document::paddle::Paddle::load(&dir, &paths.runtime, &mut self.environment)
                    .map_err(
                        |_| "PaddleOCR 文件缺失、校验失败或加载异常，请修复或选择 Apple Vision",
                    )?,
            );
        }
        Ok(())
    }
    pub fn inspect(
        &mut self,
        paths: &Locations,
        job: &Job,
        image: &RgbImage,
        page: usize,
    ) -> Outcome<PageReview> {
        job.check()?;
        self.load(paths)?;
        self.load_ocr(paths)?;
        let disabled = self.disabled.clone();
        let mut paddle = self.paddle.take();
        let page = objc2::rc::autoreleasepool(|_| {
            let cancelled = || job.cancelled();
            let mut active = paddle.as_mut().map(|engine| engine.cancellable(&cancelled));
            let mut vision = Vision;
            let backend: &mut dyn ocr::Ocr = match &mut active {
                Some(p) => p,
                None => &mut vision,
            };
            ocr::analyze(image, page, backend, &disabled, |text| {
                job.check().map_err(anyhow::Error::msg)?;
                self.detect_quiet(paths, text, job)
                    .map_err(anyhow::Error::msg)
            })
        });
        self.paddle = paddle;
        job.check()?;
        page.map_err(|e| match e.to_string().as_str() {
            "OCR_LIMIT" | "OCR_BOUNDS" => "区域或文字过多，请缩小范围后再试",
            "VISION_LANGUAGE_UNSUPPORTED" => "本机 Vision 不支持简体中文与英文识别",
            "VISION_RECOGNIZE" | "VISION_LANGUAGES" | "VISION_NO_RESULT" => {
                "OCR 识别失败，请检查图像并重试"
            }
            _ => "识别失败或无法定位全部区域，已暂停导出，请检查引擎后重试",
        })
    }
}
fn input_error(e: anyhow::Error) -> Message {
    match e.to_string().as_str() {
        "FILE_LIMIT" => "文件超出 64 MiB 或无法按普通文件读取",
        "PIXEL_LIMIT" => "像素数超出 2400 万或单边超过 16384 像素",
        "ANIMATION_REJECTED" => "请先把动态图片或多页图像转换为单张静态图片",
        "FORMAT_REJECTED" => "仅支持 PNG 和 JPEG 静态图片",
        _ => "图片无法读取，检查文件完整性或格式后重试",
    }
}
impl Studio {
    pub fn choose_file(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let page = self.page;
        let open = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("打开".into()),
        });
        cx.spawn_in(w, async move |this, cx| {
            if let Ok(Ok(Some(files))) = open.await {
                let _ = this.update_in(cx, |s, w, cx| {
                    if s.page == page {
                        s.accept_paths(&files, w, cx)
                    }
                });
            }
        })
        .detach()
    }
    pub fn accept_paths(&mut self, paths: &[PathBuf], w: &mut Window, cx: &mut Context<Self>) {
        let [path] = paths else {
            self.fail("一次只能打开一个文件", cx);
            return;
        };
        if self.page == Page::Pdf {
            self.open_pdf(path.clone(), w, cx);
            return;
        }
        if self.page == Page::Image {
            self.open_picture(Input::File(path.clone()), w, cx)
        }
    }
    pub fn paste_image(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.page != Page::Image {
            return;
        }
        if let Some(data) = self.board.image() {
            self.open_picture(Input::Paste(data), w, cx)
        } else {
            self.fail("剪贴板中没有可读取的静态图片，或数据超过 64 MiB", cx)
        }
    }
    pub fn retry_image(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(rgb) = &self.image.source {
            self.open_picture(Input::Retry(rgb.clone(), self.image.orientation), w, cx)
        } else {
            self.choose_file(w, cx)
        }
    }
    pub fn open_picture(&mut self, input: Input, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if self
            .image
            .stage
            .page
            .as_ref()
            .is_some_and(|r| r.can_undo() || r.confirmed())
        {
            self.prompt(
                "替换当前图片的复核结果？",
                "继续后会移除本页手动调整和确认状态，已导出的副本不受影响。",
                "继续",
                w,
                cx,
                move |s, w, cx| s.read_picture(input, w, cx),
            )
        } else {
            self.read_picture(input, w, cx)
        }
    }
    pub fn read_picture(&mut self, input: Input, w: &mut Window, cx: &mut Context<Self>) {
        self.image.clear(w);
        self.task(
            "正在读取图片并定位敏感区域",
            w,
            cx,
            move |processor, paths, job| {
                let (source, orientation) = match input {
                    Input::Retry(rgb, orientation) => (rgb, orientation),
                    input => {
                        let result = match input {
                            Input::File(path) => {
                                raster::read(&path).and_then(|data| raster::decode(&data))
                            }
                            Input::Paste(bytes) => raster::decode_clipboard(&bytes),
                            Input::Retry(..) => unreachable!(),
                        }
                        .map_err(input_error)?;
                        (Arc::new(result.0), result.1)
                    }
                };
                let review = processor.inspect(paths, job, &source, 1);
                job.check()?;
                let preview = review.as_ref().ok().map(|_| texture(&source, 4096));
                job.check()?;
                Ok((source, orientation, review, preview))
            },
            |s, res, w, cx| match res {
                Ok((source, orientation, review, preview)) => {
                    s.image.source = Some(source);
                    s.image.orientation = orientation;
                    match (review, preview) {
                        (Ok(p), Some(render)) => s.image.stage.set(render, p, w),
                        (Err(error), _) => s.fail(error, cx),
                        _ => s.fail("图片预览生成失败", cx),
                    }
                }
                Err(error) => s.fail(error, cx),
            },
        )
    }
    fn codec(&self) -> Codec {
        if self.prefs.use_jpeg {
            Codec::Jpeg
        } else {
            Codec::Png
        }
    }
    pub fn save_picture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.image.ready() {
            self.fail("请检查所有区域，至少保留一个遮盖框并完成复核", cx);
            return;
        }
        let suggestion = format!("脱敏副本.{}", self.codec().extension());
        let save = cx.prompt_for_new_path(&home().join("Downloads"), Some(&suggestion));
        let document = self.image.source.clone();
        cx.spawn_in(w, async move |this, cx| {
            if let Ok(Ok(Some(path))) = save.await {
                let _ = this.update_in(cx, |s, w, cx| {
                    if document
                        .as_ref()
                        .zip(s.image.source.as_ref())
                        .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
                    {
                        s.export_picture_to(path, w, cx)
                    }
                });
            }
        })
        .detach()
    }
    pub fn export_picture_to(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.image.ready() {
            self.fail("导出前请完成图片复核", cx);
            return;
        }
        let Some(source) = self.image.source.clone() else {
            return;
        };
        let Some(approval) = self
            .image
            .stage
            .page
            .as_ref()
            .and_then(|p| p.approve().ok())
        else {
            return;
        };
        let codec = self.codec();
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if ext != codec.extension() && !(codec == Codec::Jpeg && ext == "jpeg") {
            self.fail("文件扩展名需与设置中的图片格式一致", cx);
            return;
        }
        self.task(
            "正在覆盖像素并回读验证",
            w,
            cx,
            move |_, _, job| {
                job.check()?;
                let bytes = picture::export((*source).clone(), &approval, codec)
                    .map_err(|_| "重新编码或像素检查未通过，未生成副本")?;
                job.check()?;
                raster::publish(&path, &bytes)
                    .map_err(|_| "无法保存，请检查文件权限、空间或是否已存在同名文件")
            },
            |s, result, _, cx| match result {
                Ok(()) => s.say("已导出新图片，原图未修改", cx),
                Err(msg) => s.fail(msg, cx),
            },
        )
    }
}
