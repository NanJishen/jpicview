use crate::gdi::ui_font;
use crate::util::{dpi_scale, enable_dark_title_bar, module_handle, rgb, to_wide};
use std::cell::RefCell;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, GetMonitorInfoW, MonitorFromWindow, SetBkColor, SetTextColor,
    FW_NORMAL, HBRUSH, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, LoadCursorW, PostQuitMessage, RegisterClassW,
    SendMessageW, SetForegroundWindow, ShowWindow, TranslateMessage, BS_DEFPUSHBUTTON,
    BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL, IDC_ARROW, MSG, SW_SHOW, WM_CLOSE,
    WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_DESTROY, WM_SETFONT,
    WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU,
    WS_TABSTOP, WS_VISIBLE,
};

const RENAME_CLASS: &str = "jpicview_Rename";
const ID_EDIT: usize = 101;
const ID_OK: usize = 102;
const ID_CANCEL: usize = 103;
const WM_USER_SUBMIT: u32 = 0x0401;
const EM_SETSEL: u32 = 0x00B1;

struct RenameState {
    hwnd: HWND,
    edit: HWND,
    result: Option<String>,
    done: bool,
    bg_brush: HBRUSH,
    edit_brush: HBRUSH,
    font: HFONT,
}

impl RenameState {
    fn new(font: HFONT) -> Self {
        unsafe {
            Self {
                hwnd: std::ptr::null_mut(),
                edit: std::ptr::null_mut(),
                result: None,
                done: false,
                bg_brush: CreateSolidBrush(rgb(0x1A, 0x1A, 0x1A)),
                edit_brush: CreateSolidBrush(rgb(0x26, 0x26, 0x26)),
                font,
            }
        }
    }
}

impl Drop for RenameState {
    fn drop(&mut self) {
        unsafe {
            if !self.bg_brush.is_null() {
                DeleteObject(self.bg_brush);
            }
            if !self.edit_brush.is_null() {
                DeleteObject(self.edit_brush);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

thread_local! {
    static RENAME: RefCell<Option<RenameState>> = const { RefCell::new(None) };
}

fn ensure_class_registered() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| unsafe {
        let class_name = to_wide(RENAME_CLASS);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(rename_wnd_proc),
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

fn read_edit_text(edit: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(edit);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..copied.max(0) as usize])
    }
}

/// Show a modal dark-themed rename dialog. Returns `Some(new_name)` on confirm.
pub fn show_rename_dialog(owner: HWND, current_stem: &str, ext_hint: &str) -> Option<String> {
    ensure_class_registered();

    unsafe {
        let scale = dpi_scale(owner);
        let s = |v: f32| (v * scale).round() as i32;
        let win_w = s(400.0);
        let win_h = s(170.0);

        let font_size = s(14.0);
        let font = ui_font(font_size, FW_NORMAL);

        RENAME.with(|r| *r.borrow_mut() = Some(RenameState::new(font)));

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
            (300, 300)
        };

        let class_name = to_wide(RENAME_CLASS);
        let title = to_wide("重命名");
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
            RENAME.with(|r| *r.borrow_mut() = None);
            return None;
        }
        enable_dark_title_bar(hwnd);

        let label_txt = if ext_hint.is_empty() {
            "新文件名:".to_string()
        } else {
            format!("新文件名 (保留 .{ext_hint}):")
        };
        let static_cls = to_wide("STATIC");
        let label_w = to_wide(&label_txt);
        let lbl = CreateWindowExW(
            0,
            static_cls.as_ptr(),
            label_w.as_ptr(),
            WS_CHILD | WS_VISIBLE,
            s(18.0),
            s(16.0),
            s(348.0),
            s(22.0),
            hwnd,
            std::ptr::null_mut(),
            module_handle(),
            std::ptr::null(),
        );
        SendMessageW(lbl, WM_SETFONT, font as WPARAM, 1);

        let edit_cls = to_wide("EDIT");
        let stem_w = to_wide(current_stem);
        let edit = CreateWindowExW(
            0,
            edit_cls.as_ptr(),
            stem_w.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            s(18.0),
            s(44.0),
            s(348.0),
            s(28.0),
            hwnd,
            ID_EDIT as *mut core::ffi::c_void,
            module_handle(),
            std::ptr::null(),
        );
        SendMessageW(edit, WM_SETFONT, font as WPARAM, 1);
        SendMessageW(edit, EM_SETSEL, 0, -1);

        let btn_cls = to_wide("BUTTON");
        let ok_w = to_wide("确定");
        let cancel_w = to_wide("取消");
        let ok_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            ok_w.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            s(190.0),
            s(86.0),
            s(82.0),
            s(30.0),
            hwnd,
            ID_OK as *mut core::ffi::c_void,
            module_handle(),
            std::ptr::null(),
        );
        SendMessageW(ok_btn, WM_SETFONT, font as WPARAM, 1);

        let cancel_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            cancel_w.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            s(284.0),
            s(86.0),
            s(82.0),
            s(30.0),
            hwnd,
            ID_CANCEL as *mut core::ffi::c_void,
            module_handle(),
            std::ptr::null(),
        );
        SendMessageW(cancel_btn, WM_SETFONT, font as WPARAM, 1);

        RENAME.with(|r| {
            if let Some(st) = r.borrow_mut().as_mut() {
                st.hwnd = hwnd;
                st.edit = edit;
            }
        });

        EnableWindow(owner, 0);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(edit);

        let mut msg: MSG = std::mem::zeroed();
        loop {
            let got = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
            if got <= 0 {
                if got == 0 {
                    // Hand WM_QUIT back to the outer loop.
                    PostQuitMessage(msg.wParam as i32);
                }
                break;
            }
            // Enter / Esc are shortcuts; every other message (including all other
            // key presses) must be dispatched normally or the edit box gets no input.
            let is_keydown = msg.message == windows_sys::Win32::UI::WindowsAndMessaging::WM_KEYDOWN;
            if is_keydown && msg.wParam == 0x0D {
                SendMessageW(hwnd, WM_USER_SUBMIT, 0, 0);
            } else if is_keydown && msg.wParam == 0x1B {
                DestroyWindow(hwnd);
            } else {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let done = RENAME.with(|r| r.borrow().as_ref().map(|st| st.done).unwrap_or(true));
            if done {
                break;
            }
        }

        EnableWindow(owner, 1);
        SetForegroundWindow(owner);
        let result = RENAME.with(|r| r.borrow_mut().take().and_then(|mut st| st.result.take()));
        result
    }
}

unsafe extern "system" fn rename_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = wparam as *mut core::ffi::c_void;
            SetTextColor(hdc, rgb(0xE8, 0xE8, 0xE8));
            SetBkColor(hdc, rgb(0x1A, 0x1A, 0x1A));
            RENAME.with(|r| {
                r.borrow()
                    .as_ref()
                    .map(|st| st.bg_brush as LRESULT)
                    .unwrap_or(0)
            })
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as *mut core::ffi::c_void;
            SetTextColor(hdc, rgb(0xF5, 0xF5, 0xF5));
            SetBkColor(hdc, rgb(0x26, 0x26, 0x26));
            RENAME.with(|r| {
                r.borrow()
                    .as_ref()
                    .map(|st| st.edit_brush as LRESULT)
                    .unwrap_or(0)
            })
        }
        WM_ERASEBKGND => {
            let hdc = wparam as *mut core::ffi::c_void;
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
            let brush = RENAME.with(|r| r.borrow().as_ref().map(|st| st.bg_brush));
            if let Some(b) = brush {
                windows_sys::Win32::Graphics::Gdi::FillRect(hdc, &rc, b);
            }
            1
        }
        WM_USER_SUBMIT => {
            let edit = RENAME.with(|r| r.borrow().as_ref().map(|st| st.edit));
            if let Some(e) = edit {
                let text = read_edit_text(e).trim().to_string();
                if !text.is_empty() {
                    RENAME.with(|r| {
                        if let Some(st) = r.borrow_mut().as_mut() {
                            st.result = Some(text);
                        }
                    });
                }
            }
            DestroyWindow(hwnd);
            0
        }
        WM_COMMAND => {
            let id = wparam & 0xFFFF;
            if id == ID_OK {
                SendMessageW(hwnd, WM_USER_SUBMIT, 0, 0);
            } else if id == ID_CANCEL {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            RENAME.with(|r| {
                if let Some(st) = r.borrow_mut().as_mut() {
                    st.done = true;
                    st.hwnd = std::ptr::null_mut();
                }
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

const WM_ERASEBKGND: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_ERASEBKGND;
