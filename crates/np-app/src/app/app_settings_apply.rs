//! Port of the legacy `src/app/app_settings_apply.cpp`.
//!
//! Loads global/navigation/dock/category settings, applies the software
//! desktop visibility, the desktop passthrough hold and quick navigation
//! appearance.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
    VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RWIN, VK_SHIFT,
    VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, KillTimer, SetTimer, ShowWindow, SW_HIDE, SW_SHOW, SW_SHOWNA, SW_SHOWNOACTIVATE,
};

use crate::app::desktop_app::DesktopApp;
use crate::category_settings::{
    get_category_settings_path, load_category_settings, CategorySettings,
};
use crate::constants::{DESKTOP_PASSTHROUGH_HOLD_INTERVAL_MS, DESKTOP_PASSTHROUGH_HOLD_TIMER_ID};
use crate::dock_settings::{
    get_dock_settings_path, load_dock_settings, normalize_dock_settings, DockSettings,
};
use crate::general_settings::{get_general_settings_path, load_general_settings, GeneralSettings};
use crate::l10n;
use crate::navigation_settings::{
    get_navigation_settings_path, load_navigation_settings, NavigationSettings,
};
use crate::personalization::{
    get_personalization_path, load_personalization, make_quick_navigation_appearance_preset,
    PersonalizationSettings, APPEARANCE_PRESET_ACRYLIC_DARK, APPEARANCE_PRESET_ACRYLIC_LIGHT,
    APPEARANCE_PRESET_CUSTOM, APPEARANCE_PRESET_DARK, APPEARANCE_PRESET_LIGHT,
};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;

impl DesktopApp {
    /// Legacy `ShowSettingsWindow`.
    pub(crate) fn show_settings_window(&mut self) {
        if self.settings_window.is_some() {
            self.show_settings_pending = false;
            // The web settings host owns the native window; its `show` port
            // lands with `settings_window.cpp`.
        } else {
            self.show_settings_pending = true;
        }
    }

    /// Legacy `LoadNavigationSettingsAndApply`.
    pub(crate) fn load_navigation_settings_and_apply(&mut self) {
        let mut settings = NavigationSettings::default();
        load_navigation_settings(&get_navigation_settings_path(), &mut settings);
        self.navigation_settings = settings;
        unsafe { self.apply_navigation_hotkey() };
    }

    /// Legacy `IsDesktopPassthroughHotkeyDown`.
    #[must_use]
    pub(crate) fn is_desktop_passthrough_hotkey_down(&self) -> bool {
        let key_down =
            |virtual_key: i32| unsafe { GetAsyncKeyState(virtual_key) } as u16 & 0x8000 != 0;
        if !key_down(self.general_settings.desktop_passthrough_hotkey_virtual_key as i32) {
            return false;
        }
        let modifiers = self.general_settings.desktop_passthrough_hotkey_modifiers;
        if modifiers & MOD_CONTROL != 0 && !key_down(VK_CONTROL.0 as i32) {
            return false;
        }
        if modifiers & MOD_ALT != 0 && !key_down(VK_MENU.0 as i32) {
            return false;
        }
        if modifiers & MOD_SHIFT != 0 && !key_down(VK_SHIFT.0 as i32) {
            return false;
        }
        if modifiers & MOD_WIN != 0 && !key_down(VK_LWIN.0 as i32) && !key_down(VK_RWIN.0 as i32) {
            return false;
        }
        true
    }

    /// Legacy `IsDesktopPassthroughPointerDown`.
    #[must_use]
    pub(crate) fn is_desktop_passthrough_pointer_down(&self) -> bool {
        [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
            .into_iter()
            .any(|key| unsafe { GetAsyncKeyState(key.0 as i32) } as u16 & 0x8000 != 0)
    }

    /// Legacy `EndDesktopPassthroughHold`.
    pub(crate) unsafe fn end_desktop_passthrough_hold(&mut self, restore_desktop: bool) {
        if !self.desktop_passthrough_hotkey_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.desktop_passthrough_hotkey_hwnd)).as_bool() }
        {
            let _ = unsafe {
                KillTimer(
                    Some(self.desktop_passthrough_hotkey_hwnd),
                    DESKTOP_PASSTHROUGH_HOLD_TIMER_ID,
                )
            };
        }

        if !self.desktop_passthrough_hold_active {
            return;
        }
        self.desktop_passthrough_hold_active = false;

        if !restore_desktop
            || !self.custom_desktop_visible
            || self.hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.hwnd)).as_bool() }
        {
            return;
        }

        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.desktop_backdrop_compositor.borrow_mut().set_visible(true);
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(self.hwnd);
        }
    }

    /// Legacy `BeginDesktopPassthroughHold`.
    pub(crate) unsafe fn begin_desktop_passthrough_hold(&mut self) {
        if self.desktop_passthrough_hold_active
            || !self.desktop_passthrough_hotkey_registered
            || !self.general_settings.desktop_passthrough_hotkey_enabled
            || !self.custom_desktop_visible
            || self.hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.hwnd)).as_bool() }
            || self.desktop_passthrough_hotkey_hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.desktop_passthrough_hotkey_hwnd)).as_bool() }
        {
            return;
        }

        if self.is_desktop_passthrough_pointer_down()
            || self.mouse_down
            || self.marquee_active
            || self.drag_session.is_active()
            || self.drag_drop_controller.is_transport_active()
            || unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() }
                != HWND::default()
        {
            return;
        }

        let timer = unsafe {
            SetTimer(
                Some(self.desktop_passthrough_hotkey_hwnd),
                DESKTOP_PASSTHROUGH_HOLD_TIMER_ID,
                DESKTOP_PASSTHROUGH_HOLD_INTERVAL_MS,
                None,
            )
        };
        if timer == 0 {
            return;
        }

        self.hide_drag_hint_window();
        self.desktop_passthrough_hold_active = true;
        if !self.desktop_passthrough_hold_active
            || self.hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.hwnd)).as_bool() }
        {
            return;
        }
        self.desktop_backdrop_compositor.borrow_mut().set_visible(false);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// Legacy `UnregisterDesktopPassthroughHotkey`.
    pub(crate) unsafe fn unregister_desktop_passthrough_hotkey(&mut self) {
        unsafe { self.end_desktop_passthrough_hold(true) };
        if self.desktop_passthrough_hotkey_registered
            && !self.desktop_passthrough_hotkey_hwnd.0.is_null()
        {
            let _ = unsafe {
                UnregisterHotKey(
                    Some(self.desktop_passthrough_hotkey_hwnd),
                    crate::constants::DESKTOP_PASSTHROUGH_HOTKEY_ID,
                )
            };
        }
        self.desktop_passthrough_hotkey_registered = false;
        self.desktop_passthrough_hotkey_hwnd = HWND::default();
    }

    /// Legacy `ApplyDesktopPassthroughHotkey`.
    pub(crate) unsafe fn apply_desktop_passthrough_hotkey(&mut self) {
        unsafe { self.unregister_desktop_passthrough_hotkey() };
        if !self.general_settings.desktop_passthrough_hotkey_enabled
            || !self.custom_desktop_visible
            || self.general_settings.desktop_passthrough_hotkey_virtual_key == 0
        {
            return;
        }

        let target = if !self.control_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.control_hwnd)).as_bool() }
        {
            self.control_hwnd
        } else if !self.input_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() }
        {
            self.input_hwnd
        } else {
            self.hwnd
        };
        if target.0.is_null() {
            return;
        }

        let modifiers = HOT_KEY_MODIFIERS(
            self.general_settings.desktop_passthrough_hotkey_modifiers | MOD_NOREPEAT.0,
        );
        let registered = unsafe {
            RegisterHotKey(
                Some(target),
                crate::constants::DESKTOP_PASSTHROUGH_HOTKEY_ID,
                modifiers,
                self.general_settings.desktop_passthrough_hotkey_virtual_key,
            )
        }
        .is_ok();
        self.desktop_passthrough_hotkey_registered = registered;
        if registered {
            self.desktop_passthrough_hotkey_hwnd = target;
            write_diagnostic_log_entry(
                "Desktop passthrough hold hotkey registered",
                DiagnosticLogLevel::Info,
            );
        } else {
            write_diagnostic_log_entry(
                "Desktop passthrough hold hotkey registration failed",
                DiagnosticLogLevel::Error,
            );
        }
    }

    /// Legacy `LoadGeneralSettingsAndApply`.
    pub(crate) fn load_general_settings_and_apply(&mut self) {
        let dock_enabled = self.general_settings.dock_enabled;
        let mut settings = GeneralSettings::default();
        load_general_settings(&get_general_settings_path(), &mut settings);
        self.general_settings = settings;
        l10n::set_language(&self.general_settings.language);
        self.general_settings.dock_enabled = dock_enabled;
        self.general_settings.quick_nav_theme = self.general_settings.quick_nav_theme.clamp(0, 3);
        unsafe {
            self.set_software_desktop_enabled(self.general_settings.software_desktop_enabled, false)
        };
        self.apply_quick_navigation_appearance();
    }

    /// Legacy `ApplyQuickNavigationAppearance`.
    pub(crate) fn apply_quick_navigation_appearance(&mut self) {
        let global_appearance = self.get_resolved_personalization();
        let quick_nav_preset_ids = [
            APPEARANCE_PRESET_DARK,
            APPEARANCE_PRESET_LIGHT,
            APPEARANCE_PRESET_ACRYLIC_DARK,
            APPEARANCE_PRESET_ACRYLIC_LIGHT,
        ];
        let preset_id = if global_appearance.background_preset == APPEARANCE_PRESET_CUSTOM {
            quick_nav_preset_ids[self.general_settings.quick_nav_theme.clamp(0, 3) as usize]
        } else {
            global_appearance.background_preset
        };
        let appearance = make_quick_navigation_appearance_preset(preset_id);

        let luminance = appearance.widget_bg_r * 0.2126
            + appearance.widget_bg_g * 0.7152
            + appearance.widget_bg_b * 0.0722;
        self.quick_nav_light_theme = (preset_id == APPEARANCE_PRESET_LIGHT
            || preset_id == APPEARANCE_PRESET_ACRYLIC_LIGHT)
            || luminance >= 0.55;
        self.quick_nav_glass_theme = appearance.glass_enabled;
        self.quick_nav_blur_radius = appearance.glass_blur_radius.clamp(4.0, 48.0);
        self.quick_nav_appearance = appearance;
    }

    /// Legacy `LoadDockSettingsAndApply`.
    pub(crate) unsafe fn load_dock_settings_and_apply(&mut self, capture_original: bool) {
        // 记录软件启动前系统任务栏的原始状态，供退出时还原。
        // 仅在启动早期捕获一次(captureOriginal=true); 设置变更回调中
        // 不得重捕, 否则会把软件自身改过的状态误记为"原始", 导致退出还原错误。
        if capture_original {
            self.system_taskbar_original_auto_hide =
                crate::dock_settings::is_system_taskbar_auto_hide_enabled();
            self.system_taskbar_original_edge_top =
                crate::dock_settings::is_system_taskbar_edge_top();
        }

        let mut settings = DockSettings::default();
        load_dock_settings(&get_dock_settings_path(), &mut settings);
        normalize_dock_settings(&mut settings);
        crate::dock_settings::set_system_taskbar_policy(settings.system_taskbar_policy);
        settings.system_taskbar_auto_hide =
            crate::dock_settings::is_system_taskbar_auto_hide_enabled();
        crate::dock_settings::set_system_taskbar_alignment_centered(
            settings.system_taskbar_alignment == 1,
        );
        settings.system_taskbar_alignment =
            if crate::dock_settings::is_system_taskbar_alignment_centered() {
                1
            } else {
                0
            };
        self.dock_settings = settings;
        unsafe { self.apply_floating_dock_hotkey() };
        crate::app::app_taskbar_integration::SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.refresh_system_taskbar_appearance(true, false);
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `LoadCategorySettingsAndApply`.
    pub(crate) fn load_category_settings_and_apply(&mut self) {
        let mut settings = CategorySettings::defaults();
        load_category_settings(&get_category_settings_path(), &mut settings);
        self.category_settings = settings;
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `GetResolvedPersonalization`.
    #[must_use]
    pub(crate) fn get_resolved_personalization(&self) -> PersonalizationSettings {
        let mut personalization = PersonalizationSettings::dark_preset();
        load_personalization(&get_personalization_path(), &mut personalization, None);
        personalization
    }

    /// Legacy `IsLightContentTheme`.
    #[must_use]
    pub(crate) fn is_light_content_theme(&self) -> bool {
        self.get_resolved_personalization().content_theme == 1
    }

    /// Legacy `GetCategorizedWidgetTabFontSize`.
    #[must_use]
    pub(crate) fn categorized_widget_tab_font_size(&self) -> f32 {
        self.get_resolved_personalization()
            .categorized_tab_font_size
            .clamp(10.0, 22.0)
    }

    /// Legacy `SetSoftwareDesktopEnabled`.
    pub(crate) unsafe fn set_software_desktop_enabled(&mut self, enabled: bool, persist: bool) {
        let was_enabled = self.custom_desktop_visible;
        if !enabled {
            unsafe { self.end_desktop_passthrough_hold(false) };
        }
        self.custom_desktop_visible = enabled;
        self.general_settings.software_desktop_enabled = enabled;
        if persist {
            crate::general_settings::save_general_settings(
                &get_general_settings_path(),
                &self.general_settings,
            );
        }

        if self.hwnd.0.is_null() || !unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            unsafe { self.apply_desktop_passthrough_hotkey() };
            return;
        }

        if !enabled {
            if was_enabled {
                self.save_layout_slots();
                self.hide_drag_hint_window();
            }
            self.desktop_backdrop_compositor.borrow_mut().set_visible(false);
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            if !self.input_hwnd.0.is_null() && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() }
            {
                unsafe {
                    let _ = ShowWindow(self.input_hwnd, SW_HIDE);
                }
            }
            unsafe { self.restore_explorer_icons() };
            unsafe { self.apply_desktop_passthrough_hotkey() };
            return;
        }

        self.desktop_icons_hidden = false;
        if self.explorer_desktop_recreate_pending {
            unsafe { self.recover_desktop_host_after_explorer_restart() };
            return;
        }

        unsafe { self.hide_explorer_icons() };
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
        if !self.desktop_backdrop_compositor.borrow().is_available() {
            let initialized = self
                .desktop_backdrop_compositor
                .borrow_mut()
                .initialize(self.hwnd);
            if initialized {
                self.native_glass_panel_ready_logged = false;
                crate::utils::write_diagnostic_log_entry(
                    "Native desktop CompositionBackdropBrush initialized",
                    crate::utils::DiagnosticLogLevel::Info,
                );
            } else {
                let message = format!(
                    "Native desktop CompositionBackdropBrush unavailable: {}",
                    self.desktop_backdrop_compositor.borrow().last_error()
                );
                crate::utils::write_diagnostic_log_entry(
                    &message,
                    crate::utils::DiagnosticLogLevel::Info,
                );
            }
        }
        self.desktop_backdrop_compositor.borrow_mut().set_visible(true);
        if !self.input_hwnd.0.is_null() && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() } {
            unsafe {
                let _ = ShowWindow(self.input_hwnd, SW_SHOWNA);
            }
        }
        if !self.control_hwnd.0.is_null() && unsafe { IsWindow(Some(self.control_hwnd)).as_bool() }
        {
            unsafe {
                SetTimer(
                    Some(self.control_hwnd),
                    crate::constants::DESKTOP_HOST_WATCH_TIMER_ID,
                    crate::constants::DESKTOP_HOST_WATCH_INTERVAL_MS,
                    None,
                );
            }
        }
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
        }
        if !was_enabled {
            self.reload_items();
        }
        unsafe { self.apply_desktop_passthrough_hotkey() };
    }
}

fn point_inside_rect(rect: &windows::Win32::Foundation::RECT, point: windows::Win32::Foundation::POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

impl DesktopApp {
    /// Body rectangle of a widget container, when it has one.
    fn widget_body_rect(&self, widget_index: usize) -> Option<windows::Win32::Foundation::RECT> {
        let instance_index = self.widget_instance_index_for_data(widget_index)?;
        self.widget_instances[instance_index]
            .widget_container_ref()
            .map(crate::widgets::widget_base::WidgetContainer::body_rect)
    }

    /// Legacy `ToggleDesktopIconsVisibility`.
    pub(crate) fn toggle_desktop_icons_visibility(&mut self) {
        self.desktop_icons_hidden = !self.desktop_icons_hidden;
        self.clear_hidden_hint();

        if self.desktop_icons_hidden
            && self.get_open_popup_widget().is_some()
            && !self.is_open_popup_retained()
        {
            self.close_collection_popup(true);
        }
        // Closing the Lua panel on hide is wired with the Lua panel suite.

        if !self.hwnd.0.is_null()
            && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool() }
        {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `IsRetainedContainer`.
    #[must_use]
    pub(crate) fn is_retained_container(
        &self,
        container: crate::core::container::ContainerPtr,
    ) -> bool {
        if container.is_null() {
            return false;
        }
        if !self.desktop_icons_hidden {
            return true;
        }
        if self
            .dock_container_ptrs
            .iter()
            .any(|&dock| std::ptr::addr_eq(dock, container))
        {
            // The floating dock container lands with its suite.
            return self.dock_settings.keep_when_desktop_hidden;
        }
        // The Dock folder popup container lands with the Dock suite.
        let Some(&data) = self
            .container_widget_data
            .get(&((container as *mut ()) as usize))
        else {
            return false;
        };
        if self.popup_anchored_to_dock
            && self.dock_settings.keep_when_desktop_hidden
            && self.popup_widget_index < self.widgets.len()
            && std::ptr::addr_eq(&self.widgets[self.popup_widget_index], data)
        {
            return true;
        }
        // SAFETY: widget data outlives the runtime container tree.
        unsafe { (*data).keep_when_desktop_hidden }
    }

    /// Legacy `HasRetainedElements`.
    #[must_use]
    pub(crate) fn has_retained_elements(&self) -> bool {
        if self.dock_settings.keep_when_desktop_hidden && !self.dock_container_ptrs.is_empty() {
            return true;
        }
        self.widgets.iter().any(|widget| {
            widget.keep_when_desktop_hidden && !crate::utils::is_rect_empty_rect(&widget.bounds)
        })
    }

    /// Legacy `IsOpenPopupRetained`.
    #[must_use]
    pub(crate) fn is_open_popup_retained(&self) -> bool {
        if !self.desktop_icons_hidden {
            return self.popup_widget_index < self.widgets.len();
        }
        if self.popup_widget_index >= self.widgets.len() {
            return false;
        }
        self.widgets[self.popup_widget_index].keep_when_desktop_hidden
    }

    /// Legacy `IsPointOnRetainedElement`.
    #[must_use]
    pub(crate) fn is_point_on_retained_element(
        &self,
        point: windows::Win32::Foundation::POINT,
    ) -> bool {
        // The open popup is currently never hit here because popup geometry is
        // ported with `app_popup_geometry.cpp`.
        if self.is_open_popup_retained() {
            return false;
        }
        if let Some(dock) = self.get_dock_container_at_point(point) {
            if !dock.is_null() && self.dock_settings.keep_when_desktop_hidden {
                return true;
            }
        }
        for widget_index in 0..self.widgets.len() {
            let widget = &self.widgets[widget_index];
            if !widget.keep_when_desktop_hidden {
                continue;
            }
            if self.hit_test_standalone_widget_index(point) == Some(widget_index) {
                return true;
            }
            if !crate::utils::is_rect_empty_rect(&widget.bounds)
                && point_inside_rect(&widget.bounds, point)
            {
                return true;
            }
            if let Some(body) = self.widget_body_rect(widget_index) {
                if point_inside_rect(&body, point) {
                    return true;
                }
            }
        }
        false
    }

    /// Legacy `ShowHiddenHint`.
    pub(crate) fn show_hidden_hint(&mut self) {
        if !self.general_settings.double_click_hide_desktop {
            return;
        }
        self.show_hidden_hint = true;
        // SAFETY: plain tick query.
        self.hidden_hint_start_tick =
            unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        if !self.hwnd.0.is_null()
            && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool() }
        {
            // SAFETY: the overlay window owns the hint timer.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(
                    Some(self.hwnd),
                    crate::constants::HIDDEN_HINT_TIMER_ID,
                    100,
                    None,
                );
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `ClearHiddenHint`.
    pub(crate) fn clear_hidden_hint(&mut self) {
        self.show_hidden_hint = false;
        self.hidden_hint_start_tick = 0;
        if !self.hwnd.0.is_null()
            && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool() }
        {
            // SAFETY: the overlay window owns the hint timer.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                    Some(self.hwnd),
                    crate::constants::HIDDEN_HINT_TIMER_ID,
                );
            }
        }
    }

    /// Legacy `ShowWidgetAddedHint`.
    pub(crate) fn show_widget_added_hint(&mut self) {
        self.show_widget_added_hint = true;
        // SAFETY: plain tick query.
        self.widget_added_hint_start_tick =
            unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        if !self.hwnd.0.is_null()
            && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool() }
        {
            // SAFETY: the overlay window owns the hint timer.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(
                    Some(self.hwnd),
                    crate::constants::WIDGET_ADDED_HINT_TIMER_ID,
                    100,
                    None,
                );
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `ClearWidgetAddedHint`.
    pub(crate) fn clear_widget_added_hint(&mut self) {
        self.show_widget_added_hint = false;
        self.widget_added_hint_start_tick = 0;
        if !self.hwnd.0.is_null()
            && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool() }
        {
            // SAFETY: the overlay window owns the hint timer.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                    Some(self.hwnd),
                    crate::constants::WIDGET_ADDED_HINT_TIMER_ID,
                );
            }
        }
    }
}
