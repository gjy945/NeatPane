//! Port of the legacy `src/app/app_lua_panel_render.cpp`.
//!
//! Lua widget panel geometry, animation render cache and drawing.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows_numerics::{Matrix3x2, Vector2};

use crate::app::desktop_app::DesktopApp;
use crate::types::DesktopWidgetType;
use crate::utils::{is_rect_empty_rect, make_rect};

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

impl DesktopApp {
    /// Legacy `GetLuaWidgetPanelRect`.
    #[must_use]
    pub(crate) fn get_lua_widget_panel_rect(&self) -> RECT {
        if self.lua_widget_panel_request.widget_id.is_empty() {
            return RECT::default();
        }
        let mut work = self.layout_work_area;
        let source = self
            .widgets
            .iter()
            .find(|widget| widget.id == self.lua_widget_panel_request.widget_id);
        let mut source_page = None;
        if let Some(source) = source {
            source_page = self
                .grid_pages
                .iter()
                .find(|page| page.id == source.grid_cell.page_id);
        }
        if source_page.is_none() {
            source_page = self
                .grid_pages
                .iter()
                .find(|page| point_in_rect(&page.bounds, self.lua_widget_panel_anchor_point));
        }
        if let Some(page) = source_page {
            work = page.work_area;
        }
        let available_width = (work.right - work.left).max(1) - 24;
        let available_height = (work.bottom - work.top).max(1) - 24;
        let width = self
            .lua_widget_panel_request
            .width
            .clamp(320.min(available_width), available_width);
        let height = self
            .lua_widget_panel_request
            .height
            .clamp(280.min(available_height), available_height);
        let mut left = self.lua_widget_panel_anchor_point.x + 12;
        let mut top = self.lua_widget_panel_anchor_point.y + 12;
        if left + width > work.right - 12 {
            left = self.lua_widget_panel_anchor_point.x - width - 12;
        }
        if top + height > work.bottom - 12 {
            top = self.lua_widget_panel_anchor_point.y - height - 12;
        }
        left = left.clamp(
            work.left + 12,
            (work.right - width - 12).max(work.left + 12),
        );
        top = top.clamp(
            work.top + 12,
            (work.bottom - height - 12).max(work.top + 12),
        );
        let desired = make_rect(left, top, left + width, top + height);
        // Edge-snap the panel against nearby widget frames with 8 DIP spacing
        // and 12 px release hysteresis; viewport keeps the existing 12 DIP
        // work-area inset.
        let viewport = make_rect(
            work.left + 12,
            work.top + 12,
            work.right - 12,
            work.bottom - 12,
        );
        if viewport.right <= viewport.left || viewport.bottom <= viewport.top {
            return desired;
        }
        let targets: Vec<RECT> = self
            .widgets
            .iter()
            .filter(|widget| !widget.id.is_empty())
            .map(|widget| self.get_standalone_widget_frame_rect(widget))
            .filter(|rect| rect.right > rect.left && rect.bottom > rect.top)
            .collect();
        if targets.is_empty() {
            return desired;
        }
        // SAFETY: plain DPI query; zero falls back to 96 DPI.
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        self.lua_widget_panel_snap
            .borrow_mut()
            .resolve(desired, &targets, viewport, scale)
            .rect
    }

    /// Legacy `GetLuaWidgetPanelContentRect`.
    #[must_use]
    pub(crate) fn get_lua_widget_panel_content_rect(&self) -> RECT {
        let panel = self.get_lua_widget_panel_rect();
        if is_rect_empty_rect(&panel) {
            return RECT::default();
        }
        make_rect(
            panel.left + 18,
            panel.top + 56,
            panel.right - 18,
            panel.bottom - 18,
        )
    }

    /// Legacy `GetLuaWidgetPanelCloseRect`.
    #[must_use]
    pub(crate) fn get_lua_widget_panel_close_rect(&self) -> RECT {
        let panel = self.get_lua_widget_panel_rect();
        if is_rect_empty_rect(&panel) {
            return RECT::default();
        }
        make_rect(
            panel.right - 50,
            panel.top + 12,
            panel.right - 14,
            panel.top + 48,
        )
    }

    /// Legacy `ResetLuaWidgetPanelAnimationCache`.
    pub(crate) fn reset_lua_widget_panel_animation_cache(&mut self) {
        if self.lua_widget_panel_animation_completion_token != 0 {
            self.scheduler
                .cancel(self.lua_widget_panel_animation_completion_token);
        }
        self.lua_widget_panel_animation_completion_token = 0;
        self.lua_widget_panel_animation_compositor_driven = false;
        Self::reset_composition_animation_overlay(&mut self.lua_widget_panel_animation_overlay);
        self.lua_widget_panel_animation_render_cache.reset();
        self.lua_widget_panel_animation_cache_rect = RECT::default();
    }

    /// Legacy `PrepareLuaWidgetPanelAnimationCache`.
    pub(crate) fn prepare_lua_widget_panel_animation_cache(&mut self) {
        self.reset_lua_widget_panel_animation_cache();
        if self.d2d_device.is_none() || self.lua_widget_panel_request.widget_id.is_empty() {
            return;
        }

        let mut cache_rect = self.get_lua_widget_panel_rect();
        crate::app::app_rename_editor::inflate_rect(&mut cache_rect, 4, 4);
        let width = (cache_rect.right - cache_rect.left).max(1) as u32;
        let height = (cache_rect.bottom - cache_rect.top).max(1) as u32;
        let device = self.d2d_device.clone();
        let app_ptr = self.self_ptr.get();
        let mut cache = std::mem::take(&mut self.lua_widget_panel_animation_render_cache);
        let ready = cache.ensure(
            device.as_ref(),
            D2D_SIZE_U { width, height },
            1,
            Some(&|cache_context| {
                // SAFETY: draws into the cache context with the cache origin.
                unsafe {
                    cache_context.SetTransform(&Matrix3x2::translation(
                        -cache_rect.left as f32,
                        -cache_rect.top as f32,
                    ));
                }
                if !app_ptr.is_null() {
                    // SAFETY: the app owns the frame; the closure runs
                    // synchronously while the cache draw is active.
                    unsafe { (*app_ptr).draw_lua_widget_panel(cache_context, false) };
                }
            }),
        );
        self.lua_widget_panel_animation_render_cache = cache;
        if !ready {
            self.lua_widget_panel_animation_cache_rect = RECT::default();
            return;
        }
        self.lua_widget_panel_animation_cache_rect = cache_rect;
        let cache_rect_copy = cache_rect;
        let cache_ref = &self.lua_widget_panel_animation_render_cache;
        let _ = DesktopApp::prepare_composition_animation_overlay(
            &mut self.lua_widget_panel_animation_overlay,
            self.dcomp_device.as_ref(),
            self.dcomp_visual.as_ref(),
            cache_ref,
            cache_rect_copy,
        );
        self.brush_cache.borrow_mut().clear();
        self.brush_cache_context.set(0);
    }

    /// Legacy `DrawLuaWidgetPanel`.
    pub(crate) fn draw_lua_widget_panel(
        &mut self,
        context: &ID2D1DeviceContext,
        apply_animation: bool,
    ) {
        if self.widget_engine.is_none() || self.lua_widget_panel_request.widget_id.is_empty() {
            return;
        }
        self.lua_widget_panel_rect = self.get_lua_widget_panel_rect();
        let content = self.get_lua_widget_panel_content_rect();
        if is_rect_empty_rect(&self.lua_widget_panel_rect) || is_rect_empty_rect(&content) {
            return;
        }

        let animation = self.lua_widget_panel_animation.get_visual();
        if apply_animation && !animation.visible {
            return;
        }
        if apply_animation && self.lua_widget_panel_animation_overlay.active {
            return;
        }

        let mut previous_transform = Matrix3x2::identity();
        let animation_applied = apply_animation && animation.progress < 1.0;
        if animation_applied {
            // SAFETY: reads the current transform of the frame context.
            unsafe { context.GetTransform(&mut previous_transform) };
            let origin = Vector2 {
                X: (self.lua_widget_panel_anchor_point.x as f32).clamp(
                    self.lua_widget_panel_rect.left as f32,
                    self.lua_widget_panel_rect.right as f32,
                ),
                Y: (self.lua_widget_panel_anchor_point.y as f32).clamp(
                    self.lua_widget_panel_rect.top as f32,
                    self.lua_widget_panel_rect.bottom as f32,
                ),
            };
            let scale = Matrix3x2::scale_around(animation.scale, animation.scale, origin);
            let combined = scale * previous_transform;
            // SAFETY: updates the frame context transform.
            unsafe { context.SetTransform(&combined) };
            if !is_rect_empty_rect(&self.lua_widget_panel_animation_cache_rect)
                && self.lua_widget_panel_animation_render_cache.draw_at(
                    Some(context),
                    Vector2 {
                        X: self.lua_widget_panel_animation_cache_rect.left as f32,
                        Y: self.lua_widget_panel_animation_cache_rect.top as f32,
                    },
                    D2D1_INTERPOLATION_MODE_LINEAR,
                )
            {
                // SAFETY: restores the frame transform.
                unsafe { context.SetTransform(&previous_transform) };
                return;
            }
        }

        let dark_text = self
            .widget_engine
            .as_ref()
            .map(|engine| {
                engine
                    .runtime_get_widget_theme(&self.lua_widget_panel_request.widget_id)
                    .content_theme
                    == 1
            })
            .unwrap_or(false);
        let background = if dark_text {
            color(0.96, 0.97, 0.98, 0.98)
        } else {
            color(0.08, 0.10, 0.13, 0.98)
        };
        let foreground = if dark_text {
            color(0.04, 0.05, 0.07, 1.0)
        } else {
            color(1.0, 1.0, 1.0, 1.0)
        };
        if let Ok(target) = windows::core::Interface::cast::<ID2D1RenderTarget>(context) {
            self.draw_d2d_rounded_rectangle_stroke_impl(
                &target,
                self.lua_widget_panel_rect,
                18.0,
                background,
                color(foreground.r, foreground.g, foreground.b, 0.34),
                1.2,
            );

            let title_rect = make_rect(
                self.lua_widget_panel_rect.left + 22,
                self.lua_widget_panel_rect.top + 13,
                self.lua_widget_panel_rect.right - 58,
                self.lua_widget_panel_rect.top + 49,
            );
            let title = self.lua_widget_panel_request.title.clone();
            self.draw_d2d_text_ellipsis(
                &target,
                &title,
                title_rect,
                self.item_text_format.as_ref(),
                foreground,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );

            let close_rect = self.get_lua_widget_panel_close_rect();
            let close_hovered = point_in_rect(&close_rect, self.last_mouse_point);
            if close_hovered {
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    &target,
                    close_rect,
                    9.0,
                    color(foreground.r, foreground.g, foreground.b, 0.12),
                    color(foreground.r, foreground.g, foreground.b, 0.0),
                    0.0,
                );
            }
            self.draw_d2d_text_ellipsis(
                &target,
                "×",
                close_rect,
                self.item_text_format.as_ref(),
                foreground,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }

        let Some(source_index) = self.widgets.iter().position(|widget| {
            widget.id == self.lua_widget_panel_request.widget_id
                && widget.widget_type == DesktopWidgetType::LuaScript
        }) else {
            if animation_applied {
                // SAFETY: restores the frame transform.
                unsafe { context.SetTransform(&previous_transform) };
            }
            return;
        };
        let source_id = self.widgets[source_index].id.clone();
        let package_id = self.widgets[source_index].package_id.clone();
        if let Some(engine) = self.widget_engine.as_mut() {
            engine.ensure_widget_loaded(&source_id, &package_id);
        }
        let clip = D2D_RECT_F {
            left: content.left as f32,
            top: content.top as f32,
            right: content.right as f32,
            bottom: content.bottom as f32,
        };
        // SAFETY: paired with `PopAxisAlignedClip` below.
        unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        if let Some(engine) = self.widget_engine.as_mut() {
            engine.render_widget_panel(&source_id, context, content);
        }
        // SAFETY: pairs with the push above.
        unsafe { context.PopAxisAlignedClip() };
        if animation_applied {
            // SAFETY: restores the frame transform.
            unsafe { context.SetTransform(&previous_transform) };
        }
    }
}

fn point_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}
