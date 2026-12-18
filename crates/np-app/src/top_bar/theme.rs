//! Theme tokens for the docked full-width Shell Bar.
//!
//! The surface is a low-alpha tint drawn on top of a real Windows composition
//! backdrop blur (`CompositionBackdropBrush` + Gaussian blur). Light tokens are
//! a cool translucent gray (never an opaque milky-white slab); dark tokens are
//! a translucent blue-charcoal that stays transparent over dark wallpapers and
//! readable over bright windows. No pure black, no saturated neon accents,
//! square edges and a single 1 px bottom divider.

use crate::top_bar::settings::{THEME_AUTO, THEME_DARK, THEME_LIGHT, THEME_SYSTEM};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeTokens {
    pub light: bool,
    /// Low-alpha tint layered over the blurred backdrop (RGBA).
    pub surface_rgba: [f32; 4],
    /// 1 px bottom divider separating the bar from windows below.
    pub divider_rgba: [f32; 4],
    /// Primary value / time text.
    pub text_rgba: [f32; 4],
    /// Weak labels and secondary text (dates, active title).
    pub muted_rgba: [f32; 4],
    /// Monochrome icon color for brand/status glyphs.
    pub icon_rgba: [f32; 4],
    /// Brand mark accent (low saturation).
    pub accent_rgba: [f32; 4],
    /// Brand wordmark color.
    pub brand_text_rgba: [f32; 4],
    /// Hover/selected micro tint behind an interactive cell.
    pub hover_tint_rgba: [f32; 4],
    /// Subtle hover outline (very low alpha).
    pub hover_stroke_rgba: [f32; 4],
    /// Backdrop Gaussian blur radius in DIP.
    pub blur_radius: f32,
    /// Hover transition duration in milliseconds (120–180 ms).
    pub hover_ms: f32,
}

impl ThemeTokens {
    pub fn light() -> Self {
        Self {
            light: true,
            // Cool light gray #E8ECF2 at 44% — tint only, blur does the work.
            surface_rgba: [0.910, 0.925, 0.950, 0.44],
            divider_rgba: [0.0, 0.0, 0.0, 0.08],
            text_rgba: [0.078, 0.102, 0.141, 0.96],
            muted_rgba: [0.325, 0.369, 0.435, 0.92],
            icon_rgba: [0.196, 0.235, 0.306, 0.90],
            accent_rgba: [0.235, 0.412, 0.788, 0.95],
            brand_text_rgba: [0.118, 0.157, 0.220, 0.92],
            hover_tint_rgba: [0.055, 0.086, 0.153, 0.09],
            hover_stroke_rgba: [0.055, 0.086, 0.153, 0.10],
            blur_radius: 24.0,
            hover_ms: 140.0,
        }
    }

    pub fn dark() -> Self {
        Self {
            light: false,
            // Deep blue-charcoal #161B23 at 62% over the blurred backdrop.
            surface_rgba: [0.086, 0.106, 0.137, 0.62],
            divider_rgba: [1.0, 1.0, 1.0, 0.08],
            text_rgba: [0.929, 0.945, 0.965, 0.97],
            muted_rgba: [0.635, 0.678, 0.737, 0.92],
            icon_rgba: [0.855, 0.886, 0.937, 0.90],
            accent_rgba: [0.451, 0.608, 0.929, 0.95],
            brand_text_rgba: [0.878, 0.902, 0.937, 0.92],
            hover_tint_rgba: [1.0, 1.0, 1.0, 0.10],
            hover_stroke_rgba: [1.0, 1.0, 1.0, 0.12],
            blur_radius: 24.0,
            hover_ms: 140.0,
        }
    }
}

/// Resolves the effective theme from the setting string.
///
/// - `light` / `dark`: manual lock.
/// - `system`: follows `AppsUseLightTheme`.
/// - `auto`: stays Light only while both the wallpaper top strip is bright and
///   `AppsUseLightTheme` is on; a dark wallpaper (`Dark 模式（暗壁纸/深色系统）`)
///   or dark system switches to Dark. Falls back to `AppsUseLightTheme` when
///   the wallpaper cannot be sampled.
/// - legacy `followPersonalization`: keeps the old app-theme follow behavior.
pub fn resolve_theme(
    setting: &str,
    follow_personalization_light: bool,
    system_light: bool,
    wallpaper_light: Option<bool>,
) -> ThemeTokens {
    let light = match setting {
        THEME_LIGHT => true,
        THEME_DARK => false,
        THEME_SYSTEM => system_light,
        THEME_AUTO => wallpaper_light.map_or(system_light, |bright| bright && system_light),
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
        assert!(resolve_theme(THEME_LIGHT, false, false, Some(false)).light);
        assert!(!resolve_theme(THEME_DARK, true, true, Some(true)).light);
        assert!(resolve_theme(THEME_SYSTEM, false, true, Some(false)).light);
        assert!(!resolve_theme(THEME_SYSTEM, true, false, Some(true)).light);
        // Auto: Light only when the wallpaper strip is bright AND the system is
        // light; either a dark wallpaper or a dark system selects Dark.
        assert!(resolve_theme(THEME_AUTO, false, true, Some(true)).light);
        assert!(!resolve_theme(THEME_AUTO, false, false, Some(true)).light);
        assert!(!resolve_theme(THEME_AUTO, true, true, Some(false)).light);
        // Wallpaper unavailable: fall back to the system setting.
        assert!(resolve_theme(THEME_AUTO, false, true, None).light);
        assert!(!resolve_theme(THEME_AUTO, true, false, None).light);
        assert!(resolve_theme(THEME_FOLLOW_PERSONALIZATION, true, false, None).light);
        assert!(!resolve_theme(THEME_FOLLOW_PERSONALIZATION, false, true, None).light);
    }

    #[test]
    fn tokens_are_low_alpha_tints_without_milky_white_or_pure_black() {
        let light = ThemeTokens::light();
        let dark = ThemeTokens::dark();
        // Light must stay a translucent cool gray, never a white slab.
        assert!(light.surface_rgba[3] >= 0.35 && light.surface_rgba[3] <= 0.55);
        assert!(light.surface_rgba[0] < 0.95);
        assert!(light.surface_rgba[2] >= light.surface_rgba[0]);
        // Dark is translucent slate, not pure black and not opaque.
        assert!(dark.surface_rgba[0] > 0.05 && dark.surface_rgba[0] < 0.15);
        assert!(dark.surface_rgba[3] >= 0.5 && dark.surface_rgba[3] <= 0.75);
        // Text polarity is high contrast for each theme.
        assert!(light.text_rgba[0] < 0.2);
        assert!(dark.text_rgba[0] > 0.85);
        assert!(light.divider_rgba == [0.0, 0.0, 0.0, 0.08]);
        assert!(dark.divider_rgba == [1.0, 1.0, 1.0, 0.08]);
        assert!(light.hover_ms >= 120.0 && light.hover_ms <= 180.0);
        assert!(light.blur_radius >= 12.0 && dark.blur_radius >= 12.0);
    }
}
