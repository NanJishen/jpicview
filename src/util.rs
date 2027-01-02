use std::path::PathBuf;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Foundation::{COLORREF, HWND};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, SelectObject, HBITMAP, HDC,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, MessageBoxW, MB_ICONERROR, MB_OK,
};

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;

/// Pack 8-bit RGB channels into a Win32 `COLORREF` (`0x00BBGGRR`).
#[inline]
pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// Encode a Rust `&str` as a null-terminated UTF-16 `Vec<u16>`.
pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copy a Rust `&str` into a fixed-size UTF-16 buffer (null-terminated).
pub fn copy_wide_to_buf(s: &str, buf: &mut [u16]) {
    if buf.is_empty() {
        return;
    }
    let mut len = 0;
    for ch in s.encode_utf16() {
        if len + 1 >= buf.len() {
            break;
        }
        buf[len] = ch;
        len += 1;
    }
    buf[len] = 0;
}

/// Return the current executable's `HMODULE`.
pub fn module_handle() -> *mut core::ffi::c_void {
    unsafe { GetModuleHandleW(std::ptr::null()) }
}

/// Return the DPI scale factor for a window (1.0 = 96 DPI).
pub fn dpi_scale(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

/// Enable Windows 10/11 native dark title bar for a window.
pub fn enable_dark_title_bar(hwnd: HWND) {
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

/// Enable Windows 10/11 native dark mode for Win32 popup menus (via `uxtheme.dll` ordinals 135/136).
pub fn enable_dark_menus() {
    unsafe {
        let dll = to_wide("uxtheme.dll");
        let hmod = LoadLibraryW(dll.as_ptr());
        if hmod.is_null() {
            return;
        }
        // Ordinal 135: SetPreferredAppMode(ForceDark = 2)
        if let Some(p) = GetProcAddress(hmod, 135usize as *const u8) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(p);
            set_mode(2);
        }
        // Ordinal 136: FlushMenuThemes()
        if let Some(p) = GetProcAddress(hmod, 136usize as *const u8) {
            let flush: extern "system" fn() = std::mem::transmute(p);
            flush();
        }
    }
}

/// Open the native folder picker dialog.
pub fn browse_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let title_w = to_wide(title);
        let bi = BROWSEINFOW {
            hwndOwner: owner,
            pidlRoot: std::ptr::null_mut(),
            pszDisplayName: std::ptr::null_mut(),
            lpszTitle: title_w.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            lpfn: None,
            lParam: 0,
            iImage: 0,
        };
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut path_buf = vec![0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
        CoTaskMemFree(pidl as *const core::ffi::c_void);
        if ok == 0 {
            return None;
        }
        let end = path_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(path_buf.len());
        Some(PathBuf::from(String::from_utf16_lossy(&path_buf[..end])))
    }
}

/// Reusable off-screen GDI backbuffer to avoid allocating/destroying a bitmap on every `WM_PAINT`.
pub struct BackBuffer {
    pub dc: HDC,
    pub bmp: HBITMAP,
    pub width: i32,
    pub height: i32,
}

impl BackBuffer {
    pub fn new() -> Self {
        Self {
            dc: std::ptr::null_mut(),
            bmp: std::ptr::null_mut(),
            width: 0,
            height: 0,
        }
    }

    /// Ensure the backbuffer matches `(w, h)`. Recreates only when dimensions change.
    pub unsafe fn ensure(&mut self, target_dc: HDC, w: i32, h: i32) -> bool {
        let w = w.max(1);
        let h = h.max(1);
        if !self.dc.is_null() && !self.bmp.is_null() && self.width == w && self.height == h {
            return true;
        }
        self.release();
        let dc = CreateCompatibleDC(target_dc);
        if dc.is_null() {
            return false;
        }
        let bmp = CreateCompatibleBitmap(target_dc, w, h);
        if bmp.is_null() {
            DeleteDC(dc);
            return false;
        }
        SelectObject(dc, bmp);
        self.dc = dc;
        self.bmp = bmp;
        self.width = w;
        self.height = h;
        true
    }

    /// Free GDI resources immediately (e.g. when hiding to tray or destroying a window).
    pub fn release(&mut self) {
        unsafe {
            if !self.dc.is_null() {
                DeleteDC(self.dc);
                self.dc = std::ptr::null_mut();
            }
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
                self.bmp = std::ptr::null_mut();
            }
        }
        self.width = 0;
        self.height = 0;
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        self.release();
    }
}

/// Width and height of the client area, never below 1.
pub fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(hwnd, &mut rc) };
    ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1))
}

/// The signed client coordinates packed into a mouse message.
pub fn point_of(lparam: isize) -> (i32, i32) {
    let x = lparam as u16 as i16;
    let y = (lparam >> 16) as u16 as i16;
    (i32::from(x), i32::from(y))
}

pub fn error_box(owner: HWND, title: &str, message: &str) {
    let title = to_wide(title);
    let message = to_wide(message);
    unsafe {
        MessageBoxW(
            owner,
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
