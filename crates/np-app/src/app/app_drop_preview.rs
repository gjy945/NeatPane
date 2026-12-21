//! Port of legacy `src/app/app_drop_preview.cpp`.
//!
//! Drag source normalization and destination preview planning. The execution
//! pipeline lives in `app_drop_execution.rs`; the preview renderer loads with
//! `app_drop_render.rs`.

use std::cell::RefCell;
use std::collections::HashSet;

use windows::Win32::Foundation::POINT;

use crate::app::desktop_app::DesktopApp;
use crate::core::container::{Container, ContainerPtr};
use crate::core::desktop::DesktopHost;
use crate::core::dock::{DockEntryItem, DockFrequentItem};
use crate::core::drag_target_resolver::DragTargetResolver;
use crate::core::drop_model::{
    drop_action_from_mods, DragSourceEntry, DragSourceList, DropAction, DropLanding,
    DropLandingKind, DropPreviewList, DropSourceKind, DropTargetKind,
};
use crate::core::item::ItemKind;
use crate::core::slot::HitRegion;
use crate::types::{DesktopWidget, DesktopWidgetType, GridCell, GridSpan};
use crate::widgets::collection_group::CollectionGroup;
use crate::widgets::file_group::{FileGroup, FileGroupEntryItem};
use crate::widgets::widget_base::WidgetInstance;

fn is_shortcut_path(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let extension = path.rfind('.').map(|dot| &path[dot..]).unwrap_or_default();
    extension.eq_ignore_ascii_case(".lnk")
}

impl DesktopApp {
    /// Legacy `BuildDragSourceList`.
    #[must_use]
    pub(crate) fn build_drag_source_list_full(
        &self,
        source_items: &[crate::core::item::ItemPtr],
        origin: ContainerPtr,
    ) -> DragSourceList {
        let mut list = DragSourceList::default();
        list.bind_runtime_origin(if origin.is_null() { None } else { Some(origin) });

        let mut origin_container = origin;
        let mut origin_data = self.widget_data_for_container(origin);
        let mut file_group_index: Option<usize> = None;
        if let Some(data) = origin_data {
            // SAFETY: widget data lives in the app-owned model.
            if unsafe { (*data).widget_type } == DesktopWidgetType::FileGroup {
                file_group_index = self.widget_index_for_data_ptr(data);
            }
        }
        let file_group_label_drag = source_items.iter().any(|&item| {
            !item.is_null() &&
                // SAFETY: drag source items are live items.
                unsafe { (*item).kind() } == ItemKind::FileGroupEntry
        });
        if let Some(group_index) = file_group_index {
            if !file_group_label_drag {
                if let Some(instance_index) = self.widget_instance_index_for_data(group_index) {
                    if let WidgetInstance::FileGroup(group) =
                        &*self.widget_instances[instance_index]
                    {
                        let logical_source = source_items
                            .first()
                            .copied()
                            .and_then(|item| group.source_container_for_item(item))
                            .or_else(|| group.get_active_source_container());
                        if let Some(logical) = logical_source {
                            // SAFETY: the hosted source lives in the group cache.
                            unsafe {
                                origin_container = (*logical).container_ptr();
                                origin_data = (*logical).data_ptr();
                            }
                            list.bind_runtime_origin(Some(origin_container));
                        }
                    }
                }
            }
        }
        if let Some(data) = origin_data {
            // SAFETY: widget data lives in the app-owned model.
            let data_ref = unsafe { &*data };
            list.has_origin_widget = true;
            list.origin_widget_id = data_ref.id.clone();
            list.origin_widget_type = data_ref.widget_type;
        }

        let file_group_for_item = |item: crate::core::item::ItemPtr| -> Option<*mut DesktopWidget> {
            let group_index = file_group_index?;
            let instance_index = self.widget_instance_index_for_data(group_index)?;
            let WidgetInstance::FileGroup(group) = &*self.widget_instances[instance_index] else {
                return None;
            };
            let logical = group.source_container_for_item(item)?;
            // SAFETY: the hosted source lives in the group cache.
            unsafe { (*logical).data_ptr() }
        };

        for &src in source_items {
            if src.is_null() {
                continue;
            }
            // SAFETY: drag source items outlive the session.
            let item = unsafe { &mut *src };
            let mut entry = DragSourceEntry::new();
            entry.item = Some(src);
            entry.source_index = list.entries.len();
            entry.display_name = item.title();
            entry.file_path = item.path();

            match item.kind() {
                ItemKind::DockEntry => {
                    // SAFETY: kind checked above.
                    let dock_item = unsafe { &*(src as *mut DockEntryItem) };
                    entry.from_dock = true;
                    let reference = dock_item.reference();
                    let entry_type = dock_item.entry_type();
                    entry.dock_reference = reference.clone();
                    entry.dock_entry_type = entry_type;
                    if entry_type == crate::types::DockEntryType::DesktopItem {
                        entry.kind = DropSourceKind::DesktopIcon;
                        entry.desktop_key = reference;
                        entry.desktop_index = self
                            .find_item_index_by_key(&entry.desktop_key)
                            .unwrap_or(usize::MAX);
                        list.has_desktop_icons = true;
                        if entry.desktop_index < self.items.len() {
                            let desktop_item = &self.items[entry.desktop_index];
                            entry.file_path = desktop_item.parsing_name.clone();
                            entry.original_cell = desktop_item.grid_cell.clone();
                            entry.original_span = desktop_item.grid_span;
                            entry.protected_desktop_icon =
                                self.is_protected_desktop_icon(desktop_item);
                        }
                    } else {
                        entry.kind = DropSourceKind::Widget;
                        list.has_widgets = true;
                        if let Some(widget_index) =
                            self.find_widget_index_by_id(&entry.dock_reference)
                        {
                            if widget_index < self.widgets.len() {
                                entry.original_cell = self.widgets[widget_index].grid_cell.clone();
                                entry.original_span = self.widgets[widget_index].grid_span;
                            }
                        }
                    }
                }
                ItemKind::DockFrequent => {
                    // SAFETY: kind checked above.
                    let frequent = unsafe { &*(src as *mut DockFrequentItem) };
                    entry.from_dock = true;
                    entry.kind = DropSourceKind::DesktopIcon;
                    entry.desktop_index = frequent.item_index();
                    list.has_desktop_icons = true;
                    if entry.desktop_index < self.items.len() {
                        let desktop_item = &self.items[entry.desktop_index];
                        entry.desktop_key = desktop_item.layout_key.clone();
                        entry.file_path = desktop_item.parsing_name.clone();
                        entry.original_cell = desktop_item.grid_cell.clone();
                        entry.original_span = desktop_item.grid_span;
                    }
                }
                ItemKind::Widget => {
                    entry.kind = DropSourceKind::Widget;
                    list.has_widgets = true;
                }
                ItemKind::CollectionGroupEntry => {
                    // SAFETY: kind checked above.
                    let group_entry = unsafe {
                        &*(src as *mut crate::widgets::collection_group::CollectionGroupEntryItem)
                    };
                    entry.kind = DropSourceKind::CollectionGroupEntry;
                    entry.widget_id = group_entry.collection_id();
                    list.has_collection_group_entries = true;
                    if let Some(widget_index) = self.find_widget_index_by_id(&entry.widget_id) {
                        if widget_index < self.widgets.len() {
                            entry.original_cell = self.widgets[widget_index].grid_cell.clone();
                            entry.original_span = self.widgets[widget_index].grid_span;
                        }
                    }
                }
                ItemKind::FileGroupEntry => {
                    list.has_file_group_source_labels = true;
                    // SAFETY: kind checked above.
                    let source_label = unsafe { &*(src as *mut FileGroupEntryItem) };
                    entry.widget_id = source_label.child_widget_id();
                    if let Some(widget_index) = self.find_widget_index_by_id(&entry.widget_id) {
                        if widget_index < self.widgets.len() {
                            entry.original_cell = self.widgets[widget_index].grid_cell.clone();
                            entry.original_span = self.widgets[widget_index].grid_span;
                            if self.widgets[widget_index].widget_type
                                == DesktopWidgetType::FolderMapping
                            {
                                entry.kind = DropSourceKind::Widget;
                                entry.dock_entry_type = crate::types::DockEntryType::FolderMapping;
                                list.has_widgets = true;
                            } else {
                                entry.kind = DropSourceKind::FileGroupEntry;
                                list.has_file_group_entries = true;
                            }
                        }
                    }
                }
                ItemKind::DesktopIcon => {
                    entry.kind = DropSourceKind::DesktopIcon;
                    list.has_desktop_icons = true;
                    if let Some(data) = origin_data {
                        // SAFETY: widget data lives in the app-owned model.
                        if unsafe { (*data).widget_type } == DesktopWidgetType::CollectionGroup {
                            let active_id = self
                                .collection_group_for_container(origin_container)
                                .map(CollectionGroup::active_collection_id)
                                .unwrap_or_else(|| unsafe { (*data).active_category_id.clone() });
                            entry.widget_id = active_id;
                        } else if file_group_index.is_some() {
                            if let Some(logical) = file_group_for_item(src) {
                                // SAFETY: widget data lives in the app-owned model.
                                entry.widget_id = unsafe { (*logical).id.clone() };
                            }
                        }
                    }
                    // SAFETY: kind checked above.
                    let icon = unsafe { &*(src as *mut crate::core::item::DesktopIcon) };
                    let desktop_item = icon.desktop_item();
                    if !desktop_item.is_null() {
                        // SAFETY: the desktop model owns the item.
                        let desktop_item = unsafe { &*desktop_item };
                        entry.desktop_key = desktop_item.layout_key.clone();
                        entry.desktop_index = self
                            .find_item_index_by_key(&desktop_item.layout_key)
                            .unwrap_or(usize::MAX);
                        entry.original_cell = desktop_item.grid_cell.clone();
                        entry.original_span = desktop_item.grid_span;
                        entry.protected_desktop_icon = self.is_protected_desktop_icon(desktop_item);
                        if entry.file_path.is_empty() && !entry.protected_desktop_icon {
                            entry.file_path = item.path();
                        }
                    }
                }
                ItemKind::FolderEntryIcon => {
                    entry.kind = DropSourceKind::FolderEntry;
                    list.has_folder_entries = true;
                    if file_group_index.is_some() {
                        if let Some(logical) = file_group_for_item(src) {
                            // SAFETY: widget data lives in the app-owned model.
                            entry.widget_id = unsafe { (*logical).id.clone() };
                        }
                    }
                }
                ItemKind::ExternalFileItem => {
                    entry.kind = DropSourceKind::ExternalFile;
                    list.has_external_files = true;
                }
                ItemKind::DockRunning | ItemKind::Unknown => {}
            }

            if let Some(data) = origin_data {
                // SAFETY: widget data lives in the app-owned model.
                let data = unsafe { &*data };
                if data.widget_type == DesktopWidgetType::FolderMapping {
                    if let Some(index) = data.folder_entries.iter().position(|folder_entry| {
                        crate::utils::paths_equal_insensitive(
                            &folder_entry.full_path,
                            &entry.file_path,
                        )
                    }) {
                        entry.member_index = index;
                    }
                } else if data.widget_type == DesktopWidgetType::CollectionGroup {
                    if entry.kind == DropSourceKind::CollectionGroupEntry
                        && !entry.widget_id.is_empty()
                    {
                        if let Some(index) = data
                            .child_widget_ids
                            .iter()
                            .position(|id| id == &entry.widget_id)
                        {
                            entry.member_index = index;
                        }
                    } else if entry.kind == DropSourceKind::DesktopIcon
                        && !entry.widget_id.is_empty()
                        && !entry.desktop_key.is_empty()
                    {
                        if let Some(child_index) = self.find_widget_index_by_id(&entry.widget_id) {
                            if child_index < self.widgets.len() {
                                let normalized_key =
                                    crate::utils::to_upper_invariant(&entry.desktop_key);
                                if let Some(index) =
                                    self.widgets[child_index].item_keys.iter().position(|key| {
                                        crate::utils::to_upper_invariant(key) == normalized_key
                                    })
                                {
                                    entry.member_index = index;
                                }
                            }
                        }
                    }
                } else if data.widget_type == DesktopWidgetType::FileGroup {
                    if entry.kind == DropSourceKind::FileGroupEntry && !entry.widget_id.is_empty() {
                        if let Some(index) = data
                            .child_widget_ids
                            .iter()
                            .position(|id| id == &entry.widget_id)
                        {
                            entry.member_index = index;
                        }
                    }
                } else if !entry.desktop_key.is_empty() {
                    let normalized_key = crate::utils::to_upper_invariant(&entry.desktop_key);
                    if let Some(index) = data
                        .item_keys
                        .iter()
                        .position(|key| crate::utils::to_upper_invariant(key) == normalized_key)
                    {
                        entry.member_index = index;
                    }
                }
            }

            if entry.original_span.columns <= 0 {
                entry.original_span.columns = 1;
            }
            if entry.original_span.rows <= 0 {
                entry.original_span.rows = 1;
            }
            list.entries.push(entry);
        }
        list
    }

    /// Legacy `IsDropFileBacked`.
    #[must_use]
    pub(crate) fn is_drop_file_backed(
        &self,
        source_list: &DragSourceList,
        target_kind: DropTargetKind,
        action: DropAction,
    ) -> bool {
        if source_list.is_empty() {
            return false;
        }
        if target_kind == DropTargetKind::FolderMapping {
            return true;
        }
        if action == DropAction::Copy || action == DropAction::Link {
            return true;
        }
        source_list.has_external_files || source_list.has_folder_entries
    }

    /// Legacy `IsAutoCollectFileCategorySource`.
    #[must_use]
    pub(crate) fn is_auto_collect_file_category_source(
        &self,
        source_list: &DragSourceList,
    ) -> bool {
        if !source_list.has_origin_widget
            || source_list.origin_widget_type != DesktopWidgetType::FileCategories
        {
            return false;
        }
        self.widgets
            .iter()
            .any(|widget| widget.id == source_list.origin_widget_id && widget.auto_collect)
    }

    fn collection_group_for_container(&self, container: ContainerPtr) -> Option<&CollectionGroup> {
        let data = self.widget_data_for_container(container)?;
        let widget_index = self.widget_index_for_data_ptr(data)?;
        let instance_index = self.widget_instance_index_for_data(widget_index)?;
        match &*self.widget_instances[instance_index] {
            WidgetInstance::CollectionGroup(group) => Some(group),
            _ => None,
        }
    }

    fn file_group_for_container(&self, container: ContainerPtr) -> Option<&FileGroup> {
        let data = self.widget_data_for_container(container)?;
        let widget_index = self.widget_index_for_data_ptr(data)?;
        let instance_index = self.widget_instance_index_for_data(widget_index)?;
        match &*self.widget_instances[instance_index] {
            WidgetInstance::FileGroup(group) => Some(group),
            _ => None,
        }
    }

    fn drop_insert_index_for_container(
        &self,
        container: ContainerPtr,
        slot: Option<*mut crate::core::slot::Slot>,
        region: HitRegion,
    ) -> usize {
        if self.is_dock_folder_popup_container(container) {
            let entry_count = self.dock_folder_popup_widget.folder_entries.len();
            return match slot {
                Some(slot) => {
                    // SAFETY: the slot pointer is owned by the popup slot cache.
                    let index =
                        unsafe { (*slot).index() } + usize::from(region == HitRegion::SortAfter);
                    index.min(entry_count)
                }
                None => entry_count,
            };
        }
        let Some(data) = self.widget_data_for_container(container) else {
            return 0;
        };
        let Some(widget_index) = self.widget_index_for_data_ptr(data) else {
            return 0;
        };
        let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
            return 0;
        };
        match &*self.widget_instances[instance_index] {
            WidgetInstance::Collection(widget) => widget.drop_insert_index(slot, region),
            WidgetInstance::CollectionGroup(widget) => widget.drop_insert_index(slot, region),
            WidgetInstance::FileGroup(widget) => widget.drop_insert_index(slot, region),
            WidgetInstance::FileCategories(widget) => widget.drop_insert_index(slot, region),
            WidgetInstance::FolderMapping(widget) => widget.drop_insert_index(slot, region),
            WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => 0,
        }
    }

    /// Legacy `BuildDropPreviewList`.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_drop_preview_list_full(
        &self,
        source_list: &DragSourceList,
        target: ContainerPtr,
        target_slot: Option<*mut crate::core::slot::Slot>,
        region: HitRegion,
        mods: i32,
        drop_point: POINT,
    ) -> DropPreviewList {
        let mut preview = DropPreviewList {
            target_container: if target.is_null() { None } else { Some(target) },
            ..Default::default()
        };
        if source_list.is_empty()
            || target.is_null()
            || source_list.has_widgets
            || region == HitRegion::Handoff
        {
            return preview;
        }
        // SAFETY: the target container lives in the app-owned runtime tree.
        if !DragTargetResolver::accepts_internal(unsafe { &*target }, source_list) {
            return preview;
        }

        let default_action = if source_list.has_external_files {
            DropAction::Copy
        } else {
            DropAction::Move
        };
        preview.action = drop_action_from_mods(mods, default_action);

        let is_desktop_target = self.containers.first().is_some_and(|container| {
            std::ptr::addr_eq(
                &**container as *const dyn Container,
                target as *const dyn Container,
            )
        });
        if is_desktop_target {
            preview.target_kind = DropTargetKind::Desktop;
            if source_list.has_collection_group_entries || source_list.has_file_group_entries {
                preview.action = DropAction::Move;
                preview.file_backed = false;
                let target_cell = self.cell_from_point_for_drag(drop_point);
                preview.anchor_cell = target_cell.clone();
                let Some(page) = crate::app::grid_geometry::find_grid_page(
                    &self.grid_pages,
                    &target_cell.page_id,
                )
                .cloned() else {
                    return preview;
                };

                let used_slots = RefCell::new(HashSet::new());
                {
                    let mut used_slots = used_slots.borrow_mut();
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
                        if !item.name.is_empty() && !self.is_item_in_any_widget(item) {
                            crate::app::app_desktop_reload::mark_grid_area(
                                &mut used_slots,
                                &item.grid_cell,
                                item.grid_span,
                            );
                        }
                    }
                }

                let mut group_entries: Vec<&DragSourceEntry> = Vec::new();
                let mut requested_spans: Vec<crate::widgets::collection_group_rules::Span> =
                    Vec::new();
                for entry in &source_list.entries {
                    let matching_entry = if source_list.has_collection_group_entries {
                        entry.kind == DropSourceKind::CollectionGroupEntry
                    } else {
                        entry.kind == DropSourceKind::FileGroupEntry
                    };
                    if !matching_entry {
                        continue;
                    }
                    group_entries.push(entry);
                    requested_spans.push(crate::widgets::collection_group_rules::Span {
                        columns: entry.original_span.columns,
                        rows: entry.original_span.rows,
                    });
                }
                let placements = crate::widgets::collection_group_rules::plan_exact_placements(
                    page.columns,
                    page.rows,
                    target_cell.column,
                    target_cell.row,
                    &requested_spans,
                    |placement| {
                        crate::app::app_desktop_reload::are_grid_slots_marked(
                            &used_slots.borrow(),
                            &GridCell {
                                page_id: target_cell.page_id.clone(),
                                column: placement.column,
                                row: placement.row,
                            },
                            GridSpan {
                                columns: placement.span.columns,
                                rows: placement.span.rows,
                            },
                        )
                    },
                    |placement| {
                        crate::app::app_desktop_reload::mark_grid_area(
                            &mut used_slots.borrow_mut(),
                            &GridCell {
                                page_id: target_cell.page_id.clone(),
                                column: placement.column,
                                row: placement.row,
                            },
                            GridSpan {
                                columns: placement.span.columns,
                                rows: placement.span.rows,
                            },
                        );
                    },
                );
                let Some(placements) = placements else {
                    return preview;
                };

                for (index, placement) in placements.iter().enumerate() {
                    preview.landings.push(DropLanding {
                        kind: DropLandingKind::DesktopCell,
                        source_index: group_entries[index].source_index,
                        cell: GridCell {
                            page_id: target_cell.page_id.clone(),
                            column: placement.column,
                            row: placement.row,
                        },
                        span: GridSpan {
                            columns: placement.span.columns,
                            rows: placement.span.rows,
                        },
                        ..Default::default()
                    });
                }
                return preview;
            }
            if preview.action == DropAction::Move
                && self.is_auto_collect_file_category_source(source_list)
            {
                return preview;
            }

            let use_pointer_cell = source_list.has_origin_widget
                && source_list.origin_widget_type == DesktopWidgetType::CollectionGroup;
            let adjusted = if source_list.origin.is_none() || use_pointer_cell {
                drop_point
            } else {
                self.get_drag_target_point(drop_point)
            };
            let mut target_cell = self.cell_from_point_for_drag(adjusted);
            let internal_move =
                !self.is_drop_file_backed(source_list, preview.target_kind, preview.action);
            if internal_move {
                target_cell = self.find_best_drop_cell(target_cell);
            }
            preview.anchor_cell = target_cell.clone();
            preview.file_backed = !internal_move;
            preview.landings = self.build_desktop_landings(source_list, target_cell, internal_move);
            return preview;
        }

        let Some(initial_target_widget) = self.widget_data_for_container(target) else {
            return preview;
        };
        preview.target_widget = Some(initial_target_widget);

        if source_list.has_collection_group_entries || source_list.has_file_group_entries {
            let expected_group = if source_list.has_collection_group_entries {
                DesktopWidgetType::CollectionGroup
            } else {
                DesktopWidgetType::FileGroup
            };
            // SAFETY: widget data lives in the app-owned model.
            let target_widget = preview.target_widget.expect("checked above");
            if unsafe { (*target_widget).widget_type } != expected_group {
                return preview;
            }
            preview.target_kind = DropTargetKind::KeyedWidget;
            preview.action = DropAction::Move;
            preview.file_backed = false;
            preview.insert_index =
                self.drop_insert_index_for_container(target, target_slot, region);
            let empty_group_tab_point =
                if unsafe { (*target_widget).widget_type } == DesktopWidgetType::CollectionGroup {
                    self.collection_group_for_container(target)
                        .is_some_and(|group| group.category_id_at_point(drop_point).is_empty())
                } else {
                    self.file_group_for_container(target)
                        .is_some_and(|group| group.source_id_at_point(drop_point).is_empty())
                };
            if empty_group_tab_point {
                // SAFETY: widget data lives in the app-owned model.
                preview.insert_index = unsafe { (*target_widget).child_widget_ids.len() };
            }
            for entry in &source_list.entries {
                let matching_entry = if source_list.has_collection_group_entries {
                    entry.kind == DropSourceKind::CollectionGroupEntry
                } else {
                    entry.kind == DropSourceKind::FileGroupEntry
                };
                if !matching_entry {
                    continue;
                }
                // SAFETY: widget data lives in the app-owned model.
                let target_widget = preview.target_widget.expect("checked above");
                preview.landings.push(DropLanding {
                    kind: DropLandingKind::WidgetIndex,
                    source_index: entry.source_index,
                    widget: Some(target_widget),
                    widget_id: unsafe { (*target_widget).id.clone() },
                    insert_index: preview.insert_index + preview.landings.len(),
                    ..Default::default()
                });
            }
            return preview;
        }

        // SAFETY: widget data lives in the app-owned model.
        let mut target_widget = preview.target_widget.expect("checked above");
        if unsafe { (*target_widget).widget_type } == DesktopWidgetType::CollectionGroup {
            let active_id = self
                .collection_group_for_container(target)
                .map(|group| group.category_id_at_point(drop_point))
                .filter(|id| !id.is_empty())
                .or_else(|| {
                    self.collection_group_for_container(target)
                        .map(CollectionGroup::active_collection_id)
                });
            let Some(active_id) = active_id else {
                return preview;
            };
            let Some(active_index) = self.find_widget_index_by_id(&active_id) else {
                return preview;
            };
            if active_index >= self.widgets.len()
                || self.widgets[active_index].widget_type != DesktopWidgetType::Collection
            {
                return preview;
            }
            // The collection group is only a visual proxy for the active
            // collection; plain icon drops still land in that collection.
            target_widget =
                &self.widgets[active_index] as *const DesktopWidget as *mut DesktopWidget;
            preview.target_widget = Some(target_widget);
        }
        if unsafe { (*target_widget).widget_type } == DesktopWidgetType::FileGroup {
            let active_id = self
                .file_group_for_container(target)
                .map(FileGroup::active_source_id)
                .unwrap_or_else(|| unsafe { (*target_widget).active_category_id.clone() });
            let Some(active_index) = self.find_widget_index_by_id(&active_id) else {
                return preview;
            };
            let active_type = self
                .widgets
                .get(active_index)
                .map(|widget| widget.widget_type);
            if active_index >= self.widgets.len()
                || !matches!(
                    active_type,
                    Some(DesktopWidgetType::FileCategories | DesktopWidgetType::FolderMapping)
                )
            {
                return preview;
            }
            target_widget =
                &self.widgets[active_index] as *const DesktopWidget as *mut DesktopWidget;
            preview.target_widget = Some(target_widget);
        }
        if unsafe { (*target_widget).widget_type } == DesktopWidgetType::FileCategories {
            let source_has_shortcut = source_list.entries.iter().any(|entry| {
                is_shortcut_path(&entry.file_path) || is_shortcut_path(&entry.display_name)
            });
            if preview.action == DropAction::Link || source_has_shortcut {
                preview.target_kind = DropTargetKind::KeyedWidget;
                return preview;
            }
        }
        preview.target_kind =
            if unsafe { (*target_widget).widget_type } == DesktopWidgetType::FolderMapping {
                DropTargetKind::FolderMapping
            } else {
                DropTargetKind::KeyedWidget
            };
        // Dropping a folder into itself (or a subfolder) produces no landing
        // plan; execution also refuses it.
        if preview.target_kind == DropTargetKind::FolderMapping
            && self.is_self_contained_folder_drop(&source_list.file_paths(), unsafe {
                &(*target_widget).source_folder_path
            })
        {
            return preview;
        }
        let source_from_dock = source_list.entries.iter().any(|entry| entry.from_dock);
        if preview.target_kind == DropTargetKind::FolderMapping
            && source_from_dock
            && preview.action == DropAction::Move
        {
            // Dock entries are layout references. A logical move out of the
            // Dock must not physically remove the backing file.
            preview.action = DropAction::Copy;
            preview.consume_dock_source = true;
        }
        let mut resolved_target = target;
        if let Some(group) = self.file_group_for_container(target) {
            if let Some(active) = group.get_active_source_container() {
                // SAFETY: the hosted source lives in the group cache.
                resolved_target = unsafe { (*active).container_ptr() };
            }
        }
        let same_source_move =
            source_list.origin == Some(resolved_target) && preview.action == DropAction::Move;
        if same_source_move {
            if let Some(group) = self.file_group_for_container(target) {
                if let Some(group_data) = group.widget_data_ptr() {
                    // SAFETY: widget data lives in the app-owned model.
                    if unsafe { (*group_data).date_headers } {
                        return preview;
                    }
                }
            }
            if unsafe { (*target_widget).date_headers } {
                return preview;
            }
        }
        preview.file_backed = !same_source_move
            && self.is_drop_file_backed(source_list, preview.target_kind, preview.action);
        preview.insert_index = self.drop_insert_index_for_container(target, target_slot, region);
        if unsafe { (*target_widget).widget_type } == DesktopWidgetType::CollectionGroup {
            if let Some(group) = self.collection_group_for_container(target) {
                if !group.category_id_at_point(drop_point).is_empty() {
                    preview.insert_index = unsafe { (*target_widget).item_keys.len() };
                }
            }
        }
        for entry in &source_list.entries {
            let kind = if preview.target_kind == DropTargetKind::FolderMapping {
                DropLandingKind::Folder
            } else {
                DropLandingKind::WidgetIndex
            };
            preview.landings.push(DropLanding {
                kind,
                source_index: entry.source_index,
                widget: Some(target_widget),
                widget_id: unsafe { (*target_widget).id.clone() },
                insert_index: preview.insert_index + preview.landings.len(),
                cell: unsafe { (*target_widget).grid_cell.clone() },
                ..Default::default()
            });
        }
        preview
    }

    /// Legacy `BuildExternalDesktopPreviewList`.
    #[must_use]
    pub(crate) fn build_external_desktop_preview_list(
        &self,
        target_cell: GridCell,
        count: usize,
    ) -> DropPreviewList {
        let mut list = DragSourceList {
            has_external_files: true,
            ..Default::default()
        };
        for index in 0..count {
            let mut entry = DragSourceEntry::new();
            entry.kind = DropSourceKind::ExternalFile;
            entry.source_index = index;
            entry.original_span = GridSpan {
                columns: 1,
                rows: 1,
            };
            list.entries.push(entry);
        }

        DropPreviewList {
            target_kind: DropTargetKind::Desktop,
            action: DropAction::Copy,
            file_backed: true,
            anchor_cell: target_cell.clone(),
            landings: self.build_desktop_landings(&list, target_cell, false),
            ..Default::default()
        }
    }
}
