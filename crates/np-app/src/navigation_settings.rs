//! Port of the legacy `src/navigation_settings.h/.cpp`.
//!
//! Quick-navigation settings (`NeatPane.navigation.json`) plus the hotkey
//! formatter shared by the settings UI.

use std::path::{Path, PathBuf};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyNameTextW, MapVirtualKeyW, MAPVK_VK_TO_VSC_EX,
};

use crate::data_paths::get_data_file_path;

const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;
const VK_SPACE: u32 = 0x20;
const VK_OEM_3: u32 = 0xC0;

/// Display mode of the "desktop" aggregate tab in quick navigation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum QuickNavigationDesktopViewMode {
    #[default]
    Tile,
    Source,
    Initial,
}

impl QuickNavigationDesktopViewMode {
    #[must_use]
    pub fn to_json(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Initial => "initial",
            Self::Tile => "tile",
        }
    }

    #[must_use]
    pub fn from_json(value: &str) -> Option<Self> {
        match value {
            "tile" => Some(Self::Tile),
            "source" => Some(Self::Source),
            "initial" => Some(Self::Initial),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NavigationSettings {
    pub enabled: bool,
    pub modifiers: u32,
    pub virtual_key: u32,
    pub desktop_view_mode: QuickNavigationDesktopViewMode,
}

impl Default for NavigationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            modifiers: MOD_CONTROL | MOD_ALT,
            virtual_key: VK_SPACE,
            desktop_view_mode: QuickNavigationDesktopViewMode::Tile,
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

/// Mirrors `std::atoi`: optional whitespace and sign, then decimal digits.
fn atoi_prefix(text: &str) -> i32 {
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
        return 0;
    }
    text[start..index].parse().unwrap_or(0)
}

fn read_int_field(text: &str, field: &str) -> Option<i32> {
    let start = find_value_start(text, field)?;
    Some(atoi_prefix(&text[start..]))
}

fn read_string_field(text: &str, field: &str) -> Option<String> {
    let marker = marker(field);
    let marker_position = text.find(&marker)?;
    let colon = text[marker_position..].find(':')? + marker_position;
    let open = text[colon + 1..].find('"')? + colon + 1;
    let close = text[open + 1..].find('"')? + open + 1;
    Some(text[open + 1..close].to_owned())
}

fn key_name(vk: u32) -> String {
    if (u32::from(b'A')..=u32::from(b'Z')).contains(&vk)
        || (u32::from(b'0')..=u32::from(b'9')).contains(&vk)
    {
        return char::from(vk as u8).to_string();
    }
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x70 + 1);
    }
    match vk {
        0x20 => return "Space".to_owned(),
        0x09 => return "Tab".to_owned(),
        0x0D => return "Enter".to_owned(),
        0x1B => return "Esc".to_owned(),
        0x08 => return "Backspace".to_owned(),
        0x2E => return "Delete".to_owned(),
        VK_OEM_3 => return "` / ~".to_owned(),
        _ => {}
    }

    // SAFETY: no pointers; the scan code is a plain value.
    let scan_code = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX) };
    if scan_code != 0 {
        let mut name_parameter = ((scan_code & 0xFF) << 16) as i32;
        if (scan_code & 0xFF00) != 0 {
            name_parameter |= 1 << 24;
        }
        let mut key_name = [0u16; 64];
        // SAFETY: the buffer is 64 UTF-16 units.
        if unsafe { GetKeyNameTextW(name_parameter, &mut key_name) } > 0 {
            let length = key_name
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(key_name.len());
            return String::from_utf16_lossy(&key_name[..length]);
        }
    }
    format!("VK {vk}")
}

/// Returns the navigation settings file path.
#[must_use]
pub fn get_navigation_settings_path() -> PathBuf {
    get_data_file_path("NeatPane.navigation.json")
}

/// Loads navigation settings, keeping defaults for absent fields.
pub fn load_navigation_settings(path: &Path, settings: &mut NavigationSettings) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);

    settings.desktop_view_mode = QuickNavigationDesktopViewMode::Tile;
    if let Some(enabled) = read_bool_field(&text, "enabled") {
        settings.enabled = enabled;
    }
    if let Some(modifiers) = read_int_field(&text, "modifiers") {
        settings.modifiers = modifiers as u32;
    }
    if let Some(virtual_key) = read_int_field(&text, "virtualKey") {
        if virtual_key > 0 {
            settings.virtual_key = virtual_key as u32;
        }
    }
    if let Some(mode) = read_string_field(&text, "desktopViewMode")
        .and_then(|value| QuickNavigationDesktopViewMode::from_json(&value))
    {
        settings.desktop_view_mode = mode;
    }
    true
}

/// Saves navigation settings as the legacy JSON layout.
pub fn save_navigation_settings(path: &Path, settings: &NavigationSettings) -> bool {
    let text = format!(
        "{{\n\
         \x20 \"enabled\": {},\n\
         \x20 \"modifiers\": {},\n\
         \x20 \"virtualKey\": {},\n\
         \x20 \"desktopViewMode\": \"{}\"\n\
         }}\n",
        settings.enabled,
        settings.modifiers,
        settings.virtual_key,
        settings.desktop_view_mode.to_json()
    );
    std::fs::write(path, text).is_ok()
}

/// Formats the hotkey as `Ctrl + Alt + Space`.
#[must_use]
pub fn format_navigation_hotkey(settings: &NavigationSettings) -> String {
    let mut text = String::new();
    let mut append = |part: &str| {
        if !text.is_empty() {
            text.push_str(" + ");
        }
        text.push_str(part);
    };
    if settings.modifiers & MOD_CONTROL != 0 {
        append("Ctrl");
    }
    if settings.modifiers & MOD_ALT != 0 {
        append("Alt");
    }
    if settings.modifiers & MOD_SHIFT != 0 {
        append("Shift");
    }
    if settings.modifiers & MOD_WIN != 0 {
        append("Win");
    }
    if settings.virtual_key != 0 {
        append(&key_name(settings.virtual_key));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{
        format_navigation_hotkey, key_name, load_navigation_settings, save_navigation_settings,
        NavigationSettings, QuickNavigationDesktopViewMode,
    };

    fn temporary_root(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "neatpane-navigation-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test root");
        path
    }

    #[test]
    fn defaults_match_the_legacy_struct() {
        let settings = NavigationSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.modifiers, 0x0003);
        assert_eq!(settings.virtual_key, 0x20);
        assert_eq!(
            settings.desktop_view_mode,
            QuickNavigationDesktopViewMode::Tile
        );
    }

    #[test]
    fn save_and_load_round_trip() {
        let root = temporary_root("round-trip");
        let path = root.join("NeatPane.navigation.json");
        let settings = NavigationSettings {
            enabled: true,
            modifiers: 0x0007,
            virtual_key: 0x70,
            desktop_view_mode: QuickNavigationDesktopViewMode::Source,
        };
        assert!(save_navigation_settings(&path, &settings));

        let mut loaded = NavigationSettings::default();
        assert!(load_navigation_settings(&path, &mut loaded));
        assert_eq!(loaded, settings);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_view_mode_keeps_the_default() {
        let root = temporary_root("mode");
        let path = root.join("NeatPane.navigation.json");
        std::fs::write(&path, r#"{"desktopViewMode": "bogus"}"#).unwrap();
        let mut settings = NavigationSettings::default();
        assert!(load_navigation_settings(&path, &mut settings));
        assert_eq!(
            settings.desktop_view_mode,
            QuickNavigationDesktopViewMode::Tile
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hotkeys_format_like_the_legacy_ui() {
        let settings = NavigationSettings::default();
        assert_eq!(format_navigation_hotkey(&settings), "Ctrl + Alt + Space");

        let settings = NavigationSettings {
            modifiers: 0x0001 | 0x0004 | 0x0008,
            virtual_key: 0x71,
            ..NavigationSettings::default()
        };
        assert_eq!(format_navigation_hotkey(&settings), "Alt + Shift + Win + F2");

        let settings = NavigationSettings {
            modifiers: 0,
            virtual_key: 0,
            ..NavigationSettings::default()
        };
        assert_eq!(format_navigation_hotkey(&settings), "");
    }

    #[test]
    fn key_names_cover_letters_digits_and_specials() {
        assert_eq!(key_name(u32::from(b'D')), "D");
        assert_eq!(key_name(u32::from(b'7')), "7");
        assert_eq!(key_name(0xC0), "` / ~");
    }
}
