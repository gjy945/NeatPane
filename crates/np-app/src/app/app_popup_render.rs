//! Port of the legacy `app_popup_render.cpp` module: collection-popup
//! rendering.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER,
};
use windows_numerics::{Matrix3x2, Vector2};

use crate::app::desktop_app::DesktopApp;
use crate::constants::COLLECTION_POPUP_GAP_Y;
use crate::core::item::{DesktopIcon, Item, ItemRenderHost};
use crate::types::DesktopWidgetType;
use crate::utils::{is_rect_empty_rect, make_rect};
use crate::widgets::widget_base::draw_scrollbar_at;

const fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn point_in_rect(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

/// Multiplies two D2D row-vector affine matrices: `a * b`.
pub(crate) fn multiply_matrix(a: &Matrix3x2, b: &Matrix3x2) -> Matrix3x2 {
    Matrix3x2 {
        M11: a.M11 * b.M11 + a.M21 * b.M12,
        M12: a.M12 * b.M11 + a.M22 * b.M12,
        M21: a.M11 * b.M21 + a.M21 * b.M22,
        M22: a.M12 * b.M21 + a.M22 * b.M22,
        M31: a.M11 * b.M31 + a.M21 * b.M32 + a.M31,
        M32: a.M12 * b.M31 + a.M22 * b.M32 + a.M32,
    }
}

/// Builds `scale about origin * previous` in D2D row-vector order.
pub(crate) fn scale_about_origin(
    origin: (f32, f32),
    scale: f32,
    previous: &Matrix3x2,
) -> Matrix3x2 {
    let scale_matrix = Matrix3x2 {
        M11: scale,
        M12: 0.0,
        M21: 0.0,
        M22: scale,
        M31: (1.0 - scale) * origin.0,
        M32: (1.0 - scale) * origin.1,
    };
    multiply_matrix(&scale_matrix, previous)
}

impl DesktopApp {
    /// Legacy `DrawD2DTextEllipsis` for the popup surface.
    #[allow(clippy::too_many_arguments)]
    fn draw_popup_text_ellipsis(
        &self,
        context: &ID2D1RenderTarget,
        text: &str,
        rect: RECT,
        fill: D2D1_COLOR_F,
        text_alignment: DWRITE_TEXT_ALIGNMENT,
        paragraph_alignment: DWRITE_PARAGRAPH_ALIGNMENT,
        ellipsis: bool,
    ) {
        let (Some(format), Some(factory)) =
            (self.item_text_format.as_ref(), self.dwrite_factory.as_ref())
        else {
            return;
        };
        if text.is_empty() || is_rect_empty_rect(&rect) {
            return;
        }
        self.ensure_brush_cache(context);
        let Some(brush) = self.cached_brush(context, fill) else {
            return;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        let width = (rect.right - rect.left).max(1) as f32;
        let height = (rect.bottom - rect.top).max(1) as f32;
        // SAFETY: COM creation with a valid factory and format.
        let Ok(layout) = (unsafe { factory.CreateTextLayout(&wide, format, width, height) }) else {
            return;
        };
        // SAFETY: COM setters on a live layout.
        let _ = unsafe { layout.SetTextAlignment(text_alignment) };
        let _ = unsafe { layout.SetParagraphAlignment(paragraph_alignment) };
        if ellipsis {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            // SAFETY: COM creation and setter on live objects.
            if let Ok(sign) = unsafe { factory.CreateEllipsisTrimmingSign(format) } {
                let _ = unsafe { layout.SetTrimming(&trimming, &sign) };
            }
        }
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

    /// Legacy `DrawCollectionPopup`.
    ///
    /// # Safety
    /// `context` must be the frame's live D2D device context.
    pub(crate) unsafe fn draw_collection_popup(
        &mut self,
        context: &ID2D1DeviceContext,
        apply_animation: bool,
    ) {
        let dock_popup = self.dock_folder_popup_open;
        let (widget_type, title_text, popup_keys, popup_item_count) = if dock_popup {
            let widget = &self.dock_folder_popup_widget;
            let popup_rect = self.get_collection_popup_rect(widget);
            let max_scroll = self.get_collection_popup_max_scroll_offset(widget, popup_rect);
            self.popup_scroll_offset = self.popup_scroll_offset.clamp(0, max_scroll);
            self.popup_rect = popup_rect;
            let title = if widget.title.is_empty() {
                crate::l10n::tr("app.overlay.collection_default")
            } else {
                widget.title.clone()
            };
            (
                widget.widget_type,
                title,
                Vec::new(),
                widget.folder_entries.len(),
            )
        } else {
            let Some(widget) = self.widgets.get(self.popup_widget_index) else {
                return;
            };
            let popup_rect = self.get_collection_popup_rect(widget);
            let max_scroll = self.get_collection_popup_max_scroll_offset(widget, popup_rect);
            self.popup_scroll_offset = self.popup_scroll_offset.clamp(0, max_scroll);
            self.popup_rect = popup_rect;
            let title = if widget.title.is_empty() {
                crate::l10n::tr("app.overlay.collection_default")
            } else {
                widget.title.clone()
            };
            (
                widget.widget_type,
                title,
                Self::get_popup_item_keys(widget),
                Self::get_popup_item_count(widget),
            )
        };

        let animation = self.popup_animation.get_visual();
        if apply_animation && !animation.visible {
            return;
        }
        if apply_animation && self.popup_animation_overlay.active {
            return;
        }

        let animation_applied = apply_animation && animation.progress < 1.0;
        let mut previous_transform = Matrix3x2::identity();
        if animation_applied {
            // SAFETY: COM getter on a live render target.
            unsafe { context.GetTransform(&mut previous_transform) };
            let mut origin_x = (self.popup_rect.left + self.popup_rect.right) as f32 * 0.5;
            let mut origin_y = (self.popup_rect.top + self.popup_rect.bottom) as f32 * 0.5;
            if self.popup_has_anchor {
                origin_x = (self.popup_anchor_point.x as f32)
                    .clamp(self.popup_rect.left as f32, self.popup_rect.right as f32);
                origin_y = (self.popup_anchor_point.y as f32)
                    .clamp(self.popup_rect.top as f32, self.popup_rect.bottom as f32);
            }
            let transform =
                scale_about_origin((origin_x, origin_y), animation.scale, &previous_transform);
            // SAFETY: COM setter on a live render target.
            unsafe { context.SetTransform(&transform) };

            // While the CPU fallback animates, reuse the pre-rendered popup
            // bitmap instead of redrawing every item on each frame.
            if !is_rect_empty_rect(&self.popup_animation_cache_rect)
                && self.popup_animation_render_cache.draw_at(
                    Some(context),
                    Vector2 {
                        X: self.popup_animation_cache_rect.left as f32,
                        Y: self.popup_animation_cache_rect.top as f32,
                    },
                    D2D1_INTERPOLATION_MODE_LINEAR,
                )
            {
                // SAFETY: restores the transform captured above.
                unsafe { context.SetTransform(&previous_transform) };
                return;
            }
        }

        self.draw_d2d_rounded_rectangle_stroke_impl(
            context,
            self.popup_rect,
            18.0,
            color(0.08, 0.10, 0.13, 1.0),
            color(1.0, 1.0, 1.0, 0.50),
            1.4,
        );

        let mut title_rect = make_rect(
            self.popup_rect.left + 22,
            self.popup_rect.top + 18,
            self.popup_rect.right - 22,
            self.popup_rect.top + 44,
        );
        if dock_popup {
            let sort_rect = Self::get_dock_folder_popup_sort_button_rect(self.popup_rect);
            title_rect.right = sort_rect.left - 10;
            let hovered = self.popup_animation.is_interactive()
                && point_in_rect(&sort_rect, self.last_mouse_point.x, self.last_mouse_point.y);
            let fill = if hovered {
                color(1.0, 1.0, 1.0, 0.16)
            } else {
                color(1.0, 1.0, 1.0, 0.08)
            };
            let stroke = if hovered {
                color(1.0, 1.0, 1.0, 0.34)
            } else {
                color(1.0, 1.0, 1.0, 0.20)
            };
            self.draw_d2d_rounded_rectangle_stroke_impl(context, sort_rect, 8.0, fill, stroke, 1.0);
            let mode = crate::folder_sort_rules::normalize_mode(
                self.dock_folder_popup_widget.folder_sort_mode,
            );
            let mut sort_label = match mode {
                crate::folder_sort_rules::NAME => crate::l10n::tr("app.menu.sort_name"),
                crate::folder_sort_rules::TYPE => crate::l10n::tr("app.menu.sort_type"),
                crate::folder_sort_rules::MODIFIED => crate::l10n::tr("app.interact.sort_date"),
                _ => crate::l10n::tr("app.menu.sort_by"),
            };
            if self.dock_folder_popup_widget.folder_sort_mode != crate::folder_sort_rules::MANUAL {
                sort_label.push_str(if self.dock_folder_popup_widget.folder_sort_ascending {
                    " ↑"
                } else {
                    " ↓"
                });
            }
            self.draw_popup_text_ellipsis(
                context,
                &sort_label,
                sort_rect,
                color(1.0, 1.0, 1.0, 0.88),
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }
        self.draw_popup_text_ellipsis(
            context,
            &title_text,
            title_rect,
            color(1.0, 1.0, 1.0, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        );

        let content = Self::get_collection_popup_content_rect(self.popup_rect);
        // SAFETY: push/pop are balanced below.
        unsafe {
            context.PushAxisAlignedClip(
                &Self::to_d2d_rect_impl(content),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }
        let last_mouse_point = self.last_mouse_point;
        let interactive = self.popup_animation.is_interactive();
        // The expanded popup always shows item names; the desktop hide-names
        // setting does not apply inside it.
        self.item_titles_override.set(Some(true));
        for linear_index in 0..popup_item_count {
            let item_rect = self.get_collection_popup_item_rect(self.popup_rect, linear_index);
            if item_rect.bottom <= content.top || item_rect.top >= content.bottom {
                continue;
            }

            if widget_type == DesktopWidgetType::FolderMapping {
                if !dock_popup || linear_index >= self.dock_folder_popup_widget.folder_entries.len()
                {
                    continue;
                }
                let selected = self.dock_folder_popup_widget.folder_entries[linear_index].selected;
                let hovered = interactive
                    && !selected
                    && point_in_rect(&item_rect, last_mouse_point.x, last_mouse_point.y);
                let container_ptr = self.dock_folder_popup_container_ptr;
                let host: *mut dyn ItemRenderHost =
                    self as *const DesktopApp as *mut DesktopApp as *mut dyn ItemRenderHost;
                let entry_ptr = &mut self.dock_folder_popup_widget.folder_entries[linear_index]
                    as *mut crate::types::FolderEntry;
                let mut icon = crate::core::item::FolderEntryIcon::new(
                    entry_ptr,
                    if container_ptr.is_null() {
                        None
                    } else {
                        Some(container_ptr)
                    },
                    Some(host),
                );
                let state = if selected {
                    2
                } else if hovered {
                    1
                } else {
                    0
                };
                icon.draw(context, item_rect, state);
                continue;
            }

            let Some(item_index) = popup_keys
                .get(linear_index)
                .and_then(|key| self.find_item_index_by_key(key))
            else {
                continue;
            };
            let selected = self.items[item_index].selected;
            let hovered = interactive
                && !selected
                && point_in_rect(&item_rect, last_mouse_point.x, last_mouse_point.y);
            let host: *mut dyn ItemRenderHost =
                self as *const DesktopApp as *mut DesktopApp as *mut dyn ItemRenderHost;
            let data = &mut self.items[item_index] as *mut crate::types::DesktopItem;
            let mut icon = DesktopIcon::new(data, None, Some(host));
            let state = if selected {
                2
            } else if hovered {
                1
            } else {
                0
            };
            icon.draw(context, item_rect, state);
        }
        self.item_titles_override.set(None);
        // SAFETY: matches the push above.
        unsafe { context.PopAxisAlignedClip() };

        if widget_type == DesktopWidgetType::FolderMapping && popup_item_count == 0 {
            let status = if dock_popup && self.dock_folder_popup_available {
                crate::l10n::tr("widget.folder_mapping.empty")
            } else {
                crate::l10n::tr("widget.folder_mapping.unavailable")
            };
            self.draw_popup_text_ellipsis(
                context,
                &status,
                content,
                color(1.0, 1.0, 1.0, 0.68),
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }

        // Scrollbar — same style as widget content areas.
        let cell_h = self.get_collection_popup_cell_height();
        let columns = self
            .get_collection_popup_column_count(self.popup_rect)
            .max(1);
        let rows = (i32::try_from(popup_item_count).unwrap_or(i32::MAX) + columns - 1) / columns;
        let content_height = rows * cell_h + (rows - 1).max(0) * COLLECTION_POPUP_GAP_Y;
        let visible_height = (content.bottom - content.top).max(1);
        let popup_hovered =
            interactive && point_in_rect(&self.popup_rect, last_mouse_point.x, last_mouse_point.y);
        draw_scrollbar_at(
            context,
            content,
            content_height,
            visible_height,
            self.popup_scroll_offset,
            popup_hovered,
            self.is_light_content_theme(),
            self.get_item_layout_scale(self.popup_rect),
        );

        if animation_applied {
            // SAFETY: COM setter on a live render target.
            unsafe { context.SetTransform(&previous_transform) };
        }
    }
}
