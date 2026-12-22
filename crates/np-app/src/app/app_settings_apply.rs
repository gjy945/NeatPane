//! Port of the legacy `src/app/app_settings_apply.cpp`.
//!
//! Loads global/dock/category settings and applies the software desktop
//! visibility.

use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, SetTimer, ShowWindow, SW_HIDE, SW_SHOW, SW_SHOWNA,
};

use crate::app::desktop_app::DesktopApp;
use crate::category_settings::{
    get_category_settings_path, load_category_settings, CategorySettings,
};
use crate::dock_settings::{
    get_dock_settings_path, load_dock_settings, normalize_dock_settings, DockSettings,
    SystemTaskbarThemeMode,
};
use crate::general_settings::{get_general_settings_path, load_general_settings, GeneralSettings};
use crate::l10n;
use crate::personalization::{
    get_personalization_path, load_personalization, PersonalizationSettings, WidgetStyle,
};
use crate::settings_window::{SettingsWindow, WidgetStyleTarget};
use crate::types::DesktopWidgetType;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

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

    /// Opens the settings window on the appearance page scoped to one widget.
    pub(crate) fn show_widget_style_settings(&mut self, widget_id: &str) {
        if let Some(window) = self.settings_window.as_mut() {
            self.show_settings_pending = false;
            window.show_widget_style(widget_id);
        } else {
            self.show_settings_pending = true;
        }
    }

    /// Legacy `SettingsWindow::ShowDockSettings`: open and scroll to Dock section.
    pub(crate) fn show_dock_detailed_settings(&mut self) {
        if let Some(window) = self.settings_window.as_mut() {
            self.show_settings_pending = false;
            window.show_dock_settings();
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
        window.set_layout_restore_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).on_layout_restore();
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
        window.set_general_settings_changed_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                let app = &mut *app_ptr;
                app.load_general_settings_and_apply();
            }
        }));
        window.set_topbar_settings_changed_callback(Box::new(move || unsafe {
            if !app_ptr.is_null() {
                (*app_ptr).island_reload_settings();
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
                (*app_ptr).invalidate_resolved_personalization_cache();
                (*app_ptr).refresh_system_taskbar_appearance(false, false);
            }
        }));
        window.set_personalization_preview_changed_callback(Box::new(move |settings| unsafe {
            if !app_ptr.is_null() {
                let app = &mut *app_ptr;
                let previous = app.get_resolved_personalization();
                let icon_titles_changed = previous.show_icon_titles != settings.show_icon_titles;
                let compact_gap_changed =
                    (previous.compact_row_gap - settings.compact_row_gap).abs() > 1.0e-6;
                *app.resolved_personalization_cache.borrow_mut() = Some(settings.clone());
                app.widget_personalization_cache.borrow_mut().clear();
                if icon_titles_changed || (compact_gap_changed && !settings.show_icon_titles) {
                    app.relayout_items_for_icon_titles();
                }
                app.on_settings_invalidate();
            }
        }));
        let style_targets_app = app_ptr;
        window.set_widget_style_targets_provider(Box::new(move || {
            if style_targets_app.is_null() {
                return Vec::new();
            }
            // SAFETY: the settings window and the desktop app live on the same
            // UI thread; the desktop app outlives the settings window.
            let app = unsafe { &*style_targets_app };
            app.widget_style_targets()
        }));
        let style_edit_app = app_ptr;
        window.set_widget_style_edit_callback(Box::new(move |widget_id, style| {
            if style_edit_app.is_null() {
                return;
            }
            // SAFETY: same-thread callback into the desktop app.
            let app = unsafe { &mut *style_edit_app };
            app.apply_widget_style(widget_id, style);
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
            if crate::wallpaper::wallpaper_rotator::WallpaperRotator::load_settings(&mut rotation)
                && rotation.enabled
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

    fn relayout_items_for_icon_titles(&mut self) {
        self.layout_items();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    fn on_settings_invalidate(&mut self) {
        if self.dock_settings.system_taskbar_follow_personalization
            || self.dock_settings.system_taskbar_visible_window.theme_mode
                == SystemTaskbarThemeMode::FollowGlobal
            || self
                .dock_settings
                .system_taskbar_maximized_window
                .theme_mode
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

    /// Rebuilds the cached slots of every widget instance (used after a
    /// per-widget style edit that changes item-grid metrics).
    pub(crate) fn invalidate_all_widget_instances_slots(&mut self) {
        for instance in &mut self.widget_instances {
            match &mut **instance {
                crate::widgets::widget_base::WidgetInstance::FileGroup(group) => {
                    group.invalidate_hosted_view();
                }
                crate::widgets::widget_base::WidgetInstance::CollectionGroup(group) => {
                    group.scrolling.container.invalidate_slots();
                }
                crate::widgets::widget_base::WidgetInstance::Collection(collection) => {
                    collection.scrolling.container.invalidate_slots();
                }
                crate::widgets::widget_base::WidgetInstance::FileCategories(categories) => {
                    categories.scrolling.container.invalidate_slots();
                }
                crate::widgets::widget_base::WidgetInstance::FolderMapping(mapping) => {
                    mapping.scrolling.container.invalidate_slots();
                }
                crate::widgets::widget_base::WidgetInstance::Guide(guide) => {
                    guide.container.invalidate_slots();
                }
                crate::widgets::widget_base::WidgetInstance::LuaScript(_) => {}
            }
        }
    }

    fn on_settings_dock_enabled_changed(&mut self, enabled: bool) {
        if self.general_settings.dock_enabled == enabled {
            return;
        }
        self.general_settings.dock_enabled = enabled;
        unsafe { self.apply_floating_dock_summon() };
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
            let dock = unsafe { &**container } as *const dyn crate::core::container::Container
                as *const crate::core::dock::DockContainer;
            // SAFETY: `dock` points at the same live container.
            let dock = unsafe { &*dock };
            previous_dock_rects.push(dock.get_interactive_bounds());
        }

        let layout_changed = normalized.position != self.dock_settings.position
            || normalized.edge_attached != self.dock_settings.edge_attached
            || normalized.monitor_scope != self.dock_settings.monitor_scope
            || normalized.show_windows_button != self.dock_settings.show_windows_button
            || normalized.show_frequent_items != self.dock_settings.show_frequent_items
            || normalized.frequent_item_count != self.dock_settings.frequent_item_count
            || (normalized.thickness_scale - self.dock_settings.thickness_scale).abs() > 0.0001;

        self.dock_settings = normalized;
        unsafe { self.apply_floating_dock_summon() };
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
        // Reload every Lua runtime so localized manifests and the
        // `onLanguageChanged` callback observe the new language (legacy
        // `ReloadWidget` + `NotifyLanguageChanged`).
        let lua_widgets: Vec<(String, String)> = self
            .widgets
            .iter()
            .filter(|widget| {
                widget.widget_type == DesktopWidgetType::LuaScript && !widget.package_id.is_empty()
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
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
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
        unsafe {
            self.set_software_desktop_enabled(self.general_settings.software_desktop_enabled, false)
        };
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
        unsafe { self.apply_floating_dock_summon() };
        crate::app::app_taskbar_integration::SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.refresh_system_taskbar_appearance(true, false);
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn on_layout_restore(&mut self) {
        // The restored backup has just been copied over the on-disk layout
        // and storage files. Reload them from disk so the runtime model and
        // widgets actually reflect the restored snapshot.
        self.end_drag_session();
        self.mouse_down = false;
        self.mouse_down_hit = None;
        self.clear_selection();
        self.reload_items_with_layout(true);
    }

    /// Whether a widget kind supports a per-widget style override.
    pub(crate) fn widget_supports_style(widget_type: DesktopWidgetType) -> bool {
        matches!(
            widget_type,
            DesktopWidgetType::Collection
                | DesktopWidgetType::FileGroup
                | DesktopWidgetType::FileCategories
                | DesktopWidgetType::FolderMapping
                | DesktopWidgetType::CollectionGroup
        )
    }

    /// Localized widget kind name used by the per-widget style scope UI.
    #[must_use]
    pub(crate) fn widget_kind_display_name(widget_type: DesktopWidgetType) -> String {
        match widget_type {
            DesktopWidgetType::Collection => l10n::tr("widget.collection"),
            DesktopWidgetType::CollectionGroup => l10n::tr("widget.collection_group"),
            DesktopWidgetType::FileGroup => l10n::tr("widget.file_group"),
            DesktopWidgetType::FileCategories => l10n::tr("widget.desktop_files"),
            DesktopWidgetType::FolderMapping => l10n::tr("widget.folder_mapping"),
            DesktopWidgetType::LuaScript => l10n::tr("widget.lua_script"),
            DesktopWidgetType::Guide | DesktopWidgetType::Count => String::new(),
        }
    }

    /// Display name of one widget for the style scope dropdown.
    #[must_use]
    pub(crate) fn widget_style_display_name(&self, index: usize) -> String {
        let Some(widget) = self.widgets.get(index) else {
            return String::new();
        };
        let title = if !widget.custom_title.is_empty() {
            widget.custom_title.as_str()
        } else {
            widget.title.as_str()
        };
        if title.is_empty() {
            return Self::widget_kind_display_name(widget.widget_type);
        }
        let kind = Self::widget_kind_display_name(widget.widget_type);
        format!("{kind} · {title}")
    }

    /// Styleable widgets exposed to the settings window per-widget scope.
    #[must_use]
    pub(crate) fn widget_style_targets(&self) -> Vec<WidgetStyleTarget> {
        let global = self.global_resolved_personalization();
        let mut targets = Vec::new();
        for (index, widget) in self.widgets.iter().enumerate() {
            if !Self::widget_supports_style(widget.widget_type) {
                continue;
            }
            let mut resolved = global.clone();
            widget.style.apply_to(&mut resolved);
            targets.push(WidgetStyleTarget {
                id: widget.id.clone(),
                name: self.widget_style_display_name(index),
                kind: Self::widget_kind_display_name(widget.widget_type),
                style: widget.style.clone(),
                resolved,
            });
        }
        targets
    }

    /// Applies a per-widget style edited in the settings window and persists it.
    pub(crate) fn apply_widget_style(&mut self, widget_id: &str, style: &WidgetStyle) {
        let Some(index) = self
            .widgets
            .iter()
            .position(|widget| widget.id == widget_id)
        else {
            return;
        };
        if self.widgets[index].style == *style {
            return;
        }
        self.widgets[index].style = style.clone();
        self.invalidate_resolved_personalization_cache();
        // Widget item grids may switch between named and compact rows (and
        // their 「隐藏名称时的行间距」), so cached slots must be rebuilt.
        self.invalidate_all_widget_instances_slots();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the app-owned overlay window.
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

    /// Clears the cached resolved personalization after a settings save.
    pub(crate) fn invalidate_resolved_personalization_cache(&self) {
        self.resolved_personalization_cache.borrow_mut().take();
        self.widget_personalization_cache.borrow_mut().clear();
    }

    /// Global personalization, ignoring any active per-widget render context.
    fn global_resolved_personalization(&self) -> PersonalizationSettings {
        if let Some(cached) = self.resolved_personalization_cache.borrow().as_ref() {
            return cached.clone();
        }
        let mut personalization = PersonalizationSettings::dark_preset();
        load_personalization(&get_personalization_path(), &mut personalization, None);
        *self.resolved_personalization_cache.borrow_mut() = Some(personalization.clone());
        personalization
    }

    /// Resolved personalization for one widget (global merged with its style).
    #[must_use]
    pub(crate) fn get_widget_personalization(&self, widget_id: &str) -> PersonalizationSettings {
        if let Some(cached) = self
            .widget_personalization_cache
            .borrow()
            .get(widget_id)
            .cloned()
        {
            return cached;
        }
        let mut settings = self.global_resolved_personalization();
        if let Some(widget) = self.widgets.iter().find(|widget| widget.id == widget_id) {
            if Self::widget_supports_style(widget.widget_type) {
                widget.style.apply_to(&mut settings);
            }
        }
        self.widget_personalization_cache
            .borrow_mut()
            .insert(widget_id.to_owned(), settings.clone());
        settings
    }

    /// Legacy `GetResolvedPersonalization`.
    ///
    /// While a widget is being painted this returns that widget's resolved
    /// appearance so its panel, icons and labels all follow its own style.
    #[must_use]
    pub(crate) fn get_resolved_personalization(&self) -> PersonalizationSettings {
        if let Some(widget_id) = self.active_style_widget.borrow().clone() {
            return self.get_widget_personalization(&widget_id);
        }
        self.global_resolved_personalization()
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
        self.custom_desktop_visible = enabled;
        self.general_settings.software_desktop_enabled = enabled;
        if persist {
            crate::general_settings::save_general_settings(
                &get_general_settings_path(),
                &self.general_settings,
            );
        }

        if self.hwnd.0.is_null() || !unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            return;
        }

        if !enabled {
            if was_enabled {
                self.save_layout_slots();
                self.hide_drag_hint_window();
            }
            self.desktop_backdrop_compositor
                .borrow_mut()
                .set_visible(false);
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
        self.desktop_backdrop_compositor
            .borrow_mut()
            .set_visible(true);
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
    }
}

fn point_inside_rect(
    rect: &windows::Win32::Foundation::RECT,
    point: windows::Win32::Foundation::POINT,
) -> bool {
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
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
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
        if self.dock_container_ptrs.iter().any(|&dock| {
            std::ptr::addr_eq(dock, container)
                && (self.dock_settings.keep_when_desktop_hidden
                    || (self.floating_dock_visible
                        && !self.floating_dock_container.is_null()
                        && std::ptr::addr_eq(
                            dock as *const () as *const core::ffi::c_void,
                            self.floating_dock_container as *const core::ffi::c_void,
                        )))
        }) {
            return true;
        }
        if self.is_dock_folder_popup_container(container) {
            return self.dock_settings.keep_when_desktop_hidden;
        }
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
            return self.get_open_popup_widget().is_some();
        }
        if self.get_open_popup_widget().is_none() {
            return false;
        }
        if self.is_dock_folder_popup_open() || self.popup_anchored_to_dock {
            return self.dock_settings.keep_when_desktop_hidden || self.floating_dock_visible;
        }
        self.popup_widget_index < self.widgets.len()
            && self.widgets[self.popup_widget_index].keep_when_desktop_hidden
    }

    /// Legacy `IsPointOnRetainedElement`.
    #[must_use]
    pub(crate) fn is_point_on_retained_element(
        &self,
        point: windows::Win32::Foundation::POINT,
    ) -> bool {
        if self.is_open_popup_retained() && self.is_point_inside_open_popup(point) {
            return true;
        }
        if let Some(dock) = self.get_dock_container_at_point(point) {
            if !dock.is_null()
                && (self.dock_settings.keep_when_desktop_hidden
                    || (self.floating_dock_visible
                        && !self.floating_dock_container.is_null()
                        && std::ptr::addr_eq(
                            dock as *const crate::core::dock::DockContainer
                                as *const core::ffi::c_void,
                            self.floating_dock_container as *const core::ffi::c_void,
                        )))
            {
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
                if !crate::utils::is_rect_empty_rect(&panel) && point_inside_rect(&panel, point) {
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
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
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
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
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
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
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
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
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
