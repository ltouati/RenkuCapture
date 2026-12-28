// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use image::{ImageBuffer, Rgba};
use std::fs::OpenOptions;
use std::io::{Cursor, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const fn o_nofollow() -> i32 {
    0x20000
}

#[cfg(target_os = "haiku")]
const fn o_nofollow() -> i32 {
    0x0008_0000
}

#[cfg(not(any(all(target_os = "linux", target_arch = "x86_64"), target_os = "haiku")))]
const fn o_nofollow() -> i32 {
    0
}

/// Allocates a collision-free output path `<dir>/<stem>.<ext>` (or `<stem>_N.<ext>`).
pub fn unique_output_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    for n in 1u32..1000 {
        let candidate = dir.join(format!("{stem}_{n}.{ext}"));
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{stem}_{}_{seq}.{ext}", std::process::id()))
}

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
            CaptureMode::RecordSelection => "Record Portion",
        }
    }

    pub fn needs_overlay(self) -> bool {
        matches!(
            self,
            CaptureMode::Window | CaptureMode::Selection | CaptureMode::RecordSelection
        )
    }
}

/// Live desktop window candidate in front-to-back Z-order (physical screen pixels).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowCandidate {
    pub token: i32,
    pub title: String,
    pub rect: CaptureRect,
}

/// Returns the index of the topmost window containing `(x, y)` in front-to-back Z-order.
pub fn hit_test_window(windows: &[WindowCandidate], x: u32, y: u32) -> Option<usize> {
    windows.iter().position(|w| {
        x >= w.rect.x
            && y >= w.rect.y
            && x < w.rect.x.saturating_add(w.rect.w)
            && y < w.rect.y.saturating_add(w.rect.h)
    })
}

/// Interactive drag/resize handle for the selection marquee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarqueeHandle {
    Move,
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
    CreateNew,
}

/// Hit-tests `(px, py)` against a marquee rectangle's 8 resize handles and interior.
pub fn hit_test_marquee_handle(
    rect: CaptureRect,
    px: f32,
    py: f32,
    grab_radius: f32,
) -> MarqueeHandle {
    let l = rect.x as f32;
    let t = rect.y as f32;
    let r = rect.x.saturating_add(rect.w) as f32;
    let b = rect.y.saturating_add(rect.h) as f32;
    let g = grab_radius.max(6.0);

    let near_l = (px - l).abs() <= g && py >= t - g && py <= b + g;
    let near_r = (px - r).abs() <= g && py >= t - g && py <= b + g;
    let near_t = (py - t).abs() <= g && px >= l - g && px <= r + g;
    let near_b = (py - b).abs() <= g && px >= l - g && px <= r + g;

    match (near_l, near_r, near_t, near_b) {
        (true, _, true, _) => MarqueeHandle::TopLeft,
        (_, true, true, _) => MarqueeHandle::TopRight,
        (true, _, _, true) => MarqueeHandle::BottomLeft,
        (_, true, _, true) => MarqueeHandle::BottomRight,
        (_, _, true, _) => MarqueeHandle::Top,
        (_, _, _, true) => MarqueeHandle::Bottom,
        (true, _, _, _) => MarqueeHandle::Left,
        (_, true, _, _) => MarqueeHandle::Right,
        _ if px >= l && px <= r && py >= t && py <= b => MarqueeHandle::Move,
        _ => MarqueeHandle::CreateNew,
    }
}

/// Applies a pointer drag delta to `origin` according to `handle`, clamped cleanly
/// to `[0, screen_w) × [0, screen_h)` with minimum size `MIN_SELECTION_PX`.
#[allow(clippy::too_many_arguments)]
pub fn apply_marquee_drag(
    origin: CaptureRect,
    handle: MarqueeHandle,
    start_x: f32,
    start_y: f32,
    cur_x: f32,
    cur_y: f32,
    screen_w: u32,
    screen_h: u32,
) -> CaptureRect {
    let sw = screen_w.max(MIN_SELECTION_PX) as f32;
    let sh = screen_h.max(MIN_SELECTION_PX) as f32;
    let min_sz = MIN_SELECTION_PX as f32;
    let dx = cur_x - start_x;
    let dy = cur_y - start_y;

    let mut l = origin.x as f32;
    let mut t = origin.y as f32;
    let mut r = origin.x.saturating_add(origin.w) as f32;
    let mut b = origin.y.saturating_add(origin.h) as f32;

    match handle {
        MarqueeHandle::Move => {
            let w = r - l;
            let h = b - t;
            l = (l + dx).clamp(0.0, (sw - w).max(0.0));
            t = (t + dy).clamp(0.0, (sh - h).max(0.0));
            r = l + w;
            b = t + h;
        }
        MarqueeHandle::CreateNew => {
            let x0 = start_x.clamp(0.0, sw);
            let y0 = start_y.clamp(0.0, sh);
            let x1 = cur_x.clamp(0.0, sw);
            let y1 = cur_y.clamp(0.0, sh);
            l = x0.min(x1);
            r = x0.max(x1).max(l + min_sz).min(sw);
            t = y0.min(y1);
            b = y0.max(y1).max(t + min_sz).min(sh);
        }
        MarqueeHandle::TopLeft => {
            l = (l + dx).clamp(0.0, r - min_sz);
            t = (t + dy).clamp(0.0, b - min_sz);
        }
        MarqueeHandle::Top => {
            t = (t + dy).clamp(0.0, b - min_sz);
        }
        MarqueeHandle::TopRight => {
            r = (r + dx).clamp(l + min_sz, sw);
            t = (t + dy).clamp(0.0, b - min_sz);
        }
        MarqueeHandle::Right => {
            r = (r + dx).clamp(l + min_sz, sw);
        }
        MarqueeHandle::BottomRight => {
            r = (r + dx).clamp(l + min_sz, sw);
            b = (b + dy).clamp(t + min_sz, sh);
        }
        MarqueeHandle::Bottom => {
            b = (b + dy).clamp(t + min_sz, sh);
        }
        MarqueeHandle::BottomLeft => {
            l = (l + dx).clamp(0.0, r - min_sz);
            b = (b + dy).clamp(t + min_sz, sh);
        }
        MarqueeHandle::Left => {
            l = (l + dx).clamp(0.0, r - min_sz);
        }
    }

    CaptureRect {
        x: l.round().max(0.0) as u32,
        y: t.round().max(0.0) as u32,
        w: (r - l).round().max(min_sz) as u32,
        h: (b - t).round().max(min_sz) as u32,
    }
    .clamp_to_screen(screen_w, screen_h)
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

/// Unified screen recorder: encodes H.264 MP4 via `ffmpeg` when installed on
/// the system, with automatic pure-Rust `MjpegAviWriter` (`.avi`) fallback.
pub enum VideoRecorder {
    Ffmpeg {
        child: Child,
        stdin: Option<ChildStdin>,
        temp_path: PathBuf,
        final_path: PathBuf,
        width: u32,
        height: u32,
        frames_written: usize,
        finalized: bool,
    },
    MjpegAvi {
        writer: MjpegAviWriter,
        final_path: PathBuf,
    },
}

impl VideoRecorder {
    /// Starts a new video recorder targeting `<dir>/<stem>.mp4` (if `ffmpeg` is
    /// available) or `<dir>/<stem>.avi` (pure-Rust MJPEG fallback).
    pub fn start(dir: &Path, stem: &str, width: u32, height: u32, fps: u32) -> Self {
        let w = width.clamp(16, 8192);
        let h = height.clamp(16, 8192);
        let fps = fps.clamp(1, 60);
        // Ensure even dimensions for yuv420p H.264 compatibility.
        let even_w = (w & !1).max(16);
        let even_h = (h & !1).max(16);

        let mp4_final = unique_output_path(dir, stem, "mp4");
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mp4_tmp = dir.join(format!(".{stem}.{}.{seq}.tmp.mp4", std::process::id()));
        let ffmpeg_bin = find_ffmpeg_binary();

        if let Some(bin) = ffmpeg_bin
            && create_private_empty_file(&mp4_tmp)
        {
            let file_url = format!("file:{}", mp4_tmp.display());
            let mut cmd = Command::new(bin);
            cmd.args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &format!("{even_w}x{even_h}"),
                "-r",
                &fps.to_string(),
                "-i",
                "pipe:0",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
            ])
            .arg(&file_url)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

            if let Ok(mut child) = cmd.spawn()
                && let Some(stdin) = child.stdin.take()
            {
                return Self::Ffmpeg {
                    child,
                    stdin: Some(stdin),
                    temp_path: mp4_tmp,
                    final_path: mp4_final,
                    width: even_w,
                    height: even_h,
                    frames_written: 0,
                    finalized: false,
                };
            }
            let _ = std::fs::remove_file(&mp4_tmp);
        }

        Self::MjpegAvi {
            writer: MjpegAviWriter::new(w, h, fps),
            final_path: unique_output_path(dir, stem, "avi"),
        }
    }

    pub fn is_mp4(&self) -> bool {
        matches!(self, Self::Ffmpeg { .. })
    }

    pub fn output_path(&self) -> &Path {
        match self {
            Self::Ffmpeg { final_path, .. } | Self::MjpegAvi { final_path, .. } => final_path,
        }
    }

    pub fn frame_count(&self) -> usize {
        match self {
            Self::Ffmpeg { frames_written, .. } => *frames_written,
            Self::MjpegAvi { writer, .. } => writer.frame_count(),
        }
    }

    pub fn push_rgba_frame(&mut self, img: &CapturedImage) -> Result<(), String> {
        match self {
            Self::Ffmpeg {
                stdin,
                width,
                height,
                frames_written,
                ..
            } => {
                if *frames_written >= MAX_VIDEO_FRAMES {
                    return Err("recording frame budget reached".to_string());
                }
                let Some(pipe) = stdin.as_mut() else {
                    return Err("encoder pipe closed".to_string());
                };
                if img.width < *width || img.height < *height {
                    return Err("frame smaller than recorder dimensions".to_string());
                }
                if img.width == *width && img.height == *height {
                    pipe.write_all(&img.rgba)
                        .map_err(|e| format!("ffmpeg write failed: {e}"))?;
                } else {
                    // Crop by at most 1px when source had odd dimensions.
                    let cropped = img
                        .crop(CaptureRect {
                            x: 0,
                            y: 0,
                            w: *width,
                            h: *height,
                        })
                        .ok_or_else(|| "frame dimension mismatch".to_string())?;
                    pipe.write_all(&cropped.rgba)
                        .map_err(|e| format!("ffmpeg write failed: {e}"))?;
                }
                *frames_written += 1;
                Ok(())
            }
            Self::MjpegAvi { writer, .. } => writer.push_rgba_frame(img),
        }
    }

    pub fn finalize(mut self) -> Result<PathBuf, String> {
        match &mut self {
            Self::Ffmpeg {
                child,
                stdin,
                temp_path,
                final_path,
                frames_written,
                finalized,
                ..
            } => {
                *finalized = true;
                // Close stdin so ffmpeg flushes and writes the MP4 moov atom.
                drop(stdin.take());
                let status = child
                    .wait()
                    .map_err(|e| format!("ffmpeg wait failed: {e}"))?;
                if *frames_written == 0 || !status.success() {
                    let _ = std::fs::remove_file(&*temp_path);
                    return Err("video encoding failed or empty".to_string());
                }
                std::fs::rename(&*temp_path, &*final_path)
                    .map_err(|e| format!("failed to finalize MP4: {e}"))?;
                Ok(final_path.clone())
            }
            Self::MjpegAvi { writer, final_path } => {
                writer.finalize_atomic(final_path)?;
                Ok(final_path.clone())
            }
        }
    }
}

impl Drop for VideoRecorder {
    fn drop(&mut self) {
        if let Self::Ffmpeg {
            child,
            stdin,
            temp_path,
            finalized,
            ..
        } = self
            && !*finalized
        {
            drop(stdin.take());
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(temp_path);
        }
    }
}

fn create_private_empty_file(path: &Path) -> bool {
    let mut opts = OpenOptions::new();
    opts.write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(o_nofollow());
    opts.open(path).is_ok()
}

fn find_ffmpeg_binary() -> Option<PathBuf> {
    for candidate in [
        "/boot/system/bin/ffmpeg",
        "/boot/home/config/non-packaged/bin/ffmpeg",
        "/usr/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
    ] {
        let p = Path::new(candidate);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    None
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
    fn hit_test_window_respects_front_to_back_z_order() {
        let windows = vec![
            WindowCandidate {
                token: 10,
                title: "Front".into(),
                rect: CaptureRect { x: 100, y: 100, w: 200, h: 150 },
            },
            WindowCandidate {
                token: 20,
                title: "Back".into(),
                rect: CaptureRect { x: 50, y: 50, w: 400, h: 300 },
            },
        ];
        assert_eq!(hit_test_window(&windows, 150, 150), Some(0));
        assert_eq!(hit_test_window(&windows, 60, 60), Some(1));
        assert_eq!(hit_test_window(&windows, 600, 600), None);
    }

    #[test]
    fn marquee_handle_hit_test_and_drag_resize_cleanly() {
        let r = CaptureRect { x: 100, y: 100, w: 200, h: 150 };
        assert_eq!(hit_test_marquee_handle(r, 100.0, 100.0, 10.0), MarqueeHandle::TopLeft);
        assert_eq!(hit_test_marquee_handle(r, 300.0, 250.0, 10.0), MarqueeHandle::BottomRight);
        assert_eq!(hit_test_marquee_handle(r, 200.0, 175.0, 10.0), MarqueeHandle::Move);
        assert_eq!(hit_test_marquee_handle(r, 500.0, 500.0, 10.0), MarqueeHandle::CreateNew);

        let moved = apply_marquee_drag(r, MarqueeHandle::Move, 200.0, 175.0, 250.0, 200.0, 1280, 800);
        assert_eq!(moved, CaptureRect { x: 150, y: 125, w: 200, h: 150 });

        let resized = apply_marquee_drag(r, MarqueeHandle::BottomRight, 300.0, 250.0, 360.0, 310.0, 1280, 800);
        assert_eq!(resized, CaptureRect { x: 100, y: 100, w: 260, h: 210 });
    }

    #[test]
    fn unique_output_path_deduplicates_existing_files() {
        let dir = std::env::temp_dir().join(format!("renku_cap_uniq_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p1 = unique_output_path(&dir, "Screenshot_1", "png");
        assert!(p1.ends_with("Screenshot_1.png"));
        std::fs::write(&p1, b"x").unwrap();
        let p2 = unique_output_path(&dir, "Screenshot_1", "png");
        assert!(p2.ends_with("Screenshot_1_1.png"));
        let _ = std::fs::remove_dir_all(&dir);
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
