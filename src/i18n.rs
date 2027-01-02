// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::path::PathBuf;

pub const APP_SIGNATURE: &str = "application/x-vnd.RenkuOS-Capture";

const EMBEDDED_EN: &str = include_str!("../data/catalogs/en.catkeys");
const EMBEDDED_FR: &str = include_str!("../data/catalogs/fr.catkeys");
const EMBEDDED_DE: &str = include_str!("../data/catalogs/de.catkeys");
const EMBEDDED_ES: &str = include_str!("../data/catalogs/es.catkeys");
const EMBEDDED_JA: &str = include_str!("../data/catalogs/ja.catkeys");

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    entries: HashMap<String, String>,
}

impl Catalog {
    pub fn load_for_locale(locale: Option<&str>) -> Self {
        let detected = renku_kit::detect_system_locale(locale);
        let lang = match detected.as_str() {
            "fr" | "de" | "es" | "ja" | "en" => detected,
            _ => "en".to_string(),
        };
        let path = PathBuf::from(format!(
            "/boot/system/data/locale/catalogs/{APP_SIGNATURE}/{lang}.catkeys"
        ));
        if let Ok(raw) = renku_kit::read_bounded_bytes_nofollow(&path, 256 * 1024) {
            return Self::parse(&String::from_utf8_lossy(&raw));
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

/// Parses Haiku's flattened `BMessage` (`HMF1`) locale settings file for the
/// `"language"` string entry (e.g. `fr_FR`, `fr-FR`, `en_US`).
pub fn parse_haiku_locale_settings(bytes: &[u8]) -> Option<String> {
    renku_kit::parse_haiku_locale_settings(bytes)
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

        // BCP-47 hyphenated locale tags must resolve cleanly.
        let fr_bcp47 = Catalog::load_for_locale(Some("fr-FR"));
        assert_eq!(fr_bcp47.tr("Capture"), "Capturer");
        let de_bcp47 = Catalog::load_for_locale(Some("de-DE"));
        assert_eq!(de_bcp47.tr("Capture"), "Aufnehmen");
        let ja_bcp47 = Catalog::load_for_locale(Some("ja-JP"));
        assert_eq!(ja_bcp47.tr("Capture"), "キャプチャ");

        let mut hmf_bcp47 = b"HMF1\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec();
        hmf_bcp47.extend_from_slice(b"language\0\x00\x00fr-FR\0");
        assert_eq!(
            parse_haiku_locale_settings(&hmf_bcp47).as_deref(),
            Some("fr")
        );
    }
}
