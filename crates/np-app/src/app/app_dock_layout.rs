//! Port of the legacy `src/app/app_dock_layout.cpp` reservation half.

use windows::Win32::Foundation::RECT;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{CELL_WIDTH, DOCK_SPACING, MIN_CELL_HEIGHT};
use crate::dock_settings::clamp_dock_scale;
use crate::types::GridPage;
use crate::utils::calculate_widget_cell_scale;
use crate::widget_spacing_rules::effective_component_edge_gap;

impl DesktopApp {
    /// Legacy `GetDockContainer`.
    #[must_use]
    pub(crate) fn get_dock_container(&self) -> Option<*mut crate::core::dock::DockContainer> {
        for container in &self.dock_container_ptrs {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock containers live in the app-owned runtime tree.
            let dock = unsafe { &**container } as *const dyn crate::core::container::Container
                as *const crate::core::dock::DockContainer;
            return Some(dock as *mut crate::core::dock::DockContainer);
        }
        None
    }

    /// Legacy `PrepareDockBackdropForDragTransition`.
    pub(crate) fn prepare_dock_backdrop_for_drag_transition(&mut self) {
        // Reconcile every glass panel in the next paint so the hover geometry
        // and the drag geometry replace each other atomically.
        self.desktop_backdrop_full_collection_pending = true;
    }

    /// Legacy `GetGridPageItemIconSize`.
    #[must_use]
    pub(crate) fn get_grid_page_item_icon_size(&self, page: &GridPage) -> i32 {
        let pitch_x = page.cell_width + if page.columns > 1 { page.gap_x } else { 0 };
        let pitch_y = page.cell_height + if page.rows > 1 { page.gap_y } else { 0 };
        let layout_scale = (pitch_x.max(1) as f32 / CELL_WIDTH as f32)
            .min(pitch_y.max(1) as f32 / MIN_CELL_HEIGHT as f32)
            .max(0.1);
        let inset = (2.0 * layout_scale).round() as i32;
        let inset = inset.max(1);
        if page.cell_height < (50.0 * layout_scale).round() as i32 {
            return (
                (32.0 * layout_scale).round() as i32
            )
            .min((page.cell_width - inset * 2).max(1))
            .min((page.cell_height - inset * 2).max(1))
            .max(1);
        }
        let line_height = self.item_font_size * 7.0 / 6.0 * layout_scale;
        let text_height = ((line_height * 2.0).floor() as i32 - 1).max(1);
        (page.cell_width - inset * 2)
            .max(1)
            .min((page.cell_height - text_height - inset * 2).max(1))
            .max(1)
    }

    /// Legacy `GetComponentEdgeMargin`.
    #[must_use]
    pub(crate) fn get_component_edge_margin(&self, page: &GridPage, vertical: bool) -> i32 {
        let cell_scale = calculate_widget_cell_scale(page.cell_width, page.cell_height);
        effective_component_edge_gap(
            if vertical { page.margin_x } else { page.margin_y },
            if vertical { page.gap_x } else { page.gap_y },
            cell_scale,
            self.component_spacing_scale,
        )
    }

    /// Legacy `ApplyDockWorkAreaReservation`.
    pub(crate) fn apply_dock_work_area_reservation(&mut self) {
        if self.dock_work_area_reservation_applied {
            for dock_area in &self.dock_areas {
                for page in &mut self.grid_pages {
                    if dock_area.left >= page.bounds.right
                        || dock_area.right <= page.bounds.left
                        || dock_area.top >= page.bounds.bottom
                        || dock_area.bottom <= page.bounds.top
                    {
                        continue;
                    }
                    use crate::dock_settings::DockPosition;
                    match self.dock_work_area_reservation_position {
                        DockPosition::Top => {
                            let reserved = dock_area.bottom - dock_area.top;
                            page.work_area.top =
                                page.bounds.top.max(page.work_area.top - reserved);
                        }
                        DockPosition::Bottom => {
                            let reserved = dock_area.bottom - dock_area.top;
                            page.work_area.bottom =
                                page.bounds.bottom.min(page.work_area.bottom + reserved);
                        }
                        DockPosition::Left => {
                            let reserved = dock_area.right - dock_area.left;
                            page.work_area.left =
                                page.bounds.left.max(page.work_area.left - reserved);
                        }
                        DockPosition::Right => {
                            let reserved = dock_area.right - dock_area.left;
                            page.work_area.right =
                                page.bounds.right.min(page.work_area.right + reserved);
                        }
                    }
                    break;
                }
            }
        }

        self.dock_areas.clear();
        self.dock_work_area_reservation_applied = false;
        if !self.general_settings.dock_enabled || self.grid_pages.is_empty() {
            return;
        }

        let mut target_pages = self.build_monitor_render_order();
        if target_pages.is_empty() {
            target_pages = (0..self.grid_pages.len()).collect();
        }
        if target_pages.len() > 1 {
            use crate::dock_settings::DockMonitorScope;
            match self.dock_settings.monitor_scope {
                DockMonitorScope::Last => {
                    target_pages = vec![*target_pages.last().unwrap()];
                }
                DockMonitorScope::First => {
                    target_pages.truncate(1);
                }
                DockMonitorScope::All => {}
            }
        }

        use crate::dock_settings::DockPosition;
        let vertical = self.dock_settings.position == DockPosition::Left
            || self.dock_settings.position == DockPosition::Right;
        let position = self.dock_settings.position;
        let edge_attached = self.dock_settings.edge_attached;
        let dock_scale = clamp_dock_scale(self.dock_settings.thickness_scale);

        for page_index in target_pages {
            if page_index >= self.grid_pages.len() {
                continue;
            }
            let target_page = &self.grid_pages[page_index];
            let original_work_area = target_page.work_area;
            let width = (original_work_area.right - original_work_area.left).max(1);
            let height = (original_work_area.bottom - original_work_area.top).max(1);
            let edge_extent = if vertical { width } else { height };

            let reserve_edge = |page: &mut GridPage, reserved: i32| -> RECT {
                page.work_area = original_work_area;
                match position {
                    DockPosition::Top => {
                        let area = RECT {
                            left: original_work_area.left,
                            top: original_work_area.top,
                            right: original_work_area.right,
                            bottom: original_work_area.top + reserved,
                        };
                        page.work_area.top = area.bottom;
                        area
                    }
                    DockPosition::Left => {
                        let area = RECT {
                            left: original_work_area.left,
                            top: original_work_area.top,
                            right: original_work_area.left + reserved,
                            bottom: original_work_area.bottom,
                        };
                        page.work_area.left = area.right;
                        area
                    }
                    DockPosition::Right => {
                        let area = RECT {
                            left: original_work_area.right - reserved,
                            top: original_work_area.top,
                            right: original_work_area.right,
                            bottom: original_work_area.bottom,
                        };
                        page.work_area.right = area.left;
                        area
                    }
                    DockPosition::Bottom => {
                        let area = RECT {
                            left: original_work_area.left,
                            top: original_work_area.bottom - reserved,
                            right: original_work_area.right,
                            bottom: original_work_area.bottom,
                        };
                        page.work_area.bottom = area.top;
                        area
                    }
                }
            };

            // Match each Dock copy to the icon grid of its own display. This
            // also keeps mixed-resolution monitors from inheriting another
            // screen's size.
            let mut best_page = target_page.clone();
            let mut best_reserved = 1;
            let mut best_error = i32::MAX;
            let mut reserved = 1;
            while reserved < edge_extent {
                let mut candidate = target_page.clone();
                reserve_edge(&mut candidate, reserved);
                DesktopApp::apply_icon_spacing_to_page(&mut candidate, self.icon_spacing_scale);
                let component_margin = self.get_component_edge_margin(&candidate, vertical);
                let scaled_icon_size =
                    ((self.get_grid_page_item_icon_size(&candidate) as f32 * dock_scale).round()
                        as i32)
                        .max(1);
                let scaled_spacing = ((DOCK_SPACING as f32 * dock_scale).round() as i32).max(1);
                let edge_distance = component_margin;
                let inner_gap = 0;
                let panel_thickness = scaled_icon_size + scaled_spacing * 2;
                let desired_reservation = if edge_attached {
                    panel_thickness + inner_gap
                } else {
                    panel_thickness + edge_distance + inner_gap
                };
                let error = (desired_reservation - reserved).abs();
                if error < best_error {
                    best_error = error;
                    best_reserved = reserved;
                    best_page = candidate;
                    if error == 0 {
                        break;
                    }
                }
                reserved += 1;
            }

            let dock_area = reserve_edge(&mut best_page, best_reserved);
            DesktopApp::apply_icon_spacing_to_page(&mut best_page, self.icon_spacing_scale);
            self.grid_pages[page_index] = best_page;
            if dock_area.right > dock_area.left && dock_area.bottom > dock_area.top {
                self.dock_areas.push(dock_area);
            }
        }
        self.dock_work_area_reservation_applied = !self.dock_areas.is_empty();
        if self.dock_work_area_reservation_applied {
            self.dock_work_area_reservation_position = position;
        }
    }
}

impl DesktopApp {
    /// Legacy `InvalidateDockContainers`.
    pub(crate) fn invalidate_dock_containers(&mut self) {
        for container in &self.dock_container_ptrs {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock containers live in the app-owned runtime tree.
            let container: &mut dyn crate::core::container::Container = unsafe { &mut **container };
            container.invalidate_slots();
        }
    }

    /// Legacy `InvalidateDragStaticScene`.
    pub(crate) fn invalidate_drag_static_scene(&mut self) {
        self.drag_session.invalidate_static_scene();
        // The drag render cache and backdrop recollect flag land with
        // `app_drag_lifecycle.rs`.
    }

    /// Legacy `InvalidateDockRects`.
    pub(crate) fn invalidate_dock_rects(&mut self, erase: bool) {
        if self.floating_dock_visible {
            // `InvalidateFloatingDockWindow` lands with the floating dock
            // suite; the desktop copy below is still invalidated.
        }
        if self.hwnd.0.is_null() {
            return;
        }
        for container in &self.dock_container_ptrs {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock containers live in the app-owned runtime tree.
            let dock = unsafe { &**container }
                as *const dyn crate::core::container::Container
                as *const crate::core::dock::DockContainer;
            // SAFETY: `dock` points at the same live container.
            let dock = unsafe { &*dock };
            if !crate::floating_dock_rules::should_render_desktop_dock(
                self.floating_dock_desktop_copy_suppressed,
                std::ptr::eq(
                    dock as *const crate::core::dock::DockContainer,
                    self.floating_dock_container,
                ),
            ) {
                continue;
            }
            let bounds = dock.get_interactive_bounds();
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                    Some(self.hwnd),
                    Some(&bounds),
                    erase,
                );
            }
        }
    }
}
