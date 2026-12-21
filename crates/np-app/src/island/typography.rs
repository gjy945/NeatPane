//! Typography tokens and adaptive text readability for the Dynamic Island.
//!
//! Windows 11 ships Segoe UI Variable; older systems keep Segoe UI. The
//! resolved family is chosen once when the island formats are created, while
//! sizes/weights and the adaptive text shadow live here as pure data so they
//! can be unit-tested without DirectWrite. The shadow strengthens on
//! translucent/blurred materials (where a bright wallpaper can bleed through
//! the glass) and almost disappears on the opaque solid preset.

use windows::core::PCWSTR;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows_core::BOOL;

use crate::island::settings::{MATERIAL_FROSTED, MATERIAL_SOLID};

/// Display stack for titles / large values: prefers the Variable display cut.
pub const DISPLAY_FONT_FAMILIES: &[&str] = &[
    "Segoe UI Variable Display",
    "Segoe UI Variable Text",
    "Segoe UI",
];

/// UI stack for detail text, actions and numeric values.
pub const UI_FONT_FAMILIES: &[&str] = &[
    "Segoe UI Variable Text",
    "Segoe UI Variable Small",
    "Segoe UI",
];

/// Icon font used for the small symbol glyphs.
pub const GLYPH_FONT_FAMILIES: &[&str] = &["Segoe Fluent Icons", "Segoe MDL2 Assets"];

pub const TITLE_SIZE_DIP: f32 = 13.0;
pub const TITLE_LARGE_SIZE_DIP: f32 = 14.0;
pub const DETAIL_SIZE_DIP: f32 = 10.5;
pub const GLYPH_SIZE_DIP: f32 = 14.0;
pub const VALUE_SIZE_DIP: f32 = 12.0;
pub const ACTION_SIZE_DIP: f32 = 11.5;

/// Picks the first family reported as installed; callers pass a probe that
/// checks the DirectWrite system font collection. Falls back to the last entry.
pub fn pick_font_family<'a>(
    candidates: &[&'a str],
    is_available: impl Fn(&str) -> bool,
) -> &'a str {
    candidates
        .iter()
        .copied()
        .find(|family| is_available(family))
        .or_else(|| candidates.last().copied())
        .unwrap_or("Segoe UI")
}

/// Resolves the first installed family from `candidates` using DirectWrite.
pub fn resolve_font_family(factory: &IDWriteFactory, candidates: &[&'static str]) -> &'static str {
    let mut collection = None;
    // SAFETY: COM call on a live factory; `collection` is a valid out pointer.
    if unsafe { factory.GetSystemFontCollection(&mut collection, false) }.is_err() {
        return candidates.last().copied().unwrap_or("Segoe UI");
    }
    let Some(collection) = collection else {
        return candidates.last().copied().unwrap_or("Segoe UI");
    };
    pick_font_family(candidates, |family| {
        let wide: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
        let mut index = 0u32;
        let mut exists = BOOL(0);
        // SAFETY: NUL-terminated wide string and valid out pointers.
        unsafe {
            collection
                .FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists)
                .is_ok()
                && exists.as_bool()
        }
    })
}

/// Adaptive halo drawn under island text, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IslandTextShadow {
    pub dx_px: i32,
    pub dy_px: i32,
    pub alpha: f32,
}

impl IslandTextShadow {
    pub const NONE: Self = Self {
        dx_px: 0,
        dy_px: 0,
        alpha: 0.0,
    };
}

/// Computes the text shadow for a material / blur state. The solid preset has
/// an opaque dark shell and therefore barely needs a shadow; translucent
/// materials get a stronger, slightly offset halo so white text stays crisp
/// over bright wallpapers.
pub fn island_text_shadow(
    material: &str,
    uses_blur: bool,
    blur_active: bool,
    text_alpha: f32,
    dpi: u32,
) -> IslandTextShadow {
    let text_alpha = text_alpha.clamp(0.0, 1.0);
    if text_alpha < 0.12 {
        return IslandTextShadow::NONE;
    }
    let strength = match material {
        MATERIAL_SOLID => 0.16,
        MATERIAL_FROSTED => {
            if blur_active && uses_blur {
                0.28
            } else {
                0.22
            }
        }
        _ => {
            if blur_active && uses_blur {
                0.34
            } else {
                0.26
            }
        }
    };
    let scale = dpi.max(96) as f32 / 96.0;
    let dy_px = (scale.round() as i32).max(1);
    IslandTextShadow {
        dx_px: 0,
        dy_px,
        alpha: (strength * text_alpha).clamp(0.0, 0.50),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::settings::{MATERIAL_FROSTED, MATERIAL_GLASS, MATERIAL_SOLID};

    #[test]
    fn family_picker_uses_first_available_and_falls_back() {
        assert_eq!(
            pick_font_family(UI_FONT_FAMILIES, |family| family
                == "Segoe UI Variable Text"),
            "Segoe UI Variable Text"
        );
        assert_eq!(pick_font_family(UI_FONT_FAMILIES, |_| false), "Segoe UI");
        assert_eq!(pick_font_family(&[], |_| true), "Segoe UI");
    }

    #[test]
    fn text_shadow_is_stronger_on_translucent_materials() {
        let glass = island_text_shadow(MATERIAL_GLASS, true, true, 1.0, 96);
        let frosted = island_text_shadow(MATERIAL_FROSTED, true, true, 1.0, 96);
        let solid = island_text_shadow(MATERIAL_SOLID, false, false, 1.0, 96);
        assert!(glass.alpha > frosted.alpha);
        assert!(frosted.alpha > solid.alpha);
        assert!(solid.alpha > 0.0);
        assert_eq!(glass.dy_px, 1);
        // HiDPI scales the shadow offset to 2 physical pixels.
        let hidpi = island_text_shadow(MATERIAL_GLASS, true, true, 1.0, 144);
        assert_eq!(hidpi.dy_px, 2);
    }

    #[test]
    fn text_shadow_scales_with_text_alpha_and_vanishes_when_hidden() {
        let full = island_text_shadow(MATERIAL_GLASS, true, true, 1.0, 96);
        let muted = island_text_shadow(MATERIAL_GLASS, true, true, 0.5, 96);
        assert!(muted.alpha < full.alpha);
        assert_eq!(
            island_text_shadow(MATERIAL_GLASS, true, true, 0.05, 96),
            IslandTextShadow::NONE
        );
        // Without blur the glass shadow is slightly softer.
        let opaque = island_text_shadow(MATERIAL_GLASS, true, false, 1.0, 96);
        assert!(opaque.alpha < full.alpha);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn typography_scale_keeps_clear_hierarchy() {
        assert!(TITLE_LARGE_SIZE_DIP > TITLE_SIZE_DIP);
        assert!(TITLE_SIZE_DIP > VALUE_SIZE_DIP);
        assert!(VALUE_SIZE_DIP > DETAIL_SIZE_DIP);
        assert!(ACTION_SIZE_DIP > DETAIL_SIZE_DIP);
        assert!(DETAIL_SIZE_DIP >= 10.5);
    }
}
