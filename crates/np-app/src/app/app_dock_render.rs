//! Port of legacy `src/app/app_dock_render.cpp`.
//!
//! Dock controls, entries and running-application rendering.

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Geometry, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_SYSICONINDEX};
use windows_numerics::{Matrix3x2, Vector2};

use crate::app::app_popup_render::multiply_matrix;
use crate::app::desktop_app::{DesktopApp, DockRunningAppInfo, DockWindowVisualState};
use crate::constants::{DESKTOP_ICON_CLSID_RECYCLE_BIN, DOCK_SPACING};
use crate::core::item::ItemRenderHost;
use crate::dock_settings::{clamp_dock_scale, DockPosition};
use crate::types::{DockEntry, DockEntryType, IconState};
use crate::utils::{is_rect_empty_rect, to_upper_invariant};

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

impl DesktopApp {
    /// Legacy `DrawDockControlBackground`.
    #[must_use]
    pub(crate) fn draw_dock_control_background(
        &self,
        context: &ID2D1DeviceContext,
        rect: RECT,
        state: i32,
        force_white_style: bool,
    ) -> bool {
        if is_rect_empty_rect(&rect) {
            return false;
        }
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return false;
        };
        let appearance = self
            .settings_window
            .as_ref()
            .map_or_else(|| self.get_resolved_personalization(), |window| {
                window.personalization_.clone()
            });

        let luminance = appearance.widget_bg_r * 0.2126
            + appearance.widget_bg_g * 0.7152
            + appearance.widget_bg_b * 0.0722;
        let light_surface =
            !force_white_style && luminance > 0.58 && appearance.widget_alpha > 0.10;
        let active = state > 0;
        let fill = if force_white_style {
            color(1.0, 1.0, 1.0, if active { 0.18 } else { 0.11 })
        } else if active {
            color(0.39, 0.66, 1.0, if light_surface { 0.20 } else { 0.25 })
        } else if light_surface {
            color(0.08, 0.11, 0.16, 0.075)
        } else {
            color(1.0, 1.0, 1.0, 0.11)
        };
        let border = if force_white_style {
            color(1.0, 1.0, 1.0, if active { 0.36 } else { 0.20 })
        } else if active {
            color(0.39, 0.66, 1.0, 0.88)
        } else if light_surface {
            color(0.08, 0.11, 0.16, 0.14)
        } else {
            color(1.0, 1.0, 1.0, 0.20)
        };
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);
        let scale = width.min(height) as f32 / 52.0;
        self.draw_beautified_icon_plate(
            &target,
            rect,
            fill,
            border,
            if active { 1.6 } else { 1.0 } * scale.max(0.75),
        );
        light_surface
    }

    /// Legacy `DrawDockSelectionIndicator`.
    pub(crate) fn draw_dock_selection_indicator(
        &self,
        context: &ID2D1DeviceContext,
        icon_rect: RECT,
        light_theme: bool,
    ) {
        if is_rect_empty_rect(&icon_rect) {
            return;
        }
        let icon_size = (icon_rect.right - icon_rect.left)
            .min(icon_rect.bottom - icon_rect.top)
            .max(1) as f32;
        let half_size = (icon_size * 0.06).clamp(3.0, 5.0);
        let gap = (icon_size * 0.06).max(3.0);
        let center_x = (icon_rect.left + icon_rect.right) as f32 * 0.5;
        let center_y = (icon_rect.top + icon_rect.bottom) as f32 * 0.5;
        let (tip, base_a, base_b) = match self.dock_settings.position {
            DockPosition::Top => {
                let y = icon_rect.top as f32 - gap;
                (
                    point(center_x, y + half_size),
                    point(center_x - half_size, y - half_size),
                    point(center_x + half_size, y - half_size),
                )
            }
            DockPosition::Left => {
                let x = icon_rect.left as f32 - gap;
                (
                    point(x + half_size, center_y),
                    point(x - half_size, center_y - half_size),
                    point(x - half_size, center_y + half_size),
                )
            }
            DockPosition::Right => {
                let x = icon_rect.right as f32 + gap;
                (
                    point(x - half_size, center_y),
                    point(x + half_size, center_y - half_size),
                    point(x + half_size, center_y + half_size),
                )
            }
            DockPosition::Bottom => {
                let y = icon_rect.bottom as f32 + gap;
                (
                    point(center_x, y - half_size),
                    point(center_x - half_size, y + half_size),
                    point(center_x + half_size, y + half_size),
                )
            }
        };

        // SAFETY: plain D2D factory/geometry calls on live objects.
        let Ok(factory) = (unsafe { context.GetFactory() }) else {
            return;
        };
        // SAFETY: plain D2D factory call.
        let Ok(geometry) = (unsafe { factory.CreatePathGeometry() }) else {
            return;
        };
        // SAFETY: opening the fresh path geometry.
        let Ok(sink) = (unsafe { geometry.Open() }) else {
            return;
        };
        // SAFETY: the sink belongs to the geometry.
        unsafe {
            sink.BeginFigure(tip, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(base_a);
            sink.AddLine(base_b);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        // SAFETY: closing the sink finalizes the geometry.
        if unsafe { sink.Close() }.is_err() {
            return;
        }
        let Ok(geometry_base) = geometry.cast::<ID2D1Geometry>() else {
            return;
        };

        let brush_color = if light_theme {
            color(0.08, 0.42, 0.94, 0.96)
        } else {
            color(0.35, 0.68, 1.0, 1.0)
        };
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        self.ensure_brush_cache(&target);
        let Some(brush) = self.cached_brush(&target, brush_color) else {
            return;
        };
        // SAFETY: the geometry and brush are valid.
        unsafe {
            context.FillGeometry(&geometry_base, &brush, None);
        }
    }

    /// Legacy `DrawDockEntry`.
    pub(crate) fn draw_dock_entry(
        &self,
        context: &ID2D1DeviceContext,
        entry: &DockEntry,
        rect: RECT,
        state: i32,
    ) {
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let scaled_spacing = ((DOCK_SPACING as f32)
            * clamp_dock_scale(self.dock_settings.thickness_scale))
            .round()
            .max(1.0) as i32;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let icon_size = (width.min(height) - scaled_spacing).max(1);
        let icon_rect = RECT {
            left: rect.left + (width - icon_size) / 2,
            top: rect.top + (height - icon_size) / 2,
            right: rect.left + (width + icon_size) / 2,
            bottom: rect.top + (height + icon_size) / 2,
        };
        let indicator_icon_rect = icon_rect;
        let light_theme = self.is_light_content_theme();

        if entry.entry_type == DockEntryType::DesktopItem {
            let Some(index) = self.find_item_index_by_key(&entry.reference) else {
                return;
            };
            let Some(item) = self.items.get(index) else {
                return;
            };
            let launch_offset = self.get_dock_launch_bounce_offset(index, icon_size);
            let (launch_offset_x, launch_offset_y) = match self.dock_settings.position {
                DockPosition::Top => (0.0, launch_offset),
                DockPosition::Left => (launch_offset, 0.0),
                DockPosition::Right => (-launch_offset, 0.0),
                DockPosition::Bottom => (0.0, -launch_offset),
            };
            let mut previous_transform = Matrix3x2::identity();
            // SAFETY: reads the current D2D transform.
            unsafe { context.GetTransform(&mut previous_transform) };
            let launch_transform_applied =
                launch_offset_x.abs() > 0.001 || launch_offset_y.abs() > 0.001;
            if launch_transform_applied {
                let translation = Matrix3x2::translation(launch_offset_x, launch_offset_y);
                let transform = multiply_matrix(&translation, &previous_transform);
                // SAFETY: applies the launch bounce translation.
                unsafe { context.SetTransform(&transform) };
            }
            self.draw_dock_desktop_item(&target, item, icon_rect, light_theme);
            if state == 2 {
                self.draw_dock_selection_indicator(context, icon_rect, light_theme);
            }
            if launch_transform_applied {
                // SAFETY: restores the previous transform.
                unsafe { context.SetTransform(&previous_transform) };
            }

            let window_state = self.get_dock_window_visual_state(index);
            if window_state != DockWindowVisualState::Closed && state != 2 {
                self.draw_dock_window_indicator(
                    context,
                    rect,
                    indicator_icon_rect,
                    icon_size,
                    light_theme,
                    window_state == DockWindowVisualState::Foreground,
                    window_state == DockWindowVisualState::Minimized,
                );
            }
            return;
        }

        let Some(widget_index) = self.find_widget_index_by_id(&entry.reference) else {
            return;
        };
        let Some(widget) = self.widgets.get(widget_index) else {
            return;
        };
        if entry.entry_type == DockEntryType::FolderMapping {
            let icon_cache_key = to_upper_invariant(&entry.reference);
            let mut system_icon_index = -1;
            if let Some(cached) = self
                .dock_folder_icon_index_cache
                .borrow()
                .get(&icon_cache_key)
            {
                system_icon_index = *cached;
            } else {
                if !widget.source_folder_path.is_empty() {
                    let wide: Vec<u16> = widget
                        .source_folder_path
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    let mut info = SHFILEINFOW::default();
                    // SAFETY: the path is NUL-terminated and the buffer is writable.
                    let file_info = unsafe {
                        SHGetFileInfoW(
                            PCWSTR(wide.as_ptr()),
                            FILE_FLAGS_AND_ATTRIBUTES(0),
                            Some(&mut info),
                            std::mem::size_of::<SHFILEINFOW>() as u32,
                            SHGFI_SYSICONINDEX,
                        )
                    };
                    if file_info != 0 {
                        system_icon_index = info.iIcon;
                    }
                }
                self.dock_folder_icon_index_cache
                    .borrow_mut()
                    .insert(icon_cache_key, system_icon_index);
            }
            self.draw_placeholder_icon_allow_beautify(
                &target,
                system_icon_index,
                icon_rect,
                1.0,
                true,
            );
            if self.should_draw_shortcut_arrow(true, false) {
                self.draw_shortcut_arrow_overlay(&target, icon_rect, 1.0);
            }
            if state == 2 {
                self.draw_dock_selection_indicator(context, icon_rect, light_theme);
            }
            return;
        }
        let collection_layout = crate::dock_collection_icon_rules::calculate_layout(icon_rect);
        let _ = self.draw_dock_control_background(
            context,
            collection_layout.background,
            0,
            !light_theme,
        );
        for (i, key) in widget.item_keys.iter().take(4).enumerate() {
            let Some(item_index) = self.find_item_index_by_key(key) else {
                continue;
            };
            let Some(item) = self.items.get(item_index) else {
                continue;
            };
            let column = (i % 2) as i32;
            let row = (i / 2) as i32;
            let cell = crate::dock_collection_icon_rules::cell_rect(
                &collection_layout,
                column,
                row,
            );
            self.draw_dock_desktop_item(&target, item, cell, light_theme);
        }
        if state == 2 {
            self.draw_dock_selection_indicator(context, icon_rect, light_theme);
        }
    }

    /// Legacy `DrawDockRunningApp`.
    pub(crate) fn draw_dock_running_app(
        &self,
        context: &ID2D1DeviceContext,
        app: &DockRunningAppInfo,
        rect: RECT,
        state: i32,
    ) {
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let scaled_spacing = ((DOCK_SPACING as f32)
            * clamp_dock_scale(self.dock_settings.thickness_scale))
            .round()
            .max(1.0) as i32;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let icon_size = (width.min(height) - scaled_spacing).max(1);
        let icon_rect = RECT {
            left: rect.left + (width - icon_size) / 2,
            top: rect.top + (height - icon_size) / 2,
            right: rect.left + (width + icon_size) / 2,
            bottom: rect.top + (height + icon_size) / 2,
        };
        let light_theme = self.is_light_content_theme();
        let icon_alpha = self.get_resolved_personalization().dock_icon_opacity.clamp(0.0, 1.0);
        if let Some(bitmap) = app
            .icon_bitmap
            .and_then(|handle| self.get_or_create_d2d_bitmap_default(handle))
        {
            let destination = Self::to_d2d_rect_impl(icon_rect);
            // SAFETY: drawing on the target that owns the bitmap.
            unsafe {
                target.DrawBitmap(
                    &bitmap,
                    Some(&destination),
                    icon_alpha,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        } else {
            self.draw_placeholder_icon_allow_beautify(&target, -1, icon_rect, icon_alpha, true);
        }
        if state == 2 {
            self.draw_dock_selection_indicator(context, icon_rect, light_theme);
            return;
        }
        self.draw_dock_window_indicator(
            context,
            rect,
            icon_rect,
            icon_size,
            light_theme,
            app.foreground,
            app.minimized,
        );
    }

    /// Legacy `DrawDockEntry`'s desktop-item painter.
    fn draw_dock_desktop_item(
        &self,
        context: &ID2D1RenderTarget,
        item: &crate::types::DesktopItem,
        target: RECT,
        light_theme: bool,
    ) {
        let mut bitmap_target = target;
        let recycle_bin = item
            .desktop_icon_clsid
            .eq_ignore_ascii_case(DESKTOP_ICON_CLSID_RECYCLE_BIN);
        if recycle_bin {
            if let Ok(device) = context.cast::<ID2D1DeviceContext>() {
                let _ = self.draw_dock_control_background(&device, target, 0, !light_theme);
            }
            let short_side = (target.right - target.left)
                .min(target.bottom - target.top)
                .max(1);
            let inset = ((short_side as f32 * 0.16).round() as i32).max(1);
            bitmap_target.left -= inset;
            bitmap_target.top -= inset;
            bitmap_target.right += inset;
            bitmap_target.bottom += inset;
        }
        let cut_alpha = if item.is_cut { 0.4 } else { 1.0 };
        let icon_opacity = self.get_resolved_personalization().dock_icon_opacity;
        let alpha = cut_alpha * icon_opacity.clamp(0.0, 1.0);
        let mut drawn_bitmap = false;
        if item.icon_state != IconState::Loading {
            if let Some(handle) = item.icon_bitmap.as_ref().map(crate::types::OwnedBitmap::handle) {
                if let Some(bitmap) = self.get_or_create_d2d_bitmap(
                    handle,
                    !recycle_bin && self.icon_beautify_enabled,
                ) {
                    let destination = Self::to_d2d_rect_impl(bitmap_target);
                    // SAFETY: drawing on the target that owns the bitmap.
                    unsafe {
                        context.DrawBitmap(
                            &bitmap,
                            Some(&destination),
                            alpha,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                    drawn_bitmap = true;
                }
            }
        }
        if !drawn_bitmap {
            self.draw_placeholder_icon_allow_beautify(
                context,
                item.sys_icon_index,
                bitmap_target,
                alpha,
                !recycle_bin,
            );
        }
        if self.should_draw_shortcut_arrow(item.is_shortcut, item.is_application_shortcut)
            && item.icon_state != IconState::Loading
        {
            self.draw_shortcut_arrow_overlay(context, bitmap_target, alpha);
        }
    }

    /// Shared running-window dot/bar indicator.
    #[allow(clippy::too_many_arguments)]
    fn draw_dock_window_indicator(
        &self,
        context: &ID2D1DeviceContext,
        rect: RECT,
        icon_rect: RECT,
        icon_size: i32,
        light_theme: bool,
        foreground: bool,
        minimized: bool,
    ) {
        let vertical_dock = matches!(
            self.dock_settings.position,
            DockPosition::Left | DockPosition::Right
        );
        let dot_radius = 1.7f32.max(icon_size as f32 * 0.038);
        let indicator_gap = 3.0f32.max(icon_size as f32 * 0.06);
        let center = match self.dock_settings.position {
            DockPosition::Top => point(
                (rect.left + rect.right) as f32 * 0.5,
                icon_rect.top as f32 - indicator_gap,
            ),
            DockPosition::Left => point(
                icon_rect.left as f32 - indicator_gap,
                (rect.top + rect.bottom) as f32 * 0.5,
            ),
            DockPosition::Right => point(
                icon_rect.right as f32 + indicator_gap,
                (rect.top + rect.bottom) as f32 * 0.5,
            ),
            DockPosition::Bottom => point(
                (rect.left + rect.right) as f32 * 0.5,
                icon_rect.bottom as f32 + indicator_gap,
            ),
        };

        let indicator =
            crate::dock_window_rules::resolve_dock_running_indicator_color(
                light_theme,
                foreground,
                minimized,
            );
        let brush_color = color(
            indicator.red,
            indicator.green,
            indicator.blue,
            indicator.alpha,
        );
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        self.ensure_brush_cache(&target);
        let Some(brush) = self.cached_brush(&target, brush_color) else {
            return;
        };
        if minimized {
            let ellipse = D2D1_ELLIPSE {
                point: center,
                radiusX: dot_radius,
                radiusY: dot_radius,
            };
            // SAFETY: the brush is live.
            unsafe { context.FillEllipse(&ellipse, &brush) };
            return;
        }

        let long_half = if foreground {
            6.0f32.max(icon_size as f32 * 0.14)
        } else {
            4.0f32.max(icon_size as f32 * 0.09)
        };
        let short_half = if foreground {
            1.45f32.max(icon_size as f32 * 0.031)
        } else {
            1.2f32.max(icon_size as f32 * 0.026)
        };
        let (left, top, right, bottom) = if vertical_dock {
            (
                center.X - short_half,
                center.Y - long_half,
                center.X + short_half,
                center.Y + long_half,
            )
        } else {
            (
                center.X - long_half,
                center.Y - short_half,
                center.X + long_half,
                center.Y + short_half,
            )
        };
        let bar = D2D1_ROUNDED_RECT {
            rect: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                left,
                top,
                right,
                bottom,
            },
            radiusX: short_half,
            radiusY: short_half,
        };
        // SAFETY: the brush is live.
        unsafe { context.FillRoundedRectangle(&bar, &brush) };
    }
}
