//! DWM material attributes shared by the Shell Bar and its popups.
//!
//! The actual backdrop blur comes from the Windows composition
//! `CompositionBackdropBrush` (Gaussian blur of the desktop content behind the
//! bar, see `DesktopBackdropCompositor`); these DWM attributes keep the
//! window's system polarity, square corners and frame behaviour in sync with
//! the active token set.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWA_COLOR_NONE,
};

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWCP_DONOTROUND: i32 = 1;

/// Applies theme-synchronised DWM attributes to a top-level window. Called
/// for the bar itself and for every popup owned by the bar (calendar, launcher,
/// telemetry flyout) so their materials switch together with the bar.
pub fn apply_material_attributes(hwnd: HWND, light: bool) {
    if hwnd.0.is_null() {
        return;
    }
    let dark_mode: i32 = if light { 0 } else { 1 };
    let corner = DWMWCP_DONOTROUND;
    let border_color = DWMWA_COLOR_NONE;
    let transitions_disabled = windows::core::BOOL::from(true);
    // SAFETY: all attribute buffers live for the duration of each call.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_USE_IMMERSIVE_DARK_MODE as i32),
            (&raw const dark_mode).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const border_color).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const transitions_disabled).cast(),
            std::mem::size_of::<windows::core::BOOL>() as u32,
        );
    }
}

/// Material policy for popups owned by the Shell Bar. Popups use the same
/// light/dark decision as the bar and a square, borderless frame so flyouts
/// line up flush with the docked bar. Kept as a single entry point so a later
/// popup never drifts from the bar's polarity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupMaterial {
    pub light: bool,
    pub surface_rgba: [f32; 4],
    pub divider_rgba: [f32; 4],
    pub text_rgba: [f32; 4],
    pub muted_rgba: [f32; 4],
    pub blur_radius: f32,
}

impl PopupMaterial {
    pub fn from_tokens(tokens: &crate::top_bar::theme::ThemeTokens) -> Self {
        Self {
            light: tokens.light,
            surface_rgba: tokens.surface_rgba,
            divider_rgba: tokens.divider_rgba,
            text_rgba: tokens.text_rgba,
            muted_rgba: tokens.muted_rgba,
            blur_radius: tokens.blur_radius,
        }
    }

    pub fn apply_to_window(&self, hwnd: HWND) {
        apply_material_attributes(hwnd, self.light);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_material_tracks_bar_tokens() {
        let light = crate::top_bar::theme::ThemeTokens::light();
        let dark = crate::top_bar::theme::ThemeTokens::dark();
        let light_popup = PopupMaterial::from_tokens(&light);
        let dark_popup = PopupMaterial::from_tokens(&dark);
        assert!(light_popup.light && !dark_popup.light);
        assert_eq!(light_popup.surface_rgba, light.surface_rgba);
        assert_eq!(dark_popup.divider_rgba, dark.divider_rgba);
        assert!(light_popup.blur_radius >= 12.0);
    }
}
