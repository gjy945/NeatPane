//! Port of legacy `src/menu_icon_render.h/.cpp`.
//!
//! Owner-draw rendering for the Windows 11 style custom context menu.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AlphaBlend, HDC, CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW, CreatePen,
    CreateSolidBrush, DEFAULT_GUI_FONT, DeleteDC, DeleteObject, DrawTextW, FillRect,
    GetCurrentObject, GetObjectW, GetStockObject, GetTextExtentPoint32W, GetTextMetricsW,
    IntersectClipRect, LineTo, MoveToEx, NULL_PEN, OBJ_FONT, OffsetRect, PS_SOLID, RestoreDC,
    RoundRect, SaveDC, SelectObject, SetBkMode, SetTextColor, AC_SRC_OVER, AC_SRC_ALPHA,
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    DT_CENTER, DT_END_ELLIPSIS, DT_HIDEPREFIX, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, FW_NORMAL, HGDIOBJ, LOGFONTW, TEXTMETRICW, TRANSPARENT,
};
use windows::Win32::UI::Controls::{ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED};
use windows::Win32::System::WindowsProgramming::MulDiv;

use crate::menu_quick_icon::MenuQuickIcon;

const USER_DEFAULT_SCREEN_DPI: u32 = 96;

/// Returns the legacy `RGB` macro expansion.
#[must_use]
pub const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    COLORREF((red as u32) | ((green as u32) << 8) | ((blue as u32) << 16))
}

const fn r_value(color: COLORREF) -> u8 {
    (color.0 & 0xFF) as u8
}

const fn g_value(color: COLORREF) -> u8 {
    ((color.0 >> 8) & 0xFF) as u8
}

const fn b_value(color: COLORREF) -> u8 {
    ((color.0 >> 16) & 0xFF) as u8
}

/// Light/dark context-menu colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub background: COLORREF,
    pub hover_background: COLORREF,
    pub text: COLORREF,
    pub disabled_text: COLORREF,
    pub separator: COLORREF,
    pub accent: COLORREF,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            background: rgb(250, 250, 250),
            hover_background: rgb(232, 232, 232),
            text: rgb(26, 26, 26),
            disabled_text: rgb(118, 118, 118),
            separator: rgb(225, 225, 225),
            accent: rgb(0, 120, 212),
        }
    }
}

/// DPI-scaled menu metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    pub row_height: i32,
    pub separator_height: i32,
    pub minimum_width: i32,
    pub outer_inset: i32,
    pub selection_inset_y: i32,
    pub selection_radius: i32,
    pub left_padding: i32,
    pub icon_column_width: i32,
    pub text_gap: i32,
    pub right_padding: i32,
    pub arrow_column_width: i32,
    pub quick_action_height: i32,
    pub quick_action_minimum_width: i32,
    pub quick_action_maximum_width: i32,
    pub quick_action_icon_height: i32,
    pub quick_action_label_gap: i32,
    pub icon_font_height: i32,
    pub quick_action_font_height: i32,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            row_height: 32,
            separator_height: 8,
            minimum_width: 192,
            outer_inset: 4,
            selection_inset_y: 2,
            selection_radius: 4,
            left_padding: 10,
            icon_column_width: 22,
            text_gap: 7,
            right_padding: 9,
            arrow_column_width: 16,
            quick_action_height: 52,
            quick_action_minimum_width: 46,
            quick_action_maximum_width: 64,
            quick_action_icon_height: 20,
            quick_action_label_gap: 1,
            icon_font_height: 18,
            quick_action_font_height: 18,
        }
    }
}

/// One owner-draw menu row.
#[derive(Debug, Clone, Default)]
pub struct ItemView<'a> {
    pub label: &'a str,
    pub glyph: &'a str,
    pub separator: bool,
    pub has_submenu: bool,
    pub checked: bool,
    pub semantic_icon: MenuQuickIcon,
}

/// One search-box text editing state.
#[derive(Debug, Clone, Default)]
pub struct TextInputView<'a> {
    pub text: &'a str,
    pub cursor: usize,
    pub selection_anchor: usize,
    pub composition_text: &'a str,
    pub composition_cursor: usize,
    pub focused: bool,
    pub caret_visible: bool,
}

fn scale(value: i32, dpi: u32) -> i32 {
    // SAFETY: integer-only Win32 helper.
    unsafe { MulDiv(value, dpi as i32, USER_DEFAULT_SCREEN_DPI as i32) }.max(1)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn fill_solid_rect(dc: HDC, bounds: &RECT, color: COLORREF) {
    let brush = unsafe { CreateSolidBrush(color) };
    if brush.0.is_null() {
        return;
    }
    unsafe {
        FillRect(dc, bounds, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

fn fill_rounded_rect(dc: HDC, bounds: &RECT, radius: i32, color: COLORREF) {
    let brush = unsafe { CreateSolidBrush(color) };
    if brush.0.is_null() {
        return;
    }
    unsafe {
        let old_brush = SelectObject(dc, HGDIOBJ(brush.0));
        let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
        let _ = RoundRect(
            dc,
            bounds.left,
            bounds.top,
            bounds.right,
            bounds.bottom,
            radius * 2,
            radius * 2,
        );
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

fn resolve_quick_glyph(icon: MenuQuickIcon, fallback: &str) -> &'static str {
    match icon {
        MenuQuickIcon::Paste => "\u{F2D5}",
        MenuQuickIcon::NewItem => "\u{F10C}",
        MenuQuickIcon::Refresh => "\u{F13D}",
        MenuQuickIcon::Cut => "\u{F33A}",
        MenuQuickIcon::Copy => "\u{F32B}",
        MenuQuickIcon::Rename => "\u{F0A39}",
        MenuQuickIcon::Delete => "\u{F34C}",
        MenuQuickIcon::Edit => "\u{F3DD}",
        MenuQuickIcon::Settings => "\u{F6A9}",
        MenuQuickIcon::Open => "\u{F582}",
        MenuQuickIcon::FontGlyph => {
            let _ = fallback;
            ""
        }
    }
}

fn resolve_quick_glyph_owned(icon: MenuQuickIcon, fallback: &str) -> String {
    match icon {
        MenuQuickIcon::FontGlyph => fallback.to_owned(),
        other => resolve_quick_glyph(other, fallback).to_owned(),
    }
}

fn relative_clip(
    bounds: &RECT,
    left_percent: i32,
    top_percent: i32,
    right_percent: i32,
    bottom_percent: i32,
) -> RECT {
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    RECT {
        left: bounds.left + width * left_percent / 100,
        top: bounds.top + height * top_percent / 100,
        right: bounds.left + width * right_percent / 100,
        bottom: bounds.top + height * bottom_percent / 100,
    }
}

#[derive(Debug, Clone, Default)]
struct GlyphAlphaMask {
    width: i32,
    height: i32,
    alpha: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct GlyphMaskKey {
    lf_height: i32,
    lf_width: i32,
    lf_weight: i32,
    width: i32,
    height: i32,
    glyph: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TextAlignmentKey {
    lf_height: i32,
    lf_width: i32,
    lf_weight: i32,
    lf_italic: u8,
    lf_charset: u8,
    lf_quality: u8,
    bounds_height: i32,
    face_name: String,
    sample: String,
}

fn compute_optical_text_offset(dc: HDC, text: &str, bounds_height: i32) -> i32 {
    if dc.0.is_null() || text.is_empty() || bounds_height <= 0 {
        return 0;
    }
    let font = unsafe { GetCurrentObject(dc, OBJ_FONT) };
    let mut text_metrics = TEXTMETRICW::default();
    let mut extent = SIZE::default();
    let wide_text = wide(text);
    // SAFETY: the DC, out parameter and text buffer are valid.
    let ok = unsafe {
        !font.0.is_null()
            && GetTextMetricsW(dc, &mut text_metrics).as_bool()
            && GetTextExtentPoint32W(dc, &wide_text, &mut extent).as_bool()
    };
    if !ok {
        return 0;
    }

    const PADDING: i32 = 4;
    const MAXIMUM_WIDTH: i32 = 4096;
    let bitmap_width = (extent.cx + PADDING * 2).clamp(PADDING * 2 + 1, MAXIMUM_WIDTH);
    let bitmap_height = (bounds_height + PADDING * 2).max(text_metrics.tmHeight + PADDING * 2);
    let bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bitmap_width,
            biHeight: -bitmap_height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut raw_pixels: *mut c_void = std::ptr::null_mut();
    // SAFETY: standard DIB section creation with a valid header and out pointer.
    let Ok(bitmap) = (unsafe {
        CreateDIBSection(
            None,
            &bitmap_info,
            DIB_RGB_COLORS,
            &mut raw_pixels,
            None,
            0,
        )
    }) else {
        return 0;
    };
    let mask_dc = unsafe { CreateCompatibleDC(Some(dc)) };
    if mask_dc.0.is_null() || raw_pixels.is_null() {
        if !mask_dc.0.is_null() {
            unsafe {
                let _ = DeleteDC(mask_dc);
            }
        }
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
        return 0;
    }

    unsafe {
        let old_bitmap = SelectObject(mask_dc, HGDIOBJ(bitmap.0));
        let old_font = SelectObject(mask_dc, font);
        let pixels = raw_pixels.cast::<u32>();
        std::ptr::write_bytes(pixels, 0, (bitmap_width * bitmap_height) as usize);
        SetBkMode(mask_dc, TRANSPARENT);
        SetTextColor(mask_dc, rgb(255, 255, 255));
        let mut draw_bounds = RECT {
            left: PADDING,
            top: PADDING,
            right: bitmap_width - PADDING,
            bottom: PADDING + bounds_height,
        };
        let mut draw_text = wide_text.clone();
        DrawTextW(
            mask_dc,
            &mut draw_text,
            &mut draw_bounds,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        let mut ink_top = bitmap_height;
        let mut ink_bottom = -1;
        for y in 0..bitmap_height {
            for x in 0..bitmap_width {
                if (*pixels.add((y * bitmap_width + x) as usize) & 0x00FF_FFFF) == 0 {
                    continue;
                }
                ink_top = ink_top.min(y);
                ink_bottom = ink_bottom.max(y);
            }
        }

        if !old_font.0.is_null() && old_font.0 as isize != -1 {
            SelectObject(mask_dc, old_font);
        }
        if !old_bitmap.0.is_null() && old_bitmap.0 as isize != -1 {
            SelectObject(mask_dc, old_bitmap);
        }
        let _ = DeleteDC(mask_dc);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        if ink_bottom < ink_top {
            return 0;
        }

        let desired_center_twice = PADDING * 2 + bounds_height - 1;
        let ink_center_twice = ink_top + ink_bottom;
        let delta_twice = desired_center_twice - ink_center_twice;
        let rounded_offset = if delta_twice >= 0 {
            (delta_twice + 1) / 2
        } else {
            (delta_twice - 1) / 2
        };
        rounded_offset.clamp(-bounds_height / 4, bounds_height / 4)
    }
}

fn optical_text_offset(dc: HDC, text: &str, bounds_height: i32) -> i32 {
    if dc.0.is_null() || text.is_empty() || bounds_height <= 0 {
        return 0;
    }
    let font = unsafe { GetCurrentObject(dc, OBJ_FONT) };
    let mut log_font = LOGFONTW::default();
    if font.0.is_null()
        || unsafe {
            GetObjectW(
                font,
                std::mem::size_of::<LOGFONTW>() as i32,
                Some((&raw mut log_font).cast()),
            )
        } == 0
    {
        return 0;
    }

    const MAXIMUM_SAMPLE_LENGTH: usize = 128;
    let sample: String = text.chars().take(MAXIMUM_SAMPLE_LENGTH).collect();
    let face_name = wide_string(&log_font.lfFaceName);
    let key = TextAlignmentKey {
        lf_height: log_font.lfHeight,
        lf_width: log_font.lfWidth,
        lf_weight: log_font.lfWeight,
        lf_italic: log_font.lfItalic,
        lf_charset: log_font.lfCharSet.0,
        lf_quality: log_font.lfQuality.0,
        bounds_height,
        face_name,
        sample: sample.clone(),
    };
    let cache = text_cache();
    if let Ok(cache) = cache.lock() {
        if let Some(value) = cache.get(&key) {
            return *value;
        }
    }
    let offset = compute_optical_text_offset(dc, &sample, bounds_height);
    if let Ok(mut cache) = cache.lock() {
        if cache.len() >= 512 {
            cache.clear();
        }
        cache.insert(key, offset);
    }
    offset
}

fn optically_center_text_bounds(dc: HDC, text: &str, bounds: &mut RECT) {
    let height = bounds.bottom - bounds.top;
    let offset = optical_text_offset(dc, text, height);
    // SAFETY: `bounds` is a valid RECT.
    unsafe {
        let _ = OffsetRect(bounds, 0, offset);
    }
}

fn wide_string(value: &[u16]) -> String {
    let length = value
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(value.len());
    String::from_utf16_lossy(&value[..length])
}

fn text_cache() -> &'static Mutex<HashMap<TextAlignmentKey, i32>> {
    static CACHE: OnceLock<Mutex<HashMap<TextAlignmentKey, i32>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn glyph_cache() -> &'static Mutex<HashMap<GlyphMaskKey, GlyphAlphaMask>> {
    static CACHE: OnceLock<Mutex<HashMap<GlyphMaskKey, GlyphAlphaMask>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn build_optically_weighted_mask(
    source_font: &LOGFONTW,
    glyph: &str,
    width: i32,
    height: i32,
) -> GlyphAlphaMask {
    const OVERSAMPLE: i32 = 4;
    let mut result = GlyphAlphaMask::default();
    if glyph.is_empty() || width <= 0 || height <= 0 {
        return result;
    }
    let high_width = width * OVERSAMPLE;
    let high_height = height * OVERSAMPLE;
    let bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: high_width,
            biHeight: -high_height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut raw_pixels: *mut c_void = std::ptr::null_mut();
    // SAFETY: standard DIB section creation.
    let Ok(bitmap) = (unsafe {
        CreateDIBSection(
            None,
            &bitmap_info,
            DIB_RGB_COLORS,
            &mut raw_pixels,
            None,
            0,
        )
    }) else {
        return result;
    };
    let mask_dc = unsafe { CreateCompatibleDC(None) };
    if mask_dc.0.is_null() || raw_pixels.is_null() {
        if !mask_dc.0.is_null() {
            unsafe {
                let _ = DeleteDC(mask_dc);
            }
        }
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
        return result;
    }

    // SAFETY: GDI resources below are released on every path.
    unsafe {
        let old_bitmap = SelectObject(mask_dc, HGDIOBJ(bitmap.0));
        let pixels = raw_pixels.cast::<u32>();
        std::ptr::write_bytes(pixels, 0, (high_width * high_height) as usize);

        let mut high_font = *source_font;
        high_font.lfHeight *= OVERSAMPLE;
        high_font.lfWidth *= OVERSAMPLE;
        high_font.lfWeight = FW_NORMAL.0 as i32;
        high_font.lfQuality = ANTIALIASED_QUALITY;
        let font = CreateFontIndirectW(&high_font);
        if font.0.is_null() {
            if !old_bitmap.0.is_null() {
                SelectObject(mask_dc, old_bitmap);
            }
            let _ = DeleteDC(mask_dc);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            return result;
        }
        let old_font = SelectObject(mask_dc, HGDIOBJ(font.0));
        if old_font.0.is_null() || old_font.0 as isize == -1 {
            let _ = DeleteObject(HGDIOBJ(font.0));
            if !old_bitmap.0.is_null() {
                SelectObject(mask_dc, old_bitmap);
            }
            let _ = DeleteDC(mask_dc);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            return result;
        }
        SetBkMode(mask_dc, TRANSPARENT);
        SetTextColor(mask_dc, rgb(255, 255, 255));
        let mut draw_bounds = RECT {
            left: 0,
            top: 0,
            right: high_width,
            bottom: high_height,
        };
        let mut draw_glyph = wide(glyph);
        DrawTextW(
            mask_dc,
            &mut draw_glyph,
            &mut draw_bounds,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        let mut source = vec![0u8; (high_width * high_height) as usize];
        for (index, value) in source.iter_mut().enumerate() {
            *value = (*pixels.add(index) & 0xFF) as u8;
        }

        // Expand the 4x mask by one sample before downsampling.
        let mut expanded = vec![0u8; source.len()];
        for y in 0..high_height {
            for x in 0..high_width {
                let mut coverage = 0u8;
                for offset_y in -1..=1 {
                    let sample_y = y + offset_y;
                    if !(0..high_height).contains(&sample_y) {
                        continue;
                    }
                    for offset_x in -1..=1 {
                        let sample_x = x + offset_x;
                        if !(0..high_width).contains(&sample_x) {
                            continue;
                        }
                        coverage = coverage.max(source[(sample_y * high_width + sample_x) as usize]);
                    }
                }
                expanded[(y * high_width + x) as usize] = coverage;
            }
        }

        result.width = width;
        result.height = height;
        result.alpha = vec![0u8; (width * height) as usize];
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0u32;
                for sample_y in 0..OVERSAMPLE {
                    for sample_x in 0..OVERSAMPLE {
                        sum += u32::from(expanded[((y * OVERSAMPLE + sample_y) * high_width
                            + x * OVERSAMPLE
                            + sample_x) as usize]);
                    }
                }
                result.alpha[(y * width + x) as usize] = ((sum + 8) / 16) as u8;
            }
        }

        // Center the final raster mask vertically.
        let mut ink_top = height;
        let mut ink_bottom = -1;
        for y in 0..height {
            for x in 0..width {
                if result.alpha[(y * width + x) as usize] == 0 {
                    continue;
                }
                ink_top = ink_top.min(y);
                ink_bottom = ink_bottom.max(y);
            }
        }
        if ink_bottom >= ink_top {
            let delta_twice = height - 1 - ink_top - ink_bottom;
            let vertical_offset = if delta_twice >= 0 {
                (delta_twice + 1) / 2
            } else {
                (delta_twice - 1) / 2
            };
            if vertical_offset != 0 {
                let mut centered = vec![0u8; result.alpha.len()];
                for y in 0..height {
                    let destination_y = y + vertical_offset;
                    if !(0..height).contains(&destination_y) {
                        continue;
                    }
                    let source_start = (y * width) as usize;
                    let destination_start = (destination_y * width) as usize;
                    centered[destination_start..destination_start + width as usize]
                        .copy_from_slice(&result.alpha[source_start..source_start + width as usize]);
                }
                result.alpha = centered;
            }
        }

        if !old_font.0.is_null() {
            SelectObject(mask_dc, old_font);
        }
        let _ = DeleteObject(HGDIOBJ(font.0));
        if !old_bitmap.0.is_null() {
            SelectObject(mask_dc, old_bitmap);
        }
        let _ = DeleteDC(mask_dc);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
    }
    result
}

fn get_optically_weighted_mask(
    dc: HDC,
    glyph: &str,
    width: i32,
    height: i32,
) -> Option<GlyphAlphaMask> {
    if dc.0.is_null() || glyph.is_empty() {
        return None;
    }
    let font = unsafe { GetCurrentObject(dc, OBJ_FONT) };
    let mut log_font = LOGFONTW::default();
    if font.0.is_null()
        || unsafe {
            GetObjectW(
                font,
                std::mem::size_of::<LOGFONTW>() as i32,
                Some((&raw mut log_font).cast()),
            )
        } == 0
        || !wide_string(&log_font.lfFaceName).eq_ignore_ascii_case("FluentSystemIcons-Regular")
    {
        return None;
    }
    let key = GlyphMaskKey {
        lf_height: log_font.lfHeight,
        lf_width: log_font.lfWidth,
        lf_weight: log_font.lfWeight,
        width,
        height,
        glyph: glyph.to_owned(),
    };
    let cache = glyph_cache();
    if let Ok(mut cache) = cache.lock() {
        if let Some(mask) = cache.get(&key) {
            return (!mask.alpha.is_empty()).then(|| mask.clone());
        }
        let mask = build_optically_weighted_mask(&log_font, glyph, width, height);
        let usable = !mask.alpha.is_empty();
        cache.insert(key, mask.clone());
        return usable.then_some(mask);
    }
    None
}

fn draw_optically_weighted_fluent_glyph(
    dc: HDC,
    glyph: &str,
    bounds: &RECT,
    color: COLORREF,
    clip: Option<&RECT>,
) -> bool {
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    let Some(mask) = get_optically_weighted_mask(dc, glyph, width, height) else {
        return false;
    };

    let bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut raw_pixels: *mut c_void = std::ptr::null_mut();
    // SAFETY: standard DIB section creation.
    let Ok(bitmap) = (unsafe {
        CreateDIBSection(
            None,
            &bitmap_info,
            DIB_RGB_COLORS,
            &mut raw_pixels,
            None,
            0,
        )
    }) else {
        return false;
    };
    let source_dc = unsafe { CreateCompatibleDC(Some(dc)) };
    if source_dc.0.is_null() || raw_pixels.is_null() {
        if !source_dc.0.is_null() {
            unsafe {
                let _ = DeleteDC(source_dc);
            }
        }
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
        return false;
    }

    // SAFETY: all GDI objects are released before returning.
    unsafe {
        let pixels = raw_pixels.cast::<u32>();
        for (index, alpha) in mask.alpha.iter().enumerate() {
            let alpha = u32::from(*alpha);
            let blue = u32::from(b_value(color)) * alpha / 255;
            let green = u32::from(g_value(color)) * alpha / 255;
            let red = u32::from(r_value(color)) * alpha / 255;
            *pixels.add(index) = blue | (green << 8) | (red << 16) | (alpha << 24);
        }

        let old_bitmap = SelectObject(source_dc, HGDIOBJ(bitmap.0));
        let saved_dc = SaveDC(dc);
        if let Some(clip) = clip {
            let _ = IntersectClipRect(dc, clip.left, clip.top, clip.right, clip.bottom);
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let drawn = AlphaBlend(
            dc,
            bounds.left,
            bounds.top,
            width,
            height,
            source_dc,
            0,
            0,
            width,
            height,
            blend,
        );
        let _ = RestoreDC(dc, saved_dc);
        if !old_bitmap.0.is_null() {
            SelectObject(source_dc, old_bitmap);
        }
        let _ = DeleteDC(source_dc);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        drawn.as_bool()
    }
}

fn draw_glyph_layer(dc: HDC, glyph: &str, bounds: &RECT, color: COLORREF, clip: Option<&RECT>) {
    if glyph.is_empty() {
        return;
    }
    if draw_optically_weighted_fluent_glyph(dc, glyph, bounds, color, clip) {
        return;
    }

    let mut aligned_bounds = *bounds;
    optically_center_text_bounds(dc, glyph, &mut aligned_bounds);
    let vertical_offset = aligned_bounds.top - bounds.top;
    let aligned_clip = clip.map(|clip| {
        let mut aligned = *clip;
        // SAFETY: `aligned` is a valid RECT.
        unsafe {
            let _ = OffsetRect(&mut aligned, 0, vertical_offset);
        }
        aligned
    });
    // SAFETY: the DC and rect are valid.
    unsafe {
        let saved_dc = SaveDC(dc);
        if let Some(clip) = aligned_clip.as_ref() {
            let _ = IntersectClipRect(dc, clip.left, clip.top, clip.right, clip.bottom);
        }
        SetTextColor(dc, color);
        let mut draw_bounds = aligned_bounds;
        let mut draw_text = wide(glyph);
        DrawTextW(
            dc,
            &mut draw_text,
            &mut draw_bounds,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = RestoreDC(dc, saved_dc);
    }
}

fn draw_quick_layered_glyph(
    dc: HDC,
    icon: MenuQuickIcon,
    fallback: &str,
    bounds: &RECT,
    foreground: COLORREF,
    accent: COLORREF,
    disabled: bool,
) {
    let glyph = resolve_quick_glyph_owned(icon, fallback);
    draw_glyph_layer(dc, &glyph, bounds, foreground, None);
    if disabled {
        return;
    }

    let mut glyph_bounds = *bounds;
    let mut glyph_size = SIZE::default();
    if !glyph.is_empty() {
        let wide_glyph = wide(&glyph);
        // SAFETY: the DC and buffers are valid.
        if unsafe { GetTextExtentPoint32W(dc, &wide_glyph, &mut glyph_size) }.as_bool()
            && glyph_size.cx > 0
            && glyph_size.cy > 0
        {
            let center_x = (bounds.left + bounds.right) / 2;
            let center_y = (bounds.top + bounds.bottom) / 2;
            glyph_bounds = RECT {
                left: center_x - glyph_size.cx / 2,
                top: center_y - glyph_size.cy / 2,
                right: center_x - glyph_size.cx / 2 + glyph_size.cx,
                bottom: center_y - glyph_size.cy / 2 + glyph_size.cy,
            };
        }
    }

    let draw_accent = |left: i32, top: i32, right: i32, bottom: i32| {
        let clip = relative_clip(&glyph_bounds, left, top, right, bottom);
        draw_glyph_layer(dc, &glyph, bounds, accent, Some(&clip));
    };
    match icon {
        MenuQuickIcon::NewItem => draw_accent(30, 30, 70, 70),
        MenuQuickIcon::Cut => draw_accent(0, 52, 100, 100),
        MenuQuickIcon::Copy => draw_accent(40, 15, 100, 85),
        MenuQuickIcon::Rename => {
            draw_accent(58, 0, 67, 100);
            draw_accent(50, 0, 75, 22);
            draw_accent(50, 78, 75, 100);
        }
        MenuQuickIcon::Open => draw_accent(48, 0, 100, 56),
        MenuQuickIcon::Paste
        | MenuQuickIcon::Refresh
        | MenuQuickIcon::Delete
        | MenuQuickIcon::Edit
        | MenuQuickIcon::Settings
        | MenuQuickIcon::FontGlyph => {}
    }
}

fn measure_text(dc: HDC, text: &str) -> SIZE {
    let mut result = SIZE::default();
    if !text.is_empty() {
        let wide_text = wide(text);
        // SAFETY: the DC and buffers are valid.
        unsafe {
            let _ = GetTextExtentPoint32W(dc, &wide_text, &mut result);
        }
    }
    result
}

fn draw_checkmark(dc: HDC, bounds: &RECT, metrics: &Metrics, color: COLORREF) {
    let center_x =
        bounds.left + metrics.left_padding + metrics.icon_column_width / 2;
    let center_y = (bounds.top + bounds.bottom) / 2;
    let stroke = (metrics.row_height / 17).max(1);
    let pen = unsafe { CreatePen(PS_SOLID, stroke, color) };
    if pen.0.is_null() {
        return;
    }
    // SAFETY: the pen is released below.
    unsafe {
        let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
        let _ = MoveToEx(
            dc,
            center_x - metrics.icon_column_width / 4,
            center_y,
            None,
        );
        let _ = LineTo(
            dc,
            center_x - 1,
            center_y + metrics.icon_column_width / 5,
        );
        let _ = LineTo(
            dc,
            center_x + metrics.icon_column_width / 3,
            center_y - metrics.icon_column_width / 4,
        );
        SelectObject(dc, old_pen);
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }
}

fn draw_submenu_arrow(dc: HDC, bounds: &RECT, metrics: &Metrics, color: COLORREF) {
    let center_x = bounds.right - metrics.right_padding - metrics.arrow_column_width / 2;
    let center_y = (bounds.top + bounds.bottom) / 2;
    let half_height = (metrics.arrow_column_width / 5).max(2);
    let pen = unsafe { CreatePen(PS_SOLID, (metrics.row_height / 24).max(1), color) };
    if pen.0.is_null() {
        return;
    }
    // SAFETY: the pen is released below.
    unsafe {
        let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
        let _ = MoveToEx(
            dc,
            center_x - half_height / 2,
            center_y - half_height,
            None,
        );
        let _ = LineTo(dc, center_x + half_height / 2, center_y);
        let _ = LineTo(
            dc,
            center_x - half_height / 2,
            center_y + half_height,
        );
        SelectObject(dc, old_pen);
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }
}

/// Returns the menu palette for the requested theme.
#[must_use]
pub fn resolve_palette(light_theme: bool) -> Palette {
    if light_theme {
        Palette::default()
    } else {
        Palette {
            background: rgb(44, 44, 44),
            hover_background: rgb(56, 56, 56),
            text: rgb(255, 255, 255),
            disabled_text: rgb(158, 158, 158),
            separator: rgb(68, 68, 68),
            accent: rgb(96, 205, 255),
        }
    }
}

/// Returns DPI-scaled menu metrics.
#[must_use]
pub fn resolve_metrics(dpi: u32) -> Metrics {
    let effective_dpi = if dpi > 0 { dpi } else { USER_DEFAULT_SCREEN_DPI };
    Metrics {
        row_height: scale(32, effective_dpi),
        separator_height: scale(8, effective_dpi),
        minimum_width: scale(192, effective_dpi),
        outer_inset: scale(4, effective_dpi),
        selection_inset_y: scale(2, effective_dpi),
        selection_radius: scale(4, effective_dpi),
        left_padding: scale(10, effective_dpi),
        icon_column_width: scale(22, effective_dpi),
        text_gap: scale(7, effective_dpi),
        right_padding: scale(9, effective_dpi),
        arrow_column_width: scale(16, effective_dpi),
        quick_action_height: scale(52, effective_dpi),
        quick_action_minimum_width: scale(46, effective_dpi),
        quick_action_maximum_width: scale(64, effective_dpi),
        quick_action_icon_height: scale(20, effective_dpi),
        quick_action_label_gap: scale(1, effective_dpi),
        icon_font_height: scale(18, effective_dpi),
        quick_action_font_height: scale(18, effective_dpi),
    }
}

/// Measures an owner-draw menu row.
#[must_use]
pub fn measure_item(
    dc: HDC,
    text_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
    item: &ItemView<'_>,
    metrics: &Metrics,
) -> SIZE {
    if item.separator {
        return SIZE {
            cx: metrics.minimum_width,
            cy: metrics.separator_height,
        };
    }

    let old_font = text_font.map(|font| unsafe { SelectObject(dc, HGDIOBJ(font.0)) });
    let (primary, shortcut) = match item.label.find('\t') {
        Some(tab) => (&item.label[..tab], &item.label[tab + 1..]),
        None => (item.label, ""),
    };
    let primary_size = measure_text(dc, primary);
    let shortcut_size = measure_text(dc, shortcut);
    if let Some(old_font) = old_font {
        unsafe {
            SelectObject(dc, old_font);
        }
    }

    let shortcut_gap = if shortcut.is_empty() {
        0
    } else {
        metrics.text_gap * 3
    };
    let arrow_width = if item.has_submenu {
        metrics.arrow_column_width
    } else {
        0
    };
    let content_width = metrics.left_padding
        + metrics.icon_column_width
        + metrics.text_gap
        + primary_size.cx
        + shortcut_gap
        + shortcut_size.cx
        + arrow_width
        + metrics.right_padding;
    SIZE {
        cx: metrics.minimum_width.max(content_width),
        cy: metrics.row_height,
    }
}

/// Draws one owner-draw menu row.
#[allow(clippy::too_many_arguments)]
pub fn draw_item(
    dc: HDC,
    text_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
    icon_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
    item: &ItemView<'_>,
    bounds: &RECT,
    item_state: u32,
    palette: &Palette,
    metrics: &Metrics,
) -> bool {
    if dc.0.is_null() || bounds.right <= bounds.left || bounds.bottom <= bounds.top {
        return false;
    }

    fill_solid_rect(dc, bounds, palette.background);
    if item.separator {
        let center_y = (bounds.top + bounds.bottom) / 2;
        let line = RECT {
            left: bounds.left + metrics.outer_inset * 2,
            top: center_y,
            right: bounds.right - metrics.outer_inset * 2,
            bottom: center_y + 1,
        };
        fill_solid_rect(dc, &line, palette.separator);
        return true;
    }

    let disabled =
        item_state & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
    let selected = item_state & ODS_SELECTED.0 != 0;
    if selected && !disabled {
        let mut selection = *bounds;
        selection.left += metrics.outer_inset;
        selection.right -= metrics.outer_inset;
        selection.top += metrics.selection_inset_y;
        selection.bottom -= metrics.selection_inset_y;
        fill_rounded_rect(dc, &selection, metrics.selection_radius, palette.hover_background);
    }

    let foreground = if disabled {
        palette.disabled_text
    } else {
        palette.text
    };
    // SAFETY: the DC is valid and text attributes are restored below.
    let old_background_mode = unsafe { SetBkMode(dc, TRANSPARENT) };
    let old_text_color = unsafe { SetTextColor(dc, foreground) };

    if item.checked || item_state & ODS_CHECKED.0 != 0 {
        draw_checkmark(dc, bounds, metrics, foreground);
    } else if !item.glyph.is_empty() {
        let old_font = unsafe {
            SelectObject(
                dc,
                icon_font
                    .map(|font| HGDIOBJ(font.0))
                    .unwrap_or_else(|| GetStockObject(DEFAULT_GUI_FONT)),
            )
        };
        let mut icon_bounds = *bounds;
        icon_bounds.left += metrics.left_padding;
        icon_bounds.right = icon_bounds.left + metrics.icon_column_width;
        if item.semantic_icon == MenuQuickIcon::FontGlyph {
            draw_glyph_layer(dc, item.glyph, &icon_bounds, foreground, None);
        } else {
            let accent = if disabled {
                palette.disabled_text
            } else {
                palette.accent
            };
            draw_quick_layered_glyph(
                dc,
                item.semantic_icon,
                item.glyph,
                &icon_bounds,
                foreground,
                accent,
                disabled,
            );
        }
        if !old_font.0.is_null() {
            unsafe {
                SelectObject(dc, old_font);
            }
        }
    }

    let old_font = unsafe {
        SelectObject(
            dc,
            text_font
                .map(|font| HGDIOBJ(font.0))
                .unwrap_or_else(|| GetStockObject(DEFAULT_GUI_FONT)),
        )
    };
    let mut text_bounds = *bounds;
    text_bounds.left += metrics.left_padding + metrics.icon_column_width + metrics.text_gap;
    text_bounds.right -= metrics.right_padding
        + if item.has_submenu {
            metrics.arrow_column_width
        } else {
            0
        };

    let (primary, shortcut) = match item.label.find('\t') {
        Some(tab) => (&item.label[..tab], &item.label[tab + 1..]),
        None => (item.label, ""),
    };
    let alignment_sample = if shortcut.is_empty() {
        primary.to_owned()
    } else {
        format!("{primary} {shortcut}")
    };
    optically_center_text_bounds(dc, &alignment_sample, &mut text_bounds);
    if !primary.is_empty() {
        let mut wide_primary = wide(primary);
        // SAFETY: text bounds are valid for the call.
        unsafe {
            DrawTextW(
                dc,
                &mut wide_primary,
                &mut text_bounds,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_HIDEPREFIX,
            );
        }
    }
    if !shortcut.is_empty() {
        let mut wide_shortcut = wide(shortcut);
        // SAFETY: text bounds are valid for the call.
        unsafe {
            DrawTextW(
                dc,
                &mut wide_shortcut,
                &mut text_bounds,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_HIDEPREFIX,
            );
        }
    }
    if !old_font.0.is_null() {
        unsafe {
            SelectObject(dc, old_font);
        }
    }

    if item.has_submenu {
        draw_submenu_arrow(dc, bounds, metrics, foreground);
    }

    // SAFETY: restores the attributes captured above.
    unsafe {
        SetTextColor(dc, old_text_color);
        SetBkMode(dc, windows::Win32::Graphics::Gdi::BACKGROUND_MODE(
            old_background_mode as u32,
        ));
    }
    true
}

/// Draws a top quick-action button.
#[allow(clippy::too_many_arguments)]
pub fn draw_quick_action(
    dc: HDC,
    text_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
    icon_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
    quick_icon: MenuQuickIcon,
    item: &ItemView<'_>,
    bounds: &RECT,
    item_state: u32,
    palette: &Palette,
    metrics: &Metrics,
) -> bool {
    if dc.0.is_null() || bounds.right <= bounds.left || bounds.bottom <= bounds.top {
        return false;
    }

    fill_solid_rect(dc, bounds, palette.background);
    let disabled = item_state & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
    let selected = item_state & ODS_SELECTED.0 != 0;
    if selected && !disabled {
        let mut selection = *bounds;
        selection.left += metrics.outer_inset;
        selection.right -= metrics.outer_inset;
        selection.top += metrics.selection_inset_y;
        selection.bottom -= metrics.selection_inset_y;
        fill_rounded_rect(dc, &selection, metrics.selection_radius, palette.hover_background);
    }

    let foreground = if disabled {
        palette.disabled_text
    } else {
        palette.text
    };
    // SAFETY: the DC is valid and text attributes are restored below.
    let old_background_mode = unsafe { SetBkMode(dc, TRANSPARENT) };
    let old_text_color = unsafe { SetTextColor(dc, foreground) };
    let old_font = unsafe {
        SelectObject(
            dc,
            icon_font
                .map(|font| HGDIOBJ(font.0))
                .unwrap_or_else(|| GetStockObject(DEFAULT_GUI_FONT)),
        )
    };
    let mut icon_bounds = *bounds;
    icon_bounds.left += metrics.outer_inset;
    icon_bounds.right -= metrics.outer_inset;
    icon_bounds.top += metrics.outer_inset;
    icon_bounds.bottom = icon_bounds.top + metrics.quick_action_icon_height;
    let accent = if disabled {
        palette.disabled_text
    } else {
        palette.accent
    };
    draw_quick_layered_glyph(
        dc,
        quick_icon,
        item.glyph,
        &icon_bounds,
        foreground,
        accent,
        disabled,
    );
    if !old_font.0.is_null() {
        unsafe {
            SelectObject(dc, old_font);
        }
    }

    let old_font = unsafe {
        SelectObject(
            dc,
            text_font
                .map(|font| HGDIOBJ(font.0))
                .unwrap_or_else(|| GetStockObject(DEFAULT_GUI_FONT)),
        )
    };
    let mut label_bounds = *bounds;
    label_bounds.left += metrics.outer_inset;
    label_bounds.right -= metrics.outer_inset;
    label_bounds.top = icon_bounds.bottom + metrics.quick_action_label_gap;
    label_bounds.bottom -= metrics.outer_inset;
    let (primary, _) = match item.label.find('\t') {
        Some(tab) => (&item.label[..tab], &item.label[tab + 1..]),
        None => (item.label, ""),
    };
    if !primary.is_empty() {
        optically_center_text_bounds(dc, primary, &mut label_bounds);
        let mut wide_primary = wide(primary);
        // SAFETY: label bounds are valid for the call.
        unsafe {
            DrawTextW(
                dc,
                &mut wide_primary,
                &mut label_bounds,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_HIDEPREFIX,
            );
        }
    }
    if !old_font.0.is_null() {
        unsafe {
            SelectObject(dc, old_font);
        }
    }
    // SAFETY: restores the attributes captured above.
    unsafe {
        SetTextColor(dc, old_text_color);
        SetBkMode(dc, windows::Win32::Graphics::Gdi::BACKGROUND_MODE(
            old_background_mode as u32,
        ));
    }
    true
}

/// Draws a compact inline action.
#[allow(clippy::too_many_arguments)]
pub fn draw_inline_action(
    dc: HDC,
    text_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
    icon_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
    item: &ItemView<'_>,
    bounds: &RECT,
    item_state: u32,
    palette: &Palette,
    metrics: &Metrics,
) -> bool {
    if dc.0.is_null() || bounds.right <= bounds.left || bounds.bottom <= bounds.top {
        return false;
    }

    fill_solid_rect(dc, bounds, palette.background);
    let disabled = item_state & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
    let selected = item_state & ODS_SELECTED.0 != 0 || item.checked;
    if selected && !disabled {
        let mut selection = *bounds;
        selection.left += metrics.outer_inset;
        selection.right -= metrics.outer_inset;
        selection.top += metrics.selection_inset_y;
        selection.bottom -= metrics.selection_inset_y;
        fill_rounded_rect(dc, &selection, metrics.selection_radius, palette.hover_background);
    }

    let foreground = if disabled {
        palette.disabled_text
    } else if item.checked {
        palette.accent
    } else {
        palette.text
    };
    // SAFETY: the DC is valid and text attributes are restored below.
    let old_mode = unsafe { SetBkMode(dc, TRANSPARENT) };
    let old_color = unsafe { SetTextColor(dc, foreground) };
    let has_glyph = !item.glyph.is_empty();
    let has_label = !item.label.is_empty();
    if has_glyph {
        let old_font = unsafe {
            SelectObject(
                dc,
                icon_font
                    .map(|font| HGDIOBJ(font.0))
                    .unwrap_or_else(|| GetStockObject(DEFAULT_GUI_FONT)),
            )
        };
        let mut glyph_bounds = *bounds;
        if has_label {
            glyph_bounds.left += metrics.left_padding;
            glyph_bounds.right = glyph_bounds.left + metrics.icon_column_width;
        } else {
            glyph_bounds.left += metrics.outer_inset * 2;
            glyph_bounds.right -= metrics.outer_inset * 2;
        }
        draw_glyph_layer(dc, item.glyph, &glyph_bounds, foreground, None);
        if !old_font.0.is_null() {
            unsafe {
                SelectObject(dc, old_font);
            }
        }
    }
    if has_label {
        let old_font = unsafe {
            SelectObject(
                dc,
                text_font
                    .map(|font| HGDIOBJ(font.0))
                    .unwrap_or_else(|| GetStockObject(DEFAULT_GUI_FONT)),
            )
        };
        let mut label_bounds = *bounds;
        label_bounds.left += if has_glyph {
            metrics.left_padding + metrics.icon_column_width + metrics.text_gap
        } else {
            metrics.outer_inset * 2
        };
        label_bounds.right -= metrics.outer_inset * 2;
        optically_center_text_bounds(dc, item.label, &mut label_bounds);
        let mut wide_label = wide(item.label);
        let format = if has_glyph { DT_LEFT } else { DT_CENTER }
            | DT_VCENTER
            | DT_SINGLELINE
            | DT_END_ELLIPSIS
            | DT_NOPREFIX;
        // SAFETY: label bounds are valid for the call.
        unsafe {
            DrawTextW(dc, &mut wide_label, &mut label_bounds, format);
        }
        if !old_font.0.is_null() {
            unsafe {
                SelectObject(dc, old_font);
            }
        }
    }
    // SAFETY: restores the attributes captured above.
    unsafe {
        SetTextColor(dc, old_color);
        SetBkMode(dc, windows::Win32::Graphics::Gdi::BACKGROUND_MODE(
            old_mode as u32,
        ));
    }
    true
}

/// Draws the search field row.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_input(
    dc: HDC,
    text_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
    icon_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
    item: &ItemView<'_>,
    input: &TextInputView<'_>,
    bounds: &RECT,
    palette: &Palette,
    metrics: &Metrics,
) -> bool {
    if dc.0.is_null() || bounds.right <= bounds.left || bounds.bottom <= bounds.top {
        return false;
    }

    fill_solid_rect(dc, bounds, palette.background);
    let mut field = *bounds;
    field.left += metrics.outer_inset;
    field.right -= metrics.outer_inset;
    field.top += metrics.selection_inset_y;
    field.bottom -= metrics.selection_inset_y;

    let brush = unsafe { CreateSolidBrush(palette.hover_background) };
    let pen = unsafe {
        CreatePen(
            PS_SOLID,
            1,
            if input.focused {
                palette.accent
            } else {
                palette.separator
            },
        )
    };
    if !brush.0.is_null() && !pen.0.is_null() {
        // SAFETY: both GDI objects are selected out and deleted below.
        unsafe {
            let old_brush = SelectObject(dc, HGDIOBJ(brush.0));
            let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
            let radius = metrics.selection_radius * 2;
            let _ = RoundRect(
                dc,
                field.left,
                field.top,
                field.right,
                field.bottom,
                radius,
                radius,
            );
            SelectObject(dc, old_pen);
            SelectObject(dc, old_brush);
        }
    }
    unsafe {
        if !pen.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
        if !brush.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }

    let old_mode = unsafe { SetBkMode(dc, TRANSPARENT) };
    let mut glyph_bounds = field;
    glyph_bounds.left += metrics.left_padding / 2;
    glyph_bounds.right = glyph_bounds.left + metrics.icon_column_width;
    let old_font = unsafe {
        SelectObject(
            dc,
            icon_font
                .map(|font| HGDIOBJ(font.0))
                .unwrap_or_else(|| GetStockObject(DEFAULT_GUI_FONT)),
        )
    };
    draw_glyph_layer(dc, item.glyph, &glyph_bounds, palette.disabled_text, Some(&field));
    if !old_font.0.is_null() {
        unsafe {
            SelectObject(dc, old_font);
        }
    }

    let composition = input.composition_text;
    let committed = input.text;
    // C++ `wstring::size()` operates on UTF-16 units; cursors are unit offsets.
    let committed_wide: Vec<u16> = committed.encode_utf16().collect();
    let cursor = input.cursor.min(committed_wide.len());
    let anchor = input.selection_anchor.min(committed_wide.len());
    let selection_start_units = cursor.min(anchor);
    let selection_end_units = cursor.max(anchor);
    let composition_wide: Vec<u16> = composition.encode_utf16().collect();
    let mut display_wide = committed_wide.clone();
    let mut display_cursor = cursor;
    let mut composition_start = 0usize;
    if !composition_wide.is_empty() {
        display_wide = committed_wide[..selection_start_units].to_vec();
        display_wide.extend_from_slice(&composition_wide);
        display_wide.extend_from_slice(&committed_wide[selection_end_units..]);
        composition_start = selection_start_units;
        display_cursor =
            composition_start + input.composition_cursor.min(composition_wide.len());
    }
    let showing_placeholder = display_wide.is_empty() && !input.focused;
    let visible_text_wide = if showing_placeholder {
        item.label.encode_utf16().collect::<Vec<u16>>()
    } else {
        display_wide.clone()
    };
    let mut text_bounds = field;
    text_bounds.left = glyph_bounds.right + metrics.text_gap;
    text_bounds.right -= metrics.right_padding;
    let old_color = unsafe {
        SetTextColor(
            dc,
            if showing_placeholder {
                palette.disabled_text
            } else {
                palette.text
            },
        )
    };
    let old_font = unsafe {
        SelectObject(
            dc,
            text_font
                .map(|font| HGDIOBJ(font.0))
                .unwrap_or_else(|| GetStockObject(DEFAULT_GUI_FONT)),
        )
    };

    let measure_prefix = |length: usize| -> i32 {
        let safe_length = length.min(display_wide.len());
        if safe_length == 0 {
            return 0;
        }
        let mut size = SIZE::default();
        // SAFETY: the prefix is within the display buffer.
        unsafe {
            let _ = GetTextExtentPoint32W(dc, &display_wide[..safe_length], &mut size);
        }
        size.cx
    };
    let available_width = (text_bounds.right - text_bounds.left).max(1);
    let caret_advance = measure_prefix(display_cursor);
    let horizontal_offset = (caret_advance - available_width + metrics.outer_inset * 2).max(0);
    let mut draw_bounds = text_bounds;
    draw_bounds.left -= horizontal_offset;
    draw_bounds.right += horizontal_offset;
    optically_center_text_bounds(
        dc,
        &String::from_utf16_lossy(&visible_text_wide),
        &mut draw_bounds,
    );
    let saved_dc = unsafe { SaveDC(dc) };
    // SAFETY: clipping bounds come from the valid field rectangle.
    unsafe {
        let _ = IntersectClipRect(
            dc,
            text_bounds.left,
            text_bounds.top,
            text_bounds.right,
            text_bounds.bottom,
        );
    }

    if input.focused && composition.is_empty() && cursor != anchor {
        let mut selection = text_bounds;
        selection.left += measure_prefix(selection_start_units) - horizontal_offset;
        selection.right =
            text_bounds.left + measure_prefix(selection_end_units) - horizontal_offset;
        selection.top += metrics.outer_inset;
        selection.bottom -= metrics.outer_inset;
        let selection_brush = unsafe { CreateSolidBrush(palette.separator) };
        if !selection_brush.0.is_null() {
            // SAFETY: the brush is deleted right after the fill.
            unsafe {
                FillRect(dc, &selection, selection_brush);
                let _ = DeleteObject(HGDIOBJ(selection_brush.0));
            }
        }
    }

    if !visible_text_wide.is_empty() {
        let mut visible_text = visible_text_wide.clone();
        // SAFETY: the text bounds are valid for the call.
        unsafe {
            DrawTextW(
                dc,
                &mut visible_text,
                &mut draw_bounds,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
    }

    if input.focused && !composition_wide.is_empty() {
        let composition_left =
            text_bounds.left + measure_prefix(composition_start) - horizontal_offset;
        let composition_right = text_bounds.left
            + measure_prefix(composition_start + composition_wide.len())
            - horizontal_offset;
        let composition_pen = unsafe { CreatePen(PS_SOLID, 1, palette.text) };
        if !composition_pen.0.is_null() {
            // SAFETY: the pen is released below.
            unsafe {
                let old_pen = SelectObject(dc, HGDIOBJ(composition_pen.0));
                let y = text_bounds.bottom - metrics.outer_inset;
                let _ = MoveToEx(dc, composition_left, y, None);
                let _ = LineTo(
                    dc,
                    (composition_left + 1).max(composition_right),
                    y,
                );
                SelectObject(dc, old_pen);
                let _ = DeleteObject(HGDIOBJ(composition_pen.0));
            }
        }
    }

    if input.focused && input.caret_visible {
        let caret_x = (text_bounds.left + caret_advance - horizontal_offset)
            .clamp(text_bounds.left, (text_bounds.right - 1).max(text_bounds.left));
        let caret_pen = unsafe { CreatePen(PS_SOLID, 1, palette.accent) };
        if !caret_pen.0.is_null() {
            // SAFETY: the pen is released below.
            unsafe {
                let old_pen = SelectObject(dc, HGDIOBJ(caret_pen.0));
                let _ = MoveToEx(dc, caret_x, field.top + metrics.outer_inset, None);
                let _ = LineTo(dc, caret_x, field.bottom - metrics.outer_inset);
                SelectObject(dc, old_pen);
                let _ = DeleteObject(HGDIOBJ(caret_pen.0));
            }
        }
    }
    unsafe {
        let _ = RestoreDC(dc, saved_dc);
        if !old_font.0.is_null() {
            SelectObject(dc, old_font);
        }
        SetTextColor(dc, old_color);
        SetBkMode(
            dc,
            windows::Win32::Graphics::Gdi::BACKGROUND_MODE(old_mode as u32),
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_switches_with_theme() {
        assert_eq!(resolve_palette(true).background, rgb(250, 250, 250));
        assert_eq!(resolve_palette(false).background, rgb(44, 44, 44));
        assert_eq!(resolve_palette(false).accent, rgb(96, 205, 255));
    }

    #[test]
    fn metrics_scale_with_dpi() {
        let metrics = resolve_metrics(192);
        assert_eq!(metrics.row_height, 64);
        assert_eq!(metrics.minimum_width, 384);
        assert_eq!(resolve_metrics(0).row_height, 32);
    }

    #[test]
    fn quick_glyphs_use_fluent_private_use_codepoints() {
        assert_eq!(resolve_quick_glyph(MenuQuickIcon::Paste, ""), "\u{F2D5}");
        assert_eq!(resolve_quick_glyph(MenuQuickIcon::Rename, ""), "\u{F0A39}");
        assert_eq!(resolve_quick_glyph(MenuQuickIcon::FontGlyph, "fallback"), "");
    }
}
