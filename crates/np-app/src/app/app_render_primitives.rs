//! Port of the legacy `src/app/app_render_primitives.cpp` and the shared
//! color helpers from `src/app/app_render_geometry.cpp`.
//!
//! The brush cache lives behind `RefCell` because the legacy class mutates it
//! from `const`-looking item draw callbacks.

use std::collections::HashMap;

use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1BitmapBrush1, ID2D1DeviceContext, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1,
    D2D1_EXTEND_MODE_WRAP, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows_numerics::Matrix3x2;

use crate::app::desktop_app::DesktopApp;
use crate::personalization::PersonalizationSettings;
use crate::utils::is_rect_empty_rect;

/// Legacy `D2DColorBrushKey`: 16-bit quantized RGBA packed into 64 bits.
#[must_use]
pub fn d2d_color_brush_key(color: D2D1_COLOR_F) -> u64 {
    let quantize = |value: f32| -> u64 { (value.clamp(0.0, 1.0) * 65535.0).round() as u64 };
    quantize(color.r)
        | (quantize(color.g) << 16)
        | (quantize(color.b) << 32)
        | (quantize(color.a) << 48)
}

/// Legacy `ToD2DColor`: `COLORREF` is `0x00BBGGRR`.
#[must_use]
pub fn to_d2d_color(color: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (color & 0xff) as f32 / 255.0,
        g: ((color >> 8) & 0xff) as f32 / 255.0,
        b: ((color >> 16) & 0xff) as f32 / 255.0,
        a: alpha,
    }
}

impl DesktopApp {
    /// Legacy `ToD2DRect`.
    #[must_use]
    pub(crate) fn to_d2d_rect_impl(rect: RECT) -> D2D_RECT_F {
        D2D_RECT_F {
            left: rect.left as f32,
            top: rect.top as f32,
            right: rect.right as f32,
            bottom: rect.bottom as f32,
        }
    }

    fn rounded_rect(rect: RECT, radius: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT {
            rect: Self::to_d2d_rect_impl(rect),
            radiusX: radius.max(0.0),
            radiusY: radius.max(0.0),
        }
    }

    pub(crate) fn ensure_brush_cache(&self, context: &ID2D1RenderTarget) {
        let key = context.as_raw() as usize;
        if self.brush_cache_context.get() != key || self.brush_cache.borrow().len() >= 512 {
            self.brush_cache.borrow_mut().clear();
            self.brush_cache_context.set(key);
        }
    }

    pub(crate) fn cached_brush(
        &self,
        context: &ID2D1RenderTarget,
        color: D2D1_COLOR_F,
    ) -> Option<ID2D1SolidColorBrush> {
        let key = d2d_color_brush_key(color);
        if let Some(brush) = self.brush_cache.borrow().get(&key) {
            return Some(brush.clone());
        }
        // SAFETY: the color pointer is valid for the call; the brush is owned
        // by the cache afterwards.
        let brush = unsafe { context.CreateSolidColorBrush(&color, None) }.ok()?;
        self.brush_cache.borrow_mut().insert(key, brush.clone());
        Some(brush)
    }

    /// Legacy `DrawD2DRoundedRectangle`.
    pub(crate) fn draw_d2d_rounded_rectangle_impl(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
    ) {
        self.draw_d2d_rounded_rectangle_stroke_impl(context, rect, radius, fill, stroke, 1.0);
    }

    /// Rounded rectangle with an explicit stroke width.
    pub(crate) fn draw_d2d_rounded_rectangle_stroke_impl(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
        stroke_width: f32,
    ) {
        if is_rect_empty_rect(&rect) {
            return;
        }
        self.ensure_brush_cache(context);
        let rounded = Self::rounded_rect(rect, radius);
        if fill.a > 0.0 {
            if let Some(brush) = self.cached_brush(context, fill) {
                // SAFETY: the brush and geometry outlive the call.
                unsafe {
                    context.FillRoundedRectangle(&rounded, &brush);
                }
            }
        }
        if stroke.a > 0.0 {
            if let Some(brush) = self.cached_brush(context, stroke) {
                // SAFETY: the brush and geometry outlive the call.
                unsafe {
                    context.DrawRoundedRectangle(&rounded, &brush, stroke_width, None);
                }
            }
        }
    }

    /// Legacy `DrawD2DFilledRectangle`.
    pub(crate) fn draw_d2d_filled_rectangle(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
    ) {
        if is_rect_empty_rect(&rect) {
            return;
        }
        self.ensure_brush_cache(context);
        let rectangle = Self::to_d2d_rect_impl(rect);
        if fill.a > 0.0 {
            if let Some(brush) = self.cached_brush(context, fill) {
                // SAFETY: the brush and geometry outlive the call.
                unsafe {
                    context.FillRectangle(&rectangle, &brush);
                }
            }
        }
        if stroke.a > 0.0 {
            if let Some(brush) = self.cached_brush(context, stroke) {
                // SAFETY: the brush and geometry outlive the call.
                unsafe {
                    context.DrawRectangle(&rectangle, &brush, 1.0, None);
                }
            }
        }
    }

    /// Legacy `DrawWidgetPanelBackground` (accent/noise/border portion; the
    /// native glass registration belongs to `desktop_backdrop_compositor.rs`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_widget_panel_background_impl(
        &self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        border: D2D1_COLOR_F,
        selected: bool,
        stroke_width: f32,
        appearance_override: Option<&PersonalizationSettings>,
        register_backdrop: bool,
    ) {
        if is_rect_empty_rect(&frame) {
            return;
        }
        let personalization = appearance_override
            .cloned()
            .unwrap_or_else(|| self.get_resolved_personalization());
        let radius = radius.max(0.0);

        // 原生毛玻璃由下层 CompositionBackdropBrush 提供，本层只绘制色调和装饰。
        if personalization.glass_enabled && register_backdrop {
            self.desktop_backdrop_compositor.borrow_mut().add_panel(
                frame,
                radius,
                personalization.glass_blur_radius,
            );
        }
        let rounded = Self::rounded_rect(frame, radius);

        if fill.a > 0.0 {
            if let Some(brush) = self.cached_brush(context, fill) {
                // SAFETY: the brush and geometry outlive the call.
                unsafe {
                    context.FillRoundedRectangle(&rounded, &brush);
                }
            }
        }
        if personalization.glass_enabled && personalization.acrylic_enabled {
            let mut screen_origin = windows::Win32::Foundation::POINT::default();
            if !self.hwnd.0.is_null() {
                // SAFETY: only reads the window client origin.
                unsafe {
                    let _ = ClientToScreen(self.hwnd, &mut screen_origin);
                }
            }
            self.draw_acrylic_noise(
                context,
                frame,
                radius,
                personalization.content_theme == 1,
                screen_origin,
            );
        }

        let stroke = if selected {
            D2D1_COLOR_F {
                r: 0.39,
                g: 0.66,
                b: 1.0,
                a: 0.90,
            }
        } else {
            border
        };
        if stroke.a > 0.0 {
            if let Some(brush) = self.cached_brush(context, stroke) {
                // SAFETY: the brush and geometry outlive the call.
                unsafe {
                    context.DrawRoundedRectangle(&rounded, &brush, stroke_width, None);
                }
            }
        }
    }

    /// Legacy `DrawAcrylicNoise`.
    pub(crate) fn draw_acrylic_noise(
        &self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        radius: f32,
        light_theme: bool,
        screen_origin: windows::Win32::Foundation::POINT,
    ) {
        if is_rect_empty_rect(&frame) {
            return;
        }
        const NOISE_SIZE: u32 = 64;
        let context_key = context.as_raw() as usize & !1usize;
        let cache_key = context_key | usize::from(light_theme);
        let brush = {
            let cache = self.acrylic_noise_brush_cache.borrow();
            cache.get(&cache_key).cloned()
        };
        let brush = match brush {
            Some(brush) => brush,
            None => {
                if self.acrylic_noise_brush_cache.borrow().len() >= 8 {
                    self.acrylic_noise_brush_cache.borrow_mut().clear();
                }
                let mut pixels = vec![0u32; (NOISE_SIZE * NOISE_SIZE) as usize];
                let mut state = 0x534E_4F57u32;
                for pixel in &mut pixels {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    let alpha = (2 + ((state >> 24) & 0x06)) as u8;
                    let channel = if light_theme { 0 } else { alpha };
                    *pixel = (u32::from(alpha) << 24)
                        | (u32::from(channel) << 16)
                        | (u32::from(channel) << 8)
                        | u32::from(channel);
                }

                let properties = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    colorContext: std::mem::ManuallyDrop::new(None),
                };
                let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
                    width: NOISE_SIZE,
                    height: NOISE_SIZE,
                };
                // SAFETY: the pixel buffer and properties are valid.
                let Ok(bitmap) = (unsafe {
                    context.CreateBitmap(
                        size,
                        Some(pixels.as_ptr().cast()),
                        NOISE_SIZE * std::mem::size_of::<u32>() as u32,
                        &properties,
                    )
                }) else {
                    return;
                };
                let brush_properties = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_WRAP,
                    extendModeY: D2D1_EXTEND_MODE_WRAP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                };
                // SAFETY: `bitmap` is live and the properties are valid.
                let Ok(brush) =
                    (unsafe { context.CreateBitmapBrush(&bitmap, Some(&brush_properties), None) })
                else {
                    return;
                };
                self.acrylic_noise_brush_cache
                    .borrow_mut()
                    .insert(cache_key, brush.clone());
                brush
            }
        };

        let transform =
            Matrix3x2::translation(-(screen_origin.x as f32), -(screen_origin.y as f32));
        let rounded = Self::rounded_rect(frame, radius);
        // SAFETY: the cached bitmap brush and geometry are live.
        unsafe {
            brush.SetTransform(&transform);
            context.FillRoundedRectangle(&rounded, &brush);
        }
    }

    /// Legacy `DrawGlassBorder` themed fallback stroke used when the native
    /// glass compositor is unavailable.
    pub(crate) fn draw_glass_border_fallback(
        &self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        radius: f32,
        color: D2D1_COLOR_F,
        stroke_width: f32,
    ) -> bool {
        self.draw_d2d_rounded_rectangle_stroke_impl(
            context,
            frame,
            radius,
            D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            },
            color,
            stroke_width,
        );
        true
    }
}

/// Compatibility helper for render modules that key brushes by color.
#[allow(dead_code)]
fn _keys(colors: &[D2D1_COLOR_F]) -> Vec<u64> {
    colors.iter().copied().map(d2d_color_brush_key).collect()
}

/// Keeps `ID2D1BitmapBrush1`/`HashMap` referenced by the cache type.
#[allow(dead_code)]
type _NoiseCache = HashMap<usize, ID2D1BitmapBrush1>;
