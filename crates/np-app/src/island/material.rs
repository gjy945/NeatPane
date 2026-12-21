//! Surface material presets for the Dynamic Island.
//!
//! The island keeps a single dark-polarity foreground palette so white/cyan
//! text stays readable on every wallpaper. Materials only change how the shell
//! body is composited: a translucent blue glass (default), a warmer frosted
//! smoked glass, or an opaque solid shell. The numbers here are consumed by
//! `draw_island_shell` so every layer (base, highlight, rim, sheen) follows
//! the same preset.

use crate::island::settings::{MATERIAL_FROSTED, MATERIAL_GLASS, MATERIAL_SOLID};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IslandMaterialPalette {
    /// Top gradient stop of the glass base.
    pub top: [f32; 3],
    /// Middle gradient stop of the glass base.
    pub middle: [f32; 3],
    /// Bottom gradient stop of the glass base.
    pub bottom: [f32; 3],
    /// Base opacity when the composition blur backdrop is active.
    pub base_alpha_blur: f32,
    /// Base opacity when blur is unavailable or disabled.
    pub base_alpha_opaque: f32,
    /// Top edge highlight color.
    pub highlight_rgb: [f32; 3],
    /// Top edge highlight strength at the top of the shell.
    pub highlight_alpha: f32,
    /// Multiplier for the accent rim opacity.
    pub rim_strength: f32,
    /// Multiplier for the accent rim stroke width.
    pub rim_thickness: f32,
    /// Multiplier for the diagonal moving sheen.
    pub sheen_scale: f32,
    /// How strongly the rim accent reacts to the moving flow highlight.
    pub flow_affinity: f32,
    /// Whether this material benefits from the native blur backdrop.
    pub uses_blur: bool,
}

impl IslandMaterialPalette {
    /// Resolves a persisted setting string, falling back to glass.
    #[must_use]
    pub fn for_setting(setting: &str) -> Self {
        match setting {
            MATERIAL_FROSTED => Self::frosted(),
            MATERIAL_SOLID => Self::solid(),
            MATERIAL_GLASS => Self::glass(),
            _ => Self::glass(),
        }
    }

    /// Refined liquid-glass surface: neutral blue-charcoal body with a cool
    /// top highlight and a restrained steel rim (no saturated neon outline).
    #[must_use]
    pub const fn glass() -> Self {
        Self {
            top: [0.105, 0.130, 0.175],
            middle: [0.058, 0.074, 0.104],
            bottom: [0.026, 0.034, 0.050],
            base_alpha_blur: 0.62,
            base_alpha_opaque: 0.88,
            highlight_rgb: [0.90, 0.96, 1.0],
            highlight_alpha: 0.120,
            rim_strength: 0.72,
            rim_thickness: 0.85,
            sheen_scale: 0.80,
            flow_affinity: 0.35,
            uses_blur: true,
        }
    }

    /// Warm frosted smoked glass: dimmer rim, softer sheen, denser body.
    #[must_use]
    pub const fn frosted() -> Self {
        Self {
            top: [0.155, 0.148, 0.150],
            middle: [0.105, 0.099, 0.102],
            bottom: [0.058, 0.056, 0.060],
            base_alpha_blur: 0.72,
            base_alpha_opaque: 0.92,
            highlight_rgb: [1.0, 0.97, 0.92],
            highlight_alpha: 0.100,
            rim_strength: 0.45,
            rim_thickness: 0.75,
            sheen_scale: 0.40,
            flow_affinity: 0.25,
            uses_blur: true,
        }
    }

    /// Opaque near-black shell with minimal rim/sheen, no blur backdrop.
    #[must_use]
    pub const fn solid() -> Self {
        Self {
            top: [0.060, 0.062, 0.068],
            middle: [0.039, 0.040, 0.046],
            bottom: [0.018, 0.019, 0.024],
            base_alpha_blur: 0.98,
            base_alpha_opaque: 0.98,
            highlight_rgb: [0.94, 0.96, 1.0],
            highlight_alpha: 0.065,
            rim_strength: 0.30,
            rim_thickness: 0.60,
            sheen_scale: 0.12,
            flow_affinity: 0.0,
            uses_blur: false,
        }
    }

    /// Base opacity for the current blur availability.
    #[must_use]
    pub fn base_alpha(&self, blur_active: bool) -> f32 {
        if blur_active && self.uses_blur {
            self.base_alpha_blur
        } else {
            self.base_alpha_opaque
        }
    }
}

impl Default for IslandMaterialPalette {
    fn default() -> Self {
        Self::glass()
    }
}

/// Dual-theme liquid-glass palette (single source of truth for the island
/// shell). Both themes use the exact neutral glass colors requested for the
/// native, restrained look; state opacities are applied by
/// [`IslandGlassPalette::resolved`] instead of scattering per-layer RGBA.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IslandGlassPalette {
    pub light: bool,
    /// Resting glass fill `rgba(...)`.
    pub base_rgba: [f32; 4],
    /// Hover glass fill.
    pub hover_rgba: [f32; 4],
    /// Pressed glass fill.
    pub press_rgba: [f32; 4],
    /// Hairline border.
    pub border_rgba: [f32; 4],
    /// Resting outer shadow.
    pub shadow_rgba: [f32; 4],
    /// Expanded card outer shadow.
    pub shadow_expanded_rgba: [f32; 4],
    /// Opaque-ish fallback fill when composition blur is unavailable.
    pub fallback_rgba: [f32; 4],
    /// Top inner highlight.
    pub highlight_rgba: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedGlassPalette {
    pub light: bool,
    pub base_rgba: [f32; 4],
    pub border_rgba: [f32; 4],
    pub shadow_rgba: [f32; 4],
    pub highlight_rgba: [f32; 4],
}

impl IslandGlassPalette {
    pub const fn dark() -> Self {
        Self {
            light: false,
            base_rgba: [24.0 / 255.0, 28.0 / 255.0, 36.0 / 255.0, 0.78],
            hover_rgba: [24.0 / 255.0, 28.0 / 255.0, 36.0 / 255.0, 0.84],
            press_rgba: [24.0 / 255.0, 28.0 / 255.0, 36.0 / 255.0, 0.88],
            border_rgba: [1.0, 1.0, 1.0, 0.14],
            shadow_rgba: [0.0, 0.0, 0.0, 0.28],
            shadow_expanded_rgba: [0.0, 0.0, 0.0, 0.34],
            fallback_rgba: [24.0 / 255.0, 28.0 / 255.0, 36.0 / 255.0, 0.92],
            highlight_rgba: [0.90, 0.95, 1.0, 0.12],
        }
    }

    pub const fn light() -> Self {
        Self {
            light: true,
            base_rgba: [246.0 / 255.0, 248.0 / 255.0, 252.0 / 255.0, 0.82],
            hover_rgba: [246.0 / 255.0, 248.0 / 255.0, 252.0 / 255.0, 0.90],
            press_rgba: [246.0 / 255.0, 248.0 / 255.0, 252.0 / 255.0, 0.92],
            border_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.12],
            shadow_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.12],
            shadow_expanded_rgba: [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.16],
            fallback_rgba: [246.0 / 255.0, 248.0 / 255.0, 252.0 / 255.0, 0.95],
            highlight_rgba: [1.0, 1.0, 1.0, 0.42],
        }
    }

    pub const fn for_theme(light: bool) -> Self {
        if light {
            Self::light()
        } else {
            Self::dark()
        }
    }

    /// Resolves stateful fill opacity and fallback alpha. Hover/press only
    /// change opacity; the shell geometry and content width never inflate.
    pub fn resolved(
        &self,
        hover_mix: f32,
        press_mix: f32,
        blur_active: bool,
    ) -> ResolvedGlassPalette {
        let hover = hover_mix.clamp(0.0, 1.0);
        let press = press_mix.clamp(0.0, 1.0);
        let mut base = self.base_rgba;
        for i in 0..4 {
            let after_hover = base[i] + (self.hover_rgba[i] - base[i]) * hover;
            base[i] = after_hover + (self.press_rgba[i] - after_hover) * press;
        }
        if !blur_active {
            base = self.fallback_rgba;
        }
        let shadow = self.shadow_rgba;
        ResolvedGlassPalette {
            light: self.light,
            base_rgba: base,
            border_rgba: self.border_rgba,
            shadow_rgba: shadow,
            highlight_rgba: self.highlight_rgba,
        }
    }

    /// Resolves glass fill with a continuous blur->fallback blend. The
    /// renderer keeps `fallback_mix` animated (0 = live blur base, 1 = opaque
    /// fallback) so switching blur availability cannot jump the shell alpha.
    pub fn resolved_with_fallback(
        &self,
        hover_mix: f32,
        press_mix: f32,
        fallback_mix: f32,
    ) -> ResolvedGlassPalette {
        let mut out = self.resolved(hover_mix, press_mix, true);
        let t = fallback_mix.clamp(0.0, 1.0);
        for i in 0..4 {
            out.base_rgba[i] += (self.fallback_rgba[i] - out.base_rgba[i]) * t;
        }
        out
    }

    pub fn shadow_for_expanded(&self, expanded: bool) -> [f32; 4] {
        if expanded {
            self.shadow_expanded_rgba
        } else {
            self.shadow_rgba
        }
    }

    /// Continuous shadow blend used by the renderer so expanding/collapsing
    /// never pops the contact shadow at a halfway threshold.
    pub fn shadow_for_mix(&self, expanded_mix: f32) -> [f32; 4] {
        let t = expanded_mix.clamp(0.0, 1.0);
        let mut out = [0.0_f32; 4];
        for i in 0..4 {
            out[i] = self.shadow_rgba[i] + (self.shadow_expanded_rgba[i] - self.shadow_rgba[i]) * t;
        }
        out
    }
}

/// Applies a material preset's sheen/rim flavor on top of the dual-theme
/// glass palette without changing the SSOT base/border/shadow colors.
pub fn material_sheen_scale(setting: &str) -> f32 {
    IslandMaterialPalette::for_setting(setting).sheen_scale
}

pub fn material_uses_blur(setting: &str) -> bool {
    IslandMaterialPalette::for_setting(setting).uses_blur
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_material_falls_back_to_glass() {
        assert_eq!(
            IslandMaterialPalette::for_setting("unknown"),
            IslandMaterialPalette::glass()
        );
        assert_eq!(
            IslandMaterialPalette::for_setting(MATERIAL_GLASS),
            IslandMaterialPalette::glass()
        );
    }

    #[test]
    fn presets_are_visually_distinct_and_dark_enough_for_white_text() {
        let glass = IslandMaterialPalette::glass();
        let frosted = IslandMaterialPalette::frosted();
        let solid = IslandMaterialPalette::solid();
        assert_eq!(
            IslandMaterialPalette::for_setting(MATERIAL_FROSTED),
            frosted
        );
        assert_eq!(IslandMaterialPalette::for_setting(MATERIAL_SOLID), solid);
        assert_ne!(glass, frosted);
        assert_ne!(glass, solid);
        assert_ne!(frosted, solid);
        assert!(glass.uses_blur && frosted.uses_blur && !solid.uses_blur);
        assert!(solid.base_alpha(false) >= 0.95);
        // Every preset stays dark enough for the island's white text.
        for palette in [glass, frosted, solid] {
            for rgb in [palette.top, palette.middle, palette.bottom] {
                let luminance = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                assert!(luminance < 0.22, "material body too bright: {rgb:?}");
            }
        }
        assert!(frosted.rim_strength < glass.rim_strength);
        assert!(solid.rim_strength < frosted.rim_strength);
    }

    #[test]
    fn glass_preset_is_refined_liquid_glass_and_keeps_blur_translucency() {
        let glass = IslandMaterialPalette::glass();
        assert_eq!(glass.top, [0.105, 0.130, 0.175]);
        assert_eq!(glass.middle, [0.058, 0.074, 0.104]);
        assert_eq!(glass.bottom, [0.026, 0.034, 0.050]);
        assert!((glass.base_alpha_blur - 0.62).abs() < 1e-6);
        assert!((glass.base_alpha_opaque - 0.88).abs() < 1e-6);
        assert!((glass.highlight_alpha - 0.120).abs() < 1e-6);
        assert!((glass.base_alpha(true) - 0.62).abs() < 1e-6);
        assert!((glass.base_alpha(false) - 0.88).abs() < 1e-6);
    }

    #[test]
    fn dual_theme_glass_palette_ssot_matches_spec_and_fallback() {
        let dark = IslandGlassPalette::dark();
        assert_eq!(
            dark.base_rgba,
            [24.0 / 255.0, 28.0 / 255.0, 36.0 / 255.0, 0.78]
        );
        assert_eq!(dark.hover_rgba[3], 0.84);
        assert_eq!(dark.press_rgba[3], 0.88);
        assert_eq!(dark.border_rgba, [1.0, 1.0, 1.0, 0.14]);
        assert_eq!(dark.shadow_rgba[3], 0.28);
        assert_eq!(dark.shadow_expanded_rgba[3], 0.34);
        assert_eq!(dark.fallback_rgba[3], 0.92);

        let light = IslandGlassPalette::light();
        assert_eq!(
            light.base_rgba,
            [246.0 / 255.0, 248.0 / 255.0, 252.0 / 255.0, 0.82]
        );
        assert_eq!(light.hover_rgba[3], 0.90);
        assert_eq!(light.press_rgba[3], 0.92);
        assert_eq!(
            light.border_rgba,
            [15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.12]
        );
        assert_eq!(light.shadow_rgba[3], 0.12);
        assert_eq!(light.shadow_expanded_rgba[3], 0.16);
        assert_eq!(light.fallback_rgba[3], 0.95);

        // State opacity interpolation and fallback override.
        let hover = light.resolved(1.0, 0.0, true);
        assert!((hover.base_rgba[3] - 0.90).abs() < 1e-6);
        let press = dark.resolved(1.0, 1.0, true);
        assert!((press.base_rgba[3] - 0.88).abs() < 1e-6);
        let fallback = dark.resolved(0.0, 0.0, false);
        assert!((fallback.base_rgba[3] - 0.92).abs() < 1e-6);
        // Continuous blur->fallback mix stays between the two endpoints for
        // both themes (no brightness step when blur availability changes).
        for palette in [dark, light] {
            let live = palette.resolved_with_fallback(0.0, 0.0, 0.0);
            let mid = palette.resolved_with_fallback(0.0, 0.0, 0.5);
            let opaque = palette.resolved_with_fallback(0.0, 0.0, 1.0);
            assert_eq!(live, palette.resolved(0.0, 0.0, true));
            assert_eq!(opaque, palette.resolved(0.0, 0.0, false));
            assert!(
                (mid.base_rgba[3] - (live.base_rgba[3] + opaque.base_rgba[3]) * 0.5).abs() < 1e-6
            );
        }
        let light_fallback = light.resolved(0.0, 0.0, false);
        assert!((light_fallback.base_rgba[3] - 0.95).abs() < 1e-6);
        assert_eq!(
            IslandGlassPalette::for_theme(true),
            IslandGlassPalette::light()
        );
        assert_eq!(
            IslandGlassPalette::for_theme(false),
            IslandGlassPalette::dark()
        );
    }
}
