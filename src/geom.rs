/// One axis of a zoomed blit. The picture covers `draw_len` pixels starting at
/// `draw_pos`; returns `(dest, dest_len, src, src_len)` for the whole source
/// pixels that fall inside `0..view_len`, or `None` when nothing is visible.
pub fn visible_span(
    draw_pos: i32,
    draw_len: i32,
    src_len: i32,
    view_len: i32,
) -> Option<(i32, i32, i32, i32)> {
    if draw_len <= 0 || src_len <= 0 || draw_pos >= view_len || draw_pos + draw_len <= 0 {
        return None;
    }
    let scale = draw_len as f64 / src_len as f64;
    let first = (((-draw_pos) as f64 / scale).floor() as i32).clamp(0, src_len - 1);
    let last = (((view_len - draw_pos) as f64 / scale).ceil() as i32).clamp(first + 1, src_len);
    // Both edges are derived from source pixel boundaries, so panning does not jitter.
    let start = draw_pos + (first as f64 * scale).round() as i32;
    let end = draw_pos + (last as f64 * scale).round() as i32;
    Some((start, end - start, first, last - first))
}

/// Pan offset that keeps the picture point under `anchor` still while the zoom
/// changes by `ratio`. Both are measured from the centre of the view.
pub fn anchored_pan(pan: f32, anchor: f32, ratio: f32) -> f32 {
    anchor - (anchor - pan) * ratio
}

/// Advance a zoom animation by `dt` seconds; returns the zoom and whether it
/// has arrived. Interpolates in log space so zooming in and out feel alike, and
/// depends only on elapsed time, not on how often it is called.
pub fn zoom_step(current: f32, target: f32, dt: f32) -> (f32, bool) {
    /// Time constant of the exponential ease-out, in seconds.
    const TAU: f32 = 0.055;
    let left = (target / current).ln() * (-dt.max(0.0) / TAU).exp();
    if left.abs() < 0.003 {
        (target, true)
    } else {
        (target / left.exp(), false)
    }
}

/// Index of the smallest level (widths listed largest first) that still has at
/// least `draw_w` pixels, so scaling never starts from more data than needed.
pub fn pick_level(widths: impl Iterator<Item = i32>, draw_w: i32) -> usize {
    widths
        .enumerate()
        .take_while(|&(i, w)| i == 0 || w >= draw_w)
        .last()
        .map_or(0, |(i, _)| i)
}

/// A picture's rectangle on screen and the zoom that produced it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageView {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub zoom: f32,
}

/// Centre a picture in a `view_w` × `view_h` area, shrinking (never enlarging) it.
pub fn fit_center(img_w: i32, img_h: i32, view_w: i32, view_h: i32) -> ImageView {
    let zoom = (view_w as f32 / img_w.max(1) as f32)
        .min(view_h as f32 / img_h.max(1) as f32)
        .min(1.0);
    let w = (img_w as f32 * zoom).round().max(1.0) as i32;
    let h = (img_h as f32 * zoom).round().max(1.0) as i32;
    ImageView {
        x: (view_w - w) / 2,
        y: (view_h - h) / 2,
        w,
        h,
        zoom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_center_shrinks_and_centres() {
        let v = fit_center(2000, 1000, 800, 600);
        assert_eq!((v.x, v.y, v.w, v.h), (0, 100, 800, 400));
        assert_eq!(v.zoom, 0.4);
    }

    #[test]
    fn fit_center_never_enlarges() {
        let v = fit_center(100, 50, 800, 600);
        assert_eq!((v.x, v.y, v.w, v.h, v.zoom), (350, 275, 100, 50, 1.0));
    }

    #[test]
    fn visible_span_covers_the_view_with_whole_source_pixels() {
        for (pos, len) in [(-5000, 16000), (100, 16000), (-15900, 16000), (-3, 333)] {
            let (dest, dest_len, src, src_len) = visible_span(pos, len, 1000, 800).unwrap();
            assert!(src >= 0 && src + src_len <= 1000);
            assert!(dest <= pos.max(0));
            assert!(dest + dest_len >= (pos + len).min(800));
        }
    }

    #[test]
    fn zooming_keeps_the_anchored_point_still() {
        // Picture point under the anchor, before and after doubling the zoom.
        let (pan, anchor) = (30.0, 100.0);
        let before = (anchor - pan) / 1.0;
        let after = (anchor - anchored_pan(pan, anchor, 2.0)) / 2.0;
        assert_eq!(before, after);
    }

    #[test]
    fn zoom_animation_is_independent_of_frame_rate() {
        let (one_step, _) = zoom_step(1.0, 4.0, 0.06);
        let (half, _) = zoom_step(1.0, 4.0, 0.03);
        let (two_steps, _) = zoom_step(half, 4.0, 0.03);
        assert!((one_step - two_steps).abs() < 1e-4);
        assert_eq!(zoom_step(1.0, 4.0, 1.0), (4.0, true));
        assert_eq!(zoom_step(4.0, 0.5, 1.0), (0.5, true));
    }

    #[test]
    fn the_level_is_never_smaller_than_the_drawing() {
        let widths = [4000, 2000, 1000];
        let pick = |w| pick_level(widths.into_iter(), w);
        assert_eq!(pick(8000), 0);
        assert_eq!(pick(2001), 0);
        assert_eq!(pick(2000), 1);
        assert_eq!(pick(100), 2);
    }

    #[test]
    fn visible_span_is_empty_off_screen() {
        assert_eq!(visible_span(900, 100, 10, 800), None);
        assert_eq!(visible_span(-100, 100, 10, 800), None);
        assert_eq!(visible_span(0, 0, 10, 800), None);
    }
}
