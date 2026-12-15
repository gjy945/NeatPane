//! Port of the legacy `src/app/app_quick_navigation_render.cpp`.
//!
//! Quick-navigation DirectWrite and DirectComposition rendering resources.

use std::mem::ManuallyDrop;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, E_UNEXPECTED, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Geometry, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_LAYER_PARAMETERS1, D2D1_ROUNDED_RECT, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice2, IDCompositionDesktopDevice, IDCompositionSurface,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, IDWriteTextFormat3, DWRITE_FONT_AXIS_TAG_WEIGHT, DWRITE_FONT_AXIS_VALUE,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, ClientToScreen, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows_numerics::Matrix3x2;

use crate::app::desktop_app::{
    DesktopApp, QuickNavigationEntryKind, QuickNavigationPointerTarget,
    QuickNavigationPointerTargetKind,
};
use crate::app::app_render_primitives::to_d2d_color;
use crate::app::quick_navigation_helpers::{
    quick_navigation_format_modified_time, quick_navigation_rows_height,
};
use crate::app::quick_navigation_theme::{Rgba, QuickNavTheme, K_QUICK_NAV_DARK, K_QUICK_NAV_LIGHT};
use crate::constants::{QUICK_NAVIGATION_CELL_HEIGHT, QUICK_NAVIGATION_ITEM_ROW_GAP};
use crate::core::item::{DesktopIcon, FolderEntryIcon, ItemRenderHost};
use crate::navigation_settings::QuickNavigationDesktopViewMode;
use crate::quick_navigation_rules::{
    initial_jump_bucket_at, initial_jump_bucket_index, next_quick_navigation_desktop_view_mode,
    quick_navigation_desktop_view_mode_glyph,
};
use crate::types::{DesktopItem, FolderEntry};
use crate::utils::{is_rect_empty_rect, make_rect, write_diagnostic_log_entry, DiagnosticLogLevel};

fn window_valid(window: HWND) -> bool {
    !window.0.is_null() && unsafe { IsWindow(Some(window)) }.as_bool()
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn rgba_to_d2d(color: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a,
    }
}

fn rgb_color(color: u32, alpha: f32) -> D2D1_COLOR_F {
    to_d2d_color(color, alpha)
}

fn rect_f(rect: RECT) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.left as f32,
        top: rect.top as f32,
        right: rect.right as f32,
        bottom: rect.bottom as f32,
    }
}

fn pt_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

fn intersect_rect(a: &RECT, b: &RECT) -> Option<RECT> {
    let result = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    if result.right <= result.left || result.bottom <= result.top {
        None
    } else {
        Some(result)
    }
}

impl DesktopApp {
    /// Legacy `EnsureQuickNavTextFormats`.
    pub(crate) fn ensure_quick_nav_text_formats(&mut self) {
        let Some(factory) = self.dwrite_factory.clone() else {
            return;
        };

        let tab_size = self.quick_nav_scale(14) as f32;
        let item_size = self.quick_nav_scale(13) as f32;
        let path_size = self.quick_nav_scale(11) as f32;
        // Dark mode uses the variable-font weight axis at 100 (Thin) so Segoe UI
        // Variable renders truly thinner than Light (300).
        let item_weight_value = if self.quick_nav_light_theme {
            550.0f32
        } else {
            100.0f32
        };
        let item_weight = DWRITE_FONT_WEIGHT(item_weight_value as i32);

        let fresh = |format: &Option<IDWriteTextFormat>, size: f32, weight: DWRITE_FONT_WEIGHT| {
            let Some(format) = format else {
                return true;
            };
            // SAFETY: COM getters on a live format.
            let (current_size, current_weight) =
                unsafe { (format.GetFontSize(), format.GetFontWeight()) };
            (current_size - size).abs() > 0.01 || current_weight != weight
        };

        if fresh(&self.quick_nav_tab_text_format, tab_size, DWRITE_FONT_WEIGHT(400)) {
            self.quick_nav_tab_text_format = self.create_quick_nav_text_format(
                &factory,
                "Segoe UI",
                tab_size,
                DWRITE_FONT_WEIGHT(400),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
        if fresh(
            &self.quick_nav_item_text_format,
            item_size,
            item_weight,
        ) {
            self.quick_nav_item_text_format = self.create_quick_nav_text_format(
                &factory,
                "Segoe UI Variable",
                item_size,
                item_weight,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
        if fresh(
            &self.quick_nav_path_text_format,
            path_size,
            DWRITE_FONT_WEIGHT(400),
        ) {
            self.quick_nav_path_text_format = self.create_quick_nav_text_format(
                &factory,
                "Segoe UI",
                path_size,
                DWRITE_FONT_WEIGHT(400),
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
        let fluent_stale = match self.quick_nav_fluent_text_format.as_ref() {
            None => true,
            // SAFETY: COM getter on a live format.
            Some(format) => (unsafe { format.GetFontSize() } - tab_size).abs() > 0.01,
        };
        if fluent_stale {
            self.quick_nav_fluent_text_format =
                crate::utils::create_fluent_text_format(Some(&factory), tab_size);
            if let Some(format) = self.quick_nav_fluent_text_format.as_ref() {
                // SAFETY: COM setters on a live format.
                unsafe {
                    let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                }
            }
        }

        if let Some(format) = self.quick_nav_item_text_format.as_ref() {
            if let Ok(format3) = format.cast::<IDWriteTextFormat3>() {
                let axes = [DWRITE_FONT_AXIS_VALUE {
                    axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                    value: item_weight_value,
                }];
                // SAFETY: the axis buffer is valid for the call.
                let _ = unsafe { format3.SetFontAxisValues(&axes) };
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create_quick_nav_text_format(
        &self,
        factory: &windows::Win32::Graphics::DirectWrite::IDWriteFactory,
        family: &str,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        alignment: DWRITE_TEXT_ALIGNMENT,
    ) -> Option<IDWriteTextFormat> {
        let family_wide = wide_z(family);
        let locale = wide_z("");
        // SAFETY: NUL-terminated literals live for the duration of the call.
        let format = unsafe {
            factory.CreateTextFormat(
                PCWSTR(family_wide.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                PCWSTR(locale.as_ptr()),
            )
        }
        .ok()?;
        // SAFETY: COM setters on a live format.
        unsafe {
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = format.SetTextAlignment(alignment);
        }
        Some(format)
    }

    /// Legacy `ResetQuickNavCompositionResources`.
    pub(crate) fn reset_quick_nav_composition_resources(&mut self) {
        self.brush_cache.borrow_mut().clear();
        self.brush_cache_context.set(0);
        self.quick_nav_sys_icon_cache.borrow_mut().clear();
        if let Some(visual) = self.quick_nav_dcomp_visual.as_ref() {
            // SAFETY: clearing the composed content.
            let _ = unsafe {
                let no_content: Option<&windows::core::IUnknown> = None;
                visual.SetContent(no_content)
            };
        }
        self.quick_nav_dcomp_surface = None;
        self.quick_nav_comp_width = 0;
        self.quick_nav_comp_height = 0;
        self.quick_nav_composition_commit_pending = false;
    }

    /// Legacy `RecoverQuickNavCompositionFailure`.
    pub(crate) fn recover_quick_nav_composition_failure(&mut self, stage: &str, hr: i32) {
        write_diagnostic_log_entry(
            &format!(
                "QuickNav {stage} FAILED hr=0x{:08X}; resetting composition surface",
                hr as u32
            ),
            DiagnosticLogLevel::Info,
        );

        self.reset_quick_nav_composition_resources();

        if !self.quick_nav_composition_render_recovery_pending
            && window_valid(self.quick_navigation_hwnd)
        {
            self.quick_nav_composition_render_recovery_pending = true;
            // SAFETY: plain invalidation of the owned host.
            unsafe {
                let _ = InvalidateRect(Some(self.quick_navigation_hwnd), None, false);
            }
        }
    }

    /// Legacy `CreateOrResizeQuickNavCompositionSurface`.
    pub(crate) fn create_or_resize_quick_nav_composition_surface(
        &mut self,
    ) -> windows::core::Result<()> {
        let (Some(d2d_device), true) = (
            self.d2d_device.clone(),
            window_valid(self.quick_navigation_hwnd),
        ) else {
            return Err(windows::core::Error::from(E_UNEXPECTED));
        };

        if self.quick_nav_dcomp_device.is_none() {
            // SAFETY: creates the isolated composition device.
            let device =
                unsafe { DCompositionCreateDevice2::<_, IDCompositionDesktopDevice>(&d2d_device) };
            match device {
                Ok(device) => self.quick_nav_dcomp_device = Some(device),
                Err(error) => {
                    write_diagnostic_log_entry(
                        &format!(
                            "QuickNav create isolated DComp device FAILED hr=0x{:08X}",
                            error.code().0 as u32
                        ),
                        DiagnosticLogLevel::Info,
                    );
                    return Err(error);
                }
            }
        }

        let width =
            (self.quick_navigation_rect.right - self.quick_navigation_rect.left).max(1) as u32;
        let height =
            (self.quick_navigation_rect.bottom - self.quick_navigation_rect.top).max(1) as u32;

        if self.quick_nav_dcomp_target.is_none() {
            let Some(device) = self.quick_nav_dcomp_device.as_ref() else {
                return Err(windows::core::Error::from(E_UNEXPECTED));
            };
            // SAFETY: creates the composition target for the owned host.
            match unsafe { device.CreateTargetForHwnd(self.quick_navigation_hwnd, false) } {
                Ok(target) => self.quick_nav_dcomp_target = Some(target),
                Err(error) => {
                    write_diagnostic_log_entry(
                        &format!(
                            "QuickNav CreateTargetForHwnd FAILED hr=0x{:08X}",
                            error.code().0 as u32
                        ),
                        DiagnosticLogLevel::Info,
                    );
                    return Err(error);
                }
            }
        }
        if self.quick_nav_dcomp_visual.is_none() {
            let Some(device) = self.quick_nav_dcomp_device.as_ref() else {
                return Err(windows::core::Error::from(E_UNEXPECTED));
            };
            // SAFETY: creates the root visual.
            let visual = match unsafe { device.CreateVisual() } {
                Ok(visual) => visual,
                Err(error) => {
                    write_diagnostic_log_entry(
                        &format!(
                            "QuickNav CreateVisual FAILED hr=0x{:08X}",
                            error.code().0 as u32
                        ),
                        DiagnosticLogLevel::Info,
                    );
                    return Err(error);
                }
            };
            if let Some(target) = self.quick_nav_dcomp_target.as_ref() {
                // SAFETY: sets the root visual on the owned target.
                let _ = unsafe { target.SetRoot(&visual) };
            }
            self.quick_nav_dcomp_visual = Some(visual);
        }
        if self.quick_nav_dcomp_effect.is_none() {
            let Some(device) = self.quick_nav_dcomp_device.as_ref() else {
                return Err(windows::core::Error::from(E_UNEXPECTED));
            };
            // SAFETY: creates the opacity effect group.
            let effect = match unsafe { device.CreateEffectGroup() } {
                Ok(effect) => effect,
                Err(error) => {
                    write_diagnostic_log_entry(
                        &format!(
                            "QuickNav CreateEffectGroup FAILED hr=0x{:08X}",
                            error.code().0 as u32
                        ),
                        DiagnosticLogLevel::Info,
                    );
                    return Err(error);
                }
            };
            if let Some(visual) = self.quick_nav_dcomp_visual.as_ref() {
                // SAFETY: attaches the effect to the owned visual.
                if let Err(error) = unsafe { visual.SetEffect(&effect) } {
                    write_diagnostic_log_entry(
                        &format!("QuickNav SetEffect FAILED hr=0x{:08X}", error.code().0 as u32),
                        DiagnosticLogLevel::Info,
                    );
                    return Err(error);
                }
            }
            self.quick_nav_dcomp_effect = Some(effect);
        }

        if self.quick_nav_dcomp_surface.is_some()
            && self.quick_nav_comp_width == width
            && self.quick_nav_comp_height == height
        {
            return Ok(());
        }

        let Some(device) = self.quick_nav_dcomp_device.as_ref() else {
            return Err(windows::core::Error::from(E_UNEXPECTED));
        };
        // SAFETY: creates the composition surface.
        let surface: IDCompositionSurface = match unsafe {
            device.CreateSurface(
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        } {
            Ok(surface) => surface,
            Err(error) => {
                write_diagnostic_log_entry(
                    &format!(
                        "QuickNav CreateSurface {width}x{height} FAILED hr=0x{:08X}",
                        error.code().0 as u32
                    ),
                    DiagnosticLogLevel::Info,
                );
                return Err(error);
            }
        };
        let Some(visual) = self.quick_nav_dcomp_visual.as_ref() else {
            return Err(windows::core::Error::from(E_UNEXPECTED));
        };
        // SAFETY: assigns the surface content.
        if let Err(error) = unsafe { visual.SetContent(&surface) } {
            write_diagnostic_log_entry(
                &format!("QuickNav SetContent FAILED hr=0x{:08X}", error.code().0 as u32),
                DiagnosticLogLevel::Info,
            );
            return Err(error);
        }
        if !self.commit_quick_navigation_composition_frame() {
            write_diagnostic_log_entry(
                "QuickNav CreateSurface queue commit FAILED",
                DiagnosticLogLevel::Info,
            );
            return Err(windows::core::Error::from(E_FAIL));
        }

        self.quick_nav_dcomp_surface = Some(surface);
        self.quick_nav_comp_width = width;
        self.quick_nav_comp_height = height;
        Ok(())
    }

    /// Legacy `PaintQuickNavigationWindow`.
    pub(crate) unsafe fn paint_quick_navigation_window(&mut self, hwnd: HWND) {
        let mut paint = PAINTSTRUCT::default();
        // SAFETY: begins and ends the paint cycle for the quick-navigation host.
        let dc = unsafe { BeginPaint(hwnd, &mut paint) };
        if dc.0.is_null() {
            return;
        }
        if self.quick_nav_composition_paint_in_progress {
            // SAFETY: balances `BeginPaint`.
            let _ = unsafe { EndPaint(hwnd, &paint) };
            // SAFETY: plain invalidation of the owned host.
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            return;
        }
        self.quick_nav_composition_paint_in_progress = true;
        unsafe { self.paint_quick_navigation_window_inner(hwnd) };
        self.quick_nav_composition_paint_in_progress = false;
        // SAFETY: balances `BeginPaint`.
        let _ = unsafe { EndPaint(hwnd, &paint) };
    }

    unsafe fn paint_quick_navigation_window_inner(&mut self, hwnd: HWND) {
        let light_theme = self.quick_nav_light_theme;
        let theme: &QuickNavTheme = if light_theme {
            &K_QUICK_NAV_LIGHT
        } else {
            &K_QUICK_NAV_DARK
        };

        if let Err(error) = self.create_or_resize_quick_nav_composition_surface() {
            self.recover_quick_nav_composition_failure(
                "CreateOrResizeQuickNavCompositionSurface",
                error.code().0,
            );
            return;
        }
        self.apply_quick_navigation_animation_frame();

        let Some(surface) = self.quick_nav_dcomp_surface.clone() else {
            self.recover_quick_nav_composition_failure("BeginDraw", E_FAIL.0);
            return;
        };
        let mut update_offset = POINT::default();
        // SAFETY: draws into the live composition surface.
        let context: ID2D1DeviceContext = match unsafe { surface.BeginDraw(None, &mut update_offset) }
        {
            Ok(context) => context,
            Err(error) => {
                self.recover_quick_nav_composition_failure("BeginDraw", error.code().0);
                return;
            }
        };
        // SAFETY: plain render-state setup on the freshly opened surface.
        unsafe {
            context.SetDpi(96.0, 96.0);
            context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
            let transform = Matrix3x2::translation(
                (update_offset.x - self.quick_navigation_rect.left) as f32,
                (update_offset.y - self.quick_navigation_rect.top) as f32,
            );
            context.SetTransform(&transform);
            context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            context.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
        self.brush_cache.borrow_mut().clear();
        self.brush_cache_context.set(context.as_raw() as usize);

        let Ok(render_target) = context.cast::<ID2D1RenderTarget>() else {
            self.recover_quick_nav_composition_failure("CastRenderTarget", E_FAIL.0);
            return;
        };

        let overlay = self.quick_navigation_rect;
        let window_corner_radius = self.quick_nav_scale(16) as f32 / 2.0;

        let mut window_clip_pushed = false;
        if let Some(factory) = self.d2d_factory.as_ref() {
            let rounded = D2D1_ROUNDED_RECT {
                rect: rect_f(overlay),
                radiusX: window_corner_radius,
                radiusY: window_corner_radius,
            };
            // SAFETY: plain geometry creation.
            if let Ok(geometry) = unsafe { factory.CreateRoundedRectangleGeometry(&rounded) } {
                let parameters = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: rect_f(overlay),
                    geometricMask: ManuallyDrop::new(geometry.cast::<ID2D1Geometry>().ok()),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    ..Default::default()
                };
                // SAFETY: the geometry is alive for the push.
                unsafe {
                    context.PushLayer(
                        &parameters,
                        None::<&windows::Win32::Graphics::Direct2D::ID2D1Layer>,
                    );
                }
                window_clip_pushed = true;
            }
        }
        let window_alpha = self.quick_nav_appearance.widget_alpha.clamp(0.0, 1.0);
        let border_alpha = if self.quick_navigation_animation.is_animating() {
            0.0
        } else {
            self.quick_nav_appearance
                .widget_border_alpha
                .clamp(0.0, 1.0)
        };
        self.draw_d2d_rounded_rectangle_impl(
            &render_target,
            overlay,
            window_corner_radius,
            D2D1_COLOR_F {
                r: self.quick_nav_appearance.widget_bg_r,
                g: self.quick_nav_appearance.widget_bg_g,
                b: self.quick_nav_appearance.widget_bg_b,
                a: window_alpha,
            },
            D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            },
        );
        if self.quick_nav_appearance.glass_enabled && self.quick_nav_appearance.acrylic_enabled {
            let mut screen_origin = POINT::default();
            // SAFETY: plain client-to-screen mapping.
            unsafe {
                let _ = ClientToScreen(hwnd, &mut screen_origin);
            }
            self.draw_acrylic_noise(
                &context,
                overlay,
                self.quick_nav_scale(16) as f32 / 2.0,
                self.quick_nav_appearance.content_theme == 1,
                screen_origin,
            );
        }
        self.draw_d2d_rounded_rectangle_impl(
            &render_target,
            make_rect(
                overlay.left,
                overlay.top,
                overlay.right - 1,
                overlay.bottom - 1,
            ),
            window_corner_radius,
            D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            },
            D2D1_COLOR_F {
                r: self.quick_nav_appearance.widget_border_r,
                g: self.quick_nav_appearance.widget_border_g,
                b: self.quick_nav_appearance.widget_border_b,
                a: border_alpha,
            },
        );

        let searching = !self.get_quick_navigation_effective_search_text().is_empty();
        let collection_indices = self.get_quick_navigation_collection_indices();
        let content_model = self.build_quick_navigation_content_model();
        let mut regions: Vec<crate::app::desktop_app::QuickNavigationHoverRegion> = Vec::new();

        self.quick_navigation_tab_scroll_offset = self.quick_navigation_tab_scroll_offset.clamp(
            0,
            self.get_quick_navigation_max_tab_scroll_offset(overlay),
        );
        self.quick_navigation_scroll_offset = self.quick_navigation_scroll_offset.clamp(
            0,
            self.get_quick_navigation_max_scroll_offset(overlay),
        );
        let item_rects = self.get_quick_navigation_item_rects(overlay, &content_model);
        let entries = &content_model.entries;

        let search_rect = self.get_quick_navigation_search_rect(overlay);
        self.draw_d2d_rounded_rectangle_impl(
            &render_target,
            search_rect,
            self.quick_nav_scale(12) as f32 / 2.0,
            rgb_color(theme.search_bg, 1.0),
            rgb_color(theme.search_border, 1.0),
        );

        if !searching {
            let tabs = self.get_quick_navigation_tabs_rect(overlay);
            let tabs_start = self.get_quick_navigation_tabs_start(overlay);
            let tab_clip_right = tabs.right;
            // Extend the left clip outward so fixed tab corner AA is not cut,
            // while the right stays aligned with the search box.
            let clip_pad = self.quick_nav_scale(8);
            // SAFETY: plain clipped drawing on the surface.
            unsafe {
                context.PushAxisAlignedClip(
                    &rect_f(make_rect(
                        tabs_start - clip_pad,
                        tabs.top,
                        tab_clip_right,
                        tabs.bottom,
                    )),
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
            }

            let tab_count = collection_indices.len() + 2;
            self.update_quick_nav_tab_widths();
            let tab_widths = self.quick_nav_tab_widths.clone();
            let gap = self.quick_nav_scale(8);
            let sep_gap = self.quick_nav_scale(6);
            let fixed_width = if tab_widths.len() >= 2 {
                tab_widths[0] + gap + tab_widths[1]
            } else {
                0
            };
            let scroll_pad = sep_gap + self.quick_nav_scale(1) + gap;
            let calc_tab_pos_x = |tab_index: usize| -> i32 {
                if tab_index == 0 {
                    return tabs_start;
                }
                if tab_index == 1 {
                    return tabs_start + tab_widths[0] + gap;
                }
                let mut x = tabs_start + fixed_width + scroll_pad;
                let mut index = 2;
                while index < tab_index && index < tab_widths.len() {
                    x += tab_widths[index] + gap;
                    index += 1;
                }
                x - self.quick_navigation_tab_scroll_offset
            };

            let mut drag_target_tab = -1i32;
            if self.quick_nav_tab_dragging && self.quick_nav_tab_drag_index != usize::MAX {
                drag_target_tab =
                    self.get_quick_nav_tab_drag_target(self.quick_nav_tab_drag_index, self.quick_nav_tab_drag_delta_x);
            }

            let tab_inset_y = self.quick_nav_scale(3);
            let draw_tab = |app: &Self,
                            render_target: &ID2D1RenderTarget,
                            hover_regions: &mut Vec<crate::app::desktop_app::QuickNavigationHoverRegion>,
                            tab: usize,
                            offset_x: i32| {
                if tab >= tab_widths.len() {
                    return;
                }
                let pos_x = calc_tab_pos_x(tab) + offset_x;
                let tab_w = tab_widths[tab];
                let mut tab_rect =
                    make_rect(pos_x, tabs.top + tab_inset_y, pos_x + tab_w, tabs.bottom - tab_inset_y);
                if tab >= 2 {
                    let scroll_start = tabs_start + fixed_width + scroll_pad;
                    if tab_rect.right <= scroll_start || tab_rect.left >= tab_clip_right {
                        return;
                    }
                } else if tab <= 1 {
                    if tab_rect.right <= tabs_start
                        || tab_rect.left >= tabs_start + fixed_width + sep_gap
                    {
                        return;
                    }
                    tab_rect.right =
                        tab_rect.right.min(tabs_start + fixed_width + sep_gap);
                }
                if !app.quick_nav_tab_dragging && !is_rect_empty_rect(&tab_rect) {
                    hover_regions.push(crate::app::desktop_app::QuickNavigationHoverRegion {
                        bounds: tab_rect,
                        target: QuickNavigationPointerTarget {
                            kind: QuickNavigationPointerTargetKind::Tab,
                            index: tab,
                        },
                    });
                }
                let active = (tab == 0 && app.quick_navigation_active_widget_index == usize::MAX)
                    || (tab == 1 && app.quick_navigation_active_widget_index == usize::MAX - 1)
                    || (tab > 1
                        && app.quick_navigation_active_widget_index == collection_indices[tab - 2]);
                let mut hovered = false;
                if !app.quick_nav_tab_dragging {
                    hovered = pt_in_rect(&tab_rect, app.quick_navigation_last_mouse_point);
                }

                let (fill, stroke) = if app.quick_nav_tab_dragging && tab == app.quick_nav_tab_drag_index {
                    (
                        rgb_color(theme.tab_drag_fill, 0.78),
                        rgb_color(theme.tab_drag_stroke, 0.82),
                    )
                } else {
                    let fill = if active {
                        rgb_color(theme.tab_active_fill, 0.82)
                    } else if hovered {
                        rgb_color(theme.tab_hover_fill, 0.72)
                    } else {
                        rgb_color(theme.tab_default_fill, 0.62)
                    };
                    let stroke = if active {
                        rgb_color(theme.tab_active_stroke, 0.88)
                    } else {
                        rgb_color(theme.tab_default_stroke, 0.72)
                    };
                    (fill, stroke)
                };
                app.draw_d2d_rounded_rectangle_impl(
                    render_target,
                    tab_rect,
                    app.quick_nav_scale(14) as f32 / 2.0,
                    fill,
                    stroke,
                );

                let label = app.get_quick_nav_tab_label(tab);
                let mut text_rect = tab_rect;
                text_rect.left += app.quick_nav_scale(8);
                text_rect.right -= app.quick_nav_scale(8);
                app.draw_d2d_text_ellipsis(
                    render_target,
                    &label,
                    text_rect,
                    app.quick_nav_tab_text_format.as_ref(),
                    if active {
                        rgb_color(crate::app::quick_navigation_theme::rgb(245, 248, 252), 1.0)
                    } else {
                        rgb_color(theme.tab_text, 1.0)
                    },
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            };

            let sep_x = tabs_start + fixed_width + sep_gap;
            let sep_rect = make_rect(
                sep_x,
                tabs.top + self.quick_nav_scale(8),
                sep_x + self.quick_nav_scale(1),
                tabs.bottom - self.quick_nav_scale(8),
            );
            self.draw_d2d_separator(&render_target, sep_rect, rgb_color(theme.tab_separator, 1.0));

            for tab in 0..tab_count.min(2) {
                if self.quick_nav_tab_dragging && tab == self.quick_nav_tab_drag_index {
                    continue;
                }
                let mut offset_x = 0;
                if self.quick_nav_tab_dragging && drag_target_tab >= 1 {
                    let src = self.quick_nav_tab_drag_index;
                    let dst = drag_target_tab;
                    let cur = tab as i32;
                    let shift = if src < tab_widths.len() {
                        tab_widths[src] + gap
                    } else {
                        tab_widths[0] + gap
                    };
                    if cur > src as i32 && cur <= dst {
                        offset_x = -shift;
                    } else if cur < src as i32 && cur >= dst {
                        offset_x = shift;
                    }
                }
                draw_tab(self, &render_target, &mut regions, tab, offset_x);
            }

            let scroll_left = tabs_start + fixed_width + scroll_pad;
            // SAFETY: pairs with the clip push above.
            unsafe {
                context.PopAxisAlignedClip();
                context.PushAxisAlignedClip(
                    &rect_f(make_rect(
                        scroll_left - clip_pad,
                        tabs.top,
                        tab_clip_right,
                        tabs.bottom,
                    )),
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
            }

            for tab in 2..tab_count {
                if self.quick_nav_tab_dragging && tab == self.quick_nav_tab_drag_index {
                    continue;
                }
                let mut offset_x = 0;
                if self.quick_nav_tab_dragging && drag_target_tab >= 1 {
                    let src = self.quick_nav_tab_drag_index;
                    let dst = drag_target_tab;
                    let cur = tab as i32;
                    let shift = if src < tab_widths.len() {
                        tab_widths[src] + gap
                    } else {
                        tab_widths[0] + gap
                    };
                    if cur > src as i32 && cur <= dst {
                        offset_x = -shift;
                    } else if cur < src as i32 && cur >= dst {
                        offset_x = shift;
                    }
                }
                draw_tab(self, &render_target, &mut regions, tab, offset_x);
            }

            if self.quick_nav_tab_dragging
                && self.quick_nav_tab_drag_index != usize::MAX
                && self.quick_nav_tab_drag_index < tab_widths.len()
            {
                let drag_tw = tab_widths[self.quick_nav_tab_drag_index];
                let pos_x = calc_tab_pos_x(self.quick_nav_tab_drag_index)
                    + self.quick_nav_tab_drag_delta_x;
                let mut tab_rect = make_rect(
                    pos_x,
                    tabs.top + tab_inset_y,
                    pos_x + drag_tw,
                    tabs.bottom - tab_inset_y,
                );
                tab_rect.left = tab_rect.left.max(tabs_start);
                tab_rect.right = tab_rect.right.min(tab_clip_right);
                self.draw_d2d_rounded_rectangle_impl(
                    &render_target,
                    tab_rect,
                    self.quick_nav_scale(14) as f32 / 2.0,
                    rgb_color(theme.tab_drag_float_fill, 0.82),
                    rgb_color(theme.tab_drag_float_stroke, 0.88),
                );

                let label = self.get_quick_nav_tab_label(self.quick_nav_tab_drag_index);
                let mut text_rect = tab_rect;
                text_rect.left += self.quick_nav_scale(8);
                text_rect.right -= self.quick_nav_scale(8);
                self.draw_d2d_text_ellipsis(
                    &render_target,
                    &label,
                    text_rect,
                    self.quick_nav_tab_text_format.as_ref(),
                    rgb_color(theme.tab_drag_float_text, 1.0),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );

                if drag_target_tab >= 2
                    && drag_target_tab as usize <= collection_indices.len() + 1
                {
                    let insert_x = calc_tab_pos_x(drag_target_tab as usize);
                    let ind = make_rect(
                        insert_x - gap / 2,
                        tabs.top + self.quick_nav_scale(4),
                        insert_x - gap / 2 + self.quick_nav_scale(2),
                        tabs.bottom - self.quick_nav_scale(4),
                    );
                    self.draw_d2d_separator(
                        &render_target,
                        ind,
                        rgb_color(theme.tab_drag_indicator, 1.0),
                    );
                }
            }

            // SAFETY: pairs with the second clip push above.
            unsafe {
                context.PopAxisAlignedClip();
            }

            let mode_button = self.get_quick_navigation_view_mode_button_rect(overlay);
            if !is_rect_empty_rect(&mode_button) {
                regions.push(
                    crate::app::desktop_app::QuickNavigationHoverRegion {
                        bounds: mode_button,
                        target: QuickNavigationPointerTarget {
                            kind: QuickNavigationPointerTargetKind::ViewMode,
                            index: 0,
                        },
                    },
                );
                let hovered = pt_in_rect(&mode_button, self.quick_navigation_last_mouse_point);
                let fill = if hovered {
                    rgb_color(theme.tab_hover_fill, 0.82)
                } else {
                    rgb_color(theme.tab_active_fill, 0.72)
                };
                let stroke = if hovered {
                    rgb_color(theme.tab_active_stroke, 0.92)
                } else {
                    rgb_color(theme.tab_default_stroke, 0.76)
                };
                self.draw_d2d_rounded_rectangle_impl(
                    &render_target,
                    mode_button,
                    self.quick_nav_scale(14) as f32 / 2.0,
                    fill,
                    stroke,
                );
                let glyph = quick_navigation_desktop_view_mode_glyph(
                    self.navigation_settings.desktop_view_mode,
                );
                let format = self
                    .quick_nav_fluent_text_format
                    .as_ref()
                    .or(self.fluent_icon_text_format.as_ref())
                    .or(self.quick_nav_tab_text_format.as_ref());
                self.draw_d2d_text(
                    &render_target,
                    glyph,
                    mode_button,
                    format,
                    rgb_color(theme.tab_text, 1.0),
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                );
            }
        }

        let content_app = self.get_quick_navigation_content_rect(overlay);
        // SAFETY: clipped drawing of the content area.
        unsafe {
            context.PushAxisAlignedClip(
                &rect_f(content_app),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }
        if self.quick_navigation_initial_jump_open {
            let title_rect = make_rect(
                content_app.left + self.quick_nav_scale(8),
                content_app.top,
                content_app.right - self.quick_nav_scale(96),
                content_app.top + self.quick_nav_scale(30),
            );
            let title = crate::l10n::tr("app.nav.initial_jump_title");
            self.draw_d2d_text_ellipsis(
                &render_target,
                &title,
                title_rect,
                self.quick_nav_tab_text_format.as_ref(),
                rgb_color(theme.header_text, 1.0),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );

            let back_rect = self.get_quick_navigation_initial_jump_back_rect(overlay);
            regions.push(
                crate::app::desktop_app::QuickNavigationHoverRegion {
                    bounds: back_rect,
                    target: QuickNavigationPointerTarget {
                        kind: QuickNavigationPointerTargetKind::InitialBack,
                        index: 0,
                    },
                },
            );
            let back_hovered = pt_in_rect(&back_rect, self.quick_navigation_last_mouse_point);
            if back_hovered {
                self.draw_d2d_rounded_rectangle_impl(
                    &render_target,
                    back_rect,
                    self.quick_nav_scale(10) as f32 / 2.0,
                    rgb_color(theme.tab_hover_fill, 0.72),
                    rgb_color(theme.tab_default_stroke, 0.72),
                );
            }
            let back_label = crate::l10n::tr("app.nav.initial_jump_back");
            self.draw_d2d_text_ellipsis(
                &render_target,
                &back_label,
                back_rect,
                self.quick_nav_tab_text_format.as_ref(),
                rgb_color(theme.tab_text, 1.0),
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );

            let mut available = [false; 27];
            for section in &content_model.sections {
                if section.label.len() != 1 {
                    continue;
                }
                let bucket = section
                    .label
                    .chars()
                    .next()
                    .map(|character| character as u16)
                    .unwrap_or(0);
                available[initial_jump_bucket_index(bucket)] = true;
            }
            for (bucket_index, available_entry) in available.iter().enumerate() {
                let cell = self.get_quick_navigation_initial_jump_cell_rect(overlay, bucket_index);
                if *available_entry {
                    regions.push(
                        crate::app::desktop_app::QuickNavigationHoverRegion {
                            bounds: cell,
                            target: QuickNavigationPointerTarget {
                                kind: QuickNavigationPointerTargetKind::InitialBucket,
                                index: bucket_index,
                            },
                        },
                    );
                }
                let hovered = pt_in_rect(&cell, self.quick_navigation_last_mouse_point);
                let selected = bucket_index == self.quick_navigation_initial_jump_selection;
                if *available_entry && (hovered || selected) {
                    self.draw_d2d_rounded_rectangle_impl(
                        &render_target,
                        cell,
                        self.quick_nav_scale(10) as f32 / 2.0,
                        rgb_color(
                            if selected {
                                theme.tab_active_fill
                            } else {
                                theme.tab_hover_fill
                            },
                            0.78,
                        ),
                        rgb_color(
                            if selected {
                                theme.tab_active_stroke
                            } else {
                                theme.tab_default_stroke
                            },
                            0.76,
                        ),
                    );
                }
                let label = String::from_utf16_lossy(&[initial_jump_bucket_at(bucket_index)]);
                self.draw_d2d_text_ellipsis(
                    &render_target,
                    &label,
                    cell,
                    self.quick_nav_tab_text_format.as_ref(),
                    rgb_color(
                        if *available_entry {
                            theme.tab_text
                        } else {
                            theme.empty_text
                        },
                        1.0,
                    ),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }
        } else if entries.is_empty()
            && self.quick_navigation_app_result_indices.is_empty()
            && (!searching || self.quick_navigation_everything_results.is_empty())
        {
            let mut empty_rect = content_app;
            empty_rect.top += self.quick_nav_scale(28);
            if searching && !self.everything_search_available {
                let notice = self.get_quick_navigation_everything_notice_text();
                self.draw_d2d_text_ellipsis(
                    &render_target,
                    &notice,
                    empty_rect,
                    self.quick_nav_item_text_format.as_ref(),
                    rgb_color(theme.empty_text, 1.0),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                    false,
                );
            } else {
                let text = if !searching {
                    if collection_indices.is_empty() {
                        crate::l10n::tr("app.nav.empty_collection")
                    } else {
                        crate::l10n::tr("app.nav.empty_category")
                    }
                } else {
                    crate::l10n::tr("app.nav.no_results")
                };
                self.draw_d2d_text_ellipsis(
                    &render_target,
                    &text,
                    empty_rect,
                    self.quick_nav_item_text_format.as_ref(),
                    rgb_color(theme.empty_text, 1.0),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                    false,
                );
            }
        } else {
            if searching {
                let header_h = self.quick_nav_scale(28);
                let desktop_header = make_rect(
                    content_app.left + self.quick_nav_scale(8),
                    content_app.top - self.quick_navigation_scroll_offset,
                    content_app.right - self.quick_nav_scale(12),
                    content_app.top + header_h - self.quick_navigation_scroll_offset,
                );
                let desktop_label = crate::l10n::tr_format(
                    "app.nav.desktop_results",
                    &[&entries.len().to_string()],
                );
                self.draw_d2d_text_ellipsis(
                    &render_target,
                    &desktop_label,
                    desktop_header,
                    self.quick_nav_tab_text_format.as_ref(),
                    rgb_color(theme.header_text, 1.0),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );

                let desktop_sep = make_rect(
                    desktop_header.left,
                    desktop_header.bottom - self.quick_nav_scale(1),
                    desktop_header.right,
                    desktop_header.bottom,
                );
                self.draw_d2d_separator(
                    &render_target,
                    desktop_sep,
                    rgb_color(theme.header_separator, 1.0),
                );
            } else if content_model.is_sectioned() {
                for (section_index, section) in content_model.sections.iter().enumerate() {
                    let header = self.get_quick_navigation_section_header_rect(
                        overlay,
                        section_index,
                        &content_model,
                    );
                    if header.bottom <= content_app.top || header.top >= content_app.bottom {
                        continue;
                    }
                    let initial_jump_header = self.quick_navigation_active_widget_index
                        == usize::MAX
                        && self.navigation_settings.desktop_view_mode
                            == QuickNavigationDesktopViewMode::Initial;
                    if initial_jump_header {
                        if let Some(visible) = intersect_rect(&header, &content_app) {
                            if !is_rect_empty_rect(&visible) {
                                regions.push(
                                    crate::app::desktop_app::QuickNavigationHoverRegion {
                                        bounds: visible,
                                        target: QuickNavigationPointerTarget {
                                            kind: QuickNavigationPointerTargetKind::SectionHeader,
                                            index: section_index,
                                        },
                                    },
                                );
                            }
                        }
                    }
                    if initial_jump_header
                        && pt_in_rect(&header, self.quick_navigation_last_mouse_point)
                    {
                        self.draw_d2d_rounded_rectangle_impl(
                            &render_target,
                            header,
                            self.quick_nav_scale(8) as f32 / 2.0,
                            rgb_color(theme.tab_hover_fill, 0.58),
                            rgb_color(theme.tab_default_stroke, 0.62),
                        );
                    }
                    let label = crate::l10n::tr_format(
                        "app.nav.section_header",
                        &[&section.label, &section.entry_count.to_string()],
                    );
                    self.draw_d2d_text_ellipsis(
                        &render_target,
                        &label,
                        header,
                        self.quick_nav_tab_text_format.as_ref(),
                        rgb_color(theme.header_text, 1.0),
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        true,
                    );
                    let separator = make_rect(
                        header.left,
                        header.bottom - self.quick_nav_scale(1),
                        header.right,
                        header.bottom,
                    );
                    self.draw_d2d_separator(
                        &render_target,
                        separator,
                        rgb_color(theme.header_separator, 1.0),
                    );
                }
            }

            // Desktop items are drawn through the shared D2D device caches.
            let host: *mut dyn ItemRenderHost =
                self as *const DesktopApp as *mut DesktopApp as *mut dyn ItemRenderHost;
            for (index, item_rect_app) in item_rects.iter().enumerate() {
                if item_rect_app.bottom <= content_app.top || item_rect_app.top >= content_app.bottom {
                    continue;
                }

                if let Some(visible) = intersect_rect(item_rect_app, &content_app) {
                    if !is_rect_empty_rect(&visible) {
                        regions.push(
                            crate::app::desktop_app::QuickNavigationHoverRegion {
                                bounds: visible,
                                target: QuickNavigationPointerTarget {
                                    kind: QuickNavigationPointerTargetKind::Item,
                                    index,
                                },
                            },
                        );
                    }
                }

                let entry = &entries[index];
                let state = if pt_in_rect(item_rect_app, self.quick_navigation_last_mouse_point)
                    || self.is_quick_navigation_keyboard_target(
                        crate::app::desktop_app::QuickNavigationKeyboardTargetKind::Item,
                        index,
                    )
                {
                    1
                } else {
                    0
                };
                // The icon body reuses the desktop renderer; the title is drawn
                // by quick navigation so label layout and weights stay isolated.
                if entry.kind == QuickNavigationEntryKind::DesktopItem
                    && entry.item_index < self.items.len()
                {
                    let name = self.items[entry.item_index].name.clone();
                    let item_ptr = &mut self.items[entry.item_index] as *mut DesktopItem;
                    let icon = DesktopIcon::new(item_ptr, None, Some(host));
                    icon.draw_with_options(
                        &render_target,
                        *item_rect_app,
                        state,
                        light_theme,
                        false,
                        true,
                    );
                    self.draw_quick_nav_item_text(
                        &render_target,
                        *item_rect_app,
                        &name,
                        false,
                        light_theme,
                    );
                } else if entry.kind == QuickNavigationEntryKind::FolderEntry
                    && entry.widget_index < self.widgets.len()
                    && entry.folder_entry_index
                        < self.widgets[entry.widget_index].folder_entries.len()
                {
                    let folder_entry = &mut self.widgets[entry.widget_index].folder_entries
                        [entry.folder_entry_index];
                    let name = folder_entry.name.clone();
                    let folder_ptr = folder_entry as *mut FolderEntry;
                    let icon = FolderEntryIcon::new(folder_ptr, None, Some(host));
                    icon.draw_with_options(
                        &render_target,
                        *item_rect_app,
                        state,
                        light_theme,
                        false,
                        true,
                    );
                    self.draw_quick_nav_item_text(
                        &render_target,
                        *item_rect_app,
                        &name,
                        false,
                        light_theme,
                    );
                }
            }

            if searching {
                self.paint_quick_navigation_search_results(
                    &render_target,
                    content_app,
                    entries.len(),
                    &mut regions,
                );
            }
        }
        // SAFETY: pairs with the content clip push above.
        unsafe {
            context.PopAxisAlignedClip();
        }

        if !self.quick_navigation_initial_jump_open {
            let scrollbar = self.get_quick_navigation_scrollbar_geometry(overlay);
            if let Some((track, thumb, _max_scroll, _content_height)) = scrollbar {
                if !is_rect_empty_rect(&track) {
                    regions.push(
                        crate::app::desktop_app::QuickNavigationHoverRegion {
                            bounds: thumb,
                            target: QuickNavigationPointerTarget {
                                kind: QuickNavigationPointerTargetKind::Scrollbar,
                                index: 0,
                            },
                        },
                    );
                    let track_w = self.quick_nav_scale(5);
                    let radius = track_w as f32 / 2.0;
                    self.draw_d2d_rounded_rectangle_impl(
                        &render_target,
                        track,
                        radius,
                        rgb_color(theme.scroll_track, 1.0),
                        rgb_color(theme.scroll_track, 1.0),
                    );
                    let thumb_color = if self.quick_nav_scrollbar_dragging
                        || self.quick_nav_scrollbar_hovered
                    {
                        theme.scroll_thumb_hover
                    } else {
                        theme.scroll_thumb_default
                    };
                    self.draw_d2d_rounded_rectangle_impl(
                        &render_target,
                        thumb,
                        radius,
                        rgb_color(thumb_color, 1.0),
                        rgb_color(thumb_color, 1.0),
                    );
                }
            }
        }

        let mode_button = self.get_quick_navigation_view_mode_button_rect(overlay);
        if !is_rect_empty_rect(&mode_button)
            && pt_in_rect(&mode_button, self.quick_navigation_last_mouse_point)
        {
            let mode_label = |mode: QuickNavigationDesktopViewMode| -> String {
                match mode {
                    QuickNavigationDesktopViewMode::Source => {
                        crate::l10n::tr("app.nav.view_source")
                    }
                    QuickNavigationDesktopViewMode::Initial => {
                        crate::l10n::tr("app.nav.view_initial")
                    }
                    QuickNavigationDesktopViewMode::Tile => {
                        crate::l10n::tr("app.nav.view_tile")
                    }
                }
            };
            let next_mode =
                next_quick_navigation_desktop_view_mode(self.navigation_settings.desktop_view_mode);
            let tooltip = crate::l10n::tr_format(
                "app.nav.view_mode_tooltip",
                &[
                    &mode_label(self.navigation_settings.desktop_view_mode),
                    &mode_label(next_mode),
                ],
            );
            let tooltip_width = self.quick_nav_scale(240);
            let tooltip_height = self.quick_nav_scale(28);
            let min_left = overlay.left + self.quick_nav_scale(8);
            let max_left = (overlay.right - self.quick_nav_scale(8) - tooltip_width).max(min_left);
            let tooltip_left = mode_button.left.clamp(min_left, max_left);
            let tooltip_rect = make_rect(
                tooltip_left,
                mode_button.bottom + self.quick_nav_scale(4),
                tooltip_left + tooltip_width,
                mode_button.bottom + self.quick_nav_scale(4) + tooltip_height,
            );
            self.draw_d2d_rounded_rectangle_impl(
                &render_target,
                tooltip_rect,
                self.quick_nav_scale(10) as f32 / 2.0,
                rgba_to_d2d(theme.popup_bg),
                rgba_to_d2d(theme.popup_border),
            );
            let mut tooltip_text_rect = tooltip_rect;
            tooltip_text_rect.left += self.quick_nav_scale(8);
            tooltip_text_rect.right -= self.quick_nav_scale(8);
            self.draw_d2d_text_ellipsis(
                &render_target,
                &tooltip,
                tooltip_text_rect,
                self.quick_nav_path_text_format.as_ref(),
                rgba_to_d2d(theme.popup_title),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }

        if window_clip_pushed {
            // SAFETY: pairs with the window clip push above.
            unsafe { context.PopLayer() };
        }
        self.quick_navigation_hover_regions = regions;
        self.quick_navigation_pointer_target =
            self.hit_test_quick_navigation_pointer_target(self.quick_navigation_last_mouse_point);
        // SAFETY: resets the surface transform before closing the draw.
        unsafe {
            context.SetTransform(&Matrix3x2::identity());
        }
        drop(render_target);
        drop(context);
        self.brush_cache.borrow_mut().clear();
        self.brush_cache_context.set(0);

        // SAFETY: closes the composition surface draw.
        match unsafe { surface.EndDraw() } {
            Ok(()) => {}
            Err(error) => {
                self.recover_quick_nav_composition_failure("EndDraw", error.code().0);
                return;
            }
        }
        if !self.commit_quick_navigation_composition_frame() {
            self.recover_quick_nav_composition_failure("Queue Paint Commit", E_FAIL.0);
            return;
        }
        self.quick_nav_composition_render_recovery_pending = false;
    }

    /// Search-result rows of `PaintQuickNavigationWindow` (desktop app and
    /// Everything sections).
    fn paint_quick_navigation_search_results(
        &self,
        render_target: &ID2D1RenderTarget,
        content_app: RECT,
        desktop_entry_count: usize,
        regions: &mut Vec<crate::app::desktop_app::QuickNavigationHoverRegion>,
    ) {
        let light_theme = self.quick_nav_light_theme;
        let theme: &QuickNavTheme = if light_theme {
            &K_QUICK_NAV_LIGHT
        } else {
            &K_QUICK_NAV_DARK
        };
        let overlay = self.quick_navigation_rect;
        let columns = self.get_quick_navigation_column_count(overlay);
        let desktop_rows = if desktop_entry_count == 0 {
            0
        } else {
            (desktop_entry_count as i32 + columns - 1) / columns
        };
        let header_h = self.quick_nav_scale(28);
        let gap = self.quick_nav_scale(8);
        let row_h = self.quick_nav_scale(46);
        let desktop_grid_h = quick_navigation_rows_height(
            desktop_rows,
            self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
            self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
        );
        let app_header_top =
            content_app.top + header_h + gap + desktop_grid_h + gap - self.quick_navigation_scroll_offset;
        let mut everything_header_top = app_header_top;

        if !self.quick_navigation_app_result_indices.is_empty() {
            let visible_app_count = self.get_quick_navigation_visible_app_result_count();
            let app_header = make_rect(
                content_app.left + self.quick_nav_scale(8),
                app_header_top,
                content_app.right - self.quick_nav_scale(12),
                app_header_top + header_h,
            );
            let app_label = crate::l10n::tr_format(
                "app.nav.app_results",
                &[&self.quick_navigation_app_result_indices.len().to_string()],
            );
            self.draw_d2d_text_ellipsis(
                render_target,
                &app_label,
                app_header,
                self.quick_nav_tab_text_format.as_ref(),
                rgb_color(theme.header_text, 1.0),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );

            let app_sep = make_rect(
                app_header.left,
                app_header.bottom - self.quick_nav_scale(1),
                app_header.right,
                app_header.bottom,
            );
            self.draw_d2d_separator(render_target, app_sep, rgb_color(theme.header_separator, 1.0));

            for index in 0..visible_app_count {
                let Some(&app_index) = self.quick_navigation_app_result_indices.get(index) else {
                    continue;
                };
                let Some(app_entry) = self.quick_navigation_app_entries.get(app_index) else {
                    continue;
                };
                let row_top = app_header_top + header_h + gap + index as i32 * row_h;
                let row_rect_app = make_rect(
                    content_app.left + self.quick_nav_scale(8),
                    row_top,
                    content_app.right - self.quick_nav_scale(12),
                    row_top + row_h,
                );
                if row_rect_app.bottom <= content_app.top || row_rect_app.top >= content_app.bottom {
                    continue;
                }

                if let Some(visible) = intersect_rect(&row_rect_app, &content_app) {
                    if !is_rect_empty_rect(&visible) {
                        regions.push(
                            crate::app::desktop_app::QuickNavigationHoverRegion {
                                bounds: visible,
                                target: QuickNavigationPointerTarget {
                                    kind: QuickNavigationPointerTargetKind::App,
                                    index,
                                },
                            },
                        );
                    }
                }

                if pt_in_rect(&row_rect_app, self.quick_navigation_last_mouse_point)
                    || self.is_quick_navigation_keyboard_target(
                        crate::app::desktop_app::QuickNavigationKeyboardTargetKind::App,
                        index,
                    )
                {
                    self.draw_d2d_rounded_rectangle_impl(
                        render_target,
                        row_rect_app,
                        self.quick_nav_scale(10) as f32 / 2.0,
                        rgb_color(theme.app_row_hover_fill, 1.0),
                        rgb_color(theme.app_row_hover_stroke, 1.0),
                    );
                }

                let icon_size = self.quick_nav_scale(28);
                let icon_rect = make_rect(
                    row_rect_app.left + self.quick_nav_scale(12),
                    row_rect_app.top + (row_h - icon_size) / 2,
                    row_rect_app.left + self.quick_nav_scale(12) + icon_size,
                    row_rect_app.top + (row_h + icon_size) / 2,
                );
                self.draw_quick_nav_sys_icon(
                    render_target,
                    app_entry.system_icon_index,
                    icon_rect,
                );

                let text_left = icon_rect.right + self.quick_nav_scale(10);
                let mut name_rect = row_rect_app;
                name_rect.left = text_left;
                name_rect.right -= self.quick_nav_scale(12);
                name_rect.top += self.quick_nav_scale(5);
                name_rect.bottom = name_rect.top + self.quick_nav_scale(18);

                let mut type_rect = row_rect_app;
                type_rect.left = text_left;
                type_rect.right -= self.quick_nav_scale(12);
                type_rect.top += self.quick_nav_scale(24);
                type_rect.bottom -= self.quick_nav_scale(5);

                self.draw_d2d_text_ellipsis(
                    render_target,
                    &app_entry.name,
                    name_rect,
                    self.quick_nav_item_text_format.as_ref(),
                    rgb_color(theme.app_name_text, 1.0),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
                let app_type_label = crate::l10n::tr("app.nav.app_label");
                self.draw_d2d_text_ellipsis(
                    render_target,
                    &app_type_label,
                    type_rect,
                    self.quick_nav_path_text_format.as_ref(),
                    rgb_color(theme.app_type_text, 1.0),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }

            let mut app_rows_height = visible_app_count as i32 * row_h;
            if self.has_quick_navigation_app_expand_button() {
                let button_top = app_header_top + header_h + gap + app_rows_height;
                let button_rect_app = make_rect(
                    content_app.left + self.quick_nav_scale(8),
                    button_top,
                    content_app.right - self.quick_nav_scale(12),
                    button_top + row_h,
                );
                if button_rect_app.bottom > content_app.top
                    && button_rect_app.top < content_app.bottom
                {
                    if let Some(visible) = intersect_rect(&button_rect_app, &content_app) {
                        if !is_rect_empty_rect(&visible) {
                            regions.push(
                                crate::app::desktop_app::QuickNavigationHoverRegion {
                                    bounds: visible,
                                    target: QuickNavigationPointerTarget {
                                        kind: QuickNavigationPointerTargetKind::ExpandApps,
                                        index: 0,
                                    },
                                },
                            );
                        }
                    }
                    let hovered = pt_in_rect(&button_rect_app, self.quick_navigation_last_mouse_point)
                        || self.is_quick_navigation_keyboard_target(
                            crate::app::desktop_app::QuickNavigationKeyboardTargetKind::ExpandApps,
                            0,
                        );
                    let expand_label = crate::l10n::tr_format(
                        "app.interact.expand_apps_fmt",
                        &[&self.quick_navigation_app_result_indices.len().to_string()],
                    );
                    self.draw_d2d_text_ellipsis(
                        render_target,
                        &expand_label,
                        button_rect_app,
                        self.quick_nav_tab_text_format.as_ref(),
                        if hovered {
                            rgb_color(theme.expand_hover_text, 1.0)
                        } else {
                            rgb_color(theme.expand_default_text, 1.0)
                        },
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        true,
                    );
                }
                app_rows_height += row_h;
            }

            everything_header_top = app_header_top + header_h + gap + app_rows_height + gap;
        }

        if !self.everything_search_available {
            let notice_header = make_rect(
                content_app.left + self.quick_nav_scale(8),
                everything_header_top,
                content_app.right - self.quick_nav_scale(12),
                everything_header_top + header_h,
            );
            let notice = self.get_quick_navigation_everything_notice_text();
            self.draw_d2d_text_ellipsis(
                render_target,
                &notice,
                notice_header,
                self.quick_nav_tab_text_format.as_ref(),
                rgb_color(theme.empty_header_text, 1.0),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
            return;
        }

        let everything_header = make_rect(
            content_app.left + self.quick_nav_scale(8),
            everything_header_top,
            content_app.right - self.quick_nav_scale(12),
            everything_header_top + header_h,
        );
        let everything_label = format!(
            "Everything  {}{}",
            self.quick_navigation_everything_results.len(),
            if self.quick_navigation_everything_has_more {
                crate::l10n::tr("app.interact.plus_items")
            } else {
                crate::l10n::tr("app.interact.items_suffix")
            }
        );
        self.draw_d2d_text_ellipsis(
            render_target,
            &everything_label,
            everything_header,
            self.quick_nav_tab_text_format.as_ref(),
            rgb_color(theme.header_text, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        );

        let everything_sep = make_rect(
            everything_header.left,
            everything_header.bottom - self.quick_nav_scale(1),
            everything_header.right,
            everything_header.bottom,
        );
        self.draw_d2d_separator(
            render_target,
            everything_sep,
            rgb_color(theme.header_separator, 1.0),
        );

        for (index, entry) in self.quick_navigation_everything_results.clone().iter().enumerate() {
            let row_top = everything_header_top + header_h + gap + index as i32 * row_h;
            let row_rect_app = make_rect(
                content_app.left + self.quick_nav_scale(8),
                row_top,
                content_app.right - self.quick_nav_scale(12),
                row_top + row_h,
            );
            if row_rect_app.bottom <= content_app.top || row_rect_app.top >= content_app.bottom {
                continue;
            }

            if let Some(visible) = intersect_rect(&row_rect_app, &content_app) {
                if !is_rect_empty_rect(&visible) {
                    regions.push(
                        crate::app::desktop_app::QuickNavigationHoverRegion {
                            bounds: visible,
                            target: QuickNavigationPointerTarget {
                                kind: QuickNavigationPointerTargetKind::Everything,
                                index,
                            },
                        },
                    );
                }
            }

            if pt_in_rect(&row_rect_app, self.quick_navigation_last_mouse_point)
                || self.is_quick_navigation_keyboard_target(
                    crate::app::desktop_app::QuickNavigationKeyboardTargetKind::Everything,
                    index,
                )
            {
                self.draw_d2d_rounded_rectangle_impl(
                    render_target,
                    row_rect_app,
                    self.quick_nav_scale(10) as f32 / 2.0,
                    rgb_color(theme.app_row_hover_fill, 1.0),
                    rgb_color(theme.app_row_hover_stroke, 1.0),
                );
            }

            let icon_size = self.quick_nav_scale(28);
            let icon_rect = make_rect(
                row_rect_app.left + self.quick_nav_scale(12),
                row_rect_app.top + (row_h - icon_size) / 2,
                row_rect_app.left + self.quick_nav_scale(12) + icon_size,
                row_rect_app.top + (row_h + icon_size) / 2,
            );
            self.draw_quick_nav_sys_icon(render_target, entry.system_icon_index, icon_rect);

            let text_left = icon_rect.right + self.quick_nav_scale(10);
            let mut name_rect = row_rect_app;
            name_rect.left = text_left;
            name_rect.right -= self.quick_nav_scale(12);
            name_rect.top += self.quick_nav_scale(5);
            name_rect.bottom = name_rect.top + self.quick_nav_scale(18);

            let mut path_rect = row_rect_app;
            path_rect.left = text_left;
            path_rect.right -= self.quick_nav_scale(12);
            path_rect.top += self.quick_nav_scale(24);
            path_rect.bottom -= self.quick_nav_scale(5);

            let display_name = if entry.name.is_empty() {
                crate::everything_search::file_name_from_path(&entry.path)
            } else {
                entry.name.clone()
            };
            self.draw_d2d_text_ellipsis(
                render_target,
                &display_name,
                name_rect,
                self.quick_nav_item_text_format.as_ref(),
                rgb_color(theme.app_name_text, 1.0),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );

            let modified_text = if entry.modified_text.is_empty() {
                quick_navigation_format_modified_time(&entry.date_modified)
            } else {
                entry.modified_text.clone()
            };
            if !modified_text.is_empty() {
                let text_gap = self.quick_nav_scale(8);
                let available = (path_rect.right - path_rect.left).max(1);
                let max_date_width = self.quick_nav_scale(156).min(available);
                let min_date_width = self.quick_nav_scale(118).min(max_date_width);
                let date_width = (available / 3).clamp(min_date_width, max_date_width);
                let modified_rect = RECT {
                    left: path_rect.right.saturating_sub(date_width).max(path_rect.left),
                    right: path_rect.right,
                    ..path_rect
                };
                path_rect.right = path_rect.left.max(modified_rect.left - text_gap);

                self.draw_d2d_text_ellipsis(
                    render_target,
                    &modified_text,
                    modified_rect,
                    self.quick_nav_path_text_format.as_ref(),
                    rgb_color(theme.app_type_text, 1.0),
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }
            self.draw_d2d_text_ellipsis(
                render_target,
                &entry.path,
                path_rect,
                self.quick_nav_path_text_format.as_ref(),
                rgb_color(theme.app_type_text, 1.0),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }

        if self.has_quick_navigation_everything_load_more_button() {
            let button_top = everything_header_top
                + header_h
                + gap
                + self.quick_navigation_everything_results.len() as i32 * row_h;
            let button_rect_app = make_rect(
                content_app.left + self.quick_nav_scale(8),
                button_top,
                content_app.right - self.quick_nav_scale(12),
                button_top + row_h,
            );
            if button_rect_app.bottom > content_app.top && button_rect_app.top < content_app.bottom {
                if let Some(visible) = intersect_rect(&button_rect_app, &content_app) {
                    if !is_rect_empty_rect(&visible) {
                        regions.push(
                            crate::app::desktop_app::QuickNavigationHoverRegion {
                                bounds: visible,
                                target: QuickNavigationPointerTarget {
                                    kind: QuickNavigationPointerTargetKind::LoadMoreEverything,
                                    index: 0,
                                },
                            },
                        );
                    }
                }
                let hovered = pt_in_rect(&button_rect_app, self.quick_navigation_last_mouse_point)
                    || self.is_quick_navigation_keyboard_target(
                        crate::app::desktop_app::QuickNavigationKeyboardTargetKind::LoadMoreEverything,
                        0,
                    );
                let load_more = crate::l10n::tr("app.nav.load_more_everything");
                self.draw_d2d_text_ellipsis(
                    render_target,
                    &load_more,
                    button_rect_app,
                    self.quick_nav_tab_text_format.as_ref(),
                    if hovered {
                        rgb_color(theme.expand_hover_text, 1.0)
                    } else {
                        rgb_color(theme.expand_default_text, 1.0)
                    },
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }
        }
    }
}
