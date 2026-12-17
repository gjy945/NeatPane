//! Port of the legacy `src/app/app_pointer_release.cpp`.
//!
//! Pointer leave, Dock click release and primary-button drag completion.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, GetWindowThreadProcessId, IsWindow, KillTimer, SM_CXDRAG, SM_CYDRAG,
};
use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::{FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FO_DELETE};
use crate::shell_file_operation_worker::ShellFileOperationStep;

use crate::app::desktop_app::{DesktopApp, FloatingDockCloseFocusPolicy, WidgetAction};
use crate::core::drop_model::{DragSourceList, DropAction, MK_ALT, MK_CONTROL, MK_SHIFT};
use crate::core::item::{Item, ItemKind};
use crate::core::slot_contract::{accepts_slot_drop, payload_for_widget_type, DragRelation, SlotSurfaceKind};
use crate::desktop_hover_rules::{can_clear_passive_hover, owns_interaction_capture};
use crate::dock_window_rules::{
    requires_floating_dock_minimize_capture_isolation, should_suppress_dock_click_release,
    DockClickAction,
};
use crate::types::DockEntryType;
use crate::widgets::widget_base::WidgetHit;

/// `MK_LBUTTON` from `winuser.h`.
const MK_LBUTTON: u32 = 0x0001;

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

impl DesktopApp {
    /// Maps a client point to screen coordinates through the overlay window.
    fn client_to_screen_point(&self, point: POINT) -> POINT {
        let mut screen = point;
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: plain coordinate mapping.
            let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut screen) };
        }
        screen
    }

    /// Legacy `OnMouseLeave`.
    pub(crate) unsafe fn on_mouse_leave(&mut self) {
        // SAFETY: plain cursor query.
        let mut cursor_screen = POINT::default();
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor_screen) };
        let pointer_still_interacts_with_dock_preview = self
            .dock_window_preview
            .as_ref()
            .is_some_and(|preview| preview.contains_interaction_point(cursor_screen));
        if pointer_still_interacts_with_dock_preview {
            if let Some(preview) = self.dock_window_preview.as_mut() {
                preview.schedule_hide();
            }
        } else {
            self.hide_dock_window_preview();
        }
        self.nav_hover_side = 0;
        self.nav_auto_flip_dir = 0;
        self.nav_auto_flip_tick = 0;

        self.popup_dwell_controller.reset();
        self.collection_group_tab_dwell_widget_index = usize::MAX;
        self.collection_group_tab_dwell_id.clear();
        self.collection_group_tab_dwell_tick = 0;
        self.dock_handoff_dwell_index = usize::MAX;
        self.dock_handoff_dwell_start_tick = 0;
        self.dock_handoff_dwell_ready = false;
        if !self.hwnd.0.is_null() {
            // SAFETY: kills the dwell timers owned by the overlay window.
            unsafe {
                let _ = KillTimer(
                    Some(self.hwnd),
                    crate::constants::COLLECTION_POPUP_DWELL_TIMER_ID,
                );
                let _ = KillTimer(
                    Some(self.hwnd),
                    crate::constants::COLLECTION_GROUP_TAB_DWELL_TIMER_ID,
                );
                let _ = KillTimer(
                    Some(self.hwnd),
                    crate::constants::DOCK_HANDOFF_DWELL_TIMER_ID,
                );
            }
        }

        // Capture-based dragging continues to receive coordinates outside the
        // window. Preserve that pointer state, but clear passive hover
        // immediately.
        // SAFETY: plain capture query.
        let capture_window = unsafe { GetCapture() };
        let owns_capture = owns_interaction_capture(
            capture_window,
            self.hwnd,
            self.floating_dock_hwnd,
        );
        if can_clear_passive_hover(
            owns_capture,
            self.mouse_down,
            self.drag_session.is_active(),
            self.widget_action != WidgetAction::None
                || self.middle_button_widget_move
                || self.lua_widget_panel_mouse_down,
        ) {
            self.last_mouse_point = POINT {
                x: i32::MIN,
                y: i32::MIN,
            };
            self.present_passive_hover_visual_change();
            return;
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    /// Legacy `ReconcileDesktopHoverState`.
    pub(crate) fn reconcile_desktop_hover_state(&mut self) {
        if self.hwnd.0.is_null() || !unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            return;
        }

        let foreground_tick = crate::app::app_taskbar_integration::DOCK_FOREGROUND_CHANGED_TICK
            .load(std::sync::atomic::Ordering::Relaxed);
        if foreground_tick != 0 && foreground_tick != self.desktop_hover_foreground_observed_tick {
            // Foreground/minimize transitions can make Explorer restack the
            // desktop content child without its separate backdrop sibling.
            self.desktop_backdrop_compositor.borrow_mut().reattach(self.hwnd);
        }
        let mut cursor_point = POINT::default();
        if self.try_get_desktop_hover_point_from_cursor(&mut cursor_point) {
            self.desktop_hover_foreground_observed_tick = foreground_tick;
            if self.last_mouse_point.x == i32::MIN && self.last_mouse_point.y == i32::MIN {
                self.last_mouse_point = cursor_point;
                self.present_passive_hover_visual_change();
            }
            return;
        }

        // SAFETY: plain capture/process queries.
        let capture_window = unsafe { GetCapture() };
        let mut capture_process_id = 0u32;
        if !capture_window.0.is_null() {
            unsafe { GetWindowThreadProcessId(capture_window, Some(&mut capture_process_id)) };
        }
        let owns_capture = capture_process_id != 0
            && capture_process_id == unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
        if !can_clear_passive_hover(
            owns_capture,
            self.mouse_down,
            self.drag_session.is_active(),
            self.widget_action != WidgetAction::None
                || self.middle_button_widget_move
                || self.lua_widget_panel_mouse_down,
        ) {
            // Do not mark this foreground state as reconciled. The periodic
            // fallback will retry after the active interaction has ended.
            return;
        }

        let pointer_already_cleared =
            self.last_mouse_point.x == i32::MIN && self.last_mouse_point.y == i32::MIN;
        let preview_visible = self
            .dock_window_preview
            .as_ref()
            .is_some_and(crate::dock_window_preview::DockWindowPreview::is_visible);
        let foreground_already_reconciled = foreground_tick != 0
            && self.desktop_hover_foreground_observed_tick == foreground_tick;
        if foreground_already_reconciled
            && pointer_already_cleared
            && self.nav_hover_side == 0
            && !preview_visible
        {
            return;
        }

        self.desktop_hover_foreground_observed_tick = foreground_tick;
        // An external application terminates the Dock-preview bridge even when
        // its old screen rectangle still contains the cursor.
        self.hide_dock_window_preview();
        unsafe { self.on_mouse_leave() };
    }

    /// Legacy `HandleDockClickRelease`.
    pub(crate) unsafe fn handle_dock_click_release(&mut self, point: POINT) -> bool {
        let mut dock = self.dock_pressed_container;
        if dock.is_null() {
            dock = self
                .get_dock_container_at_point(point)
                .unwrap_or(std::ptr::null_mut());
        }
        if dock.is_null() {
            return false;
        }

        let mut entry_type = DockEntryType::DesktopItem;
        let mut reference = String::new();
        let mut frequent_item_index = usize::MAX;
        let mut running_app_key = String::new();
        let pressed_entry_index = self.dock_pressed_entry;
        let pressed_frequent_item_index = self.dock_pressed_frequent_item;
        let pressed_window_action = self.dock_pressed_window_action;
        let pressed_target_window = self.dock_pressed_target_window;
        let mut pressed_anchor_screen: Option<RECT> = None;
        if let Some(hit) = self.mouse_down_hit {
            if !self.hwnd.0.is_null() {
                // SAFETY: the pressed item lives during the click.
                let bounds = unsafe { (*hit).bounds() };
                // SAFETY: the dock container lives in the runtime tree.
                let anchor = unsafe { (*dock).get_element_visual_rect(bounds, self.mouse_down_point) };
                if anchor.right > anchor.left && anchor.bottom > anchor.top {
                    let mut points = [
                        POINT {
                            x: anchor.left,
                            y: anchor.top,
                        },
                        POINT {
                            x: anchor.right,
                            y: anchor.bottom,
                        },
                    ];
                    // SAFETY: maps the two corners to screen coordinates.
                    unsafe {
                        windows::Win32::Graphics::Gdi::MapWindowPoints(
                            Some(self.hwnd),
                            None,
                            &mut points,
                        );
                    }
                    pressed_anchor_screen = Some(RECT {
                        left: points[0].x,
                        top: points[0].y,
                        right: points[1].x,
                        bottom: points[1].y,
                    });
                }
            }
        }
        // SAFETY: the dock container lives in the runtime tree.
        let dock_ref = unsafe { &mut *dock };
        if pressed_entry_index < self.dock_entries.len() {
            let hit_entry = dock_ref.entry_at_point(point);
            // SAFETY: plain metrics queries.
            let click_slop_x = unsafe { GetSystemMetrics(SM_CXDRAG) }.max(8);
            let click_slop_y = unsafe { GetSystemMetrics(SM_CYDRAG) }.max(8);
            let within_click_slop = (point.x - self.mouse_down_point.x).abs() <= click_slop_x
                && (point.y - self.mouse_down_point.y).abs() <= click_slop_y;
            let hit_index = hit_entry.map(|hit| unsafe { (*hit).entry_index() });
            if hit_index != Some(pressed_entry_index)
                && (self.drag_session.is_active() || !within_click_slop)
            {
                return false;
            }
            entry_type = self.dock_entries[pressed_entry_index].entry_type;
            reference = self.dock_entries[pressed_entry_index].reference.clone();
        } else if !self.dock_pressed_running_app_key.is_empty() {
            let hit_running = dock_ref.running_item_at_point(point);
            // SAFETY: plain metrics queries.
            let click_slop_x = unsafe { GetSystemMetrics(SM_CXDRAG) }.max(8);
            let click_slop_y = unsafe { GetSystemMetrics(SM_CYDRAG) }.max(8);
            let within_click_slop = (point.x - self.mouse_down_point.x).abs() <= click_slop_x
                && (point.y - self.mouse_down_point.y).abs() <= click_slop_y;
            let hit_key = hit_running.map(|hit| unsafe { (*hit).identity_key() });
            if hit_key.as_deref() != Some(self.dock_pressed_running_app_key.as_str())
                && (self.drag_session.is_active() || !within_click_slop)
            {
                return false;
            }
            running_app_key = self.dock_pressed_running_app_key.clone();
        } else if pressed_frequent_item_index < self.items.len() {
            let hit_frequent = dock_ref.frequent_item_at_point(point);
            // SAFETY: plain metrics queries.
            let click_slop_x = unsafe { GetSystemMetrics(SM_CXDRAG) }.max(8);
            let click_slop_y = unsafe { GetSystemMetrics(SM_CYDRAG) }.max(8);
            let within_click_slop = (point.x - self.mouse_down_point.x).abs() <= click_slop_x
                && (point.y - self.mouse_down_point.y).abs() <= click_slop_y;
            let hit_index = hit_frequent.map(|hit| unsafe { (*hit).item_index() });
            if hit_index != Some(pressed_frequent_item_index)
                && (self.drag_session.is_active() || !within_click_slop)
            {
                return false;
            }
            frequent_item_index = pressed_frequent_item_index;
        } else {
            return false;
        }
        let folder_entry = pressed_entry_index < self.dock_entries.len()
            && self.is_folder_dock_entry(&self.dock_entries[pressed_entry_index]);

        let mut app_item_index = frequent_item_index;
        if app_item_index >= self.items.len() && entry_type == DockEntryType::DesktopItem {
            app_item_index = self.find_item_index_by_key(&reference).unwrap_or(usize::MAX);
        }
        let mut wait_for_double_click = false;
        if app_item_index < self.items.len() && !folder_entry {
            wait_for_double_click = pressed_window_action == DockClickAction::Launch;
        }

        // 在激活外部应用前完整结束本次桌面交互。
        self.end_drag_session();
        self.hide_drag_hint_window();
        if !wait_for_double_click {
            self.clear_selection();
        }
        self.mouse_down = false;
        self.mouse_down_hit = None;
        self.mouse_down_widget_index = usize::MAX;
        self.pending_ctrl_toggle_desktop_index = usize::MAX;
        self.pending_ctrl_toggle_widget_item = None;
        self.dock_pressed_entry = usize::MAX;
        self.dock_pressed_frequent_item = usize::MAX;
        self.dock_pressed_running_app_key.clear();
        self.dock_pressed_window_action = DockClickAction::None;
        self.dock_pressed_target_window = HWND::default();
        self.dock_pressed_container = std::ptr::null_mut();
        self.marquee_active = false;
        self.marquee_widget_index = usize::MAX;
        self.marquee_dock_folder_popup = false;
        self.nav_hover_side = 0;
        self.nav_auto_flip_dir = 0;
        self.nav_auto_flip_tick = 0;
        // SAFETY: releases the pointer capture owned by the press.
        let _ = unsafe { ReleaseCapture() };
        self.invalidate_drag_static_scene();
        let popup_entry_on_floating_dock = (entry_type == DockEntryType::Collection
            || folder_entry)
            && self.floating_dock_visible
            && std::ptr::eq(dock.cast_const(), self.floating_dock_container.cast_const());
        if !self.hwnd.0.is_null() && !popup_entry_on_floating_dock {
            if self.floating_dock_visible
                && std::ptr::eq(dock.cast_const(), self.floating_dock_container.cast_const())
            {
                self.invalidate_floating_dock_window(true);
            } else {
                // SAFETY: plain invalidation and synchronous repaint.
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, false);
                    let _ = UpdateWindow(self.hwnd);
                }
            }
        }

        if wait_for_double_click {
            self.dock_pending_double_click_entry = pressed_entry_index;
            self.dock_pending_double_click_frequent_item = pressed_frequent_item_index;
            // SAFETY: plain tick query.
            self.dock_pending_double_click_tick = unsafe { GetTickCount() };
            return true;
        }

        self.dock_pending_double_click_entry = usize::MAX;
        self.dock_pending_double_click_frequent_item = usize::MAX;
        self.dock_pending_double_click_tick = 0;

        if should_suppress_dock_click_release(pressed_entry_index, self.dock_suppress_click_release_entry)
        {
            self.dock_suppress_click_release_entry = usize::MAX;
            return true;
        }

        let requires_floating_close = requires_floating_dock_minimize_capture_isolation(
            self.floating_dock_visible,
            pressed_window_action,
        );
        if !running_app_key.is_empty() {
            if let Some(running) = self
                .dock_unpinned_running_apps
                .iter()
                .find(|app| app.identity_key == running_app_key)
            {
                let running_window = running.window;
                if !requires_floating_close && !self.floating_dock_close_pending {
                    self.activate_or_toggle_dock_window(
                        running_window,
                        Some(pressed_window_action),
                        pressed_target_window,
                        pressed_anchor_screen,
                        crate::dock_window_transition::DockWindowTransitionCapturePolicy::SnapshotPreferred,
                    );
                } else if requires_floating_close
                    && !self.floating_dock_close_pending
                    && self.activate_or_toggle_dock_window(
                        running_window,
                        Some(pressed_window_action),
                        pressed_target_window,
                        pressed_anchor_screen,
                        crate::dock_window_transition::DockWindowTransitionCapturePolicy::LiveThumbnailOnly,
                    )
                {
                } else {
                    unsafe {
                        self.close_floating_dock_then(
                            Some(Box::new(move |app: &mut DesktopApp| {
                                app.activate_or_toggle_dock_window(
                                    running_window,
                                    Some(pressed_window_action),
                                    pressed_target_window,
                                    pressed_anchor_screen,
                                    crate::dock_window_transition::DockWindowTransitionCapturePolicy::SnapshotPreferred,
                                );
                            })),
                            true,
                            FloatingDockCloseFocusPolicy::PreserveCurrent,
                        )
                    };
                }
            }
        } else if frequent_item_index < self.items.len() {
            if !requires_floating_close && !self.floating_dock_close_pending {
                self.activate_or_toggle_dock_item(
                    frequent_item_index,
                    Some(pressed_window_action),
                    pressed_target_window,
                    pressed_anchor_screen,
                    crate::dock_window_transition::DockWindowTransitionCapturePolicy::SnapshotPreferred,
                );
            } else if requires_floating_close
                && !self.floating_dock_close_pending
                && self.activate_or_toggle_dock_item(
                    frequent_item_index,
                    Some(pressed_window_action),
                    pressed_target_window,
                    pressed_anchor_screen,
                    crate::dock_window_transition::DockWindowTransitionCapturePolicy::LiveThumbnailOnly,
                )
            {
            } else {
                unsafe {
                    self.close_floating_dock_then(
                        Some(Box::new(move |app: &mut DesktopApp| {
                            app.activate_or_toggle_dock_item(
                                frequent_item_index,
                                Some(pressed_window_action),
                                pressed_target_window,
                                pressed_anchor_screen,
                                crate::dock_window_transition::DockWindowTransitionCapturePolicy::SnapshotPreferred,
                            );
                        })),
                        true,
                        FloatingDockCloseFocusPolicy::PreserveCurrent,
                    )
                };
            }
        } else if entry_type == DockEntryType::Collection {
            if let Some(widget_index) = self.find_widget_index_by_id(&reference) {
                if self.is_collection_popup_interactive()
                    && crate::floating_dock_rules::should_close_collection_popup(
                        self.popup_widget_index,
                        widget_index,
                    )
                {
                    self.close_collection_popup(true);
                } else {
                    self.open_collection_popup_at(widget_index, point);
                }
            }
        } else if folder_entry {
            let source_id = format!(
                "{}:{}",
                entry_type as i32,
                crate::utils::to_upper_invariant(&reference)
            );
            if self.is_collection_popup_interactive()
                && self.dock_folder_popup_open
                && self.dock_folder_popup_source_id == source_id
            {
                self.close_collection_popup(true);
            } else {
                self.open_dock_folder_popup_at(pressed_entry_index, point);
            }
            self.dock_pending_double_click_entry = pressed_entry_index;
            // SAFETY: plain tick query.
            self.dock_pending_double_click_tick = unsafe { GetTickCount() };
        } else {
            if let Some(item_index) = self.find_item_index_by_key(&reference) {
                if !requires_floating_close && !self.floating_dock_close_pending {
                    self.activate_or_toggle_dock_item(
                        item_index,
                        Some(pressed_window_action),
                        pressed_target_window,
                        pressed_anchor_screen,
                        crate::dock_window_transition::DockWindowTransitionCapturePolicy::SnapshotPreferred,
                    );
                } else if requires_floating_close
                    && !self.floating_dock_close_pending
                    && self.activate_or_toggle_dock_item(
                        item_index,
                        Some(pressed_window_action),
                        pressed_target_window,
                        pressed_anchor_screen,
                        crate::dock_window_transition::DockWindowTransitionCapturePolicy::LiveThumbnailOnly,
                    )
                {
                } else {
                    unsafe {
                        self.close_floating_dock_then(
                            Some(Box::new(move |app: &mut DesktopApp| {
                                app.activate_or_toggle_dock_item(
                                    item_index,
                                    Some(pressed_window_action),
                                    pressed_target_window,
                                    pressed_anchor_screen,
                                    crate::dock_window_transition::DockWindowTransitionCapturePolicy::SnapshotPreferred,
                                );
                            })),
                            true,
                            FloatingDockCloseFocusPolicy::PreserveCurrent,
                        )
                    };
                }
            }
        }
        true
    }

    /// Legacy `OnLeftButtonUp`.
    pub(crate) unsafe fn on_left_button_up(&mut self, _wp: windows::Win32::Foundation::WPARAM, lp: LPARAM) {
        if self.middle_button_widget_move {
            return;
        }
        let up_point = POINT {
            x: (lp.0 & 0xFFFF) as i16 as i32,
            y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
        };
        let mut drop_preview_mods = 0i32;
        let mut commit_visual_before_drop = false;
        self.hide_drag_hint_window();

        if self.lua_widget_panel_mouse_down
            && !self.lua_widget_panel_request.widget_id.is_empty()
        {
            let widget_id = self.lua_widget_panel_request.widget_id.clone();
            let content = self.get_lua_widget_panel_content_rect();
            let local_x = up_point.x - content.left;
            let local_y = up_point.y - content.top;
            if let Some(engine) = self.widget_engine.as_mut() {
                let host_input_handled =
                    engine.handle_host_input_pointer_up(&widget_id, local_x, local_y);
                if !host_input_handled && pt_in_rect(&content, up_point) {
                    engine.invoke_mouse_event(
                        &widget_id,
                        "onPanelMouseUp",
                        local_x,
                        local_y,
                        1,
                        0,
                    );
                    engine.invoke_mouse_event(
                        &widget_id,
                        "onPanelClick",
                        local_x,
                        local_y,
                        1,
                        0,
                    );
                }
            }
            self.lua_widget_panel_mouse_down = false;
            self.mouse_down = false;
            // SAFETY: releases the pointer capture owned by the press.
            let _ = unsafe { ReleaseCapture() };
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

        // Legacy: finish the search-box drag selection before anything else.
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
            searchable.update_search_pointer_selection(up_point, search_rect);
            searchable.end_search_pointer_selection();
            self.mouse_down = false;
            self.mouse_down_hit = None;
            self.mouse_down_widget_index = usize::MAX;
            // SAFETY: releases the pointer capture owned by the press.
            let _ = unsafe { ReleaseCapture() };
            // SAFETY: parks the IME at the host input position.
            unsafe { self.update_host_input_ime_position() };
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, false);
                }
            }
            return;
        }

        // Guide buttons open modal UI only after the initiating click releases.
        if self.pending_guide_action != WidgetHit::None {
            let pending_action = self.pending_guide_action;
            let widget_index = self.mouse_down_widget_index;
            let mut invoke = false;
            if widget_index < self.widgets.len()
                && self.widgets[widget_index].widget_type == crate::types::DesktopWidgetType::Guide
            {
                let data_ptr = &mut self.widgets[widget_index] as *mut crate::types::DesktopWidget;
                for instance in &mut self.widget_instances {
                    if instance.widget_data() != Some(data_ptr) {
                        continue;
                    }
                    if let crate::widgets::widget_base::WidgetInstance::Guide(guide) =
                        instance.as_mut()
                    {
                        invoke = guide.guide_hit_test_widget(up_point) == pending_action;
                        if invoke && pending_action == WidgetHit::GuideDetailsBtn {
                            guide.toggle_details();
                        }
                    }
                    break;
                }
            }
            let guide_bounds = if widget_index < self.widgets.len() {
                self.widgets[widget_index].bounds
            } else {
                RECT::default()
            };
            self.pending_guide_action = WidgetHit::None;
            self.mouse_down = false;
            self.mouse_down_hit = None;
            self.mouse_down_widget_index = usize::MAX;
            self.marquee_active = false;
            self.marquee_widget_index = usize::MAX;
            // SAFETY: releases the pointer capture owned by the press.
            let _ = unsafe { ReleaseCapture() };
            if guide_bounds.right > guide_bounds.left
                && guide_bounds.bottom > guide_bounds.top
                && !self.hwnd.0.is_null()
            {
                // SAFETY: plain invalidation of the guide bounds.
                let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&guide_bounds), false) };
            }
            if !invoke {
                return;
            }
            if pending_action == WidgetHit::GuideDetailsBtn {
                return;
            }
            let screen_point = self.client_to_screen_point(up_point);
            self.show_add_widget_menu(screen_point);
            return;
        }

        // Lua widget click: host input first, then the script callbacks.
        if !self.drag_session.is_active()
            && self.widget_action == WidgetAction::None
            && self.mouse_down
            && self.mouse_down_widget_index < self.widgets.len()
            && self.widgets[self.mouse_down_widget_index].widget_type
                == crate::types::DesktopWidgetType::LuaScript
        {
            let widget_index = self.mouse_down_widget_index;
            let widget = self.widgets[widget_index].clone();
            let frame = self.get_standalone_widget_frame_rect(&widget);
            let local_x = up_point.x - frame.left;
            let local_y = up_point.y - frame.top;
            if let Some(engine) = self.widget_engine.as_mut() {
                engine.ensure_widget_loaded(&widget.id, &widget.package_id);
            }
            let handled = self.widget_engine.as_mut().is_some_and(|engine| {
                engine.handle_host_input_pointer_up(&widget.id, local_x, local_y)
            });
            if handled {
                // SAFETY: parks the IME at the host input position.
                unsafe { self.update_host_input_ime_position() };
            } else if self.hit_test_standalone_widget(widget_index, up_point) == WidgetHit::Content
            {
                if let Some(engine) = self.widget_engine.as_mut() {
                    engine.invoke_mouse_event(
                        &widget.id,
                        "onMouseUp",
                        local_x,
                        local_y,
                        1,
                        0,
                    );
                    engine.invoke_mouse_event(
                        &widget.id,
                        "onClick",
                        local_x,
                        local_y,
                        1,
                        0,
                    );
                }
            }
            self.mouse_down = false;
            self.mouse_down_hit = None;
            self.mouse_down_widget_index = usize::MAX;
            self.marquee_active = false;
            self.marquee_widget_index = usize::MAX;
            // SAFETY: releases the pointer capture owned by the press.
            let _ = unsafe { ReleaseCapture() };
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe { let _ = InvalidateRect(Some(self.hwnd), None, false); };
            }
            return;
        }

        // ── Widget action completion ────────────────────────────
        if self.widget_action != WidgetAction::None && self.mouse_down_widget_index < self.widgets.len()
        {
            if self.widget_action == WidgetAction::Move {
                let moving_payload =
                    payload_for_widget_type(self.widgets[self.mouse_down_widget_index].widget_type);
                let can_collection_group = self.widget_collection_group_target_index < self.widgets.len()
                    && self.widgets[self.widget_collection_group_target_index].widget_type
                        == crate::types::DesktopWidgetType::CollectionGroup
                    && accepts_slot_drop(
                        SlotSurfaceKind::Desktop,
                        moving_payload,
                        SlotSurfaceKind::CollectionGroup,
                        DragRelation::CrossSurface,
                    );
                let can_file_group = self.widget_collection_group_target_index < self.widgets.len()
                    && self.widgets[self.widget_collection_group_target_index].widget_type
                        == crate::types::DesktopWidgetType::FileGroup
                    && accepts_slot_drop(
                        SlotSurfaceKind::Desktop,
                        moving_payload,
                        SlotSurfaceKind::FileGroup,
                        DragRelation::CrossSurface,
                    );
                let can_group = can_collection_group || can_file_group;
                let dock = if can_group {
                    None
                } else {
                    self.get_dock_container_at_point(up_point)
                };
                let can_dock = !can_group
                    && dock.is_some_and(|_| {
                        accepts_slot_drop(
                            SlotSurfaceKind::Desktop,
                            moving_payload,
                            SlotSurfaceKind::Dock,
                            DragRelation::CrossSurface,
                        )
                    });
                if can_group {
                    if can_collection_group {
                        self.add_collection_to_group(
                            self.mouse_down_widget_index,
                            self.widget_collection_group_target_index,
                            self.widget_collection_group_insert_index,
                        );
                    } else {
                        self.add_widget_to_file_group(
                            self.mouse_down_widget_index,
                            self.widget_collection_group_target_index,
                            self.widget_collection_group_insert_index,
                        );
                    }
                } else if can_dock {
                    let widget_index = self.mouse_down_widget_index;
                    let source = self
                        .widget_instances
                        .iter_mut()
                        .find_map(|instance| {
                            if instance.widget_data() == Some(&mut self.widgets[widget_index]) {
                                Some(instance.item_ptr())
                            } else {
                                None
                            }
                        });
                    if let Some(source) = source {
                        let mods = if unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000 != 0 {
                            MK_CONTROL
                        } else {
                            0
                        };
                        self.commit_dock_drop(
                            &[source],
                            crate::app::app_host::null_container_ptr(),
                            dock.unwrap_or(std::ptr::null_mut()),
                            self.widget_dock_insert_index,
                            mods,
                        );
                        self.save_layout_slots();
                        self.rebuild_containers_and_items();
                        self.layout_items();
                    }
                } else {
                    self.place_widget_with_displacement(
                        self.mouse_down_widget_index,
                        self.widget_preview_cell.clone(),
                        self.widget_preview_span,
                        true,
                    );
                }
            } else if self.widget_action == WidgetAction::Resize {
                self.place_widget_with_displacement(
                    self.mouse_down_widget_index,
                    self.widget_preview_cell.clone(),
                    self.widget_preview_span,
                    false,
                );
            }
            self.widget_action = WidgetAction::None;
            self.widget_dock_target = false;
            self.widget_dock_target_container = 0;
            self.widget_dock_insert_index = 0;
            self.widget_collection_group_target_index = usize::MAX;
            self.widget_collection_group_insert_index = usize::MAX;
            self.invalidate_drag_static_scene();
            self.mouse_down = false;
            self.mouse_down_hit = None;
            self.mouse_down_widget_index = usize::MAX;
            // SAFETY: releases the pointer capture owned by the press.
            let _ = unsafe { ReleaseCapture() };
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
            }
            return;
        }

        if !self.drag_session.is_active() {
            if unsafe { self.handle_dock_click_release(up_point) } {
                return;
            }
            self.dock_pressed_entry = usize::MAX;
            self.dock_pressed_frequent_item = usize::MAX;
            self.dock_pressed_running_app_key.clear();
            self.dock_pressed_window_action = DockClickAction::None;
            self.dock_pressed_target_window = HWND::default();
            self.dock_pressed_container = std::ptr::null_mut();
            if self.mouse_down_widget_index < self.widgets.len()
                && self.widgets[self.mouse_down_widget_index].widget_type
                    == crate::types::DesktopWidgetType::LuaScript
            {
                let widget_index = self.mouse_down_widget_index;
                let widget = self.widgets[widget_index].clone();
                let frame = self.get_standalone_widget_frame_rect(&widget);
                let local_x = up_point.x - frame.left;
                let local_y = up_point.y - frame.top;
                if let Some(engine) = self.widget_engine.as_mut() {
                    engine.ensure_widget_loaded(&widget.id, &widget.package_id);
                }
                let host_input_handled = self.widget_engine.as_mut().is_some_and(|engine| {
                    engine.handle_host_input_pointer_up(&widget.id, local_x, local_y)
                });
                if host_input_handled {
                    // SAFETY: parks the IME at the host input position.
                    unsafe { self.update_host_input_ime_position() };
                } else if self.hit_test_standalone_widget(widget_index, up_point)
                    == crate::widgets::widget_base::WidgetHit::Content
                {
                    if let Some(engine) = self.widget_engine.as_mut() {
                        engine.invoke_mouse_event(
                            &widget.id,
                            "onMouseUp",
                            local_x,
                            local_y,
                            1,
                            0,
                        );
                        engine.invoke_mouse_event(
                            &widget.id,
                            "onClick",
                            local_x,
                            local_y,
                            1,
                            0,
                        );
                    }
                }
            }
            if self.pending_ctrl_toggle_desktop_index < self.items.len() {
                self.items[self.pending_ctrl_toggle_desktop_index].selected = false;
            }
            self.pending_ctrl_toggle_desktop_index = usize::MAX;
            if let Some(pending) = self.pending_ctrl_toggle_widget_item.take() {
                // SAFETY: the pressed widget item lives during the click.
                let selected = unsafe { (*pending).is_selected() };
                unsafe { (*pending).set_selected(!selected) };
            }
            self.mouse_down = false;
            self.marquee_active = false;
            self.marquee_widget_index = usize::MAX;
            self.marquee_dock_folder_popup = false;
            self.dock_folder_popup_marquee_initial_selection.clear();
            self.nav_hover_side = 0;
            self.nav_auto_flip_dir = 0;
            self.mouse_down_hit = None;
            self.mouse_down_widget_index = usize::MAX;
            // SAFETY: releases the pointer capture owned by the press.
            let _ = unsafe { ReleaseCapture() };
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
            }
            return;
        }

        // Dock 项轻微拖动后仍落回原项时，按单击处理而不是吞掉本次操作。
        let dock_click_handled = unsafe { self.handle_dock_click_release(up_point) };

        if !dock_click_handled && !self.get_dock_drag_out_removal_hint(up_point).is_empty() {
            let drag_items = self.drag_session.items().to_vec();
            let removed = self.remove_dock_drag_out_items(&drag_items);
            self.clear_selection();
            self.end_drag_session();
            if removed {
                self.save_layout_slots();
                self.rebuild_containers_and_items();
                self.layout_items();
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
                }
            }
            unsafe { self.finish_left_button_up_cleanup() };
            return;
        }

        if !dock_click_handled {
            let target_container = self.drag_session.target_container();
            let target_region = self.drag_session.target_region();
            if target_container.is_some()
                && target_region != crate::core::slot::HitRegion::None
                && target_region != crate::core::slot::HitRegion::Blocked
            {
                drop_preview_mods = 0;
                if unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000 != 0 {
                    drop_preview_mods |= MK_CONTROL;
                }
                if unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } as u16 & 0x8000 != 0 {
                    drop_preview_mods |= MK_ALT;
                }
                if unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000 != 0 {
                    drop_preview_mods |= MK_SHIFT;
                }
                commit_visual_before_drop =
                    target_region == crate::core::slot::HitRegion::Handoff;
                if !commit_visual_before_drop {
                    let drop_preview = self.build_drop_preview_list_full(
                        self.drag_session.source_list(),
                        target_container.unwrap_or_else(crate::app::app_host::null_container_ptr),
                        self.drag_session.target_slot(),
                        target_region,
                        drop_preview_mods,
                        self.drag_session.current_point(),
                    );
                    commit_visual_before_drop = drop_preview.file_backed;
                }

                // Shell/file-backed drop handlers may synchronously show a
                // progress window. Commit their visual end up front, but keep
                // pure internal moves in the current frame.
                self.drag_session.deactivate_for_drop();
                self.mouse_down = false;
                self.mouse_down_hit = None;
                // SAFETY: releases the pointer capture owned by the drop.
                let _ = unsafe { ReleaseCapture() };
                if commit_visual_before_drop {
                    self.commit_drag_visual_end_before_shell_operation();
                }

                unsafe { self.finish_drag_drop(up_point, drop_preview_mods) };
                return;
            }
        }

        let _ = (drop_preview_mods, commit_visual_before_drop);
        if dock_click_handled {
            unsafe { self.finish_left_button_up_cleanup() };
        }
    }

    /// Drop branch of legacy `OnLeftButtonUp`.
    unsafe fn finish_drag_drop(&mut self, _up_point: POINT, mods: i32) {
        let source_items = self.drag_session.items().to_vec();
        let source = self.drag_session.source();
        let source_list = self.drag_session.source_list().clone();
        let current_point = self.drag_session.current_point();
        let target_region = self.drag_session.target_region();
        let target_slot = self.drag_session.target_slot();
        let source_is_dock_folder_popup = source
            .is_some_and(|origin| self.is_dock_folder_popup_container(origin));
        let target_container_is_dock_folder_popup = self
            .drag_session
            .target_container()
            .is_some_and(|target| self.is_dock_folder_popup_container(target));
        if let (crate::core::slot::HitRegion::Handoff, Some(slot)) = (target_region, target_slot) {
            let target_item = if slot.is_null() {
                None
            } else {
                // SAFETY: the target slot lives during the drop.
                unsafe { (*slot).item() }
            };
            if let Some(target_item) = target_item {
                // Dock-entry targets: collection drop and Dock -> desktop moves.
                if !target_item.is_null() {
                    let kind = unsafe { (*target_item).kind() };
                    if kind == ItemKind::DockEntry {
                        let entry_index =
                            unsafe { (*(target_item as *mut crate::core::dock::DockEntryItem)).entry_index() };
                        if entry_index < self.dock_entries.len()
                            && self.dock_entries[entry_index].entry_type
                                == DockEntryType::Collection
                        {
                            let executed = self.drop_items_into_dock_collection(
                                &source_items,
                                source.unwrap_or_else(crate::app::app_host::null_container_ptr),
                                target_item as *mut crate::core::dock::DockEntryItem,
                                mods,
                            );
                            self.save_layout_slots();
                            self.clear_selection();
                            self.end_drag_session();
                            if self.dock_folder_popup_open {
                                self.refresh_dock_folder_popup();
                            }
                            if executed {
                                self.rebuild_containers_and_items();
                                self.layout_items();
                                if !self.hwnd.0.is_null() {
                                    // SAFETY: plain invalidation of the overlay window.
                                    let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
                                }
                            }
                            unsafe { self.finish_left_button_up_cleanup() };
                            return;
                        }
                    }
                    let source_is_dock = source.is_some_and(|origin| {
                        self.dock_container_ptrs
                            .iter()
                            .any(|dock| !dock.is_null() && std::ptr::eq(*dock, origin))
                    });
                    let target_path = unsafe { (*target_item).path() };
                    if source_is_dock
                        && !target_path.is_empty()
                        && target_path
                            .eq_ignore_ascii_case(crate::constants::DESKTOP_ICON_CLSID_RECYCLE_BIN)
                    {
                        self.move_dock_items_to_desktop(
                            &source_items,
                            self.cell_from_point_for_drag(current_point),
                        );
                        self.save_layout_slots();
                        self.clear_selection();
                        self.end_drag_session();
                        unsafe { self.finish_left_button_up_cleanup() };
                        return;
                    }

                    let source_paths = source_list.file_paths();
                    let target_is_recycle_bin = !target_path.is_empty()
                        && target_path
                            .eq_ignore_ascii_case(crate::constants::DESKTOP_ICON_CLSID_RECYCLE_BIN);
                    let target_attributes = if target_path.is_empty() {
                        u32::MAX
                    } else {
                        let wide = wide_z(&target_path);
                        // SAFETY: plain path query.
                        unsafe {
                            windows::Win32::Storage::FileSystem::GetFileAttributesW(
                                windows::core::PCWSTR(wide.as_ptr()),
                            )
                        }
                    };
                    if !source_paths.is_empty() && target_is_recycle_bin {
                        let steps = vec![ShellFileOperationStep {
                            function: FO_DELETE,
                            sources: source_paths,
                            destination: String::new(),
                            flags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION).0 as u16,
                        }];
                        self.queue_shell_file_operation(
                            steps,
                            Some(Box::new(move |app: &mut DesktopApp, succeeded: bool| {
                                if succeeded {
                                    app.reload_items();
                                    if (source_is_dock_folder_popup
                                        || target_container_is_dock_folder_popup)
                                        && app.dock_folder_popup_open
                                    {
                                        app.refresh_dock_folder_popup();
                                    }
                                }
                            })),
                        );
                        self.save_layout_slots();
                        self.clear_selection();
                        self.end_drag_session();
                        unsafe { self.finish_left_button_up_cleanup() };
                        return;
                    }
                    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
                    if !source_paths.is_empty()
                        && target_attributes != u32::MAX
                        && (target_attributes & FILE_ATTRIBUTE_DIRECTORY) != 0
                    {
                        let mut key_state = MK_LBUTTON;
                        if (mods & MK_CONTROL) != 0 {
                            key_state |= MK_CONTROL as u32;
                        }
                        if (mods & MK_ALT) != 0 {
                            key_state |= MK_ALT as u32;
                        }
                        if (mods & MK_SHIFT) != 0 {
                            key_state |= MK_SHIFT as u32;
                        }
                        let selected_effect = self.choose_drop_effect(
                            key_state,
                            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
                        );
                        let action = if selected_effect
                            == DROPEFFECT_LINK
                        {
                            DropAction::Link
                        } else if selected_effect
                            == DROPEFFECT_COPY
                        {
                            DropAction::Copy
                        } else {
                            DropAction::Move
                        };
                        let file_sources: DragSourceList = source_list.clone();
                        if action == DropAction::Link {
                            let succeeded =
                                self.materialize_files_to_folder(&file_sources, &target_path, action, None);
                            if succeeded {
                                self.reload_items();
                                if (source_is_dock_folder_popup
                                    || target_container_is_dock_folder_popup)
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
                                Some(Box::new(move |app: &mut DesktopApp, succeeded: bool| {
                                    if succeeded {
                                        app.reload_items();
                                        if (source_is_dock_folder_popup
                                            || target_container_is_dock_folder_popup)
                                            && app.dock_folder_popup_open
                                        {
                                            app.refresh_dock_folder_popup();
                                        }
                                    }
                                })),
                            );
                        }
                        self.save_layout_slots();
                        self.clear_selection();
                        self.end_drag_session();
                        unsafe { self.finish_left_button_up_cleanup() };
                        return;
                    }
                    if let Some(data_obj) = self.create_data_object_for_items(&source_items) {
                        if let Some(drop_target) = self.shell_drop_target_for_item(target_item) {
                            let screen = self.client_to_screen_point(current_point);
                            let pointl = windows::Win32::Foundation::POINTL { x: screen.x, y: screen.y };
                            let mut effect = DROPEFFECT_COPY
                                | DROPEFFECT_MOVE
                                | DROPEFFECT_LINK;
                            let mut key_state = MK_LBUTTON;
                            if (mods & MK_CONTROL) != 0 {
                                key_state |= MK_CONTROL as u32;
                            }
                            if (mods & MK_ALT) != 0 {
                                key_state |= MK_ALT as u32;
                            }
                            if (mods & MK_SHIFT) != 0 {
                                key_state |= MK_SHIFT as u32;
                            }
                            let shell_key_state =
                                windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(key_state);
                            // SAFETY: OLE drop target call sequence.
                            unsafe {
                                if drop_target
                                    .DragEnter(&data_obj, shell_key_state, pointl, &mut effect)
                                    .is_ok()
                                {
                                    let _ =
                                        drop_target.DragOver(shell_key_state, pointl, &mut effect);
                                    let _ =
                                        drop_target.Drop(&data_obj, shell_key_state, pointl, &mut effect);
                                }
                            }
                        }
                        self.save_layout_slots();
                        self.clear_selection();
                        self.end_drag_session();
                        self.reload_items();
                        if (source_is_dock_folder_popup
                            || target_container_is_dock_folder_popup)
                            && self.dock_folder_popup_open
                        {
                            self.refresh_dock_folder_popup();
                        }
                        unsafe { self.finish_left_button_up_cleanup() };
                        return;
                    }
                }
            }
        }

        if let Some(target_container) = self.drag_session.target_container() {
            let needs_reload = unsafe { (*target_container).needs_shell_reload_after_drop() };
            // SAFETY: identical slice layout; only the trait-object lifetime is
            // shortened to this call's borrow.
            let source_items_ref: &[*mut dyn Item] =
                unsafe { std::mem::transmute(source_items.as_slice()) };
            // SAFETY: the target container lives during the drop.
            unsafe {
                (*target_container).on_items_dropped(
                    source_items_ref,
                    source.unwrap_or_else(crate::app::app_host::null_container_ptr),
                    target_slot.unwrap_or(std::ptr::null_mut()),
                    target_region,
                    mods,
                );
            }
            self.save_layout_slots();
            self.clear_selection();
            self.end_drag_session();
            if (source_is_dock_folder_popup || target_container_is_dock_folder_popup)
                && self.dock_folder_popup_open
            {
                if target_container_is_dock_folder_popup {
                    self.commit_dock_folder_popup_state_to_source();
                }
                self.refresh_dock_folder_popup();
            }
            if needs_reload {
                self.rebuild_containers_and_items();
                self.reload_items();
            } else {
                self.apply_page_mapping();
                self.rebuild_containers_and_items();
                self.layout_items();
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
                }
            }
        }
        unsafe { self.finish_left_button_up_cleanup() };
    }

    /// Shared `cleanup:` tail of legacy `OnLeftButtonUp`.
    unsafe fn finish_left_button_up_cleanup(&mut self) {
        self.end_drag_session();
        self.popup_mouse_down_item = None;
        self.popup_drag_target_slot = None;
        self.dock_folder_popup_marquee_initial_selection.clear();
        self.dock_folder_popup_drag_items.clear();
        self.pending_ctrl_toggle_desktop_index = usize::MAX;
        self.pending_ctrl_toggle_widget_item = None;
        self.popup_dwell_controller.reset();
        if !self.hwnd.0.is_null() {
            // SAFETY: kills the dwell timer owned by the overlay window.
            unsafe {
                let _ = KillTimer(
                    Some(self.hwnd),
                    crate::constants::COLLECTION_POPUP_DWELL_TIMER_ID,
                );
            }
        }
        self.nav_hover_side = 0;
        self.nav_auto_flip_dir = 0;
        self.nav_auto_flip_tick = 0;
        self.mouse_down = false;
        self.mouse_down_hit = None;
        self.dock_pressed_entry = usize::MAX;
        self.dock_pressed_frequent_item = usize::MAX;
        self.dock_pressed_running_app_key.clear();
        self.dock_pressed_window_action = DockClickAction::None;
        self.dock_pressed_target_window = HWND::default();
        self.dock_pressed_container = std::ptr::null_mut();
        self.marquee_widget_index = usize::MAX;
        self.marquee_dock_folder_popup = false;
        // SAFETY: releases the pointer capture owned by the press.
        let _ = unsafe { ReleaseCapture() };
    }

    /// Legacy `OnMiddleButtonUp`.
    pub(crate) unsafe fn on_middle_button_up(&mut self, wp: windows::Win32::Foundation::WPARAM, lp: LPARAM) {
        if !self.middle_button_widget_move {
            return;
        }
        self.middle_button_widget_move = false;
        unsafe { self.on_left_button_up(wp, lp) };
    }
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
