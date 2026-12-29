use crate::icon::load_app_icon;
use crate::util::{dpi_scale, module_handle, rgb, to_wide, BackBuffer};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetMonitorInfoW,
    InvalidateRect, MonitorFromWindow, RoundRect, ScreenToClient, SelectObject, SetBkMode,
    SetBrushOrgEx, SetStretchBltMode, SetTextColor, StretchBlt, UpdateWindow, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, COLORONCOLOR, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    FW_NORMAL, FW_SEMIBOLD, HALFTONE, HBITMAP, HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL,
};
use windows_sys::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, SHBrowseForFolderW, SHGetPathFromIDListW,
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, HDROP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos,
    GetWindowLongPtrW, LoadCursorW, PostMessageW, RegisterClassW, SetCursor, SetForegroundWindow,
    SetWindowPos, SetWindowTextW, ShowWindow, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW,
    GWL_EXSTYLE, GWL_STYLE, IDC_ARROW, IDC_HAND, SC_MINIMIZE, SWP_NOZORDER, SW_RESTORE, SW_SHOW,
    WM_APP, WM_CLOSE, WM_CREATE, WM_DESTROY, WM_DROPFILES, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_SIZE, WM_SYSCOMMAND, WNDCLASSW, WS_EX_ACCEPTFILES, WS_OVERLAPPEDWINDOW,
};

const VIEWER_CLASS: &str = "jpicview_Viewer";
pub const WM_VIEWER_QUIT_APP: u32 = WM_APP + 10;
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;

const SUPPORTED_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "bmp", "gif", "webp", "ico", "tif", "tiff",
];

fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn is_supported_image(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|s| s.to_str())
            .map(|ext| SUPPORTED_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
            .unwrap_or(false)
}

fn list_images_in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_supported_image(p))
        .collect();
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    files
}

fn enable_dark_title_bar(hwnd: HWND) {
    unsafe {
        let dark: i32 = 1;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EmptyBtn {
    OpenImage,
    OpenFolder,
}

fn empty_button_rects(vw: i32, vh: i32, scale: f32) -> (RECT, RECT) {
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

fn hit_test_empty_btn(x: i32, y: i32, vw: i32, vh: i32, scale: f32) -> Option<EmptyBtn> {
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

/// Decoded image stored directly in a GDI DIB section (single memory copy, fast BitBlt/StretchBlt).
struct LoadedImage {
    width: i32,
    height: i32,
    file_size: u64,
    dc: HDC,
    bmp: HBITMAP,
}

impl LoadedImage {
    fn load(path: &Path) -> Result<Self, String> {
        let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let dyn_img = image::open(path).map_err(|e| format!("无法打开图片: {e}"))?;
        let rgba = dyn_img.to_rgba8();
        let w = rgba.width() as i32;
        let h = rgba.height() as i32;
        if w <= 0 || h <= 0 {
            return Err("图片尺寸无效".to_string());
        }
        let raw = rgba.into_raw();

        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return Err("创建绘图上下文失败".to_string());
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed()],
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return Err("创建位图缓冲失败".to_string());
            }
            SelectObject(dc, bmp);

            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w as usize) * (h as usize) * 4);
            let tile = 12i32;
            for y in 0..h {
                let ty = y / tile;
                let row_off = (y * w * 4) as usize;
                for x in 0..w {
                    let idx = row_off + (x * 4) as usize;
                    let r = raw[idx] as u32;
                    let g = raw[idx + 1] as u32;
                    let b = raw[idx + 2] as u32;
                    let a = raw[idx + 3] as u32;

                    let (out_r, out_g, out_b) = if a == 255 {
                        (r, g, b)
                    } else {
                        let bg = if ((x / tile) + ty) & 1 == 0 {
                            0x2Au32
                        } else {
                            0x36u32
                        };
                        let inv = 255 - a;
                        (
                            (r * a + bg * inv) / 255,
                            (g * a + bg * inv) / 255,
                            (b * a + bg * inv) / 255,
                        )
                    };

                    dst[idx] = out_b as u8;
                    dst[idx + 1] = out_g as u8;
                    dst[idx + 2] = out_r as u8;
                    dst[idx + 3] = 255;
                }
            }

            Ok(Self {
                width: w,
                height: h,
                file_size,
                dc,
                bmp,
            })
        }
    }
}

impl Drop for LoadedImage {
    fn drop(&mut self) {
        unsafe {
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
            }
        }
    }
}

struct ViewerState {
    host_hwnd: HWND,
    hwnd: HWND,
    image: Option<LoadedImage>,
    current_path: Option<PathBuf>,
    error_msg: Option<String>,
    hovered_btn: Option<EmptyBtn>,
    last_title: String,
    zoom: f32,
    fit_mode: bool,
    pan_x: f32,
    pan_y: f32,
    dragging: bool,
    drag_start_screen: POINT,
    drag_orig_pan_x: f32,
    drag_orig_pan_y: f32,
    /// Reusable window backbuffer.
    back: BackBuffer,
    /// Cached scaled image surface so panning/dragging only runs a single fast BitBlt.
    scaled: BackBuffer,
    scaled_nearest: bool,
}

impl ViewerState {
    fn new() -> Self {
        Self {
            host_hwnd: std::ptr::null_mut(),
            hwnd: std::ptr::null_mut(),
            image: None,
            current_path: None,
            error_msg: None,
            hovered_btn: None,
            last_title: String::new(),
            zoom: 1.0,
            fit_mode: true,
            pan_x: 0.0,
            pan_y: 0.0,
            dragging: false,
            drag_start_screen: POINT { x: 0, y: 0 },
            drag_orig_pan_x: 0.0,
            drag_orig_pan_y: 0.0,
            back: BackBuffer::new(),
            scaled: BackBuffer::new(),
            scaled_nearest: false,
        }
    }

    fn effective_zoom(&self, view_w: i32, view_h: i32) -> f32 {
        if let Some(img) = &self.image {
            if self.fit_mode && view_w > 0 && view_h > 0 && img.width > 0 && img.height > 0 {
                let zx = view_w as f32 / img.width as f32;
                let zy = view_h as f32 / img.height as f32;
                zx.min(zy).min(1.0)
            } else {
                self.zoom
            }
        } else {
            1.0
        }
    }

    fn invalidate_scaled_cache(&mut self) {
        self.scaled.release();
    }

    /// Resize the viewer window to match the given image dimensions,
    /// clamped comfortably within the current monitor's work area.
    fn compute_window_rect(hwnd: HWND, img_w: i32, img_h: i32) -> Option<(i32, i32, i32, i32)> {
        if hwnd.is_null() || img_w <= 0 || img_h <= 0 {
            return None;
        }
        unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut mi) == 0 {
                return None;
            }
            let work = mi.rcWork;
            let work_w = (work.right - work.left).max(400);
            let work_h = (work.bottom - work.top).max(300);

            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = dpi as f32 / 96.0;

            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let mut frame = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            AdjustWindowRectExForDpi(&mut frame, style, 0, ex_style, dpi);
            let border_w = (frame.right - frame.left).max(0);
            let border_h = (frame.bottom - frame.top).max(0);

            let max_cw = ((work_w as f32 * 0.85) as i32 - border_w).max(320);
            let max_ch = ((work_h as f32 * 0.85) as i32 - border_h).max(220);

            let mut cw = img_w as f32;
            let mut ch = img_h as f32;
            let down_scale = (max_cw as f32 / cw).min(max_ch as f32 / ch).min(1.0);
            cw *= down_scale;
            ch *= down_scale;

            let min_cw = (360.0 * scale).min(max_cw as f32);
            let min_ch = (240.0 * scale).min(max_ch as f32);
            if cw < min_cw || ch < min_ch {
                let up_scale = (min_cw / cw)
                    .max(min_ch / ch)
                    .min((max_cw as f32 / cw).min(max_ch as f32 / ch));
                cw *= up_scale;
                ch *= up_scale;
            }

            let win_w = cw.round() as i32 + border_w;
            let win_h = ch.round() as i32 + border_h;
            let win_x = work.left + (work_w - win_w) / 2;
            let win_y = work.top + (work_h - win_h) / 2;
            Some((win_x, win_y, win_w, win_h))
        }
    }

    fn format_title(&self, vw: i32, vh: i32) -> String {
        if let (Some(img), Some(path)) = (&self.image, &self.current_path) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let pct = (self.effective_zoom(vw, vh) * 100.0).round() as i32;
            let size_str = format_file_size(img.file_size);
            format!("{name}·{}×{}·{pct}%·{size_str}", img.width, img.height)
        } else {
            "jpicview".to_string()
        }
    }

    /// Release image, caches, and backbuffer immediately when closing/hiding to tray.
    fn release_current_image(&mut self) {
        self.image = None;
        self.current_path = None;
        self.error_msg = None;
        self.hovered_btn = None;
        self.last_title.clear();
        self.dragging = false;
        self.scaled.release();
        self.back.release();
    }
}

thread_local! {
    static VIEWER: RefCell<ViewerState> = RefCell::new(ViewerState::new());
}

/// Update window title WITHOUT holding any RefCell borrow across SetWindowTextW,
/// and skip redundant updates when the title string is unchanged.
fn sync_viewer_title() {
    let hwnd = VIEWER.with(|v| v.borrow().hwnd);
    if hwnd.is_null() {
        return;
    }
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(hwnd, &mut rc) };
    let vw = (rc.right - rc.left).max(1);
    let vh = (rc.bottom - rc.top).max(1);

    let new_title = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        let t = st.format_title(vw, vh);
        if t == st.last_title {
            None
        } else {
            st.last_title = t.clone();
            Some(t)
        }
    });

    if let Some(title) = new_title {
        let w = to_wide(&title);
        unsafe { SetWindowTextW(hwnd, w.as_ptr()) };
    }
}

/// Load an image safely without holding any RefCell borrow across synchronous Win32 messages.
fn load_image_and_refresh(path: PathBuf, resize_to_image: bool) {
    let loaded = LoadedImage::load(&path);
    let (hwnd, img_dims) = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.invalidate_scaled_cache();
        let dims = match loaded {
            Ok(img) => {
                let d = (img.width, img.height);
                st.image = Some(img);
                st.current_path = Some(path);
                st.error_msg = None;
                st.hovered_btn = None;
                st.fit_mode = true;
                st.zoom = 1.0;
                st.pan_x = 0.0;
                st.pan_y = 0.0;
                Some(d)
            }
            Err(err) => {
                st.image = None;
                st.current_path = None;
                st.error_msg = Some(err);
                None
            }
        };
        (st.hwnd, dims)
    });

    if resize_to_image {
        if let Some((iw, ih)) = img_dims {
            if let Some((x, y, w, h)) = ViewerState::compute_window_rect(hwnd, iw, ih) {
                unsafe {
                    SetWindowPos(hwnd, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER);
                }
            }
        }
    }

    sync_viewer_title();
    if !hwnd.is_null() {
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }
}

fn step_sibling_image(delta: isize) {
    let next_path = VIEWER.with(|v| {
        let st = v.borrow();
        let current = st.current_path.as_ref()?;
        let dir = current.parent()?;
        let mut files = list_images_in_dir(dir);
        if files.is_empty() {
            return None;
        }
        let cur_idx = files.iter().position(|p| p == current).unwrap_or(0) as isize;
        let len = files.len() as isize;
        let next_idx = ((cur_idx + delta) % len + len) % len;
        Some(files.swap_remove(next_idx as usize))
    });
    if let Some(p) = next_path {
        load_image_and_refresh(p, true);
    }
}

fn ensure_class_registered() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| unsafe {
        let class_name = to_wide(VIEWER_CLASS);
        let hinst = module_handle();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(viewer_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: load_app_icon(32, 32),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);
    });
}

pub fn set_host_hwnd(host_hwnd: HWND) {
    VIEWER.with(|v| {
        v.borrow_mut().host_hwnd = host_hwnd;
    });
}

pub fn show_viewer(path: Option<PathBuf>) {
    ensure_class_registered();

    let hwnd = VIEWER.with(|v| v.borrow().hwnd);
    let hwnd = if hwnd.is_null() {
        unsafe {
            let class_name = to_wide(VIEWER_CLASS);
            let title = to_wide("极限看图");
            let init_w = 720;
            let init_h = 460;
            let created = CreateWindowExW(
                WS_EX_ACCEPTFILES,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                init_w,
                init_h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                module_handle(),
                std::ptr::null(),
            );
            if !created.is_null() {
                enable_dark_title_bar(created);
                DragAcceptFiles(created, 1);
                // Center default blank viewer window on the current monitor work area
                let monitor = MonitorFromWindow(created, MONITOR_DEFAULTTONEAREST);
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(monitor, &mut mi) != 0 {
                    let work = mi.rcWork;
                    let scale = dpi_scale(created);
                    let w = (init_w as f32 * scale).round() as i32;
                    let h = (init_h as f32 * scale).round() as i32;
                    let x = work.left + ((work.right - work.left) - w) / 2;
                    let y = work.top + ((work.bottom - work.top) - h) / 2;
                    SetWindowPos(created, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER);
                }
            }
            created
        }
    } else {
        hwnd
    };

    if hwnd.is_null() {
        return;
    }

    if let Some(p) = path {
        load_image_and_refresh(p, true);
    } else {
        sync_viewer_title();
    }

    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}

pub fn open_image_dialog(owner: HWND) {
    let filter_str = "图片文件 (*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.ico;*.tif;*.tiff)\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.ico;*.tif;*.tiff\0所有文件 (*.*)\0*.*\0\0";
    let filter: Vec<u16> = filter_str.encode_utf16().collect();
    let title = to_wide("打开图片");
    let mut file_buf = vec![0u16; 1024];

    unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = file_buf.as_mut_ptr();
        ofn.nMaxFile = file_buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY;

        if GetOpenFileNameW(&mut ofn) != 0 {
            let end = file_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(file_buf.len());
            let path = PathBuf::from(String::from_utf16_lossy(&file_buf[..end]));
            show_viewer(Some(path));
        }
    }
}

pub fn open_folder_dialog(owner: HWND) {
    unsafe {
        let title = to_wide("选择包含图片的目录");
        let bi = BROWSEINFOW {
            hwndOwner: owner,
            pidlRoot: std::ptr::null_mut(),
            pszDisplayName: std::ptr::null_mut(),
            lpszTitle: title.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            lpfn: None,
            lParam: 0,
            iImage: 0,
        };
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return;
        }
        let mut path_buf = vec![0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
        CoTaskMemFree(pidl as *const core::ffi::c_void);
        if ok == 0 {
            return;
        }
        let end = path_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(path_buf.len());
        let dir = PathBuf::from(String::from_utf16_lossy(&path_buf[..end]));
        let files = list_images_in_dir(&dir);
        if let Some(first) = files.into_iter().next() {
            show_viewer(Some(first));
        } else {
            let target = VIEWER.with(|v| {
                let mut st = v.borrow_mut();
                st.image = None;
                st.current_path = None;
                st.scaled.release();
                st.error_msg = Some("该目录中没有找到支持的图片".to_string());
                st.hwnd
            });
            sync_viewer_title();
            if !target.is_null() {
                InvalidateRect(target, std::ptr::null(), 0);
            }
        }
    }
}

pub fn hide_to_tray() {
    let hwnd = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.release_current_image();
        st.hwnd
    });
    if !hwnd.is_null() {
        unsafe { DestroyWindow(hwnd) };
    }
}

unsafe fn draw_dark_button(hdc: HDC, rc: RECT, text: &str, hovered: bool, scale: f32) {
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

    let brush = CreateSolidBrush(fill);
    let pen = CreatePen(PS_SOLID, 1, border);
    let old_b = SelectObject(hdc, brush);
    let old_p = SelectObject(hdc, pen);
    RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
    SelectObject(hdc, old_b);
    SelectObject(hdc, old_p);
    DeleteObject(brush);
    DeleteObject(pen);

    let font_size = (14.5 * scale).round() as i32;
    let face = to_wide("Microsoft YaHei UI");
    let font = CreateFontW(
        -font_size,
        0,
        0,
        0,
        FW_SEMIBOLD as i32,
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

unsafe fn paint_viewer(hwnd: HWND) {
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

        if st.image.is_some() {
            let z = st.effective_zoom(vw, vh);
            let (img_w, img_h, img_dc) = {
                let img = st.image.as_ref().unwrap();
                (img.width, img.height, img.dc)
            };
            let draw_w = (img_w as f32 * z).round().max(1.0) as i32;
            let draw_h = (img_h as f32 * z).round().max(1.0) as i32;
            let draw_x = ((vw - draw_w) as f32 * 0.5 + st.pan_x).round() as i32;
            let draw_y = ((vh - draw_h) as f32 * 0.5 + st.pan_y).round() as i32;

            // Fast path: 1:1 size draws directly from source DIB with BitBlt
            if draw_w == img_w && draw_h == img_h {
                BitBlt(back_dc, draw_x, draw_y, draw_w, draw_h, img_dc, 0, 0, SRCCOPY);
            } else {
                // Only rebuild cached scaled bitmap when zoom/dimensions/filter actually change.
                // During dragging/panning, this hits cache and runs a single ultra-fast BitBlt!
                let use_nearest = z > 1.5;
                let max_cache_dim = 8192;
                if draw_w <= max_cache_dim && draw_h <= max_cache_dim {
                    let needs_rebuild = st.scaled.width != draw_w
                        || st.scaled.height != draw_h
                        || st.scaled_nearest != use_nearest
                        || st.scaled.dc.is_null();
                    if needs_rebuild && st.scaled.ensure(hdc, draw_w, draw_h) {
                        st.scaled_nearest = use_nearest;
                        if use_nearest {
                            SetStretchBltMode(st.scaled.dc, COLORONCOLOR);
                        } else {
                            SetStretchBltMode(st.scaled.dc, HALFTONE);
                            SetBrushOrgEx(st.scaled.dc, 0, 0, std::ptr::null_mut());
                        }
                        StretchBlt(
                            st.scaled.dc,
                            0,
                            0,
                            draw_w,
                            draw_h,
                            img_dc,
                            0,
                            0,
                            img_w,
                            img_h,
                            SRCCOPY,
                        );
                    }
                    if !st.scaled.dc.is_null() {
                        BitBlt(
                            back_dc,
                            draw_x,
                            draw_y,
                            draw_w,
                            draw_h,
                            st.scaled.dc,
                            0,
                            0,
                            SRCCOPY,
                        );
                    }
                } else {
                    // Extreme zoom fallback (avoids allocating gigantic cache bitmaps)
                    SetStretchBltMode(back_dc, COLORONCOLOR);
                    StretchBlt(
                        back_dc, draw_x, draw_y, draw_w, draw_h, img_dc, 0, 0, img_w, img_h,
                        SRCCOPY,
                    );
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

            let font_size = (12.5 * scale).round() as i32;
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
            let old_font = SelectObject(back_dc, font);
            SetBkMode(back_dc, TRANSPARENT as i32);

            let (msg, color) = if let Some(err) = &st.error_msg {
                (err.as_str(), rgb(0xFF, 0x70, 0x43))
            } else {
                ("支持拖拽图片到窗口", rgb(0x6E, 0x6E, 0x6E))
            };
            SetTextColor(back_dc, color);
            let mut tip_rc = RECT {
                left: 0,
                top: rc_img.bottom + (18.0 * scale).round() as i32,
                right: vw,
                bottom: rc_img.bottom + (42.0 * scale).round() as i32,
            };
            let mut wide = to_wide(msg);
            DrawTextW(
                back_dc,
                wide.as_mut_ptr(),
                -1,
                &mut tip_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(back_dc, old_font);
            DeleteObject(font);
        }

        BitBlt(hdc, 0, 0, vw, vh, back_dc, 0, 0, SRCCOPY);
    });

    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn viewer_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            VIEWER.with(|v| {
                v.borrow_mut().hwnd = hwnd;
            });
            enable_dark_title_bar(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_viewer(hwnd);
            0
        }
        WM_SIZE => {
            sync_viewer_title();
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_DROPFILES => {
            let hdrop = wparam as HDROP;
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
            if count > 0 {
                let len = DragQueryFileW(hdrop, 0, std::ptr::null_mut(), 0);
                let mut buf = vec![0u16; (len + 1) as usize];
                DragQueryFileW(hdrop, 0, buf.as_mut_ptr(), len + 1);
                let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
                if path.is_dir() {
                    if let Some(first) = list_images_in_dir(&path).into_iter().next() {
                        load_image_and_refresh(first, true);
                    }
                } else {
                    load_image_and_refresh(path, true);
                }
            }
            DragFinish(hdrop);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) as i16) as f32;
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetClientRect(hwnd, &mut rc);
            let vw = (rc.right - rc.left).max(1);
            let vh = (rc.bottom - rc.top).max(1);

            let mut pt = POINT {
                x: (lparam & 0xFFFF) as i16 as i32,
                y: ((lparam >> 16) & 0xFFFF) as i16 as i32,
            };
            ScreenToClient(hwnd, &mut pt);

            let updated = VIEWER.with(|v| {
                let mut st = v.borrow_mut();
                if st.image.is_none() {
                    return false;
                }
                let old_z = st.effective_zoom(vw, vh);
                let factor = if delta > 0.0 { 1.18 } else { 1.0 / 1.18 };
                let new_z = (old_z * factor).clamp(0.1, 16.0);
                let ratio = new_z / old_z;

                let cx = pt.x as f32 - vw as f32 * 0.5;
                let cy = pt.y as f32 - vh as f32 * 0.5;
                st.pan_x = cx - (cx - st.pan_x) * ratio;
                st.pan_y = cy - (cy - st.pan_y) * ratio;
                st.zoom = new_z;
                st.fit_mode = false;
                true
            });
            if updated {
                sync_viewer_title();
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONDBLCLK => {
            let updated = VIEWER.with(|v| {
                let mut st = v.borrow_mut();
                if st.image.is_some() {
                    st.fit_mode = !st.fit_mode;
                    if !st.fit_mode {
                        st.zoom = 1.0;
                    }
                    st.pan_x = 0.0;
                    st.pan_y = 0.0;
                    true
                } else {
                    false
                }
            });
            if updated {
                sync_viewer_title();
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
            let vh = (rc.bottom - rc.top).max(1);

            let has_image = VIEWER.with(|v| v.borrow().image.is_some());
            if !has_image {
                let scale = dpi_scale(hwnd);
                match hit_test_empty_btn(x, y, vw, vh, scale) {
                    Some(EmptyBtn::OpenImage) => open_image_dialog(hwnd),
                    Some(EmptyBtn::OpenFolder) => open_folder_dialog(hwnd),
                    None => {}
                }
                return 0;
            }

            let mut screen_pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut screen_pt);
            VIEWER.with(|v| {
                let mut st = v.borrow_mut();
                if st.image.is_some() {
                    st.dragging = true;
                    st.drag_start_screen = screen_pt;
                    st.drag_orig_pan_x = st.pan_x;
                    st.drag_orig_pan_y = st.pan_y;
                }
            });
            SetCapture(hwnd);
            SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_HAND));
            0
        }
        WM_MOUSEMOVE => {
            let has_image = VIEWER.with(|v| v.borrow().image.is_some());
            if !has_image {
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
                let vh = (rc.bottom - rc.top).max(1);
                let hit = hit_test_empty_btn(x, y, vw, vh, dpi_scale(hwnd));
                SetCursor(LoadCursorW(
                    std::ptr::null_mut(),
                    if hit.is_some() { IDC_HAND } else { IDC_ARROW },
                ));
                let changed = VIEWER.with(|v| {
                    let mut st = v.borrow_mut();
                    if st.hovered_btn != hit {
                        st.hovered_btn = hit;
                        true
                    } else {
                        false
                    }
                });
                if changed {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                return 0;
            }

            let mut screen_pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut screen_pt);
            let moved = VIEWER.with(|v| {
                let mut st = v.borrow_mut();
                if st.dragging {
                    let new_px = st.drag_orig_pan_x + (screen_pt.x - st.drag_start_screen.x) as f32;
                    let new_py = st.drag_orig_pan_y + (screen_pt.y - st.drag_start_screen.y) as f32;
                    if new_px != st.pan_x || new_py != st.pan_y {
                        st.pan_x = new_px;
                        st.pan_y = new_py;
                        return true;
                    }
                }
                false
            });
            if moved {
                InvalidateRect(hwnd, std::ptr::null(), 0);
                UpdateWindow(hwnd);
            }
            0
        }
        WM_LBUTTONUP => {
            let was_dragging = VIEWER.with(|v| {
                let mut st = v.borrow_mut();
                let d = st.dragging;
                st.dragging = false;
                d
            });
            if was_dragging {
                ReleaseCapture();
            }
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u16;
            let ctrl = (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
            match vk {
                0x4F if ctrl => open_image_dialog(hwnd),
                0x51 if ctrl => {
                    let host = VIEWER.with(|v| v.borrow().host_hwnd);
                    if !host.is_null() {
                        PostMessageW(host, WM_VIEWER_QUIT_APP, 0, 0);
                    }
                }
                0x25 | 0x21 => step_sibling_image(-1),
                0x27 | 0x22 => step_sibling_image(1),
                0x30 => {
                    VIEWER.with(|v| {
                        let mut st = v.borrow_mut();
                        st.fit_mode = true;
                        st.pan_x = 0.0;
                        st.pan_y = 0.0;
                    });
                    sync_viewer_title();
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                0x31 => {
                    VIEWER.with(|v| {
                        let mut st = v.borrow_mut();
                        st.fit_mode = false;
                        st.zoom = 1.0;
                        st.pan_x = 0.0;
                        st.pan_y = 0.0;
                    });
                    sync_viewer_title();
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                0x1B => hide_to_tray(),
                _ => {}
            }
            0
        }
        WM_SYSCOMMAND => {
            if (wparam & 0xFFF0) == SC_MINIMIZE as usize {
                hide_to_tray();
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLOSE => {
            hide_to_tray();
            0
        }
        WM_DESTROY => {
            VIEWER.with(|v| {
                let mut st = v.borrow_mut();
                st.release_current_image();
                st.hwnd = std::ptr::null_mut();
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
