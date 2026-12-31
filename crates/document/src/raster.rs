use anyhow::{Context, Result, bail, ensure};
use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, Limits, RgbImage,
    codecs::{
        jpeg::JpegDecoder,
        png::{PngDecoder, PngEncoder},
    },
};
use serde::Serialize;
use std::{fs, io::Cursor, path::Path};

pub const INK: [u8; 3] = [25, 35, 44];
// Per-file decoded pixel budget. Cap both axes before allocating.
pub const PIXELS: u64 = 24_000_000;
pub const FILE_BYTES: u64 = 64 << 20;

pub fn read(path: &Path) -> Result<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    let input = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    read_file(input)
}

pub fn read_file(input: fs::File) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut data = Vec::new();
    let meta = input.metadata()?;
    ensure!(meta.is_file() && meta.len() <= FILE_BYTES, "FILE_LIMIT");
    input.take(FILE_BYTES + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= FILE_BYTES, "FILE_LIMIT");
    Ok(data)
}

pub fn dimensions(width: u32, height: u32) -> Result<()> {
    ensure!(
        width > 0
            && height > 0
            && width <= 16384
            && height <= 16384
            && u64::from(width) * u64::from(height) <= PIXELS,
        "PIXEL_LIMIT"
    );
    Ok(())
}

pub fn decode(data: &[u8]) -> Result<(RgbImage, u8)> {
    decode_inner(data, false)
}

pub fn decode_clipboard(data: &[u8]) -> Result<(RgbImage, u8)> {
    decode_inner(data, true)
}

fn decode_inner(data: &[u8], clipboard: bool) -> Result<(RgbImage, u8)> {
    ensure!(data.len() as u64 <= FILE_BYTES, "FILE_LIMIT");
    let mut limits = Limits::default();
    limits.max_alloc = Some(PIXELS * 8);
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    let cursor = Cursor::new(data);
    let mut decoder: Box<dyn ImageDecoder + '_> = match image::guess_format(data)? {
        ImageFormat::Png => {
            let png = PngDecoder::with_limits(cursor, limits)?;
            ensure!(!png.is_apng()?, "ANIMATION_REJECTED");
            Box::new(png)
        }
        ImageFormat::Jpeg => {
            let mut jpeg = JpegDecoder::new(cursor)?;
            jpeg.set_limits(limits)?;
            Box::new(jpeg)
        }
        ImageFormat::Tiff if clipboard => {
            let check = tiff::decoder::Decoder::new(cursor.clone())?;
            ensure!(!check.more_images(), "ANIMATION_REJECTED");
            drop(check);
            let mut tiff = image::codecs::tiff::TiffDecoder::new(cursor)?;
            tiff.set_limits(limits)?;
            Box::new(tiff)
        }
        _ => bail!("FORMAT_REJECTED"),
    };
    let (w, h) = decoder.dimensions();
    dimensions(w, h)?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    // Flatten alpha against white before OCR, including hidden RGB under fully transparent pixels.
    if image.color().has_alpha() {
        let mut rgba = image.into_rgba8();
        for p in rgba.pixels_mut() {
            let a = u32::from(p[3]);
            for c in &mut p.0[..3] {
                *c = ((u32::from(*c) * a + 255 * (255 - a) + 127) / 255) as u8;
            }
            p[3] = 255;
        }
        image = DynamicImage::ImageRgba8(rgba);
    }
    Ok((image.into_rgb8(), orientation.to_exif()))
}

pub fn png(image: &RgbImage) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    PngEncoder::new(&mut data).write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(data)
}

#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Rect {
    pub fn normalized([x0, y0, x1, y1]: [f64; 4], (w, h): (u32, u32)) -> Result<Self> {
        ensure!(
            [x0, y0, x1, y1].iter().all(|v| v.is_finite()) && x1 > x0 && y1 > y0,
            "INVALID_RECT"
        );
        let x = |v: f64| v.clamp(0.0, 1.0) * f64::from(w);
        let y = |v: f64| v.clamp(0.0, 1.0) * f64::from(h);
        let r = Self {
            x0: x(x0).floor() as u32,
            y0: y(y0).floor() as u32,
            x1: x(x1).ceil() as u32,
            y1: y(y1).ceil() as u32,
        };
        ensure!(r.x0 < r.x1 && r.y0 < r.y1, "EMPTY_RECT");
        Ok(r)
    }

    pub fn expand(self, pad: u32, (w, h): (u32, u32)) -> Self {
        Self {
            x0: self.x0.saturating_sub(pad),
            y0: self.y0.saturating_sub(pad),
            x1: self.x1.saturating_add(pad).min(w),
            y1: self.y1.saturating_add(pad).min(h),
        }
    }
    pub fn valid(self, (w, h): (u32, u32)) -> bool {
        self.x0 < self.x1 && self.y0 < self.y1 && self.x1 <= w && self.y1 <= h
    }
    pub fn width(self) -> u32 {
        self.x1 - self.x0
    }
    pub fn height(self) -> u32 {
        self.y1 - self.y0
    }

    pub fn contains(self, x: u32, y: u32) -> bool {
        self.x0 <= x && x < self.x1 && self.y0 <= y && y < self.y1
    }
}

/// Partition the union into disjoint strips. Thousands of overlapping boxes
/// cannot trigger a full page rewrite (or coverage check) per rectangle.
pub(crate) fn visit_covered(
    size: (u32, u32),
    regions: &[Rect],
    mut visit: impl FnMut(Rect) -> Result<()>,
) -> Result<()> {
    ensure!(regions.iter().all(|r| r.valid(size)), "BAD_BOUNDS");
    let mut sorted = regions.to_owned();
    sorted.sort_unstable_by_key(|r| (r.x0, r.x1));
    let mut edges = regions
        .iter()
        .flat_map(|r| [r.y0, r.y1])
        .collect::<Vec<_>>();
    edges.sort_unstable();
    edges.dedup();
    for ys in edges.windows(2) {
        let (y0, y1) = (ys[0], ys[1]);
        let mut span: Option<Rect> = None;
        for r in sorted.iter().filter(|r| r.y0 <= y0 && r.y1 >= y1) {
            if let Some(current) = span.as_mut() {
                if r.x0 <= current.x1 {
                    current.x1 = current.x1.max(r.x1);
                    continue;
                }
                visit(*current)?;
            }
            span = Some(Rect {
                x0: r.x0,
                x1: r.x1,
                y0,
                y1,
            });
        }
        if let Some(last) = span {
            visit(last)?
        }
    }
    Ok(())
}

pub fn cover(image: &mut RgbImage, regions: &[Rect]) -> Result<()> {
    visit_covered(image.dimensions(), regions, |r| {
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                image.put_pixel(x, y, image::Rgb(INK))
            }
        }
        Ok(())
    })
}

// Write to a private file on the destination volume. Never truncate an input or existing result.
pub fn publish(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut tmp =
        privacy_redaction::storage::new_export(path.parent().context("BAD_PATH")?, false)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow::anyhow!("DESTINATION_EXISTS")
        } else {
            anyhow::anyhow!("PUBLISH_FAILED")
        }
    })?;
    Ok(())
}
