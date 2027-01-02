use crate::util::to_wide;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NODEREFERENCELINKS,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

const APP_REG_KEY: &str = r"Software\jpicview";
const EDITOR_VALUE: &str = "EditorPath";

pub unsafe fn set_reg_sz(subkey: &str, name: Option<&str>, value: &str) -> bool {
    let subkey_w = to_wide(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = RegCreateKeyExW(
        HKEY_CURRENT_USER,
        subkey_w.as_ptr(),
        0,
        std::ptr::null(),
        REG_OPTION_NON_VOLATILE,
        KEY_WRITE,
        std::ptr::null(),
        &mut hkey,
        std::ptr::null_mut(),
    );
    if status != 0 || hkey.is_null() {
        return false;
    }

    let name_w = name.map(to_wide);
    let val_w = to_wide(value);
    let bytes = val_w.len() * std::mem::size_of::<u16>();
    let set_status = RegSetValueExW(
        hkey,
        name_w
            .as_ref()
            .map(|n| n.as_ptr())
            .unwrap_or(std::ptr::null()),
        0,
        REG_SZ,
        val_w.as_ptr() as *const u8,
        bytes as u32,
    );
    RegCloseKey(hkey);
    set_status == 0
}

pub unsafe fn get_reg_sz(subkey: &str, name: &str) -> Option<String> {
    let subkey_w = to_wide(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    if RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0
        || hkey.is_null()
    {
        return None;
    }
    let name_w = to_wide(name);
    let mut buf_bytes: u32 = 0;
    let mut val_type: u32 = 0;
    let query = RegQueryValueExW(
        hkey,
        name_w.as_ptr(),
        std::ptr::null(),
        &mut val_type,
        std::ptr::null_mut(),
        &mut buf_bytes,
    );
    if query != 0 || val_type != REG_SZ || buf_bytes < 2 {
        RegCloseKey(hkey);
        return None;
    }
    let mut buf = vec![0u16; (buf_bytes as usize).div_ceil(2)];
    let ok = RegQueryValueExW(
        hkey,
        name_w.as_ptr(),
        std::ptr::null(),
        &mut val_type,
        buf.as_mut_ptr() as *mut u8,
        &mut buf_bytes,
    );
    RegCloseKey(hkey);
    if ok != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]);
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn get_editor_path() -> Option<PathBuf> {
    unsafe { get_reg_sz(APP_REG_KEY, EDITOR_VALUE) }.map(PathBuf::from)
}

pub fn set_editor_path(path: &str) -> bool {
    unsafe { set_reg_sz(APP_REG_KEY, Some(EDITOR_VALUE), path) }
}

/// Prompt the user to browse a local executable as the external image editor.
pub fn pick_editor_dialog(owner: HWND) -> Option<PathBuf> {
    let filter_str = "可执行程序 (*.exe;*.bat;*.cmd)\0*.exe;*.bat;*.cmd\0所有文件 (*.*)\0*.*\0\0";
    let filter: Vec<u16> = filter_str.encode_utf16().collect();
    let title = to_wide("选择外部图像编辑器");
    let mut file_buf = vec![0u16; 1024];

    unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = file_buf.as_mut_ptr();
        ofn.nMaxFile = file_buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags =
            OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NODEREFERENCELINKS;

        if GetOpenFileNameW(&mut ofn) != 0 {
            let end = file_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(file_buf.len());
            let path = PathBuf::from(String::from_utf16_lossy(&file_buf[..end]));
            if set_editor_path(&path.to_string_lossy()) {
                return Some(path);
            }
        }
    }
    None
}
