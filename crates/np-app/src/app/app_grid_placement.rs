//! Port of the legacy `src/app/app_grid_placement.cpp`.

use std::collections::{HashMap, HashSet};

use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::{grid_area_fits_page, slot_from_cell};
use crate::types::{GridCell, GridSpan};
use crate::widgets::collection_group_rules::should_occupy_desktop_grid;

impl DesktopApp {
    /// Tries a page's slots for a free placement of `span`.
    fn try_place_on_page(
        used: &HashSet<String>,
        page_id: &str,
        columns: i32,
        rows: i32,
        next_slot: &mut i32,
        span: GridSpan,
    ) -> Option<GridCell> {
        let capacity = (columns * rows).max(1);
        for slot in *next_slot..capacity {
            let candidate = GridCell {
                page_id: page_id.to_owned(),
                column: slot / rows.max(1),
                row: slot % rows.max(1),
            };
            if candidate.column + span.columns <= columns
                && candidate.row + span.rows <= rows
                && !crate::app::app_desktop_reload::are_grid_slots_marked(
                    used, &candidate, span,
                )
            {
                *next_slot = slot + 1;
                return Some(candidate);
            }
        }
        None
    }

    /// Legacy `findFreeCellOrGrow` helper.
    fn find_free_cell_or_grow(
        &mut self,
        span: GridSpan,
        used: &HashSet<String>,
        preferred_page_id: &str,
        new_page_slots: &mut HashMap<String, i32>,
    ) -> Option<GridCell> {
        if let Some(cell) = self.try_find_free_cell(span, used, preferred_page_id, 0) {
            return Some(cell);
        }

        let visible: HashSet<String> =
            self.grid_pages.iter().map(|page| page.id.clone()).collect();
        for page_id in self.saved_page_ids.clone() {
            if visible.contains(&page_id) {
                continue;
            }
            let (Some(columns), Some(rows)) = (
                self.saved_page_columns.get(&page_id).copied(),
                self.saved_page_rows.get(&page_id).copied(),
            ) else {
                continue;
            };
            let mut dummy_slot = 0;
            if let Some(cell) =
                Self::try_place_on_page(used, &page_id, columns, rows, &mut dummy_slot, span)
            {
                return Some(cell);
            }
        }
        let page_ids: Vec<String> = new_page_slots.keys().cloned().collect();
        for page_id in page_ids {
            let columns = self.saved_page_columns.get(&page_id).copied().unwrap_or(1);
            let rows = self.saved_page_rows.get(&page_id).copied().unwrap_or(1);
            let next_slot = new_page_slots.entry(page_id.clone()).or_insert(0);
            if let Some(cell) =
                Self::try_place_on_page(used, &page_id, columns, rows, next_slot, span)
            {
                return Some(cell);
            }
        }

        let order = self.build_monitor_render_order();
        let last_index = *order.last()?;
        let last_page = self.grid_pages[last_index].clone();
        let new_page_id = self.generate_page_id();
        self.remember_saved_page_id(&new_page_id);
        self.saved_page_columns
            .insert(new_page_id.clone(), last_page.columns);
        self.saved_page_rows.insert(new_page_id.clone(), last_page.rows);
        new_page_slots.insert(new_page_id.clone(), 1);
        Some(GridCell {
            page_id: new_page_id,
            column: 0,
            row: 0,
        })
    }

    /// Legacy `RelayoutDisplacedItems`.
    pub(crate) fn relayout_displaced_items(&mut self) {
        let mut used_slots: HashSet<String> = HashSet::new();
        let mut new_page_slots: HashMap<String, i32> = HashMap::new();

        // Widgets.
        let mut displaced_widgets = Vec::new();
        for index in 0..self.widgets.len() {
            let grouped = self.is_grouped_widget(&self.widgets[index]);
            let dock_exclusive = self.is_dock_exclusive_widget_id(&self.widgets[index].id);
            if !crate::item_layout_rules::should_relayout_desktop_widget(grouped, dock_exclusive) {
                if dock_exclusive {
                    self.widgets[index].grid_cell = GridCell {
                        page_id: crate::constants::DOCK_PAGE_ID.to_owned(),
                        column: 0,
                        row: 0,
                    };
                }
                continue;
            }
            let page_id = self.widgets[index].grid_cell.page_id.clone();
            if let Some(page) = crate::app::grid_geometry::find_grid_page(&self.grid_pages, &page_id)
                .cloned()
            {
                let span = Self::clamp_widget_grid_span(
                    &self.widgets[index],
                    self.widgets[index].grid_span,
                    page.columns,
                    page.rows,
                );
                self.widgets[index].grid_span = span;
                let cell = self.widgets[index].grid_cell.clone();
                if grid_area_fits_page(&page, &cell, span)
                    && !crate::app::app_desktop_reload::are_grid_slots_marked(
                        &used_slots,
                        &cell,
                        span,
                    )
                {
                    crate::app::app_desktop_reload::mark_grid_area(&mut used_slots, &cell, span);
                } else {
                    displaced_widgets.push(index);
                }
                continue;
            }
            let (Some(columns), Some(rows)) = (
                self.saved_page_columns.get(&page_id).copied(),
                self.saved_page_rows.get(&page_id).copied(),
            ) else {
                displaced_widgets.push(index);
                continue;
            };
            let span = Self::clamp_widget_grid_span(
                &self.widgets[index],
                self.widgets[index].grid_span,
                columns,
                rows,
            );
            self.widgets[index].grid_span = span;
            let cell = self.widgets[index].grid_cell.clone();
            if cell.column >= 0
                && cell.row >= 0
                && cell.column + span.columns <= columns
                && cell.row + span.rows <= rows
                && !crate::app::app_desktop_reload::are_grid_slots_marked(
                    &used_slots,
                    &cell,
                    span,
                )
            {
                crate::app::app_desktop_reload::mark_grid_area(&mut used_slots, &cell, span);
                continue;
            }
            displaced_widgets.push(index);
        }
        for widget_index in displaced_widgets {
            let span = self.widgets[widget_index].grid_span;
            let preferred = self.widgets[widget_index].grid_cell.page_id.clone();
            if let Some(cell) = self.find_free_cell_or_grow(
                span,
                &used_slots,
                &preferred,
                &mut new_page_slots,
            ) {
                self.widgets[widget_index].grid_cell = cell.clone();
                crate::app::app_desktop_reload::mark_grid_area(&mut used_slots, &cell, span);
            }
        }

        // Desktop items.
        let collected = self.collected_keys_cache.clone();
        for index in 0..self.items.len() {
            if self.items[index].name.is_empty() {
                continue;
            }
            let key = crate::utils::to_upper_invariant(&self.items[index].layout_key);
            if !key.is_empty() && collected.contains(&key) {
                continue;
            }
            let page_id = self.items[index].grid_cell.page_id.clone();
            let mut placed = false;
            if let Some(page) =
                crate::app::grid_geometry::find_grid_page(&self.grid_pages, &page_id).cloned()
            {
                let span = self.items[index].grid_span;
                let span = GridSpan {
                    columns: span.columns.clamp(1, page.columns.max(1)),
                    rows: span.rows.clamp(1, page.rows.max(1)),
                };
                self.items[index].grid_span = span;
                let cell = self.items[index].grid_cell.clone();
                if grid_area_fits_page(&page, &cell, span)
                    && !crate::app::app_desktop_reload::are_grid_slots_marked(
                        &used_slots,
                        &cell,
                        span,
                    )
                {
                    crate::app::app_desktop_reload::mark_grid_area(&mut used_slots, &cell, span);
                    placed = true;
                }
            } else if !page_id.is_empty() {
                if let (Some(columns), Some(rows)) = (
                    self.saved_page_columns.get(&page_id).copied(),
                    self.saved_page_rows.get(&page_id).copied(),
                ) {
                    let span = self.items[index].grid_span;
                    let cell = self.items[index].grid_cell.clone();
                    if cell.column >= 0
                        && cell.row >= 0
                        && cell.column + span.columns <= columns
                        && cell.row + span.rows <= rows
                        && !crate::app::app_desktop_reload::are_grid_slots_marked(
                            &used_slots,
                            &cell,
                            span,
                        )
                    {
                        crate::app::app_desktop_reload::mark_grid_area(
                            &mut used_slots,
                            &cell,
                            span,
                        );
                        placed = true;
                    }
                }
            }
            if placed {
                continue;
            }
            let span = self.items[index].grid_span;
            let preferred = self.items[index].grid_cell.page_id.clone();
            if let Some(cell) =
                self.find_free_cell_or_grow(span, &used_slots, &preferred, &mut new_page_slots)
            {
                self.items[index].slot = slot_from_cell(&self.grid_pages, &cell);
                self.items[index].grid_cell = cell.clone();
                crate::app::app_desktop_reload::mark_grid_area(&mut used_slots, &cell, span);
            }
        }
    }
}

/// Keeps the collection-group rule import referenced by the widget pass.
const _: fn(bool) -> bool = should_occupy_desktop_grid;
