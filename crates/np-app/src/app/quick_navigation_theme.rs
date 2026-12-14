//! Port of the legacy `src/app/quick_navigation_theme.h`.
//!
//! Colors shared by quick-navigation rendering and desktop label rendering.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuickNavTheme {
    // GDI COLORREF values (`RGB(r, g, b)`).
    pub window_bg: u32,
    pub window_border: u32,
    pub search_bg: u32,
    pub search_border: u32,
    pub search_edit_bg: u32,
    pub tab_active_fill: u32,
    pub tab_active_stroke: u32,
    pub tab_hover_fill: u32,
    pub tab_hover_stroke: u32,
    pub tab_default_fill: u32,
    pub tab_default_stroke: u32,
    pub tab_text: u32,
    pub tab_separator: u32,
    pub tab_drag_fill: u32,
    pub tab_drag_stroke: u32,
    pub tab_drag_float_fill: u32,
    pub tab_drag_float_stroke: u32,
    pub tab_drag_float_text: u32,
    pub tab_drag_indicator: u32,
    pub item_hover_fill: u32,
    pub item_hover_stroke: u32,
    pub item_text: u32,
    pub header_text: u32,
    pub header_separator: u32,
    pub app_row_hover_fill: u32,
    pub app_row_hover_stroke: u32,
    pub app_name_text: u32,
    pub app_type_text: u32,
    pub expand_hover_text: u32,
    pub expand_default_text: u32,
    pub empty_text: u32,
    pub empty_header_text: u32,
    pub scroll_track: u32,
    pub scroll_thumb_default: u32,
    pub scroll_thumb_hover: u32,

    // Direct2D colors.
    pub popup_bg: Rgba,
    pub popup_border: Rgba,
    pub popup_title: Rgba,
    pub icon_hover_bg_fill: Rgba,
    pub icon_hover_bg_stroke: Rgba,
    pub icon_select_bg_fill: Rgba,
    pub icon_select_bg_stroke: Rgba,
    pub icon_text_color: Rgba,
    pub icon_shadow_fallback: Rgba,
}

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Rgba {
    Rgba { r, g, b, a }
}

pub const K_QUICK_NAV_DARK: QuickNavTheme = QuickNavTheme {
    window_bg: rgb(18, 22, 30),
    window_border: rgb(120, 130, 150),
    search_bg: rgb(255, 255, 255),
    search_border: rgb(92, 105, 128),
    search_edit_bg: rgb(18, 22, 30),
    tab_active_fill: rgb(48, 112, 215),
    tab_active_stroke: rgb(82, 140, 235),
    tab_hover_fill: rgb(66, 72, 84),
    tab_hover_stroke: rgb(68, 76, 92),
    tab_default_fill: rgb(42, 47, 58),
    tab_default_stroke: rgb(68, 76, 92),
    tab_text: rgb(245, 248, 252),
    tab_separator: rgb(90, 96, 110),
    tab_drag_fill: rgb(80, 92, 112),
    tab_drag_stroke: rgb(120, 140, 180),
    tab_drag_float_fill: rgb(60, 80, 110),
    tab_drag_float_stroke: rgb(100, 130, 200),
    tab_drag_float_text: rgb(245, 248, 252),
    tab_drag_indicator: rgb(82, 140, 235),
    item_hover_fill: rgb(58, 68, 86),
    item_hover_stroke: rgb(78, 92, 118),
    item_text: rgb(245, 248, 252),
    header_text: rgb(182, 194, 212),
    header_separator: rgb(48, 56, 70),
    app_row_hover_fill: rgb(46, 56, 72),
    app_row_hover_stroke: rgb(68, 82, 106),
    app_name_text: rgb(245, 248, 252),
    app_type_text: rgb(146, 156, 174),
    expand_hover_text: rgb(226, 236, 252),
    expand_default_text: rgb(170, 184, 208),
    empty_text: rgb(160, 168, 182),
    empty_header_text: rgb(182, 194, 212),
    scroll_track: rgb(55, 62, 76),
    scroll_thumb_default: rgb(136, 146, 166),
    scroll_thumb_hover: rgb(167, 178, 199),
    popup_bg: rgba(0.08, 0.10, 0.13, 1.0),
    popup_border: rgba(1.0, 1.0, 1.0, 0.50),
    popup_title: rgba(1.0, 1.0, 1.0, 1.0),
    icon_hover_bg_fill: rgba(1.0, 1.0, 1.0, 0.08),
    icon_hover_bg_stroke: rgba(1.0, 1.0, 1.0, 0.20),
    icon_select_bg_fill: rgba(0.55, 0.55, 0.55, 0.34),
    icon_select_bg_stroke: rgba(0.78, 0.78, 0.78, 0.55),
    icon_text_color: rgba(1.0, 1.0, 1.0, 1.0),
    icon_shadow_fallback: rgba(0.0, 0.0, 0.0, 0.80),
};

pub const K_QUICK_NAV_LIGHT: QuickNavTheme = QuickNavTheme {
    window_bg: rgb(246, 248, 252),
    window_border: rgb(180, 190, 200),
    search_bg: rgb(255, 255, 255),
    search_border: rgb(170, 182, 198),
    search_edit_bg: rgb(255, 255, 255),
    tab_active_fill: rgb(48, 112, 215),
    tab_active_stroke: rgb(82, 140, 235),
    tab_hover_fill: rgb(215, 222, 236),
    tab_hover_stroke: rgb(190, 200, 215),
    tab_default_fill: rgb(230, 234, 242),
    tab_default_stroke: rgb(190, 200, 215),
    tab_text: rgb(28, 34, 44),
    tab_separator: rgb(200, 208, 220),
    tab_drag_fill: rgb(195, 205, 220),
    tab_drag_stroke: rgb(140, 160, 190),
    tab_drag_float_fill: rgb(180, 195, 215),
    tab_drag_float_stroke: rgb(120, 150, 200),
    tab_drag_float_text: rgb(28, 34, 44),
    tab_drag_indicator: rgb(82, 140, 235),
    item_hover_fill: rgb(220, 228, 240),
    item_hover_stroke: rgb(190, 200, 218),
    item_text: rgb(28, 34, 44),
    header_text: rgb(110, 120, 138),
    header_separator: rgb(210, 218, 228),
    app_row_hover_fill: rgb(222, 228, 242),
    app_row_hover_stroke: rgb(190, 200, 218),
    app_name_text: rgb(28, 34, 44),
    app_type_text: rgb(125, 135, 152),
    expand_hover_text: rgb(48, 112, 215),
    expand_default_text: rgb(100, 112, 135),
    empty_text: rgb(135, 145, 162),
    empty_header_text: rgb(110, 120, 138),
    scroll_track: rgb(215, 222, 232),
    scroll_thumb_default: rgb(168, 178, 198),
    scroll_thumb_hover: rgb(140, 155, 175),
    popup_bg: rgba(0.96, 0.97, 0.98, 1.0),
    popup_border: rgba(0.50, 0.55, 0.60, 0.50),
    popup_title: rgba(0.10, 0.12, 0.16, 1.0),
    icon_hover_bg_fill: rgba(0.0, 0.0, 0.0, 0.06),
    icon_hover_bg_stroke: rgba(0.0, 0.0, 0.0, 0.12),
    icon_select_bg_fill: rgba(0.20, 0.40, 0.70, 0.18),
    icon_select_bg_stroke: rgba(0.25, 0.50, 0.80, 0.40),
    icon_text_color: rgba(0.10, 0.12, 0.16, 1.0),
    icon_shadow_fallback: rgba(0.0, 0.0, 0.0, 0.12),
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_values_match_legacy() {
        assert_eq!(rgb(18, 22, 30), 0x1E_16_12);
        assert_eq!(K_QUICK_NAV_DARK.window_bg, rgb(18, 22, 30));
        assert_eq!(K_QUICK_NAV_DARK.popup_bg.r, 0.08);
        assert_eq!(K_QUICK_NAV_LIGHT.tab_text, rgb(28, 34, 44));
        assert_eq!(K_QUICK_NAV_LIGHT.icon_shadow_fallback.a, 0.12);
    }
}
