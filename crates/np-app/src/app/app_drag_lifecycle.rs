//! Port of the legacy `app_drag_lifecycle.cpp` module: drag-scene
//! invalidation, presentation and session teardown.

use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, KillTimer};

use crate::app::desktop_app::{DesktopApp, WidgetAction};
use crate::floating_dock_rules::needs_immediate_pointer_present;

impl DesktopApp {
    /// Legacy `PresentDesktopPointerUpdate`.
    pub(crate) fn present_desktop_pointer_update(&mut self) {
        if self.hwnd.0.is_null() || !unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            return;
        }
        if !self.composition_paint_in_progress {
            // SAFETY: synchronous repaint of the overlay window.
            let _ = unsafe { UpdateWindow(self.hwnd) };
            return;
        }

        // A nested paint cannot re-enter D2D/DComp. This is the only pointer
        // path allowed to fall back to the scheduler.
        self.desktop_pointer_present_pending = true;
        self.ensure_ui_animation_frame();
    }

    /// Legacy `PresentOleDragInteractionFrame`.
    pub(crate) unsafe fn present_ole_drag_interaction_frame(&mut self) {
        // SAFETY: paints the current desktop frame synchronously.
        unsafe { self.on_paint(None) };
        // Floating-dock invalidation lands with the floating-dock suite.
        // Submit this frame here so leave/re-enter hit feedback never remains
        // frozen at the last committed frame inside the OLE nested loop.
        let _ = self.flush_pending_composition_commit();
    }

    /// Legacy `PresentPointerInteractionFrame`.
    pub(crate) fn present_pointer_interaction_frame(&mut self) {
        let widget_preview_active = matches!(
            self.widget_action,
            WidgetAction::Move | WidgetAction::Resize
        );
        let immediate_desktop_present = needs_immediate_pointer_present(
            self.drag_session.is_active(),
            widget_preview_active,
            self.marquee_active,
        );
        if immediate_desktop_present
            && !self.hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
        {
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
            self.present_desktop_pointer_update();
        }
        // The floating-dock hover-present tail lands with the floating-dock
        // suite.
    }

    /// Legacy `EndDragSession`.
    pub(crate) fn end_drag_session(&mut self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: kills the drag-owned timers on the overlay window.
            unsafe {
                let _ = KillTimer(
                    Some(self.hwnd),
                    crate::constants::DOCK_HANDOFF_DWELL_TIMER_ID,
                );
                let _ = KillTimer(
                    Some(self.hwnd),
                    crate::constants::COLLECTION_GROUP_TAB_DWELL_TIMER_ID,
                );
            }
        }
        self.collection_group_tab_dwell_widget_index = usize::MAX;
        self.collection_group_tab_dwell_id.clear();
        self.collection_group_tab_dwell_tick = 0;
        self.drag_session.end();
        *self.cached_drop_preview.borrow_mut() =
            crate::app::app_drop_render::DropPreviewCache::default();
        self.invalidate_drag_static_scene();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    /// Legacy `CommitDragVisualEndBeforeShellOperation`.
    pub(crate) fn commit_drag_visual_end_before_shell_operation(&mut self) {
        self.present_passive_hover_visual_change();
        // The ordinary hover path must never wait for DWM. Shell operations
        // are a real presentation boundary, though: submit the batched DComp
        // work first and only then wait for the drag-end frame.
        let _ = self.flush_pending_composition_commit();
        // SAFETY: plain DWM flush.
        let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
    }

    /// Legacy `PresentPassiveHoverVisualChange`.
    pub(crate) fn present_passive_hover_visual_change(&mut self) {
        // Content and backdrop are collected from the same full render pass,
        // so stale blur pixels cannot outlive the content frame.
        self.desktop_backdrop_full_collection_pending = true;
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
            if !self.composition_paint_in_progress {
                // SAFETY: synchronous repaint of the overlay window.
                let _ = unsafe { UpdateWindow(self.hwnd) };
            }
        }
        // Backdrop full-collection invalidation and floating-dock repaint
        // land with their suites.
    }
}
