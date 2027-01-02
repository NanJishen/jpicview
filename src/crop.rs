use crate::decode::{open_for_export, rotate_quarters};
use crate::encode::save_image;
use crate::gdi::{button_colors, draw_text, round_rect};
use crate::geom::{fit_center, ImageView};
use crate::util::{rgb, to_wide};
use image::ImageFormat;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreatePen, CreateSolidBrush, DeleteObject, FillRect, Rectangle, SelectObject, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, FW_NORMAL, FW_SEMIBOLD, HDC, NULL_BRUSH, PS_SOLID,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CropAspect {
    Free,
    R1_1,
    R4_3,
    R4_5,
    R16_9,
    R9_16,
}

impl CropAspect {
    pub const ALL: [CropAspect; 6] = [
        CropAspect::Free,
        CropAspect::R1_1,
        CropAspect::R4_3,
        CropAspect::R4_5,
        CropAspect::R16_9,
        CropAspect::R9_16,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CropAspect::Free => "自由",
            CropAspect::R1_1 => "1:1",
            CropAspect::R4_3 => "4:3",
            CropAspect::R4_5 => "4:5",
            CropAspect::R16_9 => "16:9",
            CropAspect::R9_16 => "9:16",
        }
    }

    pub fn ratio(self) -> Option<f32> {
        match self {
            CropAspect::Free => None,
            CropAspect::R1_1 => Some(1.0),
            CropAspect::R4_3 => Some(4.0 / 3.0),
            CropAspect::R4_5 => Some(4.0 / 5.0),
            CropAspect::R16_9 => Some(16.0 / 9.0),
            CropAspect::R9_16 => Some(9.0 / 16.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CropHandle {
    None,
    Inside,
    NW,
    NE,
    SW,
    SE,
    N,
    S,
    W,
    E,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PanelHit {
    Aspect(CropAspect),
    /// Rotate clockwise by this many quarter turns.
    Rotate(u8),
    Apply,
    Cancel,
}

/// Crop selection stored in true image pixel coordinates (independent of viewer zoom).
pub struct CropState {
    pub active: bool,
    pub aspect: CropAspect,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub dragging: CropHandle,
    pub drag_start_img_x: f32,
    pub drag_start_img_y: f32,
    pub orig_x: f32,
    pub orig_y: f32,
    pub orig_w: f32,
    pub orig_h: f32,
    pub hover_btn: Option<PanelHit>,
}

impl CropState {
    pub fn new() -> Self {
        Self {
            active: false,
            aspect: CropAspect::Free,
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            dragging: CropHandle::None,
            drag_start_img_x: 0.0,
            drag_start_img_y: 0.0,
            orig_x: 0.0,
            orig_y: 0.0,
            orig_w: 0.0,
            orig_h: 0.0,
            hover_btn: None,
        }
    }

    pub fn open(&mut self, img_w: i32, img_h: i32) {
        self.active = true;
        self.aspect = CropAspect::Free;
        self.dragging = CropHandle::None;
        self.hover_btn = None;
        self.reset_to_aspect(CropAspect::Free, img_w, img_h);
    }

    pub fn close(&mut self) {
        self.active = false;
        self.dragging = CropHandle::None;
        self.hover_btn = None;
    }

    /// Select the maximum usable centered rectangle for the given aspect ratio.
    pub fn reset_to_aspect(&mut self, aspect: CropAspect, img_w: i32, img_h: i32) {
        self.aspect = aspect;
        let iw = img_w.max(1) as f32;
        let ih = img_h.max(1) as f32;
        let (cw, ch) = match aspect.ratio() {
            None => (iw, ih),
            Some(r) => {
                if iw / ih > r {
                    (ih * r, ih)
                } else {
                    (iw, iw / r)
                }
            }
        };
        self.w = cw.max(1.0);
        self.h = ch.max(1.0);
        self.x = (iw - self.w) * 0.5;
        self.y = (ih - self.h) * 0.5;
    }

    pub fn pixel_rect(&self, img_w: i32, img_h: i32) -> (u32, u32, u32, u32) {
        let iw = img_w.max(1) as u32;
        let ih = img_h.max(1) as u32;
        let x = self.x.round().clamp(0.0, (iw - 1) as f32) as u32;
        let y = self.y.round().clamp(0.0, (ih - 1) as f32) as u32;
        let w = self.w.round().clamp(1.0, (iw - x) as f32) as u32;
        let h = self.h.round().clamp(1.0, (ih - y) as f32) as u32;
        (x, y, w, h)
    }

    pub fn begin_drag(&mut self, handle: CropHandle, img_x: f32, img_y: f32) {
        self.dragging = handle;
        self.drag_start_img_x = img_x;
        self.drag_start_img_y = img_y;
        self.orig_x = self.x;
        self.orig_y = self.y;
        self.orig_w = self.w;
        self.orig_h = self.h;
    }

    pub fn update_drag(&mut self, img_x: f32, img_y: f32, img_w: i32, img_h: i32) -> bool {
        let iw = img_w.max(1) as f32;
        let ih = img_h.max(1) as f32;
        let min_size = 12.0_f32.min(iw).min(ih);

        match self.dragging {
            CropHandle::None => false,
            CropHandle::Inside => {
                let dx = img_x - self.drag_start_img_x;
                let dy = img_y - self.drag_start_img_y;
                let nx = (self.orig_x + dx).clamp(0.0, (iw - self.orig_w).max(0.0));
                let ny = (self.orig_y + dy).clamp(0.0, (ih - self.orig_h).max(0.0));
                let changed = (nx - self.x).abs() > 0.01 || (ny - self.y).abs() > 0.01;
                self.x = nx;
                self.y = ny;
                changed
            }
            handle => {
                let ratio = self.aspect.ratio();
                match handle {
                    CropHandle::N | CropHandle::S => {
                        let is_top = handle == CropHandle::N;
                        let anchor_y = if is_top {
                            self.orig_y + self.orig_h
                        } else {
                            self.orig_y
                        };
                        let max_h = if is_top { anchor_y } else { ih - anchor_y };
                        let mut nh = (if is_top {
                            anchor_y - img_y
                        } else {
                            img_y - anchor_y
                        })
                        .clamp(min_size, max_h.max(min_size));
                        let mut nw = self.orig_w;
                        let cx = self.orig_x + self.orig_w * 0.5;
                        if let Some(r) = ratio {
                            let max_w_sym = 2.0 * cx.min(iw - cx);
                            nw = (nh * r).min(max_w_sym.max(min_size));
                            nh = nw / r;
                        }
                        let nx = (cx - nw * 0.5).clamp(0.0, (iw - nw).max(0.0));
                        let ny = if is_top { anchor_y - nh } else { anchor_y };
                        self.x = nx;
                        self.y = ny.clamp(0.0, (ih - nh).max(0.0));
                        self.w = nw.max(1.0);
                        self.h = nh.max(1.0);
                        true
                    }
                    CropHandle::W | CropHandle::E => {
                        let is_left = handle == CropHandle::W;
                        let anchor_x = if is_left {
                            self.orig_x + self.orig_w
                        } else {
                            self.orig_x
                        };
                        let max_w = if is_left { anchor_x } else { iw - anchor_x };
                        let mut nw = (if is_left {
                            anchor_x - img_x
                        } else {
                            img_x - anchor_x
                        })
                        .clamp(min_size, max_w.max(min_size));
                        let mut nh = self.orig_h;
                        let cy = self.orig_y + self.orig_h * 0.5;
                        if let Some(r) = ratio {
                            let max_h_sym = 2.0 * cy.min(ih - cy);
                            nh = (nw / r).min(max_h_sym.max(min_size));
                            nw = nh * r;
                        }
                        let ny = (cy - nh * 0.5).clamp(0.0, (ih - nh).max(0.0));
                        let nx = if is_left { anchor_x - nw } else { anchor_x };
                        self.x = nx.clamp(0.0, (iw - nw).max(0.0));
                        self.y = ny;
                        self.w = nw.max(1.0);
                        self.h = nh.max(1.0);
                        true
                    }
                    _ => {
                        // Opposite anchor stays fixed while dragging a corner
                        let (ax, ay) = match handle {
                            CropHandle::NW => {
                                (self.orig_x + self.orig_w, self.orig_y + self.orig_h)
                            }
                            CropHandle::NE => (self.orig_x, self.orig_y + self.orig_h),
                            CropHandle::SW => (self.orig_x + self.orig_w, self.orig_y),
                            CropHandle::SE => (self.orig_x, self.orig_y),
                            _ => return false,
                        };
                        let sx = if matches!(handle, CropHandle::NW | CropHandle::SW) {
                            -1.0
                        } else {
                            1.0
                        };
                        let sy = if matches!(handle, CropHandle::NW | CropHandle::NE) {
                            -1.0
                        } else {
                            1.0
                        };

                        let max_w = if sx < 0.0 { ax } else { iw - ax };
                        let max_h = if sy < 0.0 { ay } else { ih - ay };

                        let mut nw = ((img_x - ax) * sx).clamp(min_size, max_w.max(min_size));
                        let mut nh = ((img_y - ay) * sy).clamp(min_size, max_h.max(min_size));

                        if let Some(r) = ratio {
                            if nw / nh > r {
                                nw = nh * r;
                            } else {
                                nh = nw / r;
                            }
                            if nw > max_w {
                                nw = max_w;
                                nh = nw / r;
                            }
                            if nh > max_h {
                                nh = max_h;
                                nw = nh * r;
                            }
                        }

                        let nx = if sx < 0.0 { ax - nw } else { ax };
                        let ny = if sy < 0.0 { ay - nh } else { ay };
                        self.x = nx.clamp(0.0, iw - nw);
                        self.y = ny.clamp(0.0, ih - nh);
                        self.w = nw.max(1.0);
                        self.h = nh.max(1.0);
                        true
                    }
                }
            }
        }
    }

    pub fn screen_rect(&self, draw_x: i32, draw_y: i32, zoom: f32) -> RECT {
        RECT {
            left: draw_x + (self.x * zoom).round() as i32,
            top: draw_y + (self.y * zoom).round() as i32,
            right: draw_x + ((self.x + self.w) * zoom).round() as i32,
            bottom: draw_y + ((self.y + self.h) * zoom).round() as i32,
        }
    }

    pub fn hit_test_handle(
        &self,
        mx: i32,
        my: i32,
        draw_x: i32,
        draw_y: i32,
        zoom: f32,
        scale: f32,
    ) -> CropHandle {
        let rc = self.screen_rect(draw_x, draw_y, zoom);
        let tol = (12.0 * scale).round() as i32;
        let near = |px: i32, py: i32| (mx - px).abs() <= tol && (my - py).abs() <= tol;
        let mid_x = (rc.left + rc.right) / 2;
        let mid_y = (rc.top + rc.bottom) / 2;
        if near(rc.left, rc.top) {
            CropHandle::NW
        } else if near(rc.right, rc.top) {
            CropHandle::NE
        } else if near(rc.left, rc.bottom) {
            CropHandle::SW
        } else if near(rc.right, rc.bottom) {
            CropHandle::SE
        } else if near(mid_x, rc.top) {
            CropHandle::N
        } else if near(mid_x, rc.bottom) {
            CropHandle::S
        } else if near(rc.left, mid_y) {
            CropHandle::W
        } else if near(rc.right, mid_y) {
            CropHandle::E
        } else if mx >= rc.left && mx <= rc.right && my >= rc.top && my <= rc.bottom {
            CropHandle::Inside
        } else {
            CropHandle::None
        }
    }
}

/// Width of the panel on the right while cropping.
pub fn panel_width(scale: f32) -> i32 {
    (148.0 * scale).round() as i32
}

/// Where the picture sits while cropping: centred in the area left of the panel.
pub fn crop_view(img_w: i32, img_h: i32, vw: i32, vh: i32, scale: f32) -> ImageView {
    let area_w = (vw - panel_width(scale)).max(60);
    fit_center(img_w, img_h, area_w, vh)
}

/// The panel and its buttons: ratios in two columns and a rotation row at the
/// top, save and cancel at the bottom.
pub fn panel_layout(vw: i32, vh: i32, scale: f32) -> (RECT, Vec<(PanelHit, RECT)>) {
    let s = |v: f32| (v * scale).round() as i32;
    let panel = RECT {
        left: (vw - panel_width(scale)).max(0),
        top: 0,
        right: vw,
        bottom: vh,
    };
    let (pad, gap, btn_h, title_h) = (s(12.0), s(5.0), s(26.0), s(20.0));
    let inner = panel.right - panel.left - 2 * pad;
    let half = (inner - gap) / 2;
    let button = |x: i32, y: i32, w: i32| RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + btn_h,
    };
    let left = panel.left + pad;

    let mut items = Vec::with_capacity(11);
    let first_row = pad + title_h;
    for (i, aspect) in CropAspect::ALL.into_iter().enumerate() {
        let x = left + (i as i32 % 2) * (half + gap);
        let y = first_row + (i as i32 / 2) * (btn_h + gap);
        items.push((PanelHit::Aspect(aspect), button(x, y, half)));
    }
    let rotate_y = first_row + 3 * (btn_h + gap) + gap;
    let third = (inner - 2 * gap) / 3;
    for (i, quarters) in [3, 1, 2].into_iter().enumerate() {
        let x = left + i as i32 * (third + gap);
        items.push((PanelHit::Rotate(quarters), button(x, rotate_y, third)));
    }
    // Anchored to the bottom, but never over the other buttons in a very low window.
    let below = rotate_y + btn_h + gap;
    let apply_y = (vh - pad - 2 * btn_h - gap).max(below);
    items.push((PanelHit::Apply, button(left, apply_y, inner)));
    items.push((PanelHit::Cancel, button(left, apply_y + btn_h + gap, inner)));

    (panel, items)
}

pub fn hit_test_panel(mx: i32, my: i32, vw: i32, vh: i32, scale: f32) -> Option<PanelHit> {
    panel_layout(vw, vh, scale)
        .1
        .into_iter()
        .find(|(_, r)| mx >= r.left && mx < r.right && my >= r.top && my < r.bottom)
        .map(|(hit, _)| hit)
}

pub unsafe fn draw_crop_overlay(
    hdc: HDC,
    crop: &CropState,
    view: ImageView,
    (vw, vh): (i32, i32),
    (img_w, img_h): (i32, i32),
    scale: f32,
) {
    let ImageView {
        x: draw_x,
        y: draw_y,
        w: draw_w,
        h: draw_h,
        zoom,
    } = view;
    let rc = crop.screen_rect(draw_x, draw_y, zoom);

    // Subtle dark frame border around selection (no heavy alpha-blend needed, crisp & fast)
    let dim_pen = CreatePen(PS_SOLID, 1, rgb(0x55, 0x55, 0x55));
    let old_p = SelectObject(hdc, dim_pen);
    let old_b = SelectObject(
        hdc,
        windows_sys::Win32::Graphics::Gdi::GetStockObject(NULL_BRUSH),
    );
    Rectangle(hdc, draw_x, draw_y, draw_x + draw_w, draw_y + draw_h);

    // Rule-of-thirds (nine-grid) guide lines inside selection
    let grid_pen = CreatePen(PS_SOLID, 1, rgb(0xC8, 0xC8, 0xC8));
    SelectObject(hdc, grid_pen);
    let sel_w = rc.right - rc.left;
    let sel_h = rc.bottom - rc.top;
    if sel_w > 24 && sel_h > 24 {
        for i in 1..=2 {
            let gx = rc.left + sel_w * i / 3;
            let gy = rc.top + sel_h * i / 3;
            windows_sys::Win32::Graphics::Gdi::MoveToEx(hdc, gx, rc.top, std::ptr::null_mut());
            windows_sys::Win32::Graphics::Gdi::LineTo(hdc, gx, rc.bottom);
            windows_sys::Win32::Graphics::Gdi::MoveToEx(hdc, rc.left, gy, std::ptr::null_mut());
            windows_sys::Win32::Graphics::Gdi::LineTo(hdc, rc.right, gy);
        }
    }
    DeleteObject(grid_pen);

    // Orange crop border
    let orange_pen = CreatePen(PS_SOLID, 2, rgb(0xFF, 0x91, 0x00));
    SelectObject(hdc, orange_pen);
    Rectangle(hdc, rc.left, rc.top, rc.right, rc.bottom);

    // Corner L-handles + edge midpoint drag bars
    let hlen = (14.0 * scale).round() as i32;
    let hw = (3.0 * scale).round().max(2.0) as i32;
    let handle_brush = CreateSolidBrush(rgb(0xFF, 0x91, 0x00));
    let corners = [
        (rc.left, rc.top, 1, 1),
        (rc.right, rc.top, -1, 1),
        (rc.left, rc.bottom, 1, -1),
        (rc.right, rc.bottom, -1, -1),
    ];
    for (cx, cy, sx, sy) in corners {
        let h_rc = RECT {
            left: if sx > 0 { cx } else { cx - hlen },
            top: if sy > 0 { cy } else { cy - hw },
            right: if sx > 0 { cx + hlen } else { cx },
            bottom: if sy > 0 { cy + hw } else { cy },
        };
        let v_rc = RECT {
            left: if sx > 0 { cx } else { cx - hw },
            top: if sy > 0 { cy } else { cy - hlen },
            right: if sx > 0 { cx + hw } else { cx },
            bottom: if sy > 0 { cy + hlen } else { cy },
        };
        FillRect(hdc, &h_rc, handle_brush);
        FillRect(hdc, &v_rc, handle_brush);
    }
    // 4 edge midpoint handles (N, S, W, E)
    let mid_x = (rc.left + rc.right) / 2;
    let mid_y = (rc.top + rc.bottom) / 2;
    let bar_half = (12.0 * scale).round() as i32;
    let bar_thick = (3.0 * scale).round().max(2.0) as i32;
    let edge_handles = [
        RECT {
            left: mid_x - bar_half,
            top: rc.top - bar_thick / 2,
            right: mid_x + bar_half,
            bottom: rc.top + bar_thick,
        },
        RECT {
            left: mid_x - bar_half,
            top: rc.bottom - bar_thick,
            right: mid_x + bar_half,
            bottom: rc.bottom + bar_thick / 2,
        },
        RECT {
            left: rc.left - bar_thick / 2,
            top: mid_y - bar_half,
            right: rc.left + bar_thick,
            bottom: mid_y + bar_half,
        },
        RECT {
            left: rc.right - bar_thick,
            top: mid_y - bar_half,
            right: rc.right + bar_thick / 2,
            bottom: mid_y + bar_half,
        },
    ];
    for er in edge_handles {
        FillRect(hdc, &er, handle_brush);
    }
    DeleteObject(handle_brush);
    SelectObject(hdc, old_b);
    SelectObject(hdc, old_p);
    DeleteObject(orange_pen);
    DeleteObject(dim_pen);

    // Live true-pixel dimensions badge above/inside selection
    let (_, _, pw, ph) = crop.pixel_rect(img_w, img_h);
    let badge_txt = format!("{pw}×{ph}");
    let bh = (22.0 * scale).round() as i32;
    let bw = (88.0 * scale).round() as i32;
    let bx = ((rc.left + rc.right - bw) / 2).clamp(4, (vw - panel_width(scale) - bw - 4).max(4));
    let by = if rc.top > bh + 6 {
        rc.top - bh - 4
    } else {
        rc.top + 6
    };
    let b_rc = RECT {
        left: bx,
        top: by,
        right: bx + bw,
        bottom: by + bh,
    };
    let (fill, border) = (rgb(0x18, 0x18, 0x18), rgb(0xFF, 0x91, 0x00));
    round_rect(hdc, b_rc, fill, border, 6);
    let px = (11.5 * scale).round() as i32;
    let amber = rgb(0xFF, 0xAB, 0x40);
    let flags = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
    draw_text(hdc, &badge_txt, b_rc, amber, px, FW_SEMIBOLD, flags);

    // Dark side panel
    let (panel, items) = panel_layout(vw, vh, scale);
    let panel_brush = CreateSolidBrush(rgb(0x14, 0x14, 0x14));
    FillRect(hdc, &panel, panel_brush);
    DeleteObject(panel_brush);
    let line_brush = CreateSolidBrush(rgb(0x32, 0x32, 0x32));
    let edge = RECT {
        right: panel.left + 1,
        ..panel
    };
    FillRect(hdc, &edge, line_brush);
    DeleteObject(line_brush);

    let title = RECT {
        left: panel.left,
        top: (8.0 * scale).round() as i32,
        right: panel.right,
        bottom: (30.0 * scale).round() as i32,
    };
    let grey = rgb(0x8A, 0x8A, 0x8A);
    let title_px = (12.0 * scale).round() as i32;
    let center = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
    draw_text(hdc, "剪裁与旋转", title, grey, title_px, FW_NORMAL, center);

    let px = (12.5 * scale).round() as i32;
    let radius = (5.0 * scale).round() as i32;
    for (hit, r) in items {
        let hovered = crop.hover_btn == Some(hit);
        let (label, selected, primary) = match hit {
            PanelHit::Aspect(a) => (a.label(), crop.aspect == a, false),
            PanelHit::Rotate(1) => ("右转", false, false),
            PanelHit::Rotate(3) => ("左转", false, false),
            PanelHit::Rotate(_) => ("180°", false, false),
            PanelHit::Apply => ("保存", false, true),
            PanelHit::Cancel => ("取消", false, false),
        };
        let (fill, border, fg) = button_colors(primary, selected, hovered);
        round_rect(hdc, r, fill, border, radius);
        let flags = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        draw_text(hdc, label, r, fg, px, FW_NORMAL, flags);
    }
}

/// Export the cropped region directly from the source image at true pixel resolution
/// (independent of current viewer zoom level).
pub fn export_cropped_image(
    owner: HWND,
    src_path: &Path,
    rotation_quarters: u8,
    px: u32,
    py: u32,
    pw: u32,
    ph: u32,
) -> Result<Option<PathBuf>, String> {
    let filter_str = "PNG 图片 (*.png)\0*.png\0JPG 图片 (*.jpg;*.jpeg)\0*.jpg;*.jpeg\0WebP 图片 (*.webp)\0*.webp\0\0";
    let filter: Vec<u16> = filter_str.encode_utf16().collect();
    let title = to_wide("保存剪裁图片");

    let stem = src_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "cropped".to_string());
    let default_name = format!("{stem}_crop.png");
    let mut file_buf = vec![0u16; 1024];
    for (i, ch) in default_name.encode_utf16().enumerate() {
        if i + 1 < file_buf.len() {
            file_buf[i] = ch;
        }
    }
    let init_dir = src_path.parent().map(|p| to_wide(&p.to_string_lossy()));
    let def_ext = to_wide("png");

    let out_path = unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = file_buf.as_mut_ptr();
        ofn.nMaxFile = file_buf.len() as u32;
        ofn.lpstrInitialDir = init_dir
            .as_ref()
            .map(|d| d.as_ptr())
            .unwrap_or(std::ptr::null());
        ofn.lpstrTitle = title.as_ptr();
        ofn.lpstrDefExt = def_ext.as_ptr();
        ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST;

        if GetSaveFileNameW(&mut ofn) == 0 {
            return Ok(None);
        }
        let end = file_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(file_buf.len());
        PathBuf::from(String::from_utf16_lossy(&file_buf[..end]))
    };

    let mut img = open_for_export(src_path).map_err(|e| format!("读取原图失败: {e}"))?;
    img = rotate_quarters(img, rotation_quarters);
    let cw = pw.min(img.width().saturating_sub(px)).max(1);
    let ch = ph.min(img.height().saturating_sub(py)).max(1);
    let cropped = img.crop_imm(px, py, cw, ch);

    let ext = out_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "png".to_string());
    let fmt = match ext.as_str() {
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::WebP,
        _ => ImageFormat::Png,
    };
    save_image(&cropped, &out_path, fmt).map_err(|e| format!("保存失败: {e}"))?;
    Ok(Some(out_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(w: i32, h: i32) -> CropState {
        let mut crop = CropState::new();
        crop.open(w, h);
        crop
    }

    #[test]
    fn opens_with_the_whole_picture_selected() {
        assert_eq!(opened(640, 480).pixel_rect(640, 480), (0, 0, 640, 480));
    }

    #[test]
    fn aspect_presets_are_centred_and_maximal() {
        let mut crop = opened(1600, 900);
        crop.reset_to_aspect(CropAspect::R1_1, 1600, 900);
        assert_eq!(crop.pixel_rect(1600, 900), (350, 0, 900, 900));
        crop.reset_to_aspect(CropAspect::R16_9, 900, 900);
        assert_eq!(crop.pixel_rect(900, 900), (0, 197, 900, 506));
    }

    #[test]
    fn moving_the_selection_stops_at_the_edges() {
        let mut crop = opened(1000, 800);
        crop.reset_to_aspect(CropAspect::R1_1, 1000, 800);
        crop.begin_drag(CropHandle::Inside, 500.0, 400.0);
        crop.update_drag(5000.0, 5000.0, 1000, 800);
        assert_eq!(crop.pixel_rect(1000, 800), (200, 0, 800, 800));
    }

    #[test]
    fn dragging_a_corner_keeps_the_ratio_and_stays_inside() {
        let mut crop = opened(1000, 800);
        crop.reset_to_aspect(CropAspect::R4_3, 1000, 800);
        crop.begin_drag(CropHandle::SE, crop.x + crop.w, crop.y + crop.h);
        crop.update_drag(400.0, 700.0, 1000, 800);
        let (x, y, w, h) = crop.pixel_rect(1000, 800);
        assert!(x + w <= 1000 && y + h <= 800);
        assert!((w as f32 / h as f32 - 4.0 / 3.0).abs() < 0.02);
    }

    #[test]
    fn the_crop_view_leaves_room_for_the_panel() {
        let view = crop_view(1000, 1000, 800, 600, 1.0);
        assert!(view.x + view.w <= 800 - panel_width(1.0));
    }

    #[test]
    fn panel_buttons_fit_the_smallest_window_without_overlapping() {
        for scale in [1.0, 1.5, 2.0] {
            let (vw, vh) = ((360.0 * scale) as i32, (240.0 * scale) as i32);
            let (panel, items) = panel_layout(vw, vh, scale);
            for (i, (_, a)) in items.iter().enumerate() {
                assert!(a.left >= panel.left && a.right <= panel.right);
                assert!(a.top >= panel.top && a.bottom <= panel.bottom);
                for (_, b) in &items[i + 1..] {
                    let apart = a.right <= b.left || b.right <= a.left;
                    assert!(apart || a.bottom <= b.top || b.bottom <= a.top);
                }
            }
        }
    }
}
