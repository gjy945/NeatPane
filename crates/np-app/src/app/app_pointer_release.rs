//! Port of the legacy `src/app/app_pointer_release.cpp` (widget commits, drag
//! session end and pointer leave; drop pipelines land with their modules).

use windows::Win32::Foundation::LPARAM;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;

use crate::app::desktop_app::{DesktopApp, WidgetAction};

impl DesktopApp {
    /// Legacy `EndDragSession`.
    pub(crate) fn end_drag_session(&mut self) {
        self.drag_session.end();
        self.invalidate_drag_static_scene();
    }

    /// Legacy `OnLeftButtonUp`.
    pub(crate) unsafe fn on_left_button_up(&mut self, _wp: windows::Win32::Foundation::WPARAM, _lp: LPARAM) {
        let action = self.widget_action;
        if matches!(action, WidgetAction::Move | WidgetAction::Resize)
            && self.mouse_down_widget_index < self.widgets.len()
        {
            let cell = self.widget_preview_cell.clone();
            let span = self.widget_preview_span;
            if !cell.page_id.is_empty() {
                self.place_widget_with_displacement(
                    self.mouse_down_widget_index,
                    cell,
                    span,
                    action == WidgetAction::Move,
                );
            }
        }
        self.widget_action = WidgetAction::None;
        self.mouse_down_widget_index = usize::MAX;
        self.mouse_down_hit = None;
        self.mouse_down_hit_container = None;
        self.popup_mouse_down_item = None;
        self.mouse_down_dock_entry_index = usize::MAX;
        self.pending_ctrl_toggle_desktop_index = usize::MAX;
        self.marquee_active = false;
        self.marquee_widget_index = usize::MAX;
        self.marquee_dock_folder_popup = false;
        self.nav_auto_flip_dir = 0;
        self.nav_auto_flip_tick = 0;
        if self.drag_session.is_active() {
            self.end_drag_session();
        }
        self.mouse_down = false;
        if !self.hwnd.0.is_null() {
            // SAFETY: releases the capture owned by the overlay window.
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `OnMiddleButtonUp`.
    pub(crate) unsafe fn on_middle_button_up(&mut self, wp: windows::Win32::Foundation::WPARAM, lp: LPARAM) {
        if !self.middle_button_widget_move {
            return;
        }
        self.middle_button_widget_move = false;
        unsafe { self.on_left_button_up(wp, lp) };
    }

    /// Legacy `OnMouseLeave` handling.
    pub(crate) unsafe fn on_mouse_leave(&mut self) {
        self.last_mouse_point = windows::Win32::Foundation::POINT {
            x: i32::MIN,
            y: i32::MIN,
        };
        self.nav_hover_side = 0;
        self.nav_auto_flip_dir = 0;
        self.nav_auto_flip_tick = 0;
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }
}
