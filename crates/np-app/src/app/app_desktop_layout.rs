//! Port of the legacy `src/app/app_desktop_layout.cpp` model half.
//!
//! Grid geometry for desktop items and widgets. The runtime container/object
//! tree rebuild is ported with the core widget modules.

use windows::Win32::Foundation::RECT;

use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::{get_grid_rect, slot_from_cell};
use crate::constants::DOCK_PAGE_ID;
use crate::types::{DesktopItem, DesktopWidget, GridSpan};
use crate::utils::{calculate_widget_cell_scale, to_upper_invariant};
use crate::widgets::guide_widget_rules;

impl DesktopApp {
    /// Legacy `IsItemInAnyWidget`.
    #[must_use]
    pub(crate) fn is_item_in_any_widget(&self, item: &DesktopItem) -> bool {
        let key = to_upper_invariant(&item.layout_key);
        if key.is_empty() {
            return false;
        }
        self.widgets.iter().any(|widget| {
            widget
                .item_keys
                .iter()
                .any(|candidate| to_upper_invariant(candidate) == key)
        })
    }

    /// Legacy `RemoveRedundantGuideWidgets`.
    pub(crate) fn remove_redundant_guide_widgets(&mut self) -> bool {
        let mut pages_with_visible_items = std::collections::HashSet::new();
        let mut pages_with_other_widgets = std::collections::HashSet::new();

        for item in &self.items {
            if !item.name.is_empty()
                && !item.grid_cell.page_id.is_empty()
                && item.grid_cell.page_id != DOCK_PAGE_ID
                && !self.is_item_in_any_widget(item)
            {
                pages_with_visible_items.insert(item.grid_cell.page_id.clone());
            }
        }
        for widget in &self.widgets {
            if widget.widget_type != crate::types::DesktopWidgetType::Guide
                && !self.is_grouped_widget(widget)
                && !widget.grid_cell.page_id.is_empty()
                && widget.grid_cell.page_id != DOCK_PAGE_ID
            {
                pages_with_other_widgets.insert(widget.grid_cell.page_id.clone());
            }
        }

        let previous_count = self.widgets.len();
        self.widgets.retain(|widget| {
            if widget.widget_type != crate::types::DesktopWidgetType::Guide {
                return true;
            }
            !guide_widget_rules::should_remove(
                pages_with_visible_items.contains(&widget.grid_cell.page_id),
                pages_with_other_widgets.contains(&widget.grid_cell.page_id),
            )
        });
        self.widgets.len() != previous_count
    }

    /// Legacy `ClampWidgetGridSpan`.
    #[must_use]
    pub(crate) fn clamp_widget_grid_span(
        widget: &DesktopWidget,
        span: GridSpan,
        available_columns: i32,
        available_rows: i32,
    ) -> GridSpan {
        let page_max_columns = available_columns.max(1);
        let page_max_rows = available_rows.max(1);
        let max_columns = if widget.max_grid_span.columns > 0 {
            page_max_columns.min(widget.max_grid_span.columns)
        } else {
            page_max_columns
        };
        let max_rows = if widget.max_grid_span.rows > 0 {
            page_max_rows.min(widget.max_grid_span.rows)
        } else {
            page_max_rows
        };
        let min_columns = max_columns.min(widget.min_grid_span.columns.max(1));
        let min_rows = max_rows.min(widget.min_grid_span.rows.max(1));
        GridSpan {
            columns: span.columns.clamp(min_columns, max_columns),
            rows: span.rows.clamp(min_rows, max_rows),
        }
    }

    /// Legacy `LayoutItems`.
    pub(crate) fn layout_items(&mut self) {
        // Guide is a temporary empty-page placeholder. It is removed once
        // another visible item or standalone widget occupies the page.
        self.remove_redundant_guide_widgets();

        let first_page_id = self
            .get_first_page_grid_page()
            .map(|page| page.id.clone());
        let pages: Vec<(String, i32, i32, i32, i32)> = self
            .grid_pages
            .iter()
            .map(|page| {
                (
                    page.id.clone(),
                    page.columns,
                    page.rows,
                    page.cell_width,
                    page.cell_height,
                )
            })
            .collect();

        for item in &mut self.items {
            if item.name.is_empty() {
                item.bounds = RECT::default();
                continue;
            }
            if !pages.is_empty() && item.grid_cell.page_id.is_empty() {
                if let Some(first_page_id) = &first_page_id {
                    item.grid_cell.page_id = first_page_id.clone();
                }
            }
            if let Some((_, columns, rows, _, _)) = pages
                .iter()
                .find(|page| page.0 == item.grid_cell.page_id)
            {
                item.grid_span.columns = item.grid_span.columns.clamp(1, (*columns).max(1));
                item.grid_span.rows = item.grid_span.rows.clamp(1, (*rows).max(1));
                item.grid_cell.column = item
                    .grid_cell
                    .column
                    .clamp(0, (*columns - item.grid_span.columns).max(0));
                item.grid_cell.row = item
                    .grid_cell
                    .row
                    .clamp(0, (*rows - item.grid_span.rows).max(0));
            }
            item.slot = slot_from_cell(&self.grid_pages, &item.grid_cell);
            item.bounds = get_grid_rect(&self.grid_pages, &item.grid_cell, item.grid_span);
        }

        let grouped: Vec<bool> = self
            .widgets
            .iter()
            .map(|widget| self.is_grouped_widget(widget))
            .collect();
        for (index, widget) in self.widgets.iter_mut().enumerate() {
            if grouped[index] {
                widget.bounds = RECT::default();
                widget.cell_scale = 1.0;
                continue;
            }
            if !pages.is_empty() && widget.grid_cell.page_id.is_empty() {
                if let Some(first_page_id) = &first_page_id {
                    widget.grid_cell.page_id = first_page_id.clone();
                }
            }
            if let Some((_, columns, rows, cell_width, cell_height)) = pages
                .iter()
                .find(|page| page.0 == widget.grid_cell.page_id)
            {
                let current_span = widget.grid_span;
                widget.grid_span = DesktopApp::clamp_widget_grid_span(
                    widget,
                    current_span,
                    *columns,
                    *rows,
                );
                widget.grid_cell.column = widget
                    .grid_cell
                    .column
                    .clamp(0, (*columns - widget.grid_span.columns).max(0));
                widget.grid_cell.row = widget
                    .grid_cell
                    .row
                    .clamp(0, (*rows - widget.grid_span.rows).max(0));
                widget.cell_scale = calculate_widget_cell_scale(*cell_width, *cell_height);
            } else {
                widget.cell_scale = 1.0;
            }
            widget.bounds = get_grid_rect(&self.grid_pages, &widget.grid_cell, widget.grid_span);
        }
    }
}
