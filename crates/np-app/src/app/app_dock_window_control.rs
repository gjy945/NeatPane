//! Port of the legacy `src/app/app_dock_window_control.cpp`.
//!
//! Dock window closing, hover-preview collection and preview target
//! resolution. The WinEvent observer half lives with
//! `app_taskbar_integration.cpp`.

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetWindowTextW, GetWindowThreadProcessId, IsWindow, GA_ROOT,
};

use crate::app::desktop_app::{
    DesktopApp, DockAppIdentity, DockAppIdentityKind, DockWindowPreviewTarget,
    DockWindowVisualState,
};
use crate::app::dock_platform_helpers::{
    dock_window_matches_app_identity, is_dock_task_window, query_dock_window_executable_path,
    request_dock_window_close,
};
use crate::constants::{
    DOCK_WINDOW_CLOSE_PENDING_TIMEOUT_MS, DOCK_WINDOW_PREVIEW_HOVER_TIMER_ID,
};
use crate::core::item::Item;
use crate::dock_window_preview::DockWindowPreviewItem;
use crate::dock_window_rules::should_follow_dock_preview_anchor;
use crate::types::{DockEntryType, DesktopItem};
use crate::utils::to_upper_invariant;

/// Legacy `DockItemWindowKey`.
#[must_use]
pub(crate) fn dock_item_window_key(item: &DesktopItem) -> String {
    to_upper_invariant(if item.layout_key.is_empty() {
        &item.parsing_name
    } else {
        &item.layout_key
    })
}

fn path_file_name(path: &str) -> &str {
    path.rfind(['\\', '/'])
        .map_or(path, |index| &path[index + 1..])
}

fn rect_equal(first: &RECT, second: &RECT) -> bool {
    first.left == second.left
        && first.top == second.top
        && first.right == second.right
        && first.bottom == second.bottom
}

impl DesktopApp {
    /// Legacy `PruneDockPendingCloseWindows`.
    pub(crate) fn prune_dock_pending_close_windows(&mut self) {
        // SAFETY: plain tick count query.
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
        self.dock_pending_close_windows.retain(|window, closed_at| {
            let handle = HWND(*window as *mut core::ffi::c_void);
            !handle.0.is_null()
                && unsafe { IsWindow(Some(handle)) }.as_bool()
                && now.saturating_sub(*closed_at) < DOCK_WINDOW_CLOSE_PENDING_TIMEOUT_MS
        });
    }

    /// Legacy `IsDockWindowClosePending`.
    pub(crate) fn is_dock_window_close_pending(&mut self, window: HWND) -> bool {
        self.prune_dock_pending_close_windows();
        if window.0.is_null() {
            return false;
        }
        // SAFETY: plain ancestor query.
        let mut root = unsafe { GetAncestor(window, GA_ROOT) };
        if root.0.is_null() {
            root = window;
        }
        self.dock_pending_close_windows
            .contains_key(&(root.0 as isize))
    }

    /// Legacy `IsDockAppClosePending`.
    pub(crate) fn is_dock_app_close_pending(&mut self, identity: &DockAppIdentity) -> bool {
        if identity.kind == DockAppIdentityKind::None {
            return false;
        }
        self.prune_dock_pending_close_windows();
        self.dock_pending_close_windows
            .keys()
            .any(|window| {
                let handle = HWND(*window as *mut core::ffi::c_void);
                dock_window_matches_app_identity(handle, identity)
            })
    }

    /// Legacy `RequestTrackedDockWindowClose`.
    pub(crate) fn request_tracked_dock_window_close(&mut self, window: HWND) -> bool {
        // SAFETY: plain window query.
        if window.0.is_null() || !unsafe { IsWindow(Some(window)) }.as_bool() {
            return false;
        }
        // SAFETY: plain ancestor query.
        let mut root = unsafe { GetAncestor(window, GA_ROOT) };
        if root.0.is_null() {
            root = window;
        }

        self.cancel_dock_window_activation_observation(root);
        // SAFETY: plain tick count query.
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
        self.dock_pending_close_windows
            .insert(root.0 as isize, now);
        if request_dock_window_close(root) {
            return true;
        }

        self.dock_pending_close_windows.remove(&(root.0 as isize));
        false
    }

    /// Legacy `CollectDockWindowPreviewItems`.
    pub(crate) fn collect_dock_window_preview_items(
        &mut self,
        identity: &DockAppIdentity,
        include_cloaked: bool,
    ) -> Vec<DockWindowPreviewItem> {
        self.prune_dock_pending_close_windows();
        // SAFETY: plain process id query.
        let current_process = unsafe { GetCurrentProcessId() };
        let mut items = Vec::new();
        for window in crate::utils::enum_top_level_windows() {
            if !is_dock_task_window(window)
                || self
                    .dock_pending_close_windows
                    .contains_key(&(window.0 as isize))
            {
                continue;
            }

            let mut process_id: u32 = 0;
            // SAFETY: plain window query.
            unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
            if process_id == 0 || process_id == current_process {
                continue;
            }

            let mut cloaked: u32 = 0;
            // SAFETY: writable attribute buffer.
            let cloaked_ok = unsafe {
                DwmGetWindowAttribute(
                    window,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                )
            }
            .is_ok();
            if cloaked_ok && cloaked != 0 && !include_cloaked {
                continue;
            }
            if !dock_window_matches_app_identity(window, identity) {
                continue;
            }

            let mut title_buffer = [0u16; 512];
            // SAFETY: writable title buffer.
            let length = unsafe { GetWindowTextW(window, &mut title_buffer) };
            let mut title = String::from_utf16_lossy(&title_buffer[..length.max(0) as usize]);
            if title.is_empty() {
                let executable_path = query_dock_window_executable_path(window);
                title = path_file_name(&executable_path).to_string();
            }
            items.push(DockWindowPreviewItem { window, title });
        }
        items
    }

    /// Legacy `CloseDockWindowFromPreview`.
    pub(crate) fn close_dock_window_from_preview(&mut self, window: HWND) {
        self.dismiss_dock_window_preview_until_leave();
        self.request_tracked_dock_window_close(window);
        self.refresh_dock_running_windows(true, HWND::default());
    }

    /// Legacy `CloseDockApplicationWindows`.
    pub(crate) fn close_dock_application_windows(&mut self, identity: &DockAppIdentity) {
        self.dismiss_dock_window_preview_until_leave();
        let windows = self.collect_dock_window_preview_items(identity, true);
        for item in &windows {
            self.request_tracked_dock_window_close(item.window);
        }
        self.refresh_dock_running_windows(true, HWND::default());
    }

    /// Legacy `ResolveDockWindowPreviewTarget`.
    pub(crate) fn resolve_dock_window_preview_target(
        &mut self,
        client_point: POINT,
        target: &mut DockWindowPreviewTarget,
    ) -> bool {
        *target = DockWindowPreviewTarget::default();

        let Some(dock) = self.get_dock_container_at_point(client_point) else {
            return false;
        };
        // SAFETY: the container is owned by the app runtime tree.
        if !unsafe { &*dock }.contains_interactive_point(client_point) {
            return false;
        }
        target.floating_layer =
            self.floating_dock_visible && dock == self.floating_dock_container;

        let mut anchor = RECT::default();
        let mut found = false;
        // SAFETY: the container is owned by the app runtime tree.
        let dock_ref = unsafe { &mut *dock };
        if let Some(running) = dock_ref.running_item_at_point(client_point) {
            // SAFETY: the item is owned by the container.
            let running = unsafe { &*running };
            let index = running.running_index();
            if index < self.dock_unpinned_running_apps.len() {
                let app = &self.dock_unpinned_running_apps[index];
                target.identity.executable_path = app.executable_path.clone();
                target.identity.app_user_model_id = app.app_user_model_id.clone();
                target.identity.kind = if !target.identity.app_user_model_id.is_empty() {
                    DockAppIdentityKind::Applications
                } else {
                    DockAppIdentityKind::Executable
                };
                anchor = running.bounds();
                found = true;
            }
        } else if let Some(entry) = dock_ref.entry_at_point(client_point) {
            // SAFETY: the item is owned by the container.
            let entry = unsafe { &*entry };
            let entry_index = entry.entry_index();
            if entry_index < self.dock_entries.len()
                && self.dock_entries[entry_index].entry_type == DockEntryType::DesktopItem
            {
                let item_index =
                    self.find_item_index_by_key(&self.dock_entries[entry_index].reference);
                if let Some(item_index) = item_index {
                    if self.get_dock_window_visual_state(item_index)
                        != DockWindowVisualState::Closed
                    {
                        target.identity = self.resolve_dock_app_identity(item_index);
                        anchor = entry.bounds();
                        found = target.identity.kind != DockAppIdentityKind::None;
                    }
                }
            }
        } else if let Some(frequent) = dock_ref.frequent_item_at_point(client_point) {
            // SAFETY: the item is owned by the container.
            let frequent = unsafe { &*frequent };
            let item_index = frequent.item_index();
            if item_index < self.items.len()
                && self.get_dock_window_visual_state(item_index)
                    != DockWindowVisualState::Closed
            {
                target.identity = self.resolve_dock_app_identity(item_index);
                anchor = frequent.bounds();
                found = target.identity.kind != DockAppIdentityKind::None;
            }
        }

        if !found {
            return false;
        }
        // SAFETY: the container is owned by the app runtime tree.
        anchor = unsafe { &mut *dock }.get_element_visual_rect(anchor, client_point);
        target.identity_key =
            crate::app::dock_platform_helpers::dock_window_preview_identity_key(&target.identity);
        if target.identity_key.is_empty() {
            return false;
        }

        target.anchor_screen = anchor;
        let mut points = [
            POINT {
                x: target.anchor_screen.left,
                y: target.anchor_screen.top,
            },
            POINT {
                x: target.anchor_screen.right,
                y: target.anchor_screen.bottom,
            },
        ];
        // SAFETY: two writable points mapped from client to screen space.
        unsafe {
            windows::Win32::Graphics::Gdi::MapWindowPoints(Some(self.hwnd), None, &mut points);
        }
        target.anchor_screen = RECT {
            left: points[0].x,
            top: points[0].y,
            right: points[1].x,
            bottom: points[1].y,
        };
        target.target_token =
            crate::app::dock_platform_helpers::dock_window_preview_target_token(
                &target.identity_key,
            );
        !target.target_token.is_empty()
    }

    /// Legacy `UpdateDockWindowPreview`.
    pub(crate) fn update_dock_window_preview(&mut self, client_point: POINT) {
        if self.dock_window_preview.is_none() {
            return;
        }
        if !self.general_settings.dock_enabled || self.drag_session.is_active() {
            self.hide_dock_window_preview();
            return;
        }

        let mut target = DockWindowPreviewTarget::default();
        let has_target = self.resolve_dock_window_preview_target(client_point, &mut target);
        let preview_visible = self
            .dock_window_preview
            .as_ref()
            .is_some_and(|preview| preview.is_visible());
        let preview_matches_target =
            has_target && self.dock_window_preview_key == target.target_token;
        // The target token covers only the app identity. Dock magnification
        // keeps shifting the icon's visual rect while the preview is open, so
        // a matching identity with a moved anchor must follow in place instead
        // of tearing the preview down and re-showing it.
        if preview_matches_target && preview_visible {
            let anchor_changed =
                !rect_equal(&self.dock_window_preview_anchor_screen, &target.anchor_screen);
            if should_follow_dock_preview_anchor(
                preview_visible,
                preview_matches_target,
                anchor_changed,
            ) {
                if let Some(preview) = self.dock_window_preview.as_mut() {
                    preview.update_anchor(target.anchor_screen, self.dock_settings.position);
                }
                self.dock_window_preview_anchor_screen = target.anchor_screen;
            }
        }
        let transition = self.dock_window_preview_hover.update_target(
            if has_target {
                &target.target_token
            } else {
                ""
            },
            preview_visible,
            preview_matches_target,
        );

        if transition.cancel_timer && !self.hwnd.0.is_null() {
            // SAFETY: plain timer removal on the overlay window.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                    Some(self.hwnd),
                    DOCK_WINDOW_PREVIEW_HOVER_TIMER_ID,
                );
            }
        }
        if transition.keep_preview_visible {
            if let Some(preview) = self.dock_window_preview.as_mut() {
                preview.keep_visible();
            }
        }
        if transition.schedule_preview_hide {
            if let Some(preview) = self.dock_window_preview.as_mut() {
                preview.schedule_hide();
            }
        }
        if transition.arm_timer && !self.hwnd.0.is_null() {
            // SAFETY: plain timer registration on the overlay window.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SetTimer(
                    Some(self.hwnd),
                    DOCK_WINDOW_PREVIEW_HOVER_TIMER_ID,
                    crate::app::dock_platform_helpers::query_dock_window_preview_hover_time(),
                    None,
                );
            }
        }
    }

    /// Legacy `OnDockWindowPreviewHoverTimer`.
    pub(crate) fn on_dock_window_preview_hover_timer(&mut self) {
        if self.hwnd.0.is_null() || self.dock_window_preview.is_none() {
            return;
        }
        // SAFETY: plain timer removal on the overlay window.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                Some(self.hwnd),
                DOCK_WINDOW_PREVIEW_HOVER_TIMER_ID,
            );
        }

        let mut cursor_screen = POINT::default();
        // SAFETY: writable cursor point.
        let _ = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor_screen)
        };
        let mut cursor_client = cursor_screen;
        // SAFETY: plain coordinate conversion for the overlay window.
        let _ = unsafe {
            windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut cursor_client)
        };

        let mut target = DockWindowPreviewTarget::default();
        let has_target = self.general_settings.dock_enabled
            && !self.drag_session.is_active()
            && self.resolve_dock_window_preview_target(cursor_client, &mut target);
        let observed_token = if has_target {
            target.target_token.clone()
        } else {
            String::new()
        };
        if !self
            .dock_window_preview_hover
            .consume_timer(&observed_token)
        {
            self.update_dock_window_preview(cursor_client);
            return;
        }

        let preview_items = self.collect_dock_window_preview_items(&target.identity, false);
        if preview_items.is_empty() {
            return;
        }
        self.dock_window_preview_key = target.target_token.clone();
        self.dock_window_preview_anchor_screen = target.anchor_screen;
        let light_theme = self.is_light_content_theme();
        let dock_layer_owner = if target.floating_layer {
            Some(self.floating_dock_hwnd)
        } else {
            None
        };
        if let Some(preview) = self.dock_window_preview.as_mut() {
            preview.show(
                &preview_items,
                target.anchor_screen,
                self.dock_settings.position,
                light_theme,
                dock_layer_owner,
            );
            if preview.is_visible() {
                self.dock_window_preview_hover
                    .mark_preview_shown(&target.target_token);
            }
        }
    }

    /// Legacy `HideDockWindowPreview`.
    pub(crate) fn hide_dock_window_preview(&mut self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: plain timer removal on the overlay window.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                    Some(self.hwnd),
                    DOCK_WINDOW_PREVIEW_HOVER_TIMER_ID,
                );
            }
        }
        if let Some(preview) = self.dock_window_preview.as_mut() {
            preview.hide();
        }
        self.dock_window_preview_hover.reset();
        self.dock_window_preview_key.clear();
        self.dock_window_preview_anchor_screen = RECT::default();
    }

    /// Legacy `DismissDockWindowPreviewUntilLeave`.
    pub(crate) fn dismiss_dock_window_preview_until_leave(&mut self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: plain timer removal on the overlay window.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                    Some(self.hwnd),
                    DOCK_WINDOW_PREVIEW_HOVER_TIMER_ID,
                );
            }
        }
        self.dock_window_preview_hover.suppress_for_activation();
        if let Some(preview) = self.dock_window_preview.as_mut() {
            preview.hide();
        }
        self.dock_window_preview_key.clear();
        self.dock_window_preview_anchor_screen = RECT::default();
    }
}
