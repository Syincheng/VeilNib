use crate::{
    Approval, RgbImage,
    raster::{self, INK, Rect},
};
use anyhow::{Result, ensure};
use image::codecs::jpeg::JpegEncoder;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Png,
    Jpeg,
}
impl Codec {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }
}

/// Remove sensitive pixels before encoding. For JPEG, protect full compression
/// blocks and a guard band, never allow original pixels in the covered blocks.
pub fn export(mut rgb: RgbImage, approval: &Approval, codec: Codec) -> Result<Vec<u8>> {
    ensure!(!approval.regions().is_empty(), "NO_MASK");
    approval.apply(1, &mut rgb)?;
    let size = rgb.dimensions();
    let bytes = match codec {
        Codec::Png => raster::png(&rgb)?,
        Codec::Jpeg => {
            let blocks = approval
                .regions()
                .iter()
                .map(|r| {
                    let b = r.expand(8, size);
                    Rect {
                        x0: b.x0 / 8 * 8,
                        y0: b.y0 / 8 * 8,
                        x1: (b.x1.div_ceil(8) * 8).min(size.0),
                        y1: (b.y1.div_ceil(8) * 8).min(size.1),
                    }
                })
                .collect::<Vec<_>>();
            raster::cover(&mut rgb, &blocks)?;
            let mut data = Vec::new();
            JpegEncoder::new_with_quality(&mut data, 98).encode_image(&rgb)?;
            data
        }
    };
    let (check, orientation) = raster::decode(&bytes)?;
    ensure!(
        orientation == 1 && check.dimensions() == size,
        "IMAGE_ROUNDTRIP"
    );
    if codec == Codec::Png {
        ensure!(check == rgb, "IMAGE_LOSSLESS");
    }
    raster::visit_covered(size, approval.regions(), |r| {
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                let pixel = check.get_pixel(x, y).0;
                ensure!(
                    pixel.into_iter().zip(INK).all(|(a, b)| a.abs_diff(b) <= 3),
                    "IMAGE_COVERAGE"
                );
            }
        }
        Ok(())
    })?;
    Ok(bytes)
}
