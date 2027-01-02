//! Requesting, decoding ahead and putting pictures on screen.

use super::*;

pub(super) const WM_DECODED: u32 = WM_APP + 11;

pub(super) type Decoded = Result<Media, String>;

/// Look-ahead keeps at most this many decoded bytes per neighbour.
pub(super) const MAX_AHEAD_BYTES: usize = 128 * 1024 * 1024;

pub(super) const MAX_AHEAD_FILE: u64 = 48 * 1024 * 1024;

/// Viewer window to wake when a decode finishes.
pub(super) static NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);

pub(super) fn loader() -> &'static Loader<Decoded> {
    static LOADER: OnceLock<Loader<Decoded>> = OnceLock::new();
    LOADER.get_or_init(|| {
        Loader::new(
            decode_media,
            || {
                let hwnd = NOTIFY_HWND.load(Ordering::Relaxed) as HWND;
                if !hwnd.is_null() {
                    unsafe { PostMessageW(hwnd, WM_DECODED, 0, 0) };
                }
            },
            |result| {
                result
                    .as_ref()
                    .is_ok_and(|m| m.frames.len() == 1 && m.bytes() <= MAX_AHEAD_BYTES)
            },
        )
    })
}

/// A file that has been requested but is not on screen yet.
#[derive(Clone)]
pub(super) struct Pending {
    pub(super) path: PathBuf,
    pub(super) resize: bool,
}

/// Show `path`, decoding it in the background unless look-ahead already has it.
pub(super) fn load_image_and_refresh(path: PathBuf, resize_to_image: bool) {
    let (hwnd, first) = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.pending = Some(Pending {
            path: path.clone(),
            resize: resize_to_image,
        });
        (st.hwnd, !st.has_image())
    });
    NOTIFY_HWND.store(hwnd as isize, Ordering::Relaxed);

    if let Some(result) = loader().request(Key::of(&path)) {
        finish_load(result);
        return;
    }
    // With nothing on screen yet, a short wait avoids resizing a visible blank window.
    if first {
        if let Some((_, result)) = loader().wait(Duration::from_millis(150)) {
            finish_load(result);
            return;
        }
    }
    sync_viewer_title();
    if !hwnd.is_null() {
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }
}

/// A background decode finished.
pub(super) fn on_decoded() {
    if let Some((key, result)) = loader().take() {
        let wanted = VIEWER.with(|v| {
            v.borrow()
                .pending
                .as_ref()
                .is_some_and(|p| p.path == key.path)
        });
        if wanted {
            finish_load(result);
        }
    }
}

/// Decode the neighbours of `path` while idle.
pub(super) fn look_ahead(path: &Path, heading: isize) {
    let Some(dir) = path.parent() else {
        return;
    };
    let files = list_images_in_dir(dir);
    let Some(index) = files.iter().position(|p| p == path) else {
        return;
    };
    let len = files.len() as isize;
    let mut keys = Vec::with_capacity(2);
    for step in [heading, -heading] {
        let i = (index as isize + step).rem_euclid(len) as usize;
        // GIFs and very large files would be decoded only to be thrown away.
        let wasteful = files[i]
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
            || std::fs::metadata(&files[i]).is_ok_and(|m| m.len() > MAX_AHEAD_FILE);
        if i != index && !wasteful {
            keys.push(Key::of(&files[i]));
        }
    }
    keys.dedup();
    loader().look_ahead(keys);
}

/// Put a decoded file on screen without holding a RefCell borrow across Win32 messages.
pub(super) fn finish_load(result: Decoded) {
    let Some(Pending {
        path,
        resize: resize_to_image,
    }) = VIEWER.with(|v| v.borrow_mut().pending.take())
    else {
        return;
    };
    // Frames are converted one at a time, releasing each pixel buffer as it goes.
    let loaded = result.and_then(|media| {
        let Media {
            frames,
            loop_count,
            file_size,
            truncated,
        } = media;
        let mut images = Vec::with_capacity(frames.len());
        let mut delays = Vec::with_capacity(frames.len());
        for frame in frames {
            delays.push(frame.delay_ms);
            images.push(LoadedImage::from_frame(frame, file_size)?);
        }
        Ok((images, delays, loop_count, truncated))
    });
    let shown = loaded.is_ok().then(|| path.clone());

    let (hwnd, img_dims, start_delay) = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.invalidate_scaled_cache();
        st.crop.close();
        st.zoom_anim = None;
        if !st.hwnd.is_null() {
            unsafe {
                KillTimer(st.hwnd, TIMER_ANIM);
                KillTimer(st.hwnd, TIMER_ZOOM_ANIM);
            }
        }
        let (dims, delay) = match loaded {
            Ok((images, delays, loop_count, truncated)) => {
                let d = (images[0].width, images[0].height);
                let is_anim = images.len() > 1;
                let first_delay = is_anim.then(|| delays[0]);
                st.info = None;
                st.frames = images;
                st.frame_delays = delays;
                st.loop_count = loop_count;
                st.truncated = truncated;
                st.anim_frame = 0;
                st.anim_loops_done = 0;
                st.anim_playing = is_anim;
                st.current_path = Some(path);
                st.error_msg = None;
                st.hovered_btn = None;
                st.hover_edge = EdgeNav::None;
                st.rotation_quarters = 0;
                st.set_view(true, 1.0);
                (Some(d), first_delay)
            }
            Err(err) => {
                st.frames.clear();
                st.frame_delays.clear();
                st.anim_playing = false;
                st.current_path = None;
                st.truncated = false;
                st.error_msg = Some(err);
                (None, None)
            }
        };
        (st.hwnd, dims, delay)
    });

    if let Some(ms) = start_delay {
        if !hwnd.is_null() {
            unsafe { SetTimer(hwnd, TIMER_ANIM, ms, None) };
        }
    }

    if resize_to_image {
        if let Some((iw, ih)) = img_dims {
            fit_window_to_picture(hwnd, iw, ih);
        }
    }

    sync_viewer_title();
    if !hwnd.is_null() {
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }

    if let Some(p) = shown {
        let heading = VIEWER.with(|v| v.borrow().heading);
        look_ahead(&p, heading);
    }
}

pub(super) fn step_sibling_image(delta: isize) {
    let next_path = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        st.heading = delta.signum();
        // Keep advancing while the previous step is still loading.
        let current = st
            .pending
            .as_ref()
            .map(|p| &p.path)
            .or(st.current_path.as_ref())?;
        let dir = current.parent()?;
        let mut files = list_images_in_dir(dir);
        if files.is_empty() {
            return None;
        }
        let cur_idx = files.iter().position(|p| p == current).unwrap_or(0) as isize;
        let len = files.len() as isize;
        let next_idx = ((cur_idx + delta) % len + len) % len;
        Some(files.swap_remove(next_idx as usize))
    });
    if let Some(p) = next_path {
        load_image_and_refresh(p, true);
    }
}
