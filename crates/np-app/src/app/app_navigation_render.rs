//! Port of the legacy `src/app/app_navigation_render.cpp` and the page-notify
//! half of `src/app/app_overlay_render.cpp`.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, D2D1_DRAW_TEXT_OPTIONS_CLIP};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows_numerics::Vector2;

use crate::app::desktop_app::{DesktopApp, WidgetAction};
use crate::constants::{PAGE_NOTIFY_FADE_MS, PAGE_NOTIFY_VISIBLE_MS};

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn wide_z(text: &str) -> Vec<u16> {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    units
}

impl DesktopApp {
    /// Legacy `GetNavButtonRects`.
    #[must_use]
    pub(crate) fn get_nav_button_rects(&self) -> (RECT, RECT) {
        if self.grid_pages.is_empty() {
            return (RECT::default(), RECT::default());
        }
        let mut target_index = self.grid_pages.iter().position(|page| {
            !self.last_monitor_page_id.is_empty() && page.id == self.last_monitor_page_id
        });
        if target_index.is_none() {
            target_index = self.build_monitor_render_order().last().copied();
        }
        let target_index = target_index.unwrap_or(self.grid_pages.len() - 1);
        let page = &self.grid_pages[target_index];
        const BUTTON_WIDTH: i32 = 40;
        const BUTTON_HEIGHT: i32 = 96;
        let center_y = (page.work_area.top + page.work_area.bottom) / 2;
        let half_height = BUTTON_HEIGHT / 2;
        (
            RECT {
                left: page.work_area.left,
                top: center_y - half_height,
                right: page.work_area.left + BUTTON_WIDTH,
                bottom: center_y + half_height,
            },
            RECT {
                left: page.work_area.right - BUTTON_WIDTH,
                top: center_y - half_height,
                right: page.work_area.right,
                bottom: center_y + half_height,
            },
        )
    }

    /// Whether the page-notify toast is currently visible.
    #[must_use]
    pub(crate) fn page_notify_active(&self) -> bool {
        self.page_notify_active && !self.page_notify_text.is_empty()
    }

    /// Legacy `GetPageNotifyBounds`.
    #[must_use]
    pub(crate) fn get_page_notify_bounds(&self) -> RECT {
        let order = self.build_monitor_render_order();
        let Some(&last_index) = order.last() else {
            return RECT::default();
        };
        let Some(page) = self.grid_pages.get(last_index) else {
            return RECT::default();
        };
        const PAD_X: f32 = 28.0;
        const PAD_Y: f32 = 14.0;
        let box_width = self.page_notify_text_metrics.width + PAD_X * 2.0;
        let box_height = self.page_notify_text_metrics.height + PAD_Y * 2.0;
        crate::utils::make_rect(
            page.work_area.left + 20,
            page.work_area.top + 20,
            (page.work_area.left as f32 + 28.0 + box_width).ceil() as i32,
            (page.work_area.top as f32 + 28.0 + box_height).ceil() as i32,
        )
    }

    /// Legacy `ResetPageNotifyTextCache`.
    pub(crate) fn reset_page_notify_text_cache(&mut self) {
        self.reset_page_notify_animation_cache();
        self.page_notify_text_layout = None;
        self.page_notify_text_format = None;
        self.page_notify_text_metrics = Default::default();
    }

    /// Legacy `ResetPageNotifyAnimationCache`.
    pub(crate) fn reset_page_notify_animation_cache(&mut self) {
        self.page_notify_compositor_driven = false;
        DesktopApp::reset_composition_animation_overlay(&mut self.page_notify_animation_overlay);
        self.page_notify_animation_render_cache.reset();
        self.page_notify_animation_cache_rect = RECT::default();
    }

    /// Legacy `PreparePageNotifyAnimationCache`.
    pub(crate) fn prepare_page_notify_animation_cache(&mut self) {
        self.reset_page_notify_animation_cache();
        let Some(device) = self.d2d_device.clone() else {
            return;
        };
        if self.page_notify_text_layout.is_none() || !self.page_notify_active {
            return;
        }
        let cache_rect = self.get_page_notify_bounds();
        if crate::utils::is_rect_empty_rect(&cache_rect) {
            return;
        }
        let width = (cache_rect.right - cache_rect.left).max(1) as u32;
        let height = (cache_rect.bottom - cache_rect.top).max(1) as u32;
        let app_ptr = self.self_ptr.get();
        let mut cache = std::mem::take(&mut self.page_notify_animation_render_cache);
        let ready = cache.ensure(
            Some(&device),
            windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width, height },
            1,
            Some(&|cache_context| {
                // SAFETY: drawing on the cache-owned context.
                unsafe {
                    cache_context.SetTransform(&windows_numerics::Matrix3x2::translation(
                        -cache_rect.left as f32,
                        -cache_rect.top as f32,
                    ));
                }
                if !app_ptr.is_null() {
                    // SAFETY: the app owns this frame; the closure runs
                    // synchronously while the cache draw is active.
                    unsafe { (*app_ptr).draw_page_notify(cache_context, false) };
                }
            }),
        );
        self.page_notify_animation_render_cache = cache;
        if !ready {
            self.page_notify_animation_cache_rect = RECT::default();
            return;
        }
        let _ = DesktopApp::prepare_composition_animation_overlay(
            &mut self.page_notify_animation_overlay,
            self.dcomp_device.as_ref(),
            self.dcomp_visual.as_ref(),
            &self.page_notify_animation_render_cache,
            cache_rect,
        );
        self.page_notify_animation_cache_rect = cache_rect;
        self.brush_cache.borrow_mut().clear();
        self.brush_cache_context.set(0);
    }

    /// Legacy `UpdatePageNotifyCompositionAnimation`.
    pub(crate) fn update_page_notify_composition_animation(
        &mut self,
        opacity: f32,
        commit: bool,
    ) -> bool {
        if !self.page_notify_animation_overlay.active {
            return false;
        }
        let bounds = self.page_notify_animation_overlay.bounds;
        let anchor = windows::Win32::Foundation::POINT {
            x: (bounds.left + bounds.right) / 2,
            y: (bounds.top + bounds.bottom) / 2,
        };
        if !DesktopApp::update_composition_animation_overlay(
            &mut self.page_notify_animation_overlay,
            1.0,
            anchor,
            opacity,
            false,
        ) {
            return false;
        }
        !commit || self.commit_composition_animation_frame()
    }

    /// Legacy `PreparePageNotifyTextCache`.
    pub(crate) fn prepare_page_notify_text_cache(&mut self) {
        self.reset_page_notify_text_cache();
        let Some(factory) = self.dwrite_factory.clone() else {
            return;
        };
        if self.page_notify_text.is_empty() {
            return;
        }
        let family = wide_z("Segoe UI");
        let empty = wide_z("");
        // SAFETY: plain DWrite text format creation.
        let Ok(format) = (unsafe {
            factory.CreateTextFormat(
                PCWSTR(family.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                42.0,
                PCWSTR(empty.as_ptr()),
            )
        }) else {
            return;
        };
        // SAFETY: COM setters on a live text format.
        unsafe {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let units: Vec<u16> = self.page_notify_text.encode_utf16().collect();
        // SAFETY: plain DWrite layout creation.
        let Ok(measured) = (unsafe { factory.CreateTextLayout(&units, &format, 2000.0, 200.0) })
        else {
            self.reset_page_notify_text_cache();
            return;
        };
        let mut metrics = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
        // SAFETY: reads metrics from a live layout.
        if unsafe { measured.GetMetrics(&mut metrics) }.is_err() {
            self.reset_page_notify_text_cache();
            return;
        }
        // SAFETY: plain DWrite layout creation.
        let Ok(layout) = (unsafe {
            factory.CreateTextLayout(
                &units,
                &format,
                metrics.width.max(1.0),
                metrics.height.max(1.0),
            )
        }) else {
            self.reset_page_notify_text_cache();
            return;
        };
        self.page_notify_text_format = Some(format);
        self.page_notify_text_metrics = metrics;
        self.page_notify_text_layout = Some(layout);
    }

    /// Legacy `DrawPageNavButtons`.
    pub(crate) unsafe fn draw_page_nav_buttons(&mut self, context: &ID2D1DeviceContext) {
        if self.max_page_offset() <= 0 || self.grid_pages.is_empty() {
            return;
        }
        let dragging = (self.drag_session.is_active()
            && (!self.drag_session.items().is_empty() || self.drag_session.is_active()))
            || self.widget_action == WidgetAction::Move;
        let hovering = self.nav_hover_side != 0;
        if !self.page_notify_active() && !dragging && !hovering {
            return;
        }

        let has_prev = self.page_offset > 0;
        let has_next = self.page_offset < self.max_page_offset();
        let (prev_rect, next_rect) = self.get_nav_button_rects();
        let hover_prev = self.nav_hover_side == -1;
        let hover_next = self.nav_hover_side == 1;
        unsafe {
            self.draw_nav_arrow(
                context,
                prev_rect,
                "\u{25C0}",
                has_prev,
                dragging || hover_prev,
            );
            self.draw_nav_arrow(
                context,
                next_rect,
                "\u{25B6}",
                has_next,
                dragging || hover_next,
            );
        }
    }

    unsafe fn draw_nav_arrow(
        &self,
        context: &ID2D1DeviceContext,
        rect: RECT,
        arrow: &str,
        enabled: bool,
        hovered: bool,
    ) {
        if enabled {
            let background_alpha = if hovered { 1.0 } else { 0.85 };
            self.draw_d2d_rounded_rectangle_impl(
                context,
                rect,
                8.0,
                color(1.0, 1.0, 1.0, background_alpha),
                color(0.0, 0.0, 0.0, 0.12),
            );
            // The legacy draw uses a 1px border; the shared helper adds a
            // border stroke when the colour is non-transparent.
        } else {
            self.draw_d2d_rounded_rectangle_impl(
                context,
                rect,
                8.0,
                color(0.3, 0.3, 0.3, 0.35),
                color(0.0, 0.0, 0.0, 0.0),
            );
        }

        let text_alpha = if enabled {
            if hovered {
                1.0
            } else {
                0.65
            }
        } else {
            0.3
        };
        let Some(factory) = self.dwrite_factory.as_ref() else {
            return;
        };
        let family = wide_z("Segoe UI Symbol");
        let empty = wide_z("");
        let Ok(format) = (unsafe {
            factory.CreateTextFormat(
                PCWSTR(family.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                24.0,
                PCWSTR(empty.as_ptr()),
            )
        }) else {
            return;
        };
        // SAFETY: COM setters on a live text format.
        unsafe {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        let width = (rect.right - rect.left) as f32;
        let height = (rect.bottom - rect.top) as f32;
        let units: Vec<u16> = arrow.encode_utf16().collect();
        let Ok(layout) = (unsafe { factory.CreateTextLayout(&units, &format, width, height) })
        else {
            return;
        };
        let Some(brush) = self.cached_brush(context, color(0.0, 0.0, 0.0, text_alpha)) else {
            return;
        };
        // SAFETY: drawing on the render target that owns the brush.
        unsafe {
            context.DrawTextLayout(
                Vector2 {
                    X: rect.left as f32,
                    Y: rect.top as f32,
                },
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    /// Legacy `DrawPageNotify`.
    pub(crate) unsafe fn draw_page_notify(
        &mut self,
        context: &ID2D1DeviceContext,
        apply_animation: bool,
    ) {
        if !self.page_notify_active() {
            return;
        }
        if apply_animation && self.page_notify_animation_overlay.active {
            return;
        }
        // SAFETY: reads the system tick counter.
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        let elapsed = now.wrapping_sub(self.page_notify_start_tick);
        if apply_animation && elapsed >= PAGE_NOTIFY_VISIBLE_MS {
            self.page_notify_active = false;
            self.page_notify_text.clear();
            self.reset_page_notify_text_cache();
            return;
        }
        let mut alpha = 1.0f32;
        if apply_animation && self.page_notify_use_animation && elapsed < PAGE_NOTIFY_FADE_MS {
            alpha = elapsed as f32 / PAGE_NOTIFY_FADE_MS as f32;
        } else if apply_animation
            && self.page_notify_use_animation
            && elapsed > PAGE_NOTIFY_VISIBLE_MS - PAGE_NOTIFY_FADE_MS
        {
            alpha = (PAGE_NOTIFY_VISIBLE_MS - elapsed) as f32 / PAGE_NOTIFY_FADE_MS as f32;
        }
        let alpha = alpha.clamp(0.0, 1.0);

        let order = self.build_monitor_render_order();
        let Some(&last_index) = order.last() else {
            return;
        };
        let Some(page) = self.grid_pages.get(last_index).cloned() else {
            return;
        };
        if self.page_notify_text_layout.is_none() {
            self.prepare_page_notify_text_cache();
        }
        let Some(layout) = self.page_notify_text_layout.as_ref() else {
            return;
        };
        let metrics = self.page_notify_text_metrics;

        const PAD_X: f32 = 28.0;
        const PAD_Y: f32 = 14.0;
        let box_width = metrics.width + PAD_X * 2.0;
        let box_height = metrics.height + PAD_Y * 2.0;
        let box_left = page.work_area.left as f32 + 24.0;
        let box_top = page.work_area.top as f32 + 24.0;
        let background = RECT {
            left: box_left.floor() as i32,
            top: box_top.floor() as i32,
            right: (box_left + box_width).ceil() as i32,
            bottom: (box_top + box_height).ceil() as i32,
        };
        self.draw_d2d_rounded_rectangle_stroke_impl(
            context,
            background,
            10.0,
            color(0.05, 0.05, 0.08, 0.72 * alpha),
            color(0.4, 0.6, 1.0, 0.5 * alpha),
            1.5,
        );

        let text_x = box_left + PAD_X;
        let text_y = box_top + PAD_Y;
        if let Some(shadow) = self.cached_brush(context, color(0.0, 0.0, 0.0, 0.6 * alpha)) {
            // SAFETY: drawing on the render target that owns the brush.
            unsafe {
                context.DrawTextLayout(
                    Vector2 {
                        X: text_x + 2.0,
                        Y: text_y + 2.0,
                    },
                    layout,
                    &shadow,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
        if let Some(text) = self.cached_brush(context, color(0.95, 0.96, 1.0, 0.97 * alpha)) {
            // SAFETY: drawing on the render target that owns the brush.
            unsafe {
                context.DrawTextLayout(
                    Vector2 {
                        X: text_x,
                        Y: text_y,
                    },
                    layout,
                    &text,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
        let _ = SIZE::default();
    }
}

impl DesktopApp {
    /// Work area used by the top-center hint overlays.
    fn hint_work_area(&self) -> RECT {
        let mut work_area = RECT::default();
        let mut cursor = windows::Win32::Foundation::POINT::default();
        // SAFETY: plain cursor query.
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor) }.is_ok() {
            if let Some(page) = self.grid_page_from_screen_point(cursor) {
                work_area = page.work_area;
            }
        }
        if crate::utils::is_rect_empty_rect(&work_area) {
            if let Some(page) = self.get_first_page_grid_page() {
                work_area = page.work_area;
            }
            if crate::utils::is_rect_empty_rect(&work_area) {
                // SAFETY: plain metric queries.
                work_area.right = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                        windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
                    )
                };
                work_area.bottom = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                        windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
                    )
                };
            }
        }
        work_area
    }

    /// Shared drawing for the hidden-icon and widget-added hints.
    fn draw_top_hint(&self, context: &ID2D1DeviceContext, text: &str) {
        let Some(factory) = self.dwrite_factory.as_ref() else {
            return;
        };
        let family = wide_z("Segoe UI");
        let empty = wide_z("");
        let Ok(format) = (unsafe {
            factory.CreateTextFormat(
                PCWSTR(family.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                14.0,
                PCWSTR(empty.as_ptr()),
            )
        }) else {
            return;
        };
        // SAFETY: COM setters on a live text format.
        unsafe {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let units: Vec<u16> = text.encode_utf16().collect();
        let Ok(measured) = (unsafe { factory.CreateTextLayout(&units, &format, 2000.0, 40.0) })
        else {
            return;
        };
        let mut metrics = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
        // SAFETY: reads metrics from a live layout.
        if unsafe { measured.GetMetrics(&mut metrics) }.is_err() {
            return;
        }

        const HINT_PADDING: f32 = 24.0;
        const HINT_HEIGHT: f32 = 36.0;
        const MARGIN_TOP: f32 = 60.0;
        let work_area = self.hint_work_area();
        let text_width = metrics.width + HINT_PADDING * 2.0;
        let area_width = (work_area.right - work_area.left) as f32;
        let hint_rect = RECT {
            left: (work_area.left as f32 + (area_width - text_width) / 2.0) as i32,
            top: (work_area.top as f32 + MARGIN_TOP) as i32,
            right: (work_area.left as f32 + (area_width + text_width) / 2.0) as i32,
            bottom: (work_area.top as f32 + MARGIN_TOP + HINT_HEIGHT) as i32,
        };
        self.draw_d2d_rounded_rectangle_impl(
            context,
            hint_rect,
            10.0,
            color(0.0, 0.0, 0.0, 0.65),
            color(0.0, 0.0, 0.0, 0.0),
        );
        let Some(text_brush) = self.cached_brush(context, color(0.95, 0.96, 1.0, 0.90)) else {
            return;
        };
        let Some(text_layout) = (unsafe {
            factory.CreateTextLayout(
                &units,
                &format,
                (hint_rect.right - hint_rect.left) as f32,
                (hint_rect.bottom - hint_rect.top) as f32,
            )
        })
        .ok() else {
            return;
        };
        unsafe {
            context.DrawTextLayout(
                Vector2 {
                    X: hint_rect.left as f32,
                    Y: hint_rect.top as f32,
                },
                &text_layout,
                &text_brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    /// Legacy `DrawHiddenHintOverlay`.
    pub(crate) unsafe fn draw_hidden_hint_overlay(&mut self, context: &ID2D1DeviceContext) {
        if !self.show_hidden_hint {
            return;
        }
        self.draw_top_hint(context, &crate::l10n::tr("app.overlay.hide_hint"));
    }

    /// Legacy `DrawWidgetAddedHintOverlay`.
    pub(crate) unsafe fn draw_widget_added_hint_overlay(&mut self, context: &ID2D1DeviceContext) {
        if !self.show_widget_added_hint {
            return;
        }
        self.draw_top_hint(context, &crate::l10n::tr("app.overlay.widget_move_hint"));
    }
}
