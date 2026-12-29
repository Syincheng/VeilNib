use crate::{
    RgbImage,
    raster::{Rect, cover},
};
use anyhow::{Context, Result, ensure};
use privacy_redaction::SensitiveKind;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

// Bounds the cost of repeated edits and of deliberately overlapping full-page rectangles.
const MAX_MARKS: usize = 4096;
const HISTORY: usize = 128;

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Mark {
    pub rect: Rect,
    pub kind: Option<SensitiveKind>,
    pub line: Option<usize>,
    pub confidence: Option<f32>,
    pub fallback: bool,
    pub edited: bool,
}
impl Mark {
    pub fn manual(rect: Rect) -> Self {
        Self {
            rect,
            kind: None,
            line: None,
            confidence: None,
            fallback: false,
            edited: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Default)]
pub struct Scan {
    pub page: usize,
    pub engine: &'static str,
    pub lines: usize,
    pub lowest: Option<f32>,
    pub uncertain: usize,
    pub unread: usize,
    pub ocr_ms: u64,
    pub inference_ms: u64,
}

#[derive(Clone, Copy)]
struct Change {
    index: usize,
    before: Option<Mark>,
    after: Option<Mark>,
}

pub struct PageReview {
    fingerprint: [u8; 32],
    size: (u32, u32),
    scan: Scan,
    marks: Vec<Mark>,
    past: VecDeque<Change>,
    future: Vec<Change>,
    confirmed: bool,
}

/// Immutable proof for a single rendered page, obtained only via an explicit review.
#[derive(Clone)]
pub struct Approval {
    fingerprint: [u8; 32],
    size: (u32, u32),
    page: usize,
    regions: Vec<Rect>,
}
impl Approval {
    pub fn page(&self) -> usize {
        self.page
    }
    pub fn regions(&self) -> &[Rect] {
        &self.regions
    }
    pub fn apply(&self, page: usize, rgb: &mut RgbImage) -> Result<()> {
        ensure!(
            page == self.page
                && self.size == rgb.dimensions()
                && self.fingerprint == fingerprint(rgb),
            "PAGE_CHANGED"
        );
        cover(rgb, &self.regions)
    }
}
pub fn fingerprint(rgb: &RgbImage) -> [u8; 32] {
    Sha256::digest(rgb.as_raw()).into()
}

impl PageReview {
    pub(crate) fn new(rgb: &RgbImage, scan: Scan, marks: Vec<Mark>) -> Result<Self> {
        let size = rgb.dimensions();
        crate::raster::dimensions(size.0, size.1)?;
        ensure!(
            marks.len() <= MAX_MARKS && marks.iter().all(|m| m.rect.valid(size)),
            "OCR_BOUNDS"
        );
        Ok(Self {
            fingerprint: fingerprint(rgb),
            size,
            scan,
            marks,
            past: VecDeque::new(),
            future: Vec::new(),
            confirmed: false,
        })
    }

    pub fn matches(&self, image: &RgbImage) -> bool {
        self.size == image.dimensions() && self.fingerprint == fingerprint(image)
    }
    pub fn pixel_digest(&self) -> [u8; 32] {
        self.fingerprint
    }
    pub fn size(&self) -> (u32, u32) {
        self.size
    }
    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }
    pub fn scan(&self) -> Scan {
        self.scan
    }
    pub fn confirmed(&self) -> bool {
        self.confirmed
    }
    pub fn confirm(&mut self, value: bool) {
        self.confirmed = value
    }
    pub fn approve(&self) -> Result<Approval> {
        ensure!(self.confirmed, "REVIEW_REQUIRED");
        Ok(Approval {
            fingerprint: self.fingerprint,
            size: self.size,
            page: self.scan.page,
            regions: self.marks.iter().map(|m| m.rect).collect(),
        })
    }
    fn apply(&mut self, index: usize, from: Option<Mark>, to: Option<Mark>) {
        if from.is_some() {
            self.marks.remove(index);
        }
        if let Some(mark) = to {
            self.marks.insert(index, mark)
        }
        self.confirmed = false;
    }
    fn record(&mut self, index: usize, before: Option<Mark>, after: Option<Mark>) -> Result<()> {
        if let Some(new) = after {
            ensure!(new.rect.valid(self.size), "BAD_BOUNDS")
        }
        self.apply(index, before, after);
        self.future.clear();
        if self.past.len() >= HISTORY {
            self.past.pop_front();
        }
        self.past.push_back(Change {
            index,
            before,
            after,
        });
        Ok(())
    }
    pub fn add(&mut self, rect: Rect) -> Result<usize> {
        ensure!(self.marks.len() < MAX_MARKS, "REGION_LIMIT");
        let index = self.marks.len();
        self.record(index, None, Some(Mark::manual(rect)))?;
        Ok(index)
    }
    pub fn adjust(&mut self, i: usize, rect: Rect) -> Result<()> {
        let m = *self.marks.get(i).context("MISSING_MARK")?;
        if m.rect == rect {
            return Ok(());
        }
        self.record(
            i,
            Some(m),
            Some(Mark {
                rect,
                edited: true,
                ..m
            }),
        )
    }
    pub fn remove(&mut self, i: usize) -> Result<()> {
        let m = *self.marks.get(i).context("MISSING_MARK")?;
        self.record(i, Some(m), None)
    }
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
    pub fn undo(&mut self) -> Option<usize> {
        let edit = self.past.pop_back()?;
        self.apply(edit.index, edit.after, edit.before);
        self.future.push(edit);
        edit.before.map(|_| edit.index)
    }
    pub fn redo(&mut self) -> Option<usize> {
        let edit = self.future.pop()?;
        self.apply(edit.index, edit.before, edit.after);
        self.past.push_back(edit);
        edit.after.map(|_| edit.index)
    }
}
