//! Port of the legacy `app_popup_lifecycle.cpp` module: popup open/close
//! lifecycle and animation.

use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{EndMenu, IsWindow, SW_SHOWNORMAL};

use crate::app::app_rename_editor::inflate_rect;
use crate::app::desktop_app::DesktopApp;
use crate::core::item::Item;
use crate::ui_animation_scheduler::UiAnimationScheduler;
use crate::utils::is_rect_empty_rect;

impl DesktopApp {
    /// Legacy `HasActiveContextMenuSession`.
    #[must_use]
    pub(crate) fn has_active_context_menu_session(&self) -> bool {
        crate::modern_menu::is_active()
            || self.shell_popup_menu_layer_depth > 0
            || self.active_context_menu2.is_some()
            || self.active_context_menu3.is_some()
    }

    /// Legacy `DismissActiveContextMenuForPopupTransition`.
    pub(crate) fn dismiss_active_context_menu_for_popup_transition(&self) {
        crate::modern_menu::dismiss_active();
        if self.shell_popup_menu_layer_depth > 0
            || self.active_context_menu2.is_some()
            || self.active_context_menu3.is_some()
        {
            // EndMenu is safe from the UI thread while TrackPopupMenuEx pumps
            // its nested loop. The RAII layer guard remains responsible for
            // restoring window layers after TrackPopupMenuEx unwinds.
            // SAFETY: plain menu-loop termination on the UI thread.
            let _ = unsafe { EndMenu() };
        }
    }

    /// Legacy `StartCollectionPopupAnimation`.
    pub(crate) fn start_collection_popup_animation(&mut self, reverse_closing_animation: bool) {
        if !reverse_closing_animation {
            self.popup_animation.reset_hidden();
        }
        self.prepare_collection_popup_animation_cache();
        if !crate::dock_launch_animation::system_animations_enabled() {
            self.popup_animation.show_immediately();
            self.reset_collection_popup_animation_cache();
            return;
        }
        self.popup_animation.open(
            UiAnimationScheduler::monotonic_milliseconds().max(0.0) as u64,
        );
        if !self.start_collection_popup_composition_animation() {
            let _ = self.update_collection_popup_composition_animation(true);
            self.ensure_ui_animation_frame();
        }
    }

    /// Legacy `InvalidateCollectionPopupAnimation`.
    pub(crate) fn invalidate_collection_popup_animation(&mut self, invalidate_static_scene: bool) {
        if invalidate_static_scene {
            self.invalidate_drag_static_scene();
        }
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            if invalidate_static_scene {
                let mut dirty = self.popup_rect;
                if !is_rect_empty_rect(&dirty) {
                    inflate_rect(&mut dirty, 6, 6);
                    // SAFETY: plain invalidation of the overlay window.
                    let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&dirty), false) };
                }
            } else if !self.popup_anchored_to_dock && !is_rect_empty_rect(&self.popup_rect) {
                let mut dirty = self.popup_rect;
                inflate_rect(&mut dirty, 4, 4);
                // SAFETY: plain invalidation of the overlay window.
                let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&dirty), false) };
            }
        }
        self.invalidate_floating_dock_window(invalidate_static_scene);
    }

    /// Legacy `FinalizeCloseCollectionPopup`.
    pub(crate) fn finalize_close_collection_popup(&mut self) {
        let mut dirty = self.popup_rect;
        if !is_rect_empty_rect(&self.popup_animation_cache_rect) {
            if is_rect_empty_rect(&dirty) {
                dirty = self.popup_animation_cache_rect;
            } else {
                // SAFETY: unions two valid rects into the local dirty rect.
                let _ = unsafe {
                    windows::Win32::Graphics::Gdi::UnionRect(
                        &mut dirty,
                        &dirty,
                        &self.popup_animation_cache_rect,
                    )
                };
            }
        }
        self.popup_animation.reset_hidden();
        self.reset_collection_popup_animation_cache();
        if self.popup_widget_index == usize::MAX && !self.dock_folder_popup_open {
            return;
        }
        self.popup_widget_index = usize::MAX;
        self.reset_dock_folder_popup_state();
        self.popup_scroll_offset = 0;
        self.popup_has_anchor = false;
        self.popup_anchored_to_dock = false;
        self.popup_anchor_point = POINT { x: 0, y: 0 };
        self.popup_page_id.clear();
        self.popup_category_id.clear();
        self.popup_rect = windows::Win32::Foundation::RECT::default();
        if self.floating_dock_visible {
            self.floating_dock_container = self
                .select_floating_dock_container_for_monitor(self.floating_dock_monitor);
            // SAFETY: the floating host is live.
            unsafe { self.update_floating_dock_window_bounds(false) };
            self.invalidate_floating_dock_window(true);
        }
        self.invalidate_drag_static_scene();
        if !self.hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
            && !is_rect_empty_rect(&dirty)
        {
            let mut dirty = dirty;
            inflate_rect(&mut dirty, 6, 6);
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&dirty), false) };
        }
    }

    /// Legacy `WM_LBUTTONDBLCLK` collection-popup branch. Returns `true` when
    /// the click was consumed; `false` asks the caller to replay the press.
    pub(crate) fn handle_collection_popup_double_click(
        &mut self,
        point: POINT,
        wp: WPARAM,
        lp: LPARAM,
    ) -> bool {
        let mut collection_open_button_hit = false;
        for index in 0..self.widgets.len() {
            if self.widgets[index].widget_type != crate::types::DesktopWidgetType::Collection {
                continue;
            }
            let data_ptr = &self.widgets[index] as *const crate::types::DesktopWidget
                as *mut crate::types::DesktopWidget;
            for instance in &self.widget_instances {
                if instance.widget_data() != Some(data_ptr) {
                    continue;
                }
                if let Some(container) = instance.widget_container_ref() {
                    if container.hit_test_widget(point)
                        == crate::widgets::widget_base::WidgetHit::CollectionOpenBtn
                    {
                        collection_open_button_hit = true;
                        break;
                    }
                }
            }
            if collection_open_button_hit {
                break;
            }
        }

        let mut pointer_inside_interactive_popup = false;
        if self.is_collection_popup_interactive() {
            if let Some(popup) = self
                .get_open_popup_widget()
                .map(|widget| self.get_collection_popup_rect(widget))
            {
                pointer_inside_interactive_popup = point.x >= popup.left
                    && point.x < popup.right
                    && point.y >= popup.top
                    && point.y < popup.bottom;
            }
        }
        if crate::popup_animation_rules::should_dispatch_collection_double_click_press(
            collection_open_button_hit,
            pointer_inside_interactive_popup,
        ) {
            // SAFETY: replays the second button-down exactly like legacy.
            unsafe { self.on_left_button_down(wp, lp) };
            return true;
        }

        if !self.is_point_occluded_by_open_popup(point) {
            return false;
        }
        if self.get_open_popup_widget().is_none() {
            return false;
        }
        if self.dock_folder_popup_open {
            let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
            if point.x >= popup.left
                && point.x < popup.right
                && point.y >= popup.top
                && point.y < popup.bottom
            {
                let content = Self::get_collection_popup_content_rect(popup);
                let entry_count = self.dock_folder_popup_widget.folder_entries.len();
                for index in 0..entry_count {
                    let mut item_rect = self.get_collection_popup_item_rect(popup, index);
                    item_rect.top = item_rect.top.max(content.top);
                    item_rect.bottom = item_rect.bottom.min(content.bottom);
                    if item_rect.bottom <= item_rect.top
                        || point.x < item_rect.left
                        || point.x >= item_rect.right
                        || point.y < item_rect.top
                        || point.y >= item_rect.bottom
                    {
                        continue;
                    }
                    let path = self.dock_folder_popup_widget.folder_entries[index]
                        .full_path
                        .clone();
                    let wide = crate::app::desktop_app::wide_z(&path);
                    // SAFETY: opens the entry path with the default shell verb.
                    let _ = unsafe {
                        ShellExecuteW(
                            Some(self.hwnd),
                            windows::core::w!("open"),
                            windows::core::PCWSTR(wide.as_ptr()),
                            windows::core::PCWSTR::null(),
                            windows::core::PCWSTR::null(),
                            SW_SHOWNORMAL,
                        )
                    };
                    self.close_collection_popup(true);
                    return true;
                }
                return true;
            }
            return false;
        }

        let Some(popup) = self
            .get_open_popup_widget()
            .map(|widget| self.get_collection_popup_rect(widget))
        else {
            return false;
        };
        if point.x < popup.left
            || point.x >= popup.right
            || point.y < popup.top
            || point.y >= popup.bottom
        {
            return false;
        }

        let popup_keys = self
            .get_open_popup_widget()
            .map(Self::get_popup_item_keys)
            .unwrap_or_default();
        let content = Self::get_collection_popup_content_rect(popup);
        for (linear_index, key) in popup_keys.iter().enumerate() {
            let mut item_rect = self.get_collection_popup_item_rect(popup, linear_index);
            item_rect.top = item_rect.top.max(content.top);
            item_rect.bottom = item_rect.bottom.min(content.bottom);
            if item_rect.bottom <= item_rect.top
                || point.x < item_rect.left
                || point.x >= item_rect.right
                || point.y < item_rect.top
                || point.y >= item_rect.bottom
            {
                continue;
            }
            if let Some(item_index) = self.find_item_index_by_key(key) {
                self.launch_desktop_item(item_index, false);
                self.close_collection_popup(true);
                return true;
            }
        }
        true
    }

    /// Legacy `CloseCollectionPopup`.
    pub(crate) fn close_collection_popup(&mut self, clear_selection: bool) {
        if self.popup_widget_index == usize::MAX && !self.dock_folder_popup_open {
            return;
        }
        if self.popup_animation.is_closing() {
            return;
        }

        self.preserve_dock_folder_popup_drag_source_for_transition();
        if clear_selection {
            self.clear_selection();
            for entry in &mut self.dock_folder_popup_widget.folder_entries {
                entry.selected = false;
            }
        }
        self.popup_mouse_down_item = None;
        self.popup_drag_target_slot = None;
        self.marquee_active = false;
        self.marquee_dock_folder_popup = false;
        self.dock_folder_popup_marquee_initial_selection.clear();

        self.prepare_collection_popup_animation_cache();
        if !crate::dock_launch_animation::system_animations_enabled() {
            self.finalize_close_collection_popup();
            return;
        }
        if self.popup_animation_overlay.active {
            self.clear_desktop_behind_composition_animation(self.popup_animation_cache_rect);
        }
        self.popup_animation.close(
            UiAnimationScheduler::monotonic_milliseconds().max(0.0) as u64,
        );
        if self.popup_animation.is_hidden() {
            self.finalize_close_collection_popup();
            return;
        }
        if !self.start_collection_popup_composition_animation() {
            let _ = self.update_collection_popup_composition_animation(true);
            self.ensure_ui_animation_frame();
        }
        self.invalidate_collection_popup_animation(true);
    }

}
