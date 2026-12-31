//! PDFKit is an input renderer only. The writer never copies source PDF objects.
use crate::{Approval, raster};
use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use image::{DynamicImage, RgbImage, RgbaImage};
use objc2::{
    AnyThread,
    rc::{Retained, autoreleasepool},
};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo};
use objc2_foundation::{NSData, NSURL};
use objc2_pdf_kit::{PDFDisplayBox, PDFDocument, PDFPage};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};
use zeroize::Zeroizing;

const MAX_PAGES: usize = 256;
const MAX_OUTPUT: u64 = 512 << 20;

pub struct Render {
    pub rgb: RgbImage,
    pub size: [f64; 2],
    pub crop: [f64; 4],
    pub rotation: isize,
    pub annotations: usize,
}

pub fn render(page: &PDFPage, dpi: u32) -> Result<Render> {
    ensure!(matches!(dpi, 150 | 300 | 450), "PDF_DPI");
    let display = PDFDisplayBox::CropBox;
    // SAFETY: valid PDFKit page retained by the caller, accessed synchronously.
    let (bounds, rotation, annotations) = unsafe {
        page.setDisplaysAnnotations(true);
        (
            page.boundsForBox(display),
            page.rotation(),
            page.annotations().count(),
        )
    };
    let (w, h) = (bounds.size.width, bounds.size.height);
    ensure!(
        bounds.origin.x.is_finite()
            && bounds.origin.y.is_finite()
            && w.is_finite()
            && h.is_finite()
            && w > 0.
            && h > 0.,
        "PAGE_SIZE"
    );
    let size = match rotation {
        0 | 180 => [w, h],
        90 | 270 => [h, w],
        _ => bail!("PAGE_ROTATION"),
    };
    let pixels = size.map(|v| (v * f64::from(dpi) / 72.0).ceil() as u32);
    let [width, height] = pixels;
    raster::dimensions(width, height)?;
    let mut buf = vec![255u8; width as usize * height as usize * 4];
    let space = CGColorSpace::new_device_rgb().context("RGB_SPACE")?;
    {
        // SAFETY: the byte slice remains allocated and is not accessed by Rust
        // until the graphics context is released. Dimensions were budgeted above.
        let ctx = unsafe {
            CGBitmapContextCreate(
                buf.as_mut_ptr().cast(),
                width as usize,
                height as usize,
                8,
                width as usize * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }
        .context("BITMAP_CONTEXT")?;
        CGContext::scale_ctm(
            Some(&ctx),
            f64::from(width) / size[0],
            f64::from(height) / size[1],
        );
        // PDFKit accounts for the crop origin and rotation exactly once.
        unsafe { page.drawWithBox_toContext(display, &ctx) };
    }
    let rgba = RgbaImage::from_raw(width, height, buf).context("BITMAP_SIZE")?;
    let rgb = DynamicImage::ImageRgba8(rgba).into_rgb8();
    Ok(Render {
        rgb,
        size,
        crop: [bounds.origin.x, bounds.origin.y, w, h],
        rotation,
        annotations,
    })
}

/// Only the immutable source bytes cross thread boundaries. PDFKit objects and
/// autoreleased temporaries never leave a single operation.
pub struct Source {
    bytes: Zeroizing<Vec<u8>>,
    count: usize,
    dpi: u32,
}
pub struct Reader {
    doc: Retained<PDFDocument>,
    _data: Retained<NSData>,
    dpi: u32,
    count: usize,
}
impl Reader {
    fn parse(bytes: &[u8], dpi: u32) -> Result<Self> {
        ensure!(matches!(dpi, 150 | 300 | 450), "PDF_DPI");
        ensure!(
            bytes.starts_with(b"%PDF-") && bytes.len() as u64 <= raster::FILE_BYTES,
            "PDF_PARSE"
        );
        let data = NSData::with_bytes(bytes);
        // SAFETY: document is initialized with immutable data retained by this reader.
        let doc = unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &data) }
            .context("PDF_PARSE")?;
        let count = unsafe {
            ensure!(!doc.isEncrypted() && !doc.isLocked(), "PDF_LOCKED");
            doc.pageCount()
        };
        ensure!((1..=MAX_PAGES).contains(&count), "PDF_PAGE_COUNT");
        Ok(Self {
            doc,
            _data: data,
            dpi,
            count,
        })
    }
    pub fn page(&self, index: usize) -> Result<Render> {
        ensure!(index < self.count, "PDF_INDEX");
        autoreleasepool(|_| {
            // SAFETY: index is in bounds, no concurrent mutation of the document.
            let page = unsafe { self.doc.pageAtIndex(index) }.context("PAGE_MISSING")?;
            render(&page, self.dpi)
        })
    }
}
impl Source {
    pub fn load(path: &Path, dpi: u32) -> Result<Self> {
        Self::from_bytes(raster::read(path)?, dpi)
    }
    pub fn from_bytes(bytes: Vec<u8>, dpi: u32) -> Result<Self> {
        let bytes = Zeroizing::new(bytes);
        let count = autoreleasepool(|_| Reader::parse(&bytes, dpi).map(|r| r.count))?;
        Ok(Self { bytes, count, dpi })
    }
    pub fn count(&self) -> usize {
        self.count
    }
    pub fn dpi(&self) -> u32 {
        self.dpi
    }
    pub fn reader(&self) -> Result<Reader> {
        let reader = Reader::parse(&self.bytes, self.dpi)?;
        ensure!(reader.count == self.count, "PDF_CHANGED");
        Ok(reader)
    }
    pub fn export(
        &self,
        dest: &Path,
        approved: &[Approval],
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<u64> {
        ensure!(
            approved.len() == self.count
                && approved.iter().enumerate().all(|(i, p)| p.page() == i + 1),
            "REVIEW_REQUIRED"
        );
        ensure!(progress(0, self.count), "CANCELLED");
        ensure!(!dest.try_exists()?, "DESTINATION_EXISTS");
        let mut tmp =
            privacy_redaction::storage::new_export(dest.parent().context("BAD_PATH")?, true)?;
        let mut builder = Writer::new(tmp.as_file_mut(), self.count)?;
        let reader = self.reader()?;
        for (i, plan) in approved.iter().enumerate() {
            ensure!(progress(i, self.count), "CANCELLED");
            let mut page = reader.page(i)?;
            plan.apply(i + 1, &mut page.rgb)?;
            ensure!(progress(i, self.count), "CANCELLED");
            builder.append(&page)?;
        }
        drop(reader);
        let (len, sizes) = builder.finish()?;
        tmp.as_file().sync_all()?;
        ensure!(progress(self.count, self.count), "CANCELLED");
        verify_structure(tmp.path(), &sizes)?;
        ensure!(progress(self.count, self.count), "CANCELLED");
        tmp.persist_noclobber(dest).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                anyhow::anyhow!("DESTINATION_EXISTS")
            } else {
                anyhow::anyhow!("PUBLISH_FAILED")
            }
        })?;
        Ok(len)
    }
}

// Classic PDF 1.4 cross-reference table. Generate a closed set of object types.
// No user strings, object dictionaries, streams or resource names enter the writer.
struct Writer<'a> {
    file: &'a mut File,
    offsets: Vec<u64>,
    count: usize,
    sizes: Vec<[f64; 2]>,
}
impl<'a> Writer<'a> {
    fn new(file: &'a mut File, count: usize) -> Result<Self> {
        let mut out = Self {
            file,
            offsets: vec![0],
            count,
            sizes: Vec::with_capacity(count),
        };
        out.file.write_all(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")?;
        out.object()?;
        writeln!(out.file, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
        out.object()?;
        write!(out.file, "<< /Type /Pages /Count {count} /Kids [")?;
        for i in 0..count {
            write!(out.file, "{} 0 R ", 3 + i * 3)?
        }
        writeln!(out.file, "] >>\nendobj")?;
        Ok(out)
    }
    fn object(&mut self) -> Result<usize> {
        let id = self.offsets.len();
        self.offsets.push(self.file.stream_position()?);
        writeln!(self.file, "{id} 0 obj")?;
        Ok(id)
    }

    fn append(&mut self, page: &Render) -> Result<()> {
        ensure!(self.sizes.len() < self.count, "PAGE_OVERFLOW");
        let [w, h] = page.size;
        let id = self.object()?;
        let image = id + 1;
        let contents = id + 2;
        writeln!(
            self.file,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.6} {h:.6}] /Resources << /XObject << /Im0 {image} 0 R >> >> /Contents {contents} 0 R >>\nendobj"
        )?;
        self.object()?;
        let (width, height) = page.rgb.dimensions();
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(page.rgb.as_raw())?;
        let compressed = z.finish()?;
        let len = compressed.len();
        ensure!(
            self.file.stream_position()? + len as u64 <= MAX_OUTPUT,
            "OUTPUT_LIMIT"
        );
        writeln!(
            self.file,
            "<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {len} >>\nstream"
        )?;
        let start = self.file.stream_position()?;
        self.file.write_all(&compressed)?;
        drop(compressed);
        // Read the actual stream back from disk with a fixed-size buffer before advancing.
        self.file.seek(SeekFrom::Start(start))?;
        let mut decoder = ZlibDecoder::new((&mut *self.file).take(len as u64));
        let mut digest = Sha256::new();
        let mut bytes = 0usize;
        let mut block = [0u8; 32768];
        loop {
            let n = decoder.read(&mut block)?;
            if n == 0 {
                break;
            }
            digest.update(&block[..n]);
            bytes += n;
            ensure!(bytes <= page.rgb.as_raw().len(), "INVALID_STREAM");
        }
        ensure!(
            decoder.total_in() == len as u64
                && bytes == page.rgb.as_raw().len()
                && <[u8; 32]>::from(digest.finalize()) == crate::review::fingerprint(&page.rgb),
            "PIXEL_MISMATCH"
        );
        self.file.seek(SeekFrom::Start(start + len as u64))?;
        writeln!(self.file, "\nendstream\nendobj")?;
        self.object()?;
        let content = format!("q\n{w:.6} 0 0 {h:.6} 0 0 cm\n/Im0 Do\nQ\n");
        writeln!(
            self.file,
            "<< /Length {} >>\nstream\n{content}endstream\nendobj",
            content.len()
        )?;
        self.sizes.push(page.size);
        Ok(())
    }
    fn finish(self) -> Result<(u64, Vec<[f64; 2]>)> {
        let n = self.offsets.len();
        ensure!(
            self.sizes.len() == self.count && n == 3 + 3 * self.count,
            "INCOMPLETE_DOCUMENT"
        );
        let xref = self.file.stream_position()?;
        writeln!(self.file, "xref\n0 {n}\n0000000000 65535 f ")?;
        for offset in self.offsets.iter().skip(1) {
            writeln!(self.file, "{offset:010} 00000 n ")?
        }
        writeln!(
            self.file,
            "trailer\n<< /Size {n} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
        )?;
        let len = self.file.stream_position()?;
        ensure!(len <= MAX_OUTPUT, "OUTPUT_LIMIT");
        Ok((len, self.sizes))
    }
}

fn verify_structure(path: &Path, sizes: &[[f64; 2]]) -> Result<()> {
    autoreleasepool(|_| {
        let url = NSURL::from_file_path(path).context("FILE_URL")?;
        // SAFETY: open a file this process just created and flushed, index only known pages.
        let doc =
            unsafe { PDFDocument::initWithURL(PDFDocument::alloc(), &url) }.context("REOPEN")?;
        ensure!(unsafe { doc.pageCount() } == sizes.len(), "PDF_PAGE_COUNT");
        for (i, [w, h]) in sizes.iter().copied().enumerate() {
            let page = unsafe { doc.pageAtIndex(i) }.context("PAGE_MISSING")?;
            let bounds = unsafe { page.boundsForBox(PDFDisplayBox::MediaBox) };
            ensure!(
                (bounds.size.width - w).abs() < 0.001
                    && (bounds.size.height - h).abs() < 0.001
                    && unsafe { page.rotation() == 0 && page.annotations().count() == 0 },
                "OUTPUT_BOUNDS"
            );
        }
        Ok(())
    })
}
