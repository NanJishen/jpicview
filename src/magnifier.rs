use crate::util::{module_handle, rgb, to_wide, BackBuffer};
use std::cell::RefCell;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW,
    EndPaint, FillRect, GetDC, GetStockObject, InvalidateRect, LineTo, MoveToEx, Rectangle,
    ReleaseDC, RoundRect, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt,
    COLORONCOLOR, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FW_SEMIBOLD, HBRUSH, HFONT, HPEN,
    NULL_BRUSH, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, KillTimer, LoadCursorW,
    RegisterClassW, SetForegroundWindow, SetTimer, SetWindowDisplayAffinity, SetWindowPos,
    ShowWindow, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_CROSS, SWP_NOACTIVATE, SWP_NOSIZE,
    SW_SHOW, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_RBUTTONDOWN, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const MAG_CLASS: &str = "jpicview_Magnifier";
const TIMER_REFRESH: usize = 1;
const TIMER_HIDE_ZOOM: usize = 2;
/// Hide zoom badge 900ms after the last mouse wheel scroll.
const ZOOM_BADGE_DURATION_MS: u32 = 900;
/// Windows 10 2004+ flag to exclude this window from BitBlt screen capture (prevents feedback loop).
const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MagMode {
    Idle,
    Following,
    Pinned,
}

/// Reusable GDI objects allocated once per magnifier session (zero per-frame allocations).
struct MagResources {
    back: BackBuffer,
    bg_brush: HBRUSH,
    pill_brush: HBRUSH,
    orange_pen: HPEN,
    pill_font: HFONT,
    pill_h: i32,
}

impl MagResources {
    fn new() -> Self {
        Self {
            back: BackBuffer::new(),
            bg_brush: std::ptr::null_mut(),
            pill_brush: std::ptr::null_mut(),
            orange_pen: std::ptr::null_mut(),
            pill_font: std::ptr::null_mut(),
            pill_h: 28,
        }
    }

    unsafe fn init(&mut self, height: i32) {
        self.release();
        self.bg_brush = CreateSolidBrush(rgb(0x12, 0x12, 0x12));
        self.pill_brush = CreateSolidBrush(rgb(0x1A, 0x1A, 0x1A));
        self.orange_pen = CreatePen(PS_SOLID, 1, rgb(0xFF, 0x91, 0x00));
        self.pill_h = (height as f32 * 0.105).round().max(24.0) as i32;
        let font_h = (self.pill_h as f32 * 0.56).round().max(11.0) as i32;
        let face = to_wide("Microsoft YaHei UI");
        self.pill_font = CreateFontW(
            -font_h,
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
    }

    fn release(&mut self) {
        self.back.release();
        unsafe {
            if !self.bg_brush.is_null() {
                DeleteObject(self.bg_brush);
                self.bg_brush = std::ptr::null_mut();
            }
            if !self.pill_brush.is_null() {
                DeleteObject(self.pill_brush);
                self.pill_brush = std::ptr::null_mut();
            }
            if !self.orange_pen.is_null() {
                DeleteObject(self.orange_pen);
                self.orange_pen = std::ptr::null_mut();
            }
            if !self.pill_font.is_null() {
                DeleteObject(self.pill_font);
                self.pill_font = std::ptr::null_mut();
            }
        }
    }
}

impl Drop for MagResources {
    fn drop(&mut self) {
        self.release();
    }
}

struct MagState {
    hwnd: HWND,
    mode: MagMode,
    zoom: f32,
    width: i32,
    height: i32,
    show_zoom: bool,
    source_pt: POINT,
    win_pos: POINT,
    res: MagResources,
}

impl MagState {
    fn new() -> Self {
        Self {
            hwnd: std::ptr::null_mut(),
            mode: MagMode::Idle,
            zoom: 2.0,
            width: 480,
            height: 270,
            show_zoom: false,
            source_pt: POINT { x: 0, y: 0 },
            win_pos: POINT { x: 0, y: 0 },
            res: MagResources::new(),
        }
    }
}

thread_local! {
    static MAG: RefCell<MagState> = RefCell::new(MagState::new());
}

fn ensure_class_registered() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| unsafe {
        let class_name = to_wide(MAG_CLASS);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(mag_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module_handle(),
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_CROSS),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);
    });
}

/// Toggle the screen magnifier on/off via global hotkey `Ctrl+Alt+Shift+B` or tray menu.
pub fn toggle_magnifier() {
    let is_open = MAG.with(|m| m.borrow().mode != MagMode::Idle);
    if is_open {
        close_magnifier();
    } else {
        open_magnifier();
    }
}

pub fn open_magnifier() {
    ensure_class_registered();

    let mut pt = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut pt) };

    let (w, h, x, y) = MAG.with(|m| {
        let mut st = m.borrow_mut();
        let dpi = unsafe { GetDpiForSystem() };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let w = (480.0 * scale).round() as i32;
        let h = (270.0 * scale).round() as i32;
        let x = pt.x - w / 2;
        let y = pt.y - h / 2;

        st.width = w;
        st.height = h;
        st.zoom = 2.0;
        st.show_zoom = false;
        st.source_pt = pt;
        st.win_pos = POINT { x, y };
        st.mode = MagMode::Following;
        unsafe { st.res.init(h) };
        (w, h, x, y)
    });

    unsafe {
        let class_name = to_wide(MAG_CLASS);
        let title = to_wide("jpicview Magnifier");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            module_handle(),
            std::ptr::null(),
        );
        if hwnd.is_null() {
            MAG.with(|m| {
                let mut st = m.borrow_mut();
                st.mode = MagMode::Idle;
                st.res.release();
            });
            return;
        }

        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        MAG.with(|m| m.borrow_mut().hwnd = hwnd);

        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetTimer(hwnd, TIMER_REFRESH, 33, None);
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

pub fn close_magnifier() {
    let hwnd = MAG.with(|m| {
        let mut st = m.borrow_mut();
        st.mode = MagMode::Idle;
        st.show_zoom = false;
        st.res.release();
        st.hwnd
    });
    if !hwnd.is_null() {
        unsafe {
            KillTimer(hwnd, TIMER_REFRESH);
            KillTimer(hwnd, TIMER_HIDE_ZOOM);
            DestroyWindow(hwnd);
        }
    }
}

unsafe fn paint_magnifier(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);

    MAG.with(|m| {
        let mut st = m.borrow_mut();
        let w = st.width;
        let h = st.height;
        let zoom = st.zoom;
        let src_pt = st.source_pt;
        let show_zoom = st.show_zoom;
        if !st.res.back.ensure(hdc, w, h) {
            return;
        }
        let mem_dc = st.res.back.dc;

        let bg_rect = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        FillRect(mem_dc, &bg_rect, st.res.bg_brush);

        // Capture 16:9 screen region centered at src_pt
        let cap_w = (w as f32 / zoom).round().max(1.0) as i32;
        let cap_h = (h as f32 / zoom).round().max(1.0) as i32;
        let cap_x = src_pt.x - cap_w / 2;
        let cap_y = src_pt.y - cap_h / 2;

        let screen_dc = GetDC(std::ptr::null_mut());
        if !screen_dc.is_null() {
            SetStretchBltMode(mem_dc, COLORONCOLOR);
            StretchBlt(
                mem_dc, 0, 0, w, h, screen_dc, cap_x, cap_y, cap_w, cap_h, SRCCOPY,
            );
            ReleaseDC(std::ptr::null_mut(), screen_dc);
        }

        // Subtle 1px center crosshair
        let cx = w / 2;
        let cy = h / 2;
        let arm = (h / 20).max(7);
        let gap = 3;
        let old_pen = SelectObject(mem_dc, st.res.orange_pen);
        MoveToEx(mem_dc, cx - arm, cy, std::ptr::null_mut());
        LineTo(mem_dc, cx - gap, cy);
        MoveToEx(mem_dc, cx + gap, cy, std::ptr::null_mut());
        LineTo(mem_dc, cx + arm, cy);
        MoveToEx(mem_dc, cx, cy - arm, std::ptr::null_mut());
        LineTo(mem_dc, cx, cy - gap);
        MoveToEx(mem_dc, cx, cy + gap, std::ptr::null_mut());
        LineTo(mem_dc, cx, cy + arm);

        // Show ONLY the zoom factor pill while scrolling
        if show_zoom {
            let pill_h = st.res.pill_h;
            let pill_w = (pill_h as f32 * 2.7).round() as i32;
            let pill_x = (w - pill_w) / 2;
            let pill_y = h - pill_h - (h / 24).max(8);

            let old_b = SelectObject(mem_dc, st.res.pill_brush);
            RoundRect(
                mem_dc,
                pill_x,
                pill_y,
                pill_x + pill_w,
                pill_y + pill_h,
                pill_h,
                pill_h,
            );
            SelectObject(mem_dc, old_b);

            let old_font = SelectObject(mem_dc, st.res.pill_font);
            SetBkMode(mem_dc, TRANSPARENT as i32);
            SetTextColor(mem_dc, rgb(0xF5, 0xF5, 0xF5));
            let mut text_rc = RECT {
                left: pill_x,
                top: pill_y,
                right: pill_x + pill_w,
                bottom: pill_y + pill_h,
            };
            let mut label_w = to_wide(&format!("{zoom:.1}×"));
            DrawTextW(
                mem_dc,
                label_w.as_mut_ptr(),
                -1,
                &mut text_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(mem_dc, old_font);
        }

        // Thinnest possible crisp 1px outer border (#ff9100)
        let old_nb = SelectObject(mem_dc, GetStockObject(NULL_BRUSH));
        Rectangle(mem_dc, 0, 0, w, h);
        SelectObject(mem_dc, old_nb);
        SelectObject(mem_dc, old_pen);

        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    });

    EndPaint(hwnd, &ps);
}

unsafe fn follow_cursor_now(hwnd: HWND) {
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    let pos = MAG.with(|m| {
        let mut st = m.borrow_mut();
        st.source_pt = pt;
        st.win_pos = POINT {
            x: pt.x - st.width / 2,
            y: pt.y - st.height / 2,
        };
        st.win_pos
    });
    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        pos.x,
        pos.y,
        0,
        0,
        SWP_NOSIZE | SWP_NOACTIVATE,
    );
    InvalidateRect(hwnd, std::ptr::null(), 0);
}

unsafe extern "system" fn mag_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_magnifier(hwnd);
            0
        }
        WM_TIMER => {
            if wparam == TIMER_REFRESH {
                let follow_move = MAG.with(|m| {
                    let mut st = m.borrow_mut();
                    if st.mode == MagMode::Following {
                        let mut pt = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut pt);
                        if pt.x != st.source_pt.x || pt.y != st.source_pt.y {
                            st.source_pt = pt;
                            st.win_pos = POINT {
                                x: pt.x - st.width / 2,
                                y: pt.y - st.height / 2,
                            };
                            return Some(st.win_pos);
                        }
                    }
                    None
                });
                if let Some(pos) = follow_move {
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        pos.x,
                        pos.y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                InvalidateRect(hwnd, std::ptr::null(), 0);
            } else if wparam == TIMER_HIDE_ZOOM {
                KillTimer(hwnd, TIMER_HIDE_ZOOM);
                MAG.with(|m| m.borrow_mut().show_zoom = false);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_MOUSEMOVE => {
            if MAG.with(|m| m.borrow().mode == MagMode::Following) {
                follow_cursor_now(hwnd);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) as i16) as f32;
            MAG.with(|m| {
                let mut st = m.borrow_mut();
                let factor = if delta > 0.0 { 1.25 } else { 1.0 / 1.25 };
                let z = (st.zoom * factor).clamp(1.0, 20.0);
                st.zoom = (z * 10.0).round() / 10.0;
                st.show_zoom = true;
            });
            SetTimer(hwnd, TIMER_HIDE_ZOOM, ZOOM_BADGE_DURATION_MS, None);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONDOWN => {
            let resumed_following = MAG.with(|m| {
                let mut st = m.borrow_mut();
                match st.mode {
                    MagMode::Following => {
                        st.mode = MagMode::Pinned;
                        false
                    }
                    MagMode::Pinned => {
                        st.mode = MagMode::Following;
                        true
                    }
                    MagMode::Idle => false,
                }
            });
            if resumed_following {
                follow_cursor_now(hwnd);
            } else {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_RBUTTONDOWN => {
            close_magnifier();
            0
        }
        WM_KEYDOWN => {
            if wparam == 0x1B {
                close_magnifier();
            }
            0
        }
        WM_DESTROY => {
            MAG.with(|m| {
                let mut st = m.borrow_mut();
                st.mode = MagMode::Idle;
                st.show_zoom = false;
                st.res.release();
                st.hwnd = std::ptr::null_mut();
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
