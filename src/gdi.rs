//! Small GDI helpers shared by every owner-drawn surface.

use crate::util::{rgb, to_wide};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC,
    DeleteObject, DrawTextW, Ellipse, Polyline, RoundRect, SelectObject, SetBkMode, SetBrushOrgEx,
    SetStretchBltMode, SetTextColor, StretchBlt, COLORONCOLOR, HALFTONE, HDC, HFONT, PS_SOLID,
    SRCCOPY, TRANSPARENT,
};

const UI_FACE: &str = "Microsoft YaHei UI";

/// The interface font at `px` pixels. The caller owns it (`DeleteObject`).
pub unsafe fn ui_font(px: i32, weight: u32) -> HFONT {
    let face = to_wide(UI_FACE);
    CreateFontW(
        -px,
        0,
        0,
        0,
        weight as i32,
        0,
        0,
        0,
        1, // DEFAULT_CHARSET
        0,
        0,
        0,
        0,
        face.as_ptr(),
    )
}

/// Draw `text` into `rc` with the interface font; `format` takes `DT_*` flags.
pub unsafe fn draw_text(
    hdc: HDC,
    text: &str,
    mut rc: RECT,
    color: u32,
    px: i32,
    weight: u32,
    format: u32,
) {
    let font = ui_font(px, weight);
    let old_font = SelectObject(hdc, font);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, color);
    let mut wide = to_wide(text);
    DrawTextW(hdc, wide.as_mut_ptr(), -1, &mut rc, format);
    SelectObject(hdc, old_font);
    DeleteObject(font);
}

/// A filled rounded rectangle with a 1 px border.
pub unsafe fn round_rect(hdc: HDC, rc: RECT, fill: u32, border: u32, radius: i32) {
    let brush = CreateSolidBrush(fill);
    let pen = CreatePen(PS_SOLID, 1, border);
    let old_brush = SelectObject(hdc, brush);
    let old_pen = SelectObject(hdc, pen);
    RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    DeleteObject(brush);
    DeleteObject(pen);
}

/// A circular button with a chevron pointing left (`-1`) or right (`1`).
///
/// GDI does not anti-alias, so it is drawn four times larger over a copy of the
/// background and then scaled down.
pub unsafe fn draw_round_badge(hdc: HDC, rc: RECT, direction: i32, scale: f32) {
    const SS: i32 = 4;
    let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
    let (bw, bh) = (w * SS, h * SS);
    let dc = CreateCompatibleDC(hdc);
    let bitmap = CreateCompatibleBitmap(hdc, bw, bh);
    let old_bitmap = SelectObject(dc, bitmap);
    SetStretchBltMode(dc, COLORONCOLOR);
    StretchBlt(dc, 0, 0, bw, bh, hdc, rc.left, rc.top, w, h, SRCCOPY);

    let line = (scale * SS as f32).round() as i32;
    let brush = CreateSolidBrush(rgb(0x26, 0x26, 0x26));
    let border = CreatePen(PS_SOLID, line, rgb(0xFF, 0x91, 0x00));
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, border);
    Ellipse(dc, line, line, bw - line, bh - line);

    // The chevron, centred on the circle.
    let chevron = CreatePen(PS_SOLID, line * 5 / 2, rgb(0xFF, 0xAB, 0x40));
    SelectObject(dc, chevron);
    let (cx, cy, dx, dy) = (bw / 2, bh / 2, direction * bw / 12, bh / 6);
    let points = [
        POINT {
            x: cx - dx,
            y: cy - dy,
        },
        POINT { x: cx + dx, y: cy },
        POINT {
            x: cx - dx,
            y: cy + dy,
        },
    ];
    Polyline(dc, points.as_ptr(), points.len() as i32);

    SetStretchBltMode(hdc, HALFTONE);
    SetBrushOrgEx(hdc, 0, 0, std::ptr::null_mut());
    StretchBlt(hdc, rc.left, rc.top, w, h, dc, 0, 0, bw, bh, SRCCOPY);

    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    SelectObject(dc, old_bitmap);
    DeleteObject(chevron);
    DeleteObject(border);
    DeleteObject(brush);
    DeleteObject(bitmap);
    DeleteDC(dc);
}

/// `(fill, border, text)` of a push button in the dark theme.
pub fn button_colors(primary: bool, selected: bool, hovered: bool) -> (u32, u32, u32) {
    let orange = rgb(0xFF, 0x91, 0x00);
    let amber = rgb(0xFF, 0xAB, 0x40);
    if primary {
        let fill = if hovered {
            rgb(0xFF, 0xA3, 0x26)
        } else {
            orange
        };
        (fill, fill, rgb(0x14, 0x14, 0x14))
    } else if selected {
        (rgb(0x36, 0x28, 0x17), orange, amber)
    } else if hovered {
        (
            rgb(0x2E, 0x2E, 0x2E),
            rgb(0x5E, 0x5E, 0x5E),
            rgb(0xF0, 0xF0, 0xF0),
        )
    } else {
        (
            rgb(0x24, 0x24, 0x24),
            rgb(0x3A, 0x3A, 0x3A),
            rgb(0xD8, 0xD8, 0xD8),
        )
    }
}
