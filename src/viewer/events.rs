//! The window procedure: timers, keyboard and window messages.

use super::*;

pub(super) unsafe extern "system" fn viewer_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => on_create(hwnd),
        WM_ERASEBKGND => 1,
        WM_DECODED => {
            on_decoded();
            0
        }
        WM_PAINT => {
            paint_viewer(hwnd);
            0
        }
        WM_SIZE => on_size(hwnd),
        WM_TIMER => on_timer(hwnd, wparam),
        WM_DROPFILES => on_drop_files(hwnd, wparam),
        WM_MOUSEWHEEL => on_mouse_wheel(hwnd, wparam, lparam),
        WM_LBUTTONDBLCLK => on_left_double_click(hwnd),
        WM_LBUTTONDOWN => on_left_down(hwnd, lparam),
        WM_RBUTTONDOWN => on_right_down(hwnd),
        WM_RBUTTONUP => on_right_up(hwnd),
        WM_MOUSEMOVE => on_mouse_move(hwnd, lparam),
        WM_LBUTTONUP => on_left_up(hwnd),
        WM_KEYDOWN => on_key_down(hwnd, wparam, lparam),
        WM_SYSCOMMAND => on_sys_command(hwnd, wparam, lparam),
        WM_CLOSE => {
            hide_to_tray();
            0
        }
        WM_DESTROY => on_destroy(hwnd),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub(super) unsafe fn on_create(hwnd: HWND) -> LRESULT {
    VIEWER.with(|v| {
        v.borrow_mut().hwnd = hwnd;
    });
    enable_dark_title_bar(hwnd);
    0
}

pub(super) unsafe fn on_size(hwnd: HWND) -> LRESULT {
    sync_viewer_title();
    InvalidateRect(hwnd, std::ptr::null(), 0);
    0
}

pub(super) unsafe fn on_timer(hwnd: HWND, wparam: WPARAM) -> LRESULT {
    if wparam == TIMER_ANIM {
        let next_delay = VIEWER.with(|v| {
            let mut st = v.borrow_mut();
            let n = st.frames.len();
            if n <= 1 || !st.anim_playing {
                return None;
            }
            let mut next = st.anim_frame + 1;
            if next >= n {
                st.anim_loops_done = st.anim_loops_done.saturating_add(1);
                if let Some(max_loops) = st.loop_count {
                    if st.anim_loops_done >= max_loops {
                        st.anim_playing = false;
                        return None;
                    }
                }
                next = 0;
            }
            st.anim_frame = next;
            Some(st.frame_delays[next])
        });
        match next_delay {
            Some(ms) => {
                SetTimer(hwnd, TIMER_ANIM, ms, None);
            }
            None => {
                KillTimer(hwnd, TIMER_ANIM);
            }
        }
        InvalidateRect(hwnd, std::ptr::null(), 0);
    } else if wparam == TIMER_ZOOM_ANIM {
        let (finished, redraw) = VIEWER.with(|v| {
            let mut st = v.borrow_mut();
            let shown = st.zoom;
            let Some(anim) = st.zoom_anim.as_mut() else {
                return (true, false);
            };
            let now = Instant::now();
            let dt = now.duration_since(anim.last_tick).as_secs_f32();
            anim.last_tick = now;
            let (zoom, done) = zoom_step(shown, anim.target, dt);
            let ratio = zoom / anim.base_zoom;
            let pan_x = anchored_pan(anim.base_pan.0, anim.anchor.0, ratio);
            let pan_y = anchored_pan(anim.base_pan.1, anim.anchor.1, ratio);
            st.zoom = zoom;
            st.pan_x = pan_x;
            st.pan_y = pan_y;
            if done {
                st.zoom_anim = None;
            }
            (done, true)
        });
        if finished {
            KillTimer(hwnd, TIMER_ZOOM_ANIM);
        }
        if redraw {
            sync_viewer_title();
            InvalidateRect(hwnd, std::ptr::null(), 0);
            UpdateWindow(hwnd);
        }
    }
    0
}

pub(super) unsafe fn on_drop_files(_hwnd: HWND, wparam: WPARAM) -> LRESULT {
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

pub(super) unsafe fn on_key_down(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let vk = wparam as u16;
    let ctrl = (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
    let shift = (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
    // Auto-repeat is ignored so a held key cannot delete file after file.
    let repeated = (lparam & (1 << 30)) != 0;
    if let Some(command) = key_command(vk, ctrl, shift) {
        let ready = !command.needs_picture()
            || VIEWER.with(|v| {
                let st = v.borrow();
                !st.crop.active && st.current_image().is_some()
            });
        if !repeated && ready {
            run_command(hwnd, command);
        }
        return 0;
    }
    match vk {
        0x0D if !repeated => toggle_maximize(hwnd),
        0x51 if ctrl => {
            let host = VIEWER.with(|v| v.borrow().host_hwnd);
            if !host.is_null() {
                PostMessageW(host, WM_VIEWER_QUIT_APP, 0, 0);
            }
        }
        0x25 | 0x21 => step_sibling_image(-1),
        0x27 | 0x22 => step_sibling_image(1),
        0x30 | 0x31 => {
            VIEWER.with(|v| v.borrow_mut().set_view(vk == 0x30, 1.0));
            KillTimer(hwnd, TIMER_ZOOM_ANIM);
            sync_viewer_title();
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        // Esc closes what is on top first: cropping, the info panel, the window.
        0x1B => {
            let closed = VIEWER.with(|v| {
                let mut st = v.borrow_mut();
                st.crop.active || std::mem::take(&mut st.show_info)
            });
            if VIEWER.with(|v| v.borrow().crop.active) {
                cancel_crop(hwnd);
            } else if closed {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            } else {
                hide_to_tray();
            }
        }
        _ => {}
    }
    0
}

pub(super) unsafe fn on_sys_command(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if (wparam & 0xFFF0) == SC_MINIMIZE as usize {
        hide_to_tray();
        return 0;
    }
    DefWindowProcW(hwnd, WM_SYSCOMMAND, wparam, lparam)
}

pub(super) unsafe fn on_destroy(_hwnd: HWND) -> LRESULT {
    VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.release_current_image();
        st.hwnd = std::ptr::null_mut();
    });
    NOTIFY_HWND.store(0, Ordering::Relaxed);
    loader().clear();
    0
}
