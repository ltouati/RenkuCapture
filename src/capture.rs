// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use image::{ImageBuffer, Rgba};
use std::io::Cursor;
use std::path::Path;

pub const MIN_SELECTION_PX: u32 = 16;
pub const MAX_VIDEO_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_VIDEO_FRAMES: usize = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    FullScreen,
    Window,
    Selection,
    RecordFullScreen,
    RecordSelection,
}

impl CaptureMode {
    pub fn is_video(self) -> bool {
        matches!(self, CaptureMode::RecordFullScreen | CaptureMode::RecordSelection)
    }

    pub fn label(self) -> &'static str {
        match self {
            CaptureMode::FullScreen => "Entire Screen",
            CaptureMode::Window => "Window",
            CaptureMode::Selection => "Selection",
            CaptureMode::RecordFullScreen => "Record Screen",
            CaptureMode::RecordSelection => "Record Region",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerDelay {
    None,
    ThreeSec,
    FiveSec,
    TenSec,
}

impl TimerDelay {
    pub fn seconds(self) -> u32 {
        match self {
            TimerDelay::None => 0,
            TimerDelay::ThreeSec => 3,
            TimerDelay::FiveSec => 5,
            TimerDelay::TenSec => 10,
        }
    }

    pub fn next(self) -> Self {
        match self {
            TimerDelay::None => TimerDelay::ThreeSec,
            TimerDelay::ThreeSec => TimerDelay::FiveSec,
            TimerDelay::FiveSec => TimerDelay::TenSec,
            TimerDelay::TenSec => TimerDelay::None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TimerDelay::None => "None",
            TimerDelay::ThreeSec => "3s",
            TimerDelay::FiveSec => "5s",
            TimerDelay::TenSec => "10s",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl CaptureRect {
    pub fn clamp_to_screen(self, screen_w: u32, screen_h: u32) -> Self {
        let sw = screen_w.max(MIN_SELECTION_PX);
        let sh = screen_h.max(MIN_SELECTION_PX);
        let x = self.x.min(sw.saturating_sub(MIN_SELECTION_PX));
        let y = self.y.min(sh.saturating_sub(MIN_SELECTION_PX));
        let w = self.w.clamp(MIN_SELECTION_PX, sw - x);
        let h = self.h.clamp(MIN_SELECTION_PX, sh - y);
        Self { x, y, w, h }
    }
}

#[derive(Debug, Clone)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl CapturedImage {
    pub fn crop(&self, rect: CaptureRect) -> Option<Self> {
        if self.width < MIN_SELECTION_PX || self.height < MIN_SELECTION_PX {
            return None;
        }
        let r = rect.clamp_to_screen(self.width, self.height);
        let row_bytes = (r.w as usize).checked_mul(4)?;
        let cap = row_bytes.checked_mul(r.h as usize)?;
        let mut out = Vec::new();
        out.try_reserve_exact(cap).ok()?;
        for row in r.y..r.y.checked_add(r.h)? {
            let start = (row as usize)
                .checked_mul(self.width as usize)?
                .checked_add(r.x as usize)?
                .checked_mul(4)?;
            let end = start.checked_add(row_bytes)?;
            out.extend_from_slice(self.rgba.get(start..end)?);
        }
        Some(Self {
            width: r.w,
            height: r.h,
            rgba: out,
        })
    }

    pub fn save_png_atomic(&self, path: &Path) -> Result<usize, String> {
        let img = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(
            self.width,
            self.height,
            self.rgba.clone(),
        )
        .ok_or_else(|| "invalid framebuffer dimensions".to_string())?;
        let mut cursor = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .map_err(|e| format!("PNG encode failed: {e}"))?;
        let bytes = cursor.into_inner();
        renku_kit::atomic_write_private(path, &bytes).map_err(|e| e.to_string())?;
        Ok(bytes.len())
    }
}

/// Pure-Rust Motion-JPEG AVI writer with bounded memory and atomic finalization.
/// Produces a standard RIFF/AVI file playable in Haiku MediaPlayer, VLC, and FFmpeg.
#[derive(Debug)]
pub struct MjpegAviWriter {
    width: u32,
    height: u32,
    fps: u32,
    frames: Vec<Vec<u8>>,
    total_payload_bytes: usize,
}

impl MjpegAviWriter {
    pub fn new(width: u32, height: u32, fps: u32) -> Self {
        Self {
            width: width.clamp(16, 8192),
            height: height.clamp(16, 8192),
            fps: fps.clamp(1, 60),
            frames: Vec::new(),
            total_payload_bytes: 0,
        }
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn push_rgba_frame(&mut self, img: &CapturedImage) -> Result<(), String> {
        if img.width != self.width || img.height != self.height {
            return Err(format!(
                "frame dimension mismatch: expected {}x{}, got {}x{}",
                self.width, self.height, img.width, img.height
            ));
        }
        if self.frames.len() >= MAX_VIDEO_FRAMES {
            return Err("recording frame budget reached".to_string());
        }
        let rgb = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(
            img.width,
            img.height,
            img.rgba.clone(),
        )
        .ok_or_else(|| "invalid frame dimensions".to_string())?;
        let mut cursor = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgb)
            .to_rgb8()
            .write_to(&mut cursor, image::ImageFormat::Jpeg)
            .map_err(|e| format!("JPEG frame encode failed: {e}"))?;
        let jpeg = cursor.into_inner();
        let new_total = self.total_payload_bytes.saturating_add(jpeg.len());
        if new_total > MAX_VIDEO_BYTES {
            return Err("recording byte budget reached".to_string());
        }
        self.total_payload_bytes = new_total;
        self.frames.push(jpeg);
        Ok(())
    }

    /// Assemble the complete RIFF/AVI container with `hdrl`, `movi`, and `idx1`
    /// and write it atomically with `0600` permissions.
    pub fn finalize_atomic(&self, path: &Path) -> Result<usize, String> {
        if self.frames.is_empty() {
            return Err("cannot finalize empty video recording".to_string());
        }
        let bytes = self.encode_avi();
        renku_kit::atomic_write_private(path, &bytes).map_err(|e| e.to_string())?;
        Ok(bytes.len())
    }

    pub fn encode_avi(&self) -> Vec<u8> {
        let frame_count = self.frames.len() as u32;
        let usec_per_frame = 1_000_000u32 / self.fps;
        let max_frame = self.frames.iter().map(Vec::len).max().unwrap_or(0) as u32;

        // Build movi payload + idx1 entries
        let mut movi = Vec::new();
        movi.extend_from_slice(b"movi");
        let mut idx1 = Vec::new();

        for frame in &self.frames {
            let offset = movi.len() as u32; // offset from 'movi'
            let len = frame.len() as u32;
            movi.extend_from_slice(b"00dc");
            movi.extend_from_slice(&len.to_le_bytes());
            movi.extend_from_slice(frame);
            if frame.len() % 2 == 1 {
                movi.push(0);
            }
            idx1.extend_from_slice(b"00dc");
            idx1.extend_from_slice(&0x10u32.to_le_bytes()); // AVIIF_KEYFRAME
            idx1.extend_from_slice(&offset.to_le_bytes());
            idx1.extend_from_slice(&len.to_le_bytes());
        }

        // Build avih (56 bytes)
        let mut avih = Vec::with_capacity(56);
        avih.extend_from_slice(&usec_per_frame.to_le_bytes());
        avih.extend_from_slice(&(max_frame.saturating_mul(self.fps)).to_le_bytes());
        avih.extend_from_slice(&0u32.to_le_bytes());
        avih.extend_from_slice(&0x10u32.to_le_bytes()); // AVIF_HASINDEX
        avih.extend_from_slice(&frame_count.to_le_bytes());
        avih.extend_from_slice(&0u32.to_le_bytes());
        avih.extend_from_slice(&1u32.to_le_bytes()); // streams
        avih.extend_from_slice(&max_frame.to_le_bytes());
        avih.extend_from_slice(&self.width.to_le_bytes());
        avih.extend_from_slice(&self.height.to_le_bytes());
        avih.extend_from_slice(&[0u8; 16]);

        // Build strh (56 bytes)
        let mut strh = Vec::with_capacity(56);
        strh.extend_from_slice(b"vids");
        strh.extend_from_slice(b"MJPG");
        strh.extend_from_slice(&0u32.to_le_bytes());
        strh.extend_from_slice(&0u32.to_le_bytes());
        strh.extend_from_slice(&0u32.to_le_bytes());
        strh.extend_from_slice(&1u32.to_le_bytes()); // scale
        strh.extend_from_slice(&self.fps.to_le_bytes()); // rate
        strh.extend_from_slice(&0u32.to_le_bytes());
        strh.extend_from_slice(&frame_count.to_le_bytes());
        strh.extend_from_slice(&max_frame.to_le_bytes());
        strh.extend_from_slice(&0u32.to_le_bytes());
        strh.extend_from_slice(&0u32.to_le_bytes());
        strh.extend_from_slice(&0u16.to_le_bytes());
        strh.extend_from_slice(&0u16.to_le_bytes());
        strh.extend_from_slice(&(self.width as u16).to_le_bytes());
        strh.extend_from_slice(&(self.height as u16).to_le_bytes());

        // Build strf BITMAPINFOHEADER (40 bytes)
        let mut strf = Vec::with_capacity(40);
        strf.extend_from_slice(&40u32.to_le_bytes());
        strf.extend_from_slice(&self.width.to_le_bytes());
        strf.extend_from_slice(&self.height.to_le_bytes());
        strf.extend_from_slice(&1u16.to_le_bytes());
        strf.extend_from_slice(&24u16.to_le_bytes());
        strf.extend_from_slice(b"MJPG");
        strf.extend_from_slice(&(self.width.saturating_mul(self.height).saturating_mul(3)).to_le_bytes());
        strf.extend_from_slice(&[0u8; 16]);

        let mut strl = Vec::new();
        strl.extend_from_slice(b"strl");
        push_chunk(&mut strl, b"strh", &strh);
        push_chunk(&mut strl, b"strf", &strf);

        let mut hdrl = Vec::new();
        hdrl.extend_from_slice(b"hdrl");
        push_chunk(&mut hdrl, b"avih", &avih);
        push_chunk(&mut hdrl, b"LIST", &strl);

        let mut body = Vec::new();
        body.extend_from_slice(b"AVI ");
        push_chunk(&mut body, b"LIST", &hdrl);
        push_chunk(&mut body, b"LIST", &movi);
        push_chunk(&mut body, b"idx1", &idx1);

        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }
}

fn push_chunk(dst: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
    dst.extend_from_slice(fourcc);
    dst.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    dst.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        dst.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_clamps_to_screen_bounds() {
        let r = CaptureRect { x: 2000, y: 1200, w: 500, h: 500 }.clamp_to_screen(1024, 768);
        assert!(r.x + r.w <= 1024);
        assert!(r.y + r.h <= 768);
        assert!(r.w >= MIN_SELECTION_PX);
        assert!(r.h >= MIN_SELECTION_PX);
    }

    #[test]
    fn png_and_mjpeg_avi_encode_cleanly() {
        let img = CapturedImage {
            width: 64,
            height: 48,
            rgba: vec![120u8; 64 * 48 * 4],
        };
        let dir = std::env::temp_dir().join(format!("renku_cap_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let png_path = dir.join("shot.png");
        let n = img.save_png_atomic(&png_path).unwrap();
        assert!(n > 32);
        assert!(std::fs::read(&png_path).unwrap().starts_with(b"\x89PNG"));

        let mut writer = MjpegAviWriter::new(64, 48, 15);
        writer.push_rgba_frame(&img).unwrap();
        writer.push_rgba_frame(&img).unwrap();
        assert_eq!(writer.frame_count(), 2);
        let avi_path = dir.join("rec.avi");
        writer.finalize_atomic(&avi_path).unwrap();
        let avi = std::fs::read(&avi_path).unwrap();
        assert!(avi.starts_with(b"RIFF"));
        assert_eq!(&avi[8..12], b"AVI ");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
