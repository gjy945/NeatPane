//! Port of the legacy `src/personalization.h/.cpp`.
//!
//! Appearance presets and the `NeatPane.personalization.json` persistence file.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::data_paths::get_data_file_path;

pub const APPEARANCE_PRESET_DARK: i32 = 0;
pub const APPEARANCE_PRESET_LIGHT: i32 = 1;
pub const APPEARANCE_PRESET_GLASS_DARK: i32 = 6;
pub const APPEARANCE_PRESET_GLASS_LIGHT: i32 = 7;
pub const APPEARANCE_PRESET_CUSTOM: i32 = 9;
pub const APPEARANCE_PRESET_ACRYLIC_DARK: i32 = 10;
pub const APPEARANCE_PRESET_ACRYLIC_LIGHT: i32 = 11;
// Reserved for the system taskbar UI; intentionally omitted from global
// component preset lists.
pub const APPEARANCE_PRESET_TASKBAR_TRANSPARENT: i32 = 12;

#[derive(Clone, Debug)]
pub struct PersonalizationSettings {
    pub widget_bg_r: f32,
    pub widget_bg_g: f32,
    pub widget_bg_b: f32,
    pub widget_border_r: f32,
    pub widget_border_g: f32,
    pub widget_border_b: f32,
    pub widget_alpha: f32,
    pub widget_border_alpha: f32,
    pub gradient_end_a: f32,
    pub bar_height: f32,
    pub categorized_tab_font_size: f32,
    pub background_preset: i32,
    pub corner_radius: f32,
    pub context_menu_style: i32,
    pub glass_enabled: bool,
    pub glass_blur_radius: f32,
    pub acrylic_enabled: bool,
    pub content_theme: i32,
    pub icon_opacity: f32,
    pub title_opacity: f32,
    pub dock_icon_opacity: f32,
    pub dock_title_opacity: f32,
}

impl Default for PersonalizationSettings {
    fn default() -> Self {
        Self {
            widget_bg_r: 0.08,
            widget_bg_g: 0.10,
            widget_bg_b: 0.13,
            widget_border_r: 1.0,
            widget_border_g: 1.0,
            widget_border_b: 1.0,
            widget_alpha: 0.36,
            widget_border_alpha: 0.40,
            gradient_end_a: 0.65,
            bar_height: 24.0,
            categorized_tab_font_size: 15.0,
            background_preset: 0,
            corner_radius: 12.0,
            context_menu_style: 0,
            glass_enabled: false,
            glass_blur_radius: 24.0,
            acrylic_enabled: false,
            content_theme: 0,
            icon_opacity: 1.0,
            title_opacity: 1.0,
            dock_icon_opacity: 1.0,
            dock_title_opacity: 1.0,
        }
    }
}

impl PersonalizationSettings {
    #[must_use]
    pub fn dark_preset() -> Self {
        Self {
            widget_bg_r: 0.08,
            widget_bg_g: 0.10,
            widget_bg_b: 0.13,
            widget_border_r: 1.0,
            widget_border_g: 1.0,
            widget_border_b: 1.0,
            widget_alpha: 0.40,
            widget_border_alpha: 0.32,
            gradient_end_a: 0.56,
            background_preset: APPEARANCE_PRESET_DARK,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn light_preset() -> Self {
        Self {
            widget_bg_r: 0.95,
            widget_bg_g: 0.96,
            widget_bg_b: 0.97,
            widget_border_r: 0.5,
            widget_border_g: 0.5,
            widget_border_b: 0.55,
            widget_alpha: 0.75,
            widget_border_alpha: 0.20,
            gradient_end_a: 0.12,
            background_preset: APPEARANCE_PRESET_LIGHT,
            content_theme: 1,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn glass_dark_preset() -> Self {
        let mut settings = Self::dark_preset();
        settings.widget_bg_r = 0.05;
        settings.widget_bg_g = 0.07;
        settings.widget_bg_b = 0.10;
        settings.widget_border_r = 1.0;
        settings.widget_border_g = 1.0;
        settings.widget_border_b = 1.0;
        settings.widget_alpha = 0.28;
        settings.widget_border_alpha = 0.30;
        settings.background_preset = APPEARANCE_PRESET_GLASS_DARK;
        settings.gradient_end_a = 0.0;
        settings.glass_enabled = true;
        settings.glass_blur_radius = 24.0;
        settings
    }

    #[must_use]
    pub fn glass_light_preset() -> Self {
        let mut settings = Self::light_preset();
        settings.widget_bg_r = 0.92;
        settings.widget_bg_g = 0.96;
        settings.widget_bg_b = 1.0;
        settings.widget_border_r = 0.5;
        settings.widget_border_g = 0.5;
        settings.widget_border_b = 0.55;
        settings.widget_alpha = 0.15;
        settings.widget_border_alpha = 0.35;
        settings.background_preset = APPEARANCE_PRESET_GLASS_LIGHT;
        settings.gradient_end_a = 0.0;
        settings.glass_enabled = true;
        settings.glass_blur_radius = 22.0;
        settings.content_theme = 0;
        settings
    }

    #[must_use]
    pub fn acrylic_dark_preset() -> Self {
        let mut settings = Self::dark_preset();
        // Match the neutral #202020 tint used by Windows dark shell panels.
        settings.widget_bg_r = 0.125;
        settings.widget_bg_g = 0.125;
        settings.widget_bg_b = 0.125;
        settings.widget_border_r = 1.0;
        settings.widget_border_g = 1.0;
        settings.widget_border_b = 1.0;
        settings.widget_alpha = 0.80;
        settings.widget_border_alpha = 0.10;
        settings.background_preset = APPEARANCE_PRESET_ACRYLIC_DARK;
        settings.gradient_end_a = 0.0;
        settings.glass_enabled = true;
        settings.acrylic_enabled = true;
        settings.glass_blur_radius = 30.0;
        settings.content_theme = 0;
        settings
    }

    #[must_use]
    pub fn acrylic_light_preset() -> Self {
        let mut settings = Self::light_preset();
        // Match the neutral #F3F3F3 tint used by Windows light shell panels.
        settings.widget_bg_r = 0.953;
        settings.widget_bg_g = 0.953;
        settings.widget_bg_b = 0.953;
        settings.widget_border_r = 0.0;
        settings.widget_border_g = 0.0;
        settings.widget_border_b = 0.0;
        settings.widget_alpha = 0.80;
        settings.widget_border_alpha = 0.08;
        settings.background_preset = APPEARANCE_PRESET_ACRYLIC_LIGHT;
        settings.gradient_end_a = 0.0;
        settings.glass_enabled = true;
        settings.acrylic_enabled = true;
        settings.glass_blur_radius = 30.0;
        settings.content_theme = 1;
        settings
    }
}

/// Maps legacy or invalid preset IDs onto current themes.
#[must_use]
pub fn normalize_appearance_preset_id(preset_id: i32) -> i32 {
    match preset_id {
        0 | 1 | 6 | 7 | 9 | 10 | 11 | 12 => preset_id,
        3 | 4 => APPEARANCE_PRESET_LIGHT,
        2 | 5 => APPEARANCE_PRESET_DARK,
        8 => APPEARANCE_PRESET_GLASS_DARK,
        _ => APPEARANCE_PRESET_DARK,
    }
}

/// Creates a solid, glass, acrylic or custom theme from a preset ID.
#[must_use]
pub fn make_appearance_preset(preset_id: i32) -> PersonalizationSettings {
    match normalize_appearance_preset_id(preset_id) {
        APPEARANCE_PRESET_LIGHT => PersonalizationSettings::light_preset(),
        APPEARANCE_PRESET_GLASS_DARK => PersonalizationSettings::glass_dark_preset(),
        APPEARANCE_PRESET_GLASS_LIGHT => PersonalizationSettings::glass_light_preset(),
        APPEARANCE_PRESET_ACRYLIC_DARK => PersonalizationSettings::acrylic_dark_preset(),
        APPEARANCE_PRESET_ACRYLIC_LIGHT => PersonalizationSettings::acrylic_light_preset(),
        APPEARANCE_PRESET_CUSTOM => {
            let mut custom = PersonalizationSettings::dark_preset();
            custom.background_preset = APPEARANCE_PRESET_CUSTOM;
            custom
        }
        _ => PersonalizationSettings::dark_preset(),
    }
}

/// Creates an appearance theme tuned for quick-navigation readability.
#[must_use]
pub fn make_quick_navigation_appearance_preset(preset_id: i32) -> PersonalizationSettings {
    let mut normalized = normalize_appearance_preset_id(preset_id);
    if normalized == APPEARANCE_PRESET_GLASS_DARK {
        normalized = APPEARANCE_PRESET_ACRYLIC_DARK;
    } else if normalized == APPEARANCE_PRESET_GLASS_LIGHT {
        normalized = APPEARANCE_PRESET_ACRYLIC_LIGHT;
    }

    match normalized {
        APPEARANCE_PRESET_LIGHT => {
            let mut settings = PersonalizationSettings::light_preset();
            settings.widget_bg_r = 0.965;
            settings.widget_bg_g = 0.973;
            settings.widget_bg_b = 0.988;
            settings.widget_border_r = 0.706;
            settings.widget_border_g = 0.745;
            settings.widget_border_b = 0.784;
            settings.widget_alpha = 0.96;
            settings.widget_border_alpha = 0.70;
            settings.glass_enabled = false;
            settings
        }
        APPEARANCE_PRESET_ACRYLIC_DARK => {
            let mut settings = PersonalizationSettings::acrylic_dark_preset();
            settings.widget_bg_r = 0.065;
            settings.widget_bg_g = 0.080;
            settings.widget_bg_b = 0.110;
            settings.widget_border_r = 0.58;
            settings.widget_border_g = 0.66;
            settings.widget_border_b = 0.78;
            settings.widget_alpha = 0.75;
            settings.widget_border_alpha = 0.72;
            settings.glass_blur_radius = 30.0;
            settings
        }
        APPEARANCE_PRESET_ACRYLIC_LIGHT => {
            let mut settings = PersonalizationSettings::acrylic_light_preset();
            settings.widget_bg_r = 0.935;
            settings.widget_bg_g = 0.955;
            settings.widget_bg_b = 0.985;
            settings.widget_border_r = 0.72;
            settings.widget_border_g = 0.77;
            settings.widget_border_b = 0.86;
            settings.widget_alpha = 0.75;
            settings.widget_border_alpha = 0.78;
            settings.glass_blur_radius = 28.0;
            settings
        }
        APPEARANCE_PRESET_CUSTOM => {
            let mut settings = PersonalizationSettings::dark_preset();
            settings.background_preset = APPEARANCE_PRESET_CUSTOM;
            settings
        }
        _ => {
            let mut settings = PersonalizationSettings::dark_preset();
            settings.widget_bg_r = 0.055;
            settings.widget_bg_g = 0.071;
            settings.widget_bg_b = 0.102;
            settings.widget_border_r = 0.471;
            settings.widget_border_g = 0.510;
            settings.widget_border_b = 0.588;
            settings.widget_alpha = 0.96;
            settings.widget_border_alpha = 0.62;
            settings.glass_enabled = false;
            settings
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

/// Mirrors `atof`: parses a numeric prefix and yields 0.0 on failure.
fn atof_prefix(text: &str) -> f64 {
    let bytes = text.as_bytes();
    let mut end = 0;
    if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
        end += 1;
    }
    let integer_start = end;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    let mut has_digits = end > integer_start;
    if end < bytes.len() && bytes[end] == b'.' {
        end += 1;
        let fraction_start = end;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        has_digits |= end > fraction_start;
    }
    if has_digits
        && end < bytes.len()
        && (bytes[end] == b'e' || bytes[end] == b'E')
    {
        let mut exponent_end = end + 1;
        if exponent_end < bytes.len()
            && (bytes[exponent_end] == b'+' || bytes[exponent_end] == b'-')
        {
            exponent_end += 1;
        }
        let exponent_start = exponent_end;
        while exponent_end < bytes.len() && bytes[exponent_end].is_ascii_digit() {
            exponent_end += 1;
        }
        if exponent_end > exponent_start {
            end = exponent_end;
        }
    }
    text[..end].parse::<f64>().unwrap_or(0.0)
}

fn read_double_field(text: &str, field: &str) -> Option<f64> {
    let start = find_value_start(text, field)?;
    Some(atof_prefix(&text[start..]))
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

/// Returns the personalization file path.
#[must_use]
pub fn get_personalization_path() -> PathBuf {
    get_data_file_path("NeatPane.personalization.json")
}

/// Loads personalization settings, leaving absent fields unchanged.
pub fn load_personalization(
    path: &Path,
    settings: &mut PersonalizationSettings,
    categorized_tab_font_size_loaded: Option<&mut bool>,
) -> bool {
    let mut font_size_loaded = false;
    let Ok(bytes) = std::fs::read(path) else {
        if let Some(output) = categorized_tab_font_size_loaded {
            *output = false;
        }
        return false;
    };
    if bytes.is_empty() {
        if let Some(output) = categorized_tab_font_size_loaded {
            *output = false;
        }
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);

    if let Some(value) = read_double_field(&text, "widgetBgR") {
        settings.widget_bg_r = value as f32;
    }
    if let Some(value) = read_double_field(&text, "widgetBgG") {
        settings.widget_bg_g = value as f32;
    }
    if let Some(value) = read_double_field(&text, "widgetBgB") {
        settings.widget_bg_b = value as f32;
    }
    if let Some(value) = read_double_field(&text, "widgetBorderR") {
        settings.widget_border_r = value as f32;
    }
    if let Some(value) = read_double_field(&text, "widgetBorderG") {
        settings.widget_border_g = value as f32;
    }
    if let Some(value) = read_double_field(&text, "widgetBorderB") {
        settings.widget_border_b = value as f32;
    }
    if let Some(value) = read_double_field(&text, "widgetAlpha") {
        settings.widget_alpha = value as f32;
    }
    if let Some(value) = read_double_field(&text, "widgetBorderAlpha") {
        settings.widget_border_alpha = value as f32;
    }
    if let Some(value) = read_double_field(&text, "gradientEndA") {
        settings.gradient_end_a = value as f32;
    }
    if let Some(value) = read_double_field(&text, "barHeight") {
        settings.bar_height = value as f32;
    }
    if let Some(value) = read_double_field(&text, "categorizedTabFontSize") {
        settings.categorized_tab_font_size = (value as f32).clamp(10.0, 22.0);
        font_size_loaded = true;
    }
    if let Some(value) = read_double_field(&text, "backgroundPreset") {
        settings.background_preset = normalize_appearance_preset_id(value as i32);
    }
    if let Some(value) = read_double_field(&text, "cornerRadius") {
        settings.corner_radius = value as f32;
    }
    if let Some(value) = read_double_field(&text, "contextMenuStyle") {
        settings.context_menu_style = (value as i32).clamp(0, 4);
    }
    if let Some(value) = read_bool_field(&text, "glassEnabled") {
        settings.glass_enabled = value;
    }
    if let Some(value) = read_double_field(&text, "glassBlurRadius") {
        settings.glass_blur_radius = value as f32;
    }
    if let Some(value) = read_double_field(&text, "contentTheme") {
        settings.content_theme = (value as i32).clamp(0, 1);
    }
    if let Some(value) = read_double_field(&text, "iconOpacity") {
        settings.icon_opacity = (value as f32).clamp(0.0, 1.0);
    }
    if let Some(value) = read_double_field(&text, "titleOpacity") {
        settings.title_opacity = (value as f32).clamp(0.0, 1.0);
    }
    if let Some(value) = read_double_field(&text, "dockIconOpacity") {
        settings.dock_icon_opacity = (value as f32).clamp(0.0, 1.0);
    }
    if let Some(value) = read_double_field(&text, "dockTitleOpacity") {
        settings.dock_title_opacity = (value as f32).clamp(0.0, 1.0);
    }
    if let Some(value) = read_bool_field(&text, "acrylicEnabled") {
        settings.acrylic_enabled = value;
    }

    if let Some(output) = categorized_tab_font_size_loaded {
        *output = font_size_loaded;
    }

    // Presets are immutable choices in the UI. Refresh persisted acrylic
    // values so palette refinements and the old placeholder migration are
    // applied without requiring users to reselect the theme.
    if settings.background_preset == APPEARANCE_PRESET_ACRYLIC_DARK
        || settings.background_preset == APPEARANCE_PRESET_ACRYLIC_LIGHT
    {
        let corner_radius = settings.corner_radius;
        let bar_height = settings.bar_height;
        let categorized_tab_font_size = settings.categorized_tab_font_size;
        let context_menu_style = settings.context_menu_style;
        *settings = make_appearance_preset(settings.background_preset);
        settings.corner_radius = corner_radius;
        settings.bar_height = bar_height;
        settings.categorized_tab_font_size = categorized_tab_font_size;
        settings.context_menu_style = context_menu_style;
    }
    true
}

/// Saves personalization settings as the legacy JSON layout.
pub fn save_personalization(path: &Path, settings: &PersonalizationSettings) -> bool {
    let mut text = String::new();
    text.push_str("{\n");
    let _ = writeln!(text, "  \"widgetBgR\": {},", settings.widget_bg_r);
    let _ = writeln!(text, "  \"widgetBgG\": {},", settings.widget_bg_g);
    let _ = writeln!(text, "  \"widgetBgB\": {},", settings.widget_bg_b);
    let _ = writeln!(text, "  \"widgetBorderR\": {},", settings.widget_border_r);
    let _ = writeln!(text, "  \"widgetBorderG\": {},", settings.widget_border_g);
    let _ = writeln!(text, "  \"widgetBorderB\": {},", settings.widget_border_b);
    let _ = writeln!(text, "  \"widgetAlpha\": {},", settings.widget_alpha);
    let _ = writeln!(
        text,
        "  \"widgetBorderAlpha\": {},",
        settings.widget_border_alpha
    );
    let _ = writeln!(text, "  \"gradientEndA\": {},", settings.gradient_end_a);
    let _ = writeln!(text, "  \"barHeight\": {},", settings.bar_height);
    let _ = writeln!(
        text,
        "  \"categorizedTabFontSize\": {},",
        settings.categorized_tab_font_size.clamp(10.0, 22.0)
    );
    let _ = writeln!(
        text,
        "  \"backgroundPreset\": {},",
        settings.background_preset
    );
    let _ = writeln!(text, "  \"cornerRadius\": {},", settings.corner_radius);
    let _ = writeln!(
        text,
        "  \"contextMenuStyle\": {},",
        settings.context_menu_style.clamp(0, 4)
    );
    let _ = writeln!(
        text,
        "  \"glassEnabled\": {},",
        settings.glass_enabled
    );
    let _ = writeln!(
        text,
        "  \"glassBlurRadius\": {},",
        settings.glass_blur_radius
    );
    let _ = writeln!(text, "  \"contentTheme\": {},", settings.content_theme);
    let _ = writeln!(text, "  \"iconOpacity\": {},", settings.icon_opacity);
    let _ = writeln!(text, "  \"titleOpacity\": {},", settings.title_opacity);
    let _ = writeln!(
        text,
        "  \"dockIconOpacity\": {},",
        settings.dock_icon_opacity
    );
    let _ = writeln!(
        text,
        "  \"dockTitleOpacity\": {},",
        settings.dock_title_opacity
    );
    let _ = writeln!(
        text,
        "  \"acrylicEnabled\": {}",
        settings.acrylic_enabled
    );
    text.push_str("}\n");
    std::fs::write(path, text).is_ok()
}

#[cfg(test)]
mod tests {
    use super::{
        get_personalization_path, load_personalization, make_appearance_preset,
        make_quick_navigation_appearance_preset, normalize_appearance_preset_id,
        save_personalization, PersonalizationSettings, APPEARANCE_PRESET_ACRYLIC_DARK,
        APPEARANCE_PRESET_ACRYLIC_LIGHT, APPEARANCE_PRESET_CUSTOM, APPEARANCE_PRESET_DARK,
        APPEARANCE_PRESET_GLASS_DARK, APPEARANCE_PRESET_GLASS_LIGHT, APPEARANCE_PRESET_LIGHT,
        APPEARANCE_PRESET_TASKBAR_TRANSPARENT,
    };

    fn temporary_root(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "neatpane-personalization-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test root");
        path
    }

    #[test]
    fn defaults_match_the_legacy_struct() {
        let settings = PersonalizationSettings::default();
        assert_eq!(settings.widget_bg_r, 0.08);
        assert_eq!(settings.widget_alpha, 0.36);
        assert_eq!(settings.bar_height, 24.0);
        assert_eq!(settings.corner_radius, 12.0);
        assert_eq!(settings.categorized_tab_font_size, 15.0);
        assert_eq!(settings.icon_opacity, 1.0);
    }

    #[test]
    fn preset_ids_normalize_like_the_legacy_switch() {
        assert_eq!(normalize_appearance_preset_id(2), APPEARANCE_PRESET_DARK);
        assert_eq!(normalize_appearance_preset_id(5), APPEARANCE_PRESET_DARK);
        assert_eq!(normalize_appearance_preset_id(3), APPEARANCE_PRESET_LIGHT);
        assert_eq!(normalize_appearance_preset_id(4), APPEARANCE_PRESET_LIGHT);
        assert_eq!(
            normalize_appearance_preset_id(8),
            APPEARANCE_PRESET_GLASS_DARK
        );
        assert_eq!(
            normalize_appearance_preset_id(APPEARANCE_PRESET_TASKBAR_TRANSPARENT),
            APPEARANCE_PRESET_TASKBAR_TRANSPARENT
        );
        assert_eq!(normalize_appearance_preset_id(-1), APPEARANCE_PRESET_DARK);
    }

    #[test]
    fn presets_carry_their_own_values() {
        let glass = make_appearance_preset(APPEARANCE_PRESET_GLASS_LIGHT);
        assert!(glass.glass_enabled);
        assert!(!glass.acrylic_enabled);
        assert_eq!(glass.background_preset, APPEARANCE_PRESET_GLASS_LIGHT);
        assert_eq!(glass.glass_blur_radius, 22.0);

        let acrylic = make_appearance_preset(APPEARANCE_PRESET_ACRYLIC_DARK);
        assert!(acrylic.glass_enabled);
        assert!(acrylic.acrylic_enabled);
        assert_eq!(acrylic.widget_alpha, 0.80);

        let custom = make_appearance_preset(APPEARANCE_PRESET_CUSTOM);
        assert_eq!(custom.background_preset, APPEARANCE_PRESET_CUSTOM);
    }

    #[test]
    fn quick_navigation_maps_glass_to_acrylic() {
        let dark = make_quick_navigation_appearance_preset(APPEARANCE_PRESET_GLASS_DARK);
        assert_eq!(dark.background_preset, APPEARANCE_PRESET_ACRYLIC_DARK);
        assert_eq!(dark.glass_blur_radius, 30.0);

        let light = make_quick_navigation_appearance_preset(APPEARANCE_PRESET_ACRYLIC_LIGHT);
        assert_eq!(light.background_preset, APPEARANCE_PRESET_ACRYLIC_LIGHT);
        assert_eq!(light.glass_blur_radius, 28.0);

        let solid = make_quick_navigation_appearance_preset(APPEARANCE_PRESET_LIGHT);
        assert!(!solid.glass_enabled);
        assert_eq!(solid.background_preset, APPEARANCE_PRESET_LIGHT);
    }

    #[test]
    fn save_and_load_round_trip() {
        let root = temporary_root("round-trip");
        let path = root.join("NeatPane.personalization.json");
        let settings = PersonalizationSettings {
            widget_alpha: 0.42,
            bar_height: 30.0,
            categorized_tab_font_size: 18.0,
            corner_radius: 16.0,
            context_menu_style: 2,
            icon_opacity: 0.75,
            dock_title_opacity: 0.5,
            ..PersonalizationSettings::default()
        };
        assert!(save_personalization(&path, &settings));

        let mut loaded = PersonalizationSettings::default();
        let mut font_size_loaded = false;
        assert!(load_personalization(
            &path,
            &mut loaded,
            Some(&mut font_size_loaded)
        ));
        assert!(font_size_loaded);
        assert_eq!(loaded.widget_alpha, 0.42);
        assert_eq!(loaded.bar_height, 30.0);
        assert_eq!(loaded.categorized_tab_font_size, 18.0);
        assert_eq!(loaded.corner_radius, 16.0);
        assert_eq!(loaded.context_menu_style, 2);
        assert_eq!(loaded.icon_opacity, 0.75);
        assert_eq!(loaded.dock_title_opacity, 0.5);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn acrylic_preset_refresh_preserves_layout_overrides() {
        let root = temporary_root("refresh");
        let path = root.join("NeatPane.personalization.json");
        std::fs::write(
            &path,
            r#"{"backgroundPreset": 10, "cornerRadius": 20, "barHeight": 28,
                "categorizedTabFontSize": 17, "contextMenuStyle": 3}"#,
        )
        .unwrap();
        let mut settings = PersonalizationSettings::default();
        assert!(load_personalization(&path, &mut settings, None));
        assert_eq!(settings.background_preset, APPEARANCE_PRESET_ACRYLIC_DARK);
        assert_eq!(settings.corner_radius, 20.0);
        assert_eq!(settings.bar_height, 28.0);
        assert_eq!(settings.categorized_tab_font_size, 17.0);
        assert_eq!(settings.context_menu_style, 3);
        assert_eq!(settings.widget_alpha, 0.80);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_file_returns_false_and_clears_the_font_flag() {
        let root = temporary_root("missing");
        let mut settings = PersonalizationSettings::default();
        let mut font_size_loaded = true;
        assert!(!load_personalization(
            &root.join("NeatPane.personalization.json"),
            &mut settings,
            Some(&mut font_size_loaded)
        ));
        assert!(!font_size_loaded);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn path_uses_the_personalization_file_name() {
        assert_eq!(
            get_personalization_path()
                .file_name()
                .and_then(|name| name.to_str()),
            Some("NeatPane.personalization.json")
        );
    }
}
