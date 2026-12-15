//! Port of the legacy `src/app/app_dock_drop.cpp`.
//!
//! Dock insertion, collection drops and restoration to the desktop.

use std::collections::HashSet;

use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING;

use crate::app::app_desktop_reload::mark_grid_area;
use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::{find_grid_page, slot_from_cell};
use crate::constants::DOCK_PAGE_ID;
use crate::core::container::ContainerPtr;
use crate::core::dock::{DockContainer, DockEntryItem};
use crate::core::drop_model::{DropAction, MK_CONTROL};
use crate::core::item::{DesktopIcon, ItemKind, ItemPtr};
use crate::core::slot::HitRegion;
use crate::types::{DockEntry, DockEntryType, DesktopWidgetType, GridCell, GridSpan};
use crate::utils::to_upper_invariant;
use crate::widgets::collection::Collection;
use crate::widgets::collection_group_rules::resolve_active_item;
use crate::widgets::file_group::FileGroupEntryItem;
use crate::widgets::widget_base::WidgetAppPtr;

fn dock_cell() -> GridCell {
    GridCell {
        page_id: DOCK_PAGE_ID.to_string(),
        column: 0,
        row: 0,
    }
}

impl DesktopApp {
    /// Legacy `CommitDockDrop`.
    pub(crate) fn commit_dock_drop(
        &mut self,
        source_items: &[ItemPtr],
        origin: ContainerPtr,
        target_dock: *mut DockContainer,
        mut insert_index: usize,
        mods: i32,
    ) {
        if target_dock.is_null() || source_items.is_empty() {
            return;
        }

        let from_dock = self
            .dock_container_ptrs
            .iter()
            .any(|container| !container.is_null() && std::ptr::eq(*container, origin));
        if from_dock {
            let mut indices: Vec<usize> = Vec::new();
            for &source in source_items {
                if source.is_null() {
                    continue;
                }
                // SAFETY: drag source items outlive the session.
                let item = unsafe { &*source };
                if item.kind() != ItemKind::DockEntry {
                    continue;
                }
                // SAFETY: kind checked above.
                let dock_item = unsafe { &*(source as *const DockEntryItem) };
                let index = dock_item.entry_index();
                if index < self.dock_entries.len()
                    && !self.is_recycle_bin_dock_entry(&self.dock_entries[index])
                {
                    indices.push(index);
                }
            }
            indices.sort_unstable();
            indices.dedup();
            if indices.is_empty() {
                return;
            }

            let moving: Vec<DockEntry> = indices
                .iter()
                .filter_map(|index| self.dock_entries.get(*index).cloned())
                .collect();
            let moving_folders = moving
                .iter()
                .all(|entry| self.is_folder_dock_entry(entry));
            let moving_main = moving
                .iter()
                .all(|entry| !self.is_folder_dock_entry(entry));
            if !moving_folders && !moving_main {
                // SAFETY: standard warning beep.
                let _ = unsafe { MessageBeep(MB_ICONWARNING) };
                return;
            }
            for index in indices.iter().rev() {
                if *index < insert_index {
                    insert_index -= 1;
                }
                self.dock_entries.remove(*index);
            }
            let main_end = self.dock_main_entry_count();
            let folder_end = main_end + self.dock_folder_entry_count();
            insert_index = if moving_folders {
                insert_index.clamp(main_end, folder_end)
            } else {
                insert_index.min(main_end)
            };
            self.dock_entries
                .splice(insert_index..insert_index, moving);
            self.normalize_dock_recycle_bin_position();
            self.invalidate_dock_containers();
            return;
        }

        let folder_entries_only = source_items.iter().all(|&source| {
            !source.is_null()
                // SAFETY: drag source items outlive the session.
                && unsafe { (*source).kind() } == ItemKind::FolderEntryIcon
        });
        if folder_entries_only {
            let source_list = self.build_drag_source_list_full(source_items, origin);
            let existing_keys = self.snapshot_desktop_keys();
            let mut preview = self.build_drop_preview_list_full(
                &source_list,
                self.desktop_grid_ptr,
                None,
                HitRegion::Empty,
                mods,
                self.drag_session.current_point(),
            );
            preview.action = DropAction::Link;
            if self.execute_drop_pipeline_full(&source_list, &preview, None) {
                let new_keys = self.new_desktop_keys_since(&existing_keys);
                self.add_external_items_to_dock(&new_keys, insert_index);
                self.save_layout_slots();
            }
            return;
        }

        let keep_source = (mods & MK_CONTROL) != 0;
        let mut additions: Vec<DockEntry> = Vec::new();
        for &source in source_items {
            if source.is_null() {
                continue;
            }
            // SAFETY: drag source items outlive the session.
            let item = unsafe { &*source };
            match item.kind() {
                ItemKind::DesktopIcon => {
                    // SAFETY: kind checked above.
                    let icon = unsafe { &*(source as *const DesktopIcon) };
                    let desktop_item = icon.desktop_item();
                    if desktop_item.is_null() {
                        continue;
                    }
                    // SAFETY: the desktop item lives in the app-owned model.
                    let layout_key = unsafe { (*desktop_item).layout_key.clone() };
                    if layout_key.is_empty() {
                        continue;
                    }
                    additions.push(DockEntry {
                        entry_type: DockEntryType::DesktopItem,
                        reference: to_upper_invariant(&layout_key),
                        keep_on_desktop: keep_source,
                        ..Default::default()
                    });
                }
                ItemKind::Widget => {
                    let Some(data) = item.widget_data() else {
                        continue;
                    };
                    // SAFETY: widget data lives in the app-owned model.
                    match unsafe { (*data).widget_type } {
                        DesktopWidgetType::Collection => additions.push(DockEntry {
                            entry_type: DockEntryType::Collection,
                            // SAFETY: widget data lives in the app-owned model.
                            reference: unsafe { (*data).id.clone() },
                            keep_on_desktop: false,
                            ..Default::default()
                        }),
                        DesktopWidgetType::FolderMapping => additions.push(DockEntry {
                            entry_type: DockEntryType::FolderMapping,
                            // SAFETY: widget data lives in the app-owned model.
                            reference: unsafe { (*data).id.clone() },
                            keep_on_desktop: false,
                            ..Default::default()
                        }),
                        _ => {}
                    }
                }
                ItemKind::FileGroupEntry => {
                    // SAFETY: kind checked above.
                    let group_entry = unsafe { &*(source as *const FileGroupEntryItem) };
                    let child_id = group_entry.child_widget_id();
                    if let Some(widget_index) = self.find_widget_index_by_id(&child_id) {
                        if self.widgets[widget_index].widget_type
                            == DesktopWidgetType::FolderMapping
                        {
                            additions.push(DockEntry {
                                entry_type: DockEntryType::FolderMapping,
                                reference: self.widgets[widget_index].id.clone(),
                                keep_on_desktop: false,
                                ..Default::default()
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        if additions.is_empty() {
            return;
        }

        let mut genuinely_new = 0usize;
        for addition in &additions {
            let exists = self.dock_entries.iter().any(|current| {
                current.entry_type == addition.entry_type
                    && to_upper_invariant(&current.reference)
                        == to_upper_invariant(&addition.reference)
            });
            if !exists {
                genuinely_new += 1;
            }
        }
        // SAFETY: the dock container is owned by the runtime tree.
        if !unsafe { &*target_dock }.has_capacity(genuinely_new) {
            // SAFETY: standard warning beep.
            let _ = unsafe { MessageBeep(MB_ICONWARNING) };
            return;
        }

        for addition in additions {
            let existing = self.dock_entries.iter().position(|current| {
                current.entry_type == addition.entry_type
                    && to_upper_invariant(&current.reference)
                        == to_upper_invariant(&addition.reference)
            });
            if let Some(existing_index) = existing {
                let becoming_exclusive = self.dock_entries[existing_index].keep_on_desktop
                    && !addition.keep_on_desktop;
                self.dock_entries[existing_index].keep_on_desktop = addition.keep_on_desktop;
                if matches!(
                    addition.entry_type,
                    DockEntryType::Collection | DockEntryType::FolderMapping
                ) {
                    self.dock_entries[existing_index].keep_on_desktop = false;
                    if let Some(widget_index) =
                        self.find_widget_index_by_id(&addition.reference)
                    {
                        if addition.entry_type == DockEntryType::FolderMapping {
                            self.remove_widget_from_file_groups(&addition.reference);
                        }
                        self.widgets[widget_index].grid_cell = dock_cell();
                    }
                    continue;
                }
                if becoming_exclusive {
                    self.remove_desktop_keys_from_widgets(std::slice::from_ref(
                        &addition.reference,
                    ));
                    if let Some(item_index) = self.find_item_index_by_key(&addition.reference) {
                        self.items[item_index].grid_cell = dock_cell();
                    }
                }
                continue;
            }

            let recycle_index = self
                .dock_entries
                .iter()
                .position(|entry| self.is_recycle_bin_dock_entry(entry));
            let sortable_end = recycle_index.unwrap_or(self.dock_entries.len());
            let is_recycle = self.is_recycle_bin_dock_entry(&addition);
            insert_index = if is_recycle {
                self.dock_entries.len()
            } else {
                insert_index.min(sortable_end)
            };
            self.dock_entries.insert(insert_index, addition.clone());
            if !is_recycle {
                insert_index += 1;
            }

            if addition.keep_on_desktop && addition.entry_type == DockEntryType::DesktopItem {
                continue;
            }
            if addition.entry_type == DockEntryType::DesktopItem {
                self.remove_desktop_keys_from_widgets(std::slice::from_ref(
                    &addition.reference,
                ));
                if let Some(item_index) = self.find_item_index_by_key(&addition.reference) {
                    self.items[item_index].grid_cell = dock_cell();
                }
            } else if let Some(widget_index) =
                self.find_widget_index_by_id(&addition.reference)
            {
                if addition.entry_type == DockEntryType::FolderMapping {
                    self.remove_widget_from_file_groups(&addition.reference);
                }
                self.widgets[widget_index].grid_cell = dock_cell();
            }
        }
        self.normalize_dock_recycle_bin_position();
        self.refresh_collected_keys_cache();
        self.invalidate_dock_containers();
        self.invalidate_drag_static_scene();
    }

    fn remove_widget_from_file_groups(&mut self, widget_id: &str) {
        for group in &mut self.widgets {
            if group.widget_type != DesktopWidgetType::FileGroup {
                continue;
            }
            group.child_widget_ids.retain(|id| id != widget_id);
            group.active_category_id =
                resolve_active_item(&group.child_widget_ids, &group.active_category_id);
        }
    }

    /// Legacy `AddExternalItemsToDock`.
    pub(crate) fn add_external_items_to_dock(
        &mut self,
        new_keys: &[String],
        mut insert_index: usize,
    ) {
        let has_dock = !self.dock_container_ptrs.is_empty();
        for container in &self.dock_container_ptrs {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock containers live in the app-owned runtime tree.
            let dock = unsafe { &**container }
                as *const dyn crate::core::container::Container
                as *const DockContainer;
            // SAFETY: `dock` points at the same live container.
            if !unsafe { &*dock }.has_capacity(new_keys.len()) {
                return;
            }
        }
        if !has_dock {
            return;
        }
        for key in new_keys {
            let upper = to_upper_invariant(key);
            if upper.is_empty() || crate::shell_item_visibility::is_always_hidden(&upper) {
                continue;
            }
            let exists = self.dock_entries.iter().any(|entry| {
                entry.entry_type == DockEntryType::DesktopItem
                    && to_upper_invariant(&entry.reference) == upper
            });
            if exists {
                continue;
            }
            let recycle_index = self
                .dock_entries
                .iter()
                .position(|entry| self.is_recycle_bin_dock_entry(entry));
            insert_index = insert_index.min(recycle_index.unwrap_or(self.dock_entries.len()));
            self.dock_entries.insert(
                insert_index,
                DockEntry {
                    entry_type: DockEntryType::DesktopItem,
                    reference: upper.clone(),
                    keep_on_desktop: false,
                    ..Default::default()
                },
            );
            insert_index += 1;
            if let Some(item_index) = self.find_item_index_by_key(&upper) {
                self.items[item_index].grid_cell = dock_cell();
            }
        }
        self.normalize_dock_recycle_bin_position();
        self.refresh_collected_keys_cache();
        self.rebuild_containers_and_items();
        self.layout_items();
    }

    /// Legacy `DropItemsIntoDockCollection`.
    pub(crate) fn drop_items_into_dock_collection(
        &mut self,
        source_items: &[ItemPtr],
        origin: ContainerPtr,
        target_item: *mut DockEntryItem,
        mods: i32,
    ) -> bool {
        if target_item.is_null() {
            return false;
        }
        // SAFETY: the target item is cached by the dock container.
        let target_item = unsafe { &*target_item };
        if target_item.entry_type() != DockEntryType::Collection {
            return false;
        }
        let reference = target_item.reference();
        let Some(widget_index) = self.find_widget_index_by_id(&reference) else {
            return false;
        };
        if self.widgets[widget_index].widget_type != DesktopWidgetType::Collection {
            return false;
        }

        let widget_ptr = std::ptr::from_mut(&mut self.widgets[widget_index]);
        let app_ptr = self.self_ptr.get();
        let widget_app: Option<WidgetAppPtr> = if app_ptr.is_null() {
            None
        } else {
            Some(app_ptr as *mut dyn crate::widgets::widget_base::WidgetApp)
        };
        let mut collection = Collection::new(Some(widget_ptr), widget_app);
        let collection_ptr: ContainerPtr = &mut collection as *mut Collection as ContainerPtr;
        let source_list = self.build_drag_source_list_full(source_items, origin);
        let preview = self.build_drop_preview_list_full(
            &source_list,
            collection_ptr,
            None,
            HitRegion::SortAfter,
            mods,
            self.drag_session.current_point(),
        );
        self.execute_drop_pipeline_full(&source_list, &preview, None)
    }

    /// Legacy `MoveDockItemsToDesktop`.
    pub(crate) fn move_dock_items_to_desktop(
        &mut self,
        source_items: &[ItemPtr],
        target_cell: GridCell,
    ) {
        let mut indices: Vec<usize> = Vec::new();
        for &source in source_items {
            if source.is_null() {
                continue;
            }
            // SAFETY: drag source items outlive the session.
            let item = unsafe { &*source };
            if item.kind() != ItemKind::DockEntry {
                continue;
            }
            // SAFETY: kind checked above.
            let dock_item = unsafe { &*(source as *const DockEntryItem) };
            indices.push(dock_item.entry_index());
        }
        indices.sort_unstable();
        indices.dedup();
        if indices.is_empty() {
            return;
        }

        let moving: Vec<(usize, DockEntry)> = indices
            .iter()
            .filter_map(|index| {
                self.dock_entries
                    .get(*index)
                    .map(|entry| (*index, entry.clone()))
            })
            .collect();

        let mut used_slots: HashSet<String> = HashSet::new();
        for widget in &self.widgets {
            if !self.is_grouped_widget(widget) && widget.grid_cell.page_id != DOCK_PAGE_ID {
                mark_grid_area(&mut used_slots, &widget.grid_cell, widget.grid_span);
            }
        }
        for item in &self.items {
            if !item.name.is_empty()
                && item.grid_cell.page_id != DOCK_PAGE_ID
                && !self.is_item_in_any_widget(item)
            {
                mark_grid_area(&mut used_slots, &item.grid_cell, item.grid_span);
            }
        }

        let mut start_slot = find_grid_page(&self.grid_pages, &target_cell.page_id)
            .map_or(0, |_| slot_from_cell(&self.grid_pages, &target_cell));
        let mut restored_indices: Vec<usize> = Vec::new();
        for (entry_index, entry) in &moving {
            if entry.keep_on_desktop {
                continue;
            }
            let span = if matches!(
                entry.entry_type,
                DockEntryType::Collection | DockEntryType::FolderMapping
            ) {
                self.find_widget_index_by_id(&entry.reference)
                    .map_or_else(GridSpan::default, |index| self.widgets[index].grid_span)
            } else {
                GridSpan::default()
            };
            let Some(free_cell) = self.find_dock_return_cell(
                &mut used_slots,
                &target_cell.page_id,
                start_slot,
                span,
            ) else {
                continue;
            };
            mark_grid_area(&mut used_slots, &free_cell, span);
            start_slot += 1;
            let mut restored = false;
            if entry.entry_type == DockEntryType::DesktopItem {
                if let Some(item_index) = self.find_item_index_by_key(&entry.reference) {
                    self.items[item_index].grid_cell = free_cell;
                    restored = true;
                }
            } else if let Some(widget_index) = self.find_widget_index_by_id(&entry.reference) {
                self.widgets[widget_index].grid_cell = free_cell;
                restored = true;
            }
            if restored {
                restored_indices.push(*entry_index);
            }
        }

        for index in restored_indices.iter().rev() {
            self.dock_entries.remove(*index);
        }
        self.normalize_dock_recycle_bin_position();
        self.refresh_collected_keys_cache();
        self.rebuild_containers_and_items();
        self.layout_items();
        self.invalidate_drag_static_scene();
    }
}
