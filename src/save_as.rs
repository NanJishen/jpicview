use crate::util::{browse_folder, dpi_scale, enable_dark_title_bar, module_handle, rgb, to_wide, BackBuffer};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbImage};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW,
    EndPaint, FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromWindow, RoundRect,
    SelectObject, SetBkMode, SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, FW_NORMAL, FW_SEMIBOLD, HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
    PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetMessageW, LoadCursorW, MessageBoxW, RegisterClassW, SetCursor, SetForegroundWindow,
    ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, IDC_ARROW, IDC_HAND, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, MSG, SW_SHOW, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW, WS_CAPTION, WS_EX_DLGMODALFRAME,
    WS_POPUP, WS_SYSMENU,
};

const SAVE_AS_CLASS: &str = "jpicview_SaveAs";

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveFormat {
    Png,
    Jpg,
    WebP,
    Ico,
}

impl SaveFormat {
    const ALL: [SaveFormat; 4] = [
        SaveFormat::Png,
        SaveFormat::Jpg,
        SaveFormat::WebP,
        SaveFormat::Ico,
    ];

    fn label(self) -> &'static str {
        match self {
            SaveFormat::Png => "PNG",
            SaveFormat::Jpg => "JPG",
            SaveFormat::WebP => "WebP",
            SaveFormat::Ico => "ICO",
        }
    }

    fn ext(self) -> &'static str {
        match self {
            SaveFormat::Png => "png",
            SaveFormat::Jpg => "jpg",
            SaveFormat::WebP => "webp",
            SaveFormat::Ico => "ico",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SizeOption {
    Pct(u32),
    MaxEdge(u32),
}

impl SizeOption {
    const ALL: [SizeOption; 8] = [
        SizeOption::Pct(100),
        SizeOption::Pct(75),
        SizeOption::Pct(50),
        SizeOption::Pct(25),
        SizeOption::Pct(150),
        SizeOption::MaxEdge(3840),
        SizeOption::MaxEdge(1920),
        SizeOption::MaxEdge(1080),
    ];

    fn label(self) -> &'static str {
        match self {
            SizeOption::Pct(100) => "100%",
            SizeOption::Pct(75) => "75%",
            SizeOption::Pct(50) => "50%",
            SizeOption::Pct(25) => "25%",
            SizeOption::Pct(150) => "150%",
            SizeOption::MaxEdge(3840) => "≤ 3840",
            SizeOption::MaxEdge(1920) => "≤ 1920",
            SizeOption::MaxEdge(1080) => "≤ 1080",
            SizeOption::Pct(_) | SizeOption::MaxEdge(_) => "100%",
        }
    }

    fn target_dims(self, src_w: u32, src_h: u32, fmt: SaveFormat) -> (u32, u32) {
        let (mut tw, mut th) = match self {
            SizeOption::Pct(p) => {
                let s = p as f32 / 100.0;
                (
                    (src_w as f32 * s).round().max(1.0) as u32,
                    (src_h as f32 * s).round().max(1.0) as u32,
                )
            }
            SizeOption::MaxEdge(limit) => {
                let max_dim = src_w.max(src_h);
                if max_dim > limit {
                    let s = limit as f32 / max_dim as f32;
                    (
                        (src_w as f32 * s).round().max(1.0) as u32,
                        (src_h as f32 * s).round().max(1.0) as u32,
                    )
                } else {
                    (src_w, src_h)
                }
            }
        };
        // ICO format supports at most 256×256 per entry
        if fmt == SaveFormat::Ico && (tw > 256 || th > 256) {
            let s = 256.0 / tw.max(th) as f32;
            tw = (tw as f32 * s).round().max(1.0) as u32;
            th = (th as f32 * s).round().max(1.0) as u32;
        }
        (tw, th)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathMode {
    SourceDir,
    CustomDir,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitItem {
    PathSource,
    PathCustom,
    Format(usize),
    Size(usize),
    Save,
    Cancel,
}

struct SaveAsState {
    hwnd: HWND,
    done: bool,
    src_path: PathBuf,
    src_w: u32,
    src_h: u32,
    rotation_quarters: u8,
    path_mode: PathMode,
    custom_dir: Option<PathBuf>,
    format: SaveFormat,
    size_opt: SizeOption,
    hover: Option<HitItem>,
    back: BackBuffer,
}

impl SaveAsState {
    fn new(src_path: PathBuf, src_w: u32, src_h: u32, rotation_quarters: u8) -> Self {
        Self {
            hwnd: std::ptr::null_mut(),
            done: false,
            src_path,
            src_w,
            src_h,
            rotation_quarters,
            path_mode: PathMode::SourceDir,
            custom_dir: None,
            format: SaveFormat::Png,
            size_opt: SizeOption::Pct(100),
            hover: None,
            back: BackBuffer::new(),
        }
    }

    fn effective_dir(&self) -> PathBuf {
        match self.path_mode {
            PathMode::SourceDir => self
                .src_path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from(".")),
            PathMode::CustomDir => self
                .custom_dir
                .clone()
                .or_else(|| self.src_path.parent().map(|p| p.to_path_buf()))
                .unwrap_or_else(|| PathBuf::from(".")),
        }
    }

    fn build_output_path(&self) -> PathBuf {
        let dir = self.effective_dir();
        let stem = self
            .src_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "image".to_string());
        let ext = self.format.ext();
        let candidate = dir.join(format!("{stem}.{ext}"));
        if candidate != self.src_path && !candidate.exists() {
            return candidate;
        }
        for i in 1..=999 {
            let next = dir.join(format!("{stem}_{i}.{ext}"));
            if next != self.src_path && !next.exists() {
                return next;
            }
        }
        dir.join(format!("{stem}_export.{ext}"))
    }
}

thread_local! {
    static SAVE_AS: RefCell<Option<SaveAsState>> = const { RefCell::new(None) };
}

fn layout_items(scale: f32, vw: i32) -> Vec<(HitItem, RECT)> {
    let s = |v: f32| (v * scale).round() as i32;
    let pad = s(22.0);
    let mut items = Vec::with_capacity(16);

    // Row 1: Path mode buttons
    let y1 = s(44.0);
    items.push((
        HitItem::PathSource,
        RECT {
            left: pad,
            top: y1,
            right: pad + s(96.0),
            bottom: y1 + s(32.0),
        },
    ));
    items.push((
        HitItem::PathCustom,
        RECT {
            left: pad + s(106.0),
            top: y1,
            right: pad + s(202.0),
            bottom: y1 + s(32.0),
        },
    ));

    // Row 2: Format buttons (4 in one row)
    let y2 = s(142.0);
    let fmt_w = (vw - pad * 2 - s(30.0)) / 4;
    for i in 0..4 {
        let left = pad + i as i32 * (fmt_w + s(10.0));
        items.push((
            HitItem::Format(i),
            RECT {
                left,
                top: y2,
                right: left + fmt_w,
                bottom: y2 + s(34.0),
            },
        ));
    }

    // Row 3: Size options (2 rows of 4)
    let y3 = s(212.0);
    let sz_w = (vw - pad * 2 - s(30.0)) / 4;
    for i in 0..8 {
        let col = (i % 4) as i32;
        let row = (i / 4) as i32;
        let left = pad + col * (sz_w + s(10.0));
        let top = y3 + row * s(42.0);
        items.push((
            HitItem::Size(i),
            RECT {
                left,
                top,
                right: left + sz_w,
                bottom: top + s(34.0),
            },
        ));
    }

    // Footer: Save / Cancel
    let yf = s(342.0);
    let btn_w = s(96.0);
    let btn_h = s(36.0);
    items.push((
        HitItem::Cancel,
        RECT {
            left: vw - pad - btn_w,
            top: yf,
            right: vw - pad,
            bottom: yf + btn_h,
        },
    ));
    items.push((
        HitItem::Save,
        RECT {
            left: vw - pad - btn_w * 2 - s(12.0),
            top: yf,
            right: vw - pad - btn_w - s(12.0),
            bottom: yf + btn_h,
        },
    ));

    items
}

fn hit_test(x: i32, y: i32, scale: f32, vw: i32) -> Option<HitItem> {
    for (item, r) in layout_items(scale, vw) {
        if x >= r.left && x < r.right && y >= r.top && y < r.bottom {
            return Some(item);
        }
    }
    None
}

unsafe fn draw_chip(
    hdc: HDC,
    rc: RECT,
    text: &str,
    selected: bool,
    hovered: bool,
    primary: bool,
    scale: f32,
) {
    let radius = (6.0 * scale).round() as i32;
    let (fill, border, text_color) = if primary {
        if hovered {
            (rgb(0xFF, 0xA3, 0x26), rgb(0xFF, 0xA3, 0x26), rgb(0x14, 0x14, 0x14))
        } else {
            (rgb(0xFF, 0x91, 0x00), rgb(0xFF, 0x91, 0x00), rgb(0x14, 0x14, 0x14))
        }
    } else if selected {
        (rgb(0x36, 0x28, 0x17), rgb(0xFF, 0x91, 0x00), rgb(0xFF, 0xAB, 0x40))
    } else if hovered {
        (rgb(0x2E, 0x2E, 0x2E), rgb(0x5E, 0x5E, 0x5E), rgb(0xF0, 0xF0, 0xF0))
    } else {
        (rgb(0x24, 0x24, 0x24), rgb(0x3A, 0x3A, 0x3A), rgb(0xD8, 0xD8, 0xD8))
    };

    let brush = CreateSolidBrush(fill);
    let pen = CreatePen(PS_SOLID, 1, border);
    let old_b = SelectObject(hdc, brush);
    let old_p = SelectObject(hdc, pen);
    RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
    SelectObject(hdc, old_b);
    SelectObject(hdc, old_p);
    DeleteObject(brush);
    DeleteObject(pen);

    let font_size = (13.0 * scale).round() as i32;
    let face = to_wide("Microsoft YaHei UI");
    let font = CreateFontW(
        -font_size,
        0,
        0,
        0,
        if selected || primary {
            FW_SEMIBOLD as i32
        } else {
            FW_NORMAL as i32
        },
        0,
        0,
        0,
        1,
        0,
        0,
        0,
        0,
        face.as_ptr(),
    );
    let old_font = SelectObject(hdc, font);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, text_color);
    let mut wide = to_wide(text);
    let mut text_rc = rc;
    DrawTextW(
        hdc,
        wide.as_mut_ptr(),
        -1,
        &mut text_rc,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );
    SelectObject(hdc, old_font);
    DeleteObject(font);
}

unsafe fn draw_label(hdc: HDC, left: i32, top: i32, right: i32, bottom: i32, text: &str, color: u32, size: f32, scale: f32) {
    let font_size = (size * scale).round() as i32;
    let face = to_wide("Microsoft YaHei UI");
    let font = CreateFontW(
        -font_size,
        0,
        0,
        0,
        FW_NORMAL as i32,
        0,
        0,
        0,
        1,
        0,
        0,
        0,
        0,
        face.as_ptr(),
    );
    let old_font = SelectObject(hdc, font);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, color);
    let mut wide = to_wide(text);
    let mut rc = RECT {
        left,
        top,
        right,
        bottom,
    };
    DrawTextW(
        hdc,
        wide.as_mut_ptr(),
        -1,
        &mut rc,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    SelectObject(hdc, old_font);
    DeleteObject(font);
}

fn perform_save(
    src_path: &Path,
    out_path: &Path,
    rotation_quarters: u8,
    fmt: SaveFormat,
    size_opt: SizeOption,
) -> Result<(u32, u32), String> {
    let mut img = image::open(src_path).map_err(|e| format!("读取原图失败: {e}"))?;
    img = match rotation_quarters % 4 {
        1 => img.rotate90(),
        2 => img.rotate180(),
        3 => img.rotate270(),
        _ => img,
    };

    let (tw, th) = size_opt.target_dims(img.width(), img.height(), fmt);
    if tw != img.width() || th != img.height() {
        img = img.resize_exact(tw, th, FilterType::Lanczos3);
    }

    match fmt {
        SaveFormat::Png => {
            img.save_with_format(out_path, ImageFormat::Png)
                .map_err(|e| format!("保存 PNG 失败: {e}"))?;
        }
        SaveFormat::Jpg => {
            let rgb_img: RgbImage = flatten_to_rgb(&img);
            DynamicImage::ImageRgb8(rgb_img)
                .save_with_format(out_path, ImageFormat::Jpeg)
                .map_err(|e| format!("保存 JPG 失败: {e}"))?;
        }
        SaveFormat::WebP => {
            img.save_with_format(out_path, ImageFormat::WebP)
                .map_err(|e| format!("保存 WebP 失败: {e}"))?;
        }
        SaveFormat::Ico => {
            img.save_with_format(out_path, ImageFormat::Ico)
                .map_err(|e| format!("保存 ICO 失败: {e}"))?;
        }
    }
    Ok((tw, th))
}

fn flatten_to_rgb(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = RgbImage::new(w, h);
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = px[3] as u32;
        if a == 255 {
            out.put_pixel(x, y, image::Rgb([px[0], px[1], px[2]]));
        } else {
            let inv = 255 - a;
            let r = (px[0] as u32 * a + 255 * inv) / 255;
            let g = (px[1] as u32 * a + 255 * inv) / 255;
            let b = (px[2] as u32 * a + 255 * inv) / 255;
            out.put_pixel(x, y, image::Rgb([r as u8, g as u8, b as u8]));
        }
    }
    out
}

fn ensure_class_registered() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| unsafe {
        let class_name = to_wide(SAVE_AS_CLASS);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(save_as_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module_handle(),
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);
    });
}

/// Show modal dark-themed Save As dialog.
pub fn show_save_as_dialog(
    owner: HWND,
    src_path: PathBuf,
    src_w: u32,
    src_h: u32,
    rotation_quarters: u8,
) {
    ensure_class_registered();

    SAVE_AS.with(|s| {
        *s.borrow_mut() = Some(SaveAsState::new(
            src_path,
            src_w,
            src_h,
            rotation_quarters,
        ));
    });

    unsafe {
        let scale = dpi_scale(owner);
        let win_w = (460.0 * scale).round() as i32;
        let win_h = (432.0 * scale).round() as i32;

        let monitor = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let (x, y) = if GetMonitorInfoW(monitor, &mut mi) != 0 {
            let work = mi.rcWork;
            (
                work.left + ((work.right - work.left) - win_w) / 2,
                work.top + ((work.bottom - work.top) - win_h) / 2,
            )
        } else {
            (200, 200)
        };

        let class_name = to_wide(SAVE_AS_CLASS);
        let title = to_wide("另存为");
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            win_w,
            win_h,
            owner,
            std::ptr::null_mut(),
            module_handle(),
            std::ptr::null(),
        );
        if hwnd.is_null() {
            SAVE_AS.with(|s| *s.borrow_mut() = None);
            return;
        }

        enable_dark_title_bar(hwnd);

        SAVE_AS.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.hwnd = hwnd;
            }
        });

        EnableWindow(owner, 0);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);

        // Local modal message loop
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            let done = SAVE_AS.with(|s| s.borrow().as_ref().map(|st| st.done).unwrap_or(true));
            if done {
                break;
            }
        }

        EnableWindow(owner, 1);
        SetForegroundWindow(owner);
        SAVE_AS.with(|s| *s.borrow_mut() = None);
    }
}

unsafe fn paint_save_as(hwnd: HWND) {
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
    let s = |v: f32| (v * scale).round() as i32;
    let pad = s(22.0);

    SAVE_AS.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return;
        };
        if !st.back.ensure(hdc, vw, vh) {
            return;
        }
        let back = st.back.dc;

        let bg = CreateSolidBrush(rgb(0x1A, 0x1A, 0x1A));
        FillRect(back, &rc, bg);
        DeleteObject(bg);

        let heading = rgb(0xA8, 0xA8, 0xA8);
        let dim = rgb(0x7A, 0x7A, 0x7A);
        let accent = rgb(0xFF, 0xAB, 0x40);

        draw_label(back, pad, s(16.0), vw - pad, s(38.0), "保存路径", heading, 13.0, scale);
        let dir_str = st.effective_dir().to_string_lossy().into_owned();
        draw_label(back, pad, s(82.0), vw - pad, s(106.0), &dir_str, dim, 12.0, scale);

        draw_label(back, pad, s(116.0), vw - pad, s(138.0), "格式", heading, 13.0, scale);
        draw_label(back, pad, s(186.0), vw - pad, s(208.0), "尺寸", heading, 13.0, scale);

        let (tw, th) = st.size_opt.target_dims(st.src_w, st.src_h, st.format);
        let out_name = st
            .build_output_path()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let preview = format!("输出: {tw}×{th}  →  {out_name}");
        draw_label(back, pad, s(298.0), vw - pad, s(324.0), &preview, accent, 12.5, scale);

        for (item, r) in layout_items(scale, vw) {
            let hovered = st.hover == Some(item);
            match item {
                HitItem::PathSource => draw_chip(
                    back,
                    r,
                    "源目录",
                    st.path_mode == PathMode::SourceDir,
                    hovered,
                    false,
                    scale,
                ),
                HitItem::PathCustom => draw_chip(
                    back,
                    r,
                    "选择目录",
                    st.path_mode == PathMode::CustomDir,
                    hovered,
                    false,
                    scale,
                ),
                HitItem::Format(i) => {
                    let f = SaveFormat::ALL[i];
                    draw_chip(back, r, f.label(), st.format == f, hovered, false, scale);
                }
                HitItem::Size(i) => {
                    let sz = SizeOption::ALL[i];
                    draw_chip(
                        back,
                        r,
                        sz.label(),
                        st.size_opt == sz,
                        hovered,
                        false,
                        scale,
                    );
                }
                HitItem::Save => draw_chip(back, r, "保存", false, hovered, true, scale),
                HitItem::Cancel => draw_chip(back, r, "取消", false, hovered, false, scale),
            }
        }

        BitBlt(hdc, 0, 0, vw, vh, back, 0, 0, SRCCOPY);
    });

    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn save_as_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_save_as(hwnd);
            0
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetClientRect(hwnd, &mut rc);
            let vw = (rc.right - rc.left).max(1);
            let hit = hit_test(x, y, dpi_scale(hwnd), vw);
            SetCursor(LoadCursorW(
                std::ptr::null_mut(),
                if hit.is_some() { IDC_HAND } else { IDC_ARROW },
            ));
            let changed = SAVE_AS.with(|cell| {
                let mut b = cell.borrow_mut();
                if let Some(st) = b.as_mut() {
                    if st.hover != hit {
                        st.hover = hit;
                        return true;
                    }
                }
                false
            });
            if changed {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetClientRect(hwnd, &mut rc);
            let vw = (rc.right - rc.left).max(1);
            let Some(hit) = hit_test(x, y, dpi_scale(hwnd), vw) else {
                return 0;
            };

            match hit {
                HitItem::PathSource => {
                    SAVE_AS.with(|c| {
                        if let Some(st) = c.borrow_mut().as_mut() {
                            st.path_mode = PathMode::SourceDir;
                        }
                    });
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                HitItem::PathCustom => {
                    if let Some(dir) = browse_folder(hwnd, "选择保存目录") {
                        SAVE_AS.with(|c| {
                            if let Some(st) = c.borrow_mut().as_mut() {
                                st.custom_dir = Some(dir);
                                st.path_mode = PathMode::CustomDir;
                            }
                        });
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                }
                HitItem::Format(i) => {
                    SAVE_AS.with(|c| {
                        if let Some(st) = c.borrow_mut().as_mut() {
                            st.format = SaveFormat::ALL[i];
                        }
                    });
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                HitItem::Size(i) => {
                    SAVE_AS.with(|c| {
                        if let Some(st) = c.borrow_mut().as_mut() {
                            st.size_opt = SizeOption::ALL[i];
                        }
                    });
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                HitItem::Save => {
                    let job = SAVE_AS.with(|c| {
                        c.borrow().as_ref().map(|st| {
                            (
                                st.src_path.clone(),
                                st.build_output_path(),
                                st.rotation_quarters,
                                st.format,
                                st.size_opt,
                            )
                        })
                    });
                    if let Some((src, out, rot, fmt, sz)) = job {
                        match perform_save(&src, &out, rot, fmt, sz) {
                            Ok((tw, th)) => {
                                let msg = to_wide(&format!(
                                    "已保存: {}\n尺寸: {tw}×{th}",
                                    out.to_string_lossy()
                                ));
                                let title = to_wide("另存为");
                                MessageBoxW(
                                    hwnd,
                                    msg.as_ptr(),
                                    title.as_ptr(),
                                    MB_OK | MB_ICONINFORMATION,
                                );
                                DestroyWindow(hwnd);
                            }
                            Err(e) => {
                                let msg = to_wide(&e);
                                let title = to_wide("保存失败");
                                MessageBoxW(hwnd, msg.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
                            }
                        }
                    }
                }
                HitItem::Cancel => {
                    DestroyWindow(hwnd);
                }
            }
            0
        }
        WM_KEYDOWN => {
            if wparam == 0x1B {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            SAVE_AS.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.done = true;
                    st.back.release();
                    st.hwnd = std::ptr::null_mut();
                }
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
