//! Port of the legacy `src/app/app_pointer_down.cpp`: desktop, widget and dock
//! press handling, including popup and Lua layers.

use windows::Win32::Foundation::{LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::SetCapture;

use crate::app::app_pointer_context::{
    widget_instance_scrolling_mut, widget_instance_search_box_rect,
};
use crate::app::app_widget_context_menu::WidgetInvalidation;
use crate::app::desktop_app::{
    DesktopApp, DockWindowVisualState, FloatingDockCloseFocusPolicy, WidgetAction,
};
use crate::core::item::Item;
use crate::dock_window_rules::{resolve_dock_click_action, DockClickAction};
use crate::types::DesktopWidgetType;
use crate::widgets::widget_base::{WidgetHit, WidgetInstance};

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
                if instance.widget_container_ref().is_some() {
                    // 与旧版一致走虚函数分发（Collection/Guide 等组件会细化
                    // 命中区域，例如集合右下角的“展开”按钮）。直接用基础
                    // WidgetContainer::HitTestWidget 只会得到 Content，
                    // 展开按钮的分支永远不会触发。
                    let hit = crate::app::app_pointer_context::widget_instance_hit_test(instance, pt);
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
        self.popup_mouse_down_item = None;
        self.popup_drag_target_slot = None;
        self.pending_guide_action = WidgetHit::None;

        if !self.lua_widget_panel_request.widget_id.is_empty()
            && self.lua_widget_panel_animation.is_interactive()
        {
            let panel = self.get_lua_widget_panel_rect();
            if !pt_in_rect(&panel, pt) {
                let widget_id = self.lua_widget_panel_request.widget_id.clone();
                self.close_lua_widget_panel(&widget_id, "outside");
            } else {
                unsafe { self.restore_interaction_input_focus() };
                let close_rect = self.get_lua_widget_panel_close_rect();
                if pt_in_rect(&close_rect, pt) {
                    let widget_id = self.lua_widget_panel_request.widget_id.clone();
                    self.close_lua_widget_panel(&widget_id, "close");
                    return;
                }
                let content = self.get_lua_widget_panel_content_rect();
                if !pt_in_rect(&content, pt) {
                    return;
                }
                let local_x = pt.x - content.left;
                let local_y = pt.y - content.top;
                let widget_id = self.lua_widget_panel_request.widget_id.clone();
                if let Some(engine) = self.widget_engine.as_mut() {
                    if engine.has_focused_host_input()
                        && !engine.is_focused_host_input_at(&widget_id, local_x, local_y)
                    {
                        engine.blur_host_input(false);
                    }
                }
                self.mouse_down = true;
                self.mouse_down_point = pt;
                self.lua_widget_panel_mouse_down = true;
                // SAFETY: captures the pointer for the panel drag.
                unsafe {
                    let _ = SetCapture(self.hwnd);
                }
                if let Some(engine) = self.widget_engine.as_mut() {
                    let handled = engine.handle_host_ui_pointer(
                        &widget_id, local_x, local_y, 0, false,
                    );
                    if !handled {
                        engine.invoke_mouse_event(
                            &widget_id,
                            "onPanelMouseDown",
                            local_x,
                            local_y,
                            1,
                            0,
                        );
                    }
                }
                // SAFETY: parks the IME at the host input position.
                unsafe { self.update_host_input_ime_position() };
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the panel rectangle.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            Some(&panel),
                            false,
                        );
                    }
                }
                return;
            }
        }

        // Resolve the Dock entry under the press before the popup-close pass so a
        // press on the collection's own Dock icon toggles it instead of reopening.
        let point_dock = self.get_dock_container_at_point(pt);
        let point_in_dock = point_dock.is_some();
        let mut pressed_dock_collection_widget_index = usize::MAX;
        let mut pressed_open_popup_folder_toggle = false;
        if let Some(dock) = point_dock {
            // SAFETY: the container lives in the runtime tree.
            let dock_ref = unsafe { &mut *dock };
            if let Some(pressed_dock_item) = dock_ref.entry_at_point(pt) {
                // SAFETY: the pressed item lives in the Dock container.
                let pressed = unsafe { &mut *pressed_dock_item };
                let entry_index = pressed.entry_index();
                if entry_index < self.dock_entries.len()
                    && self.dock_entries[entry_index].entry_type
                        == crate::types::DockEntryType::Collection
                {
                    pressed_dock_collection_widget_index =
                        self.find_widget_index_by_id(&self.dock_entries[entry_index].reference)
                            .unwrap_or(usize::MAX);
                }
                if entry_index < self.dock_entries.len()
                    && self.is_folder_dock_entry(&self.dock_entries[entry_index])
                {
                    let entry = &self.dock_entries[entry_index];
                    let source_id = format!(
                        "{}:{}",
                        entry.entry_type as i32,
                        crate::utils::to_upper_invariant(&entry.reference)
                    );
                    pressed_open_popup_folder_toggle = self.is_collection_popup_interactive()
                        && self.dock_folder_popup_open
                        && self.dock_folder_popup_source_id == source_id;
                }
            }
        }
        let pressed_open_popup_dock_toggle = self.is_collection_popup_interactive()
            && crate::floating_dock_rules::should_close_collection_popup(
                self.popup_widget_index,
                pressed_dock_collection_widget_index,
            );
        let mut collection_popup_closed_by_pointer_down = false;
        let interaction_capture_hwnd = if self.handling_floating_dock_input
            && !self.floating_dock_hwnd.0.is_null()
            && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.floating_dock_hwnd)) }
                .as_bool()
        {
            self.floating_dock_hwnd
        } else {
            self.hwnd
        };
        self.dock_pressed_container = point_dock.unwrap_or(std::ptr::null_mut());
        // Dock is an app switcher: do not move focus away from the current app
        // before deciding whether this click should minimize or restore it.
        if !point_in_dock {
            unsafe { self.restore_interaction_input_focus() };
        }
        self.mouse_down = true;
        self.mouse_down_point = pt;
        self.mouse_down_hit = None;
        self.mouse_down_hit_container = None;
        self.mouse_down_dock_entry_index = usize::MAX;
        self.pending_ctrl_toggle_desktop_index = usize::MAX;
        self.pending_ctrl_toggle_widget_item = None;
        self.marquee_active = false;
        self.marquee_widget_index = usize::MAX;
        self.marquee_dock_folder_popup = false;
        self.dock_folder_popup_marquee_initial_selection.clear();
        self.marquee_anchor_point = pt;
        self.marquee_initial_scroll_offset = 0;
        self.marquee_rect = RECT {
            left: pt.x,
            top: pt.y,
            right: pt.x,
            bottom: pt.y,
        };

        // 外部点击先关闭集合弹窗，但保留本次按下事件，继续命中弹窗下方的真实目标。
        if self.is_collection_popup_interactive() && self.popup_widget_index < self.widgets.len() {
            let popup_widget = self.widgets[self.popup_widget_index].clone();
            let popup = self.get_collection_popup_rect(&popup_widget);
            if crate::floating_dock_rules::should_close_collection_popup_on_pointer_down(
                self.popup_widget_index,
                pressed_dock_collection_widget_index,
                pt_in_rect(&popup, pt),
            ) {
                self.close_collection_popup(true);
                collection_popup_closed_by_pointer_down = true;
            }
        } else if self.is_collection_popup_interactive() && self.dock_folder_popup_open {
            let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
            if !pt_in_rect(&popup, pt) && !pressed_open_popup_folder_toggle {
                self.close_collection_popup(true);
            }
        }

        if self.handle_page_nav_click(pt) {
            return;
        }

        const MK_CONTROL: u32 = 0x0008;
        let ctrl = (wp.0 as u32 & MK_CONTROL) != 0;

        // A press inside the Dock folder popup selects its entry, opens the
        // sort menu or starts a marquee instead of reaching the widget below.
        if self.is_collection_popup_interactive()
            && self.dock_folder_popup_open
            && !pressed_open_popup_folder_toggle
        {
            let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
            if pt_in_rect(&popup, pt) {
                let sort_button = Self::get_dock_folder_popup_sort_button_rect(popup);
                if pt_in_rect(&sort_button, pt) {
                    self.mouse_down = false;
                    self.mouse_down_hit = None;
                    self.marquee_active = false;
                    self.marquee_dock_folder_popup = false;
                    let mut screen_point = pt;
                    // SAFETY: converts the press point into screen coordinates.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(
                            self.hwnd,
                            &mut screen_point,
                        );
                    }
                    self.show_dock_folder_popup_sort_menu(screen_point);
                    return;
                }

                let content = Self::get_collection_popup_content_rect(popup);
                let entry_count = self.dock_folder_popup_widget.folder_entries.len();
                let mut clicked_popup_item = false;
                for index in 0..entry_count {
                    let mut item_rect = self.get_collection_popup_item_rect(popup, index);
                    item_rect.top = item_rect.top.max(content.top);
                    item_rect.bottom = item_rect.bottom.min(content.bottom);
                    if item_rect.bottom <= item_rect.top || !pt_in_rect(&item_rect, pt) {
                        continue;
                    }
                    self.clear_selection();
                    if ctrl {
                        let entry = &mut self.dock_folder_popup_widget.folder_entries[index];
                        entry.selected = !entry.selected;
                    } else if !self.dock_folder_popup_widget.folder_entries[index].selected {
                        for entry in &mut self.dock_folder_popup_widget.folder_entries {
                            entry.selected = false;
                        }
                        self.dock_folder_popup_widget.folder_entries[index].selected = true;
                    }
                    let container_ptr = self.dock_folder_popup_container_ptr;
                    let app_host = self.self_ptr.get() as *mut dyn crate::core::item::ItemRenderHost;
                    let entry_ptr = &mut self.dock_folder_popup_widget.folder_entries[index]
                        as *mut crate::types::FolderEntry;
                    let mut icon = Box::new(crate::core::item::FolderEntryIcon::new(
                        entry_ptr,
                        if container_ptr.is_null() {
                            None
                        } else {
                            Some(container_ptr)
                        },
                        if app_host.is_null() {
                            None
                        } else {
                            Some(app_host)
                        },
                    ));
                    icon.set_bounds(item_rect);
                    self.mouse_down_hit = Some(&mut *icon as *mut crate::core::item::FolderEntryIcon
                        as *mut dyn crate::core::item::Item);
                    self.mouse_down_hit_container = if container_ptr.is_null() {
                        None
                    } else {
                        Some(container_ptr)
                    };
                    self.popup_mouse_down_item = Some(icon);
                    clicked_popup_item = true;
                    break;
                }
                let start_popup_marquee = crate::collection_popup_layout::allows_marquee_start(
                    true,
                    clicked_popup_item,
                    false,
                );
                if !clicked_popup_item && !ctrl {
                    for entry in &mut self.dock_folder_popup_widget.folder_entries {
                        entry.selected = false;
                    }
                }
                self.dock_folder_popup_marquee_initial_selection.clear();
                if start_popup_marquee {
                    self.dock_folder_popup_marquee_initial_selection.reserve(entry_count);
                    for entry in &self.dock_folder_popup_widget.folder_entries {
                        self.dock_folder_popup_marquee_initial_selection
                            .push(entry.selected);
                    }
                    self.mouse_down_hit = None;
                }
                self.marquee_widget_index = usize::MAX;
                self.marquee_dock_folder_popup = start_popup_marquee;
                self.marquee_initial_scroll_offset = self.popup_scroll_offset;
                self.mouse_down_widget_index = usize::MAX;
                // SAFETY: captures the pointer stream for the press.
                unsafe {
                    let _ = SetCapture(interaction_capture_hwnd);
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
        }

        // A press inside an interactive popup selects its item instead of the
        // widget target underneath.
        if self.is_collection_popup_interactive()
            && self.popup_widget_index < self.widgets.len()
            && !pressed_open_popup_dock_toggle
        {
            let popup_widget = self.widgets[self.popup_widget_index].clone();
            let popup = self.get_collection_popup_rect(&popup_widget);
            let popup_keys = Self::get_popup_item_keys(&popup_widget);
            let content = Self::get_collection_popup_content_rect(popup);
            let popup_container =
                self.widget_container_ptr_for_widget_index(self.popup_widget_index);
            let mut clicked_popup_item = false;
            for (linear_index, key) in popup_keys.iter().enumerate() {
                let mut item_rect = self.get_collection_popup_item_rect(popup, linear_index);
                item_rect.top = item_rect.top.max(content.top);
                item_rect.bottom = item_rect.bottom.min(content.bottom);
                if item_rect.bottom <= item_rect.top || !pt_in_rect(&item_rect, pt) {
                    continue;
                }
                if let Some(item_index) = self.find_item_index_by_key(key) {
                    if ctrl {
                        self.clear_selection_outside_widget(self.popup_widget_index);
                        self.toggle_selection(item_index as i32);
                    } else if !self.items[item_index].selected {
                        self.select_only(item_index as i32);
                    } else {
                        self.clear_selection_outside_widget(self.popup_widget_index);
                    }
                    let host: *mut dyn crate::core::item::ItemRenderHost = self as *const DesktopApp
                        as *mut DesktopApp
                        as *mut dyn crate::core::item::ItemRenderHost;
                    let data = &mut self.items[item_index] as *mut crate::types::DesktopItem;
                    let mut icon = Box::new(crate::core::item::DesktopIcon::new(
                        data,
                        popup_container,
                        Some(host),
                    ));
                    icon.set_bounds(item_rect);
                    self.mouse_down_hit =
                        Some(&mut *icon as *mut crate::core::item::DesktopIcon as *mut dyn Item);
                    self.mouse_down_hit_container = popup_container;
                    self.popup_mouse_down_item = Some(icon);
                    clicked_popup_item = true;
                }
                break;
            }
            if !clicked_popup_item && !ctrl {
                self.clear_selection();
            }
            if !clicked_popup_item {
                self.mouse_down_hit = None;
            }
            self.marquee_widget_index = self.popup_widget_index;
            self.marquee_initial_scroll_offset = self.popup_scroll_offset;
            self.mouse_down_widget_index = self.popup_widget_index;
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
            self.sync_keyboard_nav_from_selection();
            return;
        }

        // ── Dock hit-test（位于普通组件和桌面网格之上）──────────
        self.dock_pressed_entry = usize::MAX;
        self.dock_pressed_frequent_item = usize::MAX;
        self.dock_pressed_running_app_key.clear();
        self.dock_pressed_window_action = DockClickAction::None;
        self.dock_pressed_target_window = windows::Win32::Foundation::HWND::default();
        if let Some(dock) = point_dock {
            // SAFETY: the dock container lives in the runtime tree.
            let dock_ref = unsafe { &mut *dock };
            if dock_ref.contains_interactive_point(pt) {
                if dock_ref.is_windows_button_point(pt) {
                    self.mouse_down = false;
                    self.close_floating_dock_then(
                        Some(Box::new(|app: &mut DesktopApp| {
                            let _ = app;
                            DesktopApp::toggle_windows_start_menu();
                        })),
                        true,
                        FloatingDockCloseFocusPolicy::PreserveCurrent,
                    );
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
                if let Some(entry) = dock_ref.entry_at_point(pt) {
                    // SAFETY: the pressed entry lives in the Dock container.
                    let entry_ref = unsafe { &mut *entry };
                    if !ctrl {
                        self.clear_selection();
                    }
                    entry_ref.set_selected(true);
                    self.dock_pressed_entry = entry_ref.entry_index();
                    if self.dock_pressed_entry < self.dock_entries.len()
                        && self.dock_entries[self.dock_pressed_entry].entry_type
                            == crate::types::DockEntryType::DesktopItem
                    {
                        if let Some(item_index) = self
                            .find_item_index_by_key(&self.dock_entries[self.dock_pressed_entry].reference)
                        {
                            if item_index < self.items.len() {
                                let state = self.get_dock_window_visual_state(item_index);
                                self.dock_pressed_window_action = resolve_dock_click_action(
                                    state != DockWindowVisualState::Closed,
                                    state == DockWindowVisualState::Minimized,
                                    state == DockWindowVisualState::Foreground,
                                );
                                let key =
                                    crate::app::app_dock_window_control::dock_item_window_key(
                                        &self.items[item_index],
                                    );
                                if let Some(running) = self.dock_running_windows.get(&key) {
                                    if !running.window.0.is_null()
                                        && unsafe {
                                            windows::Win32::UI::WindowsAndMessaging::IsWindow(
                                                Some(running.window),
                                            )
                                        }
                                        .as_bool()
                                    {
                                        self.dock_pressed_target_window = running.window;
                                    }
                                }
                            }
                        }
                    }
                    self.mouse_down_hit = Some(entry as *mut dyn Item);
                    self.mouse_down_hit_container =
                        Some(dock as *mut dyn crate::core::container::Container);
                    // SAFETY: captures the pointer stream for the press.
                    unsafe {
                        let _ = SetCapture(interaction_capture_hwnd);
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
                    self.prime_dock_minimize_snapshot();
                    return;
                }
                if let Some(running_item) = dock_ref.running_item_at_point(pt) {
                    // SAFETY: the pressed running item lives in the Dock.
                    let running_ref = unsafe { &mut *running_item };
                    if !ctrl {
                        self.clear_selection();
                    }
                    running_ref.set_selected(true);
                    self.dock_pressed_running_app_key = running_ref.identity_key();
                    if let Some(running) = self
                        .dock_unpinned_running_apps
                        .iter()
                        .find(|app| app.identity_key == self.dock_pressed_running_app_key)
                    {
                        let has_live_window = !running.window.0.is_null()
                            && unsafe {
                                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(running.window))
                            }
                            .as_bool();
                        let minimized = if has_live_window {
                            unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(running.window) }
                                .as_bool()
                        } else {
                            running.minimized
                        };
                        self.dock_pressed_window_action = resolve_dock_click_action(
                            true,
                            minimized,
                            running.foreground,
                        );
                        if has_live_window {
                            self.dock_pressed_target_window = running.window;
                        }
                    }
                    self.mouse_down_hit = Some(running_item as *mut dyn Item);
                    self.mouse_down_hit_container =
                        Some(dock as *mut dyn crate::core::container::Container);
                    // SAFETY: captures the pointer stream for the press.
                    unsafe {
                        let _ = SetCapture(interaction_capture_hwnd);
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
                    self.prime_dock_minimize_snapshot();
                    return;
                }
                if let Some(frequent_item) = dock_ref.frequent_item_at_point(pt) {
                    // SAFETY: the pressed frequent item lives in the Dock.
                    let frequent_ref = unsafe { &mut *frequent_item };
                    if !ctrl {
                        self.clear_selection();
                    }
                    frequent_ref.set_selected(true);
                    self.dock_pressed_frequent_item = frequent_ref.item_index();
                    if self.dock_pressed_frequent_item < self.items.len() {
                        let state =
                            self.get_dock_window_visual_state(self.dock_pressed_frequent_item);
                        self.dock_pressed_window_action = resolve_dock_click_action(
                            state != DockWindowVisualState::Closed,
                            state == DockWindowVisualState::Minimized,
                            state == DockWindowVisualState::Foreground,
                        );
                        let key = crate::app::app_dock_window_control::dock_item_window_key(
                            &self.items[self.dock_pressed_frequent_item],
                        );
                        if let Some(running) = self.dock_running_windows.get(&key) {
                            if !running.window.0.is_null()
                                && unsafe {
                                    windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(
                                        running.window,
                                    ))
                                }
                                .as_bool()
                            {
                                self.dock_pressed_target_window = running.window;
                            }
                        }
                    }
                    self.mouse_down_hit = Some(frequent_item as *mut dyn Item);
                    self.mouse_down_hit_container =
                        Some(dock as *mut dyn crate::core::container::Container);
                    // SAFETY: captures the pointer stream for the press.
                    unsafe {
                        let _ = SetCapture(interaction_capture_hwnd);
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
                    self.prime_dock_minimize_snapshot();
                    return;
                }
                if !ctrl {
                    self.clear_selection();
                }
                self.mouse_down = false;
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ =
                            windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                return;
            }
        }

        // Legacy: a press outside every search box defocuses all widget search
        // boxes so their placeholders return; pressing a search box keeps focus
        // handling to that widget's own branch below.
        let clicked_search_box = self.widget_instances.iter().any(|instance| {
            if let Some(data) = instance.widget_data() {
                // SAFETY: the widget data lives in the app model.
                if self.desktop_icons_hidden && !unsafe { (*data).keep_when_desktop_hidden } {
                    return false;
                }
            }
            let rect = widget_instance_search_box_rect(instance);
            rect.right > rect.left && rect.bottom > rect.top && pt_in_rect(&rect, pt)
        });
        if !clicked_search_box {
            let mut search_defocused = false;
            for instance in &mut self.widget_instances {
                if let Some(searchable) = widget_instance_scrolling_mut(instance) {
                    if searchable.is_search_focused() {
                        searchable.set_search_focused(false);
                        search_defocused = true;
                    }
                }
            }
            if search_defocused && !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
        }

        // Widget press (move/resize handles, contents and standalone widgets).
        if let Some((widget_index, hit)) = self.hit_test_widget_at(pt) {
            // Legacy `OnLeftButtonDown` widget-hit order: tabs, the search box,
            // bottom-bar toggles and the folder button are handled before the
            // generic content press and do not select the widget first.
            let widget_type = self.widgets[widget_index].widget_type;
            match hit {
                WidgetHit::ListToggleBtn => {
                    if matches!(
                        widget_type,
                        DesktopWidgetType::FolderMapping
                            | DesktopWidgetType::FileCategories
                            | DesktopWidgetType::Collection
                            | DesktopWidgetType::CollectionGroup
                            | DesktopWidgetType::FileGroup
                    ) {
                        self.widgets[widget_index].list_mode =
                            !self.widgets[widget_index].list_mode;
                        self.invalidate_widget_content(widget_index, WidgetInvalidation::Slots);
                        self.save_layout_slots();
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
                    }
                    return;
                }
                WidgetHit::DateHeaderToggleBtn => {
                    if matches!(
                        widget_type,
                        DesktopWidgetType::FileCategories
                            | DesktopWidgetType::FolderMapping
                            | DesktopWidgetType::FileGroup
                    ) {
                        self.widgets[widget_index].date_headers =
                            !self.widgets[widget_index].date_headers;
                        self.widgets[widget_index].scroll_offset = 0;
                        if widget_type == DesktopWidgetType::FolderMapping {
                            if let Some(instance_index) =
                                self.widget_instance_index_for_data(widget_index)
                            {
                                if let WidgetInstance::FolderMapping(mapping) =
                                    &mut *self.widget_instances[instance_index]
                                {
                                    mapping.invalidate_filter_cache();
                                }
                            }
                        } else if widget_type == DesktopWidgetType::FileGroup {
                            if let Some(group) = self.file_group_mut(widget_index) {
                                group.invalidate_hosted_view();
                            }
                        } else {
                            self.rebuild_containers_and_items();
                        }
                        self.save_layout_slots();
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
                    }
                    return;
                }
                WidgetHit::OpenFolderBtn => {
                    let mut folder_index = Some(widget_index);
                    if widget_type == DesktopWidgetType::FileGroup {
                        folder_index = self
                            .file_group_mut(widget_index)
                            .map(|group| group.active_source_id())
                            .and_then(|id| self.find_widget_index_by_id(&id));
                    }
                    if let Some(index) = folder_index {
                        if self.widgets[index].widget_type == DesktopWidgetType::FolderMapping
                            && !self.widgets[index].source_folder_path.is_empty()
                        {
                            let path = self.widgets[index].source_folder_path.clone();
                            self.open_shell_path(&path);
                        }
                    }
                    return;
                }
                WidgetHit::SourceTab => {
                    let id = self
                        .file_group_mut(widget_index)
                        .map(|group| group.source_id_at_point(pt))
                        .unwrap_or_default();
                    if !id.is_empty() {
                        self.widgets[widget_index].active_category_id = id.clone();
                        self.widgets[widget_index].scroll_offset = 0;
                        let mut mouse_hit: Option<*mut dyn Item> = None;
                        if let Some(group) = self.file_group_mut(widget_index) {
                            group.invalidate_hosted_view();
                            mouse_hit = group
                                .source_tab_item_at_point(pt)
                                .map(|item| item as *mut dyn Item);
                        }
                        self.clear_selection();
                        if let Some(child_index) = self.find_widget_index_by_id(&id) {
                            self.widgets[child_index].selected = true;
                        }
                        self.mouse_down_widget_index = widget_index;
                        self.mouse_down_hit = mouse_hit;
                        if mouse_hit.is_some() {
                            // SAFETY: captures the pointer stream for the tab drag.
                            unsafe {
                                let _ = SetCapture(self.hwnd);
                            }
                            self.sync_keyboard_nav_from_selection();
                        }
                        self.save_layout_slots();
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
                    }
                    return;
                }
                WidgetHit::CategoryTab => {
                    if matches!(
                        widget_type,
                        DesktopWidgetType::FileCategories
                            | DesktopWidgetType::FolderMapping
                            | DesktopWidgetType::CollectionGroup
                            | DesktopWidgetType::FileGroup
                    ) {
                        let instance_index = self.widget_instance_index_for_data(widget_index);
                        let category_id = instance_index.map_or_else(String::new, |index| {
                            match &*self.widget_instances[index] {
                                WidgetInstance::FileCategories(widget) => {
                                    widget.category_id_at_point(pt)
                                }
                                WidgetInstance::FolderMapping(widget) => {
                                    widget.category_id_at_point(pt)
                                }
                                WidgetInstance::CollectionGroup(widget) => {
                                    widget.category_id_at_point(pt)
                                }
                                WidgetInstance::FileGroup(widget) => {
                                    widget.group_category_id_at_point(pt)
                                }
                                _ => String::new(),
                            }
                        });
                        if !category_id.is_empty() {
                            // FileGroup forwards the active category to its
                            // hosted source; other types store it themselves.
                            let target_data = if widget_type == DesktopWidgetType::FileGroup {
                                self.file_group_mut(widget_index)
                                    .and_then(|group| group.active_source_data_ptr())
                            } else {
                                Some(
                                    &mut self.widgets[widget_index]
                                        as *mut crate::types::DesktopWidget,
                                )
                            };
                            let Some(target_data) = target_data else {
                                return;
                            };
                            // SAFETY: the widget data lives in the app model.
                            unsafe {
                                (*target_data).active_category_id = category_id.clone();
                            }
                            self.widgets[widget_index].scroll_offset = 0;
                            if widget_type == DesktopWidgetType::CollectionGroup {
                                let mut tab_item: Option<*mut dyn Item> = None;
                                if let Some(group) = self.collection_group_mut(widget_index) {
                                    group.invalidate_filter_cache();
                                    tab_item = group
                                        .tab_item_at_point(pt)
                                        .map(|item| item as *mut dyn Item);
                                }
                                self.clear_selection();
                                if let Some(child_index) =
                                    self.find_widget_index_by_id(&category_id)
                                {
                                    self.widgets[child_index].selected = true;
                                }
                                self.mouse_down_widget_index = widget_index;
                                self.mouse_down_hit = tab_item;
                                if tab_item.is_some() {
                                    // SAFETY: captures the pointer for the tab drag.
                                    unsafe {
                                        let _ = SetCapture(self.hwnd);
                                    }
                                    self.sync_keyboard_nav_from_selection();
                                }
                            } else if widget_type == DesktopWidgetType::FileGroup {
                                if let Some(group) = self.file_group_mut(widget_index) {
                                    group.invalidate_hosted_view();
                                }
                            } else {
                                self.invalidate_widget_content(
                                    widget_index,
                                    WidgetInvalidation::Slots,
                                );
                            }
                            self.save_layout_slots();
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
                        }
                    }
                    return;
                }
                WidgetHit::SearchBox => {
                    let target_instance = self.widget_instance_index_for_data(widget_index);
                    // Blur every other widget search box.
                    if let Some(target) = target_instance {
                        for (index, instance) in self.widget_instances.iter_mut().enumerate() {
                            if index == target {
                                continue;
                            }
                            if let Some(searchable) = widget_instance_scrolling_mut(instance) {
                                searchable.set_search_focused(false);
                            }
                        }
                    }
                    self.select_widget_only(widget_index);
                    const MK_SHIFT: u32 = 0x0004;
                    let extend_selection = (wp.0 as u32 & MK_SHIFT) != 0;
                    if let Some(index) = target_instance {
                        let search_rect =
                            widget_instance_search_box_rect(&self.widget_instances[index]);
                        if let Some(searchable) =
                            widget_instance_scrolling_mut(&mut self.widget_instances[index])
                        {
                            searchable.begin_search_pointer_selection(
                                pt,
                                extend_selection,
                                search_rect,
                            );
                        }
                    }
                    self.mouse_down_widget_index = widget_index;
                    self.mouse_down_hit = None;
                    // SAFETY: captures the pointer stream for the selection drag.
                    unsafe {
                        let _ = SetCapture(self.hwnd);
                    }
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
                _ => {}
            }
            let mut host_input_area = false;
            let mut lua_frame = RECT::default();
            if self.widget_engine.is_some()
                && self.widgets[widget_index].widget_type
                    == crate::types::DesktopWidgetType::LuaScript
            {
                let widget = self.widgets[widget_index].clone();
                lua_frame = self.get_standalone_widget_frame_rect(&widget);
                if let Some(engine) = self.widget_engine.as_mut() {
                    engine.ensure_widget_loaded(&widget.id, &widget.package_id);
                    host_input_area = engine.is_host_input_at(
                        &widget.id,
                        pt.x - lua_frame.left,
                        pt.y - lua_frame.top,
                    );
                }
            }
            // Legacy `WidgetHit::Content`: pressing a member item selects it
            // (so a follow-up drag can start), pressing empty body space
            // starts a widget-local marquee instead of bubbling to the desktop.
            if hit == WidgetHit::Content
                && widget_type != DesktopWidgetType::LuaScript
                && !host_input_area
            {
                let mut member_item: Option<*mut dyn Item> = None;
                let mut container_ptr: crate::core::container::ContainerPtr =
                    crate::app::app_host::null_container_ptr();
                if let Some(instance_index) = self.widget_instance_index_for_data(widget_index) {
                    let body_rect = self.widget_instances[instance_index]
                        .widget_container_ref()
                        .map(crate::widgets::widget_base::WidgetContainer::body_rect)
                        .unwrap_or_default();
                    if let Some(ptr) = self.widget_instances[instance_index].container_ptr() {
                        container_ptr = ptr;
                        // SAFETY: the container lives in the runtime tree.
                        let container = unsafe { &mut *ptr };
                        let slots = container.slots();
                        for slot in slots {
                            let bounds = slot.bounds();
                            if pt_in_rect(&bounds, pt) && pt_in_rect(&body_rect, pt) {
                                member_item = slot.item();
                                break;
                            }
                        }
                    }
                }

                if let Some(member_item) = member_item {
                    // SAFETY: the slot item is owned by the desktop model and
                    // outlives the widget.
                    let selected = unsafe { (*member_item).is_selected() };
                    if ctrl {
                        self.clear_selection_outside_widget(widget_index);
                        if selected {
                            self.pending_ctrl_toggle_widget_item = Some(member_item);
                        } else {
                            // SAFETY: the item pointer is live for the press.
                            unsafe { (*member_item).set_selected(true) };
                        }
                    } else if !selected {
                        self.clear_selection();
                        // SAFETY: the item pointer is live for the press.
                        unsafe { (*member_item).set_selected(true) };
                    } else {
                        self.clear_selection_outside_widget(widget_index);
                    }
                    self.mouse_down_widget_index = widget_index;
                    self.mouse_down_hit = Some(member_item);
                    self.mouse_down_hit_container = Some(container_ptr);
                    // SAFETY: captures the pointer stream for the item drag.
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
                    self.sync_keyboard_nav_from_selection();
                    return;
                }

                // Empty content selects the widget itself and starts a marquee
                // clamped to this widget's viewport.
                self.clear_selection();
                self.widgets[widget_index].selected = true;
                self.mouse_down_widget_index = widget_index;
                self.marquee_widget_index = widget_index;
                self.marquee_initial_scroll_offset = self.get_marquee_scroll_offset();
                self.mouse_down_hit = None;
                // SAFETY: captures the pointer stream for the marquee.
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

            // An input field owns its pointer interaction; do not select the
            // containing Lua widget, otherwise the selection frame overlaps it.
            if host_input_area {
                self.clear_selection();
            } else {
                self.select_widget_only(widget_index);
            }
            self.mouse_down_widget_index = widget_index;
            self.widget_drag_original_cell = self.widgets[widget_index].grid_cell.clone();
            self.widget_drag_original_span = self.widgets[widget_index].grid_span;
            self.widget_preview_cell = self.widget_drag_original_cell.clone();
            self.widget_preview_span = self.widget_drag_original_span;
            self.drag_group_origin_x = self.widgets[widget_index].bounds.left;
            self.drag_group_origin_y = self.widgets[widget_index].bounds.top;
            if hit == WidgetHit::CollectionOpenBtn {
                self.select_widget_only(widget_index);
                self.open_collection_popup_at_ex(
                    widget_index,
                    pt,
                    "",
                    collection_popup_closed_by_pointer_down,
                );
                self.mouse_down = false;
                self.mouse_down_widget_index = usize::MAX;
                self.mouse_down_hit = None;
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ =
                            windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                return;
            }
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
            if self.widget_engine.is_some()
                && self.widgets[widget_index].widget_type
                    == crate::types::DesktopWidgetType::LuaScript
            {
                let widget = self.widgets[widget_index].clone();
                let frame = if lua_frame.right > lua_frame.left {
                    lua_frame
                } else {
                    self.get_standalone_widget_frame_rect(&widget)
                };
                let local_x = pt.x - frame.left;
                let local_y = pt.y - frame.top;
                let handled = self.widget_engine.as_mut().is_some_and(|engine| {
                    engine.handle_host_ui_pointer(&widget.id, local_x, local_y, 0, false)
                });
                if handled {
                    // SAFETY: the host-rendered field owns the keyboard.
                    unsafe { self.restore_interaction_input_focus() };
                    // SAFETY: parks the IME at the host input position.
                    unsafe { self.update_host_input_ime_position() };
                } else if let Some(engine) = self.widget_engine.as_mut() {
                    engine.invoke_mouse_event(
                        &widget.id,
                        "onMouseDown",
                        local_x,
                        local_y,
                        1,
                        0,
                    );
                }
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

        // Legacy: pressing the desktop body defocuses every widget search box,
        // so the placeholder returns once the caret leaves the box.
        let mut search_defocused = false;
        for instance in &mut self.widget_instances {
            if let Some(searchable) = widget_instance_scrolling_mut(instance) {
                if searchable.is_search_focused() {
                    searchable.set_search_focused(false);
                    search_defocused = true;
                }
            }
        }
        if search_defocused && !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                    Some(self.hwnd),
                    None,
                    false,
                );
            }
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
        // 与旧版 OnLeftButtonDown 末尾一致：图标/空白处按下后同样要捕获鼠标。
        // 缺少捕获时，拖拽途中指针一旦经过本进程之外的窗口（任务栏、悬浮窗、
        // 第三方浮层等），WM_MOUSEMOVE / WM_LBUTTONUP 会投递给那些窗口，
        // 拖动到集合组件上松手时应用收不到抬起消息，图标无法被放入集合。
        if !self.hwnd.0.is_null() {
            // SAFETY: captures the pointer stream for the press and invalidates
            // the overlay window.
            unsafe {
                let _ = SetCapture(self.hwnd);
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
        self.sync_keyboard_nav_from_selection();
    }

    /// Legacy `PrimeDockMinimizeSnapshot` press-time helper.
    pub(crate) fn prime_dock_minimize_snapshot(&mut self) {
        if self.floating_dock_visible
            || self.dock_pressed_window_action != DockClickAction::Minimize
            || self.dock_pressed_target_window.0.is_null()
            || self.dock_window_transition.is_none()
        {
            return;
        }
        if !self.hwnd.0.is_null()
            && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)) }.as_bool()
        {
            // SAFETY: paints the pressed state before the snapshot capture.
            let _ = unsafe { windows::Win32::Graphics::Gdi::UpdateWindow(self.hwnd) };
        }
        let target = self.dock_pressed_target_window;
        if let Some(transition) = self.dock_window_transition.as_mut() {
            transition.prime_minimize_snapshot(target);
        }
    }

    /// Legacy `OnMiddleButtonDown`.
    pub(crate) unsafe fn on_middle_button_down(&mut self, _wp: WPARAM, lp: LPARAM) {
        if !self.rename_edit.is_invalid()
            || self.mouse_down
            || self.drag_session.is_active()
            || self.widget_action != WidgetAction::None
        {
            return;
        }

        let pt = point_from_lparam(lp);
        if self.get_dock_container_at_point(pt).is_some() {
            return;
        }
        if self.is_collection_popup_interactive() && self.popup_widget_index < self.widgets.len() {
            let popup_widget = self.widgets[self.popup_widget_index].clone();
            let popup = self.get_collection_popup_rect(&popup_widget);
            if pt_in_rect(&popup, pt) {
                return;
            }
            self.close_collection_popup(true);
        }

        let Some((widget_index, _hit)) = self.hit_test_widget_at(pt) else {
            return;
        };

        unsafe { self.restore_interaction_input_focus() };
        self.select_widget_only(widget_index);
        self.mouse_down = true;
        self.mouse_down_point = pt;
        self.mouse_down_hit = None;
        self.mouse_down_widget_index = widget_index;
        self.marquee_active = false;
        self.marquee_widget_index = usize::MAX;
        self.marquee_dock_folder_popup = false;
        self.pending_ctrl_toggle_desktop_index = usize::MAX;
        self.pending_ctrl_toggle_widget_item = None;
        self.widget_action = WidgetAction::PendingMove;
        self.middle_button_widget_move = true;
        self.invalidate_drag_static_scene();
        self.widget_drag_original_cell = self.widgets[widget_index].grid_cell.clone();
        self.widget_drag_original_span = self.widgets[widget_index].grid_span;
        self.widget_preview_cell = self.widget_drag_original_cell.clone();
        self.widget_preview_span = self.widget_drag_original_span;
        self.drag_group_origin_x = self.widgets[widget_index].bounds.left;
        self.drag_group_origin_y = self.widgets[widget_index].bounds.top;
        // SAFETY: captures the pointer stream for the move gesture.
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::desktop_app::DesktopApp;
    use crate::types::{DesktopItem, DesktopWidget, GridPage};
    use crate::widgets::widget_base::{create_widget, WidgetApp, WidgetAppPtr};

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn lparam_for_point(point: POINT) -> LPARAM {
        LPARAM(
            (((point.y as u32 & 0xFFFF) << 16) | (point.x as u32 & 0xFFFF)) as isize,
        )
    }

    #[test]
    fn collection_popup_item_press_pins_owning_widget_container_as_drag_source() {
        let mut app = Box::new(DesktopApp::new());
        let app_ptr: *mut DesktopApp = &mut *app;
        app.self_ptr.set(app_ptr);

        let mut widget = DesktopWidget::new();
        widget.id = "collection-1".to_owned();
        widget.widget_type = DesktopWidgetType::Collection;
        widget.item_keys = vec!["ITEM_A".to_owned()];
        widget.grid_cell.page_id = "page-1".to_owned();
        widget.bounds = rect(800, 400, 900, 500);
        app.widgets.push(widget);

        let mut page = GridPage::new();
        page.id = "page-1".to_owned();
        page.bounds = rect(0, 0, 1920, 1080);
        page.work_area = rect(0, 0, 1920, 1040);
        page.columns = 8;
        page.rows = 6;
        page.cell_width = 92;
        page.cell_height = 112;
        page.gap_x = 16;
        page.gap_y = 16;
        app.grid_pages.push(page);
        app.layout_work_area = rect(0, 0, 1920, 1040);
        app.popup_widget_index = 0;
        app.popup_page_id = "page-1".to_owned();
        app.popup_animation.show_immediately();

        let mut item = DesktopItem::default();
        item.name = "A".to_owned();
        item.parsing_name = "C:\\A.lnk".to_owned();
        item.layout_key = "ITEM_A".to_owned();
        app.items.push(item);

        let data_ptr = &mut app.widgets[0] as *mut DesktopWidget;
        let widget_app_ptr: Option<WidgetAppPtr> = Some(app_ptr as *mut dyn WidgetApp);
        let mut instance = create_widget(Some(data_ptr), widget_app_ptr).expect("collection");
        let container = instance.container_ptr().expect("collection container");
        app.widget_container_ptrs.push(container);
        app.container_widget_data
            .insert((container as *mut ()) as usize, data_ptr);
        app.widget_instances.push(instance);

        let widget_clone = app.widgets[0].clone();
        let popup = app.get_collection_popup_rect(&widget_clone);
        let item_rect = app.get_collection_popup_item_rect(popup, 0);
        let point = POINT {
            x: (item_rect.left + item_rect.right) / 2,
            y: (item_rect.top + item_rect.bottom) / 2,
        };

        unsafe { app.on_left_button_down(WPARAM(0), lparam_for_point(point)) };

        assert!(app.items[0].selected, "pressing the popup item selects it");
        assert_eq!(
            app.mouse_down_hit_container,
            Some(container),
            "popup item drag must use the owning widget container as its source"
        );
        let hit = app.mouse_down_hit.expect("popup item hit");
        assert_eq!(unsafe { (*hit).container() }, Some(container));
        let selected = unsafe { (*container).selected_items() };
        assert_eq!(selected.len(), 1, "selected popup item is drag source material");
        assert!(!selected[0].is_null());

        let moved = POINT {
            x: point.x + 10,
            y: point.y,
        };
        unsafe { app.on_mouse_move(WPARAM(0), lparam_for_point(moved)) };
        assert!(
            app.drag_session.is_active(),
            "moving past the drag threshold starts a popup drag"
        );
        assert_eq!(app.drag_session.source(), Some(container));
        assert_eq!(app.drag_session.items().len(), 1);
    }
}
