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
/// Component-only transparent preset: keeps icons and labels while removing
/// the panel fill, border and bottom gradient.
pub const APPEARANCE_PRESET_TRANSPARENT: i32 = 13;

/// Palette values that belong to the editable 「自定义」 appearance.
///
/// Stored next to the active settings so switching to another preset and back
/// to 「自定义」 restores the user's own values instead of factory defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CustomAppearance {
    pub widget_bg_r: f32,
    pub widget_bg_g: f32,
    pub widget_bg_b: f32,
    pub widget_border_r: f32,
    pub widget_border_g: f32,
    pub widget_border_b: f32,
    pub widget_alpha: f32,
    pub widget_border_alpha: f32,
    pub gradient_end_a: f32,
    pub glass_enabled: bool,
    pub glass_blur_radius: f32,
    pub acrylic_enabled: bool,
    pub content_theme: i32,
}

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
    /// Whether desktop icons and widget item tiles show their names.
    pub show_icon_titles: bool,
    /// Vertical row spacing scale used when desktop icon names are hidden.
    pub compact_row_gap: f32,
    /// Last values edited under the 「自定义」 preset.
    pub custom_snapshot: Option<Box<CustomAppearance>>,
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
            show_icon_titles: true,
            compact_row_gap: 1.0,
            custom_snapshot: None,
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
    pub fn transparent_preset() -> Self {
        let mut settings = Self::dark_preset();
        settings.widget_alpha = 0.0;
        settings.widget_border_alpha = 0.0;
        settings.gradient_end_a = 0.0;
        settings.glass_enabled = false;
        settings.acrylic_enabled = false;
        settings.background_preset = APPEARANCE_PRESET_TRANSPARENT;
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
        0 | 1 | 6 | 7 | 9 | 10 | 11 | 12 | 13 => preset_id,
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
        APPEARANCE_PRESET_TRANSPARENT => PersonalizationSettings::transparent_preset(),
        _ => PersonalizationSettings::dark_preset(),
    }
}

impl PersonalizationSettings {
    /// Captures the current palette fields as the remembered 「自定义」 style.
    pub fn remember_custom_snapshot(&mut self) {
        self.custom_snapshot = Some(Box::new(CustomAppearance {
            widget_bg_r: self.widget_bg_r,
            widget_bg_g: self.widget_bg_g,
            widget_bg_b: self.widget_bg_b,
            widget_border_r: self.widget_border_r,
            widget_border_g: self.widget_border_g,
            widget_border_b: self.widget_border_b,
            widget_alpha: self.widget_alpha,
            widget_border_alpha: self.widget_border_alpha,
            gradient_end_a: self.gradient_end_a,
            glass_enabled: self.glass_enabled,
            glass_blur_radius: self.glass_blur_radius,
            acrylic_enabled: self.acrylic_enabled,
            content_theme: self.content_theme,
        }));
    }

    /// Restores palette fields from a remembered 「自定义」 snapshot.
    pub fn restore_custom_snapshot(&mut self, snapshot: &CustomAppearance) {
        self.widget_bg_r = snapshot.widget_bg_r;
        self.widget_bg_g = snapshot.widget_bg_g;
        self.widget_bg_b = snapshot.widget_bg_b;
        self.widget_border_r = snapshot.widget_border_r;
        self.widget_border_g = snapshot.widget_border_g;
        self.widget_border_b = snapshot.widget_border_b;
        self.widget_alpha = snapshot.widget_alpha;
        self.widget_border_alpha = snapshot.widget_border_alpha;
        self.gradient_end_a = snapshot.gradient_end_a;
        self.glass_enabled = snapshot.glass_enabled;
        self.glass_blur_radius = snapshot.glass_blur_radius;
        self.acrylic_enabled = snapshot.acrylic_enabled;
        self.content_theme = snapshot.content_theme;
    }

    /// Copies the palette fields of another settings value onto this one.
    pub fn copy_palette_from(&mut self, source: &PersonalizationSettings) {
        let snapshot = CustomAppearance {
            widget_bg_r: source.widget_bg_r,
            widget_bg_g: source.widget_bg_g,
            widget_bg_b: source.widget_bg_b,
            widget_border_r: source.widget_border_r,
            widget_border_g: source.widget_border_g,
            widget_border_b: source.widget_border_b,
            widget_alpha: source.widget_alpha,
            widget_border_alpha: source.widget_border_alpha,
            gradient_end_a: source.gradient_end_a,
            glass_enabled: source.glass_enabled,
            glass_blur_radius: source.glass_blur_radius,
            acrylic_enabled: source.acrylic_enabled,
            content_theme: source.content_theme,
        };
        self.restore_custom_snapshot(&snapshot);
    }
}

/// Per-widget sparse override of the global personalization settings.
///
/// Every field is optional: `None` follows the global value (or the factory
/// default where a widget intentionally opts out, such as item titles).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WidgetStyle {
    /// Palette preset id when the background is overridden (`None` follows global).
    pub preset: Option<i32>,
    pub widget_bg_r: Option<f32>,
    pub widget_bg_g: Option<f32>,
    pub widget_bg_b: Option<f32>,
    pub widget_alpha: Option<f32>,
    pub widget_border_r: Option<f32>,
    pub widget_border_g: Option<f32>,
    pub widget_border_b: Option<f32>,
    pub widget_border_alpha: Option<f32>,
    pub gradient_end_a: Option<f32>,
    pub glass_enabled: Option<bool>,
    pub glass_blur_radius: Option<f32>,
    pub acrylic_enabled: Option<bool>,
    pub content_theme: Option<i32>,
    pub corner_radius: Option<f32>,
    pub bar_height: Option<f32>,
    pub icon_opacity: Option<f32>,
    pub title_opacity: Option<f32>,
    /// Whether item names inside this widget are shown (default `true`).
    pub show_item_titles: Option<bool>,
    /// 「隐藏名称时的行间距」 scale used by this widget's compact item grid.
    pub compact_row_gap: Option<f32>,
}

impl WidgetStyle {
    /// Whether no field is overridden.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the background palette follows the global appearance.
    #[must_use]
    pub fn follows_global_palette(&self) -> bool {
        self.preset.is_none()
    }

    /// Clears every palette override so the widget follows the global appearance.
    pub fn clear_palette(&mut self) {
        self.preset = None;
        self.widget_bg_r = None;
        self.widget_bg_g = None;
        self.widget_bg_b = None;
        self.widget_alpha = None;
        self.widget_border_r = None;
        self.widget_border_g = None;
        self.widget_border_b = None;
        self.widget_border_alpha = None;
        self.gradient_end_a = None;
        self.glass_enabled = None;
        self.glass_blur_radius = None;
        self.acrylic_enabled = None;
        self.content_theme = None;
    }

    /// Fills the palette override with the concrete preset values.
    pub fn apply_palette_preset(&mut self, preset_id: i32) {
        let normalized = normalize_appearance_preset_id(preset_id);
        if normalized == APPEARANCE_PRESET_CUSTOM {
            self.preset = Some(APPEARANCE_PRESET_CUSTOM);
            return;
        }
        let preset = make_appearance_preset(normalized);
        self.preset = Some(normalized);
        self.widget_bg_r = Some(preset.widget_bg_r);
        self.widget_bg_g = Some(preset.widget_bg_g);
        self.widget_bg_b = Some(preset.widget_bg_b);
        self.widget_alpha = Some(preset.widget_alpha);
        self.widget_border_r = Some(preset.widget_border_r);
        self.widget_border_g = Some(preset.widget_border_g);
        self.widget_border_b = Some(preset.widget_border_b);
        self.widget_border_alpha = Some(preset.widget_border_alpha);
        self.gradient_end_a = Some(preset.gradient_end_a);
        self.glass_enabled = Some(preset.glass_enabled);
        self.glass_blur_radius = Some(preset.glass_blur_radius);
        self.acrylic_enabled = Some(preset.acrylic_enabled);
        self.content_theme = Some(preset.content_theme);
    }

    /// Starts a custom palette from the currently inherited values.
    pub fn begin_custom_palette(&mut self, inherited: &PersonalizationSettings) {
        if self.preset.is_some() {
            self.preset = Some(APPEARANCE_PRESET_CUSTOM);
            return;
        }
        self.widget_bg_r = Some(inherited.widget_bg_r);
        self.widget_bg_g = Some(inherited.widget_bg_g);
        self.widget_bg_b = Some(inherited.widget_bg_b);
        self.widget_alpha = Some(inherited.widget_alpha);
        self.widget_border_r = Some(inherited.widget_border_r);
        self.widget_border_g = Some(inherited.widget_border_g);
        self.widget_border_b = Some(inherited.widget_border_b);
        self.widget_border_alpha = Some(inherited.widget_border_alpha);
        self.gradient_end_a = Some(inherited.gradient_end_a);
        self.glass_enabled = Some(inherited.glass_enabled);
        self.glass_blur_radius = Some(inherited.glass_blur_radius);
        self.acrylic_enabled = Some(inherited.acrylic_enabled);
        self.content_theme = Some(inherited.content_theme);
        self.preset = Some(APPEARANCE_PRESET_CUSTOM);
    }

    /// Full override copied from an already resolved appearance (copy-style).
    #[must_use]
    pub fn from_resolved(settings: &PersonalizationSettings) -> Self {
        Self {
            preset: Some(settings.background_preset),
            widget_bg_r: Some(settings.widget_bg_r),
            widget_bg_g: Some(settings.widget_bg_g),
            widget_bg_b: Some(settings.widget_bg_b),
            widget_alpha: Some(settings.widget_alpha),
            widget_border_r: Some(settings.widget_border_r),
            widget_border_g: Some(settings.widget_border_g),
            widget_border_b: Some(settings.widget_border_b),
            widget_border_alpha: Some(settings.widget_border_alpha),
            gradient_end_a: Some(settings.gradient_end_a),
            glass_enabled: Some(settings.glass_enabled),
            glass_blur_radius: Some(settings.glass_blur_radius),
            acrylic_enabled: Some(settings.acrylic_enabled),
            content_theme: Some(settings.content_theme),
            corner_radius: Some(settings.corner_radius),
            bar_height: Some(settings.bar_height),
            icon_opacity: Some(settings.icon_opacity),
            title_opacity: Some(settings.title_opacity),
            show_item_titles: Some(settings.show_icon_titles),
            compact_row_gap: Some(settings.compact_row_gap.clamp(0.0, 3.0)),
        }
    }

    /// Applies this override on top of the global settings.
    pub fn apply_to(&self, base: &mut PersonalizationSettings) {
        macro_rules! ov {
            ($field:ident) => {
                if let Some(value) = self.$field {
                    base.$field = value;
                }
            };
        }
        if let Some(preset) = self.preset {
            base.background_preset = preset;
        }
        ov!(widget_bg_r);
        ov!(widget_bg_g);
        ov!(widget_bg_b);
        ov!(widget_alpha);
        ov!(widget_border_r);
        ov!(widget_border_g);
        ov!(widget_border_b);
        ov!(widget_border_alpha);
        ov!(gradient_end_a);
        ov!(glass_enabled);
        ov!(glass_blur_radius);
        ov!(acrylic_enabled);
        ov!(content_theme);
        ov!(corner_radius);
        ov!(bar_height);
        ov!(icon_opacity);
        ov!(title_opacity);
        // Item names inside widgets default to visible regardless of the
        // global desktop icon switch.
        base.show_icon_titles = self.show_item_titles.unwrap_or(true);
        if let Some(gap) = self.compact_row_gap {
            base.compact_row_gap = gap.clamp(0.0, 3.0);
        }
    }

    /// Writes the sparse override as JSON fields (without braces).
    pub fn write_json_fields(&self, out: &mut String) {
        let mut first = true;
        let mut sep = |out: &mut String| {
            if !first {
                out.push(',');
            }
            first = false;
        };
        macro_rules! num {
            ($key:literal, $field:ident) => {
                if let Some(value) = self.$field {
                    sep(out);
                    let _ = write!(out, "\"{}\": {}", $key, value);
                }
            };
        }
        macro_rules! boolean {
            ($key:literal, $field:ident) => {
                if let Some(value) = self.$field {
                    sep(out);
                    let _ = write!(
                        out,
                        "\"{}\": {}",
                        $key,
                        if value { "true" } else { "false" }
                    );
                }
            };
        }
        if let Some(preset) = self.preset {
            sep(out);
            let _ = write!(out, "\"preset\": {preset}");
        }
        num!("widgetBgR", widget_bg_r);
        num!("widgetBgG", widget_bg_g);
        num!("widgetBgB", widget_bg_b);
        num!("widgetAlpha", widget_alpha);
        num!("widgetBorderR", widget_border_r);
        num!("widgetBorderG", widget_border_g);
        num!("widgetBorderB", widget_border_b);
        num!("widgetBorderAlpha", widget_border_alpha);
        num!("gradientEndA", gradient_end_a);
        boolean!("glassEnabled", glass_enabled);
        num!("glassBlurRadius", glass_blur_radius);
        boolean!("acrylicEnabled", acrylic_enabled);
        if let Some(value) = self.content_theme {
            sep(out);
            let _ = write!(out, "\"contentTheme\": {value}");
        }
        num!("cornerRadius", corner_radius);
        num!("barHeight", bar_height);
        num!("iconOpacity", icon_opacity);
        num!("titleOpacity", title_opacity);
        boolean!("showItemTitles", show_item_titles);
        num!("compactRowGap", compact_row_gap);
    }

    /// Parses a sparse override from a JSON object.
    #[must_use]
    pub fn from_json(value: &crate::json_value::JsonValue) -> Self {
        if !value.is_object() {
            return Self::default();
        }
        let num = |key: &str| -> Option<f32> {
            value
                .find(key)
                .filter(|v| v.is_number())
                .map(|v| v.number as f32)
        };
        let int = |key: &str| -> Option<i32> {
            value
                .find(key)
                .filter(|v| v.is_number())
                .map(|v| v.number as i32)
        };
        let boolean = |key: &str| -> Option<bool> {
            value
                .find(key)
                .filter(|v| v.is_boolean())
                .map(|v| v.boolean)
        };
        Self {
            preset: int("preset"),
            widget_bg_r: num("widgetBgR"),
            widget_bg_g: num("widgetBgG"),
            widget_bg_b: num("widgetBgB"),
            widget_alpha: num("widgetAlpha"),
            widget_border_r: num("widgetBorderR"),
            widget_border_g: num("widgetBorderG"),
            widget_border_b: num("widgetBorderB"),
            widget_border_alpha: num("widgetBorderAlpha"),
            gradient_end_a: num("gradientEndA"),
            glass_enabled: boolean("glassEnabled"),
            glass_blur_radius: num("glassBlurRadius"),
            acrylic_enabled: boolean("acrylicEnabled"),
            content_theme: int("contentTheme"),
            corner_radius: num("cornerRadius"),
            bar_height: num("barHeight"),
            icon_opacity: num("iconOpacity"),
            title_opacity: num("titleOpacity"),
            show_item_titles: boolean("showItemTitles"),
            compact_row_gap: num("compactRowGap").map(|value| value.clamp(0.0, 3.0)),
        }
    }

    /// Applies a single UI field patch (`widgetAlpha`, `cornerRadius`, …).
    /// Palette edits mark the background as 「自定义」.
    pub fn apply_patch(&mut self, key: &str, value: &crate::json_value::JsonValue) -> bool {
        let number = value.is_number().then_some(value.number as f32);
        let boolean = value.is_boolean().then_some(value.boolean);
        let mut palette_edit = false;
        match key {
            "widgetBgR" => {
                if let Some(v) = number {
                    self.widget_bg_r = Some(v);
                    palette_edit = true;
                }
            }
            "widgetBgG" => {
                if let Some(v) = number {
                    self.widget_bg_g = Some(v);
                    palette_edit = true;
                }
            }
            "widgetBgB" => {
                if let Some(v) = number {
                    self.widget_bg_b = Some(v);
                    palette_edit = true;
                }
            }
            "widgetAlpha" => {
                if let Some(v) = number {
                    self.widget_alpha = Some(v.clamp(0.0, 1.0));
                    palette_edit = true;
                }
            }
            "widgetBorderR" => {
                if let Some(v) = number {
                    self.widget_border_r = Some(v);
                    palette_edit = true;
                }
            }
            "widgetBorderG" => {
                if let Some(v) = number {
                    self.widget_border_g = Some(v);
                    palette_edit = true;
                }
            }
            "widgetBorderB" => {
                if let Some(v) = number {
                    self.widget_border_b = Some(v);
                    palette_edit = true;
                }
            }
            "widgetBorderAlpha" => {
                if let Some(v) = number {
                    self.widget_border_alpha = Some(v.clamp(0.0, 1.0));
                    palette_edit = true;
                }
            }
            "gradientEndA" => {
                if let Some(v) = number {
                    self.gradient_end_a = Some(v.clamp(0.0, 1.0));
                    palette_edit = true;
                }
            }
            "glassEnabled" => {
                if let Some(v) = boolean {
                    self.glass_enabled = Some(v);
                    palette_edit = true;
                }
            }
            "glassBlurRadius" => {
                if let Some(v) = number {
                    self.glass_blur_radius = Some(v);
                    palette_edit = true;
                }
            }
            "acrylicEnabled" => {
                if let Some(v) = boolean {
                    self.acrylic_enabled = Some(v);
                    palette_edit = true;
                }
            }
            "contentTheme" => {
                if let Some(v) = number {
                    self.content_theme = Some((v as i32).clamp(0, 1));
                    palette_edit = true;
                }
            }
            "cornerRadius" => {
                if let Some(v) = number {
                    self.corner_radius = Some(v.clamp(4.0, 28.0));
                }
            }
            "barHeight" => {
                if let Some(v) = number {
                    self.bar_height = Some(v.clamp(16.0, 48.0));
                }
            }
            "iconOpacity" => {
                if let Some(v) = number {
                    self.icon_opacity = Some(v.clamp(0.0, 1.0));
                }
            }
            "titleOpacity" => {
                if let Some(v) = number {
                    self.title_opacity = Some(v.clamp(0.0, 1.0));
                }
            }
            "showIconTitles" => {
                if let Some(v) = boolean {
                    self.show_item_titles = Some(v);
                }
            }
            "compactRowGapPct" => {
                if let Some(v) = number {
                    self.compact_row_gap = Some((v / 100.0).clamp(0.0, 3.0));
                }
            }
            _ => return false,
        }
        if palette_edit {
            self.preset = Some(APPEARANCE_PRESET_CUSTOM);
        }
        true
    }

    /// Clears one override field (scoped UI 「重置」).
    pub fn clear_field(&mut self, key: &str) -> bool {
        match key {
            "widgetBgR" => self.widget_bg_r = None,
            "widgetBgG" => self.widget_bg_g = None,
            "widgetBgB" => self.widget_bg_b = None,
            "widgetAlpha" => self.widget_alpha = None,
            "widgetBorderR" => self.widget_border_r = None,
            "widgetBorderG" => self.widget_border_g = None,
            "widgetBorderB" => self.widget_border_b = None,
            "widgetBorderAlpha" => self.widget_border_alpha = None,
            "gradientEndA" => self.gradient_end_a = None,
            "glassEnabled" => self.glass_enabled = None,
            "glassBlurRadius" => self.glass_blur_radius = None,
            "acrylicEnabled" => self.acrylic_enabled = None,
            "contentTheme" => self.content_theme = None,
            "cornerRadius" => self.corner_radius = None,
            "barHeight" => self.bar_height = None,
            "iconOpacity" => self.icon_opacity = None,
            "titleOpacity" => self.title_opacity = None,
            "showIconTitles" => self.show_item_titles = None,
            "compactRowGap" => self.compact_row_gap = None,
            _ => return false,
        }
        true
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
    if has_digits && end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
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
    if let Some(value) = read_bool_field(&text, "showIconTitles") {
        settings.show_icon_titles = value;
    }
    if let Some(value) = read_bool_field(&text, "acrylicEnabled") {
        settings.acrylic_enabled = value;
    }
    if let Some(value) = read_double_field(&text, "compactRowGap") {
        settings.compact_row_gap = (value as f32).clamp(0.0, 3.0);
    }
    if let Some(value) = read_double_field(&text, "customWidgetBgR") {
        let custom = CustomAppearance {
            widget_bg_r: value as f32,
            widget_bg_g: read_double_field(&text, "customWidgetBgG").unwrap_or(0.10) as f32,
            widget_bg_b: read_double_field(&text, "customWidgetBgB").unwrap_or(0.13) as f32,
            widget_border_r: read_double_field(&text, "customWidgetBorderR").unwrap_or(1.0) as f32,
            widget_border_g: read_double_field(&text, "customWidgetBorderG").unwrap_or(1.0) as f32,
            widget_border_b: read_double_field(&text, "customWidgetBorderB").unwrap_or(1.0) as f32,
            widget_alpha: read_double_field(&text, "customWidgetAlpha").unwrap_or(0.36) as f32,
            widget_border_alpha: read_double_field(&text, "customWidgetBorderAlpha").unwrap_or(0.40)
                as f32,
            gradient_end_a: read_double_field(&text, "customGradientEndA").unwrap_or(0.65) as f32,
            glass_enabled: read_bool_field(&text, "customGlassEnabled").unwrap_or(false),
            glass_blur_radius: read_double_field(&text, "customGlassBlurRadius").unwrap_or(24.0)
                as f32,
            acrylic_enabled: read_bool_field(&text, "customAcrylicEnabled").unwrap_or(false),
            content_theme: read_double_field(&text, "customContentTheme").unwrap_or(0.0) as i32,
        };
        settings.custom_snapshot = Some(Box::new(custom));
    }

    if let Some(output) = categorized_tab_font_size_loaded {
        *output = font_size_loaded;
    }

    // Older files stored 「自定义」 values only in the active fields; adopt
    // them as the remembered snapshot so they survive preset switches.
    if settings.background_preset == APPEARANCE_PRESET_CUSTOM && settings.custom_snapshot.is_none()
    {
        settings.remember_custom_snapshot();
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
        let icon_opacity = settings.icon_opacity;
        let title_opacity = settings.title_opacity;
        let dock_icon_opacity = settings.dock_icon_opacity;
        let dock_title_opacity = settings.dock_title_opacity;
        let show_icon_titles = settings.show_icon_titles;
        let compact_row_gap = settings.compact_row_gap;
        let custom_snapshot = settings.custom_snapshot.take();
        *settings = make_appearance_preset(settings.background_preset);
        settings.corner_radius = corner_radius;
        settings.bar_height = bar_height;
        settings.categorized_tab_font_size = categorized_tab_font_size;
        settings.context_menu_style = context_menu_style;
        settings.icon_opacity = icon_opacity;
        settings.title_opacity = title_opacity;
        settings.dock_icon_opacity = dock_icon_opacity;
        settings.dock_title_opacity = dock_title_opacity;
        settings.show_icon_titles = show_icon_titles;
        settings.compact_row_gap = compact_row_gap;
        settings.custom_snapshot = custom_snapshot;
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
    let _ = writeln!(text, "  \"glassEnabled\": {},", settings.glass_enabled);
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
    let _ = writeln!(text, "  \"showIconTitles\": {},", settings.show_icon_titles);
    let _ = writeln!(
        text,
        "  \"compactRowGap\": {},",
        settings.compact_row_gap.clamp(0.0, 3.0)
    );
    if let Some(custom) = settings.custom_snapshot.as_deref() {
        let _ = writeln!(text, "  \"customWidgetBgR\": {},", custom.widget_bg_r);
        let _ = writeln!(text, "  \"customWidgetBgG\": {},", custom.widget_bg_g);
        let _ = writeln!(text, "  \"customWidgetBgB\": {},", custom.widget_bg_b);
        let _ = writeln!(
            text,
            "  \"customWidgetBorderR\": {},",
            custom.widget_border_r
        );
        let _ = writeln!(
            text,
            "  \"customWidgetBorderG\": {},",
            custom.widget_border_g
        );
        let _ = writeln!(
            text,
            "  \"customWidgetBorderB\": {},",
            custom.widget_border_b
        );
        let _ = writeln!(text, "  \"customWidgetAlpha\": {},", custom.widget_alpha);
        let _ = writeln!(
            text,
            "  \"customWidgetBorderAlpha\": {},",
            custom.widget_border_alpha
        );
        let _ = writeln!(text, "  \"customGradientEndA\": {},", custom.gradient_end_a);
        let _ = writeln!(text, "  \"customGlassEnabled\": {},", custom.glass_enabled);
        let _ = writeln!(
            text,
            "  \"customGlassBlurRadius\": {},",
            custom.glass_blur_radius
        );
        let _ = writeln!(
            text,
            "  \"customAcrylicEnabled\": {},",
            custom.acrylic_enabled
        );
        let _ = writeln!(text, "  \"customContentTheme\": {},", custom.content_theme);
    }
    let _ = writeln!(text, "  \"acrylicEnabled\": {}", settings.acrylic_enabled);
    text.push_str("}\n");
    std::fs::write(path, text).is_ok()
}

#[cfg(test)]
mod tests {
    use super::{
        get_personalization_path, load_personalization, make_appearance_preset,
        normalize_appearance_preset_id, save_personalization, PersonalizationSettings, WidgetStyle,
        APPEARANCE_PRESET_ACRYLIC_DARK, APPEARANCE_PRESET_CUSTOM, APPEARANCE_PRESET_DARK,
        APPEARANCE_PRESET_GLASS_DARK, APPEARANCE_PRESET_GLASS_LIGHT, APPEARANCE_PRESET_LIGHT,
        APPEARANCE_PRESET_TASKBAR_TRANSPARENT, APPEARANCE_PRESET_TRANSPARENT,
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
        assert!(settings.show_icon_titles);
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
        assert_eq!(
            normalize_appearance_preset_id(APPEARANCE_PRESET_TRANSPARENT),
            APPEARANCE_PRESET_TRANSPARENT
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

        let transparent = make_appearance_preset(APPEARANCE_PRESET_TRANSPARENT);
        assert_eq!(transparent.background_preset, APPEARANCE_PRESET_TRANSPARENT);
        assert_eq!(transparent.widget_alpha, 0.0);
        assert_eq!(transparent.widget_border_alpha, 0.0);
        assert_eq!(transparent.gradient_end_a, 0.0);
        assert!(!transparent.glass_enabled);
        assert!(!transparent.acrylic_enabled);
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
            show_icon_titles: false,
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
        assert!(!loaded.show_icon_titles);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn acrylic_preset_refresh_preserves_layout_overrides() {
        let root = temporary_root("refresh");
        let path = root.join("NeatPane.personalization.json");
        std::fs::write(
            &path,
            r#"{"backgroundPreset": 10, "cornerRadius": 20, "barHeight": 28,
                "categorizedTabFontSize": 17, "contextMenuStyle": 3,
                "iconOpacity": 0.62, "titleOpacity": 0.48,
                "dockIconOpacity": 0.7, "dockTitleOpacity": 0.55,
                "showIconTitles": false}"#,
        )
        .unwrap();
        let mut settings = PersonalizationSettings::default();
        assert!(load_personalization(&path, &mut settings, None));
        assert_eq!(settings.background_preset, APPEARANCE_PRESET_ACRYLIC_DARK);
        assert_eq!(settings.corner_radius, 20.0);
        assert_eq!(settings.bar_height, 28.0);
        assert_eq!(settings.categorized_tab_font_size, 17.0);
        assert_eq!(settings.context_menu_style, 3);
        assert_eq!(settings.icon_opacity, 0.62);
        assert_eq!(settings.title_opacity, 0.48);
        assert_eq!(settings.dock_icon_opacity, 0.7);
        assert_eq!(settings.dock_title_opacity, 0.55);
        assert!(!settings.show_icon_titles);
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
    fn custom_snapshot_survives_preset_switch_and_reload() {
        let root = temporary_root("custom-snapshot");
        let path = root.join("NeatPane.personalization.json");
        let mut settings = PersonalizationSettings {
            background_preset: APPEARANCE_PRESET_CUSTOM,
            widget_bg_r: 0.5,
            widget_alpha: 0.2,
            glass_enabled: true,
            glass_blur_radius: 33.0,
            content_theme: 1,
            compact_row_gap: 1.5,
            ..Default::default()
        };
        settings.remember_custom_snapshot();
        assert!(save_personalization(&path, &settings));

        let mut loaded = PersonalizationSettings::default();
        assert!(load_personalization(&path, &mut loaded, None));
        let snapshot = loaded.custom_snapshot.clone().expect("snapshot persisted");
        assert_eq!(snapshot.widget_bg_r, 0.5);
        assert_eq!(snapshot.widget_alpha, 0.2);
        assert!(snapshot.glass_enabled);
        assert_eq!(snapshot.glass_blur_radius, 33.0);
        assert_eq!(snapshot.content_theme, 1);
        assert_eq!(loaded.compact_row_gap, 1.5);

        // Switching to another preset replaces the palette but keeps the snapshot.
        loaded.copy_palette_from(&make_appearance_preset(APPEARANCE_PRESET_LIGHT));
        loaded.background_preset = APPEARANCE_PRESET_LIGHT;
        assert_ne!(loaded.widget_alpha, 0.2);
        assert!(loaded.custom_snapshot.is_some());

        // Switching back to 「自定义」 restores the remembered values.
        let snapshot = loaded.custom_snapshot.clone().unwrap();
        loaded.restore_custom_snapshot(&snapshot);
        loaded.background_preset = APPEARANCE_PRESET_CUSTOM;
        assert_eq!(loaded.widget_bg_r, 0.5);
        assert_eq!(loaded.widget_alpha, 0.2);
        assert!(loaded.glass_enabled);
        assert_eq!(loaded.glass_blur_radius, 33.0);
        assert_eq!(loaded.content_theme, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_custom_file_adopts_snapshot_on_load() {
        let root = temporary_root("legacy-custom");
        let path = root.join("NeatPane.personalization.json");
        std::fs::write(
            &path,
            r#"{"backgroundPreset": 9, "widgetAlpha": 0.22, "widgetBgR": 0.3,
                "glassEnabled": true, "glassBlurRadius": 31}"#,
        )
        .unwrap();
        let mut settings = PersonalizationSettings::default();
        assert!(load_personalization(&path, &mut settings, None));
        let snapshot = settings
            .custom_snapshot
            .clone()
            .expect("legacy custom values adopted");
        assert_eq!(snapshot.widget_alpha, 0.22);
        assert_eq!(snapshot.widget_bg_r, 0.3);
        assert!(snapshot.glass_enabled);
        assert_eq!(snapshot.glass_blur_radius, 31.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn widget_style_overrides_only_selected_fields() {
        let global = PersonalizationSettings::dark_preset();
        let mut style = WidgetStyle::default();
        assert!(style.is_empty());
        assert!(style.follows_global_palette());

        style.show_item_titles = Some(false);
        style.corner_radius = Some(20.0);
        let mut resolved = global.clone();
        style.apply_to(&mut resolved);
        assert!(!resolved.show_icon_titles);
        assert_eq!(resolved.corner_radius, 20.0);
        assert_eq!(resolved.widget_alpha, global.widget_alpha);
        assert_eq!(resolved.background_preset, global.background_preset);

        // Widget item titles default to visible even if the global desktop
        // switch is off; the global switch stays untouched for desktop icons.
        let mut hidden = global.clone();
        hidden.show_icon_titles = false;
        let mut resolved = hidden.clone();
        WidgetStyle::default().apply_to(&mut resolved);
        assert!(resolved.show_icon_titles);
        assert!(!hidden.show_icon_titles);
    }

    #[test]
    fn widget_style_presets_patch_copy_and_json_roundtrip() {
        let global = PersonalizationSettings::dark_preset();
        let mut style = WidgetStyle::default();
        style.apply_palette_preset(APPEARANCE_PRESET_GLASS_DARK);
        assert!(style.glass_enabled.is_some_and(|enabled| enabled));
        assert!(style.acrylic_enabled.is_some_and(|enabled| !enabled));
        assert_eq!(style.preset, Some(APPEARANCE_PRESET_GLASS_DARK));

        // Copying the style from a widget writes every field.
        let mut resolved = global.clone();
        style.apply_to(&mut resolved);
        let copied = WidgetStyle::from_resolved(&resolved);
        assert_eq!(copied.corner_radius, Some(global.corner_radius));
        assert_eq!(copied.show_item_titles, Some(true));

        // JSON round trip keeps the sparse override.
        let mut json_text = String::from("{");
        style.write_json_fields(&mut json_text);
        json_text.push('}');
        let parsed = crate::json_value::parse_json(&json_text).expect("style json");
        let parsed_style = WidgetStyle::from_json(&parsed);
        assert_eq!(parsed_style, style);

        // Patching a palette field switches the preset to custom.
        let mut patched = parsed_style;
        let alpha = crate::json_value::parse_json("{\"widgetAlpha\": 0.5}").unwrap();
        assert!(patched.apply_patch("widgetAlpha", alpha.find("widgetAlpha").unwrap()));
        assert_eq!(patched.widget_alpha, Some(0.5));
        assert_eq!(patched.preset, Some(APPEARANCE_PRESET_CUSTOM));
        assert!(patched.clear_field("widgetAlpha"));
        assert_eq!(patched.widget_alpha, None);
        patched.clear_palette();
        assert!(patched.follows_global_palette());
        assert_eq!(patched.glass_enabled, None);
        assert_eq!(patched.corner_radius, None);
        // Layout overrides survive clearing the palette.
        patched.corner_radius = Some(20.0);
        patched.apply_palette_preset(APPEARANCE_PRESET_DARK);
        assert_eq!(patched.corner_radius, Some(20.0));
        assert_eq!(patched.preset, Some(APPEARANCE_PRESET_DARK));

        // Per-widget 「隐藏名称时的行间距」 is a sparse layout override.
        let gap = crate::json_value::parse_json("{\"compactRowGapPct\": 250}").unwrap();
        assert!(patched.apply_patch("compactRowGapPct", gap.find("compactRowGapPct").unwrap()));
        assert_eq!(patched.compact_row_gap, Some(2.5));
        assert_eq!(patched.preset, Some(APPEARANCE_PRESET_DARK));
        let mut resolved = global.clone();
        resolved.compact_row_gap = 1.0;
        patched.apply_to(&mut resolved);
        assert_eq!(resolved.compact_row_gap, 2.5);
        let mut with_gap = String::from("{");
        patched.write_json_fields(&mut with_gap);
        with_gap.push('}');
        let parsed_gap = crate::json_value::parse_json(&with_gap).expect("style json");
        assert_eq!(
            WidgetStyle::from_json(&parsed_gap).compact_row_gap,
            Some(2.5)
        );
        assert_eq!(
            WidgetStyle::from_resolved(&resolved).compact_row_gap,
            Some(2.5)
        );
        assert!(patched.clear_field("compactRowGap"));
        assert_eq!(patched.compact_row_gap, None);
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
