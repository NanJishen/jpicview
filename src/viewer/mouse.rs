//! Mouse input: wheel zoom, panning, cropping, edge navigation and menus.

use super::*;

pub(super) unsafe fn on_mouse_wheel(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let delta = ((wparam >> 16) as i16) as f32;
    let (vw, vh) = client_size(hwnd);

    let (x, y) = point_of(lparam);
    let mut pt = POINT { x, y };
    ScreenToClient(hwnd, &mut pt);

    let should_animate = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        if st.crop.active || !st.has_image() {
            return false;
        }
        let shown = st.effective_zoom(vw, vh);
        // Rapid ticks build on the target, not on where the animation happens to be.
        let (target, last_tick) = match &st.zoom_anim {
            Some(anim) => (anim.target, anim.last_tick),
            None => (shown, Instant::now()),
        };
        // Fractional steps keep precision touchpads smooth.
        let factor = 1.2_f32.powf(delta / 120.0);
        // A huge picture may fit at less than 10 %; never jump up from there.
        let fit = st.current_image().map_or(1.0, |i| {
            (vw as f32 / i.width as f32).min(vh as f32 / i.height as f32)
        });
        st.zoom = shown;
        st.fit_mode = false;
        st.zoom_anim = Some(ZoomAnim {
            target: (target * factor).clamp(fit.min(0.1), 16.0),
            anchor: (pt.x as f32 - vw as f32 * 0.5, pt.y as f32 - vh as f32 * 0.5),
            base_zoom: shown,
            base_pan: (st.pan_x, st.pan_y),
            last_tick,
        });
        true
    });
    if should_animate {
        SetTimer(hwnd, TIMER_ZOOM_ANIM, ZOOM_TICK_MS, None);
    }
    0
}

pub(super) unsafe fn on_left_double_click(hwnd: HWND) -> LRESULT {
    let updated = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        if st.has_image() && !st.crop.active {
            let fit = !st.fit_mode;
            let zoom = if fit { st.zoom } else { 1.0 };
            st.set_view(fit, zoom);
            true
        } else {
            false
        }
    });
    if updated {
        KillTimer(hwnd, TIMER_ZOOM_ANIM);
        sync_viewer_title();
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
    0
}

pub(super) unsafe fn on_left_down(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let (x, y) = point_of(lparam);
    let (vw, vh) = client_size(hwnd);
    let scale = dpi_scale(hwnd);

    let (has_image, crop_active) = VIEWER.with(|v| {
        let st = v.borrow();
        (st.has_image(), st.crop.active)
    });
    if !has_image {
        if VIEWER.with(|v| v.borrow().pending.is_some()) {
            return 0;
        }
        match hit_test_empty_btn(x, y, vw, vh, scale) {
            Some(EmptyBtn::OpenImage) => open_image_dialog(hwnd),
            Some(EmptyBtn::OpenFolder) => open_folder_dialog(hwnd),
            None => {}
        }
        return 0;
    }

    if crop_active {
        if let Some(hit) = hit_test_panel(x, y, vw, vh, scale) {
            match hit {
                PanelHit::Aspect(asp) => {
                    VIEWER.with(|v| {
                        let mut st = v.borrow_mut();
                        if let Some((w, h)) = st.current_image().map(|i| (i.width, i.height)) {
                            st.crop.reset_to_aspect(asp, w, h);
                        }
                    });
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                PanelHit::Rotate(quarters) => rotate_current_image(quarters),
                PanelHit::Cancel => cancel_crop(hwnd),
                PanelHit::Apply => {
                    let job = VIEWER.with(|v| {
                        let st = v.borrow();
                        let img = st.current_image()?;
                        let path = st.current_path.clone()?;
                        let (px, py, pw, ph) = st.crop.pixel_rect(img.width, img.height);
                        Some((path, st.rotation_quarters, px, py, pw, ph))
                    });
                    if let Some((path, rot, px, py, pw, ph)) = job {
                        match export_cropped_image(hwnd, &path, rot, px, py, pw, ph) {
                            Ok(Some(_)) => {
                                VIEWER.with(|v| v.borrow_mut().crop.close());
                                InvalidateRect(hwnd, std::ptr::null(), 0);
                            }
                            Ok(None) => {}
                            Err(e) => {
                                error_box(hwnd, "剪裁失败", &e);
                            }
                        }
                    }
                }
            }
            return 0;
        }

        // Otherwise check drag handle on crop selection
        let began = VIEWER.with(|v| {
            let mut st = v.borrow_mut();
            let Some(img) = st.current_image() else {
                return false;
            };
            let ImageView {
                x: dx,
                y: dy,
                zoom: z,
                ..
            } = crop_view(img.width, img.height, vw, vh, scale);
            let handle = st.crop.hit_test_handle(x, y, dx, dy, z, scale);
            if handle != CropHandle::None {
                let img_x = (x - dx) as f32 / z;
                let img_y = (y - dy) as f32 / z;
                st.crop.begin_drag(handle, img_x, img_y);
                true
            } else {
                false
            }
        });
        if began {
            SetCapture(hwnd);
        }
        return 0;
    }

    let edge = hit_test_edge_nav(x, vw, scale);
    match edge {
        EdgeNav::Prev => {
            step_sibling_image(-1);
            return 0;
        }
        EdgeNav::Next => {
            step_sibling_image(1);
            return 0;
        }
        EdgeNav::None => {}
    }

    let mut screen_pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut screen_pt);
    VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        if st.has_image() {
            // Dragging takes over from a running zoom animation.
            st.zoom_anim = None;
            st.dragging = true;
            st.drag_start_screen = screen_pt;
            st.drag_orig_pan_x = st.pan_x;
            st.drag_orig_pan_y = st.pan_y;
        }
    });
    SetCapture(hwnd);
    SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_HAND));
    0
}

pub(super) unsafe fn on_right_down(hwnd: HWND) -> LRESULT {
    let (has_image, crop_active) = VIEWER.with(|v| {
        let st = v.borrow();
        (st.has_image(), st.crop.active)
    });
    if !has_image || crop_active {
        return 0;
    }
    let mut screen_pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut screen_pt);
    let mut wr = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    GetWindowRect(hwnd, &mut wr);
    VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.r_down = true;
        st.r_dragging = false;
        st.r_start_screen = screen_pt;
        st.r_orig_win = POINT {
            x: wr.left,
            y: wr.top,
        };
    });
    SetCapture(hwnd);
    0
}

pub(super) unsafe fn on_right_up(hwnd: HWND) -> LRESULT {
    let (was_down, was_dragging) = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        let res = (st.r_down, st.r_dragging);
        st.r_down = false;
        st.r_dragging = false;
        res
    });
    if was_down {
        ReleaseCapture();
        if !was_dragging {
            show_context_menu(hwnd);
        }
    }
    0
}

pub(super) unsafe fn on_mouse_move(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let (has_image, crop_active) = VIEWER.with(|v| {
        let st = v.borrow();
        (st.has_image(), st.crop.active)
    });
    if !has_image {
        let (x, y) = point_of(lparam);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetClientRect(hwnd, &mut rc);
        let vw = (rc.right - rc.left).max(1);
        let vh = (rc.bottom - rc.top).max(1);
        let hit = hit_test_empty_btn(x, y, vw, vh, dpi_scale(hwnd));
        SetCursor(LoadCursorW(
            std::ptr::null_mut(),
            if hit.is_some() { IDC_HAND } else { IDC_ARROW },
        ));
        let changed = VIEWER.with(|v| {
            let mut st = v.borrow_mut();
            if st.hovered_btn != hit {
                st.hovered_btn = hit;
                true
            } else {
                false
            }
        });
        if changed {
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        return 0;
    }

    if crop_active {
        let (x, y) = point_of(lparam);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetClientRect(hwnd, &mut rc);
        let vw = (rc.right - rc.left).max(1);
        let vh = (rc.bottom - rc.top).max(1);
        let scale = dpi_scale(hwnd);

        let (cursor_id, dirty) = VIEWER.with(|v| {
            let mut st = v.borrow_mut();
            let Some((img_w, img_h)) = st.current_image().map(|i| (i.width, i.height)) else {
                return (IDC_ARROW, false);
            };
            let ImageView {
                x: dx,
                y: dy,
                zoom: z,
                ..
            } = crop_view(img_w, img_h, vw, vh, scale);

            if st.crop.dragging != CropHandle::None {
                let img_x = (x - dx) as f32 / z;
                let img_y = (y - dy) as f32 / z;
                let moved = st.crop.update_drag(img_x, img_y, img_w, img_h);
                let cur = match st.crop.dragging {
                    CropHandle::NW | CropHandle::SE => IDC_SIZENWSE,
                    CropHandle::NE | CropHandle::SW => IDC_SIZENESW,
                    CropHandle::N | CropHandle::S => IDC_SIZENS,
                    CropHandle::W | CropHandle::E => IDC_SIZEWE,
                    _ => IDC_HAND,
                };
                return (cur, moved);
            }

            let btn_hit = hit_test_panel(x, y, vw, vh, scale);
            let btn_changed = st.crop.hover_btn != btn_hit;
            st.crop.hover_btn = btn_hit;
            if btn_hit.is_some() {
                return (IDC_HAND, btn_changed);
            }

            let handle = st.crop.hit_test_handle(x, y, dx, dy, z, scale);
            let cur = match handle {
                CropHandle::NW | CropHandle::SE => IDC_SIZENWSE,
                CropHandle::NE | CropHandle::SW => IDC_SIZENESW,
                CropHandle::N | CropHandle::S => IDC_SIZENS,
                CropHandle::W | CropHandle::E => IDC_SIZEWE,
                CropHandle::Inside => IDC_HAND,
                CropHandle::None => IDC_ARROW,
            };
            (cur, btn_changed)
        });
        SetCursor(LoadCursorW(std::ptr::null_mut(), cursor_id));
        if dirty {
            InvalidateRect(hwnd, std::ptr::null(), 0);
            UpdateWindow(hwnd);
        }
        return 0;
    }

    let mut screen_pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut screen_pt);

    let win_move = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        if st.r_down {
            let dx = screen_pt.x - st.r_start_screen.x;
            let dy = screen_pt.y - st.r_start_screen.y;
            if !st.r_dragging && (dx.abs() >= 4 || dy.abs() >= 4) {
                st.r_dragging = true;
                st.hover_edge = EdgeNav::None;
            }
            if st.r_dragging {
                return Some((st.r_orig_win.x + dx, st.r_orig_win.y + dy));
            }
        }
        None
    });
    if let Some((nx, ny)) = win_move {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            nx,
            ny,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER,
        );
        return 0;
    }

    let moved = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        if st.dragging {
            let new_px = st.drag_orig_pan_x + (screen_pt.x - st.drag_start_screen.x) as f32;
            let new_py = st.drag_orig_pan_y + (screen_pt.y - st.drag_start_screen.y) as f32;
            if new_px != st.pan_x || new_py != st.pan_y {
                st.pan_x = new_px;
                st.pan_y = new_py;
                return true;
            }
        }
        false
    });
    if moved {
        InvalidateRect(hwnd, std::ptr::null(), 0);
        UpdateWindow(hwnd);
        return 0;
    }

    let (x, _) = point_of(lparam);
    let (vw, _) = client_size(hwnd);
    let edge = hit_test_edge_nav(x, vw, dpi_scale(hwnd));
    SetCursor(LoadCursorW(
        std::ptr::null_mut(),
        if edge != EdgeNav::None {
            IDC_HAND
        } else {
            IDC_ARROW
        },
    ));
    let edge_changed = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        if st.hover_edge != edge {
            st.hover_edge = edge;
            true
        } else {
            false
        }
    });
    if edge_changed {
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
    0
}

pub(super) unsafe fn on_left_up(_hwnd: HWND) -> LRESULT {
    let released = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        let d = st.dragging;
        let c = st.crop.dragging != CropHandle::None;
        st.dragging = false;
        st.crop.dragging = CropHandle::None;
        d || c
    });
    if released {
        ReleaseCapture();
    }
    0
}
