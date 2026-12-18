//! Independent top status bar (floating capsule, MVP-0).
//!
//! The bar is a separate no-activate tool window rendered through DirectComposition
//! and Direct2D. Telemetry comes from `crate::telemetry`; all window/message
//! integration lives in `app/app_top_bar.rs`.

pub mod geometry;
pub mod layout;
pub mod settings;
pub mod theme;

use std::sync::Arc;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionSurface, IDCompositionTarget, IDCompositionVisual2,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::core::PCWSTR;

use crate::telemetry::hub::TelemetryHub;
use crate::top_bar::settings::TopBarSettings;
use crate::top_bar::theme::ThemeTokens;

/// Fixed text formats the top bar uses at one scale. Rebuilt only when the
/// monitor DPI changes.
pub struct TopBarTextFormats {
    pub brand: IDWriteTextFormat,
    pub label: IDWriteTextFormat,
    pub value: IDWriteTextFormat,
    pub time: IDWriteTextFormat,
    pub date: IDWriteTextFormat,
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_format(
    factory: &IDWriteFactory,
    family: &[u16],
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Option<IDWriteTextFormat> {
    let locale = wide_z("");
    // SAFETY: both strings are NUL-terminated and live for the call.
    let format = unsafe {
        factory
            .CreateTextFormat(
                PCWSTR(family.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                PCWSTR(locale.as_ptr()),
            )
            .ok()
    }?;
    // SAFETY: plain setter on a live text format.
    let _ = unsafe { format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP) };
    Some(format)
}

impl TopBarTextFormats {
    pub fn create(factory: &IDWriteFactory, dpi: u32) -> Option<Self> {
        let scale = dpi.max(96) as f32 / 96.0;
        let family = wide_z("Segoe UI");
        Some(Self {
            brand: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 12.5 * scale)?,
            label: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 10.0 * scale)?,
            value: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 12.5 * scale)?,
            time: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 13.0 * scale)?,
            date: create_format(factory, &family, DWRITE_FONT_WEIGHT_NORMAL, 11.0 * scale)?,
        })
    }
}

/// Mutable runtime state of the top bar owned by `DesktopApp`.
pub struct TopBar {
    pub settings: TopBarSettings,
    pub hub: Option<TelemetryHub>,
    pub hwnd: HWND,
    pub target: Option<IDCompositionTarget>,
    pub visual: Option<IDCompositionVisual2>,
    pub surface: Option<IDCompositionSurface>,
    pub surface_width: u32,
    pub surface_height: u32,
    /// Screen-space window rect (capsule inflated by the shadow padding).
    pub window_rect: RECT,
    /// Capsule rect in client pixels.
    pub capsule_client_rect: RECT,
    pub dpi: u32,
    pub visible: bool,
    pub hover_cell: Option<usize>,
    pub hover_target: Option<usize>,
    pub hover_progress: f32,
    pub hover_frame_token: u64,
    pub hover_last_frame_ms: f64,
    /// Last rendered value signature; avoids repainting when nothing changed.
    pub last_signature: String,
    pub light_theme: bool,
    pub tokens: ThemeTokens,
    pub formats: Option<TopBarTextFormats>,
    pub formats_dpi: u32,
    pub monitor_check_counter: u32,
    pub render_error_logged: bool,
    /// Client-pixel hit rects for the hoverable cells from the last layout.
    pub cell_rects: Vec<RECT>,
}

impl Default for TopBar {
    fn default() -> Self {
        Self {
            settings: TopBarSettings::default(),
            hub: None,
            hwnd: HWND::default(),
            target: None,
            visual: None,
            surface: None,
            surface_width: 0,
            surface_height: 0,
            window_rect: RECT::default(),
            capsule_client_rect: RECT::default(),
            dpi: 96,
            visible: false,
            hover_cell: None,
            hover_target: None,
            hover_progress: 0.0,
            hover_frame_token: 0,
            hover_last_frame_ms: 0.0,
            last_signature: String::new(),
            light_theme: true,
            tokens: ThemeTokens::light(),
            formats: None,
            formats_dpi: 0,
            monitor_check_counter: 0,
            render_error_logged: false,
            cell_rects: Vec::new(),
        }
    }
}

impl TopBar {
    pub fn load() -> Self {
        Self {
            settings: TopBarSettings::load(),
            ..Self::default()
        }
    }
}

/// Creates the callback providers use to wake the UI thread. HWND is not
/// `Send`, so only its raw handle value is captured.
pub fn notify_callback(hwnd: HWND, message: u32) -> Arc<dyn Fn() + Send + Sync> {
    let raw = hwnd.0 as isize;
    Arc::new(move || {
        if raw == 0 {
            return;
        }
        let target = HWND(raw as *mut core::ffi::c_void);
        // SAFETY: best-effort coalesced wake-up posted to a live window owned
        // by the UI thread; failure is ignored.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(target),
                message,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
    })
}

/// Helper used by the renderer to build a D2D color from a token.
pub fn color(token: [f32; 4], alpha_scale: f32) -> windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
    windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
        r: token[0],
        g: token[1],
        b: token[2],
        a: (token[3] * alpha_scale).clamp(0.0, 1.0),
    }
}

// Keep the imported brush/context traits referenced for future renderer
// helpers without dead_code noise.
#[allow(dead_code)]
fn _type_anchors(
    _context: &ID2D1DeviceContext,
    _render_target: &ID2D1RenderTarget,
    _brush: &ID2D1SolidColorBrush,
) {
    let _ = DWRITE_FONT_WEIGHT_NORMAL;
}
