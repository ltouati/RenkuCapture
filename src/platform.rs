// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

use crate::capture::{CaptureRect, CapturedImage};

#[cfg(target_os = "haiku")]
mod haiku_ffi {
    use super::*;

    #[repr(C)]
    struct CaptureFrame {
        width: u32,
        height: u32,
        rgba: *mut u8,
        len: usize,
    }

    unsafe extern "C" {
        fn renku_capture_screen_rect(
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            include_cursor: i32,
            out: *mut CaptureFrame,
        ) -> i32;
        fn renku_capture_free_frame(frame: *mut CaptureFrame);
        fn renku_capture_screen_size(out_w: *mut u32, out_h: *mut u32);
    }

    pub fn screen_size() -> (u32, u32) {
        let mut w = 1920u32;
        let mut h = 1080u32;
        // SAFETY: Passing valid mutable pointers to stack locals.
        unsafe { renku_capture_screen_size(&mut w, &mut h) };
        (w.max(64), h.max(64))
    }

    struct FrameGuard(CaptureFrame);
    impl Drop for FrameGuard {
        fn drop(&mut self) {
            // SAFETY: Frees C-allocated `rgba` buffer if non-null.
            unsafe { renku_capture_free_frame(&mut self.0) };
        }
    }

    pub fn capture_screen(rect: Option<CaptureRect>, include_cursor: bool) -> Result<CapturedImage, String> {
        let mut guard = FrameGuard(CaptureFrame {
            width: 0,
            height: 0,
            rgba: std::ptr::null_mut(),
            len: 0,
        });
        let (x, y, w, h) = match rect {
            Some(r) => (
                i32::try_from(r.x).map_err(|_| "rect x overflow")?,
                i32::try_from(r.y).map_err(|_| "rect y overflow")?,
                i32::try_from(r.w).map_err(|_| "rect w overflow")?,
                i32::try_from(r.h).map_err(|_| "rect h overflow")?,
            ),
            None => (0, 0, 0, 0),
        };
        // SAFETY: `guard.0` is a valid stack struct; Drop guard guarantees `renku_capture_free_frame`.
        let rc = unsafe {
            renku_capture_screen_rect(x, y, w, h, i32::from(include_cursor), &mut guard.0)
        };
        if rc != 0 || guard.0.rgba.is_null() || guard.0.len == 0 {
            return Err(format!("BScreen::GetBitmap failed (rc={rc})"));
        }
        let expected = (guard.0.width as usize)
            .checked_mul(guard.0.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "dimension overflow".to_string())?;
        if guard.0.len != expected {
            return Err("unexpected capture buffer size".to_string());
        }
        // SAFETY: `guard.0.rgba` is non-null and valid for `guard.0.len` bytes until `guard` drops.
        let rgba = unsafe { std::slice::from_raw_parts(guard.0.rgba, guard.0.len) }.to_vec();
        Ok(CapturedImage {
            width: guard.0.width,
            height: guard.0.height,
            rgba,
        })
    }
}

pub fn screen_size() -> (u32, u32) {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::screen_size()
    }
    #[cfg(not(target_os = "haiku"))]
    {
        (1280, 800)
    }
}

pub fn capture_screen(rect: Option<CaptureRect>, include_cursor: bool) -> Result<CapturedImage, String> {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::capture_screen(rect, include_cursor)
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = include_cursor;
        let (sw, sh) = (960u32, 600u32);
        let mut rgba = vec![0u8; (sw as usize) * (sh as usize) * 4];
        for y in 0..sh {
            for x in 0..sw {
                let idx = ((y as usize) * (sw as usize) + (x as usize)) * 4;
                rgba[idx] = (40 + (x * 60) / sw) as u8;
                rgba[idx + 1] = (75 + (y * 80) / sh) as u8;
                rgba[idx + 2] = 135;
                rgba[idx + 3] = 255;
            }
        }
        let full = CapturedImage { width: sw, height: sh, rgba };
        match rect {
            Some(r) => full.crop(r).ok_or_else(|| "crop failed".into()),
            None => Ok(full),
        }
    }
}
