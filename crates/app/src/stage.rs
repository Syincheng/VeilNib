//! A shared image/PDF viewport. Only this module converts screen coordinates into pixels.
use gpui::{
    Bounds, Pixels, Point, RenderImage, UniformListScrollHandle, Window, fill, point, px, rgb, size,
};
use privacy_document::{Frame, PageReview, Rect, RgbImage, RgbaImage, imageops};
use std::{cell::Cell, rc::Rc, sync::Arc};

pub fn texture(image: &RgbImage, limit: u32) -> Arc<RenderImage> {
    let longest = image.width().max(image.height());
    let small;
    let image = if longest > limit {
        let fit = |v: u32| (v * limit / longest).max(1);
        small = imageops::thumbnail(image, fit(image.width()), fit(image.height()));
        &small
    } else {
        image
    };
    let mut raw = RgbaImage::new(image.width(), image.height());
    for (to, pixel) in raw.pixels_mut().zip(image.pixels()) {
        let [r, g, b] = pixel.0;
        to.0 = [b, g, r, 255]; // GPUI Metal expects premultiplied BGRA.
    }
    Arc::new(RenderImage::new([Frame::new(raw)]))
}

type XY = [f32; 2];
fn pair(p: Point<Pixels>) -> XY {
    [p.x.into(), p.y.into()]
}
fn bounds([x, y]: XY, [w, h]: XY) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

#[derive(Default, Clone, Copy)]
pub struct Viewport {
    pub origin: XY,
    pub extent: XY,

    shift: XY,
    pub scale: f32,
}
impl Viewport {
    fn project(bounds: Bounds<Pixels>, dim: (u32, u32), zoom: f32, shift: XY) -> Self {
        let [x, y] = pair(bounds.origin);
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let scale =
            (((w - 44.).max(1.) / dim.0 as f32).min((h - 44.).max(1.) / dim.1 as f32)) * zoom;
        let extent = [scale * dim.0 as f32, scale * dim.1 as f32];
        let restrict = |v: f32, content: f32, available: f32| {
            let max = ((content - available) * 0.5 + 22.).max(0.);
            v.clamp(-max, max)
        };
        let shift = [
            restrict(shift[0], extent[0], w),
            restrict(shift[1], extent[1], h),
        ];
        Self {
            origin: [
                x + (w - extent[0]) / 2. + shift[0],
                y + (h - extent[1]) / 2. + shift[1],
            ],
            extent,
            shift,
            scale,
        }
    }
    fn pixel(&self, [x, y]: XY) -> XY {
        [
            (x - self.origin[0]) / self.scale,
            (y - self.origin[1]) / self.scale,
        ]
    }
    fn screen(&self, x: u32, y: u32) -> XY {
        [
            self.origin[0] + x as f32 * self.scale,
            self.origin[1] + y as f32 * self.scale,
        ]
    }
    fn rect(&self, r: Rect) -> Bounds<Pixels> {
        bounds(
            self.screen(r.x0, r.y0),
            [
                r.width() as f32 * self.scale,
                r.height() as f32 * self.scale,
            ],
        )
    }
}
#[derive(Clone, Copy)]
enum Tool {
    Pan { offset: XY },
    Sketch,
    Move { rect: Rect, index: usize },
    Resize { anchor: XY, index: usize },
}
#[derive(Clone, Copy)]
struct Drag {
    tool: Tool,
    start: XY,
    draft: Option<Rect>,
}

pub struct Stage {
    pub preview: Option<Arc<RenderImage>>,
    pub page: Option<PageReview>,
    pub selected: Option<usize>,
    pub pan: bool,
    pub original: bool,
    pub viewport: Rc<Cell<Viewport>>,
    pub displayed: Rc<Cell<bool>>,
    pub list: UniformListScrollHandle,
    zoom: f32,
    shift: XY,
    drag: Option<Drag>,
}
impl Default for Stage {
    fn default() -> Self {
        Self {
            preview: None,
            page: None,
            selected: None,
            pan: false,
            original: false,
            viewport: Default::default(),
            displayed: Default::default(),
            list: Default::default(),
            zoom: 1.,
            shift: [0., 0.],
            drag: None,
        }
    }
}
#[derive(Clone, Copy)]
pub enum Edit {
    Undo,
    Redo,
    Delete,
    Move(i32, i32),
    Fit,
    Zoom(f32),
    Pan,
    Draw,
    Compare,
    Escape,
}

pub fn translated(rect: Rect, dx: i32, dy: i32, dim: (u32, u32)) -> Rect {
    let x0 = rect.x0.saturating_add_signed(dx).min(dim.0 - rect.width());
    let y0 = rect.y0.saturating_add_signed(dy).min(dim.1 - rect.height());
    Rect {
        x0,
        y0,
        x1: x0 + rect.width(),
        y1: y0 + rect.height(),
    }
}

impl Stage {
    pub fn release(&mut self, w: &mut Window) {
        if let Some(previous) = self.preview.take() {
            let _ = w.drop_image(previous);
        }
        *self = Self::default()
    }
    pub fn set(&mut self, image: Arc<RenderImage>, page: PageReview, w: &mut Window) {
        self.release(w);
        self.preview = Some(image);
        self.page = Some(page);
    }
    pub fn hide(&mut self) {
        self.original = false;
        self.drag = None;
    }
    pub fn count(&self) -> usize {
        self.page.as_ref().map_or(0, |p| p.marks().len())
    }
    pub fn confirmed(&self) -> bool {
        self.page.as_ref().is_some_and(PageReview::confirmed)
    }
    pub fn dirty(&self) -> bool {
        self.drag.is_some()
    }
    pub fn select(&mut self, index: usize) {
        let Some(p) = self.page.as_ref() else { return };
        let Some(mark) = p.marks().get(index) else {
            return;
        };
        self.selected = Some(index);
        let v = self.viewport.get();
        let r = mark.rect;
        let mid = [(r.x0 + r.x1) as f32 / 2., (r.y0 + r.y1) as f32 / 2.];
        let (w, h) = p.size();
        self.shift = [
            (w as f32 / 2. - mid[0]) * v.scale,
            (h as f32 / 2. - mid[1]) * v.scale,
        ];
    }
    pub fn edit(&mut self, edit: Edit) {
        self.drag = None;
        let Some(page) = self.page.as_mut() else {
            return;
        };
        match edit {
            Edit::Undo => self.selected = page.undo(),
            Edit::Redo => self.selected = page.redo(),
            Edit::Delete => {
                if let Some(i) = self.selected.take() {
                    let _ = page.remove(i);
                }
            }
            Edit::Move(x, y) => {
                if let Some(i) = self.selected
                    && let Some(mark) = page.marks().get(i)
                {
                    let rect = translated(mark.rect, x, y, page.size());
                    let _ = page.adjust(i, rect);
                }
            }
            Edit::Zoom(factor) => {
                let next = (self.zoom * factor).clamp(0.5, 12.);
                self.shift = self.viewport.get().shift.map(|v| v * next / self.zoom);
                self.zoom = next;
            }
            Edit::Fit => {
                self.zoom = 1.;
                self.shift = [0., 0.]
            }
            Edit::Pan => self.pan = true,
            Edit::Draw => self.pan = false,
            Edit::Compare => self.original = !self.original,
            Edit::Escape => {
                self.selected = None;
                self.original = false;
                self.pan = false
            }
        }
    }
    pub fn scroll(&mut self, delta: Point<Pixels>) {
        if self.dirty() {
            return;
        }
        let v = self.viewport.get();
        let [dx, dy] = pair(delta);
        self.shift = [v.shift[0] + dx, v.shift[1] + dy];
    }
    pub fn begin(&mut self, at: Point<Pixels>, force_new: bool) {
        let Some(p) = self.page.as_ref() else { return };
        let v = self.viewport.get();
        if v.scale <= 0. {
            return;
        }
        let start = pair(at);
        let [x, y] = v.pixel(start);
        let mut tool = Tool::Sketch;
        if self.pan {
            tool = Tool::Pan { offset: v.shift }
        } else {
            let mut hit = None;
            if !force_new {
                if let Some(i) = self.selected
                    && let Some(m) = p.marks().get(i)
                {
                    let r = m.rect;
                    for (a, b, c, d) in [
                        (r.x0, r.y0, r.x1, r.y1),
                        (r.x1, r.y1, r.x0, r.y0),
                        (r.x0, r.y1, r.x1, r.y0),
                        (r.x1, r.y0, r.x0, r.y1),
                    ] {
                        if (a as f32 - x).abs() * v.scale <= 8.
                            && (b as f32 - y).abs() * v.scale <= 8.
                        {
                            hit = Some(i);
                            tool = Tool::Resize {
                                index: i,
                                anchor: [c as f32, d as f32],
                            };
                            break;
                        }
                    }
                }
                if hit.is_none()
                    && x >= 0.
                    && y >= 0.
                    && let Some((index, m)) = p
                        .marks()
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, m)| m.rect.contains(x as u32, y as u32))
                {
                    hit = Some(index);
                    tool = Tool::Move {
                        rect: m.rect,
                        index,
                    }
                }
            }
            self.selected = hit;
            if let Some(i) = hit {
                self.list.scroll_to_item(i, gpui::ScrollStrategy::Center)
            }
            if hit.is_none()
                && (x < 0. || y < 0. || x >= p.size().0 as f32 || y >= p.size().1 as f32)
            {
                return;
            }
        }
        self.drag = Some(Drag {
            start,
            tool,
            draft: None,
        })
    }
    pub fn track(&mut self, at: Point<Pixels>) {
        let Some(mut drag) = self.drag else { return };
        let Some(p) = self.page.as_ref() else { return };
        let v = self.viewport.get();
        let here = pair(at);
        let dx = here[0] - drag.start[0];
        let dy = here[1] - drag.start[1];
        if let Tool::Pan { offset } = drag.tool {
            self.shift = [offset[0] + dx, offset[1] + dy];
            return;
        }
        if dx.abs().max(dy.abs()) < 2. {
            drag.draft = None;
            self.drag = Some(drag);
            return;
        }
        let (width, height) = p.size();
        let draft = match drag.tool {
            Tool::Move { rect, .. } => Some(translated(
                rect,
                (dx / v.scale).round() as i32,
                (dy / v.scale).round() as i32,
                p.size(),
            )),
            Tool::Pan { .. } => None,
            Tool::Sketch | Tool::Resize { .. } => {
                let [a, b] = if let Tool::Resize { anchor, .. } = drag.tool {
                    anchor
                } else {
                    v.pixel(drag.start)
                };
                let [x, y] = v.pixel(here);
                let r = Rect {
                    x0: a.min(x).floor().max(0.) as u32,
                    y0: b.min(y).floor().max(0.) as u32,
                    x1: (a.max(x).ceil() as u32).min(width),
                    y1: (b.max(y).ceil() as u32).min(height),
                };
                r.valid(p.size()).then_some(r)
            }
        };
        drag.draft = draft;
        self.drag = Some(drag)
    }
    pub fn finish(&mut self, at: Point<Pixels>) -> bool {
        self.track(at);
        let Some(Drag {
            tool,
            draft: Some(r),
            ..
        }) = self.drag.take()
        else {
            return true;
        };
        let Some(p) = self.page.as_mut() else {
            return false;
        };
        self.original = false;
        match tool {
            Tool::Move { index, .. } | Tool::Resize { index, .. } => p.adjust(index, r).is_ok(),
            Tool::Sketch => {
                let Ok(i) = p.add(r.expand(1, p.size())) else {
                    return false;
                };
                self.selected = Some(i);
                self.list.scroll_to_item(i, gpui::ScrollStrategy::Center);
                true
            }
            Tool::Pan { .. } => true,
        }
    }

    pub fn canvas(&self) -> impl gpui::IntoElement + use<> {
        use gpui::{Styled, canvas};
        let (dim, mut rects) = self
            .page
            .as_ref()
            .map(|p| {
                (
                    p.size(),
                    p.marks().iter().map(|m| m.rect).collect::<Vec<_>>(),
                )
            })
            .unwrap_or(((1, 1), vec![]));
        let mut selected = self.selected;
        if let Some(Drag {
            tool,
            draft: Some(draft),
            ..
        }) = self.drag
        {
            match tool {
                Tool::Move { index, .. } | Tool::Resize { index, .. } => rects[index] = draft,
                Tool::Sketch => {
                    selected = Some(rects.len());
                    rects.push(draft)
                }
                Tool::Pan { .. } => (),
            }
        }
        let frame = self.preview.clone();
        let pos = self.viewport.clone();
        let displayed = self.displayed.clone();
        let (zoom, offset, original) = (self.zoom, self.shift, self.original);
        canvas(
            |_, _, _| (),
            move |area, _, w, _| {
                let Some(image) = frame else { return };
                let v = Viewport::project(area, dim, zoom, offset);
                pos.set(v);
                let base = bounds(v.origin, v.extent);
                let shown = w
                    .paint_image(base, Default::default(), image, 0, false)
                    .is_ok();
                displayed.set(shown);
                if !shown {
                    return;
                }
                if !original {
                    for r in &rects {
                        w.paint_quad(fill(v.rect(*r), rgb(0x19232c)))
                    }
                }
                let Some(i) = selected else { return };
                let Some(r) = rects.get(i) else { return };
                let tint = rgb(0x37b197);
                w.paint_quad(
                    fill(v.rect(*r), gpui::transparent_black())
                        .border_widths(px(2.))
                        .border_color(tint),
                );
                for x in [r.x0, r.x1] {
                    for y in [r.y0, r.y1] {
                        let [x, y] = v.screen(x, y);
                        w.paint_quad(
                            fill(bounds([x - 4., y - 4.], [8.; 2]), rgb(0xffffff))
                                .border_widths(px(1.5))
                                .border_color(tint)
                                .corner_radii(px(2.)),
                        );
                    }
                }
            },
        )
        .size_full()
    }
}
