// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Native Haiku global shortcut registration (`shortcuts_settings`) for Capture:
//! - `PrintScreen`  -> `/boot/system/apps/Capture`
//! - `Ctrl+Shift+5` -> `/boot/system/apps/Capture`

#![forbid(unsafe_code)]

use crate::platform;
use std::path::Path;

// Verified against RenkuOS/Haiku `src/data/keymaps/US-International.keymap`:
pub const HAIKU_KEY_PRINTSCREEN: u32 = 0x0e;
pub const HAIKU_KEY_5: u32 = 0x16;

pub const HAIKU_MOD_SHIFT: u32 = 0x01;
pub const HAIKU_MOD_COMMAND: u32 = 0x02;
pub const HAIKU_MOD_CONTROL: u32 = 0x04;
pub const HAIKU_MOD_OPTION: u32 = 0x40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutBinding {
    pub display_keys: &'static str,
    pub command: String,
    pub match_substr: &'static str,
    pub key_code: u32,
    pub required_mods: u32,
    pub forbidden_mods: u32,
}

pub fn resolve_capture_binary(system_path: &str, user_path: &str) -> String {
    if Path::new(system_path).exists() {
        return system_path.to_string();
    }
    if Path::new(user_path).exists() {
        return user_path.to_string();
    }
    system_path.to_string()
}

pub fn default_capture_shortcuts(capture_bin: &str) -> [ShortcutBinding; 2] {
    [
        ShortcutBinding {
            display_keys: "PrintScreen",
            command: capture_bin.to_string(),
            match_substr: "Capture",
            key_code: HAIKU_KEY_PRINTSCREEN,
            required_mods: 0,
            forbidden_mods: HAIKU_MOD_SHIFT
                | HAIKU_MOD_COMMAND
                | HAIKU_MOD_CONTROL
                | HAIKU_MOD_OPTION,
        },
        ShortcutBinding {
            display_keys: "Ctrl+Shift+5",
            command: capture_bin.to_string(),
            match_substr: "Capture",
            key_code: HAIKU_KEY_5,
            required_mods: HAIKU_MOD_CONTROL | HAIKU_MOD_SHIFT,
            forbidden_mods: HAIKU_MOD_COMMAND | HAIKU_MOD_OPTION,
        },
    ]
}

/// Registers `PrintScreen` and `Ctrl+Shift+5` idempotently in
/// `~/config/settings/shortcuts_settings`.
pub fn install_capture_shortcuts() -> Result<Vec<String>, String> {
    let home = renku_kit::user_home_dir("/boot/home");
    let settings_dir = home.join("config/settings");
    let _ = std::fs::create_dir_all(&settings_dir);
    let shortcuts_path = settings_dir.join("shortcuts_settings");
    if let Ok(meta) = std::fs::symlink_metadata(&shortcuts_path)
        && meta.file_type().is_symlink()
    {
        return Err(format!(
            "Refusing to modify symlinked shortcuts file {}",
            shortcuts_path.display()
        ));
    }
    let shortcuts_path_str = shortcuts_path.to_string_lossy().into_owned();
    let user_bin = home.join("config/apps/Capture");
    let bin = resolve_capture_binary("/boot/system/apps/Capture", &user_bin.to_string_lossy());
    let bindings = default_capture_shortcuts(&bin);
    let mut messages = Vec::with_capacity(bindings.len());
    for b in bindings {
        if platform::install_global_shortcut(
            &shortcuts_path_str,
            &b.command,
            b.match_substr,
            b.key_code,
            b.required_mods,
            b.forbidden_mods,
        ) {
            messages.push(format!(
                "Installed {} -> {} in {}",
                b.display_keys, b.command, shortcuts_path_str
            ));
        } else if cfg!(not(target_os = "haiku")) {
            messages.push(format!(
                "Dry-run (non-RenkuOS host): would bind {} (key={:#x}, mod={:#x}) -> {}",
                b.display_keys, b.key_code, b.required_mods, b.command
            ));
        } else {
            return Err(format!(
                "Failed to register {} -> {} in {}",
                b.display_keys, b.command, shortcuts_path_str
            ));
        }
    }
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defines_printscreen_and_ctrl_shift_5_bindings() {
        let bindings = default_capture_shortcuts("/boot/system/apps/Capture");
        assert_eq!(bindings[0].display_keys, "PrintScreen");
        assert_eq!(bindings[0].key_code, HAIKU_KEY_PRINTSCREEN);
        assert_eq!(bindings[0].required_mods, 0);
        assert_eq!(bindings[0].required_mods & bindings[0].forbidden_mods, 0);

        assert_eq!(bindings[1].display_keys, "Ctrl+Shift+5");
        assert_eq!(bindings[1].key_code, HAIKU_KEY_5);
        assert_eq!(
            bindings[1].required_mods,
            HAIKU_MOD_CONTROL | HAIKU_MOD_SHIFT
        );
        assert_eq!(bindings[1].required_mods & bindings[1].forbidden_mods, 0);
    }
}
