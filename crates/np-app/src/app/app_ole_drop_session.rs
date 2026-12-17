//! Port of legacy `src/app/app_ole_drop_session.cpp`.
//!
//! OLE drag-enter/over/leave/drop session handling, including Dock folder
//! popup targets and Dock mapping drops.

use windows::core::{BOOL, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    POINT, POINTL, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, E_POINTER,
};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{
    IDropTarget, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::Shell::{
    IShellItem, BHID_SFUIObject, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    SHCreateItemFromParsingName,
};
use windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING;

use crate::app::desktop_app::{wide_z, DesktopApp};
use crate::core::container::ContainerPtr;
use crate::app::drag_drop_controller::ExternalDragSummary;
use crate::core::drop_model::{
    DragSourceEntry, DragSourceList, DropAction, DropSourceKind, MK_ALT, MK_CONTROL, MK_SHIFT,
};
use crate::core::item::{ExternalFileItem, Item, ItemKind};
use crate::core::slot::HitRegion;
use crate::item_location::{resolve_folder_target, FolderTargetKind};
use crate::shell_file_operation_worker::ShellFileOperationStep;

/// `MK_LBUTTON` from `winuser.h`.
const MK_LBUTTON: u32 = 0x0001;
/// `MK_RBUTTON` from `winuser.h`.
const MK_RBUTTON: u32 = 0x0002;

/// Modifier flags of an OLE key state, in legacy `int` form.
fn ole_key_mods(key_state: u32) -> i32 {
    let mut mods = 0;
    if key_state & MK_CONTROL as u32 != 0 {
        mods |= MK_CONTROL;
    }
    if key_state & MK_ALT as u32 != 0 {
        mods |= MK_ALT;
    }
    if key_state & MK_SHIFT as u32 != 0 {
        mods |= MK_SHIFT;
    }
    mods
}

/// Maps a chosen OLE effect to the internal drop action.
fn drop_action_from_effect(effect: DROPEFFECT) -> DropAction {
    if effect == DROPEFFECT_LINK {
        DropAction::Link
    } else if effect == DROPEFFECT_COPY {
        DropAction::Copy
    } else {
        DropAction::Move
    }
}

impl DesktopApp {
    /// Re-resolves the drag target under an OLE drag point.
    fn resolve_ole_target(
        &mut self,
        client: POINT,
    ) -> (Option<ContainerPtr>, Option<*mut crate::core::slot::Slot>, HitRegion) {
        let target = self.resolve_internal_drag_target(client);
        let container = if target.0.is_null() {
            None
        } else {
            Some(target.0)
        };
        (container, target.1, target.2)
    }

    /// External drag targets: every container retained while icons are hidden.
    fn resolve_external_ole_target(
        &self,
        client: POINT,
    ) -> (Option<ContainerPtr>, Option<*mut crate::core::slot::Slot>, HitRegion) {
        let desktop_icons_hidden = self.desktop_icons_hidden;
        let ptrs: Vec<ContainerPtr> = self.container_hit_test_ptrs();
        let mut allowed: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for &ptr in &ptrs {
            let addr = (ptr as *mut ()) as usize;
            if desktop_icons_hidden && !self.is_retained_container(ptr) {
                continue;
            }
            allowed.insert(addr);
        }
        let resolution = crate::core::drag_target_resolver::DragTargetResolver::resolve_external(
            &ptrs,
            client,
            Some(&|candidate: &dyn crate::core::container::Container| {
                let addr = candidate as *const dyn crate::core::container::Container as *const ()
                    as usize;
                allowed.contains(&addr)
            }),
        );
        (resolution.container, resolution.slot, resolution.region)
    }

    /// Drag hint of a target container, or an empty string.
    pub(crate) fn ole_drag_hint(
        &self,
        target_container: Option<ContainerPtr>,
        target_slot: Option<*mut crate::core::slot::Slot>,
        target_region: HitRegion,
        include_items: bool,
        mods: i32,
    ) -> String {
        let Some(container) = target_container else {
            return String::new();
        };
        if target_region == HitRegion::None {
            return String::new();
        }
        if include_items {
            let origin = self.drag_session.source();
            // SAFETY: identical slice layout; only the trait-object lifetime is
            // shortened to this call's borrow.
            let source_items: &[*mut dyn Item] =
                unsafe { std::mem::transmute(self.drag_session.items()) };
            // SAFETY: the target container lives during the drag session.
            unsafe {
                (*container).drag_hint(
                    target_slot.unwrap_or(std::ptr::null_mut()),
                    target_region,
                    source_items,
                    origin,
                    mods,
                )
            }
        } else {
            // SAFETY: the target container lives during the drag session.
            unsafe {
                (*container).drag_hint(
                    target_slot.unwrap_or(std::ptr::null_mut()),
                    target_region,
                    &[],
                    None,
                    mods,
                )
            }
        }
    }

    /// Legacy `HandleOleDragEnter`.
    pub(crate) fn handle_ole_drag_enter(
        &mut self,
        data_object: Option<&IDataObject>,
        key_state: u32,
        point: POINTL,
        effect: *mut DROPEFFECT,
    ) -> HRESULT {
        if effect.is_null() {
            return E_POINTER;
        }

        if self.drag_drop_controller.is_self_drag_active() {
            self.drag_drop_controller.mark_self_drag_returned();
            let client = self.screen_point_to_client(point);
            if self.drag_session.is_active() {
                self.drag_session.update_point(client);
                self.drag_session.update_action_from_mods(
                    ole_key_mods(key_state & (MK_CONTROL | MK_ALT | MK_SHIFT) as u32),
                    DropAction::Move,
                );
            }
            self.update_collection_popup_dwell(client);
            self.update_collection_group_tab_dwell(client);
            let suppress = self.suppress_desktop_widget_drag_targets();
            let grouped = self.drag_session.source_list().has_collection_group_entries
                || self.drag_session.source_list().has_file_group_entries;
            if !suppress && !self.update_drag_page_navigation(client) {
                // SAFETY: `effect` was checked above.
                unsafe { *effect = DROPEFFECT_NONE };
                // SAFETY: synchronous frame presentation.
                unsafe { self.present_ole_drag_interaction_frame() };
                return HRESULT(0);
            }

            let popup_hit = if !suppress && !grouped {
                self.hit_test_popup_for_drag(client)
            } else {
                None
            };
            let (target_container, target_slot, target_region) = match popup_hit {
                Some(hit) => (Some(hit.0), hit.1, hit.2),
                None => self.resolve_ole_target(client),
            };
            self.drag_session
                .update_target(target_container, target_slot, target_region);

            let mods = ole_key_mods(key_state);
            let removal_hint = self.get_dock_drag_out_removal_hint(client);
            let hint = if !removal_hint.is_empty() {
                removal_hint
            } else {
                self.ole_drag_hint(target_container, target_slot, target_region, true, mods)
            };
            self.show_drag_hint_window_screen(
                POINT {
                    x: point.x,
                    y: point.y,
                },
                &hint,
            );
            // SAFETY: `effect` was checked above.
            unsafe {
                *effect = if target_region == HitRegion::Blocked {
                    DROPEFFECT_NONE
                } else {
                    DROPEFFECT_COPY | DROPEFFECT_MOVE
                };
            }
            // SAFETY: synchronous frame presentation.
            unsafe { self.present_ole_drag_interaction_frame() };
            return HRESULT(0);
        }

        let mut summary = ExternalDragSummary {
            file_count: 1,
            ..Default::default()
        };
        if let Some(data_object) = data_object {
            let paths = Self::get_drop_paths(Some(data_object));
            summary.file_count = i32::try_from(paths.len()).unwrap_or(i32::MAX);
            summary.has_shortcut = paths.iter().any(|path| {
                path.len() > 4 && path[path.len() - 4..].eq_ignore_ascii_case(".lnk")
            });
            summary.folders_only = !paths.is_empty()
                && paths.iter().all(|path| {
                    resolve_folder_target(path).kind != FolderTargetKind::None
                });
        }
        self.drag_drop_controller.begin_external_drag(summary);
        self.external_drag_file_count = usize::try_from(summary.file_count.max(1)).unwrap_or(1);

        let client = self.screen_point_to_client(point);
        if !self.drag_session.is_active() || !self.drag_session.items().is_empty() {
            self.prepare_dock_backdrop_for_drag_transition();
            self.drag_session.begin(
                None,
                Vec::new(),
                DragSourceList::default(),
                client,
                client,
            );
        } else {
            self.drag_session.update_point(client);
        }
        if !self.update_drag_page_navigation(client) {
            // SAFETY: `effect` was checked above.
            unsafe { *effect = DROPEFFECT_NONE };
            // SAFETY: synchronous frame presentation.
            unsafe { self.present_ole_drag_interaction_frame() };
            return HRESULT(0);
        }

        let popup_hit = self.hit_test_popup_for_drag(client);
        let (target_container, target_slot, target_region) = match popup_hit {
            Some(hit) => (Some(hit.0), hit.1, hit.2),
            None => self.resolve_external_ole_target(client),
        };
        self.drag_session
            .update_target(target_container, target_slot, target_region);

        let mods = ole_key_mods(key_state);
        // External drops default to copy; folder mappings and Dock folder
        // popup targets decide their own materialize/shell action below.
        self.drag_session
            .update_action_from_mods(mods, DropAction::Copy);

        let hint = self.ole_drag_hint(target_container, target_slot, target_region, false, mods);
        self.show_drag_hint_window_screen(
            POINT {
                x: point.x,
                y: point.y,
            },
            &hint,
        );
        // SAFETY: `effect` was checked above.
        let current_effect = unsafe { *effect };
        // SAFETY: `effect` was checked above.
        unsafe {
            *effect = if (self.desktop_icons_hidden && target_container.is_none())
                || target_region == HitRegion::Blocked
            {
                DROPEFFECT_NONE
            } else {
                self.choose_drop_effect(key_state, current_effect)
            };
        }
        // SAFETY: synchronous frame presentation.
        unsafe { self.present_ole_drag_interaction_frame() };
        HRESULT(0)
    }

    /// Legacy `HandleOleDragOver`.
    pub(crate) fn handle_ole_drag_over(
        &mut self,
        key_state: u32,
        point: POINTL,
        effect: *mut DROPEFFECT,
    ) -> HRESULT {
        if effect.is_null() {
            return E_POINTER;
        }

        if self.drag_drop_controller.is_self_drag_active() {
            let client = self.screen_point_to_client(point);
            if self.drag_session.is_active() {
                self.drag_session.update_point(client);
                self.drag_session.update_action_from_mods(
                    ole_key_mods(key_state & (MK_CONTROL | MK_ALT | MK_SHIFT) as u32),
                    DropAction::Move,
                );
            }
            self.update_collection_popup_dwell(client);
            self.update_collection_group_tab_dwell(client);
            let suppress = self.suppress_desktop_widget_drag_targets();
            let grouped = self.drag_session.source_list().has_collection_group_entries
                || self.drag_session.source_list().has_file_group_entries;
            if !suppress && !self.update_drag_page_navigation(client) {
                // SAFETY: `effect` was checked above.
                unsafe { *effect = DROPEFFECT_NONE };
                // SAFETY: synchronous frame presentation.
                unsafe { self.present_ole_drag_interaction_frame() };
                return HRESULT(0);
            }

            let popup_hit = if !suppress && !grouped {
                self.hit_test_popup_for_drag(client)
            } else {
                None
            };
            let (target_container, target_slot, target_region) = match popup_hit {
                Some(hit) => (Some(hit.0), hit.1, hit.2),
                None => self.resolve_ole_target(client),
            };
            self.drag_session
                .update_target(target_container, target_slot, target_region);

            let mods = ole_key_mods(key_state);
            let removal_hint = self.get_dock_drag_out_removal_hint(client);
            let hint = if !removal_hint.is_empty() {
                removal_hint
            } else {
                self.ole_drag_hint(target_container, target_slot, target_region, true, mods)
            };
            self.show_drag_hint_window_screen(
                POINT {
                    x: point.x,
                    y: point.y,
                },
                &hint,
            );
            // SAFETY: `effect` was checked above.
            unsafe {
                *effect = if target_region == HitRegion::Blocked {
                    DROPEFFECT_NONE
                } else {
                    DROPEFFECT_COPY | DROPEFFECT_MOVE
                };
            }
            // SAFETY: synchronous frame presentation.
            unsafe { self.present_ole_drag_interaction_frame() };
            return HRESULT(0);
        }

        self.drag_drop_controller.continue_external_drag();
        let client = self.screen_point_to_client(point);
        if !self.drag_session.is_active() || !self.drag_session.items().is_empty() {
            self.prepare_dock_backdrop_for_drag_transition();
            self.drag_session.begin(
                None,
                Vec::new(),
                DragSourceList::default(),
                client,
                client,
            );
        } else {
            self.drag_session.update_point(client);
        }
        if !self.update_drag_page_navigation(client) {
            // SAFETY: `effect` was checked above.
            unsafe { *effect = DROPEFFECT_NONE };
            // SAFETY: synchronous frame presentation.
            unsafe { self.present_ole_drag_interaction_frame() };
            return HRESULT(0);
        }

        let popup_hit = self.hit_test_popup_for_drag(client);
        let (target_container, target_slot, target_region) = match popup_hit {
            Some(hit) => (Some(hit.0), hit.1, hit.2),
            None => self.resolve_external_ole_target(client),
        };
        self.drag_session
            .update_target(target_container, target_slot, target_region);

        let mods = ole_key_mods(key_state);
        self.drag_session
            .update_action_from_mods(mods, DropAction::Copy);

        let hint = self.ole_drag_hint(target_container, target_slot, target_region, false, mods);
        self.show_drag_hint_window_screen(
            POINT {
                x: point.x,
                y: point.y,
            },
            &hint,
        );
        // SAFETY: `effect` was checked above.
        let current_effect = unsafe { *effect };
        // SAFETY: `effect` was checked above.
        unsafe {
            *effect = if (self.desktop_icons_hidden && target_container.is_none())
                || target_region == HitRegion::Blocked
            {
                DROPEFFECT_NONE
            } else {
                self.choose_drop_effect(key_state, current_effect)
            };
        }
        // SAFETY: synchronous frame presentation.
        unsafe { self.present_ole_drag_interaction_frame() };
        HRESULT(0)
    }

    /// Legacy `HandleOleDragLeave`.
    pub(crate) fn handle_ole_drag_leave(&mut self) -> HRESULT {
        self.nav_hover_side = 0;
        self.nav_auto_flip_dir = 0;
        self.nav_auto_flip_tick = 0;
        if self.drag_drop_controller.is_self_drag_active() {
            self.popup_dwell_controller.reset();
            if !self.hwnd.0.is_null() {
                // SAFETY: kills the drag-owned timers on the overlay window.
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                        Some(self.hwnd),
                        crate::constants::COLLECTION_POPUP_DWELL_TIMER_ID,
                    );
                }
            }
            self.collection_group_tab_dwell_widget_index = usize::MAX;
            self.collection_group_tab_dwell_id.clear();
            self.collection_group_tab_dwell_tick = 0;
            if !self.hwnd.0.is_null() {
                // SAFETY: kills the drag-owned timers on the overlay window.
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                        Some(self.hwnd),
                        crate::constants::COLLECTION_GROUP_TAB_DWELL_TIMER_ID,
                    );
                }
            }
            self.drag_session
                .update_target(None, None, HitRegion::None);
            self.hide_drag_hint_window();
            // SAFETY: synchronous frame presentation.
            unsafe { self.present_ole_drag_interaction_frame() };
            return HRESULT(0);
        }
        self.drag_drop_controller.end_external_drag();
        self.end_drag_session();
        self.hide_drag_hint_window();
        // SAFETY: synchronous frame presentation.
        unsafe { self.present_ole_drag_interaction_frame() };
        HRESULT(0)
    }

    /// Legacy `HandleOleDrop`.
    pub(crate) fn handle_ole_drop(
        &mut self,
        data_object: Option<&IDataObject>,
        key_state: u32,
        point: POINTL,
        effect: *mut DROPEFFECT,
    ) -> HRESULT {
        if effect.is_null() {
            return E_POINTER;
        }
        self.hide_drag_hint_window();
        self.nav_hover_side = 0;
        self.nav_auto_flip_dir = 0;
        self.nav_auto_flip_tick = 0;

        if self.drag_session.target_region() == HitRegion::Blocked {
            self.drag_drop_controller.end_external_drag();
            // SAFETY: `effect` was checked above.
            unsafe { *effect = DROPEFFECT_NONE };
            self.end_drag_session();
            return HRESULT(0);
        }

        let client_point = self.screen_point_to_client(point);

        if self.drag_drop_controller.is_self_drag_active() {
            let dock_folder_popup_source = self.dock_folder_popup_open
                && self
                    .drag_session
                    .source()
                    .is_some_and(|origin| self.is_dock_folder_popup_container(origin));
            let dock_folder_popup_target = self.dock_folder_popup_open
                && self
                    .drag_session
                    .target_container()
                    .is_some_and(|target| self.is_dock_folder_popup_container(target));
            self.drag_drop_controller.mark_self_drag_returned();
            self.drag_drop_controller.end_self_drag();
            self.mouse_down = false;
            self.mouse_down_hit = None;
            // SAFETY: releases the capture held by the drag.
            let _ = unsafe { ReleaseCapture() };

            let drop_preview_mods = ole_key_mods(key_state);
            let mut commit_visual_before_drop =
                self.drag_session.target_region() == HitRegion::Handoff;
            if !commit_visual_before_drop {
                if let Some(target_container) = self.drag_session.target_container() {
                    let source_list = self.drag_session.source_list().clone();
                    let drop_preview = self.build_drop_preview_list_full(
                        &source_list,
                        target_container,
                        self.drag_session.target_slot(),
                        self.drag_session.target_region(),
                        drop_preview_mods,
                        client_point,
                    );
                    commit_visual_before_drop = drop_preview.file_backed;
                }
            }
            self.drag_session.deactivate_for_drop();
            if commit_visual_before_drop {
                self.commit_drag_visual_end_before_shell_operation();
            }

            if !self.get_dock_drag_out_removal_hint(client_point).is_empty() {
                let source_items = self.drag_session.items().to_vec();
                let removed = self.remove_dock_drag_out_items(&source_items);
                self.clear_selection();
                self.end_drag_session();
                if removed {
                    self.save_layout_slots();
                    self.rebuild_containers_and_items();
                    self.layout_items();
                    if !self.hwnd.0.is_null() {
                        // SAFETY: plain invalidation of the overlay window.
                        unsafe {
                            let _ = InvalidateRect(Some(self.hwnd), None, false);
                        }
                    }
                }
                // SAFETY: `effect` is a valid out-parameter.
                unsafe { *effect = DROPEFFECT_MOVE };
                return HRESULT(0);
            }

            if self.drag_session.target_region() == HitRegion::Handoff {
                let target_item = self.drag_session.target_slot().and_then(|slot| {
                    // SAFETY: the target slot lives during the drop.
                    unsafe { (*slot).item() }
                });
                let target_desktop_item = match target_item {
                    // SAFETY: kind checked above; the icon lives in the runtime tree.
                    Some(item) if unsafe { (*item).kind() } == ItemKind::DesktopIcon => {
                        let icon = unsafe { &*(item as *mut crate::core::item::DesktopIcon) };
                        icon.desktop_item()
                    }
                    _ => std::ptr::null_mut(),
                };
                let dock_collection_target = match target_item {
                    Some(item)
                        if unsafe { (*item).kind() } == ItemKind::DockEntry =>
                    {
                        // SAFETY: kind checked above; the item lives during the drop.
                        let dock_item = item as *mut crate::core::dock::DockEntryItem;
                        if unsafe { (*dock_item).entry_type() }
                            == crate::types::DockEntryType::Collection
                        {
                            Some(dock_item)
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some(dock_target) = dock_collection_target {
                    let source_items = self.drag_session.items().to_vec();
                    let source_origin = self
                        .drag_session
                        .source()
                        .unwrap_or_else(crate::app::app_host::null_container_ptr);
                    let executed = self.drop_items_into_dock_collection(
                        &source_items,
                        source_origin,
                        dock_target,
                        drop_preview_mods,
                    );
                    self.save_layout_slots();
                    self.clear_selection();
                    self.end_drag_session();
                    if executed {
                        self.rebuild_containers_and_items();
                        self.layout_items();
                        if (dock_folder_popup_source || dock_folder_popup_target)
                            && self.dock_folder_popup_open
                        {
                            self.refresh_dock_folder_popup();
                        }
                        if !self.hwnd.0.is_null() {
                            // SAFETY: plain invalidation of the overlay window.
                            unsafe {
                                let _ = InvalidateRect(Some(self.hwnd), None, false);
                            }
                        }
                    }
                    // SAFETY: `effect` is a valid out-parameter.
                    unsafe {
                        *effect = if executed {
                            DROPEFFECT_MOVE
                        } else {
                            DROPEFFECT_NONE
                        };
                    }
                    return HRESULT(0);
                }

                let source_paths = self.drag_session.source_list().file_paths();
                let recycle_bin_target = !target_desktop_item.is_null()
                    && unsafe { (*target_desktop_item).desktop_icon_clsid.clone() }
                        .eq_ignore_ascii_case(crate::constants::DESKTOP_ICON_CLSID_RECYCLE_BIN);
                let target_path = target_item.map_or_else(String::new, |item| {
                    // SAFETY: the target item lives during the drop.
                    unsafe { (*item).path() }
                });
                let target_attributes = if target_path.is_empty() {
                    INVALID_FILE_ATTRIBUTES
                } else {
                    let wide = wide_z(&target_path);
                    // SAFETY: NUL-terminated path buffer.
                    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) }
                };

                if !source_paths.is_empty() && recycle_bin_target {
                    let steps = vec![ShellFileOperationStep {
                        function: FO_DELETE,
                        sources: source_paths,
                        destination: String::new(),
                        flags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION).0 as u16,
                    }];
                    self.queue_shell_file_operation(
                        steps,
                        Some(Box::new(move |app, succeeded| {
                            if succeeded {
                                app.reload_items_with_layout(false);
                                if (dock_folder_popup_source || dock_folder_popup_target)
                                    && app.dock_folder_popup_open
                                {
                                    app.refresh_dock_folder_popup();
                                }
                            }
                        })),
                    );
                    self.clear_selection();
                    self.end_drag_session();
                    // SAFETY: `effect` was checked above.
                    unsafe { *effect = DROPEFFECT_MOVE };
                    return HRESULT(0);
                }

                if !source_paths.is_empty()
                    && target_attributes != INVALID_FILE_ATTRIBUTES
                    && (target_attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
                {
                    let selected_effect = self.choose_drop_effect(
                        key_state,
                        DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
                    );
                    let action = drop_action_from_effect(selected_effect);
                    let file_sources = self.drag_session.source_list().clone();
                    if action == DropAction::Link {
                        let succeeded = self.materialize_files_to_folder(
                            &file_sources,
                            &target_path,
                            action,
                            None,
                        );
                        if succeeded {
                            self.reload_items_with_layout(false);
                            if (dock_folder_popup_source || dock_folder_popup_target)
                                && self.dock_folder_popup_open
                            {
                                self.refresh_dock_folder_popup();
                            }
                        }
                    } else {
                        self.materialize_files_to_folder(
                            &file_sources,
                            &target_path,
                            action,
                            Some(Box::new(move |app, succeeded| {
                                if succeeded {
                                    app.reload_items_with_layout(false);
                                    if (dock_folder_popup_source || dock_folder_popup_target)
                                        && app.dock_folder_popup_open
                                    {
                                        app.refresh_dock_folder_popup();
                                    }
                                }
                            })),
                        );
                    }
                    self.clear_selection();
                    self.end_drag_session();
                    // SAFETY: `effect` was checked above.
                    unsafe { *effect = selected_effect };
                    return HRESULT(0);
                }

                let source_items = self.drag_session.items().to_vec();
                let data_object = self.create_data_object_for_items(&source_items);
                let drop_target = target_item
                    .and_then(|target_item| self.shell_drop_target_for_item(target_item));
                if let (Some(data_object), Some(drop_target)) = (data_object, drop_target) {
                    let screen_point_l = POINTL {
                        x: point.x,
                        y: point.y,
                    };
                    let shell_key_state = key_state;
                    let mut shell_effect = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
                    // SAFETY: COM calls on the live drop target.
                    unsafe {
                        let _ = drop_target.DragEnter(
                            &data_object,
                            windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(
                                shell_key_state,
                            ),
                            screen_point_l,
                            &mut shell_effect,
                        );
                        let _ = drop_target.DragOver(
                            windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(
                                shell_key_state,
                            ),
                            screen_point_l,
                            &mut shell_effect,
                        );
                        let _ = drop_target.Drop(
                            &data_object,
                            windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(
                                shell_key_state,
                            ),
                            screen_point_l,
                            &mut shell_effect,
                        );
                    }
                }
                self.clear_selection();
                self.end_drag_session();
                if (dock_folder_popup_source || dock_folder_popup_target)
                    && self.dock_folder_popup_open
                {
                    self.refresh_dock_folder_popup();
                }
                self.reload_items_with_layout(false);
                // SAFETY: `effect` was checked above.
                unsafe { *effect = DROPEFFECT_MOVE };
                return HRESULT(0);
            }

            // ── OO dispatch ────────────────────────────────────
            if let Some(target_container) = self.drag_session.target_container() {
                let needs_reload = {
                    // SAFETY: the target container lives during the drop.
                    unsafe { (*target_container).needs_shell_reload_after_drop() }
                };
                let source_items = self.drag_session.items().to_vec();
                let origin = self.drag_session.source();
                let target_slot = self.drag_session.target_slot();
                let target_region = self.drag_session.target_region();
                // SAFETY: identical slice layout; only the trait-object
                // lifetime is shortened to this call's borrow.
                let source_items_ref: &[*mut dyn Item] =
                    unsafe { std::mem::transmute(source_items.as_slice()) };
                // SAFETY: the target container lives during the drop.
                unsafe {
                    (*target_container).on_items_dropped(
                        source_items_ref,
                        origin.unwrap_or_else(crate::app::app_host::null_container_ptr),
                        target_slot.unwrap_or(std::ptr::null_mut()),
                        target_region,
                        drop_preview_mods,
                    );
                }

                self.save_layout_slots();
                self.clear_selection();
                self.end_drag_session();
                if (dock_folder_popup_source || dock_folder_popup_target)
                    && self.dock_folder_popup_open
                {
                    self.refresh_dock_folder_popup();
                }
                if needs_reload {
                    self.rebuild_containers_and_items();
                    self.reload_items_with_layout(false);
                } else {
                    self.apply_page_mapping();
                    self.rebuild_containers_and_items();
                    self.layout_items();
                }
                self.invalidate_after_drop(false);
            }
            // SAFETY: `effect` was checked above.
            unsafe { *effect = DROPEFFECT_MOVE };
            self.end_drag_session();
            return HRESULT(0);
        }

        // ── External drop ──────────────────────────────────────────
        self.drag_drop_controller.end_external_drag();
        let target_container = self.drag_session.target_container();
        let target_is_retained = target_container
            .is_none_or(|container| self.is_retained_container(container));
        if self.desktop_icons_hidden && !target_is_retained {
            // SAFETY: `effect` was checked above.
            unsafe { *effect = DROPEFFECT_NONE };
            self.end_drag_session();
            return HRESULT(0);
        }
        self.drag_session.deactivate_for_drop();
        self.commit_drag_visual_end_before_shell_operation();

        let mut drop_paths = data_object
            .map(|data_object| Self::get_drop_paths(Some(data_object)))
            .unwrap_or_default();
        if drop_paths.is_empty() {
            if let Some(data_object) = data_object {
                drop_paths = Self::try_get_non_file_drop_paths(Some(data_object));
            }
        }

        if self.drag_session.target_region() == HitRegion::Handoff && data_object.is_some() {
            let target_item = self.drag_session.target_slot().and_then(|slot| {
                // SAFETY: the target slot lives during the drop.
                unsafe { (*slot).item() }
            });
            let target_desktop_item = match target_item {
                // SAFETY: kind checked above; the icon lives in the runtime tree.
                Some(item) if unsafe { (*item).kind() } == ItemKind::DesktopIcon => {
                    let icon = unsafe { &*(item as *mut crate::core::item::DesktopIcon) };
                    icon.desktop_item()
                }
                _ => std::ptr::null_mut(),
            };
            let external_dock_folder_popup_target = self.dock_folder_popup_open
                && target_item.is_some_and(|item| {
                    // SAFETY: the target item lives during the drop.
                    unsafe { (*item).container() }
                        .is_some_and(|container| self.is_dock_folder_popup_container(container))
                });
            let recycle_bin_target = !target_desktop_item.is_null()
                && unsafe { (*target_desktop_item).desktop_icon_clsid.clone() }
                    .eq_ignore_ascii_case(crate::constants::DESKTOP_ICON_CLSID_RECYCLE_BIN);
            let target_path = target_item.map_or_else(String::new, |item| {
                // SAFETY: the target item lives during the drop.
                unsafe { (*item).path() }
            });
            let target_attributes = if target_path.is_empty() {
                INVALID_FILE_ATTRIBUTES
            } else {
                let wide = wide_z(&target_path);
                // SAFETY: NUL-terminated path buffer.
                unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) }
            };

            if !drop_paths.is_empty() && recycle_bin_target {
                let steps = vec![ShellFileOperationStep {
                    function: FO_DELETE,
                    sources: drop_paths,
                    destination: String::new(),
                    flags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION).0 as u16,
                }];
                self.queue_shell_file_operation(
                    steps,
                    Some(Box::new(move |app, succeeded| {
                        if succeeded {
                            app.reload_items_with_layout(false);
                            if external_dock_folder_popup_target
                                && app.dock_folder_popup_open
                            {
                                app.refresh_dock_folder_popup();
                            }
                        }
                    })),
                );
                // SAFETY: `effect` was checked above.
                unsafe { *effect = DROPEFFECT_MOVE };
                self.end_drag_session();
                return HRESULT(0);
            }
            if !drop_paths.is_empty()
                && target_attributes != INVALID_FILE_ATTRIBUTES
                && (target_attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
            {
                // SAFETY: `effect` was checked above.
                let selected_effect = self.choose_drop_effect(key_state, unsafe { *effect });
                let action = drop_action_from_effect(selected_effect);
                let file_sources = Self::external_file_source_list(&drop_paths);
                if action == DropAction::Link {
                    let succeeded = self.materialize_files_to_folder(
                        &file_sources,
                        &target_path,
                        action,
                        None,
                    );
                    if succeeded {
                        self.reload_items_with_layout(false);
                        if external_dock_folder_popup_target && self.dock_folder_popup_open {
                            self.refresh_dock_folder_popup();
                        }
                    }
                } else {
                    self.materialize_files_to_folder(
                        &file_sources,
                        &target_path,
                        action,
                        Some(Box::new(move |app, succeeded| {
                            if succeeded {
                                app.reload_items_with_layout(false);
                                if external_dock_folder_popup_target
                                    && app.dock_folder_popup_open
                                {
                                    app.refresh_dock_folder_popup();
                                }
                            }
                        })),
                    );
                }
                // SAFETY: `effect` was checked above.
                unsafe { *effect = selected_effect };
                self.end_drag_session();
                return HRESULT(0);
            }

            let drop_target = target_item
                .and_then(|target_item| self.shell_drop_target_for_item(target_item));
            if let (Some(drop_target), Some(data_object)) = (drop_target, data_object) {
                let screen_point_l = POINTL {
                    x: point.x,
                    y: point.y,
                };
                // SAFETY: `effect` was checked above.
                let mut shell_effect = unsafe { *effect };
                // SAFETY: COM calls on the live drop target.
                unsafe {
                    let _ = drop_target.DragEnter(
                        data_object,
                        windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(key_state),
                        screen_point_l,
                        &mut shell_effect,
                    );
                    let _ = drop_target.DragOver(
                        windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(key_state),
                        screen_point_l,
                        &mut shell_effect,
                    );
                    let _ = drop_target.Drop(
                        data_object,
                        windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(key_state),
                        screen_point_l,
                        &mut shell_effect,
                    );
                }
                // SAFETY: `effect` was checked above.
                unsafe { *effect = shell_effect };
                self.end_drag_session();
                if external_dock_folder_popup_target && self.dock_folder_popup_open {
                    self.refresh_dock_folder_popup();
                }
                self.reload_items_with_layout(false);
                return HRESULT(0);
            }
        }

        if data_object.is_some()
            && self.dock_folder_popup_open
            && target_container
                .is_some_and(|container| self.is_dock_folder_popup_container(container))
            && self.drag_session.target_region() != HitRegion::Blocked
        {
            if !drop_paths.is_empty()
                && !self.dock_folder_popup_widget.source_folder_path.is_empty()
            {
                // SAFETY: `effect` was checked above.
                let selected_effect = self.choose_drop_effect(key_state, unsafe { *effect });
                let action = drop_action_from_effect(selected_effect);
                let folder_path = self.dock_folder_popup_widget.source_folder_path.clone();
                let file_sources = Self::external_file_source_list(&drop_paths);
                if action == DropAction::Link {
                    let succeeded = self.materialize_files_to_folder(
                        &file_sources,
                        &folder_path,
                        action,
                        None,
                    );
                    if succeeded {
                        self.reload_items_with_layout(false);
                        if self.dock_folder_popup_open {
                            self.refresh_dock_folder_popup();
                        }
                    }
                } else {
                    self.materialize_files_to_folder(
                        &file_sources,
                        &folder_path,
                        action,
                        Some(Box::new(|app, succeeded| {
                            if succeeded {
                                app.reload_items_with_layout(false);
                                if app.dock_folder_popup_open {
                                    app.refresh_dock_folder_popup();
                                }
                            }
                        })),
                    );
                }
                // SAFETY: `effect` was checked above.
                unsafe { *effect = selected_effect };
                self.end_drag_session();
                return HRESULT(0);
            }
            if self.dock_folder_popup_available {
                let folder_path = self.dock_folder_popup_widget.source_folder_path.clone();
                let wide = wide_z(&folder_path);
                let folder_item = unsafe {
                    SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
                };
                if let Ok(folder_item) = folder_item {
                    let folder_drop_target = unsafe {
                        folder_item.BindToHandler::<_, IDropTarget>(None, &BHID_SFUIObject)
                    };
                    if let (Ok(folder_drop_target), Some(data_object)) =
                        (folder_drop_target, data_object)
                    {
                        // SAFETY: `effect` was checked above.
                        let mut shell_effect = unsafe { *effect };
                        let screen_point_l = point;
                        let mut dropped = false;
                        // SAFETY: COM calls on the live folder drop target.
                        unsafe {
                            if folder_drop_target
                                .DragEnter(
                                    data_object,
                                    windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(
                                        key_state,
                                    ),
                                    screen_point_l,
                                    &mut shell_effect,
                                )
                                .is_ok()
                            {
                                let _ = folder_drop_target.DragOver(
                                    windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(
                                        key_state,
                                    ),
                                    screen_point_l,
                                    &mut shell_effect,
                                );
                                let _ = folder_drop_target.Drop(
                                    data_object,
                                    windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(
                                        key_state,
                                    ),
                                    screen_point_l,
                                    &mut shell_effect,
                                );
                                *effect = shell_effect;
                                dropped = true;
                            }
                        }
                        if dropped {
                            self.end_drag_session();
                            if self.dock_folder_popup_open {
                                self.refresh_dock_folder_popup();
                            }
                            return HRESULT(0);
                        }
                    }
                }
            }
        }

        if data_object.is_some() && !drop_paths.is_empty() {
            let external_items: Vec<ExternalFileItem> = drop_paths
                .iter()
                .map(|path| ExternalFileItem::new(path))
                .collect();
            let source_items: Vec<*mut dyn Item> = external_items
                .iter()
                .map(|item| item as *const ExternalFileItem as *const dyn Item as *mut dyn Item)
                .collect();

            let mods = ole_key_mods(key_state);
            let source_list = self.build_drag_source_list_full(
                &source_items,
                crate::app::app_host::null_container_ptr(),
            );
            let target = target_container.unwrap_or(self.desktop_grid_ptr);
            let target_region = if self.drag_session.target_region() != HitRegion::None {
                self.drag_session.target_region()
            } else {
                HitRegion::Empty
            };
            let target_slot = if target_container.is_some() {
                self.drag_session.target_slot()
            } else {
                None
            };

            let dock_target = target_container.and_then(|container| {
                if self
                    .dock_container_ptrs
                    .iter()
                    .any(|dock| !dock.is_null() && std::ptr::eq(*dock, container))
                {
                    Some(container as *mut crate::core::dock::DockContainer)
                } else {
                    None
                }
            });
            if let Some(dock) = dock_target {
                if self.drag_session.target_region() != HitRegion::Handoff {
                    // SAFETY: the dock container is owned by the runtime tree.
                    let dock = unsafe { &*dock };
                    if !dock.has_capacity(source_items.len()) {
                        // SAFETY: standard warning beep.
                        let _ = unsafe { MessageBeep(MB_ICONWARNING) };
                        // SAFETY: `effect` is a valid out-parameter.
                        unsafe { *effect = DROPEFFECT_NONE };
                        self.end_drag_session();
                        return HRESULT(0);
                    }

                    // SAFETY: `effect` is a valid out-parameter.
                    let mapping_effect =
                        crate::dock_drop_rules::choose_external_mapping_effect(
                            unsafe { *effect }.0,
                        );
                    if mapping_effect == DROPEFFECT_NONE.0 {
                        // SAFETY: `effect` is a valid out-parameter.
                        unsafe { *effect = DROPEFFECT_NONE };
                        self.end_drag_session();
                        return HRESULT(0);
                    }

                    let insert_index = dock.get_drop_insert_index(
                        self.drag_session.target_slot().unwrap_or(std::ptr::null_mut()),
                        target_region,
                    );
                    let existing_keys = self.snapshot_desktop_keys();
                    let mut desktop_preview = self.build_drop_preview_list_full(
                        &source_list,
                        self.desktop_grid_ptr,
                        None,
                        HitRegion::Empty,
                        mods,
                        client_point,
                    );
                    desktop_preview.action = crate::dock_drop_rules::external_mapping_action();
                    let completion: crate::app::app_shell_file_operation::ShellFileCompletion =
                        Box::new(move |app, succeeded| {
                            if !succeeded {
                                return;
                            }
                            let new_keys = app.new_desktop_keys_since(&existing_keys);
                            app.add_external_items_to_dock(&new_keys, insert_index);
                            app.save_layout_slots();
                            app.rebuild_containers_and_items();
                            app.layout_items();
                            if !app.hwnd.0.is_null() {
                                // SAFETY: plain invalidation of the overlay window.
                                unsafe {
                                    let _ = InvalidateRect(Some(app.hwnd), None, false);
                                }
                            }
                        });
                    let executed =
                        self.execute_drop_pipeline_full(&source_list, &desktop_preview, Some(completion));
                    if executed {
                        self.end_drag_session();
                        if !self.hwnd.0.is_null() {
                            // SAFETY: plain invalidation of the overlay window.
                            unsafe {
                                let _ = InvalidateRect(Some(self.hwnd), None, false);
                            }
                        }
                        // SAFETY: `effect` is a valid out-parameter.
                        unsafe { *effect = DROPEFFECT(mapping_effect) };
                        return HRESULT(0);
                    }
                }
            }

            let mut preview = self.build_drop_preview_list_full(
                &source_list,
                target,
                target_slot,
                target_region,
                mods,
                client_point,
            );
            let external_popup_target = self.dock_folder_popup_open
                && self.is_dock_folder_popup_container(target);
            if external_popup_target {
                // SAFETY: `effect` was checked above.
                let current_effect = unsafe { *effect };
                preview.action = if (current_effect.0 & DROPEFFECT_MOVE.0) != 0 {
                    DropAction::Move
                } else if (current_effect.0 & DROPEFFECT_LINK.0) != 0 {
                    DropAction::Link
                } else {
                    DropAction::Copy
                };
            }
            let executed = self.execute_drop_pipeline_full(&source_list, &preview, None);
            if executed {
                if external_popup_target && self.dock_folder_popup_open {
                    self.refresh_dock_folder_popup();
                }
                self.save_layout_slots();
                self.end_drag_session();
                self.rebuild_containers_and_items();
                self.invalidate_after_drop(false);
                // SAFETY: `effect` was checked above.
                let current_effect = unsafe { *effect };
                // SAFETY: `effect` was checked above.
                unsafe { *effect = self.choose_drop_effect(key_state, current_effect) };
                return HRESULT(0);
            }
        }

        // SAFETY: `effect` was checked above.
        unsafe { *effect = DROPEFFECT_NONE };
        self.end_drag_session();
        HRESULT(0)
    }

    /// Legacy `HandleOleQueryContinueDrag`.
    pub(crate) fn handle_ole_query_continue_drag(
        &self,
        escape_pressed: BOOL,
        key_state: u32,
    ) -> HRESULT {
        if escape_pressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if key_state & (MK_LBUTTON | MK_RBUTTON) == 0 {
            return DRAGDROP_S_DROP;
        }
        HRESULT(0)
    }

    /// Legacy `HandleOleGiveFeedback`.
    pub(crate) fn handle_ole_give_feedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }

    /// Builds a source list for paths dragged in from another application.
    fn external_file_source_list(paths: &[String]) -> DragSourceList {
        let mut list = DragSourceList {
            has_external_files: true,
            ..Default::default()
        };
        for path in paths {
            let mut entry = DragSourceEntry::new();
            entry.kind = DropSourceKind::ExternalFile;
            entry.source_index = list.entries.len();
            entry.file_path = path.clone();
            entry.display_name = path
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(path)
                .to_owned();
            list.entries.push(entry);
        }
        list
    }

    /// Shell `IDropTarget` for a desktop icon child or any path-named item.
    pub(crate) fn shell_drop_target_for_item(&self, target_item: *mut dyn Item) -> Option<IDropTarget> {
        if target_item.is_null() {
            return None;
        }
        // SAFETY: the target item lives in the runtime tree during the drop.
        unsafe {
            if (*target_item).kind() == ItemKind::DesktopIcon {
                let icon = &*(target_item as *mut crate::core::item::DesktopIcon);
                let desktop_item = icon.desktop_item();
                if !desktop_item.is_null() {
                    let child = (*desktop_item).child_pidl.get();
                    if !child.is_null() {
                        if let Some(folder) = &self.desktop_folder {
                            let pidls = [child.cast_const()];
                            if let Ok(drop_target) = folder
                                .GetUIObjectOf::<IDropTarget>(self.hwnd, &pidls, None)
                            {
                                return Some(drop_target);
                            }
                        }
                    }
                }
            }
            let path = (*target_item).path();
            if !path.is_empty() {
                let wide = wide_z(&path);
                if let Ok(shell_item) =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
                {
                    if let Ok(drop_target) =
                        shell_item.BindToHandler::<_, IDropTarget>(None, &BHID_SFUIObject)
                    {
                        return Some(drop_target);
                    }
                }
            }
        }
        None
    }
}
