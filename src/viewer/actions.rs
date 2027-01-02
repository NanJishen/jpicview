//! Things done to the current picture: copy, rename, delete, menu.

use super::*;

pub(super) const CF_DIB: u32 = 8;

/// Rotate the displayed frames clockwise; an open crop selection starts over.
pub(super) fn rotate_current_image(quarters: u8) {
    let (hwnd, dims) = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        if st.frames.is_empty() {
            return (st.hwnd, None);
        }
        let mut new_frames = Vec::with_capacity(st.frames.len());
        for f in &st.frames {
            match f.rotated(quarters) {
                Ok(rf) => new_frames.push(rf),
                Err(_) => return (st.hwnd, None),
            }
        }
        let (w, h) = (new_frames[0].width, new_frames[0].height);
        st.frames = new_frames;
        st.rotation_quarters = (st.rotation_quarters + quarters) % 4;
        st.invalidate_scaled_cache();
        if st.crop.active {
            let aspect = st.crop.aspect;
            st.crop.open(w, h);
            st.crop.reset_to_aspect(aspect, w, h);
        }
        st.set_view(true, 1.0);
        (st.hwnd, Some((w, h, st.crop.active)))
    });

    if let Some((w, h, cropping)) = dims {
        unsafe { KillTimer(hwnd, TIMER_ZOOM_ANIM) };
        // The window stays put while the panel is in use.
        if !cropping {
            fit_window_to_picture(hwnd, w, h);
        }
        sync_viewer_title();
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }
}

/// Size the window for a picture, unless the user has maximized it.
pub(super) fn fit_window_to_picture(hwnd: HWND, width: i32, height: i32) {
    if unsafe { IsZoomed(hwnd) } != 0 {
        return;
    }
    if let Some((x, y, w, h)) = ViewerState::compute_window_rect(hwnd, width, height) {
        unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER) };
    }
}

pub(super) fn toggle_maximize(hwnd: HWND) {
    unsafe {
        let command = if IsZoomed(hwnd) != 0 {
            SW_RESTORE
        } else {
            SW_MAXIMIZE
        };
        ShowWindow(hwnd, command);
    }
}

/// Leave the crop panel, undoing any rotation made while it was open.
pub(super) fn cancel_crop(hwnd: HWND) {
    let undo = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.crop.close();
        (st.crop_entry_rotation + 4 - st.rotation_quarters) % 4
    });
    if undo != 0 {
        rotate_current_image(undo);
    }
    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
}

pub(super) fn open_in_editor(hwnd: HWND) {
    let Some(img_path) = VIEWER.with(|v| v.borrow().current_path.clone()) else {
        return;
    };
    // Use symlink_metadata instead of Path::exists so WindowsApps execution aliases pass
    let editor = match get_editor_path().filter(|p| std::fs::symlink_metadata(p).is_ok()) {
        Some(p) => p,
        None => {
            let Some(picked) = pick_editor_dialog(hwnd) else {
                return;
            };
            picked
        }
    };
    unsafe {
        let op = to_wide("open");
        let file = to_wide(&editor.to_string_lossy());
        let params = to_wide(&format!("\"{}\"", img_path.to_string_lossy()));
        let res = ShellExecuteW(
            hwnd,
            op.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
        if (res as isize) <= 32 {
            error_box(
                hwnd,
                "极限看图",
                "无法启动外部编辑器，请在托盘「设置 → 编辑器设置」中重新选择。",
            );
        }
    }
}

pub(super) fn delete_current_image(hwnd: HWND) {
    let Some(current) = VIEWER.with(|v| v.borrow().current_path.clone()) else {
        return;
    };
    let next_candidate = current.parent().and_then(|dir| {
        let files = list_images_in_dir(dir);
        if files.len() <= 1 {
            return None;
        }
        let idx = files.iter().position(|p| p == &current)?;
        if idx + 1 < files.len() {
            Some(files[idx + 1].clone())
        } else {
            Some(files[idx - 1].clone())
        }
    });

    // Double null-terminated UTF-16 path required by SHFileOperationW
    let mut from: Vec<u16> = current
        .to_string_lossy()
        .encode_utf16()
        .chain([0u16, 0u16])
        .collect();
    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: from.as_mut_ptr(),
        pTo: std::ptr::null(),
        fFlags: FOF_ALLOWUNDO as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    let res = unsafe { SHFileOperationW(&mut op) };
    // The shell dialog pumps messages: another image may have been opened meanwhile.
    let still_shown = VIEWER.with(|v| v.borrow().current_path.as_ref() == Some(&current));
    if res == 0 && op.fAnyOperationsAborted == 0 && !current.exists() && still_shown {
        // Never leave a deleted file on screen while the next one loads.
        let opened_meanwhile = VIEWER.with(|v| {
            let mut st = v.borrow_mut();
            let pending = st.pending.take();
            st.release_current_image();
            st.pending = pending;
            st.pending.is_some()
        });
        match next_candidate {
            Some(next) if !opened_meanwhile => load_image_and_refresh(next, true),
            _ => {
                sync_viewer_title();
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            }
        }
    }
}

/// Bottom-up 32-bit `CF_DIB` payload from top-down BGRA rows.
pub(super) fn dib_bytes(w: i32, h: i32, bgra: &[u8]) -> Vec<u8> {
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: bgra.len() as u32,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    let header_bytes = unsafe {
        std::slice::from_raw_parts(
            &header as *const BITMAPINFOHEADER as *const u8,
            std::mem::size_of::<BITMAPINFOHEADER>(),
        )
    };
    let mut out = Vec::with_capacity(header_bytes.len() + bgra.len());
    out.extend_from_slice(header_bytes);
    for row in bgra.chunks_exact(w as usize * 4).rev() {
        out.extend_from_slice(row);
    }
    out
}

/// Clipboard payloads for a transparent image: a PNG that keeps alpha, plus a
/// DIB flattened onto white for applications that only understand bitmaps.
pub(super) fn transparent_payloads(rgba: RgbaImage, quarters: u8) -> Option<(Vec<u8>, Vec<u8>)> {
    let img = DynamicImage::ImageRgba8(rgba);
    let img = rotate_quarters(img, quarters);
    let mut png = Cursor::new(Vec::new());
    img.write_to(&mut png, ImageFormat::Png).ok()?;

    let rgba = img.into_rgba8();
    let (w, h) = (rgba.width() as i32, rgba.height() as i32);
    let mut bgra = rgba.into_raw();
    for px in bgra.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        let flat = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        let (r, g, b) = (flat(px[0]), flat(px[1]), flat(px[2]));
        px.copy_from_slice(&[b, g, r, 255]);
    }
    Some((png.into_inner(), dib_bytes(w, h, &bgra)))
}

/// Hand one buffer to the (already open) clipboard.
pub(super) unsafe fn put_clipboard(format: u32, data: &[u8]) -> bool {
    let hmem = GlobalAlloc(GMEM_MOVEABLE, data.len());
    if hmem.is_null() {
        return false;
    }
    let ptr = GlobalLock(hmem) as *mut u8;
    if ptr.is_null() {
        GlobalFree(hmem);
        return false;
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
    GlobalUnlock(hmem);
    // On success the system owns the memory; otherwise it is still ours to free.
    if SetClipboardData(format, hmem as HANDLE).is_null() {
        GlobalFree(hmem);
        return false;
    }
    true
}

/// Build `(format, bytes)` pairs for the picture currently on screen.
pub(super) fn clipboard_payloads() -> Option<Vec<(u32, Vec<u8>)>> {
    // `Ok` = opaque, ready to copy from the DIB; `Err` = transparent, re-read the source.
    let source = VIEWER.with(|v| {
        let st = v.borrow();
        let img = st.current_image()?;
        if img.bits.is_null() {
            return None;
        }
        if img.has_alpha {
            let path = st.current_path.clone()?;
            let animated = st.frames.len() > 1;
            Some(Err((path, animated, st.anim_frame, st.rotation_quarters)))
        } else {
            let len = img.width as usize * img.height as usize * 4;
            let bgra = unsafe { std::slice::from_raw_parts(img.bits, len) };
            Some(Ok(dib_bytes(img.width, img.height, bgra)))
        }
    })?;

    match source {
        Ok(dib) => Some(vec![(CF_DIB, dib)]),
        Err((path, animated, frame, quarters)) => {
            let rgba = if animated {
                animation_frame(&path, frame)?
            } else {
                let mut rgba = open_oriented(&path).ok()?.into_rgba8();
                convert_to_srgb(&path, &mut rgba);
                rgba
            };
            let (png, dib) = transparent_payloads(rgba, quarters)?;
            let png_format = unsafe { RegisterClipboardFormatW(to_wide("PNG").as_ptr()) };
            Some(vec![(png_format, png), (CF_DIB, dib)])
        }
    }
}

pub(super) fn copy_image_to_clipboard(hwnd: HWND) {
    let copied = clipboard_payloads().is_some_and(|items| unsafe {
        if OpenClipboard(hwnd) == 0 {
            return false;
        }
        EmptyClipboard();
        let mut ok = true;
        for (format, data) in &items {
            ok &= put_clipboard(*format, data);
        }
        CloseClipboard();
        ok
    });
    if !copied {
        error_box(hwnd, "极限看图", "复制图片到剪贴板失败。");
    }
}

pub(super) fn rename_current_image(hwnd: HWND) {
    let Some(current) = VIEWER.with(|v| v.borrow().current_path.clone()) else {
        return;
    };
    let stem = current
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = current
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some(dir) = current.parent() else {
        return;
    };

    let Some(new_stem) = show_rename_dialog(hwnd, &stem, &ext) else {
        return;
    };
    let new_stem = new_stem.trim();
    if new_stem.is_empty() || new_stem == stem {
        return;
    }
    if new_stem
        .chars()
        .any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        error_box(hwnd, "重命名", "文件名包含非法字符，请重新输入。");
        return;
    }

    let new_name = if ext.is_empty() {
        new_stem.to_string()
    } else {
        format!("{new_stem}.{ext}")
    };
    let new_path = dir.join(new_name);
    // A case-only change "exists" on Windows because it resolves to the same file.
    let same_file = std::fs::canonicalize(&new_path)
        .ok()
        .zip(std::fs::canonicalize(&current).ok())
        .is_some_and(|(a, b)| a == b);
    if new_path.exists() && !same_file {
        error_box(hwnd, "重命名", "目标文件名已存在，请换一个名称。");
        return;
    }

    match std::fs::rename(&current, &new_path) {
        Ok(()) => {
            VIEWER.with(|v| {
                let mut st = v.borrow_mut();
                if st.current_path.as_ref() == Some(&current) {
                    st.current_path = Some(new_path);
                }
            });
            sync_viewer_title();
        }
        Err(e) => {
            error_box(hwnd, "重命名", &format!("重命名失败: {e}"));
        }
    }
}

pub(super) fn set_as_wallpaper(hwnd: HWND) {
    let info = VIEWER.with(|v| {
        let st = v.borrow();
        let path = st.current_path.clone()?;
        Some((path, st.rotation_quarters))
    });
    let Some((src_path, rot)) = info else {
        return;
    };

    let ext = src_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let direct_ok = rot == 0
        && matches!(ext.as_str(), "bmp" | "jpg" | "jpeg" | "png")
        && !needs_reorientation(&src_path);

    let target_path = if direct_ok {
        src_path
    } else {
        let Ok(mut img) = open_for_export(&src_path) else {
            error_box(hwnd, "极限看图", "读取图片失败，无法设为壁纸。");
            return;
        };
        img = rotate_quarters(img, rot);
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("jpicview");
        let _ = std::fs::create_dir_all(&base);
        let out = base.join("wallpaper.bmp");
        if let Err(e) = img.save_with_format(&out, image::ImageFormat::Bmp) {
            error_box(hwnd, "极限看图", &format!("转换壁纸文件失败: {e}"));
            return;
        }
        out
    };

    unsafe {
        let mut wide = to_wide(&target_path.to_string_lossy());
        let ok = SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            wide.as_mut_ptr() as *mut core::ffi::c_void,
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        );
        if ok != 0 {
            let msg = to_wide("已设为桌面壁纸。");
            let title = to_wide("极限看图");
            MessageBoxW(
                hwnd,
                msg.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            );
        } else {
            error_box(hwnd, "极限看图", "设置桌面壁纸失败。");
        }
    }
}

pub(super) fn start_crop(hwnd: HWND) {
    VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        if let Some((w, h)) = st.current_image().map(|i| (i.width, i.height)) {
            st.crop.open(w, h);
            st.crop_entry_rotation = st.rotation_quarters;
            st.set_view(true, 1.0);
        }
    });
    unsafe { KillTimer(hwnd, TIMER_ZOOM_ANIM) };
    sync_viewer_title();
    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
}

pub(super) fn save_current_as(hwnd: HWND) {
    let info = VIEWER.with(|v| {
        let st = v.borrow();
        let img = st.current_image()?;
        let path = st.current_path.clone()?;
        let animated = st.frames.len() > 1;
        Some((
            path,
            img.width as u32,
            img.height as u32,
            st.rotation_quarters,
            animated,
        ))
    });
    if let Some((path, w, h, rot, animated)) = info {
        show_save_as_dialog(hwnd, path, w, h, rot, animated);
    }
}

pub(super) fn toggle_topmost(hwnd: HWND) {
    let topmost = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.topmost = !st.topmost;
        st.topmost
    });
    apply_topmost(hwnd, topmost);
    sync_viewer_title();
}

pub(super) fn apply_topmost(hwnd: HWND, topmost: bool) {
    let order = if topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    unsafe { SetWindowPos(hwnd, order, 0, 0, 0, 0, flags) };
}

pub(super) fn toggle_info(hwnd: HWND) {
    VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.show_info = !st.show_info;
        // Read afresh every time the panel is opened.
        st.info = None;
    });
    unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
}
