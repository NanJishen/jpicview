use crate::util::module_handle;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    LoadImageW, HICON, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED,
};

/// Resource ID assigned by `winresource::WindowsResource::set_icon`.
const APP_ICON_ID: usize = 1;

/// Load the embedded application icon at the requested pixel size.
/// Falls back to default size if exact size lookup fails.
pub fn load_app_icon(cx: i32, cy: i32) -> HICON {
    unsafe {
        let hinst = module_handle();
        let icon = LoadImageW(
            hinst,
            APP_ICON_ID as *const u16,
            IMAGE_ICON,
            cx,
            cy,
            LR_SHARED,
        );
        if !icon.is_null() {
            return icon;
        }
        LoadImageW(
            hinst,
            APP_ICON_ID as *const u16,
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
    }
}
