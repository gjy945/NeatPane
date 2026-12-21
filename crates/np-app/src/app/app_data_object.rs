//! Port of the legacy `src/app/app_data_object.cpp` bookkeeping half.

use std::collections::HashSet;

use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{IDropTarget, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{ILFindLastID, ILFree, SHBindToParent, SHParseDisplayName};

/// `MK_LBUTTON` from `winuser.h`.
const MK_LBUTTON: u32 = 0x0001;

use crate::app::desktop_app::{wide_z, DesktopApp};
use crate::core::drop_model::{DragSourceList, DropLanding, DropLandingKind, DropPayload};

impl DesktopApp {
    /// Legacy `RefreshCollectedKeysCache`.
    pub(crate) fn refresh_collected_keys_cache(&mut self) {
        self.collected_keys_cache.clear();
        for widget in &self.widgets {
            for key in &widget.item_keys {
                if !key.is_empty() {
                    self.collected_keys_cache
                        .insert(crate::utils::to_upper_invariant(key));
                }
            }
        }
        for entry in &self.dock_entries {
            if entry.entry_type == crate::types::DockEntryType::DesktopItem
                && !entry.keep_on_desktop
                && !entry.reference.is_empty()
            {
                self.collected_keys_cache
                    .insert(crate::utils::to_upper_invariant(&entry.reference));
            }
        }
    }

    /// Legacy `SnapshotDesktopKeys`.
    #[must_use]
    pub(crate) fn snapshot_desktop_keys(&self) -> HashSet<String> {
        self.items
            .iter()
            .filter(|item| !item.layout_key.is_empty())
            .map(|item| crate::utils::to_upper_invariant(&item.layout_key))
            .collect()
    }

    /// Legacy `GetDragTargetPoint`.
    #[must_use]
    pub(crate) fn get_drag_target_point(&self, current: POINT) -> POINT {
        if self.drag_session.has_context() {
            return self.drag_session.resolve_target_point(
                POINT {
                    x: self.drag_group_origin_x,
                    y: self.drag_group_origin_y,
                },
                current,
            );
        }
        let mouse_down = self.drag_session.mouse_down_point();
        POINT {
            x: self.drag_group_origin_x + (current.x - mouse_down.x),
            y: self.drag_group_origin_y + (current.y - mouse_down.y),
        }
    }

    /// Legacy `CreateSelectedDataObject`: an `IDataObject` for the selected
    /// desktop items through the shell desktop folder.
    #[must_use]
    pub(crate) fn create_selected_data_object(&self) -> Option<IDataObject> {
        let desktop_folder = self.desktop_folder.as_ref()?;
        let mut pidls: Vec<*const ITEMIDLIST> = Vec::new();
        for item in &self.items {
            if item.selected {
                pidls.push(item.child_pidl.get().cast_const());
            }
        }
        if pidls.is_empty() {
            return None;
        }
        // SAFETY: the child PIDLs belong to the desktop folder.
        unsafe { desktop_folder.GetUIObjectOf::<IDataObject>(self.hwnd, &pidls, None) }.ok()
    }

    /// Legacy `CreateFileDropDataObject`: an `IDataObject` for file paths.
    #[must_use]
    pub(crate) fn create_file_drop_data_object(&self, paths: &[String]) -> Option<IDataObject> {
        if paths.is_empty() {
            return None;
        }
        let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
        for path in paths {
            let path_wide = wide_z(path);
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            // SAFETY: the path is NUL-terminated and the PIDL is freed below.
            if unsafe {
                SHParseDisplayName(
                    windows::core::PCWSTR(path_wide.as_ptr()),
                    None,
                    &mut pidl,
                    0,
                    None,
                )
            }
            .is_ok()
                && !pidl.is_null()
            {
                pidls.push(pidl);
            }
        }
        if pidls.is_empty() {
            return None;
        }
        let free_pidls = |pidls: &[*mut ITEMIDLIST]| {
            for pidl in pidls {
                // SAFETY: the shell allocated every parsed PIDL.
                unsafe { ILFree(Some((*pidl).cast_const())) };
            }
        };

        let mut unused_child: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: the parent folder keeps the child PIDLs alive.
        let parent: Result<windows::Win32::UI::Shell::IShellFolder, _> =
            unsafe { SHBindToParent(pidls[0], Some(&mut unused_child)) };
        let Ok(parent_folder) = parent else {
            free_pidls(&pidls);
            return None;
        };

        let children: Vec<*const ITEMIDLIST> = pidls
            .iter()
            .map(|pidl| {
                // SAFETY: the absolute PIDL is valid for the call.
                unsafe { ILFindLastID((*pidl).cast_const()).cast_const() }
            })
            .collect();
        // SAFETY: the children belong to the bound parent folder.
        let data_object =
            unsafe { parent_folder.GetUIObjectOf::<IDataObject>(HWND::default(), &children, None) };
        free_pidls(&pidls);
        data_object.ok()
    }

    /// Legacy `CreateDataObjectForItems`.
    #[must_use]
    pub(crate) fn create_data_object_for_items(
        &self,
        source_items: &[crate::core::item::ItemPtr],
    ) -> Option<IDataObject> {
        let payload = DropPayload::from(source_items);
        if payload.has_desktop_icons {
            if let Some(desktop_object) = self.create_selected_data_object() {
                return Some(desktop_object);
            }
        }
        self.create_file_drop_data_object(&payload.file_paths)
    }

    /// Legacy `DropSelectedItemsOnTarget`.
    pub(crate) fn drop_selected_items_on_target(&mut self, target_index: i32) {
        if target_index < 0 || target_index as usize >= self.items.len() {
            return;
        }
        let target_child = self.items[target_index as usize]
            .child_pidl
            .get()
            .cast_const();
        let Some(data_object) = self.create_selected_data_object() else {
            return;
        };
        let Some(desktop_folder) = self.desktop_folder.clone() else {
            return;
        };
        let pidls = [target_child];
        // SAFETY: the target child PIDL belongs to the desktop folder.
        let drop_target: Result<IDropTarget, _> =
            unsafe { desktop_folder.GetUIObjectOf::<IDropTarget>(self.hwnd, &pidls, None) };
        let Ok(drop_target) = drop_target else {
            return;
        };

        let mut screen_point = self.drag_session.current_point();
        // SAFETY: plain client-to-screen mapping.
        let _ = unsafe { ClientToScreen(self.hwnd, &mut screen_point) };
        let screen_point_l = POINTL {
            x: screen_point.x,
            y: screen_point.y,
        };

        let mut effect = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        // SAFETY: COM calls on the live drop target.
        let mut result = unsafe {
            drop_target.DragEnter(
                &data_object,
                MODIFIERKEYS_FLAGS(MK_LBUTTON),
                screen_point_l,
                &mut effect,
            )
        };
        if result.is_ok() {
            result = unsafe {
                drop_target.DragOver(MODIFIERKEYS_FLAGS(MK_LBUTTON), screen_point_l, &mut effect)
            };
        }
        if result.is_ok() {
            let _ = unsafe {
                drop_target.Drop(
                    &data_object,
                    MODIFIERKEYS_FLAGS(MK_LBUTTON),
                    screen_point_l,
                    &mut effect,
                )
            };
        } else {
            // SAFETY: matching the successful `DragEnter`.
            let _ = unsafe { drop_target.DragLeave() };
        }
    }

    /// Legacy `RemoveDesktopKeysFromWidgets`.
    pub(crate) fn remove_desktop_keys_from_widgets(&mut self, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        let normalized: Vec<String> = keys
            .iter()
            .map(|key| crate::utils::to_upper_invariant(key))
            .collect();
        for widget in &mut self.widgets {
            if widget.widget_type == crate::types::DesktopWidgetType::FolderMapping {
                continue;
            }
            widget.item_keys.retain(|existing| {
                let normalized_existing = crate::utils::to_upper_invariant(existing);
                !normalized.contains(&normalized_existing)
            });
        }
        self.refresh_collected_keys_cache();
    }

    /// Legacy `NewDesktopKeysSince`.
    #[must_use]
    pub(crate) fn new_desktop_keys_since(&self, existing_keys: &HashSet<String>) -> Vec<String> {
        let mut keys = Vec::new();
        for item in &self.items {
            let key = crate::utils::to_upper_invariant(&item.layout_key);
            if !key.is_empty() && !existing_keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }

    /// Legacy `BuildDesktopLandings`.
    #[must_use]
    pub(crate) fn build_desktop_landings(
        &self,
        source_list: &DragSourceList,
        target_cell: crate::types::GridCell,
        internal_move: bool,
    ) -> Vec<DropLanding> {
        let mut landings = Vec::new();
        if source_list.entries.is_empty() {
            return landings;
        }

        let mut target_cell = target_cell;
        if target_cell.page_id.is_empty() {
            if let Some(first_page) = self.get_first_page_grid_page() {
                target_cell.page_id = first_page.id.clone();
            }
        }
        let Some(page) =
            crate::app::grid_geometry::find_grid_page(&self.grid_pages, &target_cell.page_id)
        else {
            return landings;
        };
        let page_id = page.id.clone();
        let page_columns = page.columns;
        let page_rows = page.rows;

        let desktop_to_desktop_move = internal_move
            && source_list.has_desktop_icons
            && !self.containers.is_empty()
            && source_list.origin == Some(self.desktop_grid_ptr);
        if desktop_to_desktop_move {
            let moves = self.build_selected_move(target_cell.clone());
            if moves.is_empty() {
                return landings;
            }
            for entry in &source_list.entries {
                let Some((_, cell)) = moves
                    .iter()
                    .find(|(index, _)| *index == entry.desktop_index)
                else {
                    continue;
                };
                landings.push(DropLanding {
                    kind: DropLandingKind::DesktopCell,
                    source_index: entry.source_index,
                    cell: cell.clone(),
                    span: entry.original_span,
                    ..Default::default()
                });
            }
            return landings;
        }

        let start_col = target_cell.column.clamp(0, (page_columns - 1).max(0));

        let mut source_keys: HashSet<String> = HashSet::new();
        for entry in &source_list.entries {
            if !entry.desktop_key.is_empty() {
                source_keys.insert(crate::utils::to_upper_invariant(&entry.desktop_key));
            }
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
            if item.name.is_empty() || item.grid_cell.page_id.is_empty() {
                continue;
            }
            if self.is_item_in_any_widget(item) {
                continue;
            }
            if internal_move
                && source_keys.contains(&crate::utils::to_upper_invariant(&item.layout_key))
            {
                continue;
            }
            crate::app::app_desktop_reload::mark_grid_area(
                &mut used_slots,
                &item.grid_cell,
                item.grid_span,
            );
        }

        let mut cursor = target_cell.clone();
        let advance_cell = |cell: &crate::types::GridCell, span: crate::types::GridSpan| {
            let (columns, rows) = if cell.page_id == page_id {
                (page_columns, page_rows)
            } else {
                (
                    self.saved_page_columns
                        .get(&cell.page_id)
                        .copied()
                        .unwrap_or(page_columns),
                    self.saved_page_rows
                        .get(&cell.page_id)
                        .copied()
                        .unwrap_or(page_rows),
                )
            };
            let mut next = cell.clone();
            next.column += span.columns.max(1);
            if next.column + span.columns > columns {
                next.column = start_col;
                next.row += span.rows.max(1);
                if next.row + span.rows > rows {
                    next.row = 0;
                }
            }
            next
        };

        for entry in &source_list.entries {
            let span = crate::types::GridSpan {
                columns: entry.original_span.columns.max(1),
                rows: entry.original_span.rows.max(1),
            };
            let (current_columns, current_rows) = if cursor.page_id == page_id {
                (page_columns, page_rows)
            } else {
                (
                    self.saved_page_columns
                        .get(&cursor.page_id)
                        .copied()
                        .unwrap_or(page_columns),
                    self.saved_page_rows
                        .get(&cursor.page_id)
                        .copied()
                        .unwrap_or(page_rows),
                )
            };

            let mut cell = if Self::is_grid_area_valid(&cursor, span)
                && cursor.column + span.columns <= current_columns
                && cursor.row + span.rows <= current_rows
                && !crate::app::app_desktop_reload::are_grid_slots_marked(
                    &used_slots,
                    &cursor,
                    span,
                ) {
                Some(cursor.clone())
            } else {
                try_place_rightward_in(
                    &used_slots,
                    span,
                    &cursor,
                    &page_id,
                    page_columns,
                    page_rows,
                    start_col,
                    &self.saved_page_columns,
                    &self.saved_page_rows,
                )
            };

            if cell.is_none() {
                let mut row = 0;
                while row + span.rows <= current_rows && cell.is_none() {
                    let mut column = 0;
                    while column + span.columns <= current_columns && cell.is_none() {
                        let candidate = crate::types::GridCell {
                            page_id: cursor.page_id.clone(),
                            column,
                            row,
                        };
                        if !crate::app::app_desktop_reload::are_grid_slots_marked(
                            &used_slots,
                            &candidate,
                            span,
                        ) {
                            cell = Some(candidate);
                        }
                        column += 1;
                    }
                    row += 1;
                }
            }

            if cell.is_none() {
                cell = self.try_find_free_cell(span, &used_slots, &cursor.page_id, 0);
            }

            if cell.is_none() {
                let new_page_id = self.generate_page_id();
                if !self.saved_page_columns.contains_key(&new_page_id) {
                    cell = Some(crate::types::GridCell {
                        page_id: new_page_id,
                        column: 0,
                        row: 0,
                    });
                }
            }

            let Some(cell) = cell else {
                continue;
            };
            landings.push(DropLanding {
                kind: DropLandingKind::DesktopCell,
                source_index: entry.source_index,
                cell: cell.clone(),
                span,
                ..Default::default()
            });
            crate::app::app_desktop_reload::mark_grid_area(&mut used_slots, &cell, span);
            cursor = advance_cell(&cell, span);
        }
        landings
    }
}

/// Rightward/lower/upper row search of [`DesktopApp::build_desktop_landings`].
#[allow(clippy::too_many_arguments)]
fn try_place_rightward_in(
    used_slots: &HashSet<String>,
    span: crate::types::GridSpan,
    from_cell: &crate::types::GridCell,
    page_id: &str,
    page_columns: i32,
    page_rows: i32,
    start_col: i32,
    saved_page_columns: &std::collections::HashMap<String, i32>,
    saved_page_rows: &std::collections::HashMap<String, i32>,
) -> Option<crate::types::GridCell> {
    use crate::app::app_desktop_reload::are_grid_slots_marked;
    let (page_columns, page_rows) = if from_cell.page_id == page_id {
        (page_columns, page_rows)
    } else {
        (
            saved_page_columns
                .get(&from_cell.page_id)
                .copied()
                .unwrap_or(page_columns),
            saved_page_rows
                .get(&from_cell.page_id)
                .copied()
                .unwrap_or(page_rows),
        )
    };
    let mut column = from_cell.column;
    while column + span.columns <= page_columns {
        let candidate = crate::types::GridCell {
            page_id: from_cell.page_id.clone(),
            column,
            row: from_cell.row,
        };
        if !are_grid_slots_marked(used_slots, &candidate, span) {
            return Some(candidate);
        }
        column += 1;
    }
    let last_column = (page_columns - span.columns + 1).max(0);
    let mut row = from_cell.row + 1;
    while row + span.rows <= page_rows {
        for column in start_col.max(0)..last_column.max(start_col.max(0)) {
            let candidate = crate::types::GridCell {
                page_id: from_cell.page_id.clone(),
                column,
                row,
            };
            if !are_grid_slots_marked(used_slots, &candidate, span) {
                return Some(candidate);
            }
        }
        for column in 0..start_col.clamp(0, last_column) {
            let candidate = crate::types::GridCell {
                page_id: from_cell.page_id.clone(),
                column,
                row,
            };
            if !are_grid_slots_marked(used_slots, &candidate, span) {
                return Some(candidate);
            }
        }
        row += 1;
    }
    let mut row = 0;
    while row < from_cell.row && row + span.rows <= page_rows {
        for column in start_col.max(0)..last_column.max(start_col.max(0)) {
            let candidate = crate::types::GridCell {
                page_id: from_cell.page_id.clone(),
                column,
                row,
            };
            if !are_grid_slots_marked(used_slots, &candidate, span) {
                return Some(candidate);
            }
        }
        for column in 0..start_col.clamp(0, last_column) {
            let candidate = crate::types::GridCell {
                page_id: from_cell.page_id.clone(),
                column,
                row,
            };
            if !are_grid_slots_marked(used_slots, &candidate, span) {
                return Some(candidate);
            }
        }
        row += 1;
    }
    None
}
