//! A document owns its immutable source, per-page reviews and tiny thumbnails.
//! Full-resolution pixels are re-rendered on demand and checked before display and export.
use crate::{
    Studio,
    models::Locations,
    runtime::{Job, Processor},
    settings::{Message, Outcome, home},
    stage::{Stage, texture},
};
use gpui::{Context, RenderImage, ScrollStrategy, UniformListScrollHandle, Window};
use privacy_document::{
    Approval, PageReview,
    pdf::{Reader, Source},
};
use std::{path::PathBuf, sync::Arc, time::Instant};

pub struct Leaf {
    review: Option<PageReview>,
    pub thumb: Option<Arc<RenderImage>>,
    pub error: Option<Message>,
    pub size: [f64; 2],
    pub rotation: isize,
    pub annotations: usize,
}
impl Leaf {
    fn failed(message: Message) -> Self {
        Self {
            review: None,
            thumb: None,
            error: Some(message),
            size: [0.; 2],
            rotation: 0,
            annotations: 0,
        }
    }
}
type Display = Arc<RenderImage>;
fn pdf_error(e: anyhow::Error) -> Message {
    match e.to_string().as_str() {
        "FILE_LIMIT" => "无法打开文件，请选择不超过 64 MiB 的 PDF",
        "PDF_LOCKED" => "无法处理加密或受密码保护的 PDF",
        "PDF_PAGE_COUNT" => "PDF 必须包含 1 至 256 页",
        "PAGE_SIZE" | "PAGE_ROTATION" | "PAGE_MISSING" => "此页尺寸、方向或页面内容异常",
        "PIXEL_LIMIT" => "单页渲染超出像素限制，可在设置中降低 DPI 后重新打开",
        "REVIEW_REQUIRED" => "仍有未完成复核的页面",
        "OUTPUT_LIMIT" => "重建结果超过 512 MiB，请降低 DPI 后重新处理",
        "DESTINATION_EXISTS" => "同名文件已存在，请选择新文件名",
        "CANCELLED" => "已取消本次处理",
        "PAGE_CHANGED" | "PDF_CHANGED" => "页面像素发生变化，请重新处理此页",
        "PIXEL_MISMATCH" | "OUTPUT_BOUNDS" | "REOPEN" => "导出校验未通过，已放弃生成副本",
        "PDF_PARSE" => "PDF 文件无效或已损坏",
        _ => "无法处理 PDF，请检查文件、目录权限和可用空间",
    }
}

fn scan_page(
    reader: &Reader,
    i: usize,
    display: bool,
    processor: &mut Processor,
    paths: &Locations,
    job: &Job,
) -> Outcome<(Leaf, Option<Display>)> {
    let rendered = reader.page(i).map_err(pdf_error)?;
    let review = processor.inspect(paths, job, &rendered.rgb, i + 1)?;
    let thumb = Some(texture(&rendered.rgb, 144));
    let preview = display.then(|| texture(&rendered.rgb, 4096));
    let leaf = Leaf {
        review: Some(review),
        thumb,
        error: None,
        size: rendered.size,
        rotation: rendered.rotation,
        annotations: rendered.annotations,
    };
    Ok((leaf, preview))
}
#[derive(Default)]
pub struct Book {
    pub source: Option<Arc<Source>>,
    pub stage: Stage,
    pub leaves: Vec<Leaf>,
    pub current: usize,
    pub navigator: UniformListScrollHandle,
}

impl Book {
    pub fn clear(&mut self, w: &mut Window) {
        self.invalidate(w);
        self.source = None;
    }
    pub fn invalidate(&mut self, w: &mut Window) {
        self.stage.release(w);
        for leaf in self.leaves.drain(..) {
            if let Some(thumb) = leaf.thumb {
                let _ = w.drop_image(thumb);
            }
        }
        self.current = 0;
        self.navigator = Default::default();
    }
    pub fn page(&self, i: usize) -> Option<&PageReview> {
        if self.current == i {
            self.stage.page.as_ref()
        } else {
            self.leaves.get(i)?.review.as_ref()
        }
    }
    pub fn confirmed(&self) -> usize {
        (0..self.leaves.len())
            .filter(|&i| self.page(i).is_some_and(PageReview::confirmed))
            .count()
    }
    pub fn ready(&self) -> bool {
        self.stage.displayed.get()
            && !self.stage.dirty()
            && !self.stage.original
            && self
                .source
                .as_ref()
                .is_some_and(|s| self.confirmed() == s.count())
    }
    fn approvals(&self) -> Option<Vec<Approval>> {
        if !self.ready() {
            return None;
        }
        (0..self.leaves.len())
            .map(|i| self.page(i)?.approve().ok())
            .collect()
    }
    pub fn has_progress(&self) -> bool {
        (0..self.leaves.len()).any(|i| self.page(i).is_some_and(|p| p.confirmed() || p.can_undo()))
    }
    fn activate(&mut self, index: usize, preview: Option<Display>, w: &mut Window) {
        if let Some(leaf) = self.leaves.get_mut(self.current)
            && self.stage.page.is_some()
        {
            leaf.review = self.stage.page.take();
        }
        self.stage.release(w);
        self.current = index;
        self.navigator.scroll_to_item(index, ScrollStrategy::Center);
        if let Some(leaf) = self.leaves.get_mut(index)
            && let Some(texture) = preview
            && let Some(review) = leaf.review.take()
        {
            self.stage.set(texture, review, w)
        }
    }
}

impl Studio {
    pub fn open_pdf(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if self.pdf.has_progress() {
            self.prompt(
                "打开另一个 PDF？",
                "当前文档的手动调整和逐页复核状态将被移除。",
                "打开",
                w,
                cx,
                move |s, w, cx| s.read_pdf(Some(path), w, cx),
            )
        } else {
            self.read_pdf(Some(path), w, cx)
        }
    }
    pub fn read_pdf(&mut self, file: Option<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let dpi = self.prefs.quality.dpi();
        let current = if file.is_none() {
            self.pdf.source.clone()
        } else {
            None
        };
        self.pdf.clear(w);
        self.task(
            "正在逐页识别",
            w,
            cx,
            move |processor, paths, job| {
                let source = match current {
                    Some(src) => src,
                    None => Arc::new(
                        Source::load(&file.ok_or("请先打开 PDF")?, dpi).map_err(pdf_error)?,
                    ),
                };
                let reader = source.reader().map_err(pdf_error)?;
                let total = source.count();
                job.update(0, total);
                let mut leaves = Vec::with_capacity(total);
                let mut first = None;
                for i in 0..total {
                    job.check()?;
                    let scanned = objc2::rc::autoreleasepool(|_| {
                        scan_page(&reader, i, i == 0, processor, paths, job)
                    });
                    match scanned {
                        Ok((page, preview)) => {
                            leaves.push(page);
                            if i == 0 {
                                first = preview
                            }
                        }
                        Err(m) => leaves.push(Leaf::failed(m)),
                    }
                    job.update(i + 1, total);
                }
                job.check()?;
                Ok((source, leaves, first))
            },
            |s, result, w, cx| match result {
                Ok((src, leaves, preview)) => {
                    let failed = leaves.iter().filter(|l| l.error.is_some()).count();
                    s.pdf.source = Some(src);
                    s.pdf.leaves = leaves;
                    s.pdf.activate(0, preview, w);
                    if failed > 0 {
                        s.fail(format!("有 {failed} 页未能完成识别，修复前无法导出"), cx)
                    }
                }
                Err(m) => s.fail(m, cx),
            },
        )
    }

    pub fn navigate(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || i >= self.pdf.leaves.len() || i == self.pdf.current {
            return;
        }
        let Some(source) = self.pdf.source.clone() else {
            return;
        };
        let Some(review) = self.pdf.page(i) else {
            self.pdf.activate(i, None, w);
            self.notice = None;
            cx.notify();
            return;
        };
        let expected = (review.size(), review.pixel_digest());
        self.task(
            "正在打开页面",
            w,
            cx,
            move |_, _, job| {
                job.check()?;
                let rgb = source
                    .reader()
                    .and_then(|r| r.page(i))
                    .map_err(pdf_error)?
                    .rgb;
                if expected
                    != (
                        rgb.dimensions(),
                        privacy_document::review::fingerprint(&rgb),
                    )
                {
                    return Err("重新渲染的页面与复核画面不一致，请重新识别此页");
                }
                job.check()?;
                Ok(texture(&rgb, 4096))
            },
            move |s, res, w, cx| match res {
                Ok(image) => s.pdf.activate(i, Some(image), w),
                Err("已取消本次处理") => s.say("已取消本次处理", cx),
                Err(m) => {
                    let target = &mut s.pdf.leaves[i];
                    target.error = Some(m);
                    target.review = None;
                    s.pdf.activate(i, None, w);
                    s.fail(m, cx)
                }
            },
        )
    }
    pub fn retry_pdf(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if self.pdf.source.is_none() {
            self.choose_file(w, cx);
            return;
        }
        if self.pdf.leaves.is_empty() {
            self.read_pdf(None, w, cx);
            return;
        }
        if self
            .pdf
            .stage
            .page
            .as_ref()
            .is_some_and(|p| p.can_undo() || p.confirmed())
        {
            self.prompt(
                "重新识别本页？",
                "此页手动调整和确认将被移除，其他页面不变。",
                "重新识别",
                w,
                cx,
                |s, w, cx| s.rescan_page(w, cx),
            )
        } else {
            self.rescan_page(w, cx)
        }
    }

    fn rescan_page(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.pdf.source.clone() else {
            return;
        };
        let i = self.pdf.current;
        if i >= self.pdf.leaves.len() {
            return;
        }
        self.task(
            "正在重新识别此页",
            w,
            cx,
            move |processor, paths, job| {
                let reader = source.reader().map_err(pdf_error)?;
                let output = scan_page(&reader, i, true, processor, paths, job)?;
                job.check()?;
                Ok(output)
            },
            move |s, res, w, cx| {
                if matches!(res, Err("已取消本次处理")) {
                    s.say("已取消本次处理", cx);
                    return;
                }
                s.pdf.stage.release(w);
                if let Some(thumb) = s.pdf.leaves[i].thumb.take() {
                    let _ = w.drop_image(thumb);
                }
                match res {
                    Ok((leaf, preview)) => {
                        s.pdf.leaves[i] = leaf;
                        s.pdf.activate(i, preview, w);
                    }
                    Err(m) => {
                        s.pdf.leaves[i] = Leaf::failed(m);
                        s.fail(m, cx)
                    }
                }
            },
        )
    }
    pub fn save_pdf(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if !self.pdf.ready() {
            self.fail("请先逐页确认，零命中页也需要复核", cx);
            return;
        }
        self.prompt("导出为仅含图片的 PDF 副本？","仅保留已复核的页面像素。文字不可搜索，表单与数字签名会移除，文件可能变大。遮盖后仍需检查遗漏内容。","继续导出",w,cx,|s,w,cx|{
            let save=cx.prompt_for_new_path(&home().join("Downloads"),Some("脱敏副本.pdf"));
            let doc=s.pdf.source.clone();
            cx.spawn_in(w,async move|this,cx|{
                if let Ok(Ok(Some(path)))=save.await{
                    let _=this.update_in(cx,|s,w,cx|{
                        if doc.as_ref().zip(s.pdf.source.as_ref()).is_some_and(|(a,b)|Arc::ptr_eq(a,b)){
                            s.export_pdf_to(path,w,cx)
                        }
                    });
                }
            }).detach()
        })
    }
    pub fn export_pdf_to(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let (Some(source), Some(plans)) = (self.pdf.source.clone(), self.pdf.approvals()) else {
            self.fail("所有页面处理成功并逐页复核后才能导出", cx);
            return;
        };
        if !path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
        {
            self.fail("文件名需要以 .pdf 结尾", cx);
            return;
        }
        self.task(
            "正在重建并验证 PDF",
            w,
            cx,
            move |_, _, job| {
                let clock = Instant::now();
                let bytes = source
                    .export(&path, &plans, |done, count| {
                        job.update(done, count);
                        !job.cancelled()
                    })
                    .map_err(pdf_error)?;
                Ok((bytes, clock.elapsed().as_millis()))
            },
            |s, res, _, cx| match res {
                Ok((bytes, ms)) => s.say(
                    format!(
                        "已导出图片型 PDF  ·  {:.1} MB  ·  {:.1} 秒，原文件未修改",
                        bytes as f64 / 1e6,
                        ms as f64 / 1000.
                    ),
                    cx,
                ),
                Err(m) => s.fail(m, cx),
            },
        )
    }
}
