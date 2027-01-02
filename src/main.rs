// The test harness needs a console, so only the real program is a GUI app.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod color;
mod config;
mod crop;
mod decode;
mod encode;
mod gdi;
mod geom;
mod icon;
mod loader;
mod magnifier;
mod media;
mod rename;
mod save_as;
#[cfg(test)]
mod testutil;
mod tray;
mod util;
mod viewer;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use tray::{
    add_tray_icon, configure_editor, remove_tray_icon, show_tray_menu, MENU_EXIT, MENU_MAGNIFIER,
    MENU_OPEN, MENU_SET_DEFAULT, MENU_SET_EDITOR, MENU_SHOW, WM_TRAY_ICON,
};
use util::{enable_dark_menus, module_handle, to_wide};
use viewer::{open_image_dialog, set_host_hwnd, show_viewer, WM_VIEWER_QUIT_APP};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    FindWindowW, GetMessageW, GetWindowThreadProcessId, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SendMessageW, TranslateMessage, MSG, WM_COMMAND, WM_COPYDATA,
    WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};

const HOST_CLASS: &str = "jpicview_Host";
const MUTEX_NAME: &str = "Local\\jpicview_single_instance_mutex";
const HOTKEY_MAGNIFIER_ID: i32 = 1;
const COPYDATA_OPEN_PATH: usize = 0x4A50_4943; // "JPIC"
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn forward_to_existing_instance(path: Option<&PathBuf>) {
    unsafe {
        let class_name = to_wide(HOST_CLASS);
        // The first instance may still be starting up: give its window a moment.
        let mut existing = FindWindowW(class_name.as_ptr(), std::ptr::null());
        for _ in 0..20 {
            if !existing.is_null() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            existing = FindWindowW(class_name.as_ptr(), std::ptr::null());
        }
        if existing.is_null() {
            return;
        }
        // Without this the resident instance may only flash in the taskbar.
        let mut pid = 0u32;
        GetWindowThreadProcessId(existing, &mut pid);
        AllowSetForegroundWindow(pid);
        if let Some(p) = path {
            let wide = to_wide(&p.to_string_lossy());
            let cds = COPYDATASTRUCT {
                dwData: COPYDATA_OPEN_PATH,
                cbData: (wide.len() * std::mem::size_of::<u16>()) as u32,
                lpData: wide.as_ptr() as *mut core::ffi::c_void,
            };
            SendMessageW(
                existing,
                WM_COPYDATA,
                0,
                &cds as *const COPYDATASTRUCT as LPARAM,
            );
        } else {
            SendMessageW(existing, WM_COMMAND, MENU_SHOW, 0);
        }
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            if wparam as i32 == HOTKEY_MAGNIFIER_ID {
                magnifier::toggle_magnifier();
            }
            0
        }
        WM_TRAY_ICON => {
            let event = (lparam & 0xFFFF) as u32;
            match event {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    show_viewer(None);
                }
                WM_RBUTTONUP => {
                    show_tray_menu(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            let id = wparam & 0xFFFF;
            match id {
                MENU_OPEN => open_image_dialog(hwnd),
                MENU_SHOW => show_viewer(None),
                MENU_MAGNIFIER => magnifier::toggle_magnifier(),
                MENU_SET_DEFAULT => tray::set_default_image_viewer(hwnd),
                MENU_SET_EDITOR => configure_editor(hwnd),
                MENU_EXIT => {
                    magnifier::close_magnifier();
                    viewer::hide_to_tray();
                    remove_tray_icon(hwnd);
                    UnregisterHotKey(hwnd, HOTKEY_MAGNIFIER_ID);
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_COPYDATA => {
            let cds = &*(lparam as *const COPYDATASTRUCT);
            if cds.dwData == COPYDATA_OPEN_PATH && !cds.lpData.is_null() && cds.cbData >= 2 {
                let len = (cds.cbData as usize) / std::mem::size_of::<u16>();
                let slice = std::slice::from_raw_parts(cds.lpData as *const u16, len);
                let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                let path = PathBuf::from(String::from_utf16_lossy(&slice[..end]));
                show_viewer(Some(path));
            }
            1
        }
        WM_VIEWER_QUIT_APP => {
            magnifier::close_magnifier();
            viewer::hide_to_tray();
            remove_tray_icon(hwnd);
            UnregisterHotKey(hwnd, HOTKEY_MAGNIFIER_ID);
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => {
            // Explorer restarted: the notification area is empty again.
            if msg == TASKBAR_CREATED.load(Ordering::Relaxed) && msg != 0 {
                add_tray_icon(hwnd);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

fn main() {
    // Absolute, because a running instance has a different working directory.
    let cli_path: Option<PathBuf> = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .map(|p| std::path::absolute(&p).unwrap_or(p));

    unsafe {
        // Enable crisp Per-Monitor V2 DPI scaling and native dark popup menus
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        enable_dark_menus();

        // Ensure single resident instance
        let mutex_name = to_wide(MUTEX_NAME);
        let _mutex = CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            forward_to_existing_instance(cli_path.as_ref());
            return;
        }

        let class_name = to_wide(HOST_CLASS);
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(host_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module_handle(),
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let title = to_wide("jpicview_Host");
        let host_hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            // Hidden top-level window: message-only windows get no broadcasts.
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            module_handle(),
            std::ptr::null(),
        );
        if host_hwnd.is_null() {
            return;
        }
        set_host_hwnd(host_hwnd);

        let taskbar_created = to_wide("TaskbarCreated");
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(taskbar_created.as_ptr()),
            Ordering::Relaxed,
        );

        // Register system tray icon
        add_tray_icon(host_hwnd);

        // Register global hotkey: Ctrl+Alt+Shift+B
        let mods = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
        RegisterHotKey(host_hwnd, HOTKEY_MAGNIFIER_ID, mods, b'B' as u32);

        // On-demand loading: only open viewer immediately if launched with an image argument.
        if let Some(p) = cli_path {
            show_viewer(Some(p));
        }

        // Standard idle-friendly message loop (0% CPU when sitting in tray)
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
