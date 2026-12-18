//! Theme tokens for the top status bar: low-saturation frosted light surface
//! and a matching dark variant. No pure black blocks or neon accents.

use crate::top_bar::settings::{THEME_DARK, THEME_LIGHT, THEME_SYSTEM};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeTokens {
    pub light: bool,
    pub surface_rgba: [f32; 4],
    pub stroke_rgba: [f32; 4],
    pub text_rgba: [f32; 4],
    pub muted_rgba: [f32; 4],
    pub accent_rgba: [f32; 4],
    pub brand_text_rgba: [f32; 4],
    pub hover_tint_rgba: [f32; 4],
    pub hover_stroke_rgba: [f32; 4],
    pub shadow_rgba: [f32; 4],
    pub hover_ms: f32,
}

impl ThemeTokens {
    pub fn light() -> Self {
        Self {
            light: true,
            // Soft cool-white frosted glass.
            surface_rgba: [0.965, 0.975, 0.992, 0.78],
            stroke_rgba: [1.0, 1.0, 1.0, 0.78],
            text_rgba: [0.118, 0.153, 0.208, 0.94],
            muted_rgba: [0.42, 0.47, 0.54, 0.92],
            accent_rgba: [0.298, 0.463, 0.867, 0.95],
            brand_text_rgba: [0.20, 0.25, 0.34, 0.88],
            hover_tint_rgba: [0.14, 0.24, 0.42, 0.12],
            hover_stroke_rgba: [1.0, 1.0, 1.0, 0.85],
            shadow_rgba: [0.07, 0.11, 0.19, 0.20],
            hover_ms: 140.0,
        }
    }

    pub fn dark() -> Self {
        Self {
            light: false,
            // Translucent slate instead of pure black.
            surface_rgba: [0.110, 0.125, 0.153, 0.80],
            stroke_rgba: [1.0, 1.0, 1.0, 0.10],
            text_rgba: [0.91, 0.925, 0.95, 0.94],
            muted_rgba: [0.61, 0.65, 0.71, 0.92],
            accent_rgba: [0.49, 0.62, 0.94, 0.95],
            brand_text_rgba: [0.82, 0.85, 0.90, 0.88],
            hover_tint_rgba: [1.0, 1.0, 1.0, 0.12],
            hover_stroke_rgba: [1.0, 1.0, 1.0, 0.22],
            shadow_rgba: [0.0, 0.0, 0.0, 0.30],
            hover_ms: 140.0,
        }
    }
}

/// Resolves the effective theme from the setting string.
///
/// `follow_personalization_light` is the app content theme; `system_light` is
/// the Windows `AppsUseLightTheme` value used by the `system` option.
pub fn resolve_theme(setting: &str, follow_personalization_light: bool, system_light: bool) -> ThemeTokens {
    let light = match setting {
        THEME_LIGHT => true,
        THEME_DARK => false,
        THEME_SYSTEM => system_light,
        _ => follow_personalization_light,
    };
    if light {
        ThemeTokens::light()
    } else {
        ThemeTokens::dark()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::top_bar::settings::THEME_FOLLOW_PERSONALIZATION;

    #[test]
    fn theme_resolution_modes() {
        assert!(resolve_theme(THEME_LIGHT, false, false).light);
        assert!(!resolve_theme(THEME_DARK, true, true).light);
        assert!(resolve_theme(THEME_SYSTEM, false, true).light);
        assert!(!resolve_theme(THEME_SYSTEM, true, false).light);
        assert!(resolve_theme(THEME_FOLLOW_PERSONALIZATION, true, false).light);
        assert!(!resolve_theme(THEME_FOLLOW_PERSONALIZATION, false, true).light);
    }

    #[test]
    fn tokens_avoid_pure_black_and_neon() {
        let dark = ThemeTokens::dark();
        assert!(dark.surface_rgba[0] > 0.05 && dark.surface_rgba[1] > 0.05 && dark.surface_rgba[2] > 0.05);
        let light = ThemeTokens::light();
        assert!(light.surface_rgba[3] < 0.95 && light.surface_rgba[3] > 0.5);
        assert!(dark.surface_rgba[3] < 0.95 && dark.surface_rgba[3] > 0.5);
    }
}
