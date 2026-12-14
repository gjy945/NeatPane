//! Port of the legacy `src/app/app_widget_placement.cpp`.

use std::collections::HashSet;

use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::{find_grid_page, slot_from_cell};
use crate::types::{GridCell, GridSpan};

fn overlaps(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    cell: &GridCell,
    span: GridSpan,
) -> bool {
    cell.column < right
        && left < cell.column + span.columns.max(1)
        && cell.row < bottom
        && top < cell.row + span.rows.max(1)
}

impl DesktopApp {
    /// Legacy `PlaceWidgetWithDisplacement`.
    pub(crate) fn place_widget_with_displacement(
        &mut self,
        widget_index: usize,
        target_cell: GridCell,
        target_span: GridSpan,
        is_move: bool,
    ) {
        if widget_index >= self.widgets.len() {
            return;
        }
        let Some(page) = find_grid_page(&self.grid_pages, &target_cell.page_id).cloned() else {
            return;
        };
        let target_span = Self::clamp_widget_grid_span(
            &self.widgets[widget_index],
            target_span,
            page.columns - target_cell.column,
            page.rows - target_cell.row,
        );

        // Widget-widget collision check.
        for index in 0..self.widgets.len() {
            if index == widget_index || self.is_grouped_widget(&self.widgets[index]) {
                continue;
            }
            if self.widgets[index].grid_cell.page_id != target_cell.page_id {
                continue;
            }
            if overlaps(
                target_cell.column,
                target_cell.row,
                target_cell.column + target_span.columns,
                target_cell.row + target_span.rows,
                &self.widgets[index].grid_cell,
                self.widgets[index].grid_span,
            ) {
                return;
            }
        }

        let target_right = target_cell.column + target_span.columns;
        let target_bottom = target_cell.row + target_span.rows;
        let mut displaced = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            if item.name.is_empty() || item.grid_cell.page_id != target_cell.page_id {
                continue;
            }
            if overlaps(
                target_cell.column,
                target_cell.row,
                target_right,
                target_bottom,
                &item.grid_cell,
                item.grid_span,
            ) {
                displaced.push(index);
            }
        }

        let old_cell = self.widgets[widget_index].grid_cell.clone();
        let old_span = self.widgets[widget_index].grid_span;

        let mut used_slots: HashSet<String> = HashSet::new();
        for index in 0..self.widgets.len() {
            if index == widget_index || self.is_grouped_widget(&self.widgets[index]) {
                continue;
            }
            crate::app::app_desktop_reload::mark_grid_area(
                &mut used_slots,
                &self.widgets[index].grid_cell,
                self.widgets[index].grid_span,
            );
        }
        crate::app::app_desktop_reload::mark_grid_area(&mut used_slots, &target_cell, target_span);

        for (index, item) in self.items.iter().enumerate() {
            if item.name.is_empty() || displaced.contains(&index) {
                continue;
            }
            if is_move
                && item.grid_cell.page_id == old_cell.page_id
                && overlaps(
                    old_cell.column,
                    old_cell.row,
                    old_cell.column + old_span.columns,
                    old_cell.row + old_span.rows,
                    &item.grid_cell,
                    item.grid_span,
                )
            {
                continue;
            }
            crate::app::app_desktop_reload::mark_grid_area(
                &mut used_slots,
                &item.grid_cell,
                item.grid_span,
            );
        }

        displaced.sort_by(|&a, &b| {
            if self.items[a].grid_cell.page_id != self.items[b].grid_cell.page_id {
                return self.items[a].grid_cell.page_id.cmp(&self.items[b].grid_cell.page_id);
            }
            let slot_a = slot_from_cell(&self.grid_pages, &self.items[a].grid_cell);
            let slot_b = slot_from_cell(&self.grid_pages, &self.items[b].grid_cell);
            slot_a.cmp(&slot_b)
        });

        self.widgets[widget_index].grid_cell = target_cell.clone();
        self.widgets[widget_index].grid_span = target_span;

        let visible_page_ids: HashSet<String> =
            self.grid_pages.iter().map(|page| page.id.clone()).collect();
        let old_area_slot = slot_from_cell(&self.grid_pages, &old_cell);
        let search_start =
            slot_from_cell(&self.grid_pages, &target_cell) + target_span.rows.max(1);

        for item_index in displaced {
            let span = self.items[item_index].grid_span;
            let mut placed = None;
            if is_move {
                if let Some(cell) = self.try_find_free_cell(
                    span,
                    &used_slots,
                    &old_cell.page_id,
                    old_area_slot,
                ) {
                    placed = Some(cell);
                } else if let Some(cell) = self.try_find_free_cell(
                    span,
                    &used_slots,
                    &target_cell.page_id,
                    0,
                ) {
                    placed = Some(cell);
                }
            } else if let Some(cell) = self.try_find_free_cell(
                span,
                &used_slots,
                &target_cell.page_id,
                search_start,
            ) {
                placed = Some(cell);
            }

            if placed.is_none() {
                'search: for page_id in self.saved_page_ids.clone() {
                    if visible_page_ids.contains(&page_id) {
                        continue;
                    }
                    let (Some(columns), Some(rows)) = (
                        self.saved_page_columns.get(&page_id).copied(),
                        self.saved_page_rows.get(&page_id).copied(),
                    ) else {
                        continue;
                    };
                    let capacity = (columns * rows).max(1);
                    for slot in 0..capacity {
                        let candidate = GridCell {
                            page_id: page_id.clone(),
                            column: slot / rows.max(1),
                            row: slot % rows.max(1),
                        };
                        if candidate.column + span.columns <= columns
                            && candidate.row + span.rows <= rows
                            && !crate::app::app_desktop_reload::are_grid_slots_marked(
                                &used_slots,
                                &candidate,
                                span,
                            )
                        {
                            placed = Some(candidate);
                            break 'search;
                        }
                    }
                }
            }

            if let Some(cell) = placed {
                self.items[item_index].slot = slot_from_cell(&self.grid_pages, &cell);
                self.items[item_index].grid_cell = cell.clone();
                crate::app::app_desktop_reload::mark_grid_area(
                    &mut used_slots,
                    &cell,
                    span,
                );
            }
        }

        if self.widgets[widget_index].widget_type == crate::types::DesktopWidgetType::Collection
            && self.widgets[widget_index].scroll_container_mode
            && (target_span.columns < 2 || target_span.rows < 2)
        {
            self.widgets[widget_index].scroll_container_mode = false;
            self.widgets[widget_index].scroll_offset = 0;
        }

        self.layout_items();
        self.save_layout_slots();
    }
}
