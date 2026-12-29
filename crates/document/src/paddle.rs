//! Optional PP-OCRv6 small ONNX detector + recognizer. The model has no
//! reliable character extents, so every match protects its full line.
use crate::{Rect, RgbImage, imageops, ocr::Ocr, vision::Sheet};
use anyhow::{Context, Result, ensure};
use ort::{session::Session, value::Tensor};
use privacy_redaction::{
    InferenceRuntime,
    weights::{self, Package},
};
use serde::Deserialize;
use std::{fs, path::Path};

#[derive(Deserialize)]
struct Settings<T> {
    #[serde(rename = "PostProcess")]
    post: T,
}
#[derive(Deserialize)]
struct Db {
    thresh: f32,
    box_thresh: f32,
    max_candidates: usize,
    unclip_ratio: f64,
}
#[derive(Deserialize)]
struct Dictionary {
    character_dict: Vec<String>,
}

pub struct Paddle {
    detector: Session,
    reader: Session,
    alphabet: Vec<String>,
    db: Db,
}
impl Paddle {
    pub fn load(folder: &Path, lib: &Path, environment: &mut InferenceRuntime) -> Result<Self> {
        Package::Paddle.verify(folder)?;
        let config: Settings<Db> = serde_yaml::from_slice(&fs::read(folder.join("det.yml"))?)?;
        let recognition: Settings<Dictionary> =
            serde_yaml::from_slice(&fs::read(folder.join("rec.yml"))?)?;
        let mut alphabet = vec![String::new()];
        alphabet.extend(recognition.post.character_dict);
        alphabet.push(" ".to_string());
        ensure!(alphabet.len() == 18710, "PP_DICTIONARY");
        let runtime = environment.environment(lib)?;
        let detector = weights::cpu(&runtime, &folder.join("det.onnx"))?;
        let reader = weights::cpu(&runtime, &folder.join("rec.onnx"))?;
        for graph in [&detector, &reader] {
            ensure!(
                graph.inputs().len() == 1
                    && graph.inputs()[0].name() == "x"
                    && graph.outputs().len() == 1
                    && graph.outputs()[0].name() == "fetch_name_0",
                "PP_GRAPH"
            );
        }
        Ok(Self {
            detector,
            reader,
            alphabet,
            db: config.post,
        })
    }

    fn find(&mut self, image: &RgbImage) -> Result<Vec<Rect>> {
        let (w, h) = image.dimensions();
        let scale = (1920.0 / f64::from(w.max(h))).min(1.0);
        let grid = |x| ((f64::from(x) * scale / 32.).round() as u32).max(1) * 32;
        let (width, height) = (grid(w), grid(h));
        let input = imageops::resize(image, width, height, imageops::FilterType::Triangle);
        let pixels = normalized(&input, width, [0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
        let tensor = Tensor::from_array(([1usize, 3, height as usize, width as usize], pixels))?;
        let result = self.detector.run(ort::inputs![tensor])?;
        let (shape, data) = result[0].try_extract_tensor::<f32>()?;
        ensure!(
            shape[..] == [1, 1, i64::from(height), i64::from(width)]
                && data.iter().all(|n| n.is_finite()),
            "PP_DETECTION_MAP"
        );
        let mut boxes = components(
            &self.db,
            data,
            width as usize,
            height as usize,
            image.dimensions(),
        )?;
        reading_order(&mut boxes);
        Ok(boxes)
    }

    fn decode(&mut self, crop: &RgbImage) -> Result<(String, f32)> {
        let width = (48 * crop.width()).div_ceil(crop.height()).clamp(1, 3200);
        let stride = width.max(320);
        let pixels = imageops::resize(crop, width, 48, imageops::FilterType::Triangle);
        let input = normalized(&pixels, stride, [0.5; 3], [0.5; 3]);
        let tensor = Tensor::from_array(([1usize, 3, 48, stride as usize], input))?;
        let result = self.reader.run(ort::inputs![tensor])?;
        let (shape, data) = result[0].try_extract_tensor::<f32>()?;
        ensure!(
            shape.len() == 3
                && shape[0] == 1
                && shape[1] > 0
                && shape[2] as usize == self.alphabet.len(),
            "PP_CLASSES"
        );
        ctc(data, &self.alphabet)
    }
}
fn normalized(image: &RgbImage, stride: u32, mean: [f32; 3], std: [f32; 3]) -> Vec<f32> {
    let area = (image.height() * stride) as usize;
    let mut batch = vec![0.; area * 3];
    for (x, y, p) in image.enumerate_pixels() {
        let at = (x + y * stride) as usize;
        for c in 0..3 {
            batch[c * area + at] = (f32::from(p.0[2 - c]) / 255. - mean[c]) / std[c]
        }
    }
    batch
}

/// Collapse repeated CTC symbols, keeping repeats that are separated by the blank.
fn ctc(values: &[f32], dict: &[String]) -> Result<(String, f32)> {
    let mut text = String::new();
    let mut previous = 0;
    let mut sum = 0f64;
    let mut n = 0usize;
    for row in values.chunks_exact(dict.len()) {
        let (best, &prob) = row
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .context("EMPTY_CTC")?;
        ensure!(
            prob.is_finite() && (0.0..=1.0).contains(&prob),
            "PP_PROBABILITY"
        );
        if best != 0 && previous != best {
            text.push_str(&dict[best]);
            sum += f64::from(prob);
            n += 1
        }
        previous = best
    }
    Ok((text.trim().to_string(), (sum / n.max(1) as f64) as f32))
}

fn reading_order(boxes: &mut [Rect]) {
    boxes.sort_by_key(|r| (r.y0, r.x0));
    let mut first = 0;
    while first < boxes.len() {
        let base = boxes[first];
        let mut end = first + 1;
        while end < boxes.len() && boxes[end].y0 < (base.y0 + base.y1).div_ceil(2) {
            end += 1
        }
        boxes[first..end].sort_by_key(|r| r.x0);
        first = end;
    }
}

/// Extract connected text islands from the DB probability map. Confidence
/// and expansion come directly from the pinned detector configuration.
fn components(cfg: &Db, map: &[f32], w: usize, h: usize, size: (u32, u32)) -> Result<Vec<Rect>> {
    let mut lit = map.iter().map(|&x| x > cfg.thresh).collect::<Vec<_>>();
    let mut pending = vec![];
    let mut blocks = vec![];
    for seed in 0..lit.len() {
        if !lit[seed] {
            continue;
        }
        pending.push(seed);
        lit[seed] = false;
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        let (mut count, mut sum) = (0usize, 0f64);
        while let Some(index) = pending.pop() {
            let (x, y) = (index % w, index / w);
            x0 = x0.min(x);
            x1 = x1.max(x + 1);
            y0 = y0.min(y);
            y1 = y1.max(y + 1);
            count += 1;
            sum += f64::from(map[index]);
            for row in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for col in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let pos = col + w * row;
                    if lit[pos] {
                        lit[pos] = false;
                        pending.push(pos)
                    }
                }
            }
        }
        let (dx, dy) = (x1 - x0, y1 - y0);
        if dx.min(dy) < 3 || sum < f64::from(cfg.box_thresh) * count as f64 {
            continue;
        }
        let margin = cfg.unclip_ratio * (dx * dy) as f64 / (2 * (dx + dy)) as f64;
        let coord = |v: usize, edge: usize, pad: f64| (v as f64 + pad) / edge as f64;
        let rect = Rect::normalized(
            [
                coord(x0, w, -margin),
                coord(y0, h, -margin),
                coord(x1, w, margin),
                coord(y1, h, margin),
            ],
            size,
        )?;
        if rect.width().min(rect.height()) >= 2 {
            blocks.push(rect)
        }
        ensure!(blocks.len() <= cfg.max_candidates, "OCR_LIMIT");
    }
    Ok(blocks)
}

impl Paddle {
    fn recognize(&mut self, image: &RgbImage, stop: &dyn Fn() -> bool) -> Result<Sheet> {
        let boxes = self.find(image)?;
        let mut blocks = vec![];
        let mut unread = 0;
        let mut width_budget = 0usize;
        for rect in boxes {
            ensure!(!stop(), "CANCELLED");
            let crop =
                imageops::crop_imm(image, rect.x0, rect.y0, rect.width(), rect.height()).to_image();
            let view = if crop.height() > crop.width() {
                imageops::rotate90(&crop)
            } else {
                crop
            };
            let width = (48 * view.width()).div_ceil(view.height());
            width_budget += 2 * width.max(320) as usize;
            ensure!(width_budget <= 1 << 21 && width <= 3200, "OCR_LIMIT");
            let upright = self.decode(&view)?;
            ensure!(!stop(), "CANCELLED");
            let inverted = self.decode(&imageops::rotate180(&view))?;
            let (text, confidence) =
                if upright.0.is_empty() || (!inverted.0.is_empty() && inverted.1 > upright.1) {
                    inverted
                } else {
                    upright
                };
            if text.is_empty() {
                unread += 1;
                continue;
            }
            blocks.push((text, rect, confidence));
        }
        let mut sheet = Sheet::from_blocks(blocks, image.dimensions())?;
        sheet.unread = unread;
        Ok(sheet)
    }

    pub fn cancellable<'a>(&'a mut self, stop: &'a dyn Fn() -> bool) -> Running<'a> {
        Running { engine: self, stop }
    }
}
pub struct Running<'a> {
    engine: &'a mut Paddle,
    stop: &'a dyn Fn() -> bool,
}
impl Ocr for Running<'_> {
    fn name(&self) -> &'static str {
        "PP-OCRv6"
    }
    fn read(&mut self, image: &RgbImage) -> Result<Sheet> {
        self.engine.recognize(image, self.stop)
    }
}
impl Ocr for Paddle {
    fn name(&self) -> &'static str {
        "PP-OCRv6"
    }
    fn read(&mut self, image: &RgbImage) -> Result<Sheet> {
        self.recognize(image, &|| false)
    }
}
