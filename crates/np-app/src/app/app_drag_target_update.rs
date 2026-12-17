//! Port of legacy `src/app/app_drag_target_update.cpp`.
//!
//! Drag-target resolution, popup hit testing, page-navigation dwell and drag
//! source rebinding.

use std::collections::HashSet;

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
};

use crate::app::desktop_app::DesktopApp;
use crate::core::container::{Container, ContainerPtr};
use crate::core::desktop::DesktopHost;
use crate::core::drag_target_resolver::DragTargetResolver;
use crate::core::drop_model::{MK_ALT, MK_CONTROL, MK_SHIFT};
use crate::core::item::{Item, ItemPtr};
use crate::core::slot::{HitRegion, Slot};
use crate::popup_drag_rules::{
    can_handoff_to_item, handoff_activation_bounds, handoff_indicator_bounds,
};
use crate::widgets::widget_base::WidgetInstance;

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

/// Legacy `IntersectRect`: `None` when the rectangles do not overlap.
fn intersect_rect(a: &RECT, b: &RECT) -> Option<RECT> {
    let rect = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    if rect.right <= rect.left || rect.bottom <= rect.top {
        None
    } else {
        Some(rect)
    }
}

/// Legacy `currentMods` computation (`MK_CONTROL`/`MK_ALT`/`MK_SHIFT`).
#[must_use]
pub(crate) fn current_drag_mods() -> i32 {
    let mut mods = 0;
    // SAFETY: plain key-state queries.
    unsafe {
        if (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
            mods |= MK_CONTROL;
        }
        if (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
            mods |= MK_ALT;
        }
        if (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 {
            mods |= MK_SHIFT;
        }
    }
    mods
}

impl DesktopApp {
    /// Legacy `RefreshDragTargetAt`.
    pub(crate) fn refresh_drag_target_at(&mut self, client_point: POINT, mods: i32) {
        if !self.drag_session.is_active() {
            return;
        }

        self.drag_session.update_point(client_point);
        self.popup_drag_target_slot = None;

        let suppress_desktop_widget_targets = self.suppress_desktop_widget_drag_targets();
        let grouped_entry_drag = self.drag_session.source_list().has_collection_group_entries
            || self.drag_session.source_list().has_file_group_entries;
        let popup_hit = if !suppress_desktop_widget_targets && !grouped_entry_drag {
            self.hit_test_popup_for_drag(client_point)
        } else {
            None
        };

        let (target_container, target_slot, target_region) = match popup_hit {
            Some(hit) => hit,
            None => self.resolve_internal_drag_target(client_point),
        };

        self.drag_session.update_target(
            if target_container.is_null() {
                None
            } else {
                Some(target_container)
            },
            target_slot,
            target_region,
        );

        let mut hint = self.get_dock_drag_out_removal_hint(client_point);
        if hint.is_empty() && !target_container.is_null() && target_region != HitRegion::None {
            let origin = self.drag_session.source();
            // SAFETY: identical slice layout; only the trait-object lifetime is
            // shortened to this call's borrow.
            let source_items: &[*mut dyn Item] =
                unsafe { std::mem::transmute(self.drag_session.items()) };
            // SAFETY: the target container lives during the drag session.
            hint = unsafe {
                (*target_container).drag_hint(
                    target_slot.unwrap_or(std::ptr::null_mut()),
                    target_region,
                    source_items,
                    origin,
                    mods,
                )
            };
        }
        self.show_drag_hint_window(client_point, &hint);
        self.invalidate_floating_dock_window(true);
    }

    /// Resolves the topmost internal target honouring the hidden-desktop and
    /// suppressed-widget filters used by the drag path.
    pub(crate) fn resolve_internal_drag_target(
        &self,
        point: POINT,
    ) -> (ContainerPtr, Option<*mut Slot>, HitRegion) {
        let suppress_desktop_widget_targets = self.suppress_desktop_widget_drag_targets();
        let desktop_icons_hidden = self.desktop_icons_hidden;
        let desktop_grid_addr = (self.desktop_grid_ptr as *mut ()) as usize;
        let widget_addrs: HashSet<usize> = self
            .container_widget_data
            .keys()
            .copied()
            .collect();

        let ptrs: Vec<ContainerPtr> = self.container_hit_test_ptrs();
        let mut allowed: HashSet<usize> = HashSet::new();
        for &ptr in &ptrs {
            let addr = (ptr as *mut ()) as usize;
            if desktop_icons_hidden && !self.is_retained_container(ptr) {
                continue;
            }
            if suppress_desktop_widget_targets && (addr == desktop_grid_addr || widget_addrs.contains(&addr)) {
                continue;
            }
            allowed.insert(addr);
        }

        let resolution = DragTargetResolver::resolve_internal(
            &ptrs,
            point,
            self.drag_session.source_list(),
            Some(&|candidate: &dyn Container| {
                let addr = candidate as *const dyn Container as *const () as usize;
                allowed.contains(&addr)
            }),
        );
        (
            resolution
                .container
                .unwrap_or_else(crate::app::app_host::null_container_ptr),
            resolution.slot,
            resolution.region,
        )
    }

    /// Legacy `HitTestPopupForDrag`. Returns the popup target when the pointer
    /// is over the interactive collection popup.
    pub(crate) fn hit_test_popup_for_drag(
        &mut self,
        client: POINT,
    ) -> Option<(ContainerPtr, Option<*mut Slot>, HitRegion)> {
        if !self.is_collection_popup_interactive() {
            return None;
        }
        if self.desktop_icons_hidden && !self.is_open_popup_retained() {
            return None;
        }

        if self.dock_folder_popup_open && !self.dock_folder_popup_container_ptr.is_null() {
            let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
            if !pt_in_rect(&popup, client) {
                return None;
            }
            let popup_container = self.dock_folder_popup_container_ptr;
            let source_paths = self.drag_session.source_list().file_paths();
            if self.is_self_contained_folder_drop(
                &source_paths,
                &self.dock_folder_popup_widget.source_folder_path,
            ) {
                return Some((popup_container, None, HitRegion::Blocked));
            }
            let content = Self::get_collection_popup_content_rect(popup);
            if !pt_in_rect(&content, client) {
                return Some((popup_container, None, HitRegion::None));
            }
            let entry_count = self.dock_folder_popup_widget.folder_entries.len();
            if entry_count == 0 {
                let virtual_item = self.get_collection_popup_item_rect(popup, 0);
                let visible_item = intersect_rect(&virtual_item, &content).unwrap_or(content);
                let slot = self.store_popup_drag_target_slot(
                    popup_container,
                    visible_item,
                    0,
                    None,
                );
                return Some((popup_container, Some(slot), HitRegion::SortBefore));
            }
            for i in 0..entry_count {
                let item_rect = self.get_collection_popup_item_rect(popup, i);
                let Some(clipped) = intersect_rect(&item_rect, &content) else {
                    continue;
                };
                if !pt_in_rect(&clipped, client) {
                    continue;
                }
                let entry_selected = self.dock_folder_popup_widget.folder_entries[i].selected;
                if can_handoff_to_item(true, entry_selected) {
                    let icon_rect = self.get_item_icon_rect(item_rect);
                    if pt_in_rect(&handoff_activation_bounds(icon_rect), client) {
                        let handoff_item = self
                            .dock_folder_popup_container
                            .as_ref()
                            .and_then(|container| container.member_item(i));
                        if let Some(handoff_item) = handoff_item {
                            let slot = self.store_popup_drag_target_slot(
                                popup_container,
                                handoff_indicator_bounds(item_rect),
                                i,
                                Some(handoff_item),
                            );
                            return Some((popup_container, Some(slot), HitRegion::Handoff));
                        }
                        continue;
                    }
                }
                let region = if client.x < item_rect.left + (item_rect.right - item_rect.left) / 2
                {
                    HitRegion::SortBefore
                } else {
                    HitRegion::SortAfter
                };
                let slot =
                    self.store_popup_drag_target_slot(popup_container, item_rect, i, None);
                return Some((popup_container, Some(slot), region));
            }
            let mut best_distance_squared = i64::MAX;
            let mut nearest_index = 0usize;
            let mut nearest_bounds = RECT::default();
            let mut nearest_region = HitRegion::SortAfter;
            for i in 0..entry_count {
                let item_rect = self.get_collection_popup_item_rect(popup, i);
                let Some(clipped) = intersect_rect(&item_rect, &content) else {
                    continue;
                };
                let edge_xs = [
                    item_rect.left - crate::constants::COLLECTION_POPUP_GAP_X / 2,
                    item_rect.right + crate::constants::COLLECTION_POPUP_GAP_X / 2,
                ];
                let edge_regions = [HitRegion::SortBefore, HitRegion::SortAfter];
                for edge in 0..2 {
                    let dx = i64::from(client.x) - i64::from(edge_xs[edge]);
                    let dy = if client.y < clipped.top {
                        i64::from(clipped.top) - i64::from(client.y)
                    } else if client.y >= clipped.bottom {
                        i64::from(client.y) - i64::from(clipped.bottom) + 1
                    } else {
                        0
                    };
                    let distance_squared = dx * dx + dy * dy;
                    if distance_squared >= best_distance_squared {
                        continue;
                    }
                    best_distance_squared = distance_squared;
                    nearest_index = i;
                    nearest_bounds = item_rect;
                    nearest_region = edge_regions[edge];
                }
            }
            if best_distance_squared == i64::MAX {
                return Some((popup_container, None, HitRegion::None));
            }
            let slot = self.store_popup_drag_target_slot(
                popup_container,
                nearest_bounds,
                nearest_index,
                None,
            );
            return Some((popup_container, Some(slot), nearest_region));
        }

        if self.popup_widget_index >= self.widgets.len() {
            return None;
        }

        let popup = self.get_collection_popup_rect(&self.widgets[self.popup_widget_index]);
        if !pt_in_rect(&popup, client) {
            return None;
        }

        let data_ptr: *mut crate::types::DesktopWidget =
            &self.widgets[self.popup_widget_index] as *const crate::types::DesktopWidget
                as *mut crate::types::DesktopWidget;
        let popup_container = self.widget_container_ptrs.iter().copied().find(|&container| {
            self.container_widget_data
                .get(&((container as *mut ()) as usize))
                .is_some_and(|&data| std::ptr::addr_eq(data, data_ptr))
        });
        let popup_container = popup_container?;

        let popup_keys = Self::get_popup_item_keys(&self.widgets[self.popup_widget_index]);
        let content = Self::get_collection_popup_content_rect(popup);
        if !pt_in_rect(&content, client) {
            return Some((popup_container, None, HitRegion::None));
        }

        let mut slot_index = 0usize;
        let mut slot_bounds = content;
        let mut region = HitRegion::Empty;
        let mut handoff_item: Option<*mut dyn Item> = None;

        if popup_keys.is_empty() {
            let virtual_item = self.get_collection_popup_item_rect(popup, 0);
            let visible_item = intersect_rect(&virtual_item, &content).unwrap_or(content);
            let slot = self.store_popup_drag_target_slot(popup_container, visible_item, 0, None);
            return Some((popup_container, Some(slot), HitRegion::SortBefore));
        }

        for (i, key) in popup_keys.iter().enumerate() {
            let item_rect = self.get_collection_popup_item_rect(popup, i);
            let Some(clipped) = intersect_rect(&item_rect, &content) else {
                continue;
            };
            if !pt_in_rect(&clipped, client) {
                continue;
            }

            let item_index = self.find_item_index_by_key(key);
            if can_handoff_to_item(
                item_index.is_some(),
                item_index.is_some_and(|index| self.items[index].selected),
            ) {
                let icon_rect = self.get_item_icon_rect(item_rect);
                if pt_in_rect(&handoff_activation_bounds(icon_rect), client) {
                    region = HitRegion::Handoff;
                    handoff_item = self.member_item_for_widget_index(self.popup_widget_index, i);
                    // Keep the icon-sized activation area, but present the same
                    // full-cell handoff feedback used by desktop widgets.
                    slot_bounds = handoff_indicator_bounds(item_rect);
                }
            }

            slot_index = i;
            if region != HitRegion::Handoff {
                slot_bounds = item_rect;
                region = if client.x < item_rect.left + (item_rect.right - item_rect.left) / 2 {
                    HitRegion::SortBefore
                } else {
                    HitRegion::SortAfter
                };
            }
            let slot =
                self.store_popup_drag_target_slot(popup_container, slot_bounds, slot_index, handoff_item);
            return Some((popup_container, Some(slot), region));
        }

        let mut best_distance_squared = i64::MAX;
        for (i, _key) in popup_keys.iter().enumerate() {
            let item_rect = self.get_collection_popup_item_rect(popup, i);
            let Some(clipped) = intersect_rect(&item_rect, &content) else {
                continue;
            };

            let edge_xs = [
                item_rect.left - crate::constants::COLLECTION_POPUP_GAP_X / 2,
                item_rect.right + crate::constants::COLLECTION_POPUP_GAP_X / 2,
            ];
            let edge_regions = [HitRegion::SortBefore, HitRegion::SortAfter];
            for edge in 0..2 {
                let dx = i64::from(client.x) - i64::from(edge_xs[edge]);
                let dy = if client.y < clipped.top {
                    i64::from(clipped.top) - i64::from(client.y)
                } else if client.y >= clipped.bottom {
                    i64::from(client.y) - i64::from(clipped.bottom) + 1
                } else {
                    0
                };
                let distance_squared = dx * dx + dy * dy;
                if distance_squared >= best_distance_squared {
                    continue;
                }
                best_distance_squared = distance_squared;
                slot_index = i;
                slot_bounds = item_rect;
                region = edge_regions[edge];
            }
        }

        if best_distance_squared == i64::MAX {
            return Some((popup_container, None, HitRegion::None));
        }

        let slot = self.store_popup_drag_target_slot(popup_container, slot_bounds, slot_index, None);
        Some((popup_container, Some(slot), region))
    }

    /// Stores the popup-owned drag slot, replacing the previous one. The raw
    /// pointer stays stable until the next refresh, mirroring the legacy
    /// `popupDragTargetSlot_` lifetime.
    fn store_popup_drag_target_slot(
        &mut self,
        container: ContainerPtr,
        bounds: RECT,
        index: usize,
        item: Option<*mut dyn Item>,
    ) -> *mut Slot {
        let mut slot = Box::new(Slot::new(Some(container), bounds, index));
        slot.set_item(item);
        let ptr = &mut *slot as *mut Slot;
        self.popup_drag_target_slot = Some(slot);
        ptr
    }

    /// Legacy `WidgetContainer::GetMemberItem` via the owning widget instance.
    fn member_item_for_widget_index(&self, widget_index: usize, index: usize) -> Option<ItemPtr> {
        let instance_index = self.widget_instance_index_for_data(widget_index)?;
        match &*self.widget_instances[instance_index] {
            WidgetInstance::Collection(widget) => widget.member_item(index),
            WidgetInstance::CollectionGroup(widget) => widget.member_item(index),
            WidgetInstance::FileGroup(widget) => widget.member_item(index),
            WidgetInstance::FileCategories(widget) => widget.member_item(index),
            WidgetInstance::FolderMapping(widget) => widget.member_item(index),
            WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => None,
        }
    }

    /// Legacy `RebindDragSourceAfterRebuild`.
    pub(crate) fn rebind_drag_source_after_rebuild(&mut self) {
        if !self.drag_session.is_active() {
            return;
        }

        let old_source_list = self.drag_session.source_list().clone();
        // External OLE drags do not have an internal source. Keep the session
        // active with empty source bindings; the next DragOver rebuilds target.
        if old_source_list.is_empty() {
            return;
        }

        let mut source: Option<ContainerPtr> = None;
        let mut source_file_group_instance: Option<usize> = None;

        if old_source_list.has_origin_widget {
            for &container in &self.widget_container_ptrs {
                let Some(&data) =
                    self.container_widget_data.get(&((container as *mut ()) as usize))
                else {
                    continue;
                };
                // SAFETY: widget data outlives the runtime tree.
                if unsafe { (*data).id.clone() } == old_source_list.origin_widget_id {
                    source = Some(container);
                    break;
                }
            }

            if let Some(file_group_index) =
                self.find_file_group_index_for_child(&old_source_list.origin_widget_id)
            {
                if file_group_index < self.widgets.len() {
                    if let Some(instance_index) =
                        self.widget_instance_index_for_data(file_group_index)
                    {
                        if let WidgetInstance::FileGroup(group) =
                            &*self.widget_instances[instance_index]
                        {
                            if let Some(group_source) =
                                group.get_source_container_by_id(&old_source_list.origin_widget_id)
                            {
                                // SAFETY: the hosted source lives in the group cache.
                                source = Some(unsafe { (*group_source).container_ptr() });
                                source_file_group_instance = Some(instance_index);
                            }
                        }
                    }
                }
            }
        } else {
            source = Some(self.desktop_grid_ptr);
        }

        let Some(source) = source else {
            self.end_drag_session();
            return;
        };

        let rebound_items: Vec<ItemPtr> = if let Some(instance_index) = source_file_group_instance {
            match &*self.widget_instances[instance_index] {
                WidgetInstance::FileGroup(group) => group
                    .hosted_selected_items_for_source(&old_source_list.origin_widget_id)
                    .into_iter()
                    .map(|item| {
                        // SAFETY: item pointers outlive the drag session.
                        unsafe { std::mem::transmute::<*mut dyn Item, ItemPtr>(item) }
                    })
                    .collect(),
                _ => Vec::new(),
            }
        } else {
            // SAFETY: the source container lives in the app-owned runtime tree.
            unsafe { (*source).selected_items() }
                .into_iter()
                .map(|item| {
                    // SAFETY: item pointers outlive the drag session.
                    unsafe { std::mem::transmute::<*mut dyn Item, ItemPtr>(item) }
                })
                .collect()
        };

        // A Collection/FolderMapping on a replaced page materializes drag items
        // from visible slots only; restore just the recorded members.
        let widget_index_for_source = self
            .widget_container_ptrs
            .iter()
            .position(|&container| std::ptr::addr_eq(container, source));
        let mut resolve_member = |member_index: usize| -> Option<ItemPtr> {
            widget_index_for_source
                .and_then(|index| self.member_item_for_widget_index(index, member_index))
        };
        let rebound_items = crate::core::drag_source_rebind::resolve_items_after_rebuild(
            rebound_items,
            &old_source_list,
            &mut resolve_member,
        );

        if rebound_items.is_empty() {
            self.end_drag_session();
            return;
        }
        let rebound_list = <Self as DesktopHost>::build_drag_source_list(
            self,
            &rebound_items,
            source,
        );
        self.drag_session
            .rebind_source(Some(source), rebound_items, rebound_list);
    }

    /// Legacy `UpdateDragPageNavigation`. Returns whether the drag session may
    /// continue after the page dwell.
    pub(crate) fn update_drag_page_navigation(&mut self, client_point: POINT) -> bool {
        self.last_mouse_point = client_point;
        if self.desktop_icons_hidden {
            self.nav_hover_side = 0;
            self.nav_auto_flip_dir = 0;
            self.nav_auto_flip_tick = 0;
            return self.drag_session.is_active();
        }
        if !self.drag_session.is_active() {
            self.nav_hover_side = 0;
            self.nav_auto_flip_dir = 0;
            self.nav_auto_flip_tick = 0;
            return false;
        }

        let (prev_rect, next_rect) = self.get_nav_button_rects();

        let mut nav_side = 0;
        let has_prev = self.page_offset > 0;
        let has_next = self.page_offset < self.max_page_offset();
        // Hover detection ignores hasPrev/hasNext so disabled buttons still
        // show their hover feedback.
        if pt_in_rect(&prev_rect, client_point) {
            nav_side = -1;
        } else if pt_in_rect(&next_rect, client_point) {
            nav_side = 1;
        }
        self.nav_hover_side = nav_side;

        // Auto flip only fires in an operable direction.
        let nav_enabled = (nav_side == -1 && has_prev) || (nav_side == 1 && has_next);
        if nav_side == 0 || !nav_enabled {
            self.nav_auto_flip_dir = 0;
            self.nav_auto_flip_tick = 0;
            return true;
        }

        // SAFETY: reads the system tick counter.
        let now = unsafe { GetTickCount() };
        if self.nav_auto_flip_dir != nav_side {
            self.nav_auto_flip_dir = nav_side;
            self.nav_auto_flip_tick = now;
            return true;
        }
        if now.wrapping_sub(self.nav_auto_flip_tick) <= 500 {
            return true;
        }

        let new_offset = self.next_non_empty_offset(self.page_offset, nav_side);
        if new_offset == self.page_offset {
            return true;
        }

        let has_internal_items = !self.drag_session.items().is_empty();
        let grouped_entry_drag = self.drag_session.source_list().has_collection_group_entries
            || self.drag_session.source_list().has_file_group_entries;
        let old_group_origin = POINT {
            x: self.drag_group_origin_x,
            y: self.drag_group_origin_y,
        };
        self.page_offset = new_offset;
        self.apply_page_mapping();
        if has_internal_items && !grouped_entry_drag {
            self.migrate_selected_items_to_last_monitor_page();
        }
        self.layout_items();

        self.nav_auto_flip_tick = now;
        if !self.drag_session.is_active()
            || (has_internal_items && self.drag_session.items().is_empty())
        {
            self.mouse_down_hit = None;
            self.mouse_down = false;
            return false;
        }

        self.invalidate_drag_static_scene();
        if has_internal_items && !grouped_entry_drag {
            self.update_drag_group_origin();
            self.drag_session.adjust_for_group_origin_change(
                old_group_origin,
                POINT {
                    x: self.drag_group_origin_x,
                    y: self.drag_group_origin_y,
                },
            );
        }
        *self.cached_drop_preview.borrow_mut() =
            crate::app::app_drop_render::DropPreviewCache::default();
        self.save_layout_slots();
        true
    }
}
