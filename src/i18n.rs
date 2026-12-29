// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

pub const APP_SIGNATURE: &str = "application/x-vnd.RenkuOS-Capture";

const EMBEDDED_EN: &str = include_str!("../data/catalogs/en.catkeys");
const EMBEDDED_FR: &str = include_str!("../data/catalogs/fr.catkeys");
const EMBEDDED_DE: &str = include_str!("../data/catalogs/de.catkeys");
const EMBEDDED_ES: &str = include_str!("../data/catalogs/es.catkeys");
const EMBEDDED_JA: &str = include_str!("../data/catalogs/ja.catkeys");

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

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    entries: HashMap<String, String>,
}

impl Catalog {
    pub fn load_for_locale(locale: Option<&str>) -> Self {
        let lang = locale
            .map(normalize_lang)
            .or_else(detect_haiku_locale_settings)
            .or_else(|| std::env::var("LC_ALL").ok().map(|s| normalize_lang(&s)))
            .or_else(|| std::env::var("LANG").ok().map(|s| normalize_lang(&s)))
            .unwrap_or_else(|| "en".to_string());
        let path = PathBuf::from(format!(
            "/boot/system/data/locale/catalogs/{APP_SIGNATURE}/{lang}.catkeys"
        ));
        let mut opts = OpenOptions::new();
        opts.read(true).custom_flags(o_nofollow_nonblock());
        if let Ok(file) = opts.open(&path)
            && file.metadata().is_ok_and(|m| m.is_file())
        {
            let mut raw = Vec::new();
            if file.take(256 * 1024 + 1).read_to_end(&mut raw).is_ok() && raw.len() <= 256 * 1024 {
                return Self::parse(&String::from_utf8_lossy(&raw));
            }
        }
        Self::parse(match lang.as_str() {
            "fr" => EMBEDDED_FR,
            "de" => EMBEDDED_DE,
            "es" => EMBEDDED_ES,
            "ja" => EMBEDDED_JA,
            _ => EMBEDDED_EN,
        })
    }

    pub fn parse(content: &str) -> Self {
        let mut entries = HashMap::new();
        for line in content.lines().skip(1) {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() == 4 {
                entries.insert(parts[0].to_string(), parts[3].to_string());
            }
        }
        Self { entries }
    }

    pub fn tr<'a>(&'a self, key: &'a str) -> &'a str {
        self.entries.get(key).map(String::as_str).unwrap_or(key)
    }
}

fn normalize_lang(raw: &str) -> String {
    let base = raw.split(['.', '@', '_']).next().unwrap_or("en");
    match base.to_ascii_lowercase().as_str() {
        "fr" | "de" | "es" | "ja" | "en" => base.to_ascii_lowercase(),
        _ => "en".to_string(),
    }
}

fn detect_haiku_locale_settings() -> Option<String> {
    let path = PathBuf::from("/boot/home/config/settings/Locale settings");
    let mut opts = OpenOptions::new();
    opts.read(true).custom_flags(o_nofollow_nonblock());
    let file = opts.open(&path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut raw = Vec::new();
    file.take(16 * 1024 + 1).read_to_end(&mut raw).ok()?;
    if raw.len() > 16 * 1024 {
        return None;
    }
    parse_haiku_locale_settings(&raw)
}

/// Parses Haiku's flattened `BMessage` (`HMF1`) locale settings file for the
/// `"language"` string entry (e.g. `fr_FR`, `en_US`).
pub fn parse_haiku_locale_settings(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 16 || &bytes[0..4] != b"HMF1" {
        return None;
    }
    let needle = b"language\0";
    let pos = bytes.windows(needle.len()).position(|w| w == needle)?;
    let tail = &bytes[pos + needle.len()..];
    for start in 0..tail.len().min(32) {
        let slice = &tail[start..];
        let end = slice
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(slice.len().min(32));
        if (2..=16).contains(&end)
            && slice[..end]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
            && slice[0].is_ascii_lowercase()
            && slice[1].is_ascii_lowercase()
        {
            let tag = std::str::from_utf8(&slice[..end]).ok()?;
            return Some(normalize_lang(tag));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_haiku_hmf1_locale_and_loads_embedded_catalogs() {
        let mut hmf = b"HMF1\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec();
        hmf.extend_from_slice(b"language\0\x00\x00fr_FR\0");
        assert_eq!(parse_haiku_locale_settings(&hmf).as_deref(), Some("fr"));
        assert_eq!(parse_haiku_locale_settings(b"BAD!language\0fr_FR\0"), None);

        let fr = Catalog::load_for_locale(Some("fr_FR.UTF-8"));
        assert_eq!(fr.tr("Capture"), "Capturer");
        assert_eq!(fr.tr("Entire Screen"), "Écran entier");
        assert_eq!(fr.tr("Show Mouse Pointer"), "Afficher le pointeur");
    }
}
