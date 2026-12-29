// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Persistent user preferences for Capture (`~/config/settings/RenkuCapture/settings.json`).

#![forbid(unsafe_code)]

use crate::capture::{CaptureRect, TimerDelay};
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const MAX_SETTINGS_BYTES: usize = 16 * 1024;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const fn o_nofollow_nonblock() -> i32 {
    0x20000 | 0x800
}

#[cfg(target_os = "haiku")]
const fn o_nofollow_nonblock() -> i32 {
    0x0008_0000 | 0x0000_0080
}

#[cfg(not(any(all(target_os = "linux", target_arch = "x86_64"), target_os = "haiku")))]
const fn o_nofollow_nonblock() -> i32 {
    0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureSettings {
    pub save_dir: PathBuf,
    pub timer: TimerDelay,
    pub include_cursor: bool,
    pub copy_to_clipboard: bool,
    pub remember_selection: bool,
    pub last_selection: Option<CaptureRect>,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            save_dir: default_save_dir(),
            timer: TimerDelay::None,
            include_cursor: true,
            copy_to_clipboard: true,
            remember_selection: true,
            last_selection: None,
        }
    }
}

pub fn default_save_dir() -> PathBuf {
    renku_kit::user_home_dir("/boot/home").join("Desktop")
}

pub fn default_settings_path() -> PathBuf {
    renku_kit::user_home_dir("/boot/home").join("config/settings/RenkuCapture/settings.json")
}

impl CaptureSettings {
    pub fn load_default() -> Self {
        Self::load_from(&default_settings_path())
    }

    pub fn save_default(&self) -> Result<(), String> {
        self.save_to(&default_settings_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let mut opts = OpenOptions::new();
        opts.read(true).custom_flags(o_nofollow_nonblock());
        let Ok(file) = opts.open(path) else {
            return Self::default();
        };
        if !file.metadata().is_ok_and(|m| m.is_file()) {
            return Self::default();
        }
        let mut raw = Vec::new();
        if file
            .take((MAX_SETTINGS_BYTES + 1) as u64)
            .read_to_end(&mut raw)
            .is_err()
            || raw.len() > MAX_SETTINGS_BYTES
        {
            return Self::default();
        }
        let Ok(text) = std::str::from_utf8(&raw) else {
            return Self::default();
        };
        Self::parse_json(text)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create settings dir: {e}"))?;
        }
        let json = self.to_json();
        renku_kit::atomic_write_private(path, json.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn save_dir_label(&self) -> String {
        self.save_dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| self.save_dir.display().to_string())
    }

    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(256);
        out.push_str("{\n");
        out.push_str(&format!(
            "  \"save_dir\": \"{}\",\n",
            escape_json(&self.save_dir.to_string_lossy())
        ));
        out.push_str(&format!("  \"timer_seconds\": {},\n", self.timer.seconds()));
        out.push_str(&format!("  \"include_cursor\": {},\n", self.include_cursor));
        out.push_str(&format!(
            "  \"copy_to_clipboard\": {},\n",
            self.copy_to_clipboard
        ));
        out.push_str(&format!(
            "  \"remember_selection\": {}",
            self.remember_selection
        ));
        if let Some(r) = self.last_selection {
            out.push_str(",\n");
            out.push_str(&format!(
                "  \"last_selection\": [{}, {}, {}, {}]\n",
                r.x, r.y, r.w, r.h
            ));
        } else {
            out.push('\n');
        }
        out.push_str("}\n");
        out
    }

    pub fn parse_json(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let trimmed = line.trim().trim_end_matches(',');
            let Some((raw_k, raw_v)) = trimmed.split_once(':') else {
                continue;
            };
            let key = raw_k.trim().trim_matches('"');
            let val = raw_v.trim();
            match key {
                "save_dir" => {
                    if let Some(s) = unescape_json_string(val)
                        && !s.is_empty()
                        && Path::new(&s).is_absolute()
                        && !s.contains('\0')
                    {
                        settings.save_dir = PathBuf::from(s);
                    }
                }
                "timer_seconds" => {
                    if let Ok(sec) = val.parse::<u32>() {
                        settings.timer = match sec {
                            3 => TimerDelay::ThreeSec,
                            5 => TimerDelay::FiveSec,
                            10 => TimerDelay::TenSec,
                            _ => TimerDelay::None,
                        };
                    }
                }
                "include_cursor" => {
                    if let Some(b) = parse_bool(val) {
                        settings.include_cursor = b;
                    }
                }
                "copy_to_clipboard" => {
                    if let Some(b) = parse_bool(val) {
                        settings.copy_to_clipboard = b;
                    }
                }
                "remember_selection" => {
                    if let Some(b) = parse_bool(val) {
                        settings.remember_selection = b;
                    }
                }
                "last_selection" => {
                    let inner = val.trim_start_matches('[').trim_end_matches(']');
                    let nums: Vec<u32> = inner
                        .split(',')
                        .filter_map(|p| p.trim().parse::<u32>().ok())
                        .collect();
                    if nums.len() == 4 && nums[2] >= 16 && nums[3] >= 16 {
                        settings.last_selection = Some(CaptureRect {
                            x: nums[0],
                            y: nums[1],
                            w: nums[2],
                            h: nums[3],
                        });
                    }
                }
                _ => {}
            }
        }
        settings
    }
}

fn parse_bool(val: &str) -> Option<bool> {
    match val {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

fn unescape_json_string(raw: &str) -> Option<String> {
    if !raw.starts_with('"') || !raw.ends_with('"') || raw.len() < 2 {
        return None;
    }
    let inner = &raw[1..raw.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_persist_atomically() {
        let dir = std::env::temp_dir().join(format!("renku_cap_cfg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");

        let original = CaptureSettings {
            save_dir: PathBuf::from("/boot/home/Pictures/Captures"),
            timer: TimerDelay::FiveSec,
            include_cursor: false,
            copy_to_clipboard: true,
            remember_selection: true,
            last_selection: Some(CaptureRect {
                x: 100,
                y: 200,
                w: 640,
                h: 480,
            }),
        };
        original.save_to(&path).unwrap();
        let loaded = CaptureSettings::load_from(&path);
        assert_eq!(loaded, original);
        assert_eq!(loaded.save_dir_label(), "Captures");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_rejects_relative_save_dir() {
        let parsed = CaptureSettings::parse_json(
            "{\n  \"save_dir\": \"relative/path\",\n  \"timer_seconds\": 10\n}\n",
        );
        assert_eq!(parsed.save_dir, default_save_dir());
        assert_eq!(parsed.timer, TimerDelay::TenSec);
    }

    #[test]
    fn settings_three_sec_timer_roundtrips_cleanly() {
        let cfg = CaptureSettings {
            timer: TimerDelay::ThreeSec,
            ..CaptureSettings::default()
        };
        let json = cfg.to_json();
        assert!(json.contains("\"timer_seconds\": 3"));
        let parsed = CaptureSettings::parse_json(&json);
        assert_eq!(parsed.timer, TimerDelay::ThreeSec);
    }
}
