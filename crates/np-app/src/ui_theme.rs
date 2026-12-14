//! Port of the legacy `src/ui_theme.h/.cpp`.
//!
//! The legacy settings window applied these tokens straight to `ImGuiStyle`.
//! The rewrite keeps the token set and its persistence; the new settings UI
//! consumes the same semantic colors.

use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::data_paths::get_data_file_path;

/// One semantic color (the legacy `ImVec4`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ThemeColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl ThemeColor {
    #[must_use]
    pub const fn hex(rgb: u32, alpha: f32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
            g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
            b: (rgb & 0xFF) as f32 / 255.0,
            a: alpha,
        }
    }
}

/// Semantic color set. Every control takes its colors from here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeColors {
    pub bg: ThemeColor,
    pub card: ThemeColor,
    pub card_hover: ThemeColor,
    pub text_primary: ThemeColor,
    pub text_secondary: ThemeColor,
    pub border: ThemeColor,
    pub accent: ThemeColor,
    pub accent_hover: ThemeColor,
    pub menu_selected_bg: ThemeColor,
    pub menu_selected_text: ThemeColor,
    pub input_bg: ThemeColor,
    pub input_bg_hover: ThemeColor,
    pub separator: ThemeColor,
    pub scrollbar_bg: ThemeColor,
    pub scrollbar_grab: ThemeColor,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

/// Light theme (Bilibili light blue).
#[must_use]
pub const fn light_theme() -> ThemeColors {
    ThemeColors {
        bg: ThemeColor::hex(0xF1F2F3, 1.0),
        card: ThemeColor::hex(0xFFFFFF, 1.0),
        card_hover: ThemeColor::hex(0xE9EAEC, 1.0),
        text_primary: ThemeColor::hex(0x18191C, 1.0),
        text_secondary: ThemeColor::hex(0x61666D, 1.0),
        border: ThemeColor::hex(0xE3E5E7, 1.0),
        accent: ThemeColor::hex(0x00A1D6, 1.0),
        accent_hover: ThemeColor::hex(0x008AC0, 1.0),
        menu_selected_bg: ThemeColor::hex(0xE6F7FF, 1.0),
        menu_selected_text: ThemeColor::hex(0x00A1D6, 1.0),
        input_bg: ThemeColor::hex(0xF1F2F3, 1.0),
        input_bg_hover: ThemeColor::hex(0xE3E5E7, 1.0),
        separator: ThemeColor::hex(0xE3E5E7, 1.0),
        scrollbar_bg: ThemeColor::hex(0xF1F2F3, 1.0),
        scrollbar_grab: ThemeColor::hex(0xC9CDD1, 1.0),
    }
}

/// Dark theme (Bilibili dark mode).
#[must_use]
pub const fn dark_theme() -> ThemeColors {
    ThemeColors {
        bg: ThemeColor::hex(0x1F2023, 1.0),
        card: ThemeColor::hex(0x27282B, 1.0),
        card_hover: ThemeColor::hex(0x2F3034, 1.0),
        text_primary: ThemeColor::hex(0xE5E6EB, 1.0),
        text_secondary: ThemeColor::hex(0x9499A0, 1.0),
        border: ThemeColor::hex(0x3A3C40, 1.0),
        accent: ThemeColor::hex(0x00A1D6, 1.0),
        accent_hover: ThemeColor::hex(0x33B5E0, 1.0),
        menu_selected_bg: ThemeColor::hex(0x293846, 1.0),
        menu_selected_text: ThemeColor::hex(0x33B5E0, 1.0),
        input_bg: ThemeColor::hex(0x27282B, 1.0),
        input_bg_hover: ThemeColor::hex(0x3A3C40, 1.0),
        separator: ThemeColor::hex(0x3A3C40, 1.0),
        scrollbar_bg: ThemeColor::hex(0x27282B, 1.0),
        scrollbar_grab: ThemeColor::hex(0x4A4D52, 1.0),
    }
}

static CURRENT_THEME: AtomicU8 = AtomicU8::new(0);

/// Activates a theme and caches it for control queries.
pub fn apply_theme(mode: ThemeMode) {
    CURRENT_THEME.store(
        match mode {
            ThemeMode::Light => 0,
            ThemeMode::Dark => 1,
        },
        Ordering::Relaxed,
    );
}

/// Reads the persisted theme (defaults to light).
#[must_use]
pub fn load_theme_mode() -> ThemeMode {
    let path = get_data_file_path("NeatPane.theme.json");
    read_theme_mode(&path)
}

fn read_theme_mode(path: &Path) -> ThemeMode {
    let Ok(bytes) = std::fs::read(path) else {
        return ThemeMode::Light;
    };
    let content = String::from_utf8_lossy(&bytes);
    if content.contains("\"mode\"") {
        if content.contains("\"dark\"") {
            return ThemeMode::Dark;
        }
        if content.contains("\"light\"") {
            return ThemeMode::Light;
        }
    }
    ThemeMode::Light
}

/// Persists the theme choice.
pub fn save_theme_mode(mode: ThemeMode) {
    let path = get_data_file_path("NeatPane.theme.json");
    write_theme_mode(&path, mode);
}

fn write_theme_mode(path: &Path, mode: ThemeMode) {
    let value = match mode {
        ThemeMode::Light => "light",
        ThemeMode::Dark => "dark",
    };
    let _ = std::fs::write(path, format!("{{\"mode\":\"{value}\"}}"));
}

/// Returns the active theme cached at runtime.
#[must_use]
pub fn current_theme_mode() -> ThemeMode {
    if CURRENT_THEME.load(Ordering::Relaxed) == 1 {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    }
}

/// Returns the active theme's colors.
#[must_use]
pub fn current_theme() -> ThemeColors {
    match current_theme_mode() {
        ThemeMode::Light => light_theme(),
        ThemeMode::Dark => dark_theme(),
    }
}

/// Returns the toggle button caption for the active theme.
#[must_use]
pub fn theme_toggle_button_label() -> &'static str {
    match current_theme_mode() {
        ThemeMode::Light => "切换暗色主题",
        ThemeMode::Dark => "切换明亮主题",
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_theme, current_theme, current_theme_mode, light_theme, read_theme_mode,
        theme_toggle_button_label, write_theme_mode, ThemeColor, ThemeMode,
    };

    fn temporary_root(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "neatpane-ui-theme-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test root");
        path
    }

    #[test]
    fn hex_expands_to_normalized_channels() {
        let color = ThemeColor::hex(0x00A1D6, 0.5);
        assert!((color.r - 0.0).abs() < f32::EPSILON);
        assert!((color.g - 161.0 / 255.0).abs() < 1e-6);
        assert!((color.b - 214.0 / 255.0).abs() < 1e-6);
        assert_eq!(color.a, 0.5);
    }

    #[test]
    fn light_theme_uses_the_bilibili_accent() {
        let theme = light_theme();
        assert_eq!(theme.accent, ThemeColor::hex(0x00A1D6, 1.0));
        assert_eq!(theme.bg, ThemeColor::hex(0xF1F2F3, 1.0));
    }

    #[test]
    fn theme_file_round_trips() {
        let root = temporary_root("round-trip");
        let path = root.join("NeatPane.theme.json");
        write_theme_mode(&path, ThemeMode::Dark);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"mode\":\"dark\"}"
        );
        assert_eq!(read_theme_mode(&path), ThemeMode::Dark);
        write_theme_mode(&path, ThemeMode::Light);
        assert_eq!(read_theme_mode(&path), ThemeMode::Light);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mode_without_light_or_dark_falls_back_to_light() {
        let root = temporary_root("fallback");
        let path = root.join("NeatPane.theme.json");
        std::fs::write(&path, "{\"mode\":\"auto\"}").unwrap();
        assert_eq!(read_theme_mode(&path), ThemeMode::Light);
        std::fs::write(&path, "{\"mode\":\"custom\"}").unwrap();
        assert_eq!(read_theme_mode(&path), ThemeMode::Light);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn runtime_theme_switches_with_apply() {
        apply_theme(ThemeMode::Dark);
        assert_eq!(current_theme_mode(), ThemeMode::Dark);
        assert_eq!(current_theme().bg, super::dark_theme().bg);
        assert_eq!(theme_toggle_button_label(), "切换明亮主题");
        apply_theme(ThemeMode::Light);
        assert_eq!(current_theme_mode(), ThemeMode::Light);
        assert_eq!(theme_toggle_button_label(), "切换暗色主题");
    }
}
