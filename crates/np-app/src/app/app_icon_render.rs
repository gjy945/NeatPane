//! Port of the legacy `src/app/app_icon_render.cpp`.
//!
//! Shell-icon decoration, privacy placeholders and quick-navigation icons.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_DRAW_TEXT_OPTIONS_NONE,
};
use windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL;
use windows::Win32::UI::Controls::{IImageList, ILD_PRESERVEALPHA, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    SHGetImageList, SHGetStockIconInfo, SHGSI_ICON, SHIL_EXTRALARGE, SHIL_JUMBO, SHIL_LARGE,
    SHSTOCKICONINFO, SIID_LINK,
};
use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    ICON_BEAUTIFY_CORNER_RADIUS_RATIO, ICON_BITMAP_SIZE,
};
use crate::utils::{create_alpha_bitmap_from_icon, create_fa_text_format};

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

impl DesktopApp {
    /// Legacy `GetBeautifiedIconCornerRadius`.
    #[must_use]
    pub(crate) fn get_beautified_icon_corner_radius(width: i32, height: i32) -> f32 {
        (6.0f32).max(width.min(height) as f32 * ICON_BEAUTIFY_CORNER_RADIUS_RATIO)
    }

    /// Legacy `DrawBeautifiedIconPlate`.
    pub(crate) fn draw_beautified_icon_plate(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        fill: D2D1_COLOR_F,
        border: D2D1_COLOR_F,
        stroke_width: f32,
    ) {
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return;
        }
        let radius = Self::get_beautified_icon_corner_radius(
            rect.right - rect.left,
            rect.bottom - rect.top,
        )
        .min((rect.right - rect.left).min(rect.bottom - rect.top) as f32 * 0.5);
        self.draw_d2d_rounded_rectangle_stroke_impl(
            context,
            rect,
            radius,
            fill,
            border,
            stroke_width,
        );
    }

    /// Legacy `DrawShortcutArrowOverlay`.
    pub(crate) fn draw_shortcut_arrow_overlay(
        &self,
        context: &ID2D1RenderTarget,
        icon_rect: RECT,
        alpha: f32,
    ) {
        if self.icon_beautify_enabled {
            let icon_height = (icon_rect.bottom - icon_rect.top).max(1);
            let scale = icon_height as f32 / 64.0;
            let pad = (2.0 * scale).round().max(1.0) as i32;
            let icon_width = (icon_rect.right - icon_rect.left).max(1);
            let badge_size = ((17.0 * scale).round() as i32).clamp(9, icon_width.max(9));
            let badge = RECT {
                left: icon_rect.left + pad,
                top: icon_rect.bottom - badge_size - pad,
                right: icon_rect.left + pad + badge_size,
                bottom: icon_rect.bottom - pad,
            };
            let left = badge.left as f32;
            let top = badge.top as f32;
            let right = badge.right as f32;
            let bottom = badge.bottom as f32;
            let size = right - left;
            self.ensure_brush_cache(context);
            let Some(fill) = self.cached_brush(context, color(0.86, 0.89, 0.94, 0.96 * alpha))
            else {
                return;
            };
            let Some(stroke) = self.cached_brush(context, color(0.54, 0.61, 0.72, 0.58 * alpha))
            else {
                return;
            };
            let Some(arrow) = self.cached_brush(context, color(0.18, 0.30, 0.48, 0.92 * alpha))
            else {
                return;
            };
            let ellipse = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                point: windows_numerics::Vector2 {
                    X: (left + right) * 0.5,
                    Y: (top + bottom) * 0.5,
                },
                radiusX: size * 0.5,
                radiusY: size * 0.5,
            };
            let stroke_width = (1.1 * scale).max(1.0);
            let line_width = (size * 0.11).max(1.0);
            // SAFETY: drawing on the render target that owns the brushes.
            unsafe {
                context.FillEllipse(&ellipse, &fill);
                context.DrawEllipse(&ellipse, &stroke, stroke_width, None);
                let start = windows_numerics::Vector2 {
                    X: left + size * 0.30,
                    Y: top + size * 0.70,
                };
                let end = windows_numerics::Vector2 {
                    X: left + size * 0.70,
                    Y: top + size * 0.30,
                };
                context.DrawLine(start, end, &arrow, line_width, None);
                context.DrawLine(
                    end,
                    windows_numerics::Vector2 {
                        X: left + size * 0.46,
                        Y: top + size * 0.30,
                    },
                    &arrow,
                    line_width,
                    None,
                );
                context.DrawLine(
                    end,
                    windows_numerics::Vector2 {
                        X: left + size * 0.70,
                        Y: top + size * 0.54,
                    },
                    &arrow,
                    line_width,
                    None,
                );
            }
            return;
        }

        let Some(bitmap) = self.shortcut_arrow_bitmap(context) else {
            return;
        };
        let scale = (icon_rect.bottom - icon_rect.top) as f32 / 64.0;
        let arrow_size = ((30.0 * scale + 0.5) as i32).max(10);
        let arrow_x = icon_rect.left;
        let arrow_y = icon_rect.bottom - arrow_size;
        let destination = windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
            left: arrow_x as f32,
            top: arrow_y as f32,
            right: (arrow_x + arrow_size) as f32,
            bottom: (arrow_y + arrow_size) as f32,
        };
        // SAFETY: drawing on the render target that owns the bitmap.
        unsafe {
            context.DrawBitmap(
                &bitmap,
                Some(&destination),
                alpha,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }

    fn shortcut_arrow_bitmap(&self, context: &ID2D1RenderTarget) -> Option<ID2D1Bitmap> {
        if let Some(cached) = self.shortcut_arrow_bitmap.borrow().as_ref() {
            return Some(cached.clone());
        }
        let mut info = SHSTOCKICONINFO {
            cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32,
            ..SHSTOCKICONINFO::default()
        };
        // SAFETY: stock icon query with a writable output structure.
        if unsafe { SHGetStockIconInfo(SIID_LINK, SHGSI_ICON, &mut info) }.is_err()
            || info.hIcon.0.is_null()
        {
            return None;
        }
        let icon = info.hIcon;
        // SAFETY: the icon handle is valid until DestroyIcon below.
        let bitmap = create_alpha_bitmap_from_icon(Some(icon), ICON_BITMAP_SIZE, ICON_BITMAP_SIZE);
        // SAFETY: the stock icon is owned by this call.
        let _ = unsafe { DestroyIcon(icon) };
        let (bitmap, _size) = bitmap?;
        let created = self.create_d2d_bitmap_from_hbitmap(bitmap, false)?;
        let created = windows::core::Interface::cast::<ID2D1Bitmap>(&created).ok()?;
        // SAFETY: the alpha bitmap is owned here.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::DeleteObject(bitmap.into());
        }
        *self.shortcut_arrow_bitmap.borrow_mut() = Some(created.clone());
        let _ = context;
        Some(created)
    }

    /// Legacy `DrawPrivacyFaIcon`.
    pub(crate) fn draw_privacy_fa_icon(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        directory: bool,
    ) {
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return;
        }
        let luminance = self.icon_beautify_bg_start_r * 0.2126
            + self.icon_beautify_bg_start_g * 0.7152
            + self.icon_beautify_bg_start_b * 0.0722;
        let fill = color(
            self.icon_beautify_bg_start_r,
            self.icon_beautify_bg_start_g,
            self.icon_beautify_bg_start_b,
            self.icon_beautify_bg_opacity,
        );
        let border = if luminance > 0.58 {
            color(0.62, 0.66, 0.72, self.icon_beautify_bg_opacity)
        } else {
            color(0.78, 0.82, 0.90, self.icon_beautify_bg_opacity)
        };
        self.draw_beautified_icon_plate(context, rect, fill, border, 1.0);
        let font_size = (rect.right - rect.left)
            .min(rect.bottom - rect.top) as f32
            * 0.52;
        let Some(format) = create_fa_text_format(self.dwrite_factory.as_ref(), font_size) else {
            return;
        };
        let glyph = if directory { "\u{f07b}" } else { "\u{f15b}" };
        let wide: Vec<u16> = glyph.encode_utf16().collect();
        let destination = Self::to_d2d_rect_impl(rect);
        let Some(brush) = self.cached_brush(context, color(1.0, 219.0 / 255.0, 118.0 / 255.0, 0.94))
        else {
            return;
        };
        // SAFETY: drawing on the render target that owns the brush.
        unsafe {
            context.DrawText(
                &wide,
                &format,
                &destination,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    /// Legacy `DrawPlaceholderIcon`.
    pub(crate) fn draw_placeholder_icon(
        &self,
        context: &ID2D1RenderTarget,
        system_icon_index: i32,
        icon_rect: RECT,
        alpha: f32,
    ) {
        self.draw_placeholder_icon_allow_beautify(
            context,
            system_icon_index,
            icon_rect,
            alpha,
            true,
        );
    }

    /// Legacy `DrawPlaceholderIcon` with the `allowBeautify` argument.
    pub(crate) fn draw_placeholder_icon_allow_beautify(
        &self,
        context: &ID2D1RenderTarget,
        system_icon_index: i32,
        icon_rect: RECT,
        alpha: f32,
        allow_beautify: bool,
    ) {
        if system_icon_index < 0 {
            return;
        }
        let beautify = allow_beautify && self.icon_beautify_enabled;
        let cache_key = ((system_icon_index as u32 as u64) << 1) | u64::from(beautify);
        // Clone the cached handle out before the potential cache insertion so
        // the immutable `Ref` is dropped: the borrow would otherwise live for
        // the whole `if let` (including the `else` branch) and panic the
        // `borrow_mut` below.
        let cached = self.placeholder_icon_cache.borrow().get(&cache_key).cloned();
        let bitmap = if let Some(cached) = cached {
            cached
        } else {
            let Some(created) = self.load_image_list_icon(
                system_icon_index,
                ICON_BITMAP_SIZE,
                ICON_BITMAP_SIZE,
                beautify,
            ) else {
                return;
            };
            self.placeholder_icon_cache
                .borrow_mut()
                .insert(cache_key, created.clone());
            created
        };
        let destination = Self::to_d2d_rect_impl(icon_rect);
        // SAFETY: drawing on the render target that owns the bitmap.
        unsafe {
            context.DrawBitmap(
                &bitmap,
                Some(&destination),
                alpha,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }

    /// Legacy `DrawQuickNavSysIcon`.
    pub(crate) fn draw_quick_nav_sys_icon(
        &self,
        context: &ID2D1RenderTarget,
        system_icon_index: i32,
        destination: RECT,
    ) {
        if system_icon_index < 0 {
            return;
        }
        // Drop the immutable borrow before the cache insert (see
        // `draw_placeholder_icon_allow_beautify`).
        let cached = self
            .quick_nav_sys_icon_cache
            .borrow()
            .get(&system_icon_index)
            .cloned();
        let bitmap = if let Some(cached) = cached {
            cached
        } else {
            let Some(created) =
                self.load_image_list_icon(system_icon_index, 48, 48, self.icon_beautify_enabled)
            else {
                return;
            };
            self.quick_nav_sys_icon_cache
                .borrow_mut()
                .insert(system_icon_index, created.clone());
            created
        };
        let rect = Self::to_d2d_rect_impl(destination);
        // SAFETY: drawing on the render target that owns the bitmap.
        unsafe {
            context.DrawBitmap(
                &bitmap,
                Some(&rect),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }

    fn load_image_list_icon(
        &self,
        index: i32,
        width: i32,
        height: i32,
        beautify: bool,
    ) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap> {
        let flags = ILD_TRANSPARENT.0 | ILD_PRESERVEALPHA.0;
        let image_list = load_image_list(SHIL_JUMBO)
            .or_else(|| load_image_list(SHIL_EXTRALARGE))
            .or_else(|| load_image_list(SHIL_LARGE))?;
        // SAFETY: COM call on a live image list.
        let icon = unsafe { image_list.GetIcon(index, flags) }.ok()?;
        if icon.0.is_null() {
            return None;
        }
        // SAFETY: the icon handle is valid until DestroyIcon below.
        let bitmap = create_alpha_bitmap_from_icon(Some(icon), width, height);
        // SAFETY: the icon is owned by this call.
        let _ = unsafe { DestroyIcon(icon) };
        let (bitmap, _size) = bitmap?;
        let created = self.create_d2d_bitmap_from_hbitmap(bitmap, beautify);
        // SAFETY: the alpha bitmap is owned here.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::DeleteObject(bitmap.into());
        }
        let created = created?;
        windows::core::Interface::cast::<ID2D1Bitmap>(&created).ok()
    }
}

fn load_image_list(size: u32) -> Option<IImageList> {
    // SAFETY: shell image list query; the interface is owned here.
    unsafe { SHGetImageList::<IImageList>(size as i32) }.ok()
}
