//! Port of the legacy `src/app/app_render_geometry.cpp`.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::ID2D1RenderTarget;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{CELL_WIDTH, MIN_CELL_HEIGHT, TEXT_EXPANDED_HEIGHT};
use crate::item_layout_rules::{available_icon_height, collapsed_text_height, title_gap};
use crate::types::GridPage;
use crate::utils::{is_rect_empty_rect, make_rect};

fn point_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `GetItemLayoutScale`.
    #[must_use]
    pub(crate) fn get_item_layout_scale(&self, bounds: RECT) -> f32 {
        let center = POINT {
            x: bounds.left + (bounds.right - bounds.left) / 2,
            y: bounds.top + (bounds.bottom - bounds.top) / 2,
        };
        for page in &self.grid_pages {
            if point_in_rect(&page.bounds, center) {
                return item_layout_scale_for_page(page);
            }
        }
        1.0
    }

    /// Whether desktop item names should be drawn for the current surface.
    ///
    /// The expanded collection popup forces names on regardless of the
    /// desktop 「桌面图标显示名称」 setting.
    #[must_use]
    pub(crate) fn item_titles_visible(&self) -> bool {
        self.item_titles_override
            .get()
            .unwrap_or_else(|| self.get_resolved_personalization().show_icon_titles)
    }

    /// Legacy `GetItemIconRect`.
    #[must_use]
    pub(crate) fn get_item_icon_rect(&self, bounds: RECT) -> RECT {
        let layout_scale = self.get_item_layout_scale(bounds);
        let inset = ((2.0 * layout_scale).round() as i32).max(1);
        let top_inset = inset;
        let cell_width = bounds.right - bounds.left;
        let cell_height = bounds.bottom - bounds.top;
        let center = POINT {
            x: bounds.left + cell_width / 2,
            y: bounds.top + cell_height / 2,
        };
        let line_height = self.item_font_size * 7.0 / 6.0 * layout_scale;
        let text_height = collapsed_text_height(line_height);
        let gap = title_gap(layout_scale);
        if !self.item_titles_visible() {
            // Hiding labels compacts the row grid, but icons should keep the
            // same visual size they had with labels instead of inflating to
            // fill the now-unused label space.
            let normal_cell_height = self
                .grid_pages
                .iter()
                .find(|page| point_in_rect(&page.bounds, center))
                .map_or(cell_height, |page| page.cell_height);
            let named_icon_height =
                available_icon_height(normal_cell_height, top_inset, gap, text_height);
            let icon_size = ((cell_width - inset * 2).max(1))
                .min(named_icon_height)
                .min((cell_height - inset * 2).max(1))
                .max(1);
            let icon_x = bounds.left + (cell_width - icon_size) / 2;
            let icon_y = bounds.top + (cell_height - icon_size) / 2;
            return make_rect(icon_x, icon_y, icon_x + icon_size, icon_y + icon_size);
        }
        if cell_height < (50.0 * layout_scale).round() as i32 {
            let icon_size = ((32.0 * layout_scale).round() as i32)
                .min((cell_width - inset * 2).max(1))
                .min((cell_height - inset * 2).max(1))
                .max(1);
            return make_rect(
                bounds.left + inset,
                bounds.top + (cell_height - icon_size) / 2,
                bounds.left + inset + icon_size,
                bounds.top + (cell_height + icon_size) / 2,
            );
        }
        let max_icon_width = (cell_width - inset * 2).max(1);
        let max_icon_height = available_icon_height(cell_height, top_inset, gap, text_height);
        let icon_size = max_icon_width.min(max_icon_height).max(1);
        let icon_x = bounds.left + (cell_width - icon_size) / 2;
        let icon_y = bounds.top + top_inset;
        make_rect(icon_x, icon_y, icon_x + icon_size, icon_y + icon_size)
    }

    /// Legacy `GetItemTextRect`.
    #[must_use]
    pub(crate) fn get_item_text_rect(&self, bounds: RECT, expanded: bool) -> RECT {
        let layout_scale = self.get_item_layout_scale(bounds);
        let icon_rect = self.get_item_icon_rect(bounds);
        let inset = ((4.0 * layout_scale).round() as i32).max(1);
        let text_top = icon_rect.bottom + title_gap(layout_scale);
        let line_height = self.item_font_size * 7.0 / 6.0 * layout_scale;
        let text_height = if expanded {
            ((TEXT_EXPANDED_HEIGHT as f32 * layout_scale).round() as i32)
                .max((line_height * 3.0).ceil() as i32)
        } else {
            collapsed_text_height(line_height)
        };
        make_rect(
            bounds.left + inset,
            text_top,
            bounds.right - inset,
            text_top + text_height,
        )
    }

    /// Legacy `GetItemSelectionRect`.
    #[must_use]
    pub(crate) fn get_item_selection_rect(&self, bounds: RECT, expanded: bool) -> RECT {
        let layout_scale = self.get_item_layout_scale(bounds);
        let icon_rect = self.get_item_icon_rect(bounds);
        let show_titles = self.item_titles_visible();
        let text_rect = if show_titles {
            self.get_item_text_rect(bounds, expanded)
        } else {
            icon_rect
        };
        let mut selection = RECT {
            left: icon_rect.left.min(text_rect.left),
            top: icon_rect.top.min(text_rect.top),
            right: icon_rect.right.max(text_rect.right),
            bottom: icon_rect.bottom.max(text_rect.bottom),
        };
        let side_inset = ((3.0 * layout_scale).round() as i32).max(1);
        let horizontal_pad = ((4.0 * layout_scale).round() as i32).max(1);
        let vertical_pad = ((2.0 * layout_scale).round() as i32).max(1);
        selection.left = (bounds.left + side_inset).max(selection.left - horizontal_pad);
        selection.top = bounds.top.max(selection.top - vertical_pad);
        selection.right = (bounds.right - side_inset).min(selection.right + horizontal_pad);
        selection.bottom = if show_titles {
            (bounds.bottom - vertical_pad).min(text_rect.bottom)
        } else {
            (bounds.bottom - vertical_pad).min(icon_rect.bottom + vertical_pad)
        };
        selection
    }

    /// Legacy `DrawD2DSeparator`.
    pub(crate) fn draw_d2d_separator(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        color: D2D1_COLOR_F,
    ) {
        if is_rect_empty_rect(&rect) {
            return;
        }
        self.ensure_brush_cache(context);
        let Some(brush) = self.cached_brush(context, color) else {
            return;
        };
        // SAFETY: drawing on the render target that owns the brush.
        unsafe {
            context.FillRectangle(&Self::to_d2d_rect_impl(rect), &brush);
        }
    }
}

fn item_layout_scale_for_page(page: &GridPage) -> f32 {
    let pitch_x = page.cell_width + if page.columns > 1 { page.gap_x } else { 0 };
    let pitch_y = page.cell_height + if page.rows > 1 { page.gap_y } else { 0 };
    (pitch_x.max(1) as f32 / CELL_WIDTH as f32)
        .min(pitch_y.max(1) as f32 / MIN_CELL_HEIGHT as f32)
        .max(0.1)
}
