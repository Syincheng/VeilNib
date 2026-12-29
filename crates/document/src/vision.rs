use crate::raster::Rect;
use anyhow::{Context, Result, ensure};
use objc2::{AnyThread, rc::Retained};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSRange, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizedText, VNRequest,
    VNRequestTextRecognitionLevel,
};
use serde::Serialize;

pub struct Sheet {
    pub text: String,
    pub lines: Vec<Line>,
    pub unread: usize,
    pub size: (u32, u32),
}

#[derive(Serialize)]
pub struct Line {
    pub start: usize,
    pub end: usize,
    pub confidence: f32,
    pub rect: Rect,
    #[serde(skip)]
    source: Option<Retained<VNRecognizedText>>,
}

#[derive(Serialize)]
pub struct HitBox {
    pub line: usize,
    pub region: Rect,
    pub fallback: bool,
}

fn convert(b: CGRect, size: (u32, u32)) -> Result<Rect> {
    // Vision is lower-left, normalized. Rust RGB rows begin at the upper-left.
    let (x, y) = (b.origin.x, b.origin.y);
    Rect::normalized(
        [x, 1.0 - y - b.size.height, x + b.size.width, 1.0 - y],
        size,
    )
}

fn utf16_range(s: &str, a: usize, b: usize) -> Result<NSRange> {
    let prefix = s.get(..a).context("RANGE_START")?;
    let value = s.get(a..b).context("RANGE_END")?;
    ensure!(!value.is_empty(), "RANGE_EMPTY");
    Ok(NSRange::new(
        prefix.encode_utf16().count(),
        value.encode_utf16().count(),
    ))
}

impl Drop for Sheet {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.text.zeroize();
    }
}

impl Sheet {
    /// Detectors without reliable character boxes explicitly report line fallback.
    pub fn from_blocks(blocks: Vec<(String, Rect, f32)>, size: (u32, u32)) -> Result<Self> {
        let mut sheet = Self {
            text: String::new(),
            lines: Vec::new(),
            unread: 0,
            size,
        };
        for (text, rect, confidence) in blocks {
            ensure!(
                rect.valid(size)
                    && !text.is_empty()
                    && !text.contains(['\r', '\n'])
                    && (0.0..=1.0).contains(&confidence),
                "OCR_BLOCK"
            );
            if !sheet.lines.is_empty() {
                sheet.text.push('\n')
            }
            let start = sheet.text.len();
            sheet.text.push_str(&text);
            sheet.lines.push(Line {
                start,
                end: sheet.text.len(),
                confidence,
                rect,
                source: None,
            });
        }
        Ok(sheet)
    }
    /// Preserve the primary reading order. Supplement only spatially disjoint
    /// observations. Recompute every UTF-8 boundary after inserting a line.
    pub fn supplement(&mut self, mut alternate: Self) -> Result<usize> {
        ensure!(self.size == alternate.size, "OCR_SIZE");
        let mut added = 0;
        for mut line in alternate.lines.drain(..) {
            let r = line.rect;
            if self.lines.iter().any(|l| {
                let b = l.rect;
                b.x0 < r.x1 && r.x0 < b.x1 && b.y0 < r.y1 && r.y0 < b.y1
            }) {
                continue;
            }
            let index = self
                .lines
                .iter()
                .position(|l| {
                    let b = l.rect;
                    b.y0 >= r.y1 || (b.y1 > r.y0 && b.x0 >= r.x1)
                })
                .unwrap_or(self.lines.len());
            let value = &alternate.text[line.start..line.end];
            let n = value.len() + 1;
            if index == self.lines.len() {
                if index != 0 {
                    self.text.push('\n')
                }
                line.start = self.text.len();
                self.text.push_str(value);
            } else {
                line.start = self.lines[index].start;
                self.text.insert(line.start, '\n');
                self.text.insert_str(line.start, value);
                for l in &mut self.lines[index..] {
                    l.start += n;
                    l.end += n
                }
            }
            line.end = line.start + value.len();
            self.lines.insert(index, line);
            added += 1;
        }
        Ok(added)
    }

    pub fn recognize(png: &[u8], size: (u32, u32)) -> Result<Self> {
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        request.setUsesLanguageCorrection(false);
        request.setAutomaticallyDetectsLanguage(false);
        // SAFETY: synchronous, same-thread use of an initialized Vision request.
        let available = unsafe { request.supportedRecognitionLanguagesAndReturnError() }
            .map_err(|_| anyhow::anyhow!("VISION_LANGUAGES"))?;
        let languages = [NSString::from_str("zh-Hans"), NSString::from_str("en-US")];
        ensure!(
            languages.iter().all(|lang| available.containsObject(lang)),
            "VISION_LANGUAGE_UNSUPPORTED"
        );
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&languages));
        let data = NSData::with_bytes(png);
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &NSDictionary::new(),
        );
        let requests = NSArray::<VNRequest>::from_slice(&[&request]);
        handler
            .performRequests_error(&requests)
            .map_err(|_| anyhow::anyhow!("VISION_RECOGNIZE"))?;
        let observations = request.results().context("VISION_NO_RESULT")?;
        let mut text = String::new();
        let mut lines = vec![];
        for observation in observations.iter() {
            let source = observation
                .topCandidates(1)
                .firstObject()
                .context("VISION_NO_CANDIDATE")?;
            let s = source.string().to_string();
            ensure!(!s.is_empty(), "VISION_EMPTY_LINE");
            if !lines.is_empty() {
                text.push('\n')
            }
            let start = text.len();
            text.push_str(&s);
            // SAFETY: observation is retained for the duration of this method.
            let rect = convert(unsafe { observation.boundingBox() }, size)?;
            let confidence = source.confidence();
            ensure!(confidence.is_finite(), "VISION_CONFIDENCE");
            lines.push(Line {
                start,
                end: text.len(),
                confidence,
                rect,
                source: Some(source),
            });
        }
        Ok(Self {
            text,
            lines,
            unread: 0,
            size,
        })
    }

    pub fn locate(&self, start: usize, end: usize, pad: u32) -> Result<Vec<HitBox>> {
        ensure!(
            start < end && self.text.get(start..end).is_some(),
            "VISION_INVALID_SPAN"
        );
        let mut boxes = vec![];
        let first = self.lines.partition_point(|l| l.end <= start);
        for (i, line) in self
            .lines
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, l)| l.start < end)
        {
            let (a, b) = (start.max(line.start), end.min(line.end));
            if a >= b {
                continue;
            }
            let original = &self.text[line.start..line.end];
            let range = utf16_range(original, a - line.start, b - line.start)?;
            // SAFETY: the UTF-16 range is computed from the unmodified candidate,
            // without splitting a Unicode scalar. No raw text is persisted.
            let detail = line
                .source
                .as_ref()
                .and_then(|source| unsafe { source.boundingBoxForRange_error(range) }.ok())
                .and_then(|obs| convert(unsafe { obs.boundingBox() }, self.size).ok());
            let fallback = detail.is_none();
            let region = detail.unwrap_or(line.rect).expand(pad, self.size);
            boxes.push(HitBox {
                line: i,
                region,
                fallback,
            });
        }
        ensure!(!boxes.is_empty(), "VISION_UNLOCATABLE");
        Ok(boxes)
    }
}
