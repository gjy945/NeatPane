//! Port of the legacy `src/app/app_pointer_move.cpp` (desktop, widget, drag
//! and marquee pointer tracking; popup and OLE branches land with their
//! subsystems).

use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_LBUTTON,
    VK_MENU, VK_SHIFT,
};

use crate::app::desktop_app::{DesktopApp, WidgetAction};
use crate::core::desktop::DesktopHost;
use crate::core::item::Item;
use crate::core::slot::HitRegion;
use crate::types::GridCell;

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
        self.update_collection_popup_dwell(current);
        self.update_collection_group_tab_dwell(current);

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
                    let mut source_items: Vec<crate::core::item::ItemPtr> = if source.is_null() {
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
            let mut mods = 0;
            // SAFETY: reads the current keyboard state.
            unsafe {
                if (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
                    mods |= 0x0008;
                }
                if (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
                    mods |= 0x0001;
                }
                if (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 {
                    mods |= 0x0004;
                }
            }
            self.drag_session.update_action_from_mods(mods, crate::core::drop_model::DropAction::Move);

            let resolved = self.resolve_drag_target_at(current);
            self.drag_session.update_target(
                resolved.map(|(container, _, _)| container),
                resolved.and_then(|(_, slot, _)| slot),
                resolved.map_or(HitRegion::None, |(_, _, region)| region),
            );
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

    /// Resolves the topmost container, slot and region under the drag point.
    pub(crate) fn resolve_drag_target_at(
        &self,
        point: POINT,
    ) -> Option<(crate::core::container::ContainerPtr, Option<*mut crate::core::slot::Slot>, HitRegion)> {
        let pt = point;
        for container in self.widget_container_ptrs.iter().rev() {
            if container.is_null() {
                continue;
            }
            // SAFETY: widget containers live in the app-owned runtime tree.
            let container_ref = unsafe { &mut **container };
            let (slot, region) = container_ref.hit_test_drag(pt);
            if region != HitRegion::None {
                return Some((
                    *container,
                    if slot.is_null() { None } else { Some(slot) },
                    region,
                ));
            }
        }
        for container in self.dock_container_ptrs.iter().rev() {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock containers live in the app-owned runtime tree.
            let container_ref = unsafe { &mut **container };
            let (slot, region) = container_ref.hit_test_drag(pt);
            if region != HitRegion::None {
                return Some((
                    *container,
                    if slot.is_null() { None } else { Some(slot) },
                    region,
                ));
            }
        }
        if !self.desktop_grid_ptr.is_null() {
            // SAFETY: the desktop grid lives in the app-owned runtime tree.
            let container_ref = unsafe { &mut *self.desktop_grid_ptr };
            let (slot, region) = container_ref.hit_test_drag(pt);
            if region != HitRegion::None {
                return Some((
                    self.desktop_grid_ptr,
                    if slot.is_null() { None } else { Some(slot) },
                    region,
                ));
            }
        }
        None
    }

    /// Keeps the grid-cell helper referenced until popup targeting lands.
    const GRID_CELL_MARKER: Option<GridCell> = None;
}
