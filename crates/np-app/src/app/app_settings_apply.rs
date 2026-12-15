//! Port of the legacy `src/app/app_settings_apply.cpp`.
//!
//! Loads global/navigation/dock/category settings, applies the software
//! desktop visibility, the desktop passthrough hold and quick navigation
//! appearance.

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::EM_SETCUEBANNER;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
    VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RWIN, VK_SHIFT,
    VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, KillTimer, SendMessageW, SetTimer, SetWindowTextW, ShowWindow, SW_HIDE, SW_SHOW,
    SW_SHOWNA, SW_SHOWNOACTIVATE,
};

use crate::app::desktop_app::DesktopApp;
use crate::category_settings::{
    get_category_settings_path, load_category_settings, CategorySettings,
};
use crate::constants::{DESKTOP_PASSTHROUGH_HOLD_INTERVAL_MS, DESKTOP_PASSTHROUGH_HOLD_TIMER_ID};
use crate::dock_settings::{
    get_dock_settings_path, load_dock_settings, normalize_dock_settings, DockSettings,
    SystemTaskbarThemeMode,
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
use crate::settings_window::{HotkeySettingTarget, SettingsWindow};
use crate::types::DesktopWidgetType;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;

impl DesktopApp {
    /// Legacy `ShowSettingsWindow`.
    pub(crate) fn show_settings_window(&mut self) {
        if let Some(window) = self.settings_window.as_mut() {
            self.show_settings_pending = false;
            window.show();
        } else {
            self.show_settings_pending = true;
        }
    }

    /// Legacy `SettingsWindow` construction plus callback registration in
    /// `app_run.cpp`.
    ///
    /// # Safety
    /// `self` must stay boxed for the lifetime of the callbacks.
    pub(crate) unsafe fn create_settings_window(&mut self, instance: HINSTANCE) -> bool {
        let mut window = Box::new(SettingsWindow::new());
        if !unsafe { window.init_host(instance) } {
            write_diagnostic_log_entry("SettingsWindow::Init failed", DiagnosticLogLevel::Error);
            return false;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return false;
        }
        let settings_ptr = window.as_mut() as *mut SettingsWindow;

        window.set_reload_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).on_settings_reload();
            }
        }));
        window.set_exit_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).request_exit();
            }
        }));
        window.set_restart_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).request_restart();
            }
        }));
        window.set_invalidate_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).on_settings_invalidate();
            }
        }));
        window.set_glass_status_provider(Box::new(move || {
            if app_ptr.is_null() {
                String::new()
            } else {
                unsafe { (*app_ptr).get_glass_backend_status_text() }
            }
        }));
        window.set_animation_diagnostics_toggle_callback(Box::new(move |enabled| unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).scheduler.set_diagnostics_enabled(enabled);
            }
        }));
        window.set_animation_diagnostics_provider(Box::new(move || {
            if app_ptr.is_null() {
                return String::new();
            }
            let metrics = unsafe { (*app_ptr).scheduler.metrics() };
            format!(
                "Target {:.1} Hz | effective {:.1} Hz\n\
                 frames requested {} | delivered {} | skipped {}\n\
                 active animations {} | timers {}\n\
                 interval p50/p95/p99 {:.2} / {:.2} / {:.2} ms\n\
                 UI p50/p95/p99 {:.2} / {:.2} / {:.2} ms\n\
                 Commit p50/p95/p99 {:.2} / {:.2} / {:.2} ms",
                metrics.target_refresh_hz,
                metrics.effective_refresh_hz,
                metrics.requested_frames,
                metrics.delivered_frames,
                metrics.skipped_frames,
                metrics.active_animations,
                metrics.active_timers,
                metrics.frame_interval_p50_ms,
                metrics.frame_interval_p95_ms,
                metrics.frame_interval_p99_ms,
                metrics.ui_work_p50_ms,
                metrics.ui_work_p95_ms,
                metrics.ui_work_p99_ms,
                metrics.commit_p50_ms,
                metrics.commit_p95_ms,
                metrics.commit_p99_ms,
            )
        }));
        window.set_hotkey_availability_callback(Box::new(
            move |target, modifiers, virtual_key| {
                if app_ptr.is_null() {
                    return false;
                }
                unsafe { (*app_ptr).settings_hotkey_available(target, modifiers, virtual_key) }
            },
        ));
        window.set_navigation_settings_changed_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).load_navigation_settings_and_apply();
            }
        }));
        window.set_general_settings_changed_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                let app = &mut *app_ptr;
                app.load_general_settings_and_apply();
                if app.quick_navigation_open {
                    app.invalidate_quick_navigation_window(false);
                }
            }
        }));
        window.set_language_changed_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).apply_language_change();
            }
        }));
        window.set_dock_enabled_changed_callback(Box::new(move |enabled| unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).on_settings_dock_enabled_changed(enabled);
            }
        }));
        window.set_dock_settings_preview_changed_callback(Box::new(move |settings| unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).on_settings_dock_preview_changed(settings);
            }
        }));
        window.set_dock_settings_changed_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).on_settings_dock_changed();
            }
        }));
        window.set_personalization_changed_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).refresh_system_taskbar_appearance(false, false);
            }
        }));
        window.set_display_settings_changed_callback(Box::new(move || unsafe {
            if app_ptr.is_null() || settings_ptr.is_null() {
                return;
            }
            let settings = &*settings_ptr;
            let values = (
                settings.icon_spacing_scale_,
                settings.component_spacing_scale_,
                settings.item_font_size_,
                settings.item_font_weight_,
                settings.shortcut_arrow_mode_,
                settings.icon_beautify_enabled_,
                settings.icon_beautify_mode_,
                settings.icon_beautify_bg_opacity_,
                settings.icon_beautify_gradient_enabled_,
                settings.icon_beautify_bg_start_r_,
                settings.icon_beautify_bg_start_g_,
                settings.icon_beautify_bg_start_b_,
                settings.icon_beautify_bg_end_r_,
                settings.icon_beautify_bg_end_g_,
                settings.icon_beautify_bg_end_b_,
                settings.icon_beautify_gradient_direction_,
            );
            let app = &mut *app_ptr;
            app.set_icon_spacing(values.0);
            app.set_component_spacing(values.1);
            app.set_item_font_size(values.2);
            app.set_item_font_weight(values.3 as i32);
            app.set_shortcut_arrow_mode(values.4);
            app.set_icon_beautify_settings(
                values.5, values.6, values.7, values.8, values.9, values.10, values.11, values.12,
                values.13, values.14, values.15,
            );
        }));
        window.set_category_settings_changed_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).load_category_settings_and_apply();
            }
        }));
        window.set_component_spacing_maximum_provider(Box::new(move || {
            if app_ptr.is_null() {
                crate::widget_spacing_rules::MAXIMUM_COMPONENT_SCALE
            } else {
                unsafe { (*app_ptr).get_maximum_component_spacing_scale() }
            }
        }));

        window.sync_display_settings(
            self.icon_spacing_scale,
            self.component_spacing_scale,
            self.item_font_size,
            self.item_font_weight as f32,
            self.shortcut_arrow_mode,
            self.icon_beautify_enabled,
            self.icon_beautify_mode,
            self.icon_beautify_bg_opacity,
            self.icon_beautify_gradient_enabled,
            self.icon_beautify_bg_start_r,
            self.icon_beautify_bg_start_g,
            self.icon_beautify_bg_start_b,
            self.icon_beautify_bg_end_r,
            self.icon_beautify_bg_end_g,
            self.icon_beautify_bg_end_b,
            self.icon_beautify_gradient_direction,
        );
        window.sync_dock_enabled(self.general_settings.dock_enabled);
        // Wallpaper rotation applies through the always-alive desktop
        // window, so closing settings does not stop the carousel.
        window.set_rotation_dispatch_window(self.hwnd);
        {
            let mut rotation =
                crate::wallpaper::wallpaper_rotator::WallpaperRotationSettings::default();
            if crate::wallpaper::wallpaper_rotator::WallpaperRotator::load_settings(
                &mut rotation,
            ) && rotation.enabled
            {
                window.resume_rotation_if_enabled();
            }
        }

        self.settings_window = Some(window);
        true
    }

    fn on_settings_reload(&mut self) {
        let mut migrated_layout = false;
        for widget in &mut self.widgets {
            if widget.widget_type != DesktopWidgetType::LuaScript
                || !widget.package_id.is_empty()
                || widget.legacy_script_path.is_empty()
            {
                continue;
            }
            if let Some(package_id) =
                crate::widget_engine::resolve_legacy_widget_package(&widget.legacy_script_path)
            {
                widget.package_id = package_id;
                widget.legacy_script_path.clear();
                migrated_layout = true;
            }
        }
        if migrated_layout {
            self.save_layout_slots();
        }
        self.reload_items();
        if let Some(window) = self.settings_window.as_mut() {
            window.sync_dock_enabled(self.general_settings.dock_enabled);
        }
    }

    fn on_settings_invalidate(&mut self) {
        self.apply_quick_navigation_appearance();
        if self.quick_navigation_open {
            self.invalidate_quick_navigation_window(false);
        }
        if self.dock_settings.system_taskbar_follow_personalization
            || self.dock_settings.system_taskbar_visible_window.theme_mode
                == SystemTaskbarThemeMode::FollowGlobal
            || self.dock_settings.system_taskbar_maximized_window.theme_mode
                == SystemTaskbarThemeMode::FollowGlobal
            || self.dock_settings.system_taskbar_shell_ui.theme_mode
                == SystemTaskbarThemeMode::FollowGlobal
        {
            self.refresh_system_taskbar_appearance(false, false);
        }
        if !self.hwnd.0.is_null() {
            self.invalidate_all_widget_slots();
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                let _ = windows::Win32::Graphics::Gdi::UpdateWindow(self.hwnd);
            }
        }
    }

    fn invalidate_all_widget_slots(&mut self) {
        for container in &mut self.containers {
            container.slot_cache().invalidate();
        }
    }

    fn settings_hotkey_available(
        &self,
        target: HotkeySettingTarget,
        modifiers: u32,
        virtual_key: u32,
    ) -> bool {
        if virtual_key == 0 {
            return false;
        }
        let normalized = modifiers & (MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN);
        let matches = |configured_modifiers: u32, configured_virtual_key: u32| {
            normalized == (configured_modifiers & (MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN))
                && virtual_key == configured_virtual_key
        };
        match target {
            HotkeySettingTarget::QuickNavigation => {
                if self.navigation_settings.enabled
                    && matches(
                        self.navigation_settings.modifiers,
                        self.navigation_settings.virtual_key,
                    )
                {
                    return self.navigation_hotkey_registered;
                }
            }
            HotkeySettingTarget::DesktopPassthrough => {
                if self.general_settings.desktop_passthrough_hotkey_enabled
                    && self.custom_desktop_visible
                    && matches(
                        self.general_settings.desktop_passthrough_hotkey_modifiers,
                        self.general_settings.desktop_passthrough_hotkey_virtual_key,
                    )
                {
                    return self.desktop_passthrough_hotkey_registered;
                }
            }
            HotkeySettingTarget::FloatingDock => {
                if self.general_settings.dock_enabled
                    && self.dock_settings.floating_shortcut_mode
                    && matches(
                        self.dock_settings.floating_hotkey_modifiers,
                        self.dock_settings.floating_hotkey_virtual_key,
                    )
                {
                    return self.floating_dock_hotkey_registered;
                }
            }
            HotkeySettingTarget::None => return false,
        }

        let probe = if window_valid(self.control_hwnd) {
            self.control_hwnd
        } else if window_valid(self.input_hwnd) {
            self.input_hwnd
        } else {
            self.hwnd
        };
        if !window_valid(probe) {
            return false;
        }
        let registered = unsafe {
            RegisterHotKey(
                Some(probe),
                crate::constants::SETTINGS_HOTKEY_PROBE_ID,
                HOT_KEY_MODIFIERS(normalized | MOD_NOREPEAT.0),
                virtual_key,
            )
        }
        .is_ok();
        if registered {
            let _ = unsafe {
                UnregisterHotKey(Some(probe), crate::constants::SETTINGS_HOTKEY_PROBE_ID)
            };
        }
        registered
    }

    fn on_settings_dock_enabled_changed(&mut self, enabled: bool) {
        if self.general_settings.dock_enabled == enabled {
            return;
        }
        self.general_settings.dock_enabled = enabled;
        unsafe { self.apply_floating_dock_hotkey() };
        self.update_layout_work_area(false);
        if !enabled {
            self.restore_dock_entries_to_desktop();
        }
        self.layout_items();
        self.save_layout_slots();
        self.invalidate_drag_static_scene();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    fn on_settings_dock_preview_changed(&mut self, settings: &DockSettings) {
        let mut normalized = settings.clone();
        normalize_dock_settings(&mut normalized);

        let mut previous_dock_rects = Vec::new();
        for container in &self.dock_container_ptrs {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock containers live in the app-owned runtime tree.
            let dock = unsafe { &**container }
                as *const dyn crate::core::container::Container
                as *const crate::core::dock::DockContainer;
            // SAFETY: `dock` points at the same live container.
            let dock = unsafe { &*dock };
            previous_dock_rects.push(dock.get_interactive_bounds());
        }

        let layout_changed = normalized.position != self.dock_settings.position
            || normalized.edge_attached != self.dock_settings.edge_attached
            || normalized.floating_shortcut_mode != self.dock_settings.floating_shortcut_mode
            || normalized.monitor_scope != self.dock_settings.monitor_scope
            || normalized.show_windows_button != self.dock_settings.show_windows_button
            || normalized.show_frequent_items != self.dock_settings.show_frequent_items
            || normalized.frequent_item_count != self.dock_settings.frequent_item_count
            || (normalized.thickness_scale - self.dock_settings.thickness_scale).abs() > 0.0001;

        self.dock_settings = normalized;
        unsafe { self.apply_floating_dock_hotkey() };
        self.dock_settings_layout_commit_pending |= layout_changed;
        if layout_changed {
            self.update_layout_work_area(false);
            self.layout_items();
            self.invalidate_drag_static_scene();
            if !self.hwnd.0.is_null() {
                for rect in previous_dock_rects {
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            Some(&rect),
                            true,
                        );
                    }
                }
                self.invalidate_dock_rects(true);
            }
        }
    }

    fn on_settings_dock_changed(&mut self) {
        let previous = self.dock_settings.clone();
        unsafe { self.load_dock_settings_and_apply(false) };
        if self.dock_settings_layout_commit_pending
            || self.dock_settings.position != previous.position
            || self.dock_settings.edge_attached != previous.edge_attached
            || self.dock_settings.floating_shortcut_mode != previous.floating_shortcut_mode
            || self.dock_settings.monitor_scope != previous.monitor_scope
            || self.dock_settings.show_windows_button != previous.show_windows_button
            || self.dock_settings.show_frequent_items != previous.show_frequent_items
            || self.dock_settings.frequent_item_count != previous.frequent_item_count
            || (self.dock_settings.thickness_scale - previous.thickness_scale).abs() > 0.0001
            || self.dock_settings.system_taskbar_auto_hide != previous.system_taskbar_auto_hide
            || self.dock_settings.system_taskbar_alignment != previous.system_taskbar_alignment
        {
            self.update_layout_work_area(false);
            self.layout_items();
            self.save_layout_slots();
            self.invalidate_drag_static_scene();
        }
        self.dock_settings_layout_commit_pending = false;
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `DesktopApp::ApplyLanguageChange`.
    fn apply_language_change(&mut self) {
        self.load_category_settings_and_apply();
        if let Some(window) = self.settings_window.as_mut() {
            window.apply_language_change();
        }
        if window_valid(self.quick_navigation_hwnd) {
            let title = l10n::tr_w("app.interact.quick_nav_title");
            unsafe {
                let _ = SetWindowTextW(self.quick_navigation_hwnd, windows::core::PCWSTR(title.as_ptr()));
            }
        }
        if window_valid(self.quick_navigation_search_edit) {
            let hint = l10n::tr_w("app.nav.search_hint");
            unsafe {
                let _ = SendMessageW(
                    self.quick_navigation_search_edit,
                    EM_SETCUEBANNER,
                    Some(WPARAM(1)),
                    Some(LPARAM(hint.as_ptr() as isize)),
                );
            }
        }

        // Reload every Lua runtime so localized manifests and the
        // `onLanguageChanged` callback observe the new language (legacy
        // `ReloadWidget` + `NotifyLanguageChanged`).
        let lua_widgets: Vec<(String, String)> = self
            .widgets
            .iter()
            .filter(|widget| {
                widget.widget_type == DesktopWidgetType::LuaScript
                    && !widget.package_id.is_empty()
            })
            .map(|widget| (widget.id.clone(), widget.package_id.clone()))
            .collect();
        for (widget_id, package_id) in lua_widgets {
            let Some(engine) = self.widget_engine.as_mut() else {
                break;
            };
            if !engine.reload_widget(&widget_id) {
                engine.ensure_widget_loaded(&widget_id, &package_id);
            }
            engine.notify_language_changed(&widget_id);
            let name = engine.runtime_name(&widget_id);
            if !name.is_empty() {
                if let Some(widget) = self
                    .widgets
                    .iter_mut()
                    .find(|widget| widget.id == widget_id)
                {
                    widget.script_title = name;
                }
            }
        }

        let mut title_changed = false;
        for widget in &mut self.widgets {
            let default_title = match widget.widget_type {
                DesktopWidgetType::Collection => l10n::tr("widget.collection"),
                DesktopWidgetType::CollectionGroup => l10n::tr("widget.collection_group"),
                DesktopWidgetType::FileGroup => l10n::tr("widget.file_group"),
                DesktopWidgetType::FileCategories => l10n::tr("widget.desktop_files"),
                DesktopWidgetType::Guide => l10n::tr("app.guide.title"),
                DesktopWidgetType::LuaScript => {
                    if !widget.script_title.is_empty() {
                        widget.script_title.clone()
                    } else {
                        String::new()
                    }
                }
                _ => String::new(),
            };
            if widget.custom_title.is_empty()
                && !default_title.is_empty()
                && (widget.widget_type != DesktopWidgetType::LuaScript
                    || widget.script_title.is_empty())
                && widget.title != default_title
            {
                widget.title = default_title;
                title_changed = true;
            }
        }
        if title_changed {
            self.save_layout_slots();
        }
        if self.quick_navigation_open {
            self.invalidate_quick_navigation_window(false);
        }
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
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

fn window_valid(window: HWND) -> bool {
    !window.0.is_null() && unsafe { IsWindow(Some(window)).as_bool() }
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
            if self.lua_widget_panel_request.widget_id == widget.id
                && self.lua_widget_panel_animation.is_interactive()
            {
                let panel = self.get_lua_widget_panel_rect();
                if !crate::utils::is_rect_empty_rect(&panel)
                    && point_inside_rect(&panel, point)
                {
                    return true;
                }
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
