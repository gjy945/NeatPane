//! Port of the legacy `src/app/app_pointer_context.cpp` (page navigation and
//! shared pointer helpers; the context-menu half lands with the menu modules).

use windows::Win32::Foundation::{POINT, RECT};

use crate::app::desktop_app::DesktopApp;
use crate::core::dock::DockContainer;

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `HandlePageNavClick`.
    pub(crate) fn handle_page_nav_click(&mut self, point: POINT) -> bool {
        if self.grid_pages.is_empty() || self.max_page_offset() <= 0 {
            return false;
        }
        let has_prev = self.page_offset > 0;
        let has_next = self.page_offset < self.max_page_offset();
        let (prev_rect, next_rect) = self.get_nav_button_rects();
        let delta = if pt_in_rect(&prev_rect, point) {
            -1
        } else if pt_in_rect(&next_rect, point) {
            1
        } else {
            0
        };
        if delta != 0 && !((delta == -1 && has_prev) || (delta == 1 && has_next)) {
            return true;
        }
        if delta == 0 {
            return false;
        }
        let new_offset = self.next_non_empty_offset(self.page_offset, delta);
        if new_offset == self.page_offset {
            return false;
        }

        let was_dragging = self.drag_session.is_active();
        let old_group_origin = POINT {
            x: self.drag_group_origin_x,
            y: self.drag_group_origin_y,
        };
        self.page_offset = new_offset;
        self.apply_page_mapping();
        if was_dragging {
            self.migrate_selected_items_to_last_monitor_page();
        }
        self.layout_items();
        if was_dragging && !self.drag_session.is_active() {
            self.mouse_down_hit = None;
            self.mouse_down = false;
        }
        let still_dragging = was_dragging && self.drag_session.is_active();
        if still_dragging {
            self.invalidate_drag_static_scene();
            self.update_drag_group_origin();
            self.drag_session.adjust_for_group_origin_change(
                old_group_origin,
                POINT {
                    x: self.drag_group_origin_x,
                    y: self.drag_group_origin_y,
                },
            );
        }
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
        true
    }

    /// Dock container whose interactive area contains `pt`.
    pub(crate) fn get_dock_container_at_point(
        &self,
        pt: POINT,
    ) -> Option<*mut DockContainer> {
        for container in &self.dock_container_ptrs {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock containers live in the app-owned runtime tree.
            let dock = unsafe { &**container }
                as *const dyn crate::core::container::Container
                as *const DockContainer;
            let dock = unsafe { &*dock };
            if dock.contains_interactive_point(pt) {
                return Some(dock as *const DockContainer as *mut DockContainer);
            }
        }
        None
    }

    /// `SuppressDesktopWidgetDragTargets` (external-drag state is not ported yet).
    #[must_use]
    pub(crate) fn suppress_desktop_widget_drag_targets(&self) -> bool {
        false
    }
}
