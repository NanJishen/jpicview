use windows_sys::Win32::Foundation::{COLORREF, HWND};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, SelectObject, HBITMAP, HDC,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;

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

    /// Ensure the backbuffer matches at least `(w, h)`. Recreates only when dimensions change.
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
