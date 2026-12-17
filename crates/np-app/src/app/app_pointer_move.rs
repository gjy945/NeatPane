//! Port of the legacy `src/app/app_pointer_move.cpp`: desktop, widget, drag,
//! marquee, popup and OLE pointer tracking.

use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_LBUTTON,
};

use crate::app::desktop_app::{DesktopApp, WidgetAction};
use crate::core::desktop::DesktopHost;
use crate::core::item::Item;
use crate::widgets::widget_base::WidgetHit;
use crate::shell_file_operation_worker::ShellFileOperationStep;

fn point_from_lparam(lp: LPARAM) -> POINT {
    POINT {
        x: (lp.0 & 0xFFFF) as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    }
}

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `OnMouseMove`.
    pub(crate) unsafe fn on_mouse_move(&mut self, _wp: windows::Win32::Foundation::WPARAM, lp: LPARAM) {
        let _ = VK_LBUTTON;
        if !self.hwnd.0.is_null() {
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: registers a leave notification for the overlay window.
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
        }

        let current = point_from_lparam(lp);
        let old_mouse = self.last_mouse_point;
        self.last_mouse_point = current;
        self.update_system_taskbar_reveal_guard();
        self.update_dock_window_preview(current);
        self.update_collection_popup_dwell(current);
        self.update_collection_group_tab_dwell(current);

        if self.lua_widget_panel_mouse_down
            && !self.lua_widget_panel_request.widget_id.is_empty()
        {
            let widget_id = self.lua_widget_panel_request.widget_id.clone();
            let content = self.get_lua_widget_panel_content_rect();
            let local_x = current.x - content.left;
            let local_y = current.y - content.top;
            if let Some(engine) = self.widget_engine.as_mut() {
                let handled =
                    engine.handle_host_input_pointer_move(&widget_id, local_x, local_y);
                if !handled && pt_in_rect(&content, current) {
                    engine.invoke_mouse_event(
                        &widget_id,
                        "onPanelMouseMove",
                        local_x,
                        local_y,
                        1,
                        0,
                    );
                }
            }
            // SAFETY: parks the IME at the host input position.
            unsafe { self.update_host_input_ime_position() };
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
            return;
        }

        // Legacy: drag-select inside a focused widget search box.
        for instance in &mut self.widget_instances {
            let search_rect =
                crate::app::app_pointer_context::widget_instance_search_box_rect(instance);
            let Some(searchable) =
                crate::app::app_pointer_context::widget_instance_scrolling_mut(instance)
            else {
                continue;
            };
            if !searchable.is_search_pointer_selecting() {
                continue;
            }
            searchable.update_search_pointer_selection(current, search_rect);
            // SAFETY: parks the IME at the host input position.
            unsafe { self.update_host_input_ime_position() };
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
            self.present_desktop_pointer_update();
            return;
        }

        if !self.drag_session.is_active()
            && self.widget_action == WidgetAction::None
            && self.mouse_down_widget_index < self.widgets.len()
            && self.widgets[self.mouse_down_widget_index].widget_type
                == crate::types::DesktopWidgetType::LuaScript
        {
            let widget_index = self.mouse_down_widget_index;
            let widget = self.widgets[widget_index].clone();
            let frame = self.get_standalone_widget_frame_rect(&widget);
            let hit = self.hit_test_standalone_widget(widget_index, current);
            if let Some(engine) = self.widget_engine.as_mut() {
                engine.ensure_widget_loaded(&widget.id, &widget.package_id);
            }
            let handled = self.widget_engine.as_mut().is_some_and(|engine| {
                engine.handle_host_input_pointer_move(
                    &widget.id,
                    current.x - frame.left,
                    current.y - frame.top,
                )
            });
            if handled {
                // SAFETY: parks the IME at the host input position.
                unsafe { self.update_host_input_ime_position() };
            }
            if !handled && hit == WidgetHit::Content {
                if let Some(engine) = self.widget_engine.as_mut() {
                    // SAFETY: plain key-state query.
                    let button = if unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16
                        & 0x8000
                        != 0
                    {
                        1
                    } else {
                        0
                    };
                    engine.invoke_mouse_event(
                        &widget.id,
                        "onMouseMove",
                        current.x - frame.left,
                        current.y - frame.top,
                        button,
                        0,
                    );
                }
            }
            // Lua content owns the pointer interaction; no marquee fallthrough.
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
            return;
        }

        // Drag start once a selected item is moved past the threshold.
        if !self.drag_session.is_active() && self.mouse_down && self.mouse_down_hit.is_some() {
            // SAFETY: the mouse-down hit points into the live runtime tree.
            let hit_pointer = self.mouse_down_hit.unwrap();
            let hit = unsafe { &mut *hit_pointer };
            let pressed_dock_without_selection = self.mouse_down_dock_entry_index != usize::MAX;
            if hit.is_selected() || pressed_dock_without_selection {
                let dock_item = self.mouse_down_dock_entry_index != usize::MAX;
                let threshold = if dock_item { 8 } else { 3 };
                if (current.x - self.mouse_down_point.x).abs() > threshold
                    || (current.y - self.mouse_down_point.y).abs() > threshold
                {
                    let source = self
                        .mouse_down_hit_container
                        .unwrap_or(crate::app::app_host::null_container_ptr());
                    let mut source_items: Vec<crate::core::item::ItemPtr> =
                        if !source.is_null() && self.is_dock_folder_popup_container(source) {
                            self.get_dock_folder_popup_selected_items()
                        } else if source.is_null() {
                            Vec::new()
                        } else {
                            // SAFETY: the source container lives in the runtime tree;
                            // every item outlives the drag session.
                            unsafe { (*source).selected_items() }
                                .into_iter()
                                .map(|item| unsafe {
                                    std::mem::transmute::<*mut dyn Item, crate::core::item::ItemPtr>(
                                        item,
                                    )
                                })
                                .collect()
                        };
                    if source_items.is_empty() && pressed_dock_without_selection {
                        source_items.push(unsafe {
                            std::mem::transmute::<*mut dyn Item, crate::core::item::ItemPtr>(
                                hit_pointer,
                            )
                        });
                    }
                    if source_items.is_empty() {
                        return;
                    }
                    let visual_bounds: Vec<RECT> = source_items
                        .iter()
                        .map(|item| {
                            // SAFETY: drag sources are live item pointers.
                            if item.is_null() {
                                RECT::default()
                            } else {
                                unsafe { (**item).bounds() }
                            }
                        })
                        .collect();
                    let origin = if source.is_null() { None } else { Some(source) };
                    let source_list = <Self as DesktopHost>::build_drag_source_list(
                        self,
                        &source_items,
                        origin.unwrap_or(crate::app::app_host::null_container_ptr()),
                    );
                    self.prepare_dock_backdrop_for_drag_transition();
                    self.drag_session.begin(
                        origin,
                        source_items.clone(),
                        source_list,
                        self.mouse_down_point,
                        current,
                    );
                    self.drag_session.set_visual_item_bounds(visual_bounds);
                    self.mouse_down_hit = None;
                    self.pending_ctrl_toggle_desktop_index = usize::MAX;
                    self.marquee_active = false;
                    self.marquee_widget_index = usize::MAX;
                    self.marquee_dock_folder_popup = false;
                    if !source.is_null()
                        && std::ptr::addr_eq(source, self.desktop_grid_ptr)
                    {
                        self.update_drag_group_origin();
                    } else {
                        let mut group_bounds = RECT::default();
                        let mut has_bounds = false;
                        for item in &source_items {
                            if item.is_null() {
                                continue;
                            }
                            // SAFETY: drag sources are live item pointers.
                            let bounds = unsafe { (**item).bounds() };
                            if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
                                continue;
                            }
                            group_bounds = if has_bounds {
                                RECT {
                                    left: group_bounds.left.min(bounds.left),
                                    top: group_bounds.top.min(bounds.top),
                                    right: group_bounds.right.max(bounds.right),
                                    bottom: group_bounds.bottom.max(bounds.bottom),
                                }
                            } else {
                                bounds
                            };
                            has_bounds = true;
                        }
                        if has_bounds {
                            self.drag_group_origin_x = group_bounds.left;
                            self.drag_group_origin_y = group_bounds.top;
                        }
                    }
                }
            }
        }

        // Pending widget gesture.
        if self.mouse_down
            && !self.drag_session.is_active()
            && matches!(
                self.widget_action,
                WidgetAction::PendingMove | WidgetAction::PendingResize
            )
            && self.mouse_down_widget_index < self.widgets.len()
            && ((current.x - self.mouse_down_point.x).abs() > 3
                || (current.y - self.mouse_down_point.y).abs() > 3)
        {
            self.widget_action = if self.widget_action == WidgetAction::PendingMove {
                WidgetAction::Move
            } else {
                WidgetAction::Resize
            };
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
        }

        // Widget resize preview.
        if self.widget_action == WidgetAction::Resize
            && self.mouse_down_widget_index < self.widgets.len()
        {
            let widget_index = self.mouse_down_widget_index;
            let page_id = self.widgets[widget_index].grid_cell.page_id.clone();
            if let Some(page) =
                crate::app::grid_geometry::find_grid_page(&self.grid_pages, &page_id).cloned()
            {
                let step_x = (page.cell_width + page.gap_x).max(1);
                let step_y = (page.cell_height + page.gap_y).max(1);
                let delta_columns = ((current.x - self.mouse_down_point.x) as f64 / step_x as f64)
                    .round() as i32;
                let delta_rows = ((current.y - self.mouse_down_point.y) as f64 / step_y as f64)
                    .round() as i32;
                let cell = self.widget_drag_original_cell.clone();
                let mut span = self.widget_drag_original_span;
                span.columns += delta_columns;
                span.rows += delta_rows;
                span = Self::clamp_widget_grid_span(
                    &self.widgets[widget_index],
                    span,
                    page.columns - cell.column,
                    page.rows - cell.row,
                );
                self.widget_preview_cell = cell;
                self.widget_preview_span = span;
            }
            self.show_drag_hint_window(current, &crate::l10n::tr("core.drag.resize_widget"));
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ =
                        windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
                }
            }
            return;
        }

        // Widget move preview and cross-page auto flip.
        if self.widget_action == WidgetAction::Move
            && self.mouse_down_widget_index < self.widgets.len()
        {
            let moving_type = self.widgets[self.mouse_down_widget_index].widget_type;
            let moving_payload = crate::core::slot_contract::payload_for_widget_type(moving_type);
            let moving_collection = crate::core::slot_contract::accepts_slot_drop(
                crate::core::slot_contract::SlotSurfaceKind::Desktop,
                moving_payload,
                crate::core::slot_contract::SlotSurfaceKind::CollectionGroup,
                crate::core::slot_contract::DragRelation::CrossSurface,
            );
            let moving_file_source = crate::core::slot_contract::accepts_slot_drop(
                crate::core::slot_contract::SlotSurfaceKind::Desktop,
                moving_payload,
                crate::core::slot_contract::SlotSurfaceKind::FileGroup,
                crate::core::slot_contract::DragRelation::CrossSurface,
            );
            let group_target = if moving_collection {
                self.hit_test_collection_group_index(current, self.mouse_down_widget_index)
            } else if moving_file_source {
                self.hit_test_file_group_index(current, self.mouse_down_widget_index)
            } else {
                usize::MAX
            };
            if group_target < self.widgets.len() {
                self.widget_collection_group_target_index = group_target;
                self.widget_collection_group_insert_index =
                    self.widgets[group_target].child_widget_ids.len();
                if let Some(instance_index) = self.widget_instance_index_for_data(group_target) {
                    match &mut *self.widget_instances[instance_index] {
                        crate::widgets::widget_base::WidgetInstance::CollectionGroup(group) => {
                            let over_tab = !group.category_id_at_point(current).is_empty();
                            if over_tab {
                                let container: &mut dyn crate::core::container::Container = group;
                                let (slot, region) = container.hit_test_drag(current);
                                self.widget_collection_group_insert_index = group
                                    .drop_insert_index(
                                        if slot.is_null() { None } else { Some(slot) },
                                        region,
                                    );
                            }
                        }
                        crate::widgets::widget_base::WidgetInstance::FileGroup(group) => {
                            let over_tab = !group.source_id_at_point(current).is_empty();
                            if over_tab {
                                let container: &mut dyn crate::core::container::Container = group;
                                let (slot, region) = container.hit_test_drag(current);
                                self.widget_collection_group_insert_index = group
                                    .drop_insert_index(
                                        if slot.is_null() { None } else { Some(slot) },
                                        region,
                                    );
                            }
                        }
                        _ => {}
                    }
                }
                self.widget_dock_target = false;
                self.widget_dock_target_container = 0;
                self.show_drag_hint_window(
                    current,
                    &crate::l10n::tr(if moving_collection {
                        "core.drag.move_collection_group"
                    } else {
                        "core.drag.move_file_group"
                    }),
                );
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
                return;
            }
            self.widget_collection_group_target_index = usize::MAX;
            self.widget_collection_group_insert_index = usize::MAX;

            let dock_container = self.get_dock_container_at_point(current);
            let can_dock = dock_container.is_some()
                && crate::core::slot_contract::accepts_slot_drop(
                    crate::core::slot_contract::SlotSurfaceKind::Desktop,
                    moving_payload,
                    crate::core::slot_contract::SlotSurfaceKind::Dock,
                    crate::core::slot_contract::DragRelation::CrossSurface,
                );
            if can_dock {
                self.widget_dock_target = true;
                self.widget_dock_target_container = dock_container
                    .and_then(|dock| {
                        self.dock_container_ptrs.iter().position(|&container| {
                            std::ptr::addr_eq(
                                container as *const (),
                                dock as *const (),
                            )
                        })
                    })
                    .unwrap_or(0);
                if let Some(dock) = dock_container {
                    // SAFETY: dock containers live in the runtime tree.
                    self.widget_dock_insert_index =
                        unsafe { (*dock).get_insert_index_at_point(current) };
                }
                self.show_drag_hint_window(current, &crate::l10n::tr("core.drag.move_collection_dock"));
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
                return;
            }
            self.widget_dock_target = false;
            self.widget_dock_target_container = 0;
            self.widget_dock_insert_index = 0;

            if self.max_page_offset() > 0 {
                let (prev_rect, next_rect) = self.get_nav_button_rects();
                let nav_side = if pt_in_rect(&prev_rect, current) {
                    -1
                } else if pt_in_rect(&next_rect, current) {
                    1
                } else {
                    0
                };
                self.nav_hover_side = nav_side;
                let has_prev = self.page_offset > 0;
                let has_next = self.page_offset < self.max_page_offset();
                let nav_enabled = (nav_side == -1 && has_prev) || (nav_side == 1 && has_next);
                if nav_side != 0 && nav_enabled {
                    // SAFETY: reads the system tick counter.
                    let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
                    if self.nav_auto_flip_dir != nav_side {
                        self.nav_auto_flip_dir = nav_side;
                        self.nav_auto_flip_tick = now;
                    } else if now.wrapping_sub(self.nav_auto_flip_tick) > 500 {
                        let new_offset = self.next_non_empty_offset(self.page_offset, nav_side);
                        if new_offset != self.page_offset {
                            let widget_index = self.mouse_down_widget_index;
                            let old_bounds = self.widgets[widget_index].bounds;
                            self.page_offset = new_offset;
                            self.apply_page_mapping();
                            self.layout_items();
                            let new_bounds = self.widgets[widget_index].bounds;
                            let dx = new_bounds.left - old_bounds.left;
                            let dy = new_bounds.top - old_bounds.top;
                            self.drag_group_origin_x += dx;
                            self.drag_group_origin_y += dy;
                            self.mouse_down_point.x += dx;
                            self.mouse_down_point.y += dy;
                            self.invalidate_drag_static_scene();
                            if !self.hwnd.0.is_null() {
                                // SAFETY: plain invalidation of the overlay window.
                                unsafe {
                                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                        Some(self.hwnd),
                                        None,
                                        true,
                                    );
                                }
                            }
                        }
                        self.nav_auto_flip_tick = now;
                    }
                } else {
                    self.nav_auto_flip_dir = 0;
                    self.nav_auto_flip_tick = 0;
                }
            } else {
                self.nav_hover_side = 0;
                self.nav_auto_flip_dir = 0;
                self.nav_auto_flip_tick = 0;
            }

            let adjusted = POINT {
                x: self.drag_group_origin_x + (current.x - self.mouse_down_point.x),
                y: self.drag_group_origin_y + (current.y - self.mouse_down_point.y),
            };
            let mut cell = self.cell_from_point_for_drag(adjusted);
            if !cell.page_id.is_empty() {
                if let Some(page) =
                    crate::app::grid_geometry::find_grid_page(&self.grid_pages, &cell.page_id)
                        .cloned()
                {
                    cell.column = cell.column.clamp(
                        0,
                        page.columns - self.widget_drag_original_span.columns,
                    );
                    cell.row = cell.row.clamp(
                        0,
                        page.rows - self.widget_drag_original_span.rows,
                    );
                }
                self.widget_preview_cell = cell;
            }
            self.show_drag_hint_window(current, &crate::l10n::tr("core.drag.move_widget"));
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ =
                        windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
                }
            }
            return;
        }

        // Active internal drag.
        if self.drag_session.is_active() && !self.drag_session.items().is_empty() {
            self.drag_session.update_point(current);
            let mods = crate::app::app_drag_target_update::current_drag_mods();
            self.drag_session.update_action_from_mods(mods, crate::core::drop_model::DropAction::Move);

            // Hand the drag to the system once the pointer leaves the desktop.
            if self.is_external_drop_window_at(current) {
                let source_items = self.drag_session.items().to_vec();
                let source_is_dock_folder_popup = self
                    .drag_session
                    .source()
                    .is_some_and(|origin| self.is_dock_folder_popup_container(origin));
                if let Some(data_object) = self.create_data_object_for_items(&source_items) {
                    let source_widget_data = self
                        .drag_session
                        .source()
                        .and_then(|source| self.widget_data_for_container(source));
                    self.hide_drag_hint_window();
                    // SAFETY: releases the capture held by the drag.
                    let _ = unsafe {
                        windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture()
                    };
                    self.mouse_down = false;
                    self.mouse_down_hit = None;
                    self.nav_hover_side = 0;
                    self.nav_auto_flip_dir = 0;
                    self.nav_auto_flip_tick = 0;

                    self.drag_drop_controller.begin_self_drag();
                    self.invalidate_after_drop(false);
                    if !self.hwnd.0.is_null() {
                        // SAFETY: synchronous repaint of the overlay window.
                        let _ = unsafe {
                            windows::Win32::Graphics::Gdi::UpdateWindow(self.hwnd)
                        };
                    }
                    let _ = self.flush_pending_composition_commit();
                    let ui_pump_started = !self.hwnd.0.is_null()
                        && unsafe {
                            windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd))
                                .as_bool()
                        }
                        && unsafe {
                            windows::Win32::UI::WindowsAndMessaging::SetTimer(
                                Some(self.hwnd),
                                crate::constants::OLE_DRAG_UI_PUMP_TIMER_ID,
                                crate::constants::OLE_DRAG_UI_PUMP_INTERVAL_MS,
                                None,
                            )
                        } != 0;

                    let mut ole_effect =
                        windows::Win32::System::Ole::DROPEFFECT_COPY
                            | windows::Win32::System::Ole::DROPEFFECT_MOVE
                            | windows::Win32::System::Ole::DROPEFFECT_LINK;
                    let drop_source = self.ole_drop_source();
                    let result = drop_source.map_or_else(
                        || windows::Win32::Foundation::E_OUTOFMEMORY,
                        |drop_source| {
                            // SAFETY: OLE drag loop over the app-owned adapter.
                            unsafe {
                                windows::Win32::System::Ole::DoDragDrop(
                                    &data_object,
                                    &drop_source,
                                    ole_effect,
                                    &mut ole_effect,
                                )
                            }
                        },
                    );
                    if ui_pump_started
                        && !self.hwnd.0.is_null()
                        && unsafe {
                            windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd))
                                .as_bool()
                        }
                    {
                        // SAFETY: kills the drag-owned pump timer.
                        unsafe {
                            let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                                Some(self.hwnd),
                                crate::constants::OLE_DRAG_UI_PUMP_TIMER_ID,
                            );
                        }
                    }
                    self.drag_drop_controller.end_self_drag();

                    let payload = crate::core::drop_model::DropPayload::from(&source_items);
                    if result == windows::Win32::Foundation::DRAGDROP_S_DROP
                        && ole_effect == windows::Win32::System::Ole::DROPEFFECT_MOVE
                        && !self.drag_drop_controller.self_drag_returned()
                        && payload.has_desktop_icons
                    {
                        for index in (0..self.items.len()).rev() {
                            if self.items[index].selected
                                && !self.items[index].desktop_icon_clsid.is_empty()
                            {
                                continue;
                            }
                            if !self.items[index].selected {
                                continue;
                            }
                            let mut path = [0u16; 260];
                            let pidl = self.items[index].absolute_pidl.get();
                            if pidl.is_null() {
                                continue;
                            }
                            // SAFETY: the PIDL belongs to the desktop item.
                            let copied = unsafe {
                                windows::Win32::UI::Shell::SHGetPathFromIDListW(
                                    pidl.cast_const(),
                                    &mut path,
                                )
                            };
                            if !copied.as_bool() {
                                continue;
                            }
                            let length =
                                path.iter().position(|unit| *unit == 0).unwrap_or(path.len());
                            let source_path = String::from_utf16_lossy(&path[..length]);
                            let steps = vec![ShellFileOperationStep {
                                function: windows::Win32::UI::Shell::FO_DELETE,
                                sources: vec![source_path],
                                destination: String::new(),
                                flags: (windows::Win32::UI::Shell::FOF_ALLOWUNDO
                                    | windows::Win32::UI::Shell::FOF_NOCONFIRMATION)
                                    .0 as u16,
                            }];
                            self.queue_shell_file_operation(
                                steps,
                                Some(Box::new(|app, succeeded| {
                                    if succeeded {
                                        app.reload_items_with_layout(false);
                                    }
                                })),
                            );
                        }
                        self.save_layout_slots();
                    }

                    if !self.drag_drop_controller.self_drag_returned() {
                        if let Some(data) = source_widget_data {
                            // SAFETY: widget data lives in the app-owned model.
                            if unsafe { (*data).widget_type }
                                == crate::types::DesktopWidgetType::FolderMapping
                            {
                                if let Some(widget_index) = self.widget_index_for_data_ptr(data) {
                                    self.refresh_folder_mapping_widget(widget_index);
                                }
                            }
                        }
                    }

                    if !self.drag_drop_controller.self_drag_returned() {
                        self.clear_selection();
                        self.end_drag_session();
                        self.reload_items_with_layout(true);
                        if source_is_dock_folder_popup && self.dock_folder_popup_open {
                            self.refresh_dock_folder_popup();
                        }
                    } else {
                        self.save_layout_slots();
                        self.clear_selection();
                        self.end_drag_session();
                        self.invalidate_after_drop(false);
                    }
                    return;
                }
            }

            if self.suppress_desktop_widget_drag_targets() {
                self.nav_hover_side = 0;
                self.nav_auto_flip_dir = 0;
                self.nav_auto_flip_tick = 0;
            } else if !self.update_drag_page_navigation(current) {
                return;
            }

            self.refresh_drag_target_at(current, mods);
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ =
                        windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                }
            }
            return;
        }

        // Desktop marquee.
        if self.mouse_down
            && self.mouse_down_hit.is_none()
            && ((current.x - self.mouse_down_point.x).abs() > 3
                || (current.y - self.mouse_down_point.y).abs() > 3)
        {
            self.marquee_active = true;
            self.update_marquee_selection(current);
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ =
                        windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                }
            }
            return;
        }

        // Navigation hover.
        let old_hover = self.nav_hover_side;
        self.nav_hover_side = 0;
        if self.max_page_offset() > 0 || self.page_offset > 0 {
            let (prev_rect, next_rect) = self.get_nav_button_rects();
            if self.page_offset > 0 && pt_in_rect(&prev_rect, current) {
                self.nav_hover_side = -1;
            } else if self.page_offset < self.max_page_offset() && pt_in_rect(&next_rect, current)
            {
                self.nav_hover_side = 1;
            }
        }

        if (old_mouse.x != current.x || old_mouse.y != current.y || old_hover != self.nav_hover_side)
            && !self.hwnd.0.is_null()
        {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

}
