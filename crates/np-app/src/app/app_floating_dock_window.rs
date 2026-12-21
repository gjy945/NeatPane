//! Port of the legacy `src/app/app_floating_dock_window.cpp`.
//!
//! Floating-Dock window, composition surface and bounds management.

use windows::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRoundRectRgn, DeleteObject, MonitorFromPoint, SetWindowRgn,
    MONITOR_DEFAULTTONEAREST, RGN_OR,
};
use windows::Win32::System::Ole::RegisterDragDrop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, GetWindowRect, IsWindow,
    IsWindowVisible, SetWindowPos, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE,
    SWP_NOZORDER, SWP_SHOWWINDOW, WINDOW_EX_STYLE as Win32WindowExStyle, WS_EX_TOPMOST, WS_POPUP,
};

use crate::app::desktop_app::DesktopApp;
use crate::constants::FLOATING_DOCK_WINDOW_CLASS_NAME;
use crate::core::dock::DockContainer;
use crate::floating_dock_rules::{
    desktop_rect_to_window_rect, expand_for_border_overdraw, expand_host_for_title_layer,
    reserve_collection_popup_envelope, should_floating_dock_be_topmost, union_non_empty_rects,
    WINDOW_EX_STYLE,
};

fn window_valid(window: HWND) -> bool {
    !window.0.is_null() && unsafe { IsWindow(Some(window)) }.as_bool()
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn point_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `CreateFloatingDockWindow`.
    pub(crate) unsafe fn create_floating_dock_window(&mut self) -> bool {
        if window_valid(self.floating_dock_hwnd) {
            return true;
        }

        let class = wide_z(FLOATING_DOCK_WINDOW_CLASS_NAME);
        let title = crate::l10n::tr_w("app.settings.dock_bar");
        // SAFETY: creates the floating host owned by this app.
        let created = unsafe {
            CreateWindowExW(
                Win32WindowExStyle(WINDOW_EX_STYLE),
                windows::core::PCWSTR(class.as_ptr()),
                windows::core::PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(self.instance),
                Some(self as *mut Self as *const core::ffi::c_void),
            )
        };
        let Ok(hwnd) = created else {
            return false;
        };
        self.floating_dock_hwnd = hwnd;

        let adapter = self.ensure_ole_drag_drop_adapter();
        self.floating_dock_drop_target_registered = adapter.is_some_and(|adapter| {
            // SAFETY: OLE registration on the floating host.
            unsafe { RegisterDragDrop(self.floating_dock_hwnd, &adapter) }.is_ok()
        });
        let disable_transitions = windows::core::BOOL::from(true);
        // SAFETY: plain DWM attribute update.
        let _ = unsafe {
            DwmSetWindowAttribute(
                self.floating_dock_hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const disable_transitions).cast(),
                std::mem::size_of::<windows::core::BOOL>() as u32,
            )
        };
        true
    }

    /// Legacy `ResetFloatingDockCompositionResources`.
    pub(crate) fn reset_floating_dock_composition_resources(&mut self) {
        self.floating_dock_frame_ready = false;
        self.brush_cache.borrow_mut().clear();
        self.brush_cache_context.set(0);
        if let Some(visual) = self.floating_dock_dcomp_visual.as_ref() {
            // SAFETY: clearing the composed content.
            let _ = unsafe {
                let no_content: Option<&windows::core::IUnknown> = None;
                visual.SetContent(no_content)
            };
        }
        if let Some(visual) = self.floating_dock_desktop_cache_visual.as_ref() {
            // SAFETY: clearing the composed content.
            let _ = unsafe {
                let no_content: Option<&windows::core::IUnknown> = None;
                visual.SetContent(no_content)
            };
        }
        if let Some(effect) = self.floating_dock_desktop_cache_effect.as_ref() {
            // SAFETY: the effect group is live.
            let _ = unsafe { effect.SetOpacity2(0.0) };
        }
        self.floating_dock_dcomp_surface = None;
        self.floating_dock_comp_width = 0;
        self.floating_dock_comp_height = 0;
    }

    /// Legacy `EnsureFloatingDockDesktopCacheVisual`.
    pub(crate) fn ensure_floating_dock_desktop_cache_visual(
        &mut self,
    ) -> windows::core::Result<()> {
        let Some(device) = self.dcomp_device.as_ref() else {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_UNEXPECTED,
            ));
        };
        if self.dcomp_visual.is_none() {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_UNEXPECTED,
            ));
        }
        if self.floating_dock_desktop_cache_visual.is_none() {
            // SAFETY: creates a child visual and its opacity effect.
            let visual = unsafe { device.CreateVisual() }?;
            let effect = unsafe { device.CreateEffectGroup() }?;
            unsafe { effect.SetOpacity2(0.0) }?;
            unsafe { visual.SetEffect(&effect) }?;
            let root = self
                .dcomp_visual
                .as_ref()
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            unsafe {
                root.AddVisual(
                    &visual,
                    true,
                    None::<&windows::Win32::Graphics::DirectComposition::IDCompositionVisual>,
                )
            }?;
            self.floating_dock_desktop_cache_visual = Some(visual);
            self.floating_dock_desktop_cache_effect = Some(effect);
        }

        let Some(visual) = self.floating_dock_desktop_cache_visual.as_ref() else {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_UNEXPECTED,
            ));
        };
        unsafe { visual.SetOffsetX2(self.floating_dock_source_rect.left as f32) }?;
        unsafe { visual.SetOffsetY2(self.floating_dock_source_rect.top as f32) }?;
        Ok(())
    }

    /// Legacy `FinalizeFloatingDockBackdropCleanup`.
    pub(crate) unsafe fn finalize_floating_dock_backdrop_cleanup(&mut self, commit_token: usize) {
        if commit_token != 0
            && self.floating_dock_desktop_commit_pending
            && commit_token as u64 == self.floating_dock_backdrop_commit_token
        {
            self.floating_dock_desktop_commit_pending = false;
            unsafe { self.finish_floating_dock_close_handoff() };
            return;
        }
        if commit_token != 0
            && self.floating_dock_reveal_commit_pending
            && commit_token as u64 == self.floating_dock_backdrop_commit_token
        {
            self.floating_dock_reveal_commit_pending = false;
            return;
        }
        if commit_token != 0
            && (!self.floating_dock_backdrop_cleanup_pending
                || commit_token as u64 != self.floating_dock_backdrop_commit_token)
        {
            return;
        }
        if commit_token != 0 && self.floating_dock_close_pending {
            self.floating_dock_backdrop_cleanup_pending = false;
            unsafe { self.complete_floating_dock_close_handoff() };
            return;
        }
        self.floating_dock_backdrop_cleanup_pending = false;
        self.floating_dock_backdrop_compositor.set_visible(false);
        self.floating_dock_backdrop_compositor.reset();
        let had_composition_surface = self.floating_dock_dcomp_surface.is_some();
        self.reset_floating_dock_composition_resources();
        if had_composition_surface && self.dcomp_device.is_some() {
            // The target can release its last full-size surface only after the
            // backdrop ownership transaction has completed. Releasing it in
            // the close call raced WinComp and exposed a one-frame glass hole.
            let _ = unsafe { self.commit_composition_frame() };
            if !self.wait_for_composition_presentation("Floating Dock release surface") {
                crate::utils::write_diagnostic_log_entry(
                    "FloatingDock release surface commit FAILED",
                    crate::utils::DiagnosticLogLevel::Error,
                );
            }
        }
    }

    /// Legacy `DestroyFloatingDockWindow`.
    pub(crate) unsafe fn destroy_floating_dock_window(&mut self) {
        if self.floating_dock_hover_tail_token != 0 {
            self.scheduler.cancel(self.floating_dock_hover_tail_token);
            self.floating_dock_hover_tail_token = 0;
        }
        self.floating_dock_hover_target_owner = std::ptr::null_mut();
        self.floating_dock_hover_target_index = 0;
        self.floating_dock_hover_target_kind = 0;
        unsafe {
            self.end_floating_dock_keyboard_session(
                crate::app::desktop_app::FloatingDockCloseFocusPolicy::PreserveCurrent,
            )
        };
        self.floating_dock_backdrop_commit_token =
            self.floating_dock_backdrop_commit_token.wrapping_add(1);
        self.floating_dock_backdrop_cleanup_pending = false;
        self.floating_dock_reveal_commit_pending = false;
        self.floating_dock_desktop_commit_pending = false;
        self.floating_dock_close_pending = false;
        self.floating_dock_post_close_action = None;
        self.floating_dock_pointer_present_pending = false;
        self.shell_popup_menu_layer_depth = 0;
        self.floating_dock_hover_handoff_pending = false;
        self.floating_dock_hover_handoff_rect = RECT::default();
        self.floating_dock_close_desktop_rect = RECT::default();
        self.floating_dock_visible = false;
        self.floating_dock_desktop_copy_suppressed = false;
        self.floating_dock_reveal_pending = false;
        self.floating_dock_container = std::ptr::null_mut();
        self.floating_dock_monitor = 0;
        self.floating_dock_source_rect = RECT::default();
        self.floating_dock_rect = RECT::default();
        self.floating_dock_popup_rect = RECT::default();
        self.floating_dock_tooltip_rect = RECT::default();
        self.floating_dock_desktop_backdrop_handoff_rect = RECT::default();
        self.floating_dock_backdrop_compositor.reset();
        if self.floating_dock_drop_target_registered && window_valid(self.floating_dock_hwnd) {
            // SAFETY: matching `RegisterDragDrop`.
            let _ = unsafe { windows::Win32::System::Ole::RevokeDragDrop(self.floating_dock_hwnd) };
        }
        self.floating_dock_drop_target_registered = false;
        self.reset_floating_dock_composition_resources();
        if let (Some(root), Some(cache)) = (
            self.dcomp_visual.as_ref(),
            self.floating_dock_desktop_cache_visual.as_ref(),
        ) {
            // SAFETY: removes the child cache visual from the root.
            let _ = unsafe { root.RemoveVisual(cache) };
        }
        self.floating_dock_desktop_cache_effect = None;
        self.floating_dock_desktop_cache_visual = None;
        self.floating_dock_dcomp_effect = None;
        self.floating_dock_dcomp_visual = None;
        self.floating_dock_dcomp_target = None;
        if window_valid(self.floating_dock_hwnd) {
            // SAFETY: destroys the host owned by this app.
            let _ = unsafe { DestroyWindow(self.floating_dock_hwnd) };
        }
        self.floating_dock_hwnd = HWND::default();
        if window_valid(self.floating_dock_input_hwnd) {
            // SAFETY: destroys the input proxy owned by this app.
            let _ = unsafe { DestroyWindow(self.floating_dock_input_hwnd) };
        }
        self.floating_dock_input_hwnd = HWND::default();
    }

    /// Legacy `SelectFloatingDockContainerAtCursor`.
    pub(crate) fn select_floating_dock_container_at_cursor(&self) -> *mut DockContainer {
        let mut cursor = POINT::default();
        // SAFETY: plain cursor query.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            return std::ptr::null_mut();
        }
        // SAFETY: plain monitor query.
        let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        self.select_floating_dock_container_for_monitor(monitor.0 as isize)
    }

    /// Legacy `SelectFloatingDockContainerForMonitor`.
    pub(crate) fn select_floating_dock_container_for_monitor(
        &self,
        monitor: isize,
    ) -> *mut DockContainer {
        let mut fallback: *mut DockContainer = std::ptr::null_mut();
        for container in &self.dock_container_ptrs {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock container pointers reference live `DockContainer`s.
            let dock = unsafe {
                &**container as *const dyn crate::core::container::Container as *const DockContainer
            };
            if fallback.is_null() {
                fallback = dock as *mut DockContainer;
            }
            // SAFETY: the dock lives in the runtime tree.
            let bounds = unsafe { (*dock).get_bounds() };
            let center_screen = POINT {
                x: (bounds.left + bounds.right) / 2 + self.virtual_left,
                y: (bounds.top + bounds.bottom) / 2 + self.virtual_top,
            };
            // SAFETY: plain monitor query.
            if unsafe { MonitorFromPoint(center_screen, MONITOR_DEFAULTTONEAREST) }.0 as isize
                == monitor
            {
                return dock as *mut DockContainer;
            }
        }
        fallback
    }

    /// Legacy `CalculateFloatingDockStableSourceRect`.
    pub(crate) fn calculate_floating_dock_stable_source_rect(&self) -> RECT {
        if self.floating_dock_container.is_null() {
            return RECT::default();
        }
        // SAFETY: the floating container points into the runtime tree.
        let dock_rect = unsafe { (*self.floating_dock_container).get_interactive_bounds() };
        let source_rect = expand_for_border_overdraw(expand_host_for_title_layer(
            dock_rect,
            self.dock_settings.position,
        ));

        let mut popup_work = self.layout_work_area;
        let dock_center = POINT {
            x: (dock_rect.left + dock_rect.right) / 2,
            y: (dock_rect.top + dock_rect.bottom) / 2,
        };
        for page in &self.grid_pages {
            if point_in_rect(&page.bounds, dock_center) {
                popup_work = page.work_area;
                break;
            }
        }

        let work_width = (popup_work.right - popup_work.left).max(1);
        let work_height = (popup_work.bottom - popup_work.top).max(1);
        let cell_width = self.get_collection_popup_cell_width();
        let cell_height = self.get_collection_popup_cell_height();
        let available_width = (work_width - 24).max(1);
        let max_width = 560.min(available_width);
        let popup_content_width =
            (max_width - crate::constants::COLLECTION_POPUP_PADDING_X * 2).max(1);
        let max_columns = ((popup_content_width + crate::constants::COLLECTION_POPUP_GAP_X)
            / (cell_width + crate::constants::COLLECTION_POPUP_GAP_X).max(1))
        .max(1);
        let max_height = (work_height - 24).max(1);

        let mut maximum_popup_size = SIZE::default();
        for entry in &self.dock_entries {
            let folder_entry = self.is_folder_dock_entry(entry);
            let item_count = if entry.entry_type == crate::types::DockEntryType::Collection {
                let Some(widget_index) = self.find_widget_index_by_id(&entry.reference) else {
                    continue;
                };
                if widget_index >= self.widgets.len() {
                    continue;
                }
                Self::get_popup_item_keys(&self.widgets[widget_index]).len() as i32
            } else if folder_entry {
                // A folder stack is re-enumerated on open. Reserve the full
                // clamped popup envelope so a large directory cannot resize or
                // clip the floating Dock host after it becomes visible.
                maximum_popup_size.cx = maximum_popup_size.cx.max(max_width);
                maximum_popup_size.cy = maximum_popup_size.cy.max(max_height);
                continue;
            } else {
                continue;
            };

            let mut columns = crate::collection_popup_layout::preferred_column_count(
                item_count.max(0) as usize,
                max_columns,
            );
            let mut rows = crate::collection_popup_layout::required_row_count(
                item_count.max(0) as usize,
                columns,
            );
            let width_for_columns = |count: i32| {
                crate::constants::COLLECTION_POPUP_PADDING_X * 2
                    + count * cell_width
                    + (count - 1).max(0) * crate::constants::COLLECTION_POPUP_GAP_X
            };
            let height_for_rows = |count: i32| {
                crate::constants::COLLECTION_POPUP_HEADER_HEIGHT
                    + count * cell_height
                    + (count - 1).max(0) * crate::constants::COLLECTION_POPUP_GAP_Y
                    + crate::constants::COLLECTION_POPUP_BOTTOM_PADDING
            };
            let mut width = width_for_columns(columns);
            let mut height = height_for_rows(rows);
            if item_count > 0 && height > max_height && columns < max_columns {
                columns = max_columns;
                rows = crate::collection_popup_layout::required_row_count(
                    item_count as usize,
                    columns,
                );
                width = width_for_columns(columns);
                height = height_for_rows(rows);
            }
            maximum_popup_size.cx = maximum_popup_size.cx.max(width.min(available_width));
            maximum_popup_size.cy = maximum_popup_size.cy.max(height.min(max_height));
        }

        let popup_envelope = reserve_collection_popup_envelope(
            &dock_rect,
            &popup_work,
            self.dock_settings.position,
            maximum_popup_size,
        );
        union_non_empty_rects(&source_rect, &popup_envelope)
    }

    /// Legacy `UpdateFloatingDockWindowBounds`.
    pub(crate) unsafe fn update_floating_dock_window_bounds(&mut self, immediate_present: bool) {
        if !self.floating_dock_visible
            || !window_valid(self.floating_dock_hwnd)
            || self.floating_dock_container.is_null()
        {
            return;
        }
        let floating_layer_topmost =
            should_floating_dock_be_topmost(true, self.shell_popup_menu_layer_depth);

        // SAFETY: the floating container points into the runtime tree.
        let next_dock_rect = unsafe { (*self.floating_dock_container).get_interactive_bounds() };
        // SAFETY: the floating container points into the runtime tree.
        let next_tooltip_rect = unsafe {
            (*self.floating_dock_container).get_hovered_title_bounds(self.last_mouse_point)
        };
        let mut next_popup_rect = RECT::default();
        if self.popup_anchored_to_dock {
            if let Some(popup_widget) = self.get_open_popup_widget() {
                next_popup_rect = self.get_collection_popup_rect(popup_widget);
            }
        }
        // The host allocation must always contain the real popup envelope. Dock
        // entries can gain items, or the popup can anchor to a hovered slot, after
        // the initial reveal, so expand the stable source rect instead of keeping
        // a stale smaller host that clips the popup until the next refresh.
        let mut required_source_rect = self.calculate_floating_dock_stable_source_rect();
        if !crate::utils::is_rect_empty_rect(&next_popup_rect) {
            required_source_rect = union_non_empty_rects(&required_source_rect, &next_popup_rect);
        }
        let previous_source_rect = self.floating_dock_source_rect;
        if crate::utils::is_rect_empty_rect(&self.floating_dock_source_rect) {
            self.floating_dock_source_rect = required_source_rect;
        } else {
            let expanded_source_rect =
                union_non_empty_rects(&self.floating_dock_source_rect, &required_source_rect);
            if expanded_source_rect != self.floating_dock_source_rect {
                self.floating_dock_source_rect = expanded_source_rect;
            }
        }
        if crate::utils::is_rect_empty_rect(&self.floating_dock_source_rect) {
            unsafe { self.close_floating_dock(true, Default::default()) };
            return;
        }
        let dock_geometry_changed = next_dock_rect != self.floating_dock_rect;
        let popup_region_changed = next_popup_rect != self.floating_dock_popup_rect;
        let title_region_changed = next_tooltip_rect != self.floating_dock_tooltip_rect;
        let source_rect_changed = previous_source_rect != self.floating_dock_source_rect;
        if !dock_geometry_changed
            && !popup_region_changed
            && !title_region_changed
            && !source_rect_changed
        {
            self.invalidate_floating_dock_window(false);
            return;
        }
        self.floating_dock_rect = next_dock_rect;
        self.floating_dock_popup_rect = next_popup_rect;
        self.floating_dock_tooltip_rect = next_tooltip_rect;

        let width =
            (self.floating_dock_source_rect.right - self.floating_dock_source_rect.left).max(1);
        let height =
            (self.floating_dock_source_rect.bottom - self.floating_dock_source_rect.top).max(1);

        let dock_region_rect = expand_for_border_overdraw(self.floating_dock_rect);
        let dock_local =
            desktop_rect_to_window_rect(dock_region_rect, &self.floating_dock_source_rect);
        let radius = (self
            .settings_window
            .as_ref()
            .map_or(self.floating_dock_personalization.corner_radius, |window| {
                window.personalization_.corner_radius
            })
            .round() as i32)
            .max(1);
        const BORDER_OVERDRAW: i32 = 2;
        // SAFETY: the region is combined and owned below.
        let window_region = unsafe {
            CreateRoundRectRgn(
                dock_local.left,
                dock_local.top,
                dock_local.right + 1,
                dock_local.bottom + 1,
                (radius + BORDER_OVERDRAW) * 2,
                (radius + BORDER_OVERDRAW) * 2,
            )
        };
        let append_region = |desktop_rect: &RECT, corner_radius: i32| {
            if window_region.0.is_null() || crate::utils::is_rect_empty_rect(desktop_rect) {
                return;
            }
            let overdraw_rect = expand_for_border_overdraw(*desktop_rect);
            let local = desktop_rect_to_window_rect(overdraw_rect, &self.floating_dock_source_rect);
            // SAFETY: creates the additive frame region.
            let added_region = unsafe {
                CreateRoundRectRgn(
                    local.left,
                    local.top,
                    local.right + 1,
                    local.bottom + 1,
                    (corner_radius + BORDER_OVERDRAW) * 2,
                    (corner_radius + BORDER_OVERDRAW) * 2,
                )
            };
            if !added_region.0.is_null() {
                // SAFETY: both regions are live.
                unsafe {
                    CombineRgn(
                        Some(window_region),
                        Some(window_region),
                        Some(added_region),
                        RGN_OR,
                    );
                    let _ = DeleteObject(added_region.into());
                }
            }
        };
        append_region(&self.floating_dock_popup_rect, radius);
        append_region(&self.floating_dock_tooltip_rect, 7);
        if !window_region.0.is_null()
            // SAFETY: on success the system owns the region.
            && unsafe { SetWindowRgn(self.floating_dock_hwnd, Some(window_region), false) } == 0
        {
            // SAFETY: the region was created above.
            unsafe {
                let _ = DeleteObject(window_region.into());
            }
        }

        // Popup and title changes only alter the visible/input region inside the
        // stable host allocation. Do not resize the HWND or recreate its DComp
        // surface after the floating Dock has been revealed.
        if !dock_geometry_changed
            && !source_rect_changed
            && unsafe { IsWindowVisible(self.floating_dock_hwnd) }.as_bool()
        {
            self.invalidate_floating_dock_window(immediate_present);
            return;
        }

        let first_reveal = self.floating_dock_reveal_pending
            || !unsafe { IsWindowVisible(self.floating_dock_hwnd) }.as_bool();
        if first_reveal {
            // A no-activate popup can otherwise remain underneath the foreground
            // process. Keep the floating host topmost for its entire visible
            // lifetime so shell operations and app windows cannot bury it.
            let _ = unsafe {
                SetWindowPos(
                    self.floating_dock_hwnd,
                    Some(if floating_layer_topmost {
                        HWND_TOPMOST
                    } else {
                        HWND_NOTOPMOST
                    }),
                    self.floating_dock_source_rect.left + self.virtual_left,
                    self.floating_dock_source_rect.top + self.virtual_top,
                    width,
                    height,
                    SWP_NOACTIVATE
                        | if self.floating_dock_reveal_pending {
                            Default::default()
                        } else {
                            SWP_SHOWWINDOW
                        },
                )
            };
        } else {
            // Resize within the current Z band. Popup-only changes normally keep
            // the stable allocation, while a larger data set can expand it.
            let _ = unsafe {
                SetWindowPos(
                    self.floating_dock_hwnd,
                    None,
                    self.floating_dock_source_rect.left + self.virtual_left,
                    self.floating_dock_source_rect.top + self.virtual_top,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            };
        }
        let mut rendered_resize_frame = false;
        if !first_reveal && source_rect_changed {
            // The host is now resized to the expanded source rect. Submit the
            // replacement frame synchronously so the new region never presents
            // the stale pre-resize surface (blank/empty panel) before the next
            // paint. The frame renderer is reentrancy-guarded; on failure the
            // ordinary invalidation below remains the fallback.
            rendered_resize_frame = unsafe { self.render_floating_dock_composition_frame() };
        }

        if source_rect_changed && self.floating_dock_backdrop_compositor.is_available() {
            // The native backdrop helper is a sibling sized to the content HWND.
            // Keep its window placement in sync after the host expands so glass
            // panels are not clipped to the old host bounds.
            self.floating_dock_backdrop_compositor
                .set_popup_topmost(floating_layer_topmost);
            self.floating_dock_backdrop_compositor
                .reattach(self.floating_dock_hwnd);
            let _ = self.wait_for_composition_presentation("Floating Dock source rect reattach");
        }

        if !self.floating_dock_backdrop_compositor.is_available() {
            let initialized = self.floating_dock_backdrop_compositor.initialize_popup(
                self.floating_dock_hwnd,
                floating_layer_topmost,
                !self.floating_dock_reveal_pending,
            );
            if !initialized {
                let message = format!(
                    "Floating Dock native backdrop unavailable: {}",
                    self.floating_dock_backdrop_compositor.last_error()
                );
                crate::utils::write_diagnostic_log_entry(
                    &message,
                    crate::utils::DiagnosticLogLevel::Info,
                );
            }
        }
        if first_reveal {
            let _ = unsafe {
                SetWindowPos(
                    self.floating_dock_hwnd,
                    Some(if floating_layer_topmost {
                        HWND_TOPMOST
                    } else {
                        HWND_NOTOPMOST
                    }),
                    0,
                    0,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                        | SWP_NOACTIVATE
                        | if self.floating_dock_reveal_pending {
                            Default::default()
                        } else {
                            SWP_SHOWWINDOW
                        },
                )
            };
        }
        let mut logged_rect = RECT::default();
        // SAFETY: plain window rect query.
        let _ = unsafe { GetWindowRect(self.floating_dock_hwnd, &mut logged_rect) };
        let ex_style = unsafe { GetWindowLongPtrW(self.floating_dock_hwnd, GWL_EXSTYLE) };
        crate::utils::write_diagnostic_log_entry(
            &format!(
                "Floating Dock shown rect=({},{})-({},{}) exStyle=0x{:08X} topmost={}",
                logged_rect.left,
                logged_rect.top,
                logged_rect.right,
                logged_rect.bottom,
                ex_style as u32,
                (ex_style & WS_EX_TOPMOST.0 as isize) != 0
            ),
            crate::utils::DiagnosticLogLevel::Info,
        );
        if !rendered_resize_frame {
            self.invalidate_floating_dock_window(immediate_present);
        }
    }
}
