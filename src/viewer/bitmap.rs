//! A decoded picture held in a GDI DIB section.

use super::*;

/// Decoded image stored directly in a GDI DIB section (single memory copy, fast BitBlt/StretchBlt).
pub(super) struct LoadedImage {
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) file_size: u64,
    pub(super) dc: HDC,
    pub(super) bmp: HBITMAP,
    pub(super) bits: *mut u8,
    /// Source had transparency; the DIB itself is flattened onto the viewer background.
    pub(super) has_alpha: bool,
    /// Halved copies, largest first.
    mips: Vec<LoadedImage>,
}

impl LoadedImage {
    pub(super) fn from_bgra(
        w: i32,
        h: i32,
        file_size: u64,
        src_fn: impl FnOnce(&mut [u8]),
    ) -> Result<Self, String> {
        if w <= 0 || h <= 0 {
            return Err("图片尺寸无效".to_string());
        }
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return Err("创建绘图上下文失败".to_string());
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed()],
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp =
                CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return Err("创建位图缓冲失败".to_string());
            }
            SelectObject(dc, bmp);

            let dst =
                std::slice::from_raw_parts_mut(bits as *mut u8, (w as usize) * (h as usize) * 4);
            src_fn(dst);

            Ok(Self {
                width: w,
                height: h,
                file_size,
                dc,
                bmp,
                bits: bits as *mut u8,
                has_alpha: false,
                mips: Vec::new(),
            })
        }
    }

    /// Copy decoded pixels into a DIB section.
    pub(super) fn from_frame(frame: Frame, file_size: u64) -> Result<Self, String> {
        let mut img = Self::from_bgra(frame.width, frame.height, file_size, |dst| {
            dst.copy_from_slice(&frame.bgra)
        })?;
        img.has_alpha = frame.has_alpha;
        for mip in frame.mips {
            img.mips
                .push(Self::from_bgra(mip.width, mip.height, file_size, |dst| {
                    dst.copy_from_slice(&mip.bgra)
                })?);
        }
        Ok(img)
    }

    /// The copy best suited to drawing the picture `draw_w` pixels wide.
    pub(super) fn level_for(&self, draw_w: i32) -> &LoadedImage {
        let widths = std::iter::once(self.width).chain(self.mips.iter().map(|m| m.width));
        match pick_level(widths, draw_w) {
            0 => self,
            i => &self.mips[i - 1],
        }
    }

    /// Rotate the in-memory BGRA DIB by `quarters` × 90° clockwise (1 = 90° CW, 2 = 180°, 3 = 90° CCW).
    pub(super) fn rotated(&self, quarters: u8) -> Result<Self, String> {
        let q = quarters % 4;
        let sw = self.width as usize;
        let sh = self.height as usize;
        let (dw, dh) = if q == 1 || q == 3 { (sh, sw) } else { (sw, sh) };
        let src = unsafe { std::slice::from_raw_parts(self.bits as *const u32, sw * sh) };

        let mut out = Self::from_bgra(dw as i32, dh as i32, self.file_size, |dst_bytes| {
            let dst = unsafe {
                std::slice::from_raw_parts_mut(dst_bytes.as_mut_ptr() as *mut u32, dw * dh)
            };
            match q {
                1 => {
                    for y in 0..sh {
                        let row = y * sw;
                        for x in 0..sw {
                            dst[x * dw + (sh - 1 - y)] = src[row + x];
                        }
                    }
                }
                2 => {
                    let total = sw * sh;
                    for i in 0..total {
                        dst[total - 1 - i] = src[i];
                    }
                }
                3 => {
                    for y in 0..sh {
                        let row = y * sw;
                        for x in 0..sw {
                            dst[(sw - 1 - x) * dw + y] = src[row + x];
                        }
                    }
                }
                _ => dst.copy_from_slice(src),
            }
        })?;
        out.has_alpha = self.has_alpha;
        for mip in &self.mips {
            out.mips.push(mip.rotated(quarters)?);
        }
        Ok(out)
    }
}

impl Drop for LoadedImage {
    fn drop(&mut self) {
        unsafe {
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
            }
        }
    }
}
