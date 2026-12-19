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
    /// 1 px x 14 px vertical dividers inside the bar.
    pub vertical_divider_rgba: [f32; 4],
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
    /// Pressed/active tint for interactive cells.
    pub active_tint_rgba: [f32; 4],
    /// Popup/flyout surface: deliberately more opaque than the bar tint so
    /// desktop icons underneath do not ghost through the panel.
    pub popup_surface_rgba: [f32; 4],
    /// 1 px popup border (rgba(15,23,42,0.14) / rgba(255,255,255,0.14)).
    pub popup_border_rgba: [f32; 4],
    /// Restrained outer shadow tint for popup panels.
    pub popup_shadow_rgba: [f32; 4],
    /// Frosted capsule container behind grouped controls (pinned apps, telemetry, status icons).
    pub capsule_rgba: [f32; 4],
    /// 1 px capsule hairline border.
    pub capsule_border_rgba: [f32; 4],
    /// Small badge chip behind the IME indicator.
    pub badge_rgba: [f32; 4],
    pub badge_border_rgba: [f32; 4],
    /// Faint scrim layered over busy/bright wallpaper areas for readability.
    pub scrim_rgba: [f32; 4],
    /// Temporary dynamic island capsule fill (same frosted family as the bar).
    pub island_surface_rgba: [f32; 4],
    /// Solid-ish fallback surface used when the native blur backdrop is unavailable.
    pub fallback_surface_rgba: [f32; 4],
    /// Backdrop Gaussian blur radius in DIP.
    pub blur_radius: f32,
    /// Hover transition duration in milliseconds (120–180 ms).
    pub hover_ms: f32,
}

impl ThemeTokens {
    pub fn light() -> Self {
        Self {
            light: true,
            // rgba(244, 247, 251, 0.58): airy frosted glass over the composition blur.
            surface_rgba: [244.0 / 255.0, 247.0 / 255.0, 251.0 / 255.0, 0.58],
            // rgba(15, 23, 42, 0.09): very light bottom hairline.
            divider_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.09],
            // rgba(15, 23, 42, 0.10)
            vertical_divider_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.10],
            // #1E293B
            text_rgba: [30.0 / 255.0, 41.0 / 255.0, 59.0 / 255.0, 1.0],
            // rgba(30, 41, 59, 0.56)
            muted_rgba: [30.0 / 255.0, 41.0 / 255.0, 59.0 / 255.0, 0.56],
            icon_rgba: [30.0 / 255.0, 41.0 / 255.0, 59.0 / 255.0, 1.0],
            accent_rgba: [0.235, 0.412, 0.788, 0.95],
            brand_text_rgba: [30.0 / 255.0, 41.0 / 255.0, 59.0 / 255.0, 1.0],
            // rgba(15, 23, 42, 0.055)
            hover_tint_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.055],
            hover_stroke_rgba: [0.0, 0.0, 0.0, 0.0],
            active_tint_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.09],
            capsule_rgba: [1.0, 1.0, 1.0, 0.34],
            capsule_border_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.065],
            badge_rgba: [1.0, 1.0, 1.0, 0.46],
            badge_border_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.08],
            scrim_rgba: [1.0, 1.0, 1.0, 0.10],
            island_surface_rgba: [255.0 / 255.0, 255.0 / 255.0, 255.0 / 255.0, 0.44],
            fallback_surface_rgba: [244.0 / 255.0, 247.0 / 255.0, 251.0 / 255.0, 0.90],
            // rgba(244, 247, 251, 0.90): same cool-white hue as the bar, opaque enough to prevent ghosting.
            popup_surface_rgba: [244.0 / 255.0, 247.0 / 255.0, 251.0 / 255.0, 0.90],
            // rgba(15, 23, 42, 0.14)
            popup_border_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.14],
            popup_shadow_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.16],
            blur_radius: 24.0,
            hover_ms: 140.0,
        }
    }

    pub fn dark() -> Self {
        Self {
            light: false,
            // rgba(18, 22, 30, 0.68) over the DWM composition blur.
            surface_rgba: [18.0 / 255.0, 22.0 / 255.0, 30.0 / 255.0, 0.68],
            // rgba(255, 255, 255, 0.09)
            divider_rgba: [1.0, 1.0, 1.0, 0.09],
            // rgba(255, 255, 255, 0.10)
            vertical_divider_rgba: [1.0, 1.0, 1.0, 0.10],
            // #F1F5F9
            text_rgba: [241.0 / 255.0, 245.0 / 255.0, 249.0 / 255.0, 1.0],
            // rgba(241, 245, 249, 0.56)
            muted_rgba: [241.0 / 255.0, 245.0 / 255.0, 249.0 / 255.0, 0.56],
            icon_rgba: [241.0 / 255.0, 245.0 / 255.0, 249.0 / 255.0, 1.0],
            accent_rgba: [0.451, 0.608, 0.929, 0.95],
            brand_text_rgba: [241.0 / 255.0, 245.0 / 255.0, 249.0 / 255.0, 1.0],
            // rgba(255, 255, 255, 0.08)
            hover_tint_rgba: [1.0, 1.0, 1.0, 0.08],
            hover_stroke_rgba: [0.0, 0.0, 0.0, 0.0],
            active_tint_rgba: [1.0, 1.0, 1.0, 0.12],
            capsule_rgba: [1.0, 1.0, 1.0, 0.075],
            capsule_border_rgba: [1.0, 1.0, 1.0, 0.085],
            badge_rgba: [1.0, 1.0, 1.0, 0.11],
            badge_border_rgba: [1.0, 1.0, 1.0, 0.12],
            scrim_rgba: [0.0, 0.0, 0.0, 0.14],
            island_surface_rgba: [1.0, 1.0, 1.0, 0.10],
            fallback_surface_rgba: [18.0 / 255.0, 22.0 / 255.0, 30.0 / 255.0, 0.90],
            // rgba(18, 22, 30, 0.90): dark frosted popup material.
            popup_surface_rgba: [18.0 / 255.0, 22.0 / 255.0, 30.0 / 255.0, 0.90],
            // rgba(255, 255, 255, 0.14)
            popup_border_rgba: [1.0, 1.0, 1.0, 0.14],
            popup_shadow_rgba: [0.0, 0.0, 0.0, 0.36],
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
        // Light surface: rgba(244,247,251,0.58), airy translucent glass.
        assert!((light.surface_rgba[3] - 0.58).abs() < 1e-4);
        assert!(light.surface_rgba[0] < 0.97);
        assert!(light.surface_rgba[2] > light.surface_rgba[0]);
        // Dark surface: rgba(18, 22, 30, 0.68), translucent slate not pure black.
        assert!((dark.surface_rgba[0] - 18.0 / 255.0).abs() < 1e-4);
        assert!((dark.surface_rgba[1] - 22.0 / 255.0).abs() < 1e-4);
        assert!((dark.surface_rgba[2] - 30.0 / 255.0).abs() < 1e-4);
        assert!((dark.surface_rgba[3] - 0.68).abs() < 1e-4);
        // Text polarity: #1E293B on light, #F1F5F9 on dark.
        assert!((light.text_rgba[0] - 30.0 / 255.0).abs() < 1e-4);
        assert!((dark.text_rgba[0] - 241.0 / 255.0).abs() < 1e-4);
        assert!((light.muted_rgba[3] - 0.56).abs() < 1e-4);
        assert!((dark.muted_rgba[3] - 0.56).abs() < 1e-4);
        // Divider rgba(15,23,42,0.09) / rgba(255,255,255,0.09).
        assert!((light.divider_rgba[0] - 15.0 / 255.0).abs() < 1e-4);
        assert!((light.divider_rgba[3] - 0.09).abs() < 1e-4);
        assert!((dark.divider_rgba[0] - 1.0).abs() < 1e-4);
        assert!((dark.divider_rgba[3] - 0.09).abs() < 1e-4);
        // Hover tint rgba(15,23,42,0.055) / rgba(255,255,255,0.08), 140 ms.
        assert!((light.hover_tint_rgba[3] - 0.055).abs() < 1e-4);
        assert!((dark.hover_tint_rgba[3] - 0.08).abs() < 1e-4);
        assert!((light.vertical_divider_rgba[3] - 0.10).abs() < 1e-4);
        assert!((dark.vertical_divider_rgba[3] - 0.10).abs() < 1e-4);
        assert!((light.active_tint_rgba[3] - 0.09).abs() < 1e-4);
        assert!((dark.active_tint_rgba[3] - 0.12).abs() < 1e-4);
        // Grouped capsules and fallback surfaces stay restrained.
        assert!(light.capsule_rgba[3] > 0.2 && light.capsule_rgba[3] < 0.5);
        assert!(dark.capsule_rgba[3] > 0.04 && dark.capsule_rgba[3] < 0.15);
        assert!(light.fallback_surface_rgba[3] >= 0.86);
        assert!(dark.fallback_surface_rgba[3] >= 0.86);
        assert!((light.popup_surface_rgba[0] - 244.0 / 255.0).abs() < 1e-4);
        assert!((light.popup_surface_rgba[1] - 247.0 / 255.0).abs() < 1e-4);
        assert!((light.popup_surface_rgba[2] - 251.0 / 255.0).abs() < 1e-4);
        assert!((light.popup_surface_rgba[3] - 0.90).abs() < 1e-4);
        assert!((dark.popup_surface_rgba[3] - 0.90).abs() < 1e-4);
        assert!(light.island_surface_rgba[3] > 0.3 && light.island_surface_rgba[3] < 0.6);
        assert!(dark.island_surface_rgba[3] > 0.06 && dark.island_surface_rgba[3] < 0.2);
        assert!(light.popup_surface_rgba[3] > light.surface_rgba[3]);
        assert!(dark.popup_surface_rgba[3] > dark.surface_rgba[3]);
        assert!((light.popup_border_rgba[3] - 0.14).abs() < 1e-4);
        assert!((dark.popup_border_rgba[3] - 0.14).abs() < 1e-4);
        assert!((light.hover_ms - 140.0).abs() < 1e-4);
        assert!((dark.hover_ms - 140.0).abs() < 1e-4);
        assert!(light.blur_radius >= 12.0 && dark.blur_radius >= 12.0);
    }
}
