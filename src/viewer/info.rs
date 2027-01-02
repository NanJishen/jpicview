//! The "image information" panel: file facts and EXIF, drawn over the picture.

use super::*;

pub(super) struct Info {
    pub(super) path: PathBuf,
    rows: Vec<(&'static str, String)>,
}

/// Local time of a Windows file time, as `YYYY-MM-DD HH:MM`.
fn local_time(ticks: u64) -> Option<String> {
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    unsafe {
        let mut local: FILETIME = std::mem::zeroed();
        let mut t: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToLocalFileTime(&utc, &mut local) == 0
            || FileTimeToSystemTime(&local, &mut t) == 0
        {
            return None;
        }
        Some(format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute
        ))
    }
}

fn describe_color(color: ColorType) -> String {
    let channels = color.channel_count();
    let bits = color.bits_per_pixel() / u16::from(channels);
    let kind = match (color.has_color(), color.has_alpha()) {
        (true, true) => "RGBA",
        (true, false) => "RGB",
        (false, true) => "灰度+透明",
        (false, false) => "灰度",
    };
    format!("{bits} 位 {kind}")
}

/// Shooting data, for the pictures that carry it.
fn exif_rows(path: &Path, rows: &mut Vec<(&'static str, String)>) {
    let Ok(file) = File::open(path) else {
        return;
    };
    let Ok(exif) = exif::Reader::new().read_from_container(&mut BufReader::new(file)) else {
        return;
    };
    let field = |tag| exif.get_field(tag, In::PRIMARY);
    // Text fields are NUL padded and would be quoted by `display_value`.
    let text = |tag| match &field(tag)?.value {
        Value::Ascii(parts) => {
            let s = String::from_utf8_lossy(parts.first()?);
            let s = s.trim_matches(['\0', ' ']);
            (!s.is_empty()).then(|| s.to_string())
        }
        _ => None,
    };
    let shown = |tag| Some(field(tag)?.display_value().with_unit(&exif).to_string());

    if let Some(taken) = shown(Tag::DateTimeOriginal) {
        rows.push(("拍摄时间", taken));
    }
    let camera: Vec<String> = [text(Tag::Make), text(Tag::Model)]
        .into_iter()
        .flatten()
        .collect();
    if !camera.is_empty() {
        rows.push(("相机", camera.join(" ")));
    }
    if let Some(lens) = text(Tag::LensModel) {
        rows.push(("镜头", lens));
    }
    for (label, tag) in [
        ("光圈", Tag::FNumber),
        ("快门", Tag::ExposureTime),
        ("ISO", Tag::PhotographicSensitivity),
        ("焦距", Tag::FocalLength),
    ] {
        if let Some(value) = shown(tag) {
            rows.push((label, value));
        }
    }
    if field(Tag::GPSLatitude).is_some() {
        rows.push(("位置", "含 GPS 信息".to_string()));
    }
}

/// Gather the rows for `path`; `(width, height)` is the picture as displayed.
pub(super) fn collect_info(path: &Path, (width, height): (i32, i32), frames: usize) -> Info {
    let mut rows = Vec::new();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    rows.push(("文件名", name.into_owned()));
    if let Some(dir) = path.parent() {
        rows.push(("目录", dir.display().to_string()));
    }
    if let Some(format) = detected_format(path) {
        rows.push(("格式", format!("{format:?}").to_uppercase()));
    }
    let megapixels = f64::from(width) * f64::from(height) / 1e6;
    rows.push(("尺寸", format!("{width} × {height}（{megapixels:.1} MP）")));
    if frames > 1 {
        rows.push(("帧数", frames.to_string()));
    }
    if let Ok(meta) = std::fs::metadata(path) {
        rows.push(("大小", format_file_size(meta.len())));
        if let Some(time) = local_time(meta.last_write_time()) {
            rows.push(("修改时间", time));
        }
    }
    if let Some(decoder) = reader(path).ok().and_then(|r| r.into_decoder().ok()) {
        let mut color = describe_color(decoder.color_type());
        if has_color_profile(path) {
            color.push_str(" · 内嵌色彩配置");
        }
        rows.push(("色彩", color));
    }
    exif_rows(path, &mut rows);
    Info {
        path: path.to_path_buf(),
        rows,
    }
}

pub(super) unsafe fn draw_info(hdc: HDC, info: &Info, vw: i32, scale: f32) {
    let s = |v: f32| (v * scale).round() as i32;
    let (margin, pad, line, label_w) = (s(12.0), s(12.0), s(22.0), s(68.0));
    let width = s(380.0).min(vw - 2 * margin).max(label_w + 2 * pad);
    let panel = RECT {
        left: margin,
        top: margin,
        right: margin + width,
        bottom: margin + 2 * pad + line * info.rows.len() as i32,
    };
    let border = rgb(0x3A, 0x3A, 0x3A);
    round_rect(hdc, panel, rgb(0x1C, 0x1C, 0x1C), border, s(8.0));

    let px = s(12.5);
    let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
    for (i, (label, value)) in info.rows.iter().enumerate() {
        let top = panel.top + pad + line * i as i32;
        let mut cell = RECT {
            left: panel.left + pad,
            top,
            right: panel.left + pad + label_w,
            bottom: top + line,
        };
        let grey = rgb(0x8A, 0x8A, 0x8A);
        draw_text(hdc, label, cell, grey, px, FW_NORMAL, flags);
        cell.left = cell.right;
        cell.right = panel.right - pad;
        // Paths are shortened in the middle so the last folder stays readable.
        let cut = if *label == "目录" {
            DT_PATH_ELLIPSIS
        } else {
            DT_END_ELLIPSIS
        };
        let bright = rgb(0xE6, 0xE6, 0xE6);
        draw_text(hdc, value, cell, bright, px, FW_NORMAL, flags | cut);
    }
}
