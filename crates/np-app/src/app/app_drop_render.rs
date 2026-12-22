//! Port of legacy `src/app/app_drop_render.cpp`.
//!
//! Desktop drop-preview rendering, the per-frame preview cache and deferred
//! placement of newly created desktop entries.

use std::collections::HashSet;

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1RenderTarget};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::SystemInformation::GetTickCount;

use crate::app::desktop_app::DesktopApp;
use crate::core::desktop::DesktopHost;
use crate::core::drop_model::{
    DragSourceList, DropAction, DropLandingKind, DropPreviewList, PendingLandingEntry,
};
use crate::core::slot::HitRegion;
use crate::types::{DesktopWidgetType, GridSpan};
use crate::utils::to_upper_invariant;

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// Legacy `FileNameFromPath`: the whole string when it has no separator.
fn file_name_from_path(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn strip_lnk(value: &str) -> &str {
    if value.len() > 4 && value[value.len() - 4..].eq_ignore_ascii_case(".lnk") {
        &value[..value.len() - 4]
    } else {
        value
    }
}

fn strip_ext(value: &str) -> &str {
    match value.rfind('.') {
        Some(dot) if dot != 0 => &value[..dot],
        _ => value,
    }
}

fn strip_localized_suffix<'a>(text: &'a str, suffixes: &[String]) -> &'a str {
    for suffix in suffixes {
        if !suffix.is_empty() && text.len() > suffix.len() {
            let start = text.len() - suffix.len();
            if text
                .get(start..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
            {
                return &text[..start];
            }
        }
    }
    text
}

fn strip_copy_suffix<'a>(value: &'a str, copy_suffixes: &[String]) -> &'a str {
    let mut stripped = value;
    if let Some(paren) = stripped.rfind(" (") {
        if stripped.ends_with(')') {
            stripped = &stripped[..paren];
        }
    }
    let result = strip_localized_suffix(stripped, copy_suffixes);
    if result.len() != stripped.len() {
        result
    } else {
        value
    }
}

fn eq_ignore_case(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// Legacy `MatchPendingName`.
#[must_use]
pub(crate) fn match_pending_name(item_name: &str, source_name: &str) -> bool {
    if eq_ignore_case(item_name, source_name) {
        return true;
    }
    let shortcut_suffixes = crate::l10n::translation_values("app.interact.shortcut_suffix");
    let copy_suffixes = crate::l10n::translation_values("app.interact.copy_suffix");

    let name_no_lnk = strip_lnk(item_name);
    let source_no_ext = strip_ext(source_name);
    if eq_ignore_case(name_no_lnk, source_name)
        || eq_ignore_case(item_name, source_no_ext)
        || eq_ignore_case(name_no_lnk, source_no_ext)
    {
        return true;
    }

    let name_no_shortcut = strip_localized_suffix(item_name, &shortcut_suffixes);
    let name_no_lnk_no_shortcut = strip_localized_suffix(name_no_lnk, &shortcut_suffixes);
    if eq_ignore_case(name_no_shortcut, source_name)
        || eq_ignore_case(name_no_shortcut, source_no_ext)
        || eq_ignore_case(name_no_lnk_no_shortcut, source_name)
        || eq_ignore_case(name_no_lnk_no_shortcut, source_no_ext)
    {
        return true;
    }

    let name_no_copy = strip_copy_suffix(item_name, &copy_suffixes);
    let name_no_lnk_no_copy = strip_copy_suffix(name_no_lnk, &copy_suffixes);
    let name_no_ext_no_copy = strip_copy_suffix(strip_ext(item_name), &copy_suffixes);
    eq_ignore_case(name_no_copy, source_name)
        || eq_ignore_case(name_no_copy, source_no_ext)
        || eq_ignore_case(name_no_lnk_no_copy, source_name)
        || eq_ignore_case(name_no_lnk_no_copy, source_no_ext)
        || eq_ignore_case(name_no_ext_no_copy, source_no_ext)
}

/// Per-frame desktop drop preview cache.
pub(crate) struct DropPreviewCache {
    /// Cached landing plan.
    pub preview: DropPreviewList,
    /// Whether the cached plan came from an internal item drag.
    pub has_items: bool,
    /// Drag point the cache was built for.
    pub point: POINT,
    /// Modifier bits the cache was built for.
    pub mods: i32,
    /// Target container the cache was built for.
    pub target: Option<crate::core::container::ContainerPtr>,
    /// Target slot the cache was built for.
    pub slot: Option<*mut crate::core::slot::Slot>,
    /// Hit region the cache was built for.
    pub region: HitRegion,
    /// Source entry count the cache was built for.
    pub source_count: usize,
}

impl Default for DropPreviewCache {
    fn default() -> Self {
        Self {
            preview: DropPreviewList::default(),
            has_items: false,
            point: POINT { x: -1, y: -1 },
            mods: 0,
            target: None,
            slot: None,
            region: HitRegion::None,
            source_count: 0,
        }
    }
}

impl DesktopApp {
    /// Legacy `DrawDesktopDropPreviewList`.
    pub(crate) fn draw_desktop_drop_preview_impl(
        &self,
        context: &ID2D1DeviceContext,
        preview: &DropPreviewList,
    ) {
        let Ok(target) = windows::core::Interface::cast::<ID2D1RenderTarget>(context) else {
            return;
        };
        for landing in &preview.landings {
            if landing.kind != DropLandingKind::DesktopCell {
                continue;
            }
            let span = GridSpan {
                columns: landing.span.columns.max(1),
                rows: landing.span.rows.max(1),
            };
            let target_rect = crate::app::grid_geometry::get_item_grid_rect_scaled(
                &self.grid_pages,
                &landing.cell,
                span,
                self.compact_item_grid_active(),
                1.0,
            );
            self.draw_d2d_rounded_rectangle_stroke_impl(
                &target,
                target_rect,
                6.0,
                color(0.39, 0.66, 1.0, 0.12),
                color(0.39, 0.66, 1.0, 0.50),
                2.0,
            );
        }
    }

    /// Legacy `GetCachedDesktopDropPreview`. Returns a copy so callers can draw
    /// without holding the cache borrow.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn get_cached_desktop_drop_preview(
        &self,
        has_item_drag: bool,
        source_list: &DragSourceList,
        target: crate::core::container::ContainerPtr,
        slot: Option<*mut crate::core::slot::Slot>,
        region: HitRegion,
        mods: i32,
        drag_point: POINT,
    ) -> DropPreviewList {
        let target_option = if target.is_null() { None } else { Some(target) };
        let source_count = source_list.entries.len();

        let mut cache = self.cached_drop_preview.borrow_mut();
        let cache_valid = !cache.preview.landings.is_empty()
            && cache.has_items == has_item_drag
            && cache.point.x == drag_point.x
            && cache.point.y == drag_point.y
            && cache.mods == mods
            && cache.target == target_option
            && cache.slot == slot
            && cache.region == region
            && cache.source_count == source_count;

        if !cache_valid {
            if has_item_drag {
                cache.preview = self.build_drop_preview_list_full(
                    source_list,
                    target,
                    slot,
                    region,
                    mods,
                    drag_point,
                );
            } else {
                let target_cell = self.item_cell_from_point(drag_point);
                cache.preview = if target_cell.page_id.is_empty() {
                    DropPreviewList::default()
                } else {
                    self.build_external_desktop_preview_list(
                        target_cell,
                        self.external_drag_file_count.max(1),
                    )
                };
            }
            cache.point = drag_point;
            cache.mods = mods;
            cache.target = target_option;
            cache.slot = slot;
            cache.region = region;
            cache.has_items = has_item_drag;
            cache.source_count = source_count;
        }
        cache.preview.clone()
    }

    /// Legacy `findWidgetContainer` from `ApplyPendingPlacement`.
    fn find_widget_container_for_landing(
        &self,
        widget_id: &str,
    ) -> Option<crate::core::container::ContainerPtr> {
        let data = self
            .find_widget_index_by_id(widget_id)
            .map(|index| &self.widgets[index] as *const crate::types::DesktopWidget as *mut _)
            .or_else(|| {
                self.find_collection_group_index_for_child(widget_id)
                    .map(|index| {
                        &self.widgets[index] as *const crate::types::DesktopWidget as *mut _
                    })
            })?;
        self.widget_container_ptrs
            .iter()
            .copied()
            .find(|&container| {
                self.widget_data_for_container(container)
                    .is_some_and(|container_data| std::ptr::eq(container_data, data))
            })
    }

    pub(crate) fn widget_allows_desktop_key(
        &self,
        container: Option<crate::core::container::ContainerPtr>,
        key: &str,
    ) -> bool {
        let Some(container) = container else {
            return true;
        };
        let Some(data) = self.widget_data_for_container(container) else {
            return true;
        };
        // SAFETY: widget data lives in the app-owned model.
        if unsafe { (*data).widget_type } != DesktopWidgetType::FileCategories {
            return true;
        }
        let Some(widget_index) = self.widget_index_for_data_ptr(data) else {
            return true;
        };
        let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
            return true;
        };
        match &*self.widget_instances[instance_index] {
            crate::widgets::widget_base::WidgetInstance::FileCategories(widget) => {
                widget.allows_desktop_key(key)
            }
            _ => true,
        }
    }

    /// Legacy `ApplyPendingPlacement`.
    pub(crate) fn apply_pending_placement(&mut self) {
        if !self.pending_landing_cache.active {
            return;
        }
        // SAFETY: reads the system tick counter.
        let now = unsafe { GetTickCount() };
        if now.wrapping_sub(self.pending_landing_cache.tick) > 10000 {
            self.pending_landing_cache.clear();
            return;
        }

        let mut used_slots: HashSet<String> = HashSet::new();
        for widget in &self.widgets {
            if !self.is_grouped_widget(widget) {
                crate::app::app_desktop_reload::mark_grid_area(
                    &mut used_slots,
                    &widget.grid_cell,
                    widget.grid_span,
                );
            }
        }
        for item in &self.items {
            let key = to_upper_invariant(&item.layout_key);
            if !key.is_empty()
                && !self
                    .pending_landing_cache
                    .existing_desktop_keys
                    .contains(&key)
            {
                continue;
            }
            if !item.name.is_empty() && !self.is_item_in_any_widget(item) {
                crate::app::app_desktop_reload::mark_grid_area(
                    &mut used_slots,
                    &item.grid_cell,
                    item.grid_span,
                );
            }
        }

        let entries = std::mem::take(&mut self.pending_landing_cache.entries);
        let mut entry_used = vec![false; entries.len()];
        let mut changed = false;

        for item_index in 0..self.items.len() {
            let key = to_upper_invariant(&self.items[item_index].layout_key);
            if key.is_empty()
                || self
                    .pending_landing_cache
                    .existing_desktop_keys
                    .contains(&key)
            {
                continue;
            }
            let item_name = self.items[item_index].name.clone();
            let parsing_name = self.items[item_index].parsing_name.clone();

            for (entry_index, landing) in entries.iter().enumerate() {
                if entry_used[entry_index] {
                    continue;
                }
                let mut matches_landing = false;
                if !landing.created_path.is_empty() {
                    let created_name = file_name_from_path(&landing.created_path);
                    matches_landing =
                        crate::utils::paths_equal_insensitive(&parsing_name, &landing.created_path)
                            || crate::utils::paths_equal_insensitive(
                                file_name_from_path(&parsing_name),
                                created_name,
                            )
                            || crate::utils::paths_equal_insensitive(&item_name, created_name);
                }
                if !matches_landing {
                    matches_landing = match_pending_name(&item_name, &landing.source_name)
                        || (!parsing_name.is_empty()
                            && match_pending_name(
                                file_name_from_path(&parsing_name),
                                &landing.source_name,
                            ));
                }
                if !matches_landing {
                    continue;
                }

                if landing.kind == DropLandingKind::WidgetIndex && !landing.widget_id.is_empty() {
                    let widget_container =
                        self.find_widget_container_for_landing(&landing.widget_id);
                    let Some(widget_index) = self.find_widget_index_by_id(&landing.widget_id)
                    else {
                        break;
                    };
                    if widget_index >= self.widgets.len() {
                        break;
                    }

                    self.items[item_index].grid_cell = self.widgets[widget_index].grid_cell.clone();
                    let allow_key = widget_container.is_none()
                        || landing.action == DropAction::Link
                        || self.widget_allows_desktop_key(widget_container, &key);
                    if allow_key {
                        let exists = self.widgets[widget_index]
                            .item_keys
                            .iter()
                            .any(|existing| to_upper_invariant(existing) == key);
                        if !exists {
                            let insert_at = landing
                                .insert_index
                                .min(self.widgets[widget_index].item_keys.len());
                            self.widgets[widget_index]
                                .item_keys
                                .insert(insert_at, key.clone());
                        }
                        if let Some(container) = widget_container {
                            // SAFETY: the container lives in the runtime tree.
                            unsafe { (*container).invalidate_slots() };
                        }
                    }
                } else if landing.kind == DropLandingKind::DesktopCell {
                    let mut span = self.items[item_index].grid_span;
                    span.columns = span.columns.max(1);
                    span.rows = span.rows.max(1);

                    let mut cell = landing.cell.clone();

                    // A pre-allocated overflow page: create it first when the
                    // page is not in the saved page list yet.
                    if !cell.page_id.is_empty()
                        && !self.saved_page_ids.iter().any(|id| id == &cell.page_id)
                    {
                        self.remember_saved_page_id(&cell.page_id);
                        let monitor_order = self.build_monitor_render_order();
                        let ref_page = monitor_order
                            .last()
                            .and_then(|&index| self.grid_pages.get(index))
                            .or_else(|| self.get_first_page_grid_page());
                        let Some(ref_page) = ref_page else {
                            break;
                        };
                        let (ref_columns, ref_rows) =
                            (ref_page.columns.max(1), ref_page.rows.max(1));
                        self.saved_page_columns
                            .insert(cell.page_id.clone(), ref_columns);
                        self.saved_page_rows.insert(cell.page_id.clone(), ref_rows);
                    }

                    let found = if Self::is_grid_area_valid(&cell, span)
                        && !crate::app::app_desktop_reload::are_grid_slots_marked(
                            &used_slots,
                            &cell,
                            span,
                        ) {
                        true
                    } else if let Some(free) = self.try_find_free_cell(
                        span,
                        &used_slots,
                        &landing.cell.page_id,
                        crate::app::grid_geometry::slot_from_cell(&self.grid_pages, &landing.cell),
                    ) {
                        cell = free;
                        true
                    } else {
                        false
                    };
                    if !found {
                        break;
                    }
                    self.items[item_index].slot =
                        crate::app::grid_geometry::slot_from_cell(&self.grid_pages, &cell);
                    self.items[item_index].grid_cell = cell.clone();
                    self.items[item_index].selected = true;
                    crate::app::app_desktop_reload::mark_grid_area(&mut used_slots, &cell, span);
                }

                entry_used[entry_index] = true;
                changed = true;
                break;
            }
        }

        let remaining: Vec<PendingLandingEntry> = entries
            .into_iter()
            .zip(entry_used)
            .filter_map(|(entry, used)| if used { None } else { Some(entry) })
            .collect();
        self.pending_landing_cache.entries = remaining;
        self.pending_landing_cache.active = !self.pending_landing_cache.entries.is_empty();
        if !self.pending_landing_cache.active {
            self.pending_landing_cache.existing_desktop_keys.clear();
        }

        if changed {
            self.layout_items();
            self.save_layout_slots();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, true);
                }
            }
        }
    }
}
