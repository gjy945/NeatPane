//! Port of the legacy `app_drag_lifecycle.cpp` module: drag-scene
//! invalidation, presentation and session teardown.

use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, KillTimer};

use crate::app::desktop_app::{DesktopApp, WidgetAction};
use crate::floating_dock_rules::{
    needs_immediate_pointer_present, remaining_pointer_frame_delay, should_present_pointer_frame,
};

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
        self.invalidate_floating_dock_window(true);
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
        if !self.floating_dock_visible {
            return;
        }

        let mut hover_owner: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut hover_index = 0usize;
        let mut hover_kind = 0i32;
        if let Some(dock) = self.get_dock_container_at_point(self.last_mouse_point) {
            // SAFETY: the dock lives in the runtime tree.
            let dock_ref = unsafe { &mut *dock };
            if dock_ref.contains_interactive_point(self.last_mouse_point) {
                hover_owner = dock as *mut core::ffi::c_void;
                // SAFETY: the hit items live in the Dock container.
                if let Some(entry) = dock_ref.entry_at_point(self.last_mouse_point) {
                    hover_kind = 1;
                    hover_index = unsafe { (*entry).entry_index() };
                } else if let Some(running) = dock_ref.running_item_at_point(self.last_mouse_point) {
                    hover_kind = 2;
                    hover_index = unsafe { (*running).running_index() };
                } else if let Some(frequent) =
                    dock_ref.frequent_item_at_point(self.last_mouse_point)
                {
                    hover_kind = 3;
                    hover_index = unsafe { (*frequent).item_index() };
                } else if dock_ref.is_windows_button_point(self.last_mouse_point) {
                    hover_kind = 4;
                } else if dock_ref.is_search_point(self.last_mouse_point) {
                    hover_kind = 5;
                } else {
                    hover_kind = 6;
                }
            }
        }
        let hover_target_changed = hover_owner != self.floating_dock_hover_target_owner
            || hover_index != self.floating_dock_hover_target_index
            || hover_kind != self.floating_dock_hover_target_kind;
        self.floating_dock_hover_target_owner = hover_owner;
        self.floating_dock_hover_target_index = hover_index;
        self.floating_dock_hover_target_kind = hover_kind;

        // SAFETY: reads the system tick counter.
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
        let present_now = should_present_pointer_frame(
            now,
            self.floating_dock_last_pointer_present_tick,
            immediate_desktop_present || hover_target_changed,
        );
        if present_now {
            if self.floating_dock_hover_tail_token != 0 {
                self.scheduler.cancel(self.floating_dock_hover_tail_token);
                self.floating_dock_hover_tail_token = 0;
            }
            self.floating_dock_last_pointer_present_tick = now;
            self.invalidate_floating_dock_window(true);
        } else if self.floating_dock_hover_tail_token == 0 {
            let delay = remaining_pointer_frame_delay(
                now,
                self.floating_dock_last_pointer_present_tick,
            )
            .max(1);
            let app_ptr = self.self_ptr.get();
            if app_ptr.is_null() {
                return;
            }
            self.floating_dock_hover_tail_token = self.scheduler.schedule_once(
                delay,
                Some(Box::new(move |token| {
                    // SAFETY: `self_ptr` is set once after boxing and never moves.
                    let app = unsafe { &mut *app_ptr };
                    if app.floating_dock_hover_tail_token != token {
                        return;
                    }
                    app.floating_dock_hover_tail_token = 0;
                    if !app.floating_dock_visible
                        || app.floating_dock_close_pending
                        || app.floating_dock_hwnd.0.is_null()
                        || !unsafe { IsWindow(Some(app.floating_dock_hwnd)) }.as_bool()
                    {
                        return;
                    }
                    // SAFETY: reads the system tick counter.
                    app.floating_dock_last_pointer_present_tick =
                        unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
                    app.invalidate_floating_dock_window(true);
                })),
            );
        }
    }

    /// Starts or restarts the Dock hover-handoff dwell for a slot.
    pub(crate) fn begin_dock_handoff_dwell(&mut self, slot_index: usize) {
        if self.dock_handoff_dwell_index == slot_index {
            return;
        }
        // SAFETY: reads the system tick counter.
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        self.dock_handoff_dwell_index = slot_index;
        self.dock_handoff_dwell_start_tick = now;
        self.dock_handoff_dwell_ready = false;
        if !self.hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
        {
            // SAFETY: installs the dwell timer on the overlay window.
            let _ = unsafe {
                windows::Win32::UI::WindowsAndMessaging::SetTimer(
                    Some(self.hwnd),
                    crate::constants::DOCK_HANDOFF_DWELL_TIMER_ID,
                    crate::constants::DOCK_HANDOFF_DWELL_INTERVAL_MS,
                    None,
                )
            };
        }
    }

    /// Clears the Dock hover-handoff dwell and kills its timer.
    pub(crate) fn reset_dock_handoff_dwell(&mut self) {
        self.dock_handoff_dwell_index = usize::MAX;
        self.dock_handoff_dwell_start_tick = 0;
        self.dock_handoff_dwell_ready = false;
        if !self.hwnd.0.is_null() {
            // SAFETY: kills the dwell timer owned by the overlay window.
            let _ = unsafe {
                KillTimer(
                    Some(self.hwnd),
                    crate::constants::DOCK_HANDOFF_DWELL_TIMER_ID,
                )
            };
        }
    }

    /// Milliseconds elapsed since the Dock dwell started.
    #[must_use]
    pub(crate) fn dock_handoff_dwell_elapsed_ms(&self) -> u32 {
        if self.dock_handoff_dwell_start_tick == 0 {
            return 0;
        }
        // SAFETY: reads the system tick counter.
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        now.wrapping_sub(self.dock_handoff_dwell_start_tick)
    }

    /// Marks the Dock dwell as fired for the current hover slot.
    pub(crate) fn mark_dock_handoff_dwell_ready(&mut self) {
        self.dock_handoff_dwell_ready = true;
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
        self.clear_dock_folder_popup_drag_source_snapshot();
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
        self.invalidate_floating_dock_window(true);
    }
}
