// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

use crate::capture::{CaptureRect, CapturedImage, WindowCandidate};
use crate::hud_layout::DesktopMetrics;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(target_os = "haiku")]
mod haiku_ffi {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::os::raw::c_char;

    const MAX_WINDOW_CANDIDATES: usize = 64;

    #[repr(C)]
    struct CaptureFrame {
        width: u32,
        height: u32,
        rgba: *mut u8,
        len: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CaptureWindowRaw {
        token: i32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        title: [c_char; 128],
    }

    impl Default for CaptureWindowRaw {
        fn default() -> Self {
            Self {
                token: 0,
                x: 0,
                y: 0,
                w: 0,
                h: 0,
                title: [0; 128],
            }
        }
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
        fn renku_capture_list_windows(out: *mut CaptureWindowRaw, max_count: usize) -> i32;
        fn renku_capture_set_app_windows_hidden(hidden: i32) -> i32;
        fn renku_capture_install_shortcut(
            settings_path: *const c_char,
            command: *const c_char,
            match_substr: *const c_char,
            key_code: u32,
            required_mods: u32,
            forbidden_mods: u32,
        ) -> i32;
        fn renku_capture_install_stop_filter() -> i32;
        fn renku_capture_poll_stop_request() -> i32;
        fn renku_capture_send_stop_ipc() -> i32;
        fn renku_capture_show_tray_indicator() -> i32;
        fn renku_capture_hide_tray_indicator() -> i32;
        fn renku_capture_has_tray_indicator() -> i32;
    }

    pub fn screen_size() -> (u32, u32) {
        let mut w = 1920u32;
        let mut h = 1080u32;
        // SAFETY: Passing valid mutable pointers to stack locals.
        unsafe { renku_capture_screen_size(&mut w, &mut h) };
        (w.max(64), h.max(64))
    }

    pub fn list_windows() -> Vec<WindowCandidate> {
        let mut buf = [CaptureWindowRaw::default(); MAX_WINDOW_CANDIDATES];
        // SAFETY: `buf` is a valid stack array of `MAX_WINDOW_CANDIDATES` elements.
        let count = unsafe { renku_capture_list_windows(buf.as_mut_ptr(), buf.len()) };
        if count <= 0 {
            return Vec::new();
        }
        let n = (count as usize).min(buf.len());
        let mut out = Vec::with_capacity(n);
        for item in &buf[..n] {
            // SAFETY: `item.title` is NUL-terminated by `strlcpy` in C++.
            let title = unsafe { CStr::from_ptr(item.title.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            out.push(WindowCandidate {
                token: item.token,
                title,
                rect: CaptureRect {
                    x: item.x,
                    y: item.y,
                    w: item.w,
                    h: item.h,
                },
            });
        }
        out
    }

    pub fn set_app_windows_hidden(hidden: bool) {
        // SAFETY: Synchronous C++ bridge call locking each BWindow with a bounded timeout.
        let _ = unsafe { renku_capture_set_app_windows_hidden(i32::from(hidden)) };
    }

    pub fn install_stop_recording_filter() -> bool {
        // SAFETY: Installs a BMessageFilter on `be_app` under lock with a bounded timeout.
        unsafe { renku_capture_install_stop_filter() == 0 }
    }

    pub fn poll_stop_recording_ipc() -> bool {
        // SAFETY: Lock-free atomic exchange on `gStopRecordingRequested`.
        unsafe { renku_capture_poll_stop_request() != 0 }
    }

    pub fn send_stop_recording_ipc() -> bool {
        // SAFETY: Sends a `BMessage('RCst')` via `BMessenger` to running Capture app.
        unsafe { renku_capture_send_stop_ipc() == 0 }
    }

    pub fn show_recording_tray_indicator() -> bool {
        // SAFETY: Registers CaptureTray Deskbar replicant via `BDeskbar::AddItem`.
        unsafe { renku_capture_show_tray_indicator() == 0 }
    }

    pub fn hide_recording_tray_indicator() {
        // SAFETY: Removes CaptureTray Deskbar replicant via `BDeskbar::RemoveItem`.
        let _ = unsafe { renku_capture_hide_tray_indicator() };
    }

    pub fn has_recording_tray_indicator() -> bool {
        // SAFETY: Queries `BDeskbar::HasItem("RenkuCaptureTray")`.
        unsafe { renku_capture_has_tray_indicator() != 0 }
    }

    pub fn install_global_shortcut(
        settings_path: &str,
        command: &str,
        match_substr: &str,
        key_code: u32,
        required_mods: u32,
        forbidden_mods: u32,
    ) -> bool {
        let (Ok(c_path), Ok(c_cmd), Ok(c_match)) = (
            CString::new(settings_path),
            CString::new(command),
            CString::new(match_substr),
        ) else {
            return false;
        };
        // SAFETY: All three CStrings remain alive for the duration of the synchronous FFI call.
        unsafe {
            renku_capture_install_shortcut(
                c_path.as_ptr(),
                c_cmd.as_ptr(),
                c_match.as_ptr(),
                key_code,
                required_mods,
                forbidden_mods,
            ) == 0
        }
    }

    struct FrameGuard(CaptureFrame);
    impl Drop for FrameGuard {
        fn drop(&mut self) {
            // SAFETY: Frees C-allocated `rgba` buffer if non-null.
            unsafe { renku_capture_free_frame(&mut self.0) };
        }
    }

    pub fn capture_screen(
        rect: Option<CaptureRect>,
        include_cursor: bool,
    ) -> Result<CapturedImage, String> {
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

pub fn display_scale_factor() -> f32 {
    std::env::var("RENKU_SCALE_FACTOR")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|s| s.is_finite() && (1.0..=4.0).contains(s))
        .unwrap_or(1.0)
}

pub fn query_desktop_metrics() -> DesktopMetrics {
    let scale = display_scale_factor();
    if let Some(raw) = renku_window::query_desktop_layout() {
        DesktopMetrics::from_raw(raw, scale)
    } else {
        let (pw, ph) = screen_size();
        DesktopMetrics {
            screen_width: (pw as f32 / scale).max(640.0),
            screen_height: (ph as f32 / scale).max(480.0),
            scale_factor: scale,
            ..DesktopMetrics::default()
        }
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

pub fn list_windows() -> Vec<WindowCandidate> {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::list_windows()
    }
    #[cfg(not(target_os = "haiku"))]
    {
        vec![
            WindowCandidate {
                token: 1,
                title: "Terminal".into(),
                rect: CaptureRect {
                    x: 140,
                    y: 100,
                    w: 560,
                    h: 360,
                },
            },
            WindowCandidate {
                token: 2,
                title: "Preview".into(),
                rect: CaptureRect {
                    x: 420,
                    y: 220,
                    w: 640,
                    h: 440,
                },
            },
        ]
    }
}

#[cfg(not(target_os = "haiku"))]
static HOST_STOP_IPC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn install_stop_recording_filter() -> bool {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::install_stop_recording_filter()
    }
    #[cfg(not(target_os = "haiku"))]
    {
        HOST_STOP_IPC.store(false, std::sync::atomic::Ordering::Release);
        true
    }
}

pub fn poll_stop_recording_ipc() -> bool {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::poll_stop_recording_ipc()
    }
    #[cfg(not(target_os = "haiku"))]
    {
        HOST_STOP_IPC.swap(false, std::sync::atomic::Ordering::AcqRel)
    }
}

pub fn trigger_stop_recording_ipc() {
    #[cfg(target_os = "haiku")]
    {
        let _ = haiku_ffi::send_stop_recording_ipc();
    }
    #[cfg(not(target_os = "haiku"))]
    {
        HOST_STOP_IPC.store(true, std::sync::atomic::Ordering::Release);
    }
}

pub fn send_stop_recording_ipc() -> bool {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::send_stop_recording_ipc()
    }
    #[cfg(not(target_os = "haiku"))]
    {
        HOST_STOP_IPC.store(true, std::sync::atomic::Ordering::Release);
        true
    }
}

pub fn show_recording_tray_indicator() -> bool {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::show_recording_tray_indicator()
    }
    #[cfg(not(target_os = "haiku"))]
    {
        false
    }
}

pub fn hide_recording_tray_indicator() {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::hide_recording_tray_indicator();
    }
}

pub fn has_recording_tray_indicator() -> bool {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::has_recording_tray_indicator()
    }
    #[cfg(not(target_os = "haiku"))]
    {
        false
    }
}

pub fn set_app_windows_hidden(hidden: bool) {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::set_app_windows_hidden(hidden);
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = hidden;
    }
}

pub fn install_global_shortcut(
    settings_path: &str,
    command: &str,
    match_substr: &str,
    key_code: u32,
    required_mods: u32,
    forbidden_mods: u32,
) -> bool {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::install_global_shortcut(
            settings_path,
            command,
            match_substr,
            key_code,
            required_mods,
            forbidden_mods,
        )
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (
            settings_path,
            command,
            match_substr,
            key_code,
            required_mods,
            forbidden_mods,
        );
        false
    }
}

pub fn capture_screen(
    rect: Option<CaptureRect>,
    include_cursor: bool,
) -> Result<CapturedImage, String> {
    #[cfg(target_os = "haiku")]
    {
        haiku_ffi::capture_screen(rect, include_cursor)
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = include_cursor;
        let (sw, sh) = (1280u32, 800u32);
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
        let full = CapturedImage {
            width: sw,
            height: sh,
            rgba,
        };
        match rect {
            Some(r) => full.crop(r).ok_or_else(|| "crop failed".into()),
            None => Ok(full),
        }
    }
}

/// Opens the native Haiku folder picker (`filepanel -l -k d`) with the
/// localized window `title` and returns the selected directory path
/// (blocking; call off the UI thread).
pub fn pick_save_folder(initial_dir: &Path, title: &str) -> Option<PathBuf> {
    let dir_arg = if initial_dir.is_dir() {
        initial_dir.to_path_buf()
    } else {
        renku_kit::user_home_dir("/boot/home")
    };
    let title_arg = if title.trim().is_empty() {
        "Choose Save Folder"
    } else {
        title
    };
    let output = Command::new("/boot/system/bin/filepanel")
        .args(["-l", "-1", "-k", "d", "-t", title_arg, "-d"])
        .arg(&dir_arg)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let chosen = String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()?
        .trim()
        .to_string();
    if chosen.is_empty() {
        return None;
    }
    let path = PathBuf::from(chosen);
    if path.is_absolute() && path.is_dir() {
        Some(path)
    } else {
        None
    }
}

/// Opens a captured image in `/boot/system/apps/Preview` (or `/boot/system/bin/open`
/// for videos or if Preview is absent).
pub fn open_captured_file(path: &Path) {
    let is_image = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
    if is_image && Path::new("/boot/system/apps/Preview").is_file() {
        let _ = Command::new("/boot/system/apps/Preview")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        return;
    }
    let _ = Command::new("/boot/system/bin/open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Moves `path` into Haiku's Desktop Trash (`~/Desktop/Trash`) without following
/// symlinks or overwriting existing Trash entries, falling back to `remove_file`
/// only when Trash is unavailable or on a different volume.
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(path).is_err() {
        return Ok(());
    }
    let trash_dir = renku_kit::user_home_dir("/boot/home").join("Desktop/Trash");
    let trash_is_real_dir = std::fs::symlink_metadata(&trash_dir)
        .is_ok_and(|m| m.file_type().is_dir());
    if trash_is_real_dir
        && let Some(name) = path.file_name()
    {
        let base_name = name.to_string_lossy();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        for attempt in 0u32..1000 {
            let candidate = if attempt == 0 {
                trash_dir.join(name)
            } else {
                trash_dir.join(format!("{stamp}_{attempt}_{base_name}"))
            };
            if std::fs::symlink_metadata(&candidate).is_err()
                && std::fs::hard_link(path, &candidate).is_ok()
            {
                let _ = std::fs::remove_file(path);
                return Ok(());
            }
        }
    }
    std::fs::remove_file(path).map_err(|e| format!("failed to remove file: {e}"))
}
