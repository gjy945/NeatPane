//! Port of the legacy `src/app/app_drop_execution.cpp`.
//!
//! Internal and file-backed drop-plan execution: grid moves, widget member
//! reorder, collection/file group label reorder, the pending-landing cache and
//! the Shell-backed copy/move/link materialization used by file drops.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Shell::{
    IShellLinkW, SHGetSpecialFolderPathW, CSIDL_DESKTOPDIRECTORY, FOF_NOCONFIRMATION,
    FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_RENAMEONCOLLISION, FO_COPY, FO_MOVE,
};

use crate::app::app_shell_file_operation::ShellFileCompletion;
use crate::app::desktop_app::{wide_z, DesktopApp};
use crate::core::container::ContainerPtr;
use crate::core::desktop::DesktopHost;
use crate::core::drop_model::{
    DragSourceList, DropAction, DropLandingKind, DropPreviewList, DropSourceKind, DropTargetKind,
    PendingLandingEntry,
};
use crate::folder_self_drop_rules;
use crate::shell_file_operation_worker::ShellFileOperationStep;
use crate::types::{DesktopWidgetType, DockEntryType};
use crate::utils::{paths_equal_insensitive, to_upper_invariant, trim_trailing_path_separators};
use crate::widgets::widget_base::WidgetInstance;

/// Ordinal of a dock entry kind, mirroring `static_cast<int>` of the C++ enum.
fn dock_entry_type_ordinal(entry_type: DockEntryType) -> i32 {
    match entry_type {
        DockEntryType::DesktopItem => 0,
        DockEntryType::Collection => 1,
        DockEntryType::FolderMapping => 2,
    }
}

/// Sorted, de-duplicated member indices of the dragged entries.
fn source_member_indices(source_list: &DragSourceList) -> Vec<usize> {
    let mut indices: Vec<usize> = source_list
        .entries
        .iter()
        .filter(|entry| entry.member_index != usize::MAX)
        .map(|entry| entry.member_index)
        .collect();
    indices.sort_unstable();
    indices.dedup();
    indices
}

/// `CLSID_ShellLink`.
const CLSID_SHELL_LINK: windows::core::GUID =
    windows::core::GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

/// Whether a path exists on disk.
fn path_exists(path: &str) -> bool {
    let wide = wide_z(path);
    // SAFETY: NUL-terminated path buffer.
    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) != INVALID_FILE_ATTRIBUTES }
}

/// Whether a path is an existing directory.
fn path_is_directory(path: &str) -> bool {
    let wide = wide_z(path);
    // SAFETY: NUL-terminated path buffer.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
}

/// File name portion of a path, matching `PathFindFileNameW`.
fn file_name_from_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Combines a folder and a name like `PathCombineW`.
fn combine_path(folder: &str, name: &str) -> String {
    Path::new(folder).join(name).to_string_lossy().into_owned()
}

/// Desktop directory through `SHGetSpecialFolderPathW`.
fn desktop_directory() -> Option<String> {
    let mut buffer = [0u16; 260];
    // SAFETY: fixed desktop folder query into the buffer.
    let ok = unsafe {
        SHGetSpecialFolderPathW(
            None,
            &mut buffer,
            i32::try_from(CSIDL_DESKTOPDIRECTORY).unwrap_or(16),
            false,
        )
    }
    .as_bool();
    if !ok {
        return None;
    }
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}

impl DesktopApp {
    /// Legacy `IsSelfContainedFolderDrop`: a folder cannot be dropped into
    /// itself or a sub-directory, resolving `.lnk` targets first.
    #[must_use]
    pub(crate) fn is_self_contained_folder_drop(
        &self,
        source_paths: &[String],
        target_folder: &str,
    ) -> bool {
        if source_paths.is_empty() || target_folder.is_empty() {
            return false;
        }
        let mut candidates: Vec<String> = Vec::with_capacity(source_paths.len() * 2);
        for path in source_paths {
            if path.is_empty() {
                continue;
            }
            candidates.push(path.clone());
            let extension = Path::new(path)
                .extension()
                .map(|extension| extension.to_string_lossy().to_ascii_lowercase());
            if extension.as_deref() == Some("lnk") {
                let resolved = crate::item_location::resolve_folder_target(path);
                if !resolved.path.is_empty() {
                    candidates.push(resolved.path);
                }
            }
        }
        folder_self_drop_rules::is_self_contained_folder_drop(&candidates, target_folder)
    }

    /// Legacy `StorePendingLandingCache`.
    pub(crate) fn store_pending_landing_cache(
        &mut self,
        source_list: &DragSourceList,
        preview: &DropPreviewList,
        existing_keys: &HashSet<String>,
        created_paths_by_source: Option<&HashMap<usize, String>>,
    ) {
        self.pending_landing_cache.clear();
        self.pending_landing_cache.existing_desktop_keys = existing_keys.clone();
        // SAFETY: reads the system tick counter.
        self.pending_landing_cache.tick = unsafe { GetTickCount() };

        for landing in &preview.landings {
            if landing.kind != DropLandingKind::DesktopCell
                && landing.kind != DropLandingKind::WidgetIndex
            {
                continue;
            }
            let Some(source) = source_list
                .entries
                .iter()
                .find(|entry| entry.source_index == landing.source_index)
            else {
                continue;
            };

            let mut entry = PendingLandingEntry {
                source_index: source.source_index,
                action: preview.action,
                kind: landing.kind,
                source_path: source.file_path.clone(),
                source_name: if source.file_path.is_empty() {
                    source.display_name.clone()
                } else {
                    file_name_from_path(&source.file_path)
                },
                cell: landing.cell.clone(),
                insert_index: landing.insert_index,
                widget: landing.widget,
                widget_id: landing.widget_id.clone(),
                ..Default::default()
            };
            if let Some(created_paths) = created_paths_by_source {
                if let Some(created) = created_paths.get(&source.source_index) {
                    entry.created_path = created.clone();
                }
            }
            self.pending_landing_cache.entries.push(entry);
        }
        self.pending_landing_cache.active = !self.pending_landing_cache.entries.is_empty();
    }

    /// Legacy `MaterializeFilesToDesktop`.
    pub(crate) fn materialize_files_to_desktop(
        &mut self,
        source_list: &DragSourceList,
        action: DropAction,
        duplicate_desktop_copy_names: bool,
        mut created_paths_by_source: Option<&mut HashMap<usize, String>>,
        completion: Option<ShellFileCompletion>,
    ) -> bool {
        let paths = source_list.file_paths();
        if paths.is_empty() {
            return false;
        }
        if let Some(created) = created_paths_by_source.as_deref_mut() {
            created.clear();
        }
        let Some(desktop_path) = desktop_directory() else {
            return false;
        };
        let desktop_path = trim_trailing_path_separators(desktop_path);

        let same_parent_as_desktop = |path: &str| -> bool {
            Path::new(path).parent().is_some_and(|parent| {
                paths_equal_insensitive(parent.to_string_lossy().as_ref(), &desktop_path)
            })
        };

        let mut reserved_destinations: HashSet<String> = HashSet::new();
        let make_unique_copy_path = |path: &str, reserved: &mut HashSet<String>| -> String {
            let file_name = file_name_from_path(path);
            let is_directory = path_is_directory(path);
            let mut stem = file_name.clone();
            let mut extension = String::new();
            if !is_directory {
                let name_path = Path::new(&file_name);
                stem = name_path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Some(ext) = name_path.extension() {
                    extension = format!(".{}", ext.to_string_lossy());
                }
            }
            for index in 1..1000 {
                let name = if index <= 1 {
                    format!(
                        "{stem}{}{extension}",
                        crate::l10n::tr("app.grid.copy_suffix")
                    )
                } else {
                    format!(
                        "{stem}{}{extension}",
                        crate::l10n::tr_format("app.grid.copy_suffix_num", &[&index.to_string()],)
                    )
                };
                let candidate = combine_path(&desktop_path, &name);
                let normalized = crate::utils::to_upper_invariant(&candidate);
                if !path_exists(&candidate) && !reserved.contains(&normalized) {
                    reserved.insert(normalized);
                    return candidate;
                }
            }
            let name = format!(
                "{stem}{}{extension}",
                crate::l10n::tr("app.grid.copy_suffix_1000")
            );
            combine_path(&desktop_path, &name)
        };

        let make_unique_shortcut_path = |path: &str| -> String {
            let file_name = file_name_from_path(path);
            let mut stem = Path::new(&file_name)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if stem.is_empty() {
                stem = crate::l10n::tr("widget.shortcut");
            }
            for index in 1..1000 {
                let name = if index <= 1 {
                    format!("{stem}.lnk")
                } else {
                    format!("{stem} ({index}).lnk")
                };
                let candidate = combine_path(&desktop_path, &name);
                if !path_exists(&candidate) {
                    return candidate;
                }
            }
            combine_path(&desktop_path, &format!("{stem} (1000).lnk"))
        };

        let mut operated = false;
        if action == DropAction::Link {
            for source in &source_list.entries {
                let path = &source.file_path;
                if path.is_empty() {
                    continue;
                }
                let destination = make_unique_shortcut_path(path);
                // SAFETY: standard COM activation of the in-proc ShellLink coclass.
                let shell_link: windows::core::Result<IShellLinkW> =
                    unsafe { CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER) };
                let Ok(shell_link) = shell_link else {
                    continue;
                };
                let path_wide = wide_z(path);
                let working_wide = wide_z(&desktop_path);
                let destination_wide = wide_z(&destination);
                // SAFETY: COM calls on the live shell link.
                let saved = unsafe {
                    shell_link.SetPath(PCWSTR(path_wide.as_ptr())).is_ok()
                        && shell_link
                            .SetWorkingDirectory(PCWSTR(working_wide.as_ptr()))
                            .is_ok()
                        && windows::core::Interface::cast::<IPersistFile>(&shell_link).is_ok_and(
                            |persist| {
                                persist
                                    .Save(PCWSTR(destination_wide.as_ptr()), true)
                                    .is_ok()
                            },
                        )
                };
                if saved {
                    if let Some(created) = created_paths_by_source.as_deref_mut() {
                        created.insert(source.source_index, destination);
                    }
                    operated = true;
                }
            }
        } else if action == DropAction::Copy {
            let mut steps: Vec<ShellFileOperationStep> = Vec::new();
            let mut normal_copies: Vec<String> = Vec::new();
            for path in &paths {
                if duplicate_desktop_copy_names && same_parent_as_desktop(path) {
                    steps.push(ShellFileOperationStep {
                        function: FO_COPY,
                        sources: vec![path.clone()],
                        destination: make_unique_copy_path(path, &mut reserved_destinations),
                        flags: (FOF_NOCONFIRMATION
                            | FOF_NOCONFIRMMKDIR
                            | FOF_NOERRORUI
                            | FOF_RENAMEONCOLLISION)
                            .0 as u16,
                    });
                } else {
                    normal_copies.push(path.clone());
                }
            }
            if !normal_copies.is_empty() {
                steps.push(ShellFileOperationStep {
                    function: FO_COPY,
                    sources: normal_copies,
                    destination: desktop_path.clone(),
                    flags: (FOF_NOCONFIRMATION
                        | FOF_NOCONFIRMMKDIR
                        | FOF_NOERRORUI
                        | FOF_RENAMEONCOLLISION)
                        .0 as u16,
                });
            }
            operated = self.queue_shell_file_operation(steps, completion);
        } else {
            let steps = vec![ShellFileOperationStep {
                function: FO_MOVE,
                sources: paths,
                destination: desktop_path.clone(),
                flags: (FOF_NOCONFIRMATION
                    | FOF_NOCONFIRMMKDIR
                    | FOF_NOERRORUI
                    | FOF_RENAMEONCOLLISION)
                    .0 as u16,
            }];
            operated = self.queue_shell_file_operation(steps, completion);
        }
        operated
    }

    /// Legacy `MaterializeFilesToFolder`.
    pub(crate) fn materialize_files_to_folder(
        &mut self,
        source_list: &DragSourceList,
        folder_path: &str,
        action: DropAction,
        completion: Option<ShellFileCompletion>,
    ) -> bool {
        let paths = source_list.file_paths();
        if paths.is_empty() || folder_path.is_empty() {
            return false;
        }
        if self.is_self_contained_folder_drop(&paths, folder_path) {
            return false;
        }

        let mut folder = folder_path.to_owned();
        if !folder.ends_with('\\') {
            folder.push('\\');
        }

        if action == DropAction::Link {
            let mut created_any = false;
            for path in &paths {
                let mut stem = file_name_from_path(path);
                if stem.len() > 4 && stem[stem.len() - 4..].eq_ignore_ascii_case(".lnk") {
                    stem.truncate(stem.len() - 4);
                }
                let mut link_path = String::new();
                for index in 1..1000 {
                    link_path = if index == 1 {
                        format!("{folder}{stem}.lnk")
                    } else {
                        format!("{folder}{stem} ({index}).lnk")
                    };
                    if !path_exists(&link_path) {
                        break;
                    }
                }

                // SAFETY: standard COM activation of the in-proc ShellLink coclass.
                let shell_link: windows::core::Result<IShellLinkW> =
                    unsafe { CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER) };
                let Ok(shell_link) = shell_link else {
                    continue;
                };
                let path_wide = wide_z(path);
                let folder_wide = wide_z(&folder);
                let link_wide = wide_z(&link_path);
                // SAFETY: COM calls on the live shell link.
                if unsafe {
                    shell_link.SetPath(PCWSTR(path_wide.as_ptr())).is_ok()
                        && shell_link
                            .SetWorkingDirectory(PCWSTR(folder_wide.as_ptr()))
                            .is_ok()
                        && windows::core::Interface::cast::<IPersistFile>(&shell_link).is_ok_and(
                            |persist| persist.Save(PCWSTR(link_wide.as_ptr()), true).is_ok(),
                        )
                } {
                    created_any = true;
                }
            }
            return created_any;
        }

        let steps = vec![ShellFileOperationStep {
            function: if action == DropAction::Move {
                FO_MOVE
            } else {
                FO_COPY
            },
            sources: paths,
            destination: folder,
            flags: (FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_RENAMEONCOLLISION).0 as u16,
        }];
        self.queue_shell_file_operation(steps, completion)
    }
}

impl DesktopApp {
    /// Repaints the desktop overlay when an internal drop changed the model.
    pub(crate) fn invalidate_after_drop(&self, erase: bool) {
        if !self.hwnd.0.is_null() {
            // SAFETY: flag-only invalidation of the app-owned overlay window.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, erase);
            }
        }
    }

    /// Resolves the runtime widget instance backing a container pointer.
    fn widget_instance_index_for_container(&self, container: ContainerPtr) -> Option<usize> {
        let data = self.widget_data_for_container(container)?;
        let widget_index = self.widget_index_for_data_ptr(data)?;
        self.widget_instance_index_for_data(widget_index)
    }

    /// Desktop widget pointer behind a runtime instance.
    fn widget_instance_data_ptr(
        &self,
        instance_index: usize,
    ) -> Option<*mut crate::types::DesktopWidget> {
        crate::core::item::Item::widget_data(&*self.widget_instances[instance_index])
    }

    /// Legacy `WidgetContainer::ReorderMembers` dispatch.
    fn reorder_widget_members(
        &mut self,
        instance_index: usize,
        indices: &[usize],
        insert_before: usize,
    ) {
        match &mut *self.widget_instances[instance_index] {
            WidgetInstance::Collection(widget) => widget.reorder_members(indices, insert_before),
            WidgetInstance::CollectionGroup(widget) => {
                widget.reorder_members(indices, insert_before)
            }
            WidgetInstance::FileGroup(widget) => widget.reorder_members(indices, insert_before),
            WidgetInstance::FileCategories(widget) => {
                widget.reorder_members(indices, insert_before)
            }
            WidgetInstance::FolderMapping(widget) => widget.reorder_members(indices, insert_before),
            WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => {}
        }
    }

    /// Legacy `WidgetContainer::GetSelectedMemberIndices` dispatch.
    fn selected_widget_member_indices(&self, instance_index: usize) -> Vec<usize> {
        match &*self.widget_instances[instance_index] {
            WidgetInstance::Collection(widget) => widget.selected_member_indices(),
            WidgetInstance::CollectionGroup(widget) => widget.selected_member_indices(),
            WidgetInstance::FileGroup(widget) => widget.selected_member_indices(),
            WidgetInstance::FileCategories(widget) => widget.selected_member_indices(),
            WidgetInstance::FolderMapping(widget) => widget.selected_member_indices(),
            WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => Vec::new(),
        }
    }

    /// Legacy `WidgetContainer::InvalidateSlots` dispatch.
    fn invalidate_widget_instance_slots(&mut self, instance_index: usize) {
        if let Some(container) = self.widget_instances[instance_index].container_ptr() {
            // SAFETY: the container lives in the runtime tree.
            unsafe { (*container).invalidate_slots() };
        }
    }

    /// Selects the captured drag source list for a group drop, rebuilding it
    /// when the session does not belong to `origin`.
    fn select_group_drag_source_list(
        &self,
        source_items: &[crate::core::item::ItemPtr],
        origin: ContainerPtr,
    ) -> DragSourceList {
        let session = self.drag_session.source_list();
        if !session.is_empty() && self.drag_session.source() == Some(origin) {
            session.clone()
        } else {
            self.build_drag_source_list_full(source_items, origin)
        }
    }

    /// Appends every landing to the end of the target group's children.
    fn force_append_group_preview(&self, preview: &mut DropPreviewList) {
        let Some(target_widget) = preview.target_widget else {
            return;
        };
        // SAFETY: widget data lives in the app-owned model.
        let insert_index = unsafe { (*target_widget).child_widget_ids.len() };
        preview.insert_index = insert_index;
        for (index, landing) in preview.landings.iter_mut().enumerate() {
            landing.insert_index = insert_index + index;
        }
    }

    /// Legacy `CollectionGroup::OnItemsDropped`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_collection_group_drop_impl(
        &mut self,
        source_items: &[crate::core::item::ItemPtr],
        origin: ContainerPtr,
        target: ContainerPtr,
        target_slot: *mut crate::core::slot::Slot,
        region: crate::core::slot::HitRegion,
        mods: i32,
        force_append: bool,
    ) {
        let source_list = self.select_group_drag_source_list(source_items, origin);
        let point = self.drag_session.current_point();
        let mut preview = self.build_drop_preview_list_full(
            &source_list,
            target,
            if target_slot.is_null() {
                None
            } else {
                Some(target_slot)
            },
            region,
            mods,
            point,
        );
        if force_append {
            self.force_append_group_preview(&mut preview);
        }
        self.execute_drop_pipeline_full(&source_list, &preview, None);
    }

    /// Legacy `FileGroup::OnItemsDropped` label branch.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_file_group_drop_impl(
        &mut self,
        source_items: &[crate::core::item::ItemPtr],
        origin: ContainerPtr,
        target: ContainerPtr,
        target_slot: *mut crate::core::slot::Slot,
        region: crate::core::slot::HitRegion,
        mods: i32,
        force_append_labels: bool,
    ) {
        let source_list = self.select_group_drag_source_list(source_items, origin);
        let point = self.drag_session.current_point();
        let mut preview = self.build_drop_preview_list_full(
            &source_list,
            target,
            if target_slot.is_null() {
                None
            } else {
                Some(target_slot)
            },
            region,
            mods,
            point,
        );
        if force_append_labels {
            self.force_append_group_preview(&mut preview);
        }
        self.execute_drop_pipeline_full(&source_list, &preview, None);
    }

    /// Legacy `FileGroup::OnItemsDropped` hosted-source branch.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_file_group_hosted_drop_impl(
        &mut self,
        source_items: &[crate::core::item::ItemPtr],
        origin: ContainerPtr,
        group: ContainerPtr,
        target_slot: *mut crate::core::slot::Slot,
        region: crate::core::slot::HitRegion,
        mods: i32,
        search_active: bool,
    ) {
        let Some(group_data) = self.widget_data_for_container(group) else {
            return;
        };
        let Some(group_index) = self.widget_index_for_data_ptr(group_data) else {
            return;
        };
        let Some(instance_index) = self.widget_instance_index_for_data(group_index) else {
            return;
        };
        let group_ptr = match &*self.widget_instances[instance_index] {
            WidgetInstance::FileGroup(group) => {
                group as *const crate::widgets::file_group::FileGroup
            }
            _ => return,
        };
        // SAFETY: the FileGroup lives in the app-owned widget instances.
        let (scope, hosted_target) = match unsafe { &*group_ptr }.create_hosted_scope_with_target()
        {
            Some(value) => value,
            None => return,
        };
        let source_list = self.select_group_drag_source_list(source_items, origin);
        let point = self.drag_session.current_point();
        let preview = self.build_drop_preview_list_full(
            &source_list,
            hosted_target,
            if search_active || target_slot.is_null() {
                None
            } else {
                Some(target_slot)
            },
            region,
            mods,
            point,
        );
        // The scope must end before execution, which may rebuild containers.
        drop(scope);
        self.execute_drop_pipeline_full(&source_list, &preview, None);
    }

    /// Legacy `ExecuteDropPipeline`.
    pub(crate) fn execute_drop_pipeline_full(
        &mut self,
        source_list: &DragSourceList,
        preview: &DropPreviewList,
        completion: Option<ShellFileCompletion>,
    ) -> bool {
        let source_from_dock = source_list.entries.iter().any(|entry| entry.from_dock);
        if source_list.entries.is_empty() {
            return false;
        }
        // A completely full desktop produces no visible landing preview. File
        // drops must still be materialized; ReloadItems will allocate virtual
        // overflow pages for the newly created desktop entries.
        if preview.landings.is_empty()
            && !(preview.file_backed && preview.target_kind == DropTargetKind::Desktop)
        {
            return false;
        }
        if preview.target_kind == DropTargetKind::Desktop
            && preview.action == DropAction::Move
            && self.is_auto_collect_file_category_source(source_list)
        {
            return false;
        }

        let mut moved_dock_entries: HashSet<String> = HashSet::new();
        if (preview.action == DropAction::Move || preview.consume_dock_source) && source_from_dock {
            for entry in &source_list.entries {
                if entry.from_dock && !entry.dock_reference.is_empty() {
                    moved_dock_entries.insert(format!(
                        "{}:{}",
                        dock_entry_type_ordinal(entry.dock_entry_type),
                        to_upper_invariant(&entry.dock_reference)
                    ));
                }
            }
        }

        self.pending_widget_drop_settle = self.build_widget_drop_settle_seed(source_list, preview);
        if preview.file_backed {
            let moved = moved_dock_entries.clone();
            let mut completion = completion;
            let finish: ShellFileCompletion = Box::new(move |app, succeeded| {
                app.finish_drop_pipeline(succeeded, &moved, completion.take());
            });
            return self.execute_file_backed_drop_plan(source_list, preview, Some(finish));
        }

        let executed = self.execute_internal_drop_plan(source_list, preview);
        self.finish_drop_pipeline(executed, &moved_dock_entries, completion);
        executed
    }

    /// Legacy `ExecuteDropPipeline` finish lambda: drop consumed dock entries.
    fn finish_drop_pipeline(
        &mut self,
        succeeded: bool,
        moved_dock_entries: &HashSet<String>,
        completion: Option<ShellFileCompletion>,
    ) {
        self.finish_pending_widget_drop_settle(succeeded);
        if succeeded && !moved_dock_entries.is_empty() {
            let previous_size = self.dock_entries.len();
            self.dock_entries.retain(|entry| {
                let key = format!(
                    "{}:{}",
                    dock_entry_type_ordinal(entry.entry_type),
                    to_upper_invariant(&entry.reference)
                );
                !moved_dock_entries.contains(&key)
            });
            self.refresh_collected_keys_cache();
            if self.dock_entries.len() != previous_size {
                self.save_layout_slots();
                self.rebuild_containers_and_items();
                self.layout_items();
                self.invalidate_after_drop(false);
            }
        }
        if succeeded
            && self.island.settings.enabled
            && self.island.settings.easter_eggs
            && !self.island.settings.mute
            && !self.island.fullscreen_hidden
        {
            // Pocket easter egg: a successful drag/drop "stores" the item.
            let now = crate::island::IslandHost::now_ms();
            if self.island.model.trigger_expression_overlay(
                crate::island::expression::EyeExpression::Pocket,
                now,
                crate::island::expression::EyeExpression::Pocket.dwell_ms(),
                crate::island::expression::EyeExpression::Pocket.priority(),
            ) {
                self.island.last_render_ms = 0;
                self.island_invalidate();
            }
        }
        if let Some(completion) = completion {
            completion(self, succeeded);
        }
    }

    /// Legacy `ExecuteInternalDropPlan`.
    fn execute_internal_drop_plan(
        &mut self,
        source_list: &DragSourceList,
        preview: &DropPreviewList,
    ) -> bool {
        if preview.target_kind == DropTargetKind::Desktop {
            if source_list.has_collection_group_entries || source_list.has_file_group_entries {
                let mut changed = false;
                for landing in &preview.landings {
                    let Some(entry) = source_list
                        .entries
                        .iter()
                        .find(|entry| entry.source_index == landing.source_index)
                    else {
                        continue;
                    };
                    if entry.widget_id.is_empty() {
                        continue;
                    }
                    let released = if source_list.has_collection_group_entries {
                        self.release_collection_from_group(&entry.widget_id, landing.cell.clone())
                    } else {
                        self.release_widget_from_file_group(&entry.widget_id, landing.cell.clone())
                    };
                    changed = released || changed;
                }
                return changed;
            }

            self.remove_desktop_keys_from_widgets(&source_list.desktop_keys());
            let mut changed = false;
            for landing in &preview.landings {
                let Some(entry) = source_list
                    .entries
                    .iter()
                    .find(|entry| entry.source_index == landing.source_index)
                else {
                    continue;
                };
                if entry.desktop_index >= self.items.len() {
                    continue;
                }
                self.items[entry.desktop_index].grid_cell = landing.cell.clone();
                self.items[entry.desktop_index].slot =
                    crate::app::grid_geometry::slot_from_cell(&self.grid_pages, &landing.cell);
                changed = true;
            }
            if changed {
                self.layout_items();
                self.save_layout_slots();
                self.invalidate_after_drop(true);
            }
            return changed;
        }

        if preview.target_kind == DropTargetKind::KeyedWidget {
            let Some(preview_target) = preview.target_widget else {
                return false;
            };
            // SAFETY: the target widget data lives in the app-owned model.
            let target_widget_type = unsafe { (*preview_target).widget_type };
            let target_widget_id = unsafe { (*preview_target).id.clone() };

            let mut target_instance: Option<usize> = None;
            if let Some(container) = preview.target_container {
                if self
                    .widget_data_for_container(container)
                    .is_some_and(|data| std::ptr::eq(data, preview_target))
                {
                    target_instance = self.widget_instance_index_for_container(container);
                }
            }
            if target_instance.is_none() {
                target_instance = self
                    .widget_container_ptrs
                    .iter()
                    .copied()
                    .find(|&container| {
                        self.widget_data_for_container(container)
                            .is_some_and(|data| std::ptr::eq(data, preview_target))
                    })
                    .and_then(|container| self.widget_instance_index_for_container(container));
            }
            let mut collection_group_proxy = false;
            if target_instance.is_none() {
                if let Some(container) = preview.target_container {
                    if let Some(group_data) = self.widget_data_for_container(container) {
                        // SAFETY: widget data lives in the app-owned model.
                        let group_is_collection_group = unsafe { (*group_data).widget_type }
                            == DesktopWidgetType::CollectionGroup;
                        let contains_target =
                            unsafe { (*group_data).child_widget_ids.contains(&target_widget_id) };
                        if group_is_collection_group && contains_target {
                            target_instance = self.widget_instance_index_for_container(container);
                            collection_group_proxy = target_instance.is_some();
                        }
                    }
                }
            }
            let Some(target_instance) = target_instance else {
                return false;
            };

            if (source_list.has_collection_group_entries
                && target_widget_type == DesktopWidgetType::CollectionGroup)
                || (source_list.has_file_group_entries
                    && target_widget_type == DesktopWidgetType::FileGroup)
            {
                let mut moving_ids: Vec<String> = Vec::new();
                for entry in &source_list.entries {
                    let matching_entry = if source_list.has_collection_group_entries {
                        entry.kind == DropSourceKind::CollectionGroupEntry
                    } else {
                        entry.kind == DropSourceKind::FileGroupEntry
                    };
                    if matching_entry && !entry.widget_id.is_empty() {
                        moving_ids.push(entry.widget_id.clone());
                    }
                }
                if moving_ids.is_empty() {
                    return false;
                }

                let Some(target_group_index) = self.widget_index_for_data_ptr(preview_target)
                else {
                    return false;
                };
                let previous_target_active =
                    self.widgets[target_group_index].active_category_id.clone();
                let mut removed_before = 0usize;
                for id in &moving_ids {
                    if let Some(position) = self.widgets[target_group_index]
                        .child_widget_ids
                        .iter()
                        .position(|existing| existing == id)
                    {
                        if position < preview.insert_index {
                            removed_before += 1;
                        }
                    }
                }

                for widget in &mut self.widgets {
                    if widget.widget_type != target_widget_type {
                        continue;
                    }
                    for id in &moving_ids {
                        widget.child_widget_ids.retain(|existing| existing != id);
                        if widget.active_category_id == *id {
                            widget.active_category_id =
                                widget.child_widget_ids.first().cloned().unwrap_or_default();
                        }
                    }
                }
                let insert_at = preview
                    .insert_index
                    .saturating_sub(removed_before)
                    .min(self.widgets[target_group_index].child_widget_ids.len());
                self.widgets[target_group_index]
                    .child_widget_ids
                    .splice(insert_at..insert_at, moving_ids.iter().cloned());
                self.widgets[target_group_index].active_category_id =
                    crate::widgets::collection_group_rules::resolve_active_item(
                        &self.widgets[target_group_index].child_widget_ids,
                        &previous_target_active,
                    );
                for instance in &mut self.widget_instances {
                    match &mut **instance {
                        WidgetInstance::CollectionGroup(group) => group.invalidate_filter_cache(),
                        WidgetInstance::FileGroup(group) => group.invalidate_hosted_view(),
                        _ => {}
                    }
                }
                self.ensure_nav_tab_order();
                self.layout_items();
                self.save_layout_slots();
                self.invalidate_after_drop(true);
                return true;
            }

            let target_instance_data = self.widget_instance_data_ptr(target_instance);
            let reorder_inside_collection_group = collection_group_proxy
                && target_instance_data.is_some_and(|data| !std::ptr::eq(data, preview_target))
                && match &*self.widget_instances[target_instance] {
                    WidgetInstance::CollectionGroup(group) => {
                        group.get_active_collection_id() == target_widget_id
                    }
                    _ => false,
                };
            if source_list.origin == preview.target_container
                && preview.action == DropAction::Move
                && (!collection_group_proxy || reorder_inside_collection_group)
            {
                if collection_group_proxy
                    && target_instance_data.is_some_and(|data| !std::ptr::eq(data, preview_target))
                {
                    let moving_keys: HashSet<String> = source_list
                        .desktop_keys()
                        .iter()
                        .map(|key| to_upper_invariant(key))
                        .collect();
                    if moving_keys.is_empty() {
                        return false;
                    }
                    let Some(target_index) = self.widget_index_for_data_ptr(preview_target) else {
                        return false;
                    };

                    let mut moving: Vec<String> = Vec::new();
                    let mut removed_before = 0usize;
                    let move_between_collections = source_list.entries.iter().any(|entry| {
                        entry.kind == DropSourceKind::DesktopIcon
                            && !entry.widget_id.is_empty()
                            && entry.widget_id != target_widget_id
                    });

                    if move_between_collections {
                        for entry in &source_list.entries {
                            if entry.kind != DropSourceKind::DesktopIcon
                                || entry.widget_id.is_empty()
                                || entry.desktop_key.is_empty()
                            {
                                continue;
                            }
                            let Some(source_index) = self.find_widget_index_by_id(&entry.widget_id)
                            else {
                                continue;
                            };
                            if source_index >= self.widgets.len()
                                || self.widgets[source_index].widget_type
                                    != DesktopWidgetType::Collection
                            {
                                continue;
                            }
                            let normalized_key = to_upper_invariant(&entry.desktop_key);
                            let source_keys = &mut self.widgets[source_index].item_keys;
                            let Some(position) = source_keys
                                .iter()
                                .position(|key| to_upper_invariant(key) == normalized_key)
                            else {
                                continue;
                            };
                            moving.push(source_keys.remove(position));
                        }
                    } else {
                        for (index, key) in self.widgets[target_index].item_keys.iter().enumerate()
                        {
                            if !moving_keys.contains(&to_upper_invariant(key)) {
                                continue;
                            }
                            if index < preview.insert_index {
                                removed_before += 1;
                            }
                            moving.push(key.clone());
                        }
                    }
                    if moving.is_empty() {
                        return false;
                    }

                    self.widgets[target_index]
                        .item_keys
                        .retain(|key| !moving_keys.contains(&to_upper_invariant(key)));
                    let insert_at = preview
                        .insert_index
                        .saturating_sub(removed_before)
                        .min(self.widgets[target_index].item_keys.len());
                    self.widgets[target_index]
                        .item_keys
                        .splice(insert_at..insert_at, moving);
                    if let WidgetInstance::CollectionGroup(group) =
                        &mut *self.widget_instances[target_instance]
                    {
                        group.invalidate_filter_cache();
                    }
                    self.refresh_collected_keys_cache();
                    self.refresh_open_collection_popup_geometry();
                    self.save_layout_slots();
                    self.invalidate_after_drop(true);
                    return true;
                }

                let mut indices = source_member_indices(source_list);
                if indices.is_empty() {
                    indices = self.selected_widget_member_indices(target_instance);
                }
                self.reorder_widget_members(target_instance, &indices, preview.insert_index);
                self.invalidate_widget_instance_slots(target_instance);
                return true;
            }

            let origin_data = source_list
                .origin
                .and_then(|origin| self.widget_data_for_container(origin));
            let target_container = self.widget_instances[target_instance].container_ptr();
            let Some(target_index) = self.widget_index_for_data_ptr(preview_target) else {
                return false;
            };
            let mut inserted = 0usize;
            for landing in &preview.landings {
                let Some(entry) = source_list
                    .entries
                    .iter()
                    .find(|entry| entry.source_index == landing.source_index)
                else {
                    continue;
                };
                if entry.desktop_key.is_empty() {
                    continue;
                }
                let key = to_upper_invariant(&entry.desktop_key);
                if !self.widget_allows_desktop_key(target_container, &key) {
                    continue;
                }
                if preview.action == DropAction::Move {
                    self.remove_desktop_keys_from_widgets(std::slice::from_ref(&key));
                }
                let exists = self.widgets[target_index]
                    .item_keys
                    .iter()
                    .any(|existing| to_upper_invariant(existing) == key);
                if !exists {
                    let insert_at = (preview.insert_index + inserted)
                        .min(self.widgets[target_index].item_keys.len());
                    self.widgets[target_index]
                        .item_keys
                        .insert(insert_at, key.clone());
                    inserted += 1;
                }
                if let Some(item_index) = self.find_item_index_by_key(&key) {
                    self.items[item_index].grid_cell = self.widgets[target_index].grid_cell.clone();
                }
            }
            if origin_data.is_some() {
                if let Some(origin) = source_list.origin {
                    // SAFETY: the origin container lives in the runtime tree.
                    unsafe { (*origin).invalidate_slots() };
                }
            }
            if let Some(container) = target_container {
                // SAFETY: the container lives in the runtime tree.
                unsafe { (*container).invalidate_slots() };
            }
            if !self.desktop_grid_ptr.is_null() {
                // SAFETY: the desktop grid lives in the runtime tree.
                unsafe { (*self.desktop_grid_ptr).invalidate_slots() };
            }
            self.refresh_collected_keys_cache();
            self.refresh_open_collection_popup_geometry();
            self.save_layout_slots();
            self.invalidate_after_drop(true);
            return true;
        }

        if preview.target_kind == DropTargetKind::FolderMapping
            && source_list.origin == preview.target_container
            && preview.action == DropAction::Move
        {
            let Some(target_container) = preview.target_container else {
                return false;
            };
            if self.is_dock_folder_popup_container(target_container) {
                let mut indices = source_member_indices(source_list);
                if indices.is_empty() {
                    indices = self
                        .dock_folder_popup_widget
                        .folder_entries
                        .iter()
                        .enumerate()
                        .filter(|(_, entry)| entry.selected)
                        .map(|(index, _)| index)
                        .collect();
                }
                if let Some(container) = self.dock_folder_popup_container.as_mut() {
                    container.reorder_members(&indices, preview.insert_index);
                }
                self.commit_dock_folder_popup_state_to_source();
                return true;
            }
            let Some(target_instance) = self.widget_instance_index_for_container(target_container)
            else {
                return false;
            };
            let mut indices = source_member_indices(source_list);
            if indices.is_empty() {
                indices = self.selected_widget_member_indices(target_instance);
            }
            self.reorder_widget_members(target_instance, &indices, preview.insert_index);
            return true;
        }

        false
    }

    /// Legacy `ExecuteFileBackedDropPlan`.
    fn execute_file_backed_drop_plan(
        &mut self,
        source_list: &DragSourceList,
        preview: &DropPreviewList,
        completion: Option<ShellFileCompletion>,
    ) -> bool {
        let desktop_keys = source_list.desktop_keys();

        if preview.target_kind == DropTargetKind::FolderMapping {
            if let Some(target_widget) = preview.target_widget {
                // SAFETY: the target widget data lives in the app-owned model.
                let target_widget_id = unsafe { (*target_widget).id.clone() };
                let target_existing_paths: HashSet<String> = unsafe {
                    (*target_widget)
                        .folder_entries
                        .iter()
                        .map(|entry| to_upper_invariant(&entry.full_path))
                        .collect()
                };
                let source_folder_path = unsafe { (*target_widget).source_folder_path.clone() };
                let target_insert_index = preview.insert_index;
                let action = preview.action;

                let completion_slot = RefCell::new(completion);
                let operation_completion = Rc::new(move |app: &mut DesktopApp, succeeded: bool| {
                    app.complete_folder_mapping_drop(
                        succeeded,
                        action,
                        &desktop_keys,
                        &target_widget_id,
                        &target_existing_paths,
                        target_insert_index,
                    );
                    if let Some(completion) = completion_slot.borrow_mut().take() {
                        completion(app, succeeded);
                    }
                });

                if action == DropAction::Link {
                    let succeeded = self.materialize_files_to_folder(
                        source_list,
                        &source_folder_path,
                        action,
                        None,
                    );
                    operation_completion(self, succeeded);
                    return succeeded;
                }

                let callback: ShellFileCompletion = {
                    let operation_completion = Rc::clone(&operation_completion);
                    Box::new(move |app, succeeded| operation_completion(app, succeeded))
                };
                let queued = self.materialize_files_to_folder(
                    source_list,
                    &source_folder_path,
                    action,
                    Some(callback),
                );
                if !queued {
                    operation_completion(self, false);
                }
                return queued;
            }
        }

        let duplicate_copy_names = preview.action == DropAction::Copy
            && source_list.has_desktop_icons
            && !source_list.has_external_files;
        let existing_keys = self.snapshot_desktop_keys();
        let mut created_paths_by_source: HashMap<usize, String> = HashMap::new();
        let action = preview.action;

        if action == DropAction::Link {
            let succeeded = self.materialize_files_to_desktop(
                source_list,
                action,
                duplicate_copy_names,
                Some(&mut created_paths_by_source),
                None,
            );
            if succeeded {
                self.store_pending_landing_cache(
                    source_list,
                    preview,
                    &existing_keys,
                    Some(&created_paths_by_source),
                );
                // SAFETY: reads the system tick counter.
                self.pending_landing_cache.tick = unsafe { GetTickCount() };
                self.reload_items_with_layout(false);
                if self.dock_folder_popup_open {
                    self.refresh_dock_folder_popup();
                }
            } else {
                self.pending_landing_cache.clear();
            }
            if let Some(completion) = completion {
                completion(self, succeeded);
            }
            return succeeded;
        }

        self.store_pending_landing_cache(source_list, preview, &existing_keys, None);
        let landing_cache = std::mem::take(&mut self.pending_landing_cache);

        let has_desktop_icons = source_list.has_desktop_icons;
        let landing_cache_slot = RefCell::new(Some(landing_cache));
        let completion_slot = RefCell::new(completion);
        let operation_completion = Rc::new(move |app: &mut DesktopApp, succeeded: bool| {
            if succeeded {
                if let Some(mut landing_cache) = landing_cache_slot.borrow_mut().take() {
                    // SAFETY: reads the system tick counter.
                    landing_cache.tick = unsafe { GetTickCount() };
                    app.pending_landing_cache = landing_cache;
                }
                if action == DropAction::Move && has_desktop_icons {
                    app.remove_desktop_keys_from_widgets(&desktop_keys);
                }
                app.reload_items_with_layout(false);
                if app.dock_folder_popup_open {
                    app.refresh_dock_folder_popup();
                }
            }
            if let Some(completion) = completion_slot.borrow_mut().take() {
                completion(app, succeeded);
            }
        });

        let callback: ShellFileCompletion = {
            let operation_completion = Rc::clone(&operation_completion);
            Box::new(move |app, succeeded| operation_completion(app, succeeded))
        };
        let queued = self.materialize_files_to_desktop(
            source_list,
            action,
            duplicate_copy_names,
            None,
            Some(callback),
        );
        if !queued {
            self.pending_landing_cache.clear();
            operation_completion(self, false);
        }
        queued
    }

    /// Folder-mapping drop completion: reconcile the target folder entries.
    fn complete_folder_mapping_drop(
        &mut self,
        succeeded: bool,
        action: DropAction,
        desktop_keys: &[String],
        target_widget_id: &str,
        target_existing_paths: &HashSet<String>,
        target_insert_index: usize,
    ) {
        if !succeeded {
            return;
        }
        if action == DropAction::Move {
            self.remove_desktop_keys_from_widgets(desktop_keys);
        }
        self.reload_items_with_layout(false);

        let mut relayout = false;
        if let Some(target_index) = self.find_widget_index_by_id(target_widget_id) {
            {
                let target = &mut self.widgets[target_index];
                let mut inserted = Vec::new();
                let mut remaining = Vec::with_capacity(target.folder_entries.len());
                for entry in target.folder_entries.drain(..) {
                    if target_existing_paths.contains(&to_upper_invariant(&entry.full_path)) {
                        remaining.push(entry);
                    } else {
                        inserted.push(entry);
                    }
                }
                target.folder_entries = remaining;
                if !inserted.is_empty() {
                    let insert_at = target_insert_index.min(target.folder_entries.len());
                    for (offset, entry) in inserted.into_iter().enumerate() {
                        target.folder_entries.insert(insert_at + offset, entry);
                    }
                    target.item_keys = target
                        .folder_entries
                        .iter()
                        .map(|entry| entry.full_path.clone())
                        .collect();
                    relayout = true;
                }
            }
            if relayout {
                self.save_layout_slots();
                self.rebuild_containers_and_items();
                self.layout_items();
                self.invalidate_after_drop(false);
            }
        }
        if self.dock_folder_popup_open {
            self.refresh_dock_folder_popup();
        }
    }
}
