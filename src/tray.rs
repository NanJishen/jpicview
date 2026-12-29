use crate::icon::load_app_icon;
use crate::util::{copy_wide_to_buf, to_wide};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetSystemMetrics, MessageBoxW,
    SetForegroundWindow, TrackPopupMenu, MB_ICONINFORMATION, MB_OK, MF_POPUP, MF_SEPARATOR,
    MF_STRING, SM_CXSMICON, SM_CYSMICON, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON, WM_APP,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 1;
const TRAY_UID: u32 = 1;

pub const MENU_OPEN: usize = 1001;
pub const MENU_SHOW: usize = 1002;
pub const MENU_MAGNIFIER: usize = 1003;
pub const MENU_SET_DEFAULT: usize = 1004;
pub const MENU_EXIT: usize = 1005;

const IMAGE_EXTS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".bmp", ".gif", ".webp", ".ico", ".tif", ".tiff",
];

pub fn add_tray_icon(hwnd: HWND) -> bool {
    unsafe {
        let cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let cy = GetSystemMetrics(SM_CYSMICON).max(16);
        let hicon = load_app_icon(cx, cy);

        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = hicon;
        copy_wide_to_buf("极限看图 — 放大镜 (Ctrl+Alt+Shift+B)", &mut nid.szTip);

        Shell_NotifyIconW(NIM_ADD, &nid) != 0
    }
}

pub fn remove_tray_icon(hwnd: HWND) {
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

pub fn show_tray_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let settings_menu = CreatePopupMenu();

        let open_txt = to_wide("打开图片...\tCtrl+O");
        let show_txt = to_wide("显示查看器");
        let mag_txt = to_wide("屏幕放大镜\tCtrl+Alt+Shift+B");
        let settings_txt = to_wide("设置");
        let set_default_txt = to_wide("默认图像查看器");
        let exit_txt = to_wide("退出");

        AppendMenuW(menu, MF_STRING, MENU_OPEN, open_txt.as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_SHOW, show_txt.as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_MAGNIFIER, mag_txt.as_ptr());
        if !settings_menu.is_null() {
            AppendMenuW(
                settings_menu,
                MF_STRING,
                MENU_SET_DEFAULT,
                set_default_txt.as_ptr(),
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(menu, MF_POPUP, settings_menu as usize, settings_txt.as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, MENU_EXIT, exit_txt.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        // Destroying the parent popup menu automatically destroys its submenus.
        DestroyMenu(menu);
    }
}

unsafe fn set_reg_sz(subkey: &str, name: Option<&str>, value: &str) -> bool {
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

/// Register jpicview ("极限看图") in HKCU as an image viewer candidate and open
/// Windows Default Apps settings so the user can bind image extensions officially.
pub fn set_default_image_viewer(hwnd: HWND) {
    let Ok(exe_path) = std::env::current_exe() else {
        return;
    };
    let exe = exe_path.to_string_lossy();
    let prog_id = "jpicview.Image";
    let cap_key = r"Software\jpicview\Capabilities";
    let assoc_key = r"Software\jpicview\Capabilities\FileAssociations";
    let prog_key = r"Software\Classes\jpicview.Image";
    let cmd_key = r"Software\Classes\jpicview.Image\shell\open\command";
    let icon_key = r"Software\Classes\jpicview.Image\DefaultIcon";

    unsafe {
        let mut ok = true;
        ok &= set_reg_sz(prog_key, None, "极限看图 图片");
        ok &= set_reg_sz(icon_key, None, &format!("\"{exe}\",0"));
        ok &= set_reg_sz(cmd_key, None, &format!("\"{exe}\" \"%1\""));

        ok &= set_reg_sz(cap_key, Some("ApplicationName"), "极限看图");
        ok &= set_reg_sz(
            cap_key,
            Some("ApplicationDescription"),
            "极简轻量化图像查看器与屏幕放大镜",
        );

        for ext in IMAGE_EXTS {
            ok &= set_reg_sz(assoc_key, Some(ext), prog_id);
        }

        ok &= set_reg_sz(r"Software\RegisteredApplications", Some("极限看图"), cap_key);

        if !ok {
            let msg = to_wide("注册应用信息失败，请重试。");
            let title = to_wide("极限看图");
            MessageBoxW(hwnd, msg.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION);
            return;
        }

        let op = to_wide("open");
        let target = to_wide("ms-settings:defaultapps");
        let res = ShellExecuteW(
            hwnd,
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
        if (res as isize) <= 32 {
            let msg = to_wide("已在当前用户注册「极限看图」。请在系统设置 → 默认应用中将图片格式关联到「极限看图」。");
            let title = to_wide("极限看图");
            MessageBoxW(hwnd, msg.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION);
        }
    }
}
