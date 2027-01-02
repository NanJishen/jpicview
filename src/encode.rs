//! Writing exported pictures, shared by "save as" and cropping.

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, RgbImage};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

const JPEG_QUALITY: u8 = 92;
/// Lossy WebP quality: about the best size / fidelity trade-off for photos.
pub const WEBP_QUALITY: u8 = 80;
/// Largest edge the WebP format can store.
const WEBP_MAX_EDGE: u32 = 16383;

pub fn save_image(img: &DynamicImage, path: &Path, format: ImageFormat) -> Result<(), String> {
    match format {
        ImageFormat::Jpeg => save_jpeg(&flatten_to_rgb(img), path),
        ImageFormat::WebP => save_webp(img, path),
        _ => img
            .save_with_format(path, format)
            .map_err(|e| e.to_string()),
    }
}

fn save_jpeg(img: &RgbImage, path: &Path) -> Result<(), String> {
    let write = || -> image::ImageResult<()> {
        let mut out = BufWriter::new(File::create(path)?);
        img.write_with_encoder(JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY))?;
        out.flush()?;
        Ok(())
    };
    write().map_err(|e| e.to_string())
}

/// Lossy WebP through libwebp; transparency is preserved.
fn save_webp(img: &DynamicImage, path: &Path) -> Result<(), String> {
    let (w, h) = (img.width(), img.height());
    if w > WEBP_MAX_EDGE || h > WEBP_MAX_EDGE {
        return Err(format!("WebP 单边最多 {WEBP_MAX_EDGE} 像素，请缩小尺寸"));
    }
    let quality = f32::from(WEBP_QUALITY);
    let encoded = if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        webp::Encoder::from_rgba(&rgba, w, h).encode_simple(false, quality)
    } else {
        let rgb = img.to_rgb8();
        webp::Encoder::from_rgb(&rgb, w, h).encode_simple(false, quality)
    }
    .map_err(|e| format!("{e:?}"))?;
    std::fs::write(path, &*encoded).map_err(|e| e.to_string())
}

/// JPEG has no alpha channel: transparent areas become white.
fn flatten_to_rgb(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y);
        let a = u32::from(p[3]);
        let flat = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
        image::Rgb([flat(p[0]), flat(p[1]), flat(p[2])])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;
    use image::{Rgba, RgbaImage};

    #[test]
    fn webp_is_lossy_and_keeps_transparency() {
        let noisy = RgbaImage::from_fn(128, 128, |x, y| {
            let v = (x * 37 + y * 91 + x * y) as u8;
            Rgba([
                v,
                v.wrapping_mul(3),
                v.wrapping_add(90),
                if x < 64 { 0 } else { 255 },
            ])
        });
        let img = DynamicImage::ImageRgba8(noisy);
        let path = scratch("lossy.webp");
        save_image(&img, &path, ImageFormat::WebP).unwrap();
        let data = std::fs::read(&path).unwrap();
        assert!(data.windows(4).any(|w| w == b"VP8 "), "not a lossy stream");
        let back = image::open(&path).unwrap().into_rgba8();
        assert_eq!(back.get_pixel(0, 0)[3], 0);
        assert_eq!(back.get_pixel(127, 0)[3], 255);
        let _ = std::fs::remove_file(path);
    }
}
