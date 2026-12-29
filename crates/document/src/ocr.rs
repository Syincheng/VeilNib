//! OCR results use source pixel coordinates even when a clearer copy was used for recognition.
use crate::{Mark, PageReview, RgbImage, raster, review::Scan, vision::Sheet};
use anyhow::{Result, ensure};
use image::imageops::{FilterType, resize};
use privacy_redaction::{
    Detection, DetectionSource as Source, SensitiveKind as Kind, SensitiveSpan, fuse,
};
use std::time::Instant;

pub trait Ocr {
    fn name(&self) -> &'static str;
    fn read(&mut self, image: &RgbImage) -> Result<Sheet>;
}

pub struct Vision;
impl Ocr for Vision {
    fn name(&self) -> &'static str {
        "Apple Vision"
    }
    fn read(&mut self, image: &RgbImage) -> Result<Sheet> {
        let size = image.dimensions();
        let scale = (1200 / size.0.max(size.1)).clamp(1, 4);
        let larger;
        let source = if scale > 1 {
            larger = resize(image, size.0 * scale, size.1 * scale, FilterType::Lanczos3);
            &larger
        } else {
            image
        };
        let mut primary = Sheet::recognize(&raster::png(source)?, size)?;
        if scale > 1 {
            // Smoothing can eliminate narrow strokes in a low-resolution scan.
            // A nearest-neighbor pass preserves them without modifying output pixels.
            let sharp = resize(image, size.0 * scale, size.1 * scale, FilterType::Nearest);
            let alternate = Sheet::recognize(&raster::png(&sharp)?, size)?;
            primary.supplement(alternate)?;
        }
        Ok(primary)
    }
}

// Two adjacent OCR observations can split an otherwise complete mobile number.
// Require whole digit-only runs, one valid prefix and an exact combined length.
// Keep the intervening newline in source coordinates so both lines get protected.
fn split_phones(sheet: &Sheet, found: &mut Vec<SensitiveSpan>) {
    for pair in sheet.lines.windows(2) {
        let [a, b] = pair else { continue };
        let left = &sheet.text[a.start..a.end];
        let right = &sheet.text[b.start..b.end];
        let mut digits = left.chars().chain(right.chars()).map(|v| match v {
            '０'..='９' => char::from(b'0' + (v as u32 - '０' as u32) as u8),
            v => v,
        });
        if digits.next() == Some('1')
            && matches!(digits.next(), Some('3'..='9'))
            && digits.clone().count() == 9
            && digits.all(|c| c.is_ascii_digit())
        {
            found.push(SensitiveSpan {
                start: a.start,
                end: b.end,
                kind: Kind::Phone,
                source: Source::Rule,
                confidence: None,
            });
        }
    }
}

pub fn analyze(
    image: &RgbImage,
    page: usize,
    ocr: &mut dyn Ocr,
    disabled: &[Kind],
    detect: impl FnOnce(&str) -> Result<Detection>,
) -> Result<PageReview> {
    raster::dimensions(image.width(), image.height())?;
    ensure!(page > 0, "PAGE_INDEX");
    let start = Instant::now();
    let sheet = ocr.read(image)?;
    let ocr_ms = start.elapsed().as_millis() as u64;
    ensure!(
        sheet.size == image.dimensions()
            && sheet.lines.len() <= 16384
            && sheet.text.len() <= privacy_redaction::MAX_BYTES,
        "OCR_LIMIT"
    );
    let mut scan = Scan {
        page,
        engine: ocr.name(),
        unread: sheet.unread,
        lines: sheet.lines.len(),
        lowest: sheet.lines.iter().map(|l| l.confidence).reduce(f32::min),
        ocr_ms,
        ..Default::default()
    };
    if sheet.lines.is_empty() {
        return PageReview::new(image, scan, vec![]);
    }
    let started = Instant::now();
    let detection = detect(&sheet.text)?;
    scan.inference_ms = started.elapsed().as_millis() as u64;
    scan.uncertain = detection.below_threshold.len();
    let mut candidates = detection.candidates;
    if !disabled.contains(&Kind::Phone) {
        split_phones(&sheet, &mut candidates)
    }
    let regions = fuse(&sheet.text, &candidates)?;
    let mut marks = Vec::new();
    for span in regions {
        for hit in sheet.locate(span.start, span.end, 0)? {
            let line = &sheet.lines[hit.line];
            let pad = image
                .width()
                .div_ceil(150)
                .max(line.rect.height().div_ceil(6));
            let rect = hit.region.expand(pad, sheet.size);
            marks.push(Mark {
                rect,
                kind: Some(span.kind),
                line: Some(hit.line + 1),
                confidence: Some(line.confidence),
                fallback: hit.fallback,
                edited: false,
            });
            ensure!(marks.len() <= 4096, "OCR_LIMIT");
        }
    }
    PageReview::new(image, scan, marks)
}
