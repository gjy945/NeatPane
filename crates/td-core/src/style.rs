//! User-adjustable desktop appearance: icon spacing, label size and weight.
//!
//! The values mirror the legacy desktop menu's "显示设置" submenu. They are
//! stored next to the other NeatPane stores so the renderer and the layout
//! planner read the same numbers.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// File name of the appearance store inside the app data folder.
pub const STYLE_FILE: &str = "desktop_style.json";

/// Default label size in DIPs.
pub const DEFAULT_FONT_SIZE: f32 = 12.5;
/// Default label weight (DirectWrite semi-bold).
pub const DEFAULT_FONT_WEIGHT: u32 = 600;
/// Default icon spacing percentage.
pub const DEFAULT_ICON_SPACING: u32 = 100;

/// Appearance settings changed from the desktop context menu.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopStyle {
    /// Icon spacing percentage, 50 to 200.
    pub icon_spacing: u32,
    /// Label size in DIPs.
    pub font_size: f32,
    /// Label weight (400 normal, 600 semi-bold, 700 bold).
    pub font_weight: u32,
}

impl Default for DesktopStyle {
    fn default() -> Self {
        Self {
            icon_spacing: DEFAULT_ICON_SPACING,
            font_size: DEFAULT_FONT_SIZE,
            font_weight: DEFAULT_FONT_WEIGHT,
        }
    }
}

impl DesktopStyle {
    /// Returns the spacing multiplier in the range 0.5 to 2.0.
    #[must_use]
    pub fn spacing_scale(self) -> f32 {
        f32::from(self.icon_spacing.clamp(50, 200) as u16) / 100.0
    }

    /// Clamps every field into its supported range.
    pub fn normalize(&mut self) {
        self.icon_spacing = self.icon_spacing.clamp(50, 200);
        self.font_size = self.font_size.clamp(9.0, 24.0);
        self.font_weight = match self.font_weight {
            400 => 400,
            700 => 700,
            _ => 600,
        };
    }
}

/// Returns `%APPDATA%\NeatPane\desktop_style.json` (or the home fallback).
#[must_use]
pub fn style_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_default();
    base.join("NeatPane").join(STYLE_FILE)
}

impl DesktopStyle {
    /// Loads the appearance store, falling back to the defaults.
    #[must_use]
    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(style_path()) else {
            return Self::default();
        };
        let mut style: Self = serde_json::from_str(&text).unwrap_or_default();
        style.normalize();
        style
    }

    /// Writes the appearance store, creating the folder when needed.
    pub fn save(self) -> std::io::Result<()> {
        let path = style_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(&self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_legacy_desktop() {
        let style = DesktopStyle::default();
        assert_eq!(style.icon_spacing, 100);
        assert!((style.font_size - 12.5).abs() < f32::EPSILON);
        assert_eq!(style.font_weight, 600);
        assert!((style.spacing_scale() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn normalization_clamps_bad_values() {
        let mut style = DesktopStyle {
            icon_spacing: 900,
            font_size: 2.0,
            font_weight: 550,
        };
        style.normalize();
        assert_eq!(style.icon_spacing, 200);
        assert!((style.font_size - 9.0).abs() < f32::EPSILON);
        assert_eq!(style.font_weight, 600);
    }
}
