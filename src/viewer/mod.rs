//! Image viewer window: state, creation and teardown.

mod actions;
mod bitmap;
mod events;
mod files;
mod info;
mod load;
mod menu;
mod mouse;
mod paint;
mod state;

use crate::color::{convert_to_srgb, has_color_profile};
use crate::config::{get_editor_path, pick_editor_dialog};
use crate::crop::{
    crop_view, draw_crop_overlay, export_cropped_image, hit_test_panel, CropHandle, CropState,
    PanelHit,
};
use crate::decode::{
    animation_frame, detected_format, needs_reorientation, open_for_export, open_oriented, reader,
    rotate_quarters,
};
use crate::gdi::{draw_round_badge, draw_text, round_rect};
use crate::geom::{anchored_pan, pick_level, visible_span, zoom_step, ImageView};
use crate::icon::load_app_icon;
use crate::loader::{Key, Loader};
use crate::media::{decode_media, Frame, Media};
use crate::rename::show_rename_dialog;
use crate::save_as::show_save_as_dialog;
use crate::util::{
    browse_folder, client_size, dpi_scale, enable_dark_title_bar, error_box, module_handle,
    point_of, rgb, to_wide, BackBuffer,
};
use actions::*;
use bitmap::*;
use events::*;
use exif::{In, Tag, Value};
use files::*;
use image::{ColorType, ImageDecoder};
use image::{DynamicImage, ImageFormat, RgbaImage};
use info::*;
use load::*;
use menu::*;
use mouse::*;
use paint::*;
use state::*;
use std::cell::RefCell;
use std::fs::File;
use std::io::BufReader;
use std::io::Cursor;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use std::time::Instant;
use windows_sys::Win32::Foundation::{
    GlobalFree, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DeleteDC,
    DeleteObject, EndPaint, FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromWindow,
    ScreenToClient, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt, UpdateWindow,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, COLORONCOLOR, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE,
    DT_VCENTER, FW_NORMAL, FW_SEMIBOLD, HALFTONE, HBITMAP, HDC, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::Graphics::Gdi::{DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_PATH_ELLIPSIS};
use windows_sys::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Time::FileTimeToSystemTime;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::StrCmpLogicalW;
use windows_sys::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO,
    FO_DELETE, HDROP, SHFILEOPSTRUCTW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowRect, IsIconic, IsZoomed, KillTimer,
    LoadCursorW, MessageBoxW, PostMessageW, RegisterClassW, SetCursor, SetForegroundWindow,
    SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW, TrackPopupMenu,
    CS_DBLCLKS, GWL_EXSTYLE, GWL_STYLE, HMENU, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, MB_ICONINFORMATION, MB_OK, MF_CHECKED,
    MF_SEPARATOR, MF_STRING, SC_MINIMIZE, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
    SPI_SETDESKWALLPAPER, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE,
    SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TPM_TOPALIGN, WM_APP, WM_CLOSE, WM_CREATE, WM_DESTROY, WM_DROPFILES, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SIZE, WM_SYSCOMMAND, WM_TIMER, WNDCLASSW, WS_EX_ACCEPTFILES,
    WS_OVERLAPPEDWINDOW,
};

const TIMER_ANIM: usize = 1;

const TIMER_ZOOM_ANIM: usize = 2;
/// Windows delivers this as its own timer resolution allows (about 60 Hz).
const ZOOM_TICK_MS: u32 = 10;

const VIEWER_CLASS: &str = "jpicview_Viewer";

pub const WM_VIEWER_QUIT_APP: u32 = WM_APP + 10;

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

fn ensure_class_registered() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| unsafe {
        let class_name = to_wide(VIEWER_CLASS);
        let hinst = module_handle();
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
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

    apply_topmost(hwnd, VIEWER.with(|v| v.borrow().topmost));

    if let Some(p) = path {
        load_image_and_refresh(p, true);
    } else {
        sync_viewer_title();
    }

    unsafe {
        // Restoring unconditionally would also un-maximize the window.
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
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
    let Some(dir) = browse_folder(owner, "选择包含图片的目录") else {
        return;
    };
    let files = list_images_in_dir(&dir);
    if let Some(first) = files.into_iter().next() {
        show_viewer(Some(first));
    } else {
        let target = VIEWER.with(|v| {
            let mut st = v.borrow_mut();
            st.frames.clear();
            st.frame_delays.clear();
            st.current_path = None;
            st.pending = None;
            st.scaled.release();
            st.error_msg = Some("该目录中没有找到支持的图片".to_string());
            st.hwnd
        });
        sync_viewer_title();
        if !target.is_null() {
            unsafe { InvalidateRect(target, std::ptr::null(), 0) };
        }
    }
}

pub fn hide_to_tray() {
    let hwnd = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.release_current_image();
        st.hwnd
    });
    loader().clear();
    if !hwnd.is_null() {
        unsafe { DestroyWindow(hwnd) };
    }
}
