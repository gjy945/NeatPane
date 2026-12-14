//! Port of the legacy `app_widget_grouping.cpp` module: widget creation,
//! collection/file-group membership and release operations.

use std::collections::HashSet;

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
    SIGDN_FILESYSPATH,
};

use crate::app::app_desktop_reload::{are_grid_slots_marked, mark_grid_area};
use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::slot_from_cell;
use crate::component_preview::{ApplyKind, ApplySettings};
use crate::constants::DOCK_PAGE_ID;
use crate::types::{DesktopWidget, DesktopWidgetType, GridCell, GridSpan};
use crate::utils::{is_rect_empty_rect, to_upper_invariant};
use crate::widgets::collection_group_rules::{
    accepts_file_group_child, claim_unique_allowed_items, take_all_for_release, FileGroupChildKind,
};

fn pt_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `AddWidgetToGrid`.
    pub(crate) fn add_widget_to_grid(&mut self, mut widget: DesktopWidget, mut span: GridSpan) {
        self.configure_widget_grid_limits(&mut widget);
        let screen_point = self.last_context_menu_screen_point;
        let mut cell = GridCell::default();
        let mut page_size: Option<(i32, i32)> = None;
        if let Some(page) = self.grid_page_from_screen_point(screen_point) {
            cell.page_id = page.id.clone();
            let mut client_point = screen_point;
            // SAFETY: plain screen-to-client mapping.
            let _ = unsafe { ScreenToClient(self.hwnd, &mut client_point) };
            cell.column = Self::get_grid_axis_index_from_point(page, client_point.x, true);
            cell.row = Self::get_grid_axis_index_from_point(page, client_point.y, false);
            page_size = Some((page.columns, page.rows));
        }
        if cell.page_id.is_empty() {
            if let Some(first_page) = self.get_first_page_grid_page() {
                cell = GridCell {
                    page_id: first_page.id.clone(),
                    column: 0,
                    row: 0,
                };
            }
            if cell.page_id.is_empty() {
                return;
            }
        }

        let mut used_slots: HashSet<String> = HashSet::new();
        for index in 0..self.widgets.len() {
            let widget = &self.widgets[index];
            let same_page_guide = widget.widget_type == DesktopWidgetType::Guide
                && widget.grid_cell.page_id == cell.page_id;
            if self.is_grouped_widget(widget) || same_page_guide {
                continue;
            }
            mark_grid_area(&mut used_slots, &widget.grid_cell, widget.grid_span);
        }
        for item in &self.items {
            if item.name.is_empty() || self.is_item_in_any_widget(item) {
                continue;
            }
            mark_grid_area(&mut used_slots, &item.grid_cell, item.grid_span);
        }

        if let Some((columns, rows)) = page_size {
            span = Self::clamp_widget_grid_span(&widget, span, columns, rows);
        }
        let mut need_search = are_grid_slots_marked(&used_slots, &cell, span)
            || !Self::is_grid_area_valid(&cell, span);
        if !need_search {
            if let Some((columns, rows)) = page_size {
                if cell.column + span.columns > columns || cell.row + span.rows > rows {
                    need_search = true;
                }
            }
        }
        if need_search {
            let start_slot = self
                .grid_pages
                .iter()
                .find(|page| page.id == cell.page_id)
                .map_or(0, |page| cell.column * page.rows.max(1) + cell.row);
            if let Some(free) =
                self.try_find_free_cell(span, &used_slots, &cell.page_id, start_slot)
            {
                cell = free;
            } else if let Some(free) =
                self.try_find_free_cell(span, &used_slots, &cell.page_id, 0)
            {
                cell = free;
            } else if let Some(free) = self.try_find_free_cell(span, &used_slots, "", 0) {
                cell = free;
            } else {
                return;
            }
        }

        widget.grid_cell = cell;
        widget.grid_span = span;
        self.widgets.push(widget);
        self.ensure_nav_tab_order();
        self.layout_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidation of the app-owned overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
    }

    /// Legacy `ApplyWidgetPreviewSettings`.
    pub(crate) fn apply_widget_preview_settings(
        &mut self,
        screen_point: POINT,
        settings: &ApplySettings,
    ) {
        if settings.kind == ApplyKind::None {
            return;
        }
        self.last_context_menu_screen_point = screen_point;
        let span = GridSpan {
            columns: settings.columns.clamp(1, 8),
            rows: settings.rows.clamp(1, 8),
        };
        let mut widget = DesktopWidget {
            id: self.make_new_widget_id(),
            list_mode: settings.list_mode,
            scroll_container_mode: settings.scroll_container_mode,
            date_headers: settings.date_headers,
            show_file_categories: settings.show_file_categories,
            show_search_box: settings.show_search_box,
            ..Default::default()
        };

        match settings.kind {
            ApplyKind::Collection => {
                widget.widget_type = DesktopWidgetType::Collection;
                widget.title = crate::l10n::tr("widget.collection");
                widget.show_title = true;
                widget.bottom_bar_hover = true;
            }
            ApplyKind::CollectionGroup => {
                widget.widget_type = DesktopWidgetType::CollectionGroup;
                widget.title = crate::l10n::tr("widget.collection_group");
                widget.show_title = true;
            }
            ApplyKind::FileGroup => {
                widget.widget_type = DesktopWidgetType::FileGroup;
                widget.title = crate::l10n::tr("widget.file_group");
                widget.show_title = true;
            }
            ApplyKind::FileCategories => {
                widget.widget_type = DesktopWidgetType::FileCategories;
                widget.title = crate::l10n::tr("widget.desktop_files");
                widget.show_title = true;
            }
            ApplyKind::FolderMapping => {
                let Some(folder_path) = self.pick_folder_for_mapping() else {
                    return;
                };
                let mut title = folder_path.clone();
                if title.ends_with('\\') {
                    title.pop();
                }
                if let Some(separator) = title.rfind(['\\', '/']) {
                    title = title[separator + 1..].to_owned();
                }
                widget.widget_type = DesktopWidgetType::FolderMapping;
                widget.title = title;
                widget.show_title = true;
                widget.source_folder_path = folder_path;
            }
            ApplyKind::LuaScript => {
                if settings.package_id.is_empty() {
                    return;
                }
                widget.widget_type = DesktopWidgetType::LuaScript;
                widget.package_id = settings.package_id.clone();
                widget.title = crate::widget_engine::get_widget_display_name(&settings.package_id);
                if widget.title.is_empty() {
                    widget.title = settings.package_id.clone();
                }
                widget.bottom_bar_hover = true;
                // Engine load + `showTitle`/`bottomBarHover` flag reads land
                // with the Lua widget engine port.
            }
            ApplyKind::None => return,
        }

        let enumerate_folder = widget.widget_type == DesktopWidgetType::FolderMapping;
        let old_widget_count = self.widgets.len();
        self.add_widget_to_grid(widget, span);
        if enumerate_folder && self.widgets.len() > old_widget_count {
            let last = self.widgets.len() - 1;
            self.enumerate_folder_mapping_entries(last, false);
            self.rebuild_containers_and_items();
        }
        self.show_widget_added_hint();
    }

    /// Folder picker used when creating a folder-mapping widget.
    fn pick_folder_for_mapping(&self) -> Option<String> {
        // SAFETY: standard COM activation of the file open dialog.
        let dialog: IFileOpenDialog =
            unsafe { windows::Win32::System::Com::CoCreateInstance(&FileOpenDialog, None, windows::Win32::System::Com::CLSCTX_INPROC_SERVER) }
                .ok()?;
        // SAFETY: all COM calls use valid dialog/string pointers.
        unsafe {
            let _ = dialog.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
            let title = crate::app::desktop_app::wide_z(&crate::l10n::tr("app.interact.select_folder"));
            let _ = dialog.SetTitle(windows::core::PCWSTR(title.as_ptr()));
            if dialog.Show(Some(self.hwnd)).is_err() {
                return None;
            }
            let item: IShellItem = dialog.GetResult().ok()?;
            let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let text = path.to_string().ok()?;
            windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const core::ffi::c_void));
            Some(text)
        }
    }

    /// Legacy `AddCollectionWidgetAt`.
    pub(crate) fn add_collection_widget_at(&mut self, screen_point: POINT) {
        let settings = ApplySettings {
            kind: ApplyKind::Collection,
            ..Default::default()
        };
        self.apply_widget_preview_settings(screen_point, &settings);
    }

    /// Legacy `AddCollectionGroupWidgetAt`.
    pub(crate) fn add_collection_group_widget_at(&mut self, screen_point: POINT) {
        let settings = ApplySettings {
            kind: ApplyKind::CollectionGroup,
            columns: 3,
            rows: 3,
            ..Default::default()
        };
        self.apply_widget_preview_settings(screen_point, &settings);
    }

    /// Legacy `AddFileGroupWidgetAt`.
    pub(crate) fn add_file_group_widget_at(&mut self, screen_point: POINT) {
        let settings = ApplySettings {
            kind: ApplyKind::FileGroup,
            columns: 3,
            rows: 3,
            show_file_categories: true,
            ..Default::default()
        };
        self.apply_widget_preview_settings(screen_point, &settings);
    }

    /// Legacy `AddFileCategoryWidgetAt`.
    pub(crate) fn add_file_category_widget_at(&mut self, screen_point: POINT) {
        let settings = ApplySettings {
            kind: ApplyKind::FileCategories,
            columns: 3,
            rows: 3,
            show_file_categories: true,
            show_search_box: true,
            ..Default::default()
        };
        self.apply_widget_preview_settings(screen_point, &settings);
    }

    /// Legacy `AddFolderMappingWidgetAt`.
    pub(crate) fn add_folder_mapping_widget_at(&mut self, screen_point: POINT) {
        let settings = ApplySettings {
            kind: ApplyKind::FolderMapping,
            columns: 3,
            rows: 3,
            ..Default::default()
        };
        self.apply_widget_preview_settings(screen_point, &settings);
    }

    /// Legacy `AddLuaWidgetAt`.
    pub(crate) fn add_lua_widget_at(&mut self, screen_point: POINT, package_id: &str) {
        if package_id.is_empty() {
            return;
        }
        let mut default_columns = 1;
        let mut default_rows = 1;
        if let Some(package) = crate::widget_engine::list_widget_packages()
            .into_iter()
            .find(|package| package.manifest.id == package_id)
        {
            default_columns = package.manifest.default_columns;
            default_rows = package.manifest.default_rows;
        }
        let settings = ApplySettings {
            kind: ApplyKind::LuaScript,
            package_id: package_id.to_owned(),
            columns: default_columns,
            rows: default_rows,
            ..Default::default()
        };
        self.apply_widget_preview_settings(screen_point, &settings);
    }

    /// Legacy `HitTestCollectionGroupIndex`.
    #[must_use]
    pub(crate) fn hit_test_collection_group_index(
        &self,
        point: POINT,
        exclude_widget_index: usize,
    ) -> usize {
        for index in (0..self.widgets.len()).rev() {
            if index == exclude_widget_index
                || self.widgets[index].widget_type != DesktopWidgetType::CollectionGroup
            {
                continue;
            }
            let bounds = self.widgets[index].bounds;
            if !is_rect_empty_rect(&bounds) && pt_in_rect(&bounds, point) {
                return index;
            }
        }
        usize::MAX
    }

    /// Legacy `HitTestFileGroupIndex`.
    #[must_use]
    pub(crate) fn hit_test_file_group_index(
        &self,
        point: POINT,
        exclude_widget_index: usize,
    ) -> usize {
        for index in (0..self.widgets.len()).rev() {
            if index == exclude_widget_index
                || self.widgets[index].widget_type != DesktopWidgetType::FileGroup
            {
                continue;
            }
            let bounds = self.widgets[index].bounds;
            if !is_rect_empty_rect(&bounds) && pt_in_rect(&bounds, point) {
                return index;
            }
        }
        usize::MAX
    }

    /// Legacy `AddWidgetToFileGroup`.
    pub(crate) fn add_widget_to_file_group(
        &mut self,
        child_index: usize,
        group_index: usize,
        mut insert_index: usize,
    ) -> bool {
        if child_index >= self.widgets.len()
            || group_index >= self.widgets.len()
            || child_index == group_index
            || self.widgets[group_index].widget_type != DesktopWidgetType::FileGroup
        {
            return false;
        }
        let child_kind = match self.widgets[child_index].widget_type {
            DesktopWidgetType::FileCategories => FileGroupChildKind::DesktopFileCategories,
            DesktopWidgetType::FolderMapping => FileGroupChildKind::FolderMapping,
            _ => FileGroupChildKind::Collection,
        };
        if !accepts_file_group_child(child_kind) {
            return false;
        }

        let child_id = self.widgets[child_index].id.clone();
        for widget in &mut self.widgets {
            if widget.widget_type != DesktopWidgetType::FileGroup {
                continue;
            }
            widget.child_widget_ids.retain(|id| id != &child_id);
            if widget.active_category_id == child_id {
                widget.active_category_id = widget
                    .child_widget_ids
                    .first()
                    .cloned()
                    .unwrap_or_default();
            }
        }

        let group = &mut self.widgets[group_index];
        if insert_index == usize::MAX {
            insert_index = group.child_widget_ids.len();
        }
        insert_index = insert_index.min(group.child_widget_ids.len());
        group.child_widget_ids.insert(insert_index, child_id.clone());
        if group.active_category_id.is_empty() {
            group.active_category_id = child_id;
        }
        self.widgets[child_index].selected = false;
        self.widgets[group_index].scroll_offset = 0;
        self.ensure_nav_tab_order();
        self.layout_items();
        self.rebuild_containers_and_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidation of the app-owned overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
        true
    }

    /// Legacy `MoveFolderMappingsToFileGroup`.
    pub(crate) fn move_folder_mappings_to_file_group(
        &mut self,
        source_items: &[*mut dyn crate::core::item::Item],
        group_index: usize,
        mut insert_index: usize,
    ) -> bool {
        use crate::core::item::ItemKind;
        if source_items.is_empty()
            || group_index >= self.widgets.len()
            || self.widgets[group_index].widget_type != DesktopWidgetType::FileGroup
        {
            return false;
        }

        let mut moving_ids: Vec<String> = Vec::new();
        for &source in source_items {
            if source.is_null() {
                return false;
            }
            // SAFETY: the item pointers stay valid for the drag operation.
            let kind = unsafe { (*source).kind() };
            let id = match kind {
                ItemKind::DockEntry => {
                    // SAFETY: the kind check guarantees the adapter.
                    let dock_item = unsafe {
                        &*(source as *const dyn crate::core::item::Item
                            as *const crate::core::dock::DockEntryItem)
                    };
                    if dock_item.entry_type() != crate::types::DockEntryType::FolderMapping {
                        return false;
                    }
                    dock_item.reference()
                }
                ItemKind::FileGroupEntry => {
                    // SAFETY: the kind check guarantees the adapter.
                    let group_entry = unsafe {
                        &*(source as *const dyn crate::core::item::Item
                            as *const crate::widgets::file_group::FileGroupEntryItem)
                    };
                    group_entry.child_widget_id()
                }
                ItemKind::Widget => {
                    // SAFETY: the kind check guarantees the widget adapter.
                    let widget = unsafe {
                        &*(source as *const dyn crate::core::item::Item
                            as *const crate::widgets::widget_base::Widget)
                    };
                    let Some(data) = widget.data_ref() else {
                        return false;
                    };
                    if data.widget_type != DesktopWidgetType::FolderMapping {
                        return false;
                    }
                    data.id.clone()
                }
                _ => return false,
            };
            let Some(child_index) = self.find_widget_index_by_id(&id) else {
                return false;
            };
            if self.widgets[child_index].widget_type != DesktopWidgetType::FolderMapping {
                return false;
            }
            if !moving_ids.contains(&id) {
                moving_ids.push(id);
            }
        }
        if moving_ids.is_empty() {
            return false;
        }

        let previous_active = self.widgets[group_index].active_category_id.clone();
        insert_index = insert_index.min(self.widgets[group_index].child_widget_ids.len());
        let mut removed_before = 0;
        for id in &moving_ids {
            if let Some(position) = self.widgets[group_index]
                .child_widget_ids
                .iter()
                .position(|candidate| candidate == id)
            {
                if position < insert_index {
                    removed_before += 1;
                }
            }
        }

        for group in &mut self.widgets {
            if group.widget_type != DesktopWidgetType::FileGroup {
                continue;
            }
            group.child_widget_ids.retain(|id| !moving_ids.contains(id));
            group.active_category_id = crate::widgets::collection_group_rules::resolve_active_item(
                &group.child_widget_ids,
                &group.active_category_id,
            );
        }

        let insert_at = insert_index
            .saturating_sub(removed_before)
            .min(self.widgets[group_index].child_widget_ids.len());
        for (offset, id) in moving_ids.iter().enumerate() {
            self.widgets[group_index]
                .child_widget_ids
                .insert(insert_at + offset, id.clone());
        }
        self.widgets[group_index].active_category_id =
            crate::widgets::collection_group_rules::resolve_active_item(
                &self.widgets[group_index].child_widget_ids,
                &previous_active,
            );

        let moving_set: HashSet<String> = moving_ids.iter().cloned().collect();
        self.dock_entries.retain(|entry| {
            !(entry.entry_type == crate::types::DockEntryType::FolderMapping
                && moving_set.contains(&entry.reference))
        });
        for id in &moving_ids {
            if let Some(child_index) = self.find_widget_index_by_id(id) {
                self.widgets[child_index].selected = false;
            }
        }

        self.normalize_dock_recycle_bin_position();
        self.refresh_collected_keys_cache();
        self.ensure_nav_tab_order();
        self.layout_items();
        self.rebuild_containers_and_items();
        self.save_layout_slots();
        self.invalidate_drag_static_scene();
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidation of the app-owned overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
        true
    }

    /// Legacy `AddCollectionToGroup`.
    pub(crate) fn add_collection_to_group(
        &mut self,
        collection_index: usize,
        group_index: usize,
        mut insert_index: usize,
    ) -> bool {
        if collection_index >= self.widgets.len()
            || group_index >= self.widgets.len()
            || collection_index == group_index
            || self.widgets[collection_index].widget_type != DesktopWidgetType::Collection
            || self.widgets[group_index].widget_type != DesktopWidgetType::CollectionGroup
        {
            return false;
        }
        let collection_id = self.widgets[collection_index].id.clone();
        for widget in &mut self.widgets {
            if widget.widget_type != DesktopWidgetType::CollectionGroup {
                continue;
            }
            widget.child_widget_ids.retain(|id| id != &collection_id);
            if widget.active_category_id == collection_id {
                widget.active_category_id = widget
                    .child_widget_ids
                    .first()
                    .cloned()
                    .unwrap_or_default();
            }
        }

        let group = &mut self.widgets[group_index];
        if insert_index == usize::MAX {
            insert_index = group.child_widget_ids.len();
        }
        insert_index = insert_index.min(group.child_widget_ids.len());
        group.child_widget_ids.insert(insert_index, collection_id.clone());
        if group.active_category_id.is_empty() {
            group.active_category_id = collection_id.clone();
        }

        self.dock_entries.retain(|entry| {
            !(entry.entry_type == crate::types::DockEntryType::Collection
                && entry.reference == collection_id)
        });
        if self.popup_widget_index == collection_index {
            self.close_collection_popup(true);
        }
        self.widgets[collection_index].selected = false;
        self.ensure_nav_tab_order();
        self.layout_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidation of the app-owned overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
        true
    }

    /// Legacy `ReleaseWidgetFromFileGroup`.
    pub(crate) fn release_widget_from_file_group(
        &mut self,
        child_id: &str,
        preferred_cell: GridCell,
    ) -> bool {
        let Some(child_index) = self.find_widget_index_by_id(child_id) else {
            return false;
        };
        let Some(group_index) = self.find_file_group_index_for_child(child_id) else {
            return false;
        };
        let child_type = self.widgets[child_index].widget_type;
        if child_type != DesktopWidgetType::FileCategories
            && child_type != DesktopWidgetType::FolderMapping
        {
            return false;
        }

        let membership_index = self.widgets[group_index]
            .child_widget_ids
            .iter()
            .position(|id| id == child_id)
            .unwrap_or(self.widgets[group_index].child_widget_ids.len());
        let previous_active = self.widgets[group_index].active_category_id.clone();
        self.widgets[group_index]
            .child_widget_ids
            .retain(|id| id != child_id);
        if self.widgets[group_index].active_category_id == child_id {
            let replacement_index = membership_index.min(
                self.widgets[group_index]
                    .child_widget_ids
                    .len()
                    .saturating_sub(1),
            );
            self.widgets[group_index].active_category_id = self.widgets[group_index]
                .child_widget_ids
                .get(replacement_index)
                .cloned()
                .unwrap_or_default();
        }

        self.widgets[child_index].selected = false;
        let mut used_slots: HashSet<String> = HashSet::new();
        let landing = self.find_file_group_release_landing_impl(
            child_index,
            preferred_cell.clone(),
            &mut used_slots,
        );
        let Some((landing, span)) = landing else {
            let insert_at = membership_index.min(self.widgets[group_index].child_widget_ids.len());
            self.widgets[group_index]
                .child_widget_ids
                .insert(insert_at, child_id.to_owned());
            self.widgets[group_index].active_category_id = previous_active;
            return false;
        };

        self.widgets[child_index].grid_cell = landing;
        self.widgets[child_index].grid_span = span;
        self.ensure_nav_tab_order();
        self.layout_items();
        self.rebuild_containers_and_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidation of the app-owned overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
        true
    }

    /// Legacy `FindFileGroupReleaseLanding`.
    #[must_use]
    pub(crate) fn find_file_group_release_landing_impl(
        &self,
        child_index: usize,
        mut preferred_cell: GridCell,
        used_slots: &mut HashSet<String>,
    ) -> Option<(GridCell, GridSpan)> {
        let child = self.widgets.get(child_index)?;
        let mut page = self
            .grid_pages
            .iter()
            .find(|page| page.id == preferred_cell.page_id);
        if page.is_none() {
            if let Some(group_index) = self.find_file_group_index_for_child(&child.id) {
                preferred_cell = self.widgets[group_index].grid_cell.clone();
                page = self
                    .grid_pages
                    .iter()
                    .find(|page| page.id == preferred_cell.page_id);
            }
        }
        let page = page?;
        let mut span = Self::clamp_widget_grid_span(child, child.grid_span, page.columns, page.rows);
        preferred_cell.column = preferred_cell.column.clamp(0, (page.columns - span.columns).max(0));
        preferred_cell.row = preferred_cell.row.clamp(0, (page.rows - span.rows).max(0));

        if used_slots.is_empty() {
            for (index, widget) in self.widgets.iter().enumerate() {
                if index == child_index || self.is_grouped_widget(widget) {
                    continue;
                }
                mark_grid_area(used_slots, &widget.grid_cell, widget.grid_span);
            }
            for item in &self.items {
                if item.name.is_empty() || self.is_item_in_any_widget(item) {
                    continue;
                }
                mark_grid_area(used_slots, &item.grid_cell, item.grid_span);
            }
        }

        if !Self::is_grid_area_valid(&preferred_cell, span)
            || are_grid_slots_marked(used_slots, &preferred_cell, span)
        {
            return None;
        }
        mark_grid_area(used_slots, &preferred_cell, span);
        span = GridSpan {
            columns: span.columns.max(1),
            rows: span.rows.max(1),
        };
        Some((preferred_cell, span))
    }

    /// Legacy `ReleaseCollectionFromGroup`.
    pub(crate) fn release_collection_from_group(
        &mut self,
        collection_id: &str,
        mut preferred_cell: GridCell,
    ) -> bool {
        let Some(collection_index) = self.find_widget_index_by_id(collection_id) else {
            return false;
        };
        let Some(group_index) = self.find_collection_group_index_for_child(collection_id) else {
            return false;
        };
        if self.widgets[collection_index].widget_type != DesktopWidgetType::Collection {
            return false;
        }

        let membership_index = self.widgets[group_index]
            .child_widget_ids
            .iter()
            .position(|id| id == collection_id)
            .unwrap_or(self.widgets[group_index].child_widget_ids.len());
        let previous_active = self.widgets[group_index].active_category_id.clone();
        self.widgets[group_index]
            .child_widget_ids
            .retain(|id| id != collection_id);
        if self.widgets[group_index].active_category_id == collection_id {
            let replacement_index = membership_index.min(
                self.widgets[group_index]
                    .child_widget_ids
                    .len()
                    .saturating_sub(1),
            );
            self.widgets[group_index].active_category_id = self.widgets[group_index]
                .child_widget_ids
                .get(replacement_index)
                .cloned()
                .unwrap_or_default();
        }
        self.widgets[collection_index].selected = false;

        let mut page = self
            .grid_pages
            .iter()
            .find(|page| page.id == preferred_cell.page_id);
        if page.is_none() {
            preferred_cell = self.widgets[group_index].grid_cell.clone();
            page = self
                .grid_pages
                .iter()
                .find(|page| page.id == preferred_cell.page_id);
        }
        let Some(page) = page else {
            let insert_at = membership_index.min(self.widgets[group_index].child_widget_ids.len());
            self.widgets[group_index]
                .child_widget_ids
                .insert(insert_at, collection_id.to_owned());
            self.widgets[group_index].active_category_id = previous_active;
            return false;
        };
        let columns = page.columns;
        let rows = page.rows;

        let span = Self::clamp_widget_grid_span(
            &self.widgets[collection_index],
            self.widgets[collection_index].grid_span,
            columns,
            rows,
        );
        preferred_cell.column = preferred_cell.column.clamp(0, (columns - span.columns).max(0));
        preferred_cell.row = preferred_cell.row.clamp(0, (rows - span.rows).max(0));

        let mut used_slots: HashSet<String> = HashSet::new();
        for (index, widget) in self.widgets.iter().enumerate() {
            if index == collection_index || self.is_grouped_widget(widget) {
                continue;
            }
            mark_grid_area(&mut used_slots, &widget.grid_cell, widget.grid_span);
        }
        for item in &self.items {
            if item.name.is_empty() || self.is_item_in_any_widget(item) {
                continue;
            }
            mark_grid_area(&mut used_slots, &item.grid_cell, item.grid_span);
        }

        let mut landing = preferred_cell.clone();
        if !Self::is_grid_area_valid(&landing, span)
            || are_grid_slots_marked(&used_slots, &landing, span)
        {
            let start_slot = slot_from_cell(&self.grid_pages, &preferred_cell);
            let found = self
                .try_find_free_cell(span, &used_slots, &preferred_cell.page_id, start_slot)
                .or_else(|| self.try_find_free_cell(span, &used_slots, "", 0));
            let Some(free) = found else {
                let insert_at =
                    membership_index.min(self.widgets[group_index].child_widget_ids.len());
                self.widgets[group_index]
                    .child_widget_ids
                    .insert(insert_at, collection_id.to_owned());
                self.widgets[group_index].active_category_id = previous_active;
                return false;
            };
            landing = free;
        }

        self.widgets[collection_index].grid_cell = landing;
        self.widgets[collection_index].grid_span = span;
        self.ensure_nav_tab_order();
        self.layout_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidation of the app-owned overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
        true
    }

    /// Legacy `ReleaseCollectionGroupChildren`.
    pub(crate) fn release_collection_group_children(&mut self, group_index: usize) {
        if group_index >= self.widgets.len()
            || self.widgets[group_index].widget_type != DesktopWidgetType::CollectionGroup
        {
            return;
        }
        let mut active = self.widgets[group_index].active_category_id.clone();
        let child_ids = take_all_for_release(
            &mut self.widgets[group_index].child_widget_ids,
            &mut active,
        );
        self.widgets[group_index].active_category_id = active;

        let child_set: HashSet<String> = child_ids.iter().cloned().collect();
        let mut used_slots: HashSet<String> = HashSet::new();
        for (index, widget) in self.widgets.iter().enumerate() {
            if index == group_index
                || child_set.contains(&widget.id)
                || self.is_grouped_widget(widget)
            {
                continue;
            }
            mark_grid_area(&mut used_slots, &widget.grid_cell, widget.grid_span);
        }
        for item in &self.items {
            if item.name.is_empty() || self.is_item_in_any_widget(item) {
                continue;
            }
            mark_grid_area(&mut used_slots, &item.grid_cell, item.grid_span);
        }

        let preferred_page = self.widgets[group_index].grid_cell.page_id.clone();
        let mut start_slot = slot_from_cell(&self.grid_pages, &self.widgets[group_index].grid_cell);
        for child_id in &child_ids {
            let Some(child_index) = self.find_widget_index_by_id(child_id) else {
                continue;
            };
            if self.widgets[child_index].widget_type != DesktopWidgetType::Collection {
                continue;
            }
            let span = self.widgets[child_index].grid_span;
            let mut landing = self
                .try_find_free_cell(span, &used_slots, &preferred_page, start_slot)
                .or_else(|| self.try_find_free_cell(span, &used_slots, "", 0));
            if landing.is_none() {
                landing =
                    self.find_dock_return_cell(&mut used_slots, &preferred_page, start_slot, span);
            }
            let Some(landing) = landing else {
                continue;
            };
            let widget = &mut self.widgets[child_index];
            widget.grid_cell = landing.clone();
            widget.selected = false;
            let span = widget.grid_span;
            mark_grid_area(&mut used_slots, &landing, span);
            start_slot = if self
                .grid_pages
                .iter()
                .any(|page| page.id == landing.page_id)
            {
                slot_from_cell(&self.grid_pages, &landing) + 1
            } else {
                0
            };
        }
    }

    /// Legacy `ReleaseFileGroupChildren`.
    pub(crate) fn release_file_group_children(&mut self, group_index: usize) {
        if group_index >= self.widgets.len()
            || self.widgets[group_index].widget_type != DesktopWidgetType::FileGroup
        {
            return;
        }
        let mut active = self.widgets[group_index].active_category_id.clone();
        let child_ids = take_all_for_release(
            &mut self.widgets[group_index].child_widget_ids,
            &mut active,
        );
        self.widgets[group_index].active_category_id = active;

        let child_set: HashSet<String> = child_ids.iter().cloned().collect();
        let mut used_slots: HashSet<String> = HashSet::new();
        for (index, widget) in self.widgets.iter().enumerate() {
            if index == group_index
                || child_set.contains(&widget.id)
                || self.is_grouped_widget(widget)
            {
                continue;
            }
            mark_grid_area(&mut used_slots, &widget.grid_cell, widget.grid_span);
        }
        for item in &self.items {
            if item.name.is_empty() || self.is_item_in_any_widget(item) {
                continue;
            }
            mark_grid_area(&mut used_slots, &item.grid_cell, item.grid_span);
        }

        let preferred_page = self.widgets[group_index].grid_cell.page_id.clone();
        let mut start_slot = slot_from_cell(&self.grid_pages, &self.widgets[group_index].grid_cell);
        for child_id in &child_ids {
            let Some(child_index) = self.find_widget_index_by_id(child_id) else {
                continue;
            };
            let child_type = self.widgets[child_index].widget_type;
            if child_type != DesktopWidgetType::FileCategories
                && child_type != DesktopWidgetType::FolderMapping
            {
                continue;
            }
            let span = self.widgets[child_index].grid_span;
            let mut landing = self
                .try_find_free_cell(span, &used_slots, &preferred_page, start_slot)
                .or_else(|| self.try_find_free_cell(span, &used_slots, "", 0));
            if landing.is_none() {
                landing =
                    self.find_dock_return_cell(&mut used_slots, &preferred_page, start_slot, span);
            }
            let Some(landing) = landing else {
                continue;
            };
            let widget = &mut self.widgets[child_index];
            widget.grid_cell = landing.clone();
            widget.selected = false;
            let span = widget.grid_span;
            mark_grid_area(&mut used_slots, &landing, span);
            start_slot = if self
                .grid_pages
                .iter()
                .any(|page| page.id == landing.page_id)
            {
                slot_from_cell(&self.grid_pages, &landing) + 1
            } else {
                0
            };
        }
    }

    /// Legacy `ReleaseDesktopItemsFromWidget`.
    pub(crate) fn release_desktop_items_from_widget(&mut self, widget_index: usize) {
        let Some(source) = self.widgets.get(widget_index) else {
            return;
        };
        if source.widget_type != DesktopWidgetType::Collection
            && source.widget_type != DesktopWidgetType::FileCategories
        {
            return;
        }

        let mut claimed_keys: Vec<String> = Vec::new();
        for (index, widget) in self.widgets.iter().enumerate() {
            if index == widget_index {
                continue;
            }
            for key in &widget.item_keys {
                if !key.is_empty() {
                    claimed_keys.push(to_upper_invariant(key));
                }
            }
        }
        for entry in &self.dock_entries {
            if entry.entry_type == crate::types::DockEntryType::DesktopItem
                && !entry.keep_on_desktop
                && !entry.reference.is_empty()
            {
                claimed_keys.push(to_upper_invariant(&entry.reference));
            }
        }

        let source_keys: Vec<String> = self.widgets[widget_index]
            .item_keys
            .iter()
            .map(|key| to_upper_invariant(key))
            .collect();
        let released_keys = claim_unique_allowed_items(&source_keys, &mut claimed_keys, |key| {
            !key.is_empty()
        });
        if released_keys.is_empty() {
            return;
        }

        let released_set: HashSet<String> = released_keys.iter().cloned().collect();
        let mut used_slots: HashSet<String> = HashSet::new();
        for (index, widget) in self.widgets.iter().enumerate() {
            if index == widget_index || self.is_grouped_widget(widget) {
                continue;
            }
            mark_grid_area(&mut used_slots, &widget.grid_cell, widget.grid_span);
        }
        for item in &self.items {
            if item.name.is_empty()
                || released_set.contains(&to_upper_invariant(&item.layout_key))
                || self.is_item_in_any_widget(item)
                || item.grid_cell.page_id == DOCK_PAGE_ID
            {
                continue;
            }
            mark_grid_area(&mut used_slots, &item.grid_cell, item.grid_span);
        }

        let source = &self.widgets[widget_index];
        let mut preferred_cell = source.grid_cell.clone();
        if source.widget_type == DesktopWidgetType::Collection {
            if let Some(group_index) = self.find_collection_group_index_for_child(&source.id) {
                preferred_cell = self.widgets[group_index].grid_cell.clone();
            }
        } else if let Some(group_index) = self.find_file_group_index_for_child(&source.id) {
            preferred_cell = self.widgets[group_index].grid_cell.clone();
        }

        let is_known_page = |page_id: &str| -> bool {
            !page_id.is_empty()
                && page_id != DOCK_PAGE_ID
                && (self.grid_pages.iter().any(|page| page.id == page_id)
                    || (self.saved_page_columns.contains_key(page_id)
                        && self.saved_page_rows.contains_key(page_id)))
        };
        if !is_known_page(&preferred_cell.page_id) {
            let Some(first_page) = self.get_first_page_grid_page() else {
                return;
            };
            preferred_cell = GridCell {
                page_id: first_page.id.clone(),
                column: 0,
                row: 0,
            };
        }

        let mut preferred_page = preferred_cell.page_id.clone();
        let mut start_slot =
            slot_for_cell_in(&preferred_cell, &self.grid_pages, &self.saved_page_rows);
        for key in &released_keys {
            let Some(item_index) = self.find_item_index_by_key(key) else {
                continue;
            };
            let span = {
                let item = &self.items[item_index];
                GridSpan {
                    columns: item.grid_span.columns.max(1),
                    rows: item.grid_span.rows.max(1),
                }
            };

            let Some(landing) =
                self.find_dock_return_cell(&mut used_slots, &preferred_page, start_slot, span)
            else {
                continue;
            };

            let slot_value =
                slot_for_cell_in(&landing, &self.grid_pages, &self.saved_page_rows);
            {
                let item = &mut self.items[item_index];
                item.grid_span = span;
                item.grid_cell = landing.clone();
                item.slot = slot_value;
                item.selected = false;
            }
            mark_grid_area(&mut used_slots, &landing, span);
            preferred_page = landing.page_id.clone();
            start_slot = slot_value + 1;
        }
    }
}

/// Slot index of one cell using live pages or saved page dimensions.
fn slot_for_cell_in(
    cell: &GridCell,
    pages: &[crate::types::GridPage],
    saved_page_rows: &std::collections::HashMap<String, i32>,
) -> i32 {
    let rows = pages
        .iter()
        .find(|page| page.id == cell.page_id)
        .map_or_else(
            || saved_page_rows.get(&cell.page_id).copied().unwrap_or(1),
            |page| page.rows,
        )
        .max(1);
    cell.column.max(0) * rows + cell.row.max(0)
}
