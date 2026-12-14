//! Port of the legacy `src/general_settings.h/.cpp`.
//!
//! General settings (`NeatPane.general.json`) read through the legacy
//! field-search parser rather than a full JSON decoder.

use std::path::{Path, PathBuf};

use crate::data_paths::get_data_file_path;

// Win32 hotkey values, spelled out so this module needs no extra features.
const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;
const MOD_MASK: u32 = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN;
const VK_OEM_3: u32 = 0xC0;
const LANGUAGE_CAPACITY: usize = 85;

#[derive(Clone, Debug)]
pub struct GeneralSettings {
    pub software_desktop_enabled: bool,
    pub double_click_hide_desktop: bool,
    pub desktop_passthrough_hotkey_enabled: bool,
    pub desktop_passthrough_hotkey_modifiers: u32,
    pub desktop_passthrough_hotkey_virtual_key: u32,
    pub quick_nav_theme: i32,
    pub dock_enabled: bool,
    pub language: String,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            software_desktop_enabled: true,
            double_click_hide_desktop: false,
            desktop_passthrough_hotkey_enabled: false,
            desktop_passthrough_hotkey_modifiers: MOD_CONTROL | MOD_ALT,
            desktop_passthrough_hotkey_virtual_key: VK_OEM_3,
            quick_nav_theme: 1,
            dock_enabled: false,
            language: "system".to_owned(),
        }
    }
}

fn marker(field: &str) -> String {
    format!("\"{field}\"")
}

fn find_value_start(text: &str, field: &str) -> Option<usize> {
    let marker = marker(field);
    let marker_position = text.find(&marker)?;
    let colon = text[marker_position..].find(':')? + marker_position;
    text[colon + 1..]
        .find(|ch: char| !matches!(ch, ' ' | '\t' | '\r' | '\n'))
        .map(|offset| colon + 1 + offset)
}

fn read_bool_field(text: &str, field: &str) -> Option<bool> {
    let start = find_value_start(text, field)?;
    let rest = &text[start..];
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

/// Mirrors `std::stoi`: optional whitespace and sign, then decimal digits.
fn stoi_prefix(text: &str) -> Option<i32> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() && (bytes[index] as char).is_ascii_whitespace() {
        index += 1;
    }
    let start = index;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        index += 1;
    }
    let digits_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == digits_start {
        return None;
    }
    text[start..index].parse().ok()
}

fn read_int_field(text: &str, field: &str) -> Option<i32> {
    let start = find_value_start(text, field)?;
    stoi_prefix(&text[start..])
}

fn read_string_field(text: &str, field: &str, capacity: usize) -> Option<String> {
    let marker = marker(field);
    let marker_position = text.find(&marker)?;
    let colon = text[marker_position..].find(':')? + marker_position;
    let open = text[colon + 1..].find('"')? + colon + 1;
    let close = text[open + 1..].find('"')? + open + 1;
    let mut value = &text[open + 1..close];
    if value.len() > capacity.saturating_sub(1) {
        let mut end = capacity.saturating_sub(1);
        while end > 0 && !value.is_char_boundary(end) {
            end -= 1;
        }
        value = &value[..end];
    }
    Some(value.to_owned())
}

/// Returns the general settings file path.
#[must_use]
pub fn get_general_settings_path() -> PathBuf {
    get_data_file_path("NeatPane.general.json")
}

/// Loads general settings, leaving fields absent from the file unchanged.
pub fn load_general_settings(path: &Path, settings: &mut GeneralSettings) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);

    if let Some(value) = read_bool_field(&text, "softwareDesktopEnabled") {
        settings.software_desktop_enabled = value;
    }
    if let Some(value) = read_bool_field(&text, "doubleClickHideDesktop") {
        settings.double_click_hide_desktop = value;
    }
    if let Some(value) = read_bool_field(&text, "desktopPassthroughHotkeyEnabled") {
        settings.desktop_passthrough_hotkey_enabled = value;
    }
    if let Some(value) = read_int_field(&text, "desktopPassthroughHotkeyModifiers") {
        settings.desktop_passthrough_hotkey_modifiers = (value as u32) & MOD_MASK;
    }
    if let Some(value) = read_int_field(&text, "desktopPassthroughHotkeyVirtualKey") {
        if value > 0 && value <= 0xFF {
            settings.desktop_passthrough_hotkey_virtual_key = value as u32;
        }
    }
    if let Some(mut theme) = read_int_field(&text, "quickNavTheme") {
        if theme >= 4 {
            theme -= 2;
        }
        settings.quick_nav_theme = theme.clamp(0, 3);
    }
    if let Some(language) = read_string_field(&text, "language", LANGUAGE_CAPACITY) {
        settings.language = language;
    }
    true
}

/// Saves general settings as the legacy JSON layout.
pub fn save_general_settings(path: &Path, settings: &GeneralSettings) -> bool {
    let text = format!(
        "{{\n\
         \x20 \"softwareDesktopEnabled\": {},\n\
         \x20 \"doubleClickHideDesktop\": {},\n\
         \x20 \"desktopPassthroughHotkeyEnabled\": {},\n\
         \x20 \"desktopPassthroughHotkeyModifiers\": {},\n\
         \x20 \"desktopPassthroughHotkeyVirtualKey\": {},\n\
         \x20 \"quickNavTheme\": {},\n\
         \x20 \"language\": \"{}\"\n\
         }}\n",
        settings.software_desktop_enabled,
        settings.double_click_hide_desktop,
        settings.desktop_passthrough_hotkey_enabled,
        settings.desktop_passthrough_hotkey_modifiers,
        settings.desktop_passthrough_hotkey_virtual_key,
        settings.quick_nav_theme,
        settings.language
    );
    std::fs::write(path, text).is_ok()
}

#[cfg(test)]
mod tests {
    use super::{
        get_general_settings_path, load_general_settings, save_general_settings, GeneralSettings,
    };

    fn temporary_root(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "neatpane-general-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test root");
        path
    }

    #[test]
    fn defaults_match_the_legacy_struct() {
        let settings = GeneralSettings::default();
        assert!(settings.software_desktop_enabled);
        assert!(!settings.double_click_hide_desktop);
        assert_eq!(settings.desktop_passthrough_hotkey_modifiers, 0x0003);
        assert_eq!(settings.desktop_passthrough_hotkey_virtual_key, 0xC0);
        assert_eq!(settings.quick_nav_theme, 1);
        assert_eq!(settings.language, "system");
    }

    #[test]
    fn save_and_load_round_trip() {
        let root = temporary_root("round-trip");
        let path = root.join("NeatPane.general.json");
        let settings = GeneralSettings {
            double_click_hide_desktop: true,
            desktop_passthrough_hotkey_enabled: true,
            desktop_passthrough_hotkey_modifiers: 0x0007,
            desktop_passthrough_hotkey_virtual_key: 0x41,
            quick_nav_theme: 3,
            language: "zh-CN".to_owned(),
            ..GeneralSettings::default()
        };
        assert!(save_general_settings(&path, &settings));

        let mut loaded = GeneralSettings::default();
        assert!(load_general_settings(&path, &mut loaded));
        assert!(loaded.double_click_hide_desktop);
        assert!(loaded.desktop_passthrough_hotkey_enabled);
        assert_eq!(loaded.desktop_passthrough_hotkey_modifiers, 0x0007);
        assert_eq!(loaded.desktop_passthrough_hotkey_virtual_key, 0x41);
        assert_eq!(loaded.quick_nav_theme, 3);
        assert_eq!(loaded.language, "zh-CN");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_theme_values_are_normalized() {
        let root = temporary_root("theme");
        let path = root.join("NeatPane.general.json");
        std::fs::write(&path, r#"{"quickNavTheme": 5, "language": "en-US"}"#).unwrap();
        let mut settings = GeneralSettings::default();
        assert!(load_general_settings(&path, &mut settings));
        // >= 4 subtracts 2, then clamps to 0..3.
        assert_eq!(settings.quick_nav_theme, 3);
        assert_eq!(settings.language, "en-US");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hotkey_modifiers_keep_only_known_bits() {
        let root = temporary_root("modifiers");
        let path = root.join("NeatPane.general.json");
        std::fs::write(
            &path,
            r#"{"desktopPassthroughHotkeyModifiers": 65535}"#,
        )
        .unwrap();
        let mut settings = GeneralSettings::default();
        assert!(load_general_settings(&path, &mut settings));
        assert_eq!(settings.desktop_passthrough_hotkey_modifiers, 0x000F);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_file_keeps_settings_untouched() {
        let root = temporary_root("missing");
        let mut settings = GeneralSettings {
            language: "ja-JP".to_owned(),
            ..GeneralSettings::default()
        };
        assert!(!load_general_settings(
            &root.join("NeatPane.general.json"),
            &mut settings
        ));
        assert_eq!(settings.language, "ja-JP");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn path_uses_the_general_file_name() {
        assert_eq!(
            get_general_settings_path().file_name().and_then(|name| name.to_str()),
            Some("NeatPane.general.json")
        );
    }
}
