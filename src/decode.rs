//! Shared image decoding: every viewing / exporting path goes through here
//! so that EXIF orientation is applied consistently.

use crate::color::{convert_to_srgb, has_color_profile};
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, ImageResult, Limits,
    RgbaImage,
};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

/// Reader whose format comes from the file content, falling back to the extension.
pub fn reader(path: &Path) -> std::io::Result<ImageReader<BufReader<File>>> {
    ImageReader::open(path)?.with_guessed_format()
}

/// Actual format of the file, regardless of what its name claims.
pub fn detected_format(path: &Path) -> Option<ImageFormat> {
    reader(path).ok()?.format()
}

/// [`open_oriented`] plus conversion to sRGB, so exports match what is on screen.
/// Files without colour metadata keep their original bit depth.
pub fn open_for_export(path: &Path) -> ImageResult<DynamicImage> {
    let img = open_oriented(path)?;
    if !has_color_profile(path) {
        return Ok(img);
    }
    let mut rgba = img.into_rgba8();
    convert_to_srgb(path, &mut rgba);
    Ok(DynamicImage::ImageRgba8(rgba))
}

/// Rotate clockwise by `quarters` × 90°.
pub fn rotate_quarters(img: DynamicImage, quarters: u8) -> DynamicImage {
    match quarters % 4 {
        1 => img.rotate90(),
        2 => img.rotate180(),
        3 => img.rotate270(),
        _ => img,
    }
}

/// Decode a still image (or the first frame) and apply its EXIF orientation.
pub fn open_oriented(path: &Path) -> ImageResult<DynamicImage> {
    let mut decoder = reader(path)?.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // Same allocation cap that `image::open` enforces.
    Limits::default().reserve(decoder.total_bytes())?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    Ok(img)
}

/// Whether the file carries an EXIF orientation that changes how it is displayed.
pub fn needs_reorientation(path: &Path) -> bool {
    reader(path)
        .ok()
        .and_then(|r| r.into_decoder().ok())
        .and_then(|mut d| d.orientation().ok())
        .is_some_and(|o| o != Orientation::NoTransforms)
}

/// Decode frame `index` of an animated GIF / WebP.
pub fn animation_frame(path: &Path, index: usize) -> Option<RgbaImage> {
    let file = BufReader::new(File::open(path).ok()?);
    let frames = if detected_format(path) == Some(ImageFormat::Gif) {
        GifDecoder::new(file).ok()?.into_frames()
    } else {
        WebPDecoder::new(file).ok()?.into_frames()
    };
    // Stop decoding as soon as the wanted frame is reached.
    let frame = { frames }.nth(index)?.ok()?;
    Some(frame.into_buffer())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;
    use image::codecs::jpeg::JpegEncoder;
    use image::{ImageEncoder, RgbImage};

    #[test]
    fn exif_orientation_is_applied() {
        // A minimal TIFF block holding only Orientation = 6 (rotate 90°).
        let exif = vec![
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        let path = scratch("rotated.jpg");
        let mut encoder = JpegEncoder::new(File::create(&path).unwrap());
        encoder.set_exif_metadata(exif).unwrap();
        DynamicImage::ImageRgb8(RgbImage::new(40, 20))
            .write_with_encoder(encoder)
            .unwrap();
        assert!(needs_reorientation(&path));
        let img = open_oriented(&path).unwrap();
        assert_eq!((img.width(), img.height()), (20, 40));
        let _ = std::fs::remove_file(path);
    }
}
