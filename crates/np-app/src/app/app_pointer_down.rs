//! Port of the legacy `src/app/app_pointer_down.cpp` (desktop, widget and dock
//! press handling; popup/Lua layers land with their subsystems).

use windows::Win32::Foundation::{LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_LBUTTON,
};

use crate::app::desktop_app::{DesktopApp, WidgetAction};
use crate::core::item::Item;
use crate::widgets::widget_base::WidgetHit;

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
    /// Widget model index and hit kind under the point.
    pub(crate) fn hit_test_widget_at(&self, pt: POINT) -> Option<(usize, WidgetHit)> {
        for index in (0..self.widgets.len()).rev() {
            if self.desktop_icons_hidden && !self.widgets[index].keep_when_desktop_hidden {
                continue;
            }
            let data_ptr = &self.widgets[index] as *const crate::types::DesktopWidget
                as *mut crate::types::DesktopWidget;
            for instance in &self.widget_instances {
                if instance.widget_data() != Some(data_ptr) {
                    continue;
                }
                if let Some(container) = instance.widget_container_ref() {
                    let hit = container.hit_test_widget(pt);
                    if hit != WidgetHit::None {
                        return Some((index, hit));
                    }
                }
            }
            let standalone_hit = self.hit_test_standalone_widget(index, pt);
            if standalone_hit != WidgetHit::None {
                return Some((index, standalone_hit));
            }
        }
        None
    }

    /// Icon wrapper pointer in `items_oo` for a desktop item index.
    pub(crate) fn desktop_icon_item_ptr(&self, item_index: usize) -> Option<*mut dyn Item> {
        if item_index >= self.items.len() {
            return None;
        }
        let target = &self.items[item_index] as *const crate::types::DesktopItem;
        for item in &self.items_oo {
            if item.kind() != crate::core::item::ItemKind::DesktopIcon {
                continue;
            }
            // SAFETY: the wrapper owns a non-owning pointer to the model item.
            let icon = unsafe {
                &*(item.as_ref() as *const dyn Item as *const crate::core::item::DesktopIcon)
            };
            if std::ptr::eq(icon.desktop_item().cast_const(), target) {
                return Some(item.as_ref() as *const dyn Item as *mut dyn Item);
            }
        }
        None
    }

    /// Legacy `OnLeftButtonDown`.
    pub(crate) unsafe fn on_left_button_down(&mut self, wp: WPARAM, lp: LPARAM) {
        if self.middle_button_widget_move {
            return;
        }
        let pt = point_from_lparam(lp);
        self.mouse_down = true;
        self.mouse_down_point = pt;
        self.mouse_down_hit = None;
        self.mouse_down_hit_container = None;
        self.mouse_down_dock_entry_index = usize::MAX;
        self.pending_ctrl_toggle_desktop_index = usize::MAX;
        self.marquee_active = false;
        self.marquee_widget_index = usize::MAX;
        self.marquee_dock_folder_popup = false;
        self.marquee_anchor_point = pt;
        self.marquee_initial_scroll_offset = 0;
        self.marquee_rect = RECT {
            left: pt.x,
            top: pt.y,
            right: pt.x,
            bottom: pt.y,
        };

        if self.handle_page_nav_click(pt) {
            return;
        }

        const MK_CONTROL: u32 = 0x0008;
        let ctrl = (wp.0 as u32 & MK_CONTROL) != 0;

        // Dock press.
        if let Some(dock) = self.get_dock_container_at_point(pt) {
            // SAFETY: the dock container lives in the runtime tree.
            let dock_ref = unsafe { &mut *dock };
            if let Some(entry) = dock_ref.entry_at_point(pt) {
                let entry_index = unsafe { (*entry).entry_index() };
                self.mouse_down_dock_entry_index = entry_index;
                self.select_widget_only(usize::MAX);
                if entry_index < self.dock_entries.len() {
                    for (index, dock_entry) in self.dock_entries.iter_mut().enumerate() {
                        dock_entry.selected = index == entry_index;
                    }
                }
                self.mouse_down_hit = Some(entry as *mut dyn Item);
                self.mouse_down_hit_container = Some(dock as *mut dyn crate::core::container::Container);
                // SAFETY: captures the pointer stream for the press.
                unsafe {
                    let _ = SetCapture(self.hwnd);
                }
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
            if dock_ref.contains_interactive_point(pt) {
                self.clear_selection();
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
        }

        // Widget press (move/resize handles, contents and standalone widgets).
        if let Some((widget_index, hit)) = self.hit_test_widget_at(pt) {
            self.select_widget_only(widget_index);
            self.mouse_down_widget_index = widget_index;
            self.widget_drag_original_cell = self.widgets[widget_index].grid_cell.clone();
            self.widget_drag_original_span = self.widgets[widget_index].grid_span;
            self.widget_preview_cell = self.widget_drag_original_cell.clone();
            self.widget_preview_span = self.widget_drag_original_span;
            self.drag_group_origin_x = self.widgets[widget_index].bounds.left;
            self.drag_group_origin_y = self.widgets[widget_index].bounds.top;
            self.widget_action = match hit {
                WidgetHit::MoveHandle => WidgetAction::PendingMove,
                WidgetHit::ResizeHandle => WidgetAction::PendingResize,
                _ => {
                    // Content presses keep keyboard focus semantics only.
                    WidgetAction::None
                }
            };
            self.invalidate_drag_static_scene();
            // SAFETY: captures the pointer stream for the press.
            unsafe {
                let _ = SetCapture(self.hwnd);
            }
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ =
                        windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                }
            }
            return;
        }

        // Desktop icon press.
        match self.hit_test_icon(pt) {
            Some(index) => {
                if ctrl {
                    self.toggle_selection(index as i32);
                    self.pending_ctrl_toggle_desktop_index = index;
                } else if !self.items[index].selected {
                    self.select_only(index as i32);
                }
                if self.items[index].selected {
                    if let Some(pointer) = self.desktop_icon_item_ptr(index) {
                        self.mouse_down_hit = Some(pointer);
                        self.mouse_down_hit_container = Some(self.desktop_grid_ptr);
                    }
                }
            }
            None => {
                self.clear_selection();
            }
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `OnMiddleButtonDown`.
    pub(crate) unsafe fn on_middle_button_down(&mut self, _wp: WPARAM, lp: LPARAM) {
        let _ = VK_LBUTTON;
        let _ = GetAsyncKeyState;
        let _ = ReleaseCapture;
        let _ = pt_in_rect;
        let _ = point_from_lparam(lp);
        // Middle-button widget moves land with the pointer subsystem pass.
    }
}
