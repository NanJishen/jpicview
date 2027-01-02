use moxcms::{ColorProfile, Layout, TransformOptions};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

/// SDR reference white luminance in nits (Windows scRGB `1.0 == 80 nits`).
const SCRGB_WHITE_NITS: f32 = 80.0;
/// Default HDR content diffuse white (ITU-R BT.2408).
const HDR_DIFFUSE_WHITE_NITS: f32 = 203.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorPrimaries {
    Srgb,
    DisplayP3,
    Bt2020,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferFn {
    Srgb,
    Pq,
    Hlg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CicpTag {
    pub primaries: ColorPrimaries,
    pub transfer: TransferFn,
}

/// Convert linear 3-channel RGB to 3-channel RGB using a row-major 3×3 matrix.
#[inline]
fn mul3x3(m: [[f32; 3]; 3], r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    (
        m[0][0] * r + m[0][1] * g + m[0][2] * b,
        m[1][0] * r + m[1][1] * g + m[1][2] * b,
        m[2][0] * r + m[2][1] * g + m[2][2] * b,
    )
}

// Display P3 -> Linear sRGB (BT.709) D65
const P3_TO_709: [[f32; 3]; 3] = [
    [1.2249401, -0.2249402, 0.0],
    [-0.0420569, 1.0420571, 0.0],
    [-0.0196376, -0.0786361, 1.0982736],
];

// BT.2020 -> Linear sRGB (BT.709) D65
const BT2020_TO_709: [[f32; 3]; 3] = [
    [1.660_491, -0.5876411, -0.0728499],
    [-0.1245505, 1.1328999, -0.0083494],
    [-0.0181508, -0.1005789, 1.1187297],
];

#[inline]
fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// SMPTE ST 2084 (PQ) EOTF: returns absolute luminance in nits [0, 10000].
#[inline]
fn pq_to_nits(v: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = (2523.0 / 4096.0) * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = (2413.0 / 4096.0) * 32.0;
    const C3: f32 = (2392.0 / 4096.0) * 32.0;

    let vp = v.clamp(0.0, 1.0).powf(1.0 / M2);
    let num = (vp - C1).max(0.0);
    let den = (C2 - C3 * vp).max(1e-6);
    (num / den).powf(1.0 / M1) * 10000.0
}

/// ARIB STD-B67 (HLG) inverse OETF: returns scene-linear light [0, 1].
#[inline]
fn hlg_inverse_oetf(e: f32) -> f32 {
    const A: f32 = 0.17883277;
    const B: f32 = 1.0 - 4.0 * A;
    const C: f32 = 0.559_910_7;
    let e = e.clamp(0.0, 1.0);
    if e <= 0.5 {
        (e * e) / 3.0
    } else {
        (((e - C) / A).exp() + B) / 12.0
    }
}

/// HLG EOTF to nits assuming 1000 nit nominal peak (`gamma = 1.2`).
#[inline]
fn hlg_to_nits(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let rs = hlg_inverse_oetf(r);
    let gs = hlg_inverse_oetf(g);
    let bs = hlg_inverse_oetf(b);
    let ys = (0.2627 * rs + 0.6780 * gs + 0.0593 * bs).max(1e-6);
    let scale = 1000.0 * ys.powf(0.2);
    (rs * scale, gs * scale, bs * scale)
}

/// Tone-map HDR linear RGB (in scRGB units where `1.0 == 80 nits`) to SDR linear `[0, 1]`,
/// preserving hue and softly compressing out-of-gamut colors.
#[inline]
fn tone_and_gamut_map_to_sdr(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    // Normalize relative to HDR diffuse white (203 nits) so midtones stay natural on SDR screens
    let norm = SCRGB_WHITE_NITS / HDR_DIFFUSE_WHITE_NITS;
    let mut lr = r * norm;
    let mut lg = g * norm;
    let mut lb = b * norm;

    // Soft gamut compression: pull negative channels toward pixel luminance
    let lum = (0.2126 * lr + 0.7152 * lg + 0.0722 * lb).max(0.0);
    let min_c = lr.min(lg).min(lb);
    if min_c < 0.0 && lum > 1e-6 {
        let t = lum / (lum - min_c);
        lr = lum + (lr - lum) * t;
        lg = lum + (lg - lum) * t;
        lb = lum + (lb - lum) * t;
    }
    lr = lr.max(0.0);
    lg = lg.max(0.0);
    lb = lb.max(0.0);

    // Extended Reinhard luminance tone-mapping (peak 12.0 -> 1.0)
    let peak = lr.max(lg).max(lb);
    if peak > 1e-6 {
        const WHITE_SQ: f32 = 12.0 * 12.0;
        let mapped = (peak * (1.0 + peak / WHITE_SQ)) / (1.0 + peak);
        let gain = mapped / peak;
        lr *= gain;
        lg *= gain;
        lb *= gain;
    }
    (lr.clamp(0.0, 1.0), lg.clamp(0.0, 1.0), lb.clamp(0.0, 1.0))
}

/// Parse a PNG `cICP` chunk directly (ISO/IEC 23091-2) if present.
fn read_png_cicp(path: &Path) -> Option<CicpTag> {
    // Walk chunk headers only; the file is not loaded into memory.
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut signature = [0u8; 8];
    file.read_exact(&mut signature).ok()?;
    if &signature != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    loop {
        let mut header = [0u8; 8];
        file.read_exact(&mut header).ok()?;
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        match &header[4..8] {
            b"cICP" if len >= 4 => {
                let mut body = [0u8; 2];
                file.read_exact(&mut body).ok()?;
                let primaries = match body[0] {
                    9 => ColorPrimaries::Bt2020,
                    12 => ColorPrimaries::DisplayP3,
                    _ => ColorPrimaries::Srgb,
                };
                let transfer = match body[1] {
                    16 => TransferFn::Pq,
                    18 => TransferFn::Hlg,
                    _ => TransferFn::Srgb,
                };
                return Some(CicpTag {
                    primaries,
                    transfer,
                });
            }
            b"IDAT" | b"IEND" => return None,
            // Chunk data plus its CRC.
            _ => file.seek_relative(i64::from(len) + 4).ok()?,
        }
    }
}

/// Extract embedded ICC profile bytes via `image` decoders (PNG, JPEG, WebP, TIFF).
fn read_icc_profile(path: &Path) -> Option<Vec<u8>> {
    use image::ImageDecoder;
    let mut decoder = crate::decode::reader(path).ok()?.into_decoder().ok()?;
    decoder.icc_profile().ok().flatten()
}

/// Whether the file carries colour metadata that [`convert_to_srgb`] acts on.
pub fn has_color_profile(path: &Path) -> bool {
    read_png_cicp(path).is_some() || read_icc_profile(path).is_some()
}

/// Convert raw RGBA8 pixels to sRGB in place according to embedded `cICP` / `ICC`
/// metadata. HDR (PQ / HLG) content is tone-mapped to SDR. Alpha is left untouched.
pub fn convert_to_srgb(path: &Path, rgba: &mut [u8]) {
    // 1. Explicit cICP (PQ / HLG / BT.2020 / Display P3)
    if let Some(tag) = read_png_cicp(path) {
        let is_hdr_content = matches!(tag.transfer, TransferFn::Pq | TransferFn::Hlg);
        for px in rgba.as_chunks_mut::<4>().0 {
            let r = px[0] as f32 / 255.0;
            let g = px[1] as f32 / 255.0;
            let b = px[2] as f32 / 255.0;

            let (nits_r, nits_g, nits_b) = match tag.transfer {
                TransferFn::Pq => (pq_to_nits(r), pq_to_nits(g), pq_to_nits(b)),
                TransferFn::Hlg => hlg_to_nits(r, g, b),
                TransferFn::Srgb => (
                    srgb_to_linear(r) * SCRGB_WHITE_NITS,
                    srgb_to_linear(g) * SCRGB_WHITE_NITS,
                    srgb_to_linear(b) * SCRGB_WHITE_NITS,
                ),
            };

            let (lin_r, lin_g, lin_b) = match tag.primaries {
                ColorPrimaries::Bt2020 => mul3x3(BT2020_TO_709, nits_r, nits_g, nits_b),
                ColorPrimaries::DisplayP3 => mul3x3(P3_TO_709, nits_r, nits_g, nits_b),
                ColorPrimaries::Srgb => (nits_r, nits_g, nits_b),
            };

            let sc_r = lin_r / SCRGB_WHITE_NITS;
            let sc_g = lin_g / SCRGB_WHITE_NITS;
            let sc_b = lin_b / SCRGB_WHITE_NITS;

            let (sr, sg, sb) = if is_hdr_content {
                tone_and_gamut_map_to_sdr(sc_r, sc_g, sc_b)
            } else {
                (sc_r, sc_g, sc_b)
            };
            px[0] = (linear_to_srgb(sr) * 255.0).round() as u8;
            px[1] = (linear_to_srgb(sg) * 255.0).round() as u8;
            px[2] = (linear_to_srgb(sb) * 255.0).round() as u8;
        }
        return;
    }

    // 2. Embedded RGB ICC profile (Display P3, BT.2020, Adobe RGB, etc.) via moxcms
    let Some(icc) = read_icc_profile(path) else {
        return;
    };
    let Ok(src_profile) = ColorProfile::new_from_slice(&icc) else {
        return;
    };
    let dst_profile = ColorProfile::new_srgb();
    let Ok(xform) = src_profile.create_transform_8bit(
        Layout::Rgba,
        &dst_profile,
        Layout::Rgba,
        TransformOptions::default(),
    ) else {
        return;
    };
    // Convert in blocks so that no second full-size buffer is needed.
    let mut block = vec![0u8; rgba.len().min(256 * 1024)];
    for part in rgba.chunks_mut(256 * 1024) {
        let out = &mut block[..part.len()];
        if xform.transform(part, out).is_err() {
            return;
        }
        part.copy_from_slice(out);
    }
}
