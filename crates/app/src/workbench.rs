use crate::{
    Page, Studio,
    book::pdf_error,
    pictures::input_error,
    runtime::Job,
    settings::{Outcome, TextLimit},
    text_file,
    text_format::TextFormat,
};
use gpui::{
    App, Context, EntityInputHandler, PathPromptOptions, PromptLevel, SharedString, Window,
};
use privacy_document::{RgbImage, pdf::Source, raster};
use std::{
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};

enum Material {
    Text(SharedString, Option<TextFormat>),
    Image(RgbImage, u8),
    Pdf(Source),
}

fn read(path: &Path, limit: TextLimit, dpi: u32, job: &Job) -> Outcome<Material> {
    const ERROR: &str = "无法读取文件，请检查文件及读取权限";
    job.check()?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| ERROR)?;
    if !file.metadata().map_err(|_| ERROR)?.is_file() {
        return Err("请选择普通文件");
    }
    let mut header = Vec::with_capacity(8);
    file.by_ref()
        .take(8)
        .read_to_end(&mut header)
        .map_err(|_| ERROR)?;
    file.seek(SeekFrom::Start(0)).map_err(|_| ERROR)?;
    if header.starts_with(b"%PDF-") {
        let bytes = raster::read_file(file).map_err(pdf_error)?;
        return Source::from_bytes(bytes, dpi)
            .map(Material::Pdf)
            .map_err(pdf_error);
    }
    if header.starts_with(b"\x89PNG\r\n\x1a\n") || header.starts_with(b"\xff\xd8") {
        let bytes = raster::read_file(file).map_err(input_error)?;
        let (rgb, orientation) = raster::decode(&bytes).map_err(input_error)?;
        return Ok(Material::Image(rgb, orientation));
    }
    text_file::read(file, limit, job)
        .map(|value| Material::Text(SharedString::from(value), TextFormat::for_path(path)))
}

impl Studio {
    pub(super) fn material_label(&self, cx: &App) -> Option<&'static str> {
        if self.page == Page::Text
            && self.material_name.is_none()
            && self.text.editor.read(cx).text().len() == 0
        {
            return None;
        }
        self.page.material_name()
    }

    pub(super) fn choose_file(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.import_dialog {
            return;
        }
        self.import_dialog = true;
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("打开文件".into()),
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = response.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.import_dialog = false;
                if s.page.is_workbench()
                    && let Ok(Ok(Some(paths))) = result
                {
                    s.accept_paths(&paths, w, cx);
                }
                s.try_auto_text(w, cx);
            });
        })
        .detach();
    }

    pub(super) fn accept_paths(
        &mut self,
        paths: &[PathBuf],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || self.import_dialog {
            return;
        }
        let [path] = paths else {
            self.fail("一次只能打开一个文件", cx);
            return;
        };
        let path = path.clone();
        self.replace_material(w, cx, move |s, w, cx| {
            let limit = s.prefs.text_limit;
            let dpi = s.prefs.quality.dpi();
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            s.prepare_material(name, w, cx, move |job| read(&path, limit, dpi, job));
        });
    }

    pub(super) fn paste_material(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.import_dialog {
            return;
        }
        if (self.material != Page::Text || !self.board.has_text())
            && let Some(bytes) = self.board.image()
        {
            self.import_clipboard_image(bytes, w, cx);
        } else if let Some(value) = self.board.read() {
            if let Err(message) = self.prefs.text_limit.check(value.len()) {
                self.fail(message, cx);
                return;
            }
            if self.page == Page::Text && self.text.editing {
                self.text.editor.update(cx, |e, cx| {
                    e.replace_text_in_range(None, &value, w, cx);
                    e.focus(w, cx);
                });
            } else {
                self.replace_material(w, cx, move |s, w, cx| {
                    s.install_material(Material::Text(value.into(), None), None, w, cx);
                });
            }
        } else {
            self.fail("剪贴板中没有可导入的文本或静态图片", cx);
        }
    }

    pub(super) fn import_clipboard_image(
        &mut self,
        bytes: Vec<u8>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_material(w, cx, move |s, w, cx| {
            s.prepare_material(None, w, cx, move |_| {
                let (rgb, orientation) = raster::decode_clipboard(&bytes).map_err(input_error)?;
                Ok(Material::Image(rgb, orientation))
            });
        });
    }

    pub(super) fn new_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.replace_material(w, cx, |s, w, cx| {
            s.install_material(Material::Text("".into(), None), None, w, cx);
        });
    }

    pub(super) fn clear_material(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.import_dialog || self.material_label(cx).is_none() {
            return;
        }
        self.confirm_material_change(
            [
                "清除当前材料？",
                "当前材料及其脱敏和复核结果将被清除。",
                "清除",
            ],
            w,
            cx,
            |s, w, cx| s.install_material(Material::Text("".into(), None), None, w, cx),
        );
    }

    fn replace_material(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.busy() || self.import_dialog {
            return;
        }
        let needs_confirmation = match self.material {
            Page::Text => self.text.editor.read(cx).text().len() != 0,
            Page::Image => self
                .image
                .stage
                .page
                .as_ref()
                .is_some_and(|r| r.can_undo() || r.confirmed()),
            Page::Pdf => self.pdf.has_progress(),
            _ => false,
        };
        if !needs_confirmation {
            action(self, w, cx);
            return;
        }
        self.confirm_material_change(
            [
                "替换当前材料？",
                "新材料导入后会替换当前内容及复核结果。",
                "替换",
            ],
            w,
            cx,
            action,
        );
    }

    fn confirm_material_change(
        &mut self,
        [title, detail, confirm]: [&'static str; 3],
        w: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.import_dialog = true;
        let revision = self.text.revision;
        let response = w.prompt(
            PromptLevel::Warning,
            title,
            Some(detail),
            &[confirm, "取消"],
            cx,
        );
        cx.spawn_in(w, async move |this, cx| {
            let result = response.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.import_dialog = false;
                if matches!(result, Ok(0)) && s.page.is_workbench() && !s.busy() {
                    if s.text.revision == revision {
                        action(s, w, cx);
                    } else {
                        s.fail("原文已更改，请重新导入", cx);
                    }
                }
                s.try_auto_text(w, cx);
            });
        })
        .detach();
    }

    fn prepare_material(
        &mut self,
        name: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
        prepare: impl FnOnce(&Job) -> Outcome<Material> + Send + 'static,
    ) {
        let revision = self.text.revision;
        self.task(
            "正在导入材料",
            w,
            cx,
            move |_, _, job| {
                job.check()?;
                let material = prepare(job)?;
                job.check()?;
                Ok(material)
            },
            move |s, result, w, cx| match result {
                Ok(material) if s.text.revision == revision => {
                    s.install_material(material, name, w, cx)
                }
                Ok(_) => s.fail("导入期间原文已更改，请重新选择文件", cx),
                Err(message) => s.fail(message, cx),
            },
        );
    }

    fn install_material(
        &mut self,
        material: Material,
        name: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = match &material {
            Material::Text(..) => Page::Text,
            Material::Image(..) => Page::Image,
            Material::Pdf(..) => Page::Pdf,
        };
        self.text.cancel_auto();
        if self.material != page {
            match self.material {
                Page::Text => self.set_input("".into(), w, cx),
                Page::Image => self.image.clear(w),
                Page::Pdf => self.pdf.clear(w),
                _ => {}
            }
        }
        self.material = page;
        if self.page.is_workbench() {
            self.go(page, w, cx);
        }
        match material {
            Material::Text(value, format) => {
                self.set_input(value, w, cx);
                self.text.file_format = format;
            }
            Material::Image(rgb, orientation) => {
                self.read_picture(Arc::new(rgb), orientation, w, cx)
            }
            Material::Pdf(source) => self.read_pdf(Arc::new(source), w, cx),
        }
        self.material_name = name;
        cx.notify();
    }
}
