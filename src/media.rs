//! Decoding a file into ready-to-blit pixels. No GDI here, so it can run on
//! the loader thread.

use crate::color::convert_to_srgb;
use crate::decode::{detected_format, open_oriented};
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::LoopCount;
use image::{AnimationDecoder, Frames, ImageFormat};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

/// Viewer background (#181818) that transparent pixels are flattened onto.
const BG: u32 = 0x18;
/// Animations larger than this when decoded are shown as their first frame.
const MAX_ANIM_BYTES: usize = 512 * 1024 * 1024;
/// Each frame costs two GDI handles; a process only gets 10,000.
const MAX_ANIM_FRAMES: usize = 3000;

pub struct Frame {
    pub width: i32,
    pub height: i32,
    /// Top-down BGRA, already flattened onto the background.
    pub bgra: Vec<u8>,
    pub has_alpha: bool,
    pub delay_ms: u32,
    /// Successively halved copies (large still pictures only), so that zooming
    /// out never has to scale the full resolution on the UI thread.
    pub mips: Vec<Mip>,
}

pub struct Mip {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

pub struct Media {
    pub frames: Vec<Frame>,
    /// `None` = loop infinitely, `Some(n)` = loop `n` times.
    pub loop_count: Option<u32>,
    pub file_size: u64,
    /// The file is animated but too large to play.
    pub truncated: bool,
}

impl Media {
    pub fn bytes(&self) -> usize {
        self.frames
            .iter()
            .map(|f| f.bgra.len() + f.mips.iter().map(|m| m.bgra.len()).sum::<usize>())
            .sum()
    }
}

/// Turn an RGBA buffer into flattened BGRA without a second allocation.
fn frame_from_rgba(width: u32, height: u32, mut px: Vec<u8>, delay_ms: u32) -> Frame {
    let mut has_alpha = false;
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        let (mut r, g, mut b) = (p[0] as u32, p[1] as u32, p[2] as u32);
        let mut g = g;
        if a != 255 {
            has_alpha = true;
            let inv = 255 - a;
            r = (r * a + BG * inv) / 255;
            g = (g * a + BG * inv) / 255;
            b = (b * a + BG * inv) / 255;
        }
        p.copy_from_slice(&[b as u8, g as u8, r as u8, 255]);
    }
    Frame {
        width: width as i32,
        height: height as i32,
        bgra: px,
        has_alpha,
        delay_ms,
        mips: Vec::new(),
    }
}

/// Pictures above this many pixels get halved copies.
const MIP_MIN_PIXELS: i64 = 2_000_000;
/// Halving stops once the longer edge is this small.
const MIP_SMALLEST_EDGE: i32 = 1024;

/// Average 2×2 blocks of a BGRA image (an odd last row / column is dropped).
fn halve(width: i32, height: i32, bgra: &[u8]) -> Mip {
    let (w, h) = ((width / 2).max(1), (height / 2).max(1));
    let row = width as usize * 4;
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for (y, line) in out.chunks_exact_mut(w as usize * 4).enumerate() {
        let top = y * 2 * row;
        let bottom = (y * 2 + 1).min(height as usize - 1) * row;
        for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let left = x * 2 * 4;
            let right = (x * 2 + 1).min(width as usize - 1) * 4;
            for (c, value) in px.iter_mut().enumerate() {
                let sum = [top + left, top + right, bottom + left, bottom + right]
                    .iter()
                    .map(|&i| u32::from(bgra[i + c]))
                    .sum::<u32>();
                *value = ((sum + 2) / 4) as u8;
            }
        }
    }
    Mip {
        width: w,
        height: h,
        bgra: out,
    }
}

fn build_mips(frame: &Frame) -> Vec<Mip> {
    let mut mips: Vec<Mip> = Vec::new();
    if i64::from(frame.width) * i64::from(frame.height) <= MIP_MIN_PIXELS {
        return mips;
    }
    loop {
        let (w, h, pixels) = match mips.last() {
            Some(m) => (m.width, m.height, &m.bgra),
            None => (frame.width, frame.height, &frame.bgra),
        };
        if w.max(h) <= MIP_SMALLEST_EDGE {
            return mips;
        }
        let next = halve(w, h, pixels);
        mips.push(next);
    }
}

fn delay_to_ms(numer: u32, denom: u32) -> u32 {
    let ms = numer.checked_div(denom).unwrap_or(100);
    // Many GIFs declare 0 ms; browsers treat anything this short as 100 ms.
    if ms <= 10 {
        100
    } else {
        ms
    }
}

enum Animation {
    Frames(Vec<Frame>),
    TooLarge,
    No,
}

fn collect(frames: Frames) -> Animation {
    let mut out = Vec::new();
    let mut total = 0usize;
    for item in frames {
        let Ok(frame) = item else {
            return Animation::No;
        };
        let (num, den) = frame.delay().numer_denom_ms();
        let buf = frame.into_buffer();
        total += buf.as_raw().len();
        if out.len() >= MAX_ANIM_FRAMES || (total > MAX_ANIM_BYTES && !out.is_empty()) {
            return Animation::TooLarge;
        }
        let (w, h) = buf.dimensions();
        out.push(frame_from_rgba(w, h, buf.into_raw(), delay_to_ms(num, den)));
    }
    if out.len() > 1 {
        Animation::Frames(out)
    } else {
        Animation::No
    }
}

fn loops(count: LoopCount) -> Option<u32> {
    match count {
        LoopCount::Infinite => None,
        LoopCount::Finite(n) => Some(n.get()),
    }
}

fn animation(path: &Path) -> (Animation, Option<u32>) {
    let open = || File::open(path).ok().map(BufReader::new);
    match detected_format(path) {
        Some(ImageFormat::Gif) => {
            if let Some(Ok(decoder)) = open().map(GifDecoder::new) {
                let count = loops(decoder.loop_count());
                return (collect(decoder.into_frames()), count);
            }
        }
        Some(ImageFormat::WebP) => {
            if let Some(Ok(decoder)) = open().map(WebPDecoder::new) {
                if decoder.has_animation() {
                    let count = loops(decoder.loop_count());
                    return (collect(decoder.into_frames()), count);
                }
            }
        }
        _ => {}
    }
    (Animation::No, None)
}

pub fn decode_media(path: &Path) -> Result<Media, String> {
    let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let (anim, loop_count) = animation(path);
    let truncated = matches!(anim, Animation::TooLarge);
    if let Animation::Frames(frames) = anim {
        return Ok(Media {
            frames,
            loop_count,
            file_size,
            truncated,
        });
    }

    let mut rgba = open_oriented(path)
        .map_err(|e| format!("无法打开图片: {e}"))?
        .into_rgba8();
    convert_to_srgb(path, &mut rgba);
    let (w, h) = rgba.dimensions();
    let mut frame = frame_from_rgba(w, h, rgba.into_raw(), 0);
    frame.mips = build_mips(&frame);
    Ok(Media {
        frames: vec![frame],
        loop_count: Some(1),
        file_size,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;
    use image::codecs::gif::GifEncoder;
    use image::{Rgba, RgbaImage};

    #[test]
    fn transparency_is_flattened_onto_the_background() {
        let path = scratch("alpha.png");
        let pixels = vec![255, 0, 0, 0, 10, 20, 30, 255];
        RgbaImage::from_raw(2, 1, pixels)
            .unwrap()
            .save(&path)
            .unwrap();
        let media = decode_media(&path).unwrap();
        assert!(media.frames[0].has_alpha);
        assert_eq!(media.frames[0].bgra, [24, 24, 24, 255, 30, 20, 10, 255]);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn animations_are_detected_by_content() {
        let path = scratch("misnamed.png");
        let mut encoder = GifEncoder::new(File::create(&path).unwrap());
        for shade in [10, 200] {
            let pixel = Rgba([shade, shade, shade, 255]);
            let frame = image::Frame::new(RgbaImage::from_pixel(4, 4, pixel));
            encoder.encode_frame(frame).unwrap();
        }
        drop(encoder);
        let media = decode_media(&path).unwrap();
        assert_eq!(media.frames.len(), 2);
        assert!(!media.truncated);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn large_pictures_get_halved_copies() {
        let px = [200, 200, 200, 255].repeat(3000 * 1000);
        let frame = frame_from_rgba(3000, 1000, px, 0);
        let sizes: Vec<_> = build_mips(&frame)
            .iter()
            .map(|m| (m.width, m.height, m.bgra[0]))
            .collect();
        assert_eq!(sizes, [(1500, 500, 200), (750, 250, 200)]);
    }

    #[test]
    fn very_short_delays_are_slowed_down() {
        assert_eq!(delay_to_ms(0, 1), 100);
        assert_eq!(delay_to_ms(50, 1), 50);
        assert_eq!(delay_to_ms(1, 0), 100);
    }
}
