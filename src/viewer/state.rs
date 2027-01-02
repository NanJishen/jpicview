//! Per-window state and the values derived from it.

use super::*;

/// Zoom heading towards `target`, holding the picture still under `anchor`.
pub(super) struct ZoomAnim {
    pub(super) target: f32,
    /// Cursor position relative to the centre of the view.
    pub(super) anchor: (f32, f32),
    /// Zoom and pan when the anchor was set.
    pub(super) base_zoom: f32,
    pub(super) base_pan: (f32, f32),
    pub(super) last_tick: Instant,
}

pub(super) struct ViewerState {
    pub(super) host_hwnd: HWND,
    pub(super) hwnd: HWND,
    pub(super) frames: Vec<LoadedImage>,
    pub(super) frame_delays: Vec<u32>,
    pub(super) loop_count: Option<u32>,
    pub(super) anim_frame: usize,
    pub(super) anim_loops_done: u32,
    pub(super) anim_playing: bool,
    pub(super) current_path: Option<PathBuf>,
    pub(super) pending: Option<Pending>,
    /// Direction of the last browse step, decoded ahead first.
    pub(super) heading: isize,
    pub(super) truncated: bool,
    pub(super) error_msg: Option<String>,
    pub(super) hovered_btn: Option<EmptyBtn>,
    pub(super) hover_edge: EdgeNav,
    pub(super) rotation_quarters: u8,
    pub(super) last_title: String,
    pub(super) zoom: f32,
    pub(super) fit_mode: bool,
    pub(super) pan_x: f32,
    pub(super) pan_y: f32,
    /// Running smooth-zoom animation.
    pub(super) zoom_anim: Option<ZoomAnim>,
    /// Keep the window above others; survives hiding to the tray.
    pub(super) topmost: bool,
    pub(super) show_info: bool,
    /// Rotation when the crop panel was opened, restored on cancel.
    pub(super) crop_entry_rotation: u8,
    /// Rows of the info panel for the picture they were read from.
    pub(super) info: Option<Info>,
    // Left-button pan state
    pub(super) dragging: bool,
    pub(super) drag_start_screen: POINT,
    pub(super) drag_orig_pan_x: f32,
    pub(super) drag_orig_pan_y: f32,
    // Right-click drag to move viewer window (vs short right-click for context menu)
    pub(super) r_down: bool,
    pub(super) r_dragging: bool,
    pub(super) r_start_screen: POINT,
    pub(super) r_orig_win: POINT,
    // Crop mode state
    pub(super) crop: CropState,
    /// Reusable window backbuffer.
    pub(super) back: BackBuffer,
    /// Cached scaled image surface so panning/dragging only runs a single fast BitBlt.
    pub(super) scaled: BackBuffer,
    pub(super) scaled_nearest: bool,
    pub(super) scaled_frame_idx: usize,
}

impl ViewerState {
    pub(super) fn new() -> Self {
        Self {
            host_hwnd: std::ptr::null_mut(),
            hwnd: std::ptr::null_mut(),
            frames: Vec::new(),
            frame_delays: Vec::new(),
            loop_count: None,
            anim_frame: 0,
            anim_loops_done: 0,
            anim_playing: false,
            current_path: None,
            pending: None,
            heading: 1,
            truncated: false,
            error_msg: None,
            hovered_btn: None,
            hover_edge: EdgeNav::None,
            rotation_quarters: 0,
            last_title: String::new(),
            zoom: 1.0,
            fit_mode: true,
            pan_x: 0.0,
            pan_y: 0.0,
            zoom_anim: None,
            topmost: false,
            show_info: false,
            crop_entry_rotation: 0,
            info: None,
            dragging: false,
            drag_start_screen: POINT { x: 0, y: 0 },
            drag_orig_pan_x: 0.0,
            drag_orig_pan_y: 0.0,
            r_down: false,
            r_dragging: false,
            r_start_screen: POINT { x: 0, y: 0 },
            r_orig_win: POINT { x: 0, y: 0 },
            crop: CropState::new(),
            back: BackBuffer::new(),
            scaled: BackBuffer::new(),
            scaled_nearest: false,
            scaled_frame_idx: usize::MAX,
        }
    }

    pub(super) fn current_image(&self) -> Option<&LoadedImage> {
        self.frames
            .get(self.anim_frame)
            .or_else(|| self.frames.first())
    }

    pub(super) fn has_image(&self) -> bool {
        !self.frames.is_empty()
    }

    pub(super) fn effective_zoom(&self, view_w: i32, view_h: i32) -> f32 {
        if let Some(img) = self.current_image() {
            if self.fit_mode && view_w > 0 && view_h > 0 && img.width > 0 && img.height > 0 {
                let zx = view_w as f32 / img.width as f32;
                let zy = view_h as f32 / img.height as f32;
                zx.min(zy).min(1.0)
            } else {
                self.zoom
            }
        } else {
            1.0
        }
    }

    /// Jump to a centred view: fitted to the window, or at `zoom`.
    pub(super) fn set_view(&mut self, fit: bool, zoom: f32) {
        self.zoom_anim = None;
        self.fit_mode = fit;
        self.zoom = zoom;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    pub(super) fn invalidate_scaled_cache(&mut self) {
        self.scaled.release();
        self.scaled_frame_idx = usize::MAX;
    }

    pub(super) fn compute_draw_rect(
        &self,
        vw: i32,
        vh: i32,
    ) -> Option<(i32, i32, i32, i32, f32, i32, i32)> {
        let img = self.current_image()?;
        let z = self.effective_zoom(vw, vh);
        let draw_w = (img.width as f32 * z).round().max(1.0) as i32;
        let draw_h = (img.height as f32 * z).round().max(1.0) as i32;
        let draw_x = ((vw - draw_w) as f32 * 0.5 + self.pan_x).round() as i32;
        let draw_y = ((vh - draw_h) as f32 * 0.5 + self.pan_y).round() as i32;
        Some((draw_x, draw_y, draw_w, draw_h, z, img.width, img.height))
    }

    /// Resize the viewer window to match the given image dimensions,
    /// clamped comfortably within the current monitor's work area.
    pub(super) fn compute_window_rect(
        hwnd: HWND,
        img_w: i32,
        img_h: i32,
    ) -> Option<(i32, i32, i32, i32)> {
        if hwnd.is_null() || img_w <= 0 || img_h <= 0 {
            return None;
        }
        unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut mi) == 0 {
                return None;
            }
            let work = mi.rcWork;
            let work_w = (work.right - work.left).max(400);
            let work_h = (work.bottom - work.top).max(300);

            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = dpi as f32 / 96.0;

            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let mut frame = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            AdjustWindowRectExForDpi(&mut frame, style, 0, ex_style, dpi);
            let border_w = (frame.right - frame.left).max(0);
            let border_h = (frame.bottom - frame.top).max(0);

            let max_cw = ((work_w as f32 * 0.85) as i32 - border_w).max(320);
            let max_ch = ((work_h as f32 * 0.85) as i32 - border_h).max(220);

            let mut cw = img_w as f32;
            let mut ch = img_h as f32;
            let down_scale = (max_cw as f32 / cw).min(max_ch as f32 / ch).min(1.0);
            cw *= down_scale;
            ch *= down_scale;

            let min_cw = (360.0 * scale).min(max_cw as f32);
            let min_ch = (240.0 * scale).min(max_ch as f32);
            if cw < min_cw || ch < min_ch {
                let up_scale = (min_cw / cw)
                    .max(min_ch / ch)
                    .min((max_cw as f32 / cw).min(max_ch as f32 / ch));
                cw *= up_scale;
                ch *= up_scale;
            }

            let win_w = cw.round() as i32 + border_w;
            let win_h = ch.round() as i32 + border_h;
            let win_x = work.left + (work_w - win_w) / 2;
            let win_y = work.top + (work_h - win_h) / 2;
            Some((win_x, win_y, win_w, win_h))
        }
    }

    pub(super) fn format_title(&self, vw: i32, vh: i32) -> String {
        if let (Some(img), Some(path)) = (self.current_image(), &self.current_path) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let pct = (self.effective_zoom(vw, vh) * 100.0).round() as i32;
            let size_str = format_file_size(img.file_size);
            let mut title = format!(
                "{name} · {}×{} · {pct}% · {size_str}",
                img.width, img.height
            );
            if self.truncated {
                title.push_str(" · 动图过大，仅显示首帧");
            }
            if self.topmost {
                title.push_str(" · 置顶");
            }
            if self.pending.is_some() {
                title.push_str(" · 加载中…");
            }
            title
        } else {
            "极限看图".to_string()
        }
    }

    /// Release image, animation frames, caches, and backbuffer immediately.
    pub(super) fn release_current_image(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                KillTimer(self.hwnd, TIMER_ANIM);
                KillTimer(self.hwnd, TIMER_ZOOM_ANIM);
            }
        }
        self.frames.clear();
        self.frame_delays.clear();
        self.loop_count = None;
        self.anim_frame = 0;
        self.anim_loops_done = 0;
        self.anim_playing = false;
        self.current_path = None;
        self.pending = None;
        self.truncated = false;
        self.error_msg = None;
        self.hovered_btn = None;
        self.hover_edge = EdgeNav::None;
        self.rotation_quarters = 0;
        self.last_title.clear();
        self.zoom_anim = None;
        self.info = None;
        self.dragging = false;
        self.r_down = false;
        self.r_dragging = false;
        self.crop.close();
        self.scaled.release();
        self.scaled_frame_idx = usize::MAX;
        self.back.release();
    }
}

thread_local! {
    pub(super) static VIEWER: RefCell<ViewerState> = RefCell::new(ViewerState::new());
}

/// Update window title WITHOUT holding any RefCell borrow across SetWindowTextW,
/// and skip redundant updates when the title string is unchanged.
pub(super) fn sync_viewer_title() {
    let hwnd = VIEWER.with(|v| v.borrow().hwnd);
    if hwnd.is_null() {
        return;
    }
    let (vw, vh) = client_size(hwnd);

    let new_title = VIEWER.with(|v| {
        let mut st = v.borrow_mut();
        let t = st.format_title(vw, vh);
        if t == st.last_title {
            None
        } else {
            st.last_title = t.clone();
            Some(t)
        }
    });

    if let Some(title) = new_title {
        let w = to_wide(&title);
        unsafe { SetWindowTextW(hwnd, w.as_ptr()) };
    }
}
