//! Drawing the viewer window and hit-testing what was drawn.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EmptyBtn {
    OpenImage,
    OpenFolder,
}

pub(super) fn empty_button_rects(vw: i32, vh: i32, scale: f32) -> (RECT, RECT) {
    let btn_w = (148.0 * scale).round() as i32;
    let btn_h = (42.0 * scale).round() as i32;
    let gap = (20.0 * scale).round() as i32;
    let total_w = btn_w * 2 + gap;
    let start_x = (vw - total_w) / 2;
    let y = (vh - btn_h) / 2 - (10.0 * scale).round() as i32;

    let rc_img = RECT {
        left: start_x,
        top: y,
        right: start_x + btn_w,
        bottom: y + btn_h,
    };
    let rc_dir = RECT {
        left: start_x + btn_w + gap,
        top: y,
        right: start_x + btn_w * 2 + gap,
        bottom: y + btn_h,
    };
    (rc_img, rc_dir)
}

pub(super) fn hit_test_empty_btn(x: i32, y: i32, vw: i32, vh: i32, scale: f32) -> Option<EmptyBtn> {
    let (r_img, r_dir) = empty_button_rects(vw, vh, scale);
    let inside = |r: RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    if inside(r_img) {
        Some(EmptyBtn::OpenImage)
    } else if inside(r_dir) {
        Some(EmptyBtn::OpenFolder)
    } else {
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EdgeNav {
    None,
    Prev,
    Next,
}

pub(super) fn edge_nav_width(vw: i32, scale: f32) -> i32 {
    (vw as f32 * 0.10).clamp(36.0 * scale, 72.0 * scale).round() as i32
}

pub(super) fn hit_test_edge_nav(x: i32, vw: i32, scale: f32) -> EdgeNav {
    let ew = edge_nav_width(vw, scale);
    if x >= 0 && x < ew {
        EdgeNav::Prev
    } else if x >= vw - ew && x < vw {
        EdgeNav::Next
    } else {
        EdgeNav::None
    }
}

pub(super) unsafe fn draw_edge_nav_badge(hdc: HDC, edge: EdgeNav, vw: i32, vh: i32, scale: f32) {
    let size = (44.0 * scale).round() as i32;
    let margin = (14.0 * scale).round() as i32;
    let (left, direction) = match edge {
        EdgeNav::Prev => (margin, -1),
        EdgeNav::Next => (vw - margin - size, 1),
        EdgeNav::None => return,
    };
    let top = (vh - size) / 2;
    let rc = RECT {
        left,
        top,
        right: left + size,
        bottom: top + size,
    };
    draw_round_badge(hdc, rc, direction, scale);
}

pub(super) unsafe fn draw_dark_button(hdc: HDC, rc: RECT, text: &str, hovered: bool, scale: f32) {
    let radius = (8.0 * scale).round() as i32;
    let fill = if hovered {
        rgb(0x2F, 0x26, 0x1A)
    } else {
        rgb(0x24, 0x24, 0x24)
    };
    let border = if hovered {
        rgb(0xFF, 0x91, 0x00)
    } else {
        rgb(0x3E, 0x3E, 0x3E)
    };
    let text_color = if hovered {
        rgb(0xFF, 0xAB, 0x40)
    } else {
        rgb(0xE8, 0xE8, 0xE8)
    };

    round_rect(hdc, rc, fill, border, radius);

    let px = (14.5 * scale).round() as i32;
    let flags = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
    draw_text(hdc, text, rc, text_color, px, FW_SEMIBOLD, flags);
}

pub(super) unsafe fn draw_loading(hdc: HDC, rc: RECT, scale: f32) {
    let px = (14.0 * scale).round() as i32;
    let flags = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
    let color = rgb(0x6E, 0x6E, 0x6E);
    draw_text(hdc, "加载中…", rc, color, px, FW_NORMAL, flags);
}

/// A bitmap to scale from.
struct Source {
    dc: HDC,
    w: i32,
    h: i32,
}

/// Draw `src` over `dest`, scaling only the part that falls inside `view`.
unsafe fn stretch_visible(hdc: HDC, src: &Source, dest: RECT, (vw, vh): (i32, i32), fast: bool) {
    let (Some((dx, dw, sx, sw)), Some((dy, dh, sy, sh))) = (
        visible_span(dest.left, dest.right - dest.left, src.w, vw),
        visible_span(dest.top, dest.bottom - dest.top, src.h, vh),
    ) else {
        return;
    };
    if fast {
        SetStretchBltMode(hdc, COLORONCOLOR);
    } else {
        SetStretchBltMode(hdc, HALFTONE);
        SetBrushOrgEx(hdc, 0, 0, std::ptr::null_mut());
    }
    StretchBlt(hdc, dx, dy, dw, dh, src.dc, sx, sy, sw, sh, SRCCOPY);
}

pub(super) unsafe fn paint_viewer(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    GetClientRect(hwnd, &mut rc);
    let vw = (rc.right - rc.left).max(1);
    let vh = (rc.bottom - rc.top).max(1);

    let scale = dpi_scale(hwnd);

    VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        if !st.back.ensure(hdc, vw, vh) {
            return;
        }
        let back_dc = st.back.dc;

        // Dark theme background (#181818)
        let bg_brush = CreateSolidBrush(rgb(0x18, 0x18, 0x18));
        FillRect(back_dc, &rc, bg_brush);
        DeleteObject(bg_brush);

        if !st.has_image() && st.pending.is_some() {
            draw_loading(back_dc, rc, scale);
        } else if st.has_image() {
            let crop_active = st.crop.active;
            let cur_frame = st.anim_frame;
            let (draw_x, draw_y, draw_w, draw_h, z, img_w, img_h) = if crop_active {
                let img = st.current_image().unwrap();
                let v = crop_view(img.width, img.height, vw, vh, scale);
                (v.x, v.y, v.w, v.h, v.zoom, img.width, img.height)
            } else {
                st.compute_draw_rect(vw, vh).unwrap()
            };
            let (img_dc, src_w, src_h) = {
                let level = st.current_image().unwrap().level_for(draw_w);
                (level.dc, level.width, level.height)
            };
            let source = Source {
                dc: img_dc,
                w: src_w,
                h: src_h,
            };
            let dest = RECT {
                left: draw_x,
                top: draw_y,
                right: draw_x + draw_w,
                bottom: draw_y + draw_h,
            };
            // Past 150 % pixels are shown as crisp squares.
            let magnified = z > 1.5;

            // Fast path: 1:1 size draws directly from source DIB with BitBlt
            if draw_w == img_w && draw_h == img_h {
                BitBlt(
                    back_dc, draw_x, draw_y, draw_w, draw_h, img_dc, 0, 0, SRCCOPY,
                );
            } else if st.zoom_anim.is_some() {
                // In motion speed matters most; it is redrawn smoothly on arrival.
                stretch_visible(back_dc, &source, dest, (vw, vh), true);
            } else if st.anim_playing {
                stretch_visible(back_dc, &source, dest, (vw, vh), magnified);
            } else {
                // Static image: cache scaled bitmap so panning/dragging runs a single fast BitBlt
                // Cache the whole scaled picture only while it is modest in size.
                let budget = (vw as i64 * vh as i64 * 4).max(8_000_000);
                if draw_w as i64 * draw_h as i64 <= budget {
                    let needs_rebuild = st.scaled.width != draw_w
                        || st.scaled.height != draw_h
                        || st.scaled_nearest != magnified
                        || st.scaled_frame_idx != cur_frame
                        || st.scaled.dc.is_null();
                    if needs_rebuild && st.scaled.ensure(hdc, draw_w, draw_h) {
                        st.scaled_nearest = magnified;
                        st.scaled_frame_idx = cur_frame;
                        let whole = RECT {
                            left: 0,
                            top: 0,
                            right: draw_w,
                            bottom: draw_h,
                        };
                        stretch_visible(st.scaled.dc, &source, whole, (draw_w, draw_h), magnified);
                    }
                    if !st.scaled.dc.is_null() {
                        let cache = st.scaled.dc;
                        BitBlt(
                            back_dc, draw_x, draw_y, draw_w, draw_h, cache, 0, 0, SRCCOPY,
                        );
                    }
                } else {
                    // Deep zoom: scale just the source pixels that are on screen.
                    st.invalidate_scaled_cache();
                    stretch_visible(back_dc, &source, dest, (vw, vh), magnified);
                }
            }

            if crop_active {
                let view = ImageView {
                    x: draw_x,
                    y: draw_y,
                    w: draw_w,
                    h: draw_h,
                    zoom: z,
                };
                let size = (img_w, img_h);
                draw_crop_overlay(back_dc, &st.crop, view, (vw, vh), size, scale);
            } else {
                if !st.dragging && !st.r_dragging && st.hover_edge != EdgeNav::None {
                    draw_edge_nav_badge(back_dc, st.hover_edge, vw, vh, scale);
                }
                if st.show_info {
                    if let Some(path) = st.current_path.clone() {
                        if st.info.as_ref().is_none_or(|i| i.path != path) {
                            let size = (img_w, img_h);
                            st.info = Some(collect_info(&path, size, st.frames.len()));
                        }
                    }
                    if let Some(info) = &st.info {
                        draw_info(back_dc, info, vw, scale);
                    }
                }
            }
        } else {
            let (rc_img, rc_dir) = empty_button_rects(vw, vh, scale);

            draw_dark_button(
                back_dc,
                rc_img,
                "打开图片",
                st.hovered_btn == Some(EmptyBtn::OpenImage),
                scale,
            );
            draw_dark_button(
                back_dc,
                rc_dir,
                "打开目录",
                st.hovered_btn == Some(EmptyBtn::OpenFolder),
                scale,
            );

            let (msg, color) = if let Some(err) = &st.error_msg {
                (err.as_str(), rgb(0xFF, 0x70, 0x43))
            } else {
                ("支持拖拽图片到窗口", rgb(0x6E, 0x6E, 0x6E))
            };
            let tip_rc = RECT {
                left: 0,
                top: rc_img.bottom + (18.0 * scale).round() as i32,
                right: vw,
                bottom: rc_img.bottom + (42.0 * scale).round() as i32,
            };
            let px = (12.5 * scale).round() as i32;
            let flags = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
            draw_text(back_dc, msg, tip_rc, color, px, FW_NORMAL, flags);
        }

        BitBlt(hdc, 0, 0, vw, vh, back_dc, 0, 0, SRCCOPY);
    });

    EndPaint(hwnd, &ps);
}
