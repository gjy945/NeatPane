//! Theme tokens for the docked full-width Shell Bar.
//!
//! Light: translucent frosted cool-white surface. Dark: translucent slate.
//! No pure black, no saturated neon accents, square edges and a single 1 px
//! bottom divider instead of floating shadows.

use crate::top_bar::settings::{THEME_DARK, THEME_LIGHT, THEME_SYSTEM};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeTokens {
    pub light: bool,
    /// Full-width bar background (RGBA, premultiplied by Direct2D at draw).
    pub surface_rgba: [f32; 4],
    /// 1 px bottom divider separating the bar from windows below.
    pub divider_rgba: [f32; 4],
    /// Primary value / time text.
    pub text_rgba: [f32; 4],
    /// Weak labels and secondary text (dates, active title).
    pub muted_rgba: [f32; 4],
    /// Brand mark accent (low saturation).
    pub accent_rgba: [f32; 4],
    /// Brand wordmark color.
    pub brand_text_rgba: [f32; 4],
    /// Hover/selected micro tint behind an interactive cell.
    pub hover_tint_rgba: [f32; 4],
    /// Subtle hover outline (very low alpha).
    pub hover_stroke_rgba: [f32; 4],
    /// Hover transition duration in milliseconds (120–180 ms).
    pub hover_ms: f32,
}

impl ThemeTokens {
    pub fn light() -> Self {
        Self {
            light: true,
            surface_rgba: [0.965, 0.972, 0.988, 0.80],
            divider_rgba: [0.06, 0.09, 0.16, 0.14],
            text_rgba: [0.110, 0.145, 0.200, 0.95],
            muted_rgba: [0.395, 0.445, 0.515, 0.92],
            accent_rgba: [0.298, 0.463, 0.867, 0.95],
            brand_text_rgba: [0.185, 0.235, 0.320, 0.90],
            hover_tint_rgba: [0.10, 0.16, 0.28, 0.08],
            hover_stroke_rgba: [0.10, 0.16, 0.28, 0.10],
            hover_ms: 140.0,
        }
    }

    pub fn dark() -> Self {
        Self {
            light: false,
            surface_rgba: [0.095, 0.105, 0.128, 0.86],
            divider_rgba: [1.0, 1.0, 1.0, 0.09],
            text_rgba: [0.915, 0.930, 0.955, 0.95],
            muted_rgba: [0.610, 0.655, 0.720, 0.92],
            accent_rgba: [0.490, 0.620, 0.940, 0.95],
            brand_text_rgba: [0.820, 0.855, 0.905, 0.90],
            hover_tint_rgba: [1.0, 1.0, 1.0, 0.09],
            hover_stroke_rgba: [1.0, 1.0, 1.0, 0.12],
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
        assert!(light.hover_ms >= 120.0 && light.hover_ms <= 180.0);
        assert!(dark.divider_rgba[3] > 0.0 && dark.divider_rgba[3] < 0.3);
    }
}
