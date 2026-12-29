//! Document coordinates are half-open pixels in the normalized, top-left RGB image.
//! Platform OCR objects remain scoped to one background operation.
pub mod ocr;
pub mod paddle;
pub mod pdf;
pub mod picture;
pub mod raster;
pub mod review;
pub mod vision;
pub use image::{Frame, RgbImage, RgbaImage, imageops};
pub use raster::Rect;
pub use review::{Approval, Mark, PageReview};
