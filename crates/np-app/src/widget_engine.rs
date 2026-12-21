//! Port of the legacy `src/widget_engine.h/.cpp`.
//!
//! This file hosts the package-management entry points and the engine that
//! owns the per-widget Lua runtimes. The Lua host API and D2D replay live in
//! [`runtime`], including the host service tables, timers, panels, inline
//! editing and the `imgui.*` editor replay.

mod runtime;
mod shell_icon_loader;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use windows::core::BOOL;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_HIT_TEST_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};

use crate::widget_package::{
    InstalledPackage, LegacyMigrationResult, LegacyPackage, ManifestSetting, ManifestSettingPreset,
    PackageManifest, PackagePaths, PackageSourceRef, WidgetPackageManager,
};
use crate::widgets::lua_script::{LuaCustomColors, LuaScrollControl, LuaWidgetEngine};

use runtime::{EngineShared, FocusedHostInput, HostControlKind, TextShared, WidgetRuntime};

pub(crate) use runtime::{
    DesktopHost, LuaEditorControl, LuaEditorControlKind, LuaEditorInteraction,
    LuaEditorInteractionKind,
};

/// Runtime metadata consumed by the settings widget editor.
#[derive(Clone, Debug, Default)]
pub struct WidgetEditorDefinition {
    pub package_id: String,
    pub name: String,
    pub custom_style: bool,
    pub follow_personalization_default: bool,
    pub settings: Vec<ManifestSetting>,
    pub presets: Vec<ManifestSettingPreset>,
}

/// Runtime widget instance.
pub struct LuaWidget {
    pub widget_id: String,
    pub package_id: String,
    pub(crate) runtime: Option<Box<WidgetRuntime>>,
}

/// Legacy `LuaWidgetMenuItem`: one script-provided context-menu row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LuaWidgetMenuItem {
    pub id: i32,
    pub label: String,
    pub icon: String,
    pub icon_font: String,
    pub enabled: bool,
    pub separator: bool,
}

impl Default for LuaWidgetMenuItem {
    fn default() -> Self {
        Self {
            id: 0,
            label: String::new(),
            icon: String::new(),
            icon_font: "fa".to_owned(),
            enabled: true,
            separator: false,
        }
    }
}

pub use runtime::WidgetLogEntry;

/// Legacy `WidgetErrorEntry`: one stored widget error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WidgetErrorEntry {
    pub key: String,
    pub message: String,
}

/// Legacy `WidgetDiagnosticEntry`: full diagnostic snapshot of one widget.
#[derive(Clone, Debug, Default)]
pub struct WidgetDiagnosticEntry {
    pub widget_id: String,
    pub name: String,
    pub script_path: String,
    pub package_id: String,
    pub package_version: String,
    pub valid: bool,
    pub has_manifest: bool,
    pub permissions: Vec<String>,
    pub last_error: String,
    pub logs: Vec<WidgetLogEntry>,
    pub memory_bytes: usize,
    pub memory_limit: usize,
    pub last_callback_ms: f64,
    pub execution_quota_exceeded: bool,
    pub memory_quota_exceeded: bool,
    pub circuit_open: bool,
}

/// Legacy `LuaDesktopItemInfo`: one desktop entry handed to Lua scripts.
#[derive(Clone, Debug, Default)]
pub struct LuaDesktopItemInfo {
    pub id: String,
    pub title: String,
    pub path: String,
    pub source: String,
    pub r#type: String,
    pub selected: bool,
}

/// Legacy `LuaWidgetTheme`: widget styling reported by the Lua runtime.
#[derive(Clone, Debug)]
pub struct LuaWidgetTheme {
    pub bg: i32,
    pub border: i32,
    pub alpha: f32,
    pub border_alpha: f32,
    pub gradient_end_a: f32,
    pub corner_radius: f32,
    pub content_theme: i32,
}

impl Default for LuaWidgetTheme {
    fn default() -> Self {
        Self {
            bg: 0x151A21,
            border: 0xFFFFFF,
            alpha: 0.36,
            border_alpha: 0.40,
            gradient_end_a: 0.65,
            corner_radius: 12.0,
            content_theme: 0,
        }
    }
}

/// Legacy `LuaWidgetPanelRequest`: panel opened by a Lua widget.
#[derive(Clone, Debug)]
pub struct LuaWidgetPanelRequest {
    pub widget_id: String,
    pub title: String,
    pub width: i32,
    pub height: i32,
}

impl Default for LuaWidgetPanelRequest {
    fn default() -> Self {
        Self {
            widget_id: String::new(),
            title: String::new(),
            width: 520,
            height: 620,
        }
    }
}

/// Legacy `LuaInlineTextEditRequest`: inline editor requested by a script.
#[derive(Clone, Debug)]
pub struct LuaInlineTextEditRequest {
    pub widget_id: String,
    pub storage_key: String,
    pub text: String,
    pub local_rect: RECT,
    pub multiline: bool,
    pub select_all: bool,
    pub live_update: bool,
    pub text_color: i32,
    pub background_color: i32,
    pub font_size: f32,
}

impl Default for LuaInlineTextEditRequest {
    fn default() -> Self {
        Self {
            widget_id: String::new(),
            storage_key: String::new(),
            text: String::new(),
            local_rect: RECT::default(),
            multiline: false,
            select_all: true,
            live_update: false,
            text_color: 0x000000,
            background_color: 0xFFFFFF,
            font_size: 15.0,
        }
    }
}

/// The widget engine.
pub struct WidgetEngine {
    widgets: Vec<LuaWidget>,
    shared: Rc<RefCell<EngineShared>>,
    text: Rc<RefCell<TextShared>>,
    system_snapshot_service: Rc<RefCell<crate::system_snapshot::SystemSnapshotService>>,
    /// Worker-thread change notifications for the snapshot service.
    system_snapshot_changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    media_snapshot_changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    http_service: Rc<crate::http_runtime::AsyncHttpService>,
    calendar_service: Rc<RefCell<crate::calendar_service::CalendarService>>,
    calendar_events_changed: Rc<std::cell::Cell<bool>>,
    calendar_selection_changed: Rc<std::cell::Cell<bool>>,
}

impl Default for WidgetEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl WidgetEngine {
    #[must_use]
    pub fn new() -> Self {
        let shared = Rc::new(RefCell::new(EngineShared {
            storage: runtime::load_storage(),
            ..Default::default()
        }));
        let service = Rc::new(RefCell::new(
            crate::system_snapshot::SystemSnapshotService::new(),
        ));
        let system_changed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let media_changed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let host = runtime::system_snapshot_host(
            shared.clone(),
            service.clone(),
            system_changed.clone(),
            media_changed.clone(),
        );
        shared.borrow_mut().system_host = Some(host);
        let http_service = Rc::new(crate::http_runtime::AsyncHttpService::new());
        let http_host = {
            let submit_service = http_service.clone();
            let cancel_service = http_service.clone();
            runtime::HttpHost {
                request: Some(Rc::new(move |widget_id, mut options| {
                    options.widget_id = widget_id.to_owned();
                    options.allow_any_http_or_https_url = true;
                    options.timeout_ms = options.timeout_ms.clamp(1000, 30000);
                    options.cache_seconds = options.cache_seconds.clamp(0, 86400);
                    if options.body.len() > 64 * 1024 {
                        return 0;
                    }
                    submit_service.submit(options)
                })),
                cancel: Some(Rc::new(move |widget_id, id| {
                    cancel_service.cancel(widget_id, id)
                })),
            }
        };
        shared.borrow_mut().http_host = http_host;
        let calendar_service =
            Rc::new(RefCell::new(crate::calendar_service::CalendarService::new(
                crate::data_paths::get_data_file_path("NeatPane.calendar.json"),
                None,
            )));
        let calendar_events_changed = Rc::new(std::cell::Cell::new(false));
        let calendar_selection_changed = Rc::new(std::cell::Cell::new(false));
        {
            let events_flag = calendar_events_changed.clone();
            let selection_flag = calendar_selection_changed.clone();
            let notify_shared = shared.clone();
            let mut service = calendar_service.borrow_mut();
            service.set_changed_callback(Some(Box::new(move |reason| {
                if reason == "selection" {
                    selection_flag.set(true);
                } else if reason == "events" {
                    events_flag.set(true);
                }
            })));
            service.set_notification_callback(Some(Box::new(move |event| {
                let callback = notify_shared.borrow().desktop_host.notify.clone();
                if let Some(callback) = callback {
                    callback(
                        &crate::l10n::tr("calendar.notification_title"),
                        &event.title,
                    );
                }
            })));
            let _ = service.load();
        }
        let calendar_host = {
            let selected_service = calendar_service.clone();
            let set_selected_service = calendar_service.clone();
            let events_service = calendar_service.clone();
            let create_service = calendar_service.clone();
            let update_service = calendar_service.clone();
            let remove_service = calendar_service.clone();
            runtime::CalendarHost {
                selected_date: Rc::new(move || {
                    selected_service.borrow().selected_date().to_owned()
                }),
                set_selected_date: Rc::new(move |date| {
                    set_selected_service.borrow_mut().set_selected_date(date)
                }),
                events: Rc::new(move |from, to| events_service.borrow().events(from, to)),
                create: Rc::new(move |event| create_service.borrow_mut().create(event)),
                update: Rc::new(move |id, revision, event| {
                    update_service.borrow_mut().update(id, revision, event)
                }),
                remove: Rc::new(move |id| remove_service.borrow_mut().remove(id)),
            }
        };
        shared.borrow_mut().calendar_host = Some(calendar_host);
        Self {
            widgets: Vec::new(),
            shared,
            text: Rc::new(RefCell::new(TextShared::new())),
            system_snapshot_service: service,
            system_snapshot_changed: system_changed,
            media_snapshot_changed: media_changed,
            http_service,
            calendar_service,
            calendar_events_changed,
            calendar_selection_changed,
        }
    }

    /// Installs the host scheduler bridge (legacy
    /// `SetWidgetTimerRequestCallback` / `SetWidgetTimerKillCallback`).
    pub fn set_timer_host_callbacks(
        &mut self,
        request: runtime::TimerRequestCallback,
        kill: runtime::TimerKillCallback,
    ) {
        let host = self.shared.borrow().timer_host.clone();
        let mut host = host.borrow_mut();
        host.request = Some(request);
        host.kill = Some(kill);
    }

    /// Installs the desktop-facing host bridges (legacy `SetInvalidateCallback`,
    /// `SetDesktopSnapshotProvider`, `SetDesktopOpenCallback`, ...).
    pub(crate) fn set_desktop_host(&mut self, host: runtime::DesktopHost) {
        self.shared.borrow_mut().desktop_host = host;
    }

    fn invalidate_widget_host(&mut self, widget_id: &str) {
        let callback = self.shared.borrow().desktop_host.invalidate.clone();
        if let Some(callback) = callback {
            callback(widget_id);
        }
    }

    /// Requests the manifest refresh timer for one freshly loaded widget.
    fn schedule_refresh_timer(&mut self, widget_id: &str, refresh_interval_ms: i32) {
        if refresh_interval_ms <= 0 {
            return;
        }
        let host = self.shared.borrow().timer_host.clone();
        let mut host = host.borrow_mut();
        let Some(request) = host.request.as_mut() else {
            return;
        };
        let token = request(widget_id, refresh_interval_ms as u32);
        if token != 0 {
            self.shared
                .borrow_mut()
                .refresh_timer_ids
                .insert(widget_id.to_owned(), token);
        }
    }

    /// Legacy `OnWidgetTimer`: refresh callbacks and named script timers.
    pub fn on_widget_timer(&mut self, widget_id: &str, timer_id: u64) {
        let Some(index) = self.find_widget_index(widget_id) else {
            return;
        };
        let is_refresh = self
            .shared
            .borrow()
            .refresh_timer_ids
            .get(widget_id)
            .copied()
            == Some(timer_id);
        if is_refresh {
            let outcome = self.widgets[index]
                .runtime
                .as_mut()
                .map(|runtime| runtime.invoke_timer("refresh"));
            match outcome {
                Some(Ok(_)) | None => {}
                Some(Err(error)) => self.record_widget_error(widget_id, &error),
            }
            self.invalidate_widget_host(widget_id);
            return;
        }
        {
            let mut state = self.shared.borrow_mut();
            if state.named_timer_ids.get(widget_id).copied() != Some(timer_id) {
                return;
            }
            state.named_timer_ids.remove(widget_id);
        }
        {
            let host = self.shared.borrow().timer_host.clone();
            let mut host = host.borrow_mut();
            if let Some(kill) = host.kill.as_mut() {
                kill(timer_id);
            }
        }
        let due_names = runtime::due_timer_names(&self.shared.borrow(), widget_id);
        let mut invoked = false;
        for name in due_names {
            if !runtime::take_due_timer(&mut self.shared.borrow_mut(), widget_id, &name) {
                continue;
            }
            let outcome = self.widgets[index]
                .runtime
                .as_mut()
                .map(|runtime| runtime.invoke_timer(&name));
            match outcome {
                Some(Ok(exists)) => invoked |= exists,
                Some(Err(error)) => {
                    invoked = true;
                    self.record_widget_error(widget_id, &error);
                }
                None => {}
            }
        }
        runtime::reschedule_named_timer(&mut self.shared.borrow_mut(), widget_id);
        if invoked {
            self.invalidate_widget_host(widget_id);
        }
    }

    #[must_use]
    pub fn get_widgets(&self) -> &[LuaWidget] {
        &self.widgets
    }

    fn find_widget_index(&self, widget_id: &str) -> Option<usize> {
        self.widgets
            .iter()
            .position(|widget| widget.widget_id == widget_id)
    }

    fn runtime(&self, widget_id: &str) -> Option<&WidgetRuntime> {
        self.widgets
            .iter()
            .find(|widget| widget.widget_id == widget_id)
            .and_then(|widget| widget.runtime.as_deref())
    }

    fn runtime_mut(&mut self, widget_id: &str) -> Option<&mut WidgetRuntime> {
        self.widgets
            .iter_mut()
            .find(|widget| widget.widget_id == widget_id)
            .and_then(|widget| widget.runtime.as_deref_mut())
    }

    fn is_preview(&self, widget_id: &str) -> bool {
        self.runtime(widget_id)
            .is_some_and(|runtime| runtime.preview)
    }

    /// Legacy `LoadWidget`; returns whether the instance is now loaded.
    fn load_widget(&mut self, widget_id: &str, package_id: &str, preview: bool) -> bool {
        if self.find_widget_index(widget_id).is_some() {
            return true;
        }
        match WidgetRuntime::load(
            widget_id,
            package_id,
            preview,
            self.shared.clone(),
            self.text.clone(),
        ) {
            Ok(loaded) => {
                let package_id = loaded.package_id.clone();
                let refresh_interval_ms = loaded.manifest.refresh_interval_ms;
                self.widgets.push(LuaWidget {
                    widget_id: widget_id.to_owned(),
                    package_id,
                    runtime: Some(Box::new(loaded)),
                });
                if !preview {
                    self.schedule_refresh_timer(widget_id, refresh_interval_ms);
                } else {
                    self.shared
                        .borrow_mut()
                        .preview_widgets
                        .insert(widget_id.to_owned());
                }
                true
            }
            Err(error) => {
                self.record_load_error(widget_id, &error);
                false
            }
        }
    }

    /// Legacy `EnsureWidgetLoaded`.
    pub fn ensure_widget_loaded(&mut self, widget_id: &str, package_id: &str) -> bool {
        self.load_widget(widget_id, package_id, false)
    }

    /// Manifest + script metadata for the settings widget editor.
    #[must_use]
    pub fn editor_definition(&self, widget_id: &str) -> Option<WidgetEditorDefinition> {
        let runtime = self.runtime(widget_id)?;
        let mut settings = runtime.manifest.settings.clone();
        settings.extend(runtime.script_settings.iter().cloned());
        let mut presets = runtime.manifest.presets.clone();
        presets.extend(runtime.script_presets.iter().cloned());
        Some(WidgetEditorDefinition {
            package_id: runtime.package_id.clone(),
            name: runtime.name.clone(),
            custom_style: runtime.custom_style,
            follow_personalization_default: runtime.follow_personalization_default,
            settings,
            presets,
        })
    }

    /// Reads an instance storage value including declared defaults.
    #[must_use]
    pub fn editor_storage_value(&self, widget_id: &str, key: &str) -> String {
        self.runtime(widget_id)
            .map(|runtime| runtime.storage_value(&self.shared, key))
            .unwrap_or_default()
    }

    /// Writes one editor storage value using legacy `RenderWidgetEditor`'s
    /// host-key guards, then invalidates the widget host.
    pub fn editor_set_storage_value(&mut self, widget_id: &str, key: &str, value: &str) -> bool {
        if key.is_empty()
            || self.runtime(widget_id).is_none()
            || crate::widget_package::is_host_structure_setting_key(key)
            || key == "glassBlurRadius"
            || runtime::is_removed_panel_effect_setting_key(key)
        {
            return false;
        }
        let preview = self.is_preview(widget_id);
        let written = {
            let mut shared = self.shared.borrow_mut();
            let written = shared.write_storage(widget_id, preview, key, value);
            if written && !preview {
                shared.save();
            }
            written
        };
        if !written {
            self.record_load_error(widget_id, "Widget storage quota exceeded");
            return false;
        }
        self.invalidate_widget_host(widget_id);
        true
    }

    /// Replays `imguiRender` for the widget editor, optionally applying one
    /// control interaction first.
    pub fn render_widget_editor(
        &mut self,
        widget_id: &str,
        interaction: Option<LuaEditorInteraction>,
    ) -> Result<Option<Vec<LuaEditorControl>>, String> {
        let shared = self.shared.clone();
        let result = match self.runtime_mut(widget_id) {
            Some(runtime) => runtime.render_editor_ui(&shared, interaction),
            None => return Err("Widget is not loaded".to_owned()),
        };
        match &result {
            Ok(_) => self.invalidate_widget_host(widget_id),
            Err(error) => self.record_load_error(widget_id, error),
        }
        result
    }

    /// Legacy `EnsureWidgetPreviewLoaded`: loads a settings-preview instance.
    pub fn ensure_widget_preview_loaded(&mut self, widget_id: &str, package_id: &str) -> bool {
        self.load_widget(widget_id, package_id, true)
    }

    /// Legacy `ReloadStorage`: re-reads the instance storage file.
    pub fn reload_storage(&mut self) {
        self.shared.borrow_mut().storage = runtime::load_storage();
    }

    /// Legacy `RuntimeSetStorageValue` (host-side storage write-back).
    pub fn runtime_set_storage_value(&mut self, widget_id: &str, key: &str, value: &str) {
        if widget_id.is_empty() || key.is_empty() {
            return;
        }
        if runtime::is_removed_panel_effect_setting_key(key) {
            return;
        }
        let preview = self.is_preview(widget_id);
        let written = {
            let mut shared = self.shared.borrow_mut();
            let written = shared.write_storage(widget_id, preview, key, value);
            if written && !preview {
                shared.save();
            }
            written
        };
        if !written {
            self.record_load_error(widget_id, "Widget storage quota exceeded");
        }
    }

    /// Reads an instance storage value.
    #[must_use]
    pub fn runtime_storage_value(&self, widget_id: &str, key: &str) -> Option<String> {
        self.runtime(widget_id)
            .map(|runtime| runtime.storage_value(&self.shared, key))
            .filter(|value| !value.is_empty())
    }

    /// Script-declared widget name (legacy `LuaWidget::name`).
    #[must_use]
    pub fn runtime_name(&self, widget_id: &str) -> String {
        self.runtime(widget_id)
            .map(|runtime| runtime.name.clone())
            .unwrap_or_default()
    }

    /// Legacy `DeleteWidgetInstance`: unloads the runtime and drops every
    /// storage key of the deleted instance.
    pub fn delete_widget_instance(&mut self, widget_id: &str) {
        self.unload_widget(widget_id);
        let prefix = format!("{widget_id}.");
        let mut shared = self.shared.borrow_mut();
        let overlay_active = shared.overlay.is_some();
        if let Some(overlay) = shared.overlay.as_mut() {
            overlay.retain(|key, _| !key.starts_with(&prefix));
        } else {
            shared.storage.retain(|key, _| !key.starts_with(&prefix));
        }
        if !overlay_active {
            shared.save();
        }
    }

    pub fn unload_widget(&mut self, widget_id: &str) {
        let Some(index) = self.find_widget_index(widget_id) else {
            return;
        };
        if let Some(runtime) = self.widgets[index].runtime.as_mut() {
            if runtime.host_visible {
                let _ = runtime.invoke("onHidden");
            }
        }
        self.http_service.cancel_widget(widget_id);
        {
            let mut shared = self.shared.borrow_mut();
            runtime::kill_widget_timers(&mut shared, widget_id);
            shared.preview_widgets.remove(widget_id);
            shared.uses_system_snapshot.remove(widget_id);
            shared.uses_media_snapshot.remove(widget_id);
            shared.package_roots.remove(widget_id);
            shared.declared_defaults.remove(widget_id);
        }
        self.widgets.remove(index);
    }

    pub fn reload_widget(&mut self, widget_id: &str) -> bool {
        let Some(index) = self.find_widget_index(widget_id) else {
            return false;
        };
        let Some(runtime) = self.widgets[index].runtime.as_ref() else {
            return false;
        };
        let package_id = runtime.package_id.clone();
        let preview = runtime.preview;
        let loaded = match WidgetRuntime::load(
            widget_id,
            &package_id,
            preview,
            self.shared.clone(),
            self.text.clone(),
        ) {
            Ok(loaded) => loaded,
            Err(error) => {
                self.record_load_error(widget_id, &error);
                return false;
            }
        };
        if let Some(old) = self.widgets[index].runtime.as_mut() {
            if old.host_visible {
                let _ = old.invoke("onHidden");
            }
        }
        self.http_service.cancel_widget(widget_id);
        let refresh_interval_ms = loaded.manifest.refresh_interval_ms;
        {
            let mut shared = self.shared.borrow_mut();
            runtime::kill_widget_timers(&mut shared, widget_id);
            if preview {
                shared.preview_widgets.insert(widget_id.to_owned());
            } else {
                shared.preview_widgets.remove(widget_id);
            }
        }
        self.widgets[index].runtime = Some(Box::new(loaded));
        if !preview {
            self.schedule_refresh_timer(widget_id, refresh_interval_ms);
        }
        true
    }

    /// Legacy `GetSystemSnapshotError`.
    #[must_use]
    pub fn get_system_snapshot_error(&self) -> String {
        self.system_snapshot_service.borrow().get_last_error()
    }

    /// Legacy `GetWidgetErrors`: every stored `lastError` key, sorted.
    #[must_use]
    pub fn get_widget_errors(&self) -> Vec<WidgetErrorEntry> {
        let state = self.shared.borrow();
        let mut result: Vec<WidgetErrorEntry> = state
            .storage
            .iter()
            .filter(|(key, _)| key.ends_with(".lastError"))
            .map(|(key, message)| WidgetErrorEntry {
                key: key.clone(),
                message: message.clone(),
            })
            .collect();
        result.sort_by(|left, right| left.key.cmp(&right.key));
        result
    }

    /// Legacy `ClearWidgetErrors`.
    pub fn clear_widget_errors(&mut self) {
        let mut state = self.shared.borrow_mut();
        state.storage.retain(|key, _| !key.ends_with(".lastError"));
        state.save();
    }

    /// Legacy `GetWidgetDiagnostics`.
    #[must_use]
    pub fn get_widget_diagnostics(&self) -> Vec<WidgetDiagnosticEntry> {
        let state = self.shared.borrow();
        let mut result = Vec::with_capacity(self.widgets.len());
        for widget in &self.widgets {
            let Some(runtime) = widget.runtime.as_ref() else {
                continue;
            };
            let mut entry = WidgetDiagnosticEntry {
                widget_id: widget.widget_id.clone(),
                name: runtime.name.clone(),
                script_path: runtime.script_path.to_string_lossy().into_owned(),
                package_id: runtime.package_id.clone(),
                package_version: runtime.manifest.version.clone(),
                valid: runtime.valid,
                has_manifest: !runtime.manifest.id.is_empty(),
                permissions: runtime.manifest.permissions.clone(),
                memory_bytes: runtime.lua.used_memory(),
                memory_limit: runtime::MAX_MEMORY_BYTES,
                circuit_open: !runtime.valid,
                ..WidgetDiagnosticEntry::default()
            };
            entry.last_error = state
                .storage
                .get(&format!("{}.lastError", widget.widget_id))
                .cloned()
                .unwrap_or_default();
            entry.logs = state
                .logs
                .iter()
                .filter(|log| log.widget_id == widget.widget_id)
                .cloned()
                .collect();
            result.push(entry);
        }
        result
    }

    /// Legacy `RuntimeGetWidgetTheme`.
    #[must_use]
    pub fn runtime_get_widget_theme(&self, widget_id: &str) -> LuaWidgetTheme {
        self.shared
            .borrow()
            .themes
            .get(widget_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Records a load/render failure (legacy `RuntimeRecordError`).
    fn record_load_error(&mut self, widget_id: &str, message: &str) {
        let preview = self.is_preview(widget_id);
        if !preview {
            let mut shared = self.shared.borrow_mut();
            shared
                .storage
                .insert(format!("{widget_id}.lastError"), message.to_owned());
            shared.save();
            shared.logs.push(runtime::WidgetLogEntry {
                widget_id: widget_id.to_owned(),
                level: "error".to_owned(),
                message: message.to_owned(),
            });
            while shared.logs.len() > 200 {
                shared.logs.remove(0);
            }
        }
        if let Some(runtime) = self.runtime_mut(widget_id) {
            runtime.last_error = message.to_owned();
            runtime.consecutive_errors += 1;
            if runtime.consecutive_errors >= runtime::MAX_CONSECUTIVE_ERRORS {
                runtime.valid = false;
            }
        }
    }

    fn record_widget_error(&mut self, widget_id: &str, message: &str) {
        self.record_load_error(widget_id, message);
    }

    /// Installs the `widget.openPanel` host callback.
    pub fn set_open_widget_panel_callback(&mut self, callback: runtime::OpenPanelCallback) {
        self.shared.borrow_mut().open_panel_callback = Some(callback);
    }

    /// Installs the `widget.closePanel` host callback.
    pub fn set_close_widget_panel_callback(&mut self, callback: runtime::ClosePanelCallback) {
        self.shared.borrow_mut().close_panel_callback = Some(callback);
    }

    /// Legacy `RenderWidgetPanel`.
    pub fn render_widget_panel(
        &mut self,
        widget_id: &str,
        context: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
        content: RECT,
    ) -> bool {
        let Some(index) = self.find_widget_index(widget_id) else {
            return false;
        };
        let mut outcome: Option<String> = None;
        let mut succeeded = false;
        let commands;
        let item_weight;
        {
            let Some(runtime) = self.widgets[index].runtime.as_mut() else {
                return false;
            };
            if !runtime.valid {
                return false;
            }
            runtime.last_bounds = content;
            runtime.last_render_time = Some(Instant::now());
            {
                let mut shared = self.shared.borrow_mut();
                shared.current_widget = widget_id.to_owned();
                shared.widget_rect = content;
                shared.draw.clear();
                shared.clip_depth = 0;
                shared.host_controls.remove(widget_id);
            }
            match runtime.invoke_panel() {
                Ok(exists) => succeeded = exists,
                Err(error) => outcome = Some(error),
            }
            let mut shared = self.shared.borrow_mut();
            commands = std::mem::take(&mut shared.draw);
            item_weight = shared.item_font_weight;
            shared.clip_depth = 0;
            drop(shared);
        }
        if outcome.is_none() {
            runtime::render_commands(context, content, &commands, &self.text, item_weight);
        }
        if let Some(error) = outcome {
            self.record_load_error(widget_id, &error);
            return false;
        }
        succeeded
    }

    /// Legacy `NotifyCalendarChanged`.
    fn notify_calendar_changed(&mut self, reason: &str) {
        for index in 0..self.widgets.len() {
            let Some(runtime) = self.widgets[index].runtime.as_ref() else {
                continue;
            };
            let (valid, preview, has_permission, bounds) = (
                runtime.valid,
                runtime.preview,
                runtime.permissions.contains("calendar.read"),
                runtime.last_bounds,
            );
            if !valid || preview || !has_permission {
                continue;
            }
            let widget_id = self.widgets[index].widget_id.clone();
            {
                let mut shared = self.shared.borrow_mut();
                shared.current_widget = widget_id.clone();
                shared.widget_rect = bounds;
            }
            let outcome = self.widgets[index]
                .runtime
                .as_mut()
                .map(|runtime| runtime.invoke_calendar_changed(reason));
            if let Some(Err(error)) = outcome {
                self.record_load_error(&widget_id, &error);
            }
            self.invalidate_widget_host(&widget_id);
        }
    }

    /// Legacy `TickRuntime`: snapshot-change invalidation and the 2.5s
    /// visibility timeout.
    pub fn tick_runtime(&mut self) {
        use std::sync::atomic::Ordering;
        self.calendar_service.borrow_mut().tick();
        if self.calendar_events_changed.replace(false) {
            self.notify_calendar_changed("events");
        }
        if self.calendar_selection_changed.replace(false) {
            self.notify_calendar_changed("selection");
        }
        let system_changed = self.system_snapshot_changed.swap(false, Ordering::SeqCst);
        let media_changed = self.media_snapshot_changed.swap(false, Ordering::SeqCst);
        if system_changed || media_changed {
            let dirty: Vec<String> = {
                let state = self.shared.borrow();
                let mut dirty = Vec::new();
                if system_changed {
                    dirty.extend(state.uses_system_snapshot.iter().cloned());
                }
                if media_changed {
                    dirty.extend(state.uses_media_snapshot.iter().cloned());
                }
                dirty
            };
            for widget_id in dirty {
                self.invalidate_widget_host(&widget_id);
            }
        }
        let ready_icon_widgets = self.text.borrow().take_ready_shell_icon_widgets();
        for widget_id in ready_icon_widgets {
            self.invalidate_widget_host(&widget_id);
        }
        for response in self.http_service.drain() {
            let Some(index) = self.find_widget_index(&response.widget_id) else {
                continue;
            };
            let Some(bounds) = self.widgets[index]
                .runtime
                .as_ref()
                .map(|runtime| runtime.last_bounds)
            else {
                continue;
            };
            {
                let mut shared = self.shared.borrow_mut();
                shared.current_widget = response.widget_id.clone();
                shared.widget_rect = bounds;
            }
            let outcome = self.widgets[index]
                .runtime
                .as_mut()
                .map(|runtime| runtime.invoke_http_response(&response));
            match outcome {
                Some(Ok(true)) => self.invalidate_widget_host(&response.widget_id),
                Some(Ok(false)) | None => {}
                Some(Err(error)) => {
                    self.record_load_error(&response.widget_id, &error);
                    self.invalidate_widget_host(&response.widget_id);
                }
            }
        }
        let now = Instant::now();
        for widget in &mut self.widgets {
            let Some(runtime) = widget.runtime.as_mut() else {
                continue;
            };
            if !runtime.valid || runtime.preview {
                continue;
            }
            if runtime.host_visible {
                if let Some(last_render_time) = runtime.last_render_time {
                    if now.duration_since(last_render_time) > Duration::from_millis(2500) {
                        runtime.host_visible = false;
                        let _ = runtime.invoke("onHidden");
                    }
                }
            }
        }
    }

    /// Legacy `InvokeMouseEvent`.
    pub fn invoke_mouse_event(
        &mut self,
        widget_id: &str,
        callback_name: &str,
        x: i32,
        y: i32,
        button: i32,
        delta: i32,
    ) {
        if widget_id.is_empty() || callback_name.is_empty() {
            return;
        }
        let Some(bounds) = self.runtime(widget_id).map(|runtime| runtime.last_bounds) else {
            return;
        };
        {
            let mut shared = self.shared.borrow_mut();
            shared.current_widget = widget_id.to_owned();
            shared.widget_rect = bounds;
        }
        let result = self
            .runtime_mut(widget_id)
            .map(|runtime| runtime.invoke_mouse_event(callback_name, x, y, button, delta));
        if let Some(Err(error)) = result {
            self.record_load_error(widget_id, &error);
        }
    }

    /// Legacy `InvokeSimpleCallback`: runs one no-argument widget callback
    /// with the widget frame context installed.
    fn invoke_simple_callback(&mut self, widget_id: &str, callback: &str) {
        let Some(bounds) = self.runtime(widget_id).map(|runtime| runtime.last_bounds) else {
            return;
        };
        {
            let mut shared = self.shared.borrow_mut();
            shared.current_widget = widget_id.to_owned();
            shared.widget_rect = bounds;
        }
        let result = self
            .runtime_mut(widget_id)
            .map(|runtime| runtime.invoke(callback));
        if let Some(Err(error)) = result {
            self.record_load_error(widget_id, &error);
        }
    }

    /// Legacy `InvokeOpen`.
    pub fn invoke_open(&mut self, widget_id: &str) {
        self.invoke_simple_callback(widget_id, "onOpen");
    }

    /// Legacy `InvokeSelected`.
    pub fn invoke_selected(&mut self, widget_id: &str) {
        self.invoke_simple_callback(widget_id, "onSelected");
    }

    /// Legacy `GetContextMenu`: script-provided context-menu rows.
    pub fn get_context_menu(&mut self, widget_id: &str) -> Vec<LuaWidgetMenuItem> {
        let Some(index) = self.find_widget_index(widget_id) else {
            return Vec::new();
        };
        if !self.widgets[index]
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.has_permission("ui.contextMenu"))
        {
            return Vec::new();
        }
        let Some(bounds) = self.widgets[index]
            .runtime
            .as_ref()
            .map(|runtime| runtime.last_bounds)
        else {
            return Vec::new();
        };
        {
            let mut shared = self.shared.borrow_mut();
            shared.current_widget = widget_id.to_owned();
            shared.widget_rect = bounds;
        }
        let result = self.widgets[index]
            .runtime
            .as_mut()
            .map(|runtime| runtime.invoke_context_menu());
        match result {
            Some(Ok(menu)) => menu,
            Some(Err(error)) => {
                self.record_load_error(widget_id, &error);
                Vec::new()
            }
            None => Vec::new(),
        }
    }

    /// Legacy `InvokeMenu`: relays one chosen script menu row.
    pub fn invoke_menu(&mut self, widget_id: &str, menu_id: i32) {
        let Some(index) = self.find_widget_index(widget_id) else {
            return;
        };
        if !self.widgets[index]
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.has_permission("ui.contextMenu"))
        {
            return;
        }
        let Some(bounds) = self.widgets[index]
            .runtime
            .as_ref()
            .map(|runtime| runtime.last_bounds)
        else {
            return;
        };
        {
            let mut shared = self.shared.borrow_mut();
            shared.current_widget = widget_id.to_owned();
            shared.widget_rect = bounds;
        }
        let result = self.widgets[index]
            .runtime
            .as_mut()
            .map(|runtime| runtime.invoke_menu(menu_id));
        if let Some(Err(error)) = result {
            self.record_load_error(widget_id, &error);
        }
    }

    /// Legacy `NotifyDesktopChanged`: clears every cached shell icon and
    /// relays the reason to widgets granted `desktop.read`.
    pub fn notify_desktop_changed(&mut self, reason: &str) {
        {
            let mut text = self.text.borrow_mut();
            text.shell_icons.clear();
            text.shell_icon_failures.clear();
        }
        let widget_ids: Vec<String> = self
            .widgets
            .iter()
            .filter_map(|widget| {
                let runtime = widget.runtime.as_ref()?;
                if !runtime.valid || !runtime.has_permission("desktop.read") {
                    return None;
                }
                Some(widget.widget_id.clone())
            })
            .collect();
        for widget_id in widget_ids {
            let Some(bounds) = self.runtime(&widget_id).map(|runtime| runtime.last_bounds) else {
                continue;
            };
            {
                let mut shared = self.shared.borrow_mut();
                shared.current_widget = widget_id.clone();
                shared.widget_rect = bounds;
            }
            let result = self
                .runtime_mut(&widget_id)
                .map(|runtime| runtime.invoke_desktop_changed(reason));
            if let Some(Err(error)) = result {
                self.record_load_error(&widget_id, &error);
            }
        }
    }

    /// Legacy `NotifyLanguageChanged`.
    pub fn notify_language_changed(&mut self, widget_id: &str) {
        if self.find_widget_index(widget_id).is_none() {
            return;
        }
        self.invoke_simple_callback(widget_id, "onLanguageChanged");
        self.invalidate_widget_host(widget_id);
    }

    /// Legacy `RuntimeFocusHostInput` for an already registered control.
    fn focus_host_input(&mut self, widget_id: &str, control: &runtime::HostControl) -> bool {
        let (focused, changed) = {
            let mut shared = self.shared.borrow_mut();
            shared.focus_host_input_by_id(widget_id, &control.id)
        };
        if changed {
            self.invalidate_widget_host(widget_id);
        }
        focused
    }

    /// Legacy `BlurHostInput`.
    pub fn blur_host_input(&mut self, cancel: bool) {
        self.shared.borrow_mut().blur_focused_input(cancel);
    }

    /// Installs the host keyboard-focus bridge (legacy
    /// `SetHostInputFocusCallback`).
    pub fn set_host_input_focus_callback(&mut self, callback: runtime::HostInputFocusCallback) {
        self.shared.borrow_mut().host_input_focus = Some(callback);
    }

    fn store_focused_text(&mut self, widget_id: &str, storage_key: &str, text: &[u16]) {
        let preview = self.is_preview(widget_id);
        let value = String::from_utf16_lossy(text);
        let mut state = self.shared.borrow_mut();
        if state.write_storage(widget_id, preview, storage_key, &value) && !preview {
            state.save();
        }
    }

    /// Legacy `HandleHostInputChar`.
    pub fn handle_host_input_char(&mut self, ch: u16) -> bool {
        let (live, widget_id, storage_key, text) = {
            let mut shared = self.shared.borrow_mut();
            let Some(focused) = shared.focused_input.as_mut() else {
                return false;
            };
            if ch < 0x20 || ch == 0x7F {
                return false;
            }
            focused.composition_text.clear();
            focused.composition_cursor = 0;
            focused.cursor = focused.cursor.min(focused.text.len());
            focused.selection_anchor = focused.selection_anchor.min(focused.text.len());
            erase_focused_selection(focused);
            focused.text.insert(focused.cursor, ch);
            focused.cursor += 1;
            focused.selection_anchor = focused.cursor;
            (
                focused.live_update,
                focused.widget_id.clone(),
                focused.storage_key.clone(),
                focused.text.clone(),
            )
        };
        if live {
            self.store_focused_text(&widget_id, &storage_key, &text);
        }
        true
    }

    /// Legacy `HandleHostInputKey`.
    pub fn handle_host_input_key(&mut self, key: u32) -> bool {
        if !self.has_focused_host_input() {
            return false;
        }
        // SAFETY: plain key-state queries.
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000 != 0;
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000 != 0;
        if key == VK_ESCAPE.0 as u32 {
            self.blur_host_input(true);
            return true;
        }
        let multiline = self
            .shared
            .borrow()
            .focused_input
            .as_ref()
            .is_some_and(|focused| focused.multiline);
        if key == VK_RETURN.0 as u32 && (!multiline || ctrl) {
            self.blur_host_input(false);
            return true;
        }

        let (changed, live, widget_id, storage_key, text) = {
            let mut shared = self.shared.borrow_mut();
            let Some(focused) = shared.focused_input.as_mut() else {
                return false;
            };
            focused.cursor = focused.cursor.min(focused.text.len());
            focused.selection_anchor = focused.selection_anchor.min(focused.text.len());
            focused.pointer_selecting = false;
            let mut changed = false;
            if key == VK_RETURN.0 as u32 {
                erase_focused_selection(focused);
                focused.text.insert(focused.cursor, 0x0Au16);
                focused.cursor += 1;
                focused.selection_anchor = focused.cursor;
                changed = true;
            } else if ctrl && key == u32::from(b'A') {
                focused.selection_anchor = 0;
                focused.cursor = focused.text.len();
            } else if ctrl && (key == u32::from(b'C') || key == u32::from(b'X')) {
                let copied = if focused.selection_anchor != focused.cursor {
                    let start = focused.selection_anchor.min(focused.cursor);
                    let end = focused.selection_anchor.max(focused.cursor);
                    clipboard_set_text(&focused.text[start..end]);
                    true
                } else {
                    false
                };
                if key == u32::from(b'X') && copied {
                    changed = erase_focused_selection(focused);
                }
            } else if ctrl && key == u32::from(b'V') {
                let pasted = clipboard_text_filtered(multiline);
                if !pasted.is_empty() {
                    erase_focused_selection(focused);
                    let count = pasted.len();
                    focused.text.splice(focused.cursor..focused.cursor, pasted);
                    focused.cursor += count;
                    focused.selection_anchor = focused.cursor;
                    changed = true;
                }
            } else if key == VK_BACK.0 as u32 {
                changed = erase_focused_selection(focused);
                if !changed && focused.cursor > 0 {
                    focused.cursor -= 1;
                    focused.text.remove(focused.cursor);
                    focused.selection_anchor = focused.cursor;
                    changed = true;
                }
            } else if key == VK_DELETE.0 as u32 {
                changed = erase_focused_selection(focused);
                if !changed && focused.cursor < focused.text.len() {
                    focused.text.remove(focused.cursor);
                    focused.selection_anchor = focused.cursor;
                    changed = true;
                }
            } else if multiline && (key == VK_UP.0 as u32 || key == VK_DOWN.0 as u32) {
                let cursor = focused.cursor;
                let line_start = if cursor == 0 {
                    0
                } else {
                    focused.text[..cursor]
                        .iter()
                        .rposition(|&unit| unit == 0x0Au16)
                        .map_or(0, |position| position + 1)
                };
                let column = cursor - line_start;
                if key == VK_UP.0 as u32 && line_start > 0 {
                    let previous_end = line_start - 1;
                    let previous_start = if previous_end == 0 {
                        0
                    } else {
                        focused.text[..previous_end]
                            .iter()
                            .rposition(|&unit| unit == 0x0Au16)
                            .map_or(0, |position| position + 1)
                    };
                    focused.cursor = (previous_start + column).min(previous_end);
                } else if key == VK_DOWN.0 as u32 {
                    if let Some(current_end) = focused.text[cursor..]
                        .iter()
                        .position(|&unit| unit == 0x0Au16)
                        .map(|position| position + cursor)
                    {
                        let next_start = current_end + 1;
                        let next_end = focused.text[next_start..]
                            .iter()
                            .position(|&unit| unit == 0x0Au16)
                            .map_or(focused.text.len(), |position| position + next_start);
                        focused.cursor = (next_start + column).min(next_end);
                    }
                }
                if !shift {
                    focused.selection_anchor = focused.cursor;
                }
            } else if key == VK_LEFT.0 as u32 || key == VK_HOME.0 as u32 {
                if !shift && focused.selection_anchor != focused.cursor && key == VK_LEFT.0 as u32 {
                    focused.cursor = focused.selection_anchor.min(focused.cursor);
                } else if key == VK_HOME.0 as u32 && multiline && !ctrl {
                    focused.cursor = if focused.cursor == 0 {
                        0
                    } else {
                        focused.text[..focused.cursor]
                            .iter()
                            .rposition(|&unit| unit == 0x0Au16)
                            .map_or(0, |position| position + 1)
                    };
                } else {
                    focused.cursor = if key == VK_HOME.0 as u32 {
                        0
                    } else {
                        focused.cursor.saturating_sub(1)
                    };
                }
                if !shift {
                    focused.selection_anchor = focused.cursor;
                }
            } else if key == VK_RIGHT.0 as u32 || key == VK_END.0 as u32 {
                if !shift && focused.selection_anchor != focused.cursor && key == VK_RIGHT.0 as u32
                {
                    focused.cursor = focused.selection_anchor.max(focused.cursor);
                } else if key == VK_END.0 as u32 && multiline && !ctrl {
                    focused.cursor = focused.text[focused.cursor..]
                        .iter()
                        .position(|&unit| unit == 0x0Au16)
                        .map_or(focused.text.len(), |position| position + focused.cursor);
                } else {
                    focused.cursor = if key == VK_END.0 as u32 {
                        focused.text.len()
                    } else {
                        (focused.cursor + 1).min(focused.text.len())
                    };
                }
                if !shift {
                    focused.selection_anchor = focused.cursor;
                }
            } else {
                // Modifier and printable keys are consumed so desktop
                // shortcuts do not run while the host field owns focus.
                return true;
            }
            (
                changed,
                focused.live_update,
                focused.widget_id.clone(),
                focused.storage_key.clone(),
                focused.text.clone(),
            )
        };
        if changed && live {
            self.store_focused_text(&widget_id, &storage_key, &text);
        }
        true
    }

    /// Legacy `SetHostInputComposition`.
    pub fn set_host_input_composition(&mut self, text: &[u16], cursor: usize) -> bool {
        let mut shared = self.shared.borrow_mut();
        let Some(focused) = shared.focused_input.as_mut() else {
            return false;
        };
        focused.composition_text = text.to_vec();
        focused.composition_cursor = cursor.min(text.len());
        true
    }

    /// Legacy `CommitHostInputComposition`.
    pub fn commit_host_input_composition(&mut self, text: &[u16]) -> bool {
        let (live, widget_id, storage_key, text) = {
            let mut shared = self.shared.borrow_mut();
            let Some(focused) = shared.focused_input.as_mut() else {
                return false;
            };
            focused.cursor = focused.cursor.min(focused.text.len());
            focused.selection_anchor = focused.selection_anchor.min(focused.text.len());
            let start = focused.selection_anchor.min(focused.cursor);
            let end = focused.selection_anchor.max(focused.cursor);
            focused.text.drain(start..end);
            let count = text.len();
            focused.text.splice(start..start, text.iter().copied());
            focused.cursor = start + count;
            focused.selection_anchor = focused.cursor;
            focused.composition_text.clear();
            focused.composition_cursor = 0;
            (
                focused.live_update,
                focused.widget_id.clone(),
                focused.storage_key.clone(),
                focused.text.clone(),
            )
        };
        if live {
            self.store_focused_text(&widget_id, &storage_key, &text);
        }
        true
    }

    /// Legacy `ClearHostInputComposition`.
    pub fn clear_host_input_composition(&mut self) -> bool {
        let mut shared = self.shared.borrow_mut();
        let Some(focused) = shared.focused_input.as_mut() else {
            return false;
        };
        if focused.composition_text.is_empty() {
            return false;
        }
        focused.composition_text.clear();
        focused.composition_cursor = 0;
        true
    }

    /// Legacy `GetFocusedHostInputCaretRect` in client coordinates.
    #[must_use]
    pub fn get_focused_host_input_caret_rect(&mut self) -> Option<RECT> {
        let (widget_id, control, text, cursor, multiline) = {
            let shared = self.shared.borrow();
            let focused = shared.focused_input.as_ref()?;
            let control = shared
                .host_controls
                .get(&focused.widget_id)?
                .iter()
                .rev()
                .find(|control| control.kind == HostControlKind::Input && control.id == focused.id)?
                .clone();
            (
                focused.widget_id.clone(),
                control,
                focused.text.clone(),
                focused.cursor,
                focused.multiline,
            )
        };
        let bounds = self.runtime(&widget_id)?.last_bounds;
        let width = (control.rect.right - control.rect.left) as f32;
        let height = (control.rect.bottom - control.rect.top) as f32;
        let size = control.font_size.max(9.0);
        let format = runtime::text_format(
            &self.text,
            size,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_WORD_WRAPPING_NO_WRAP,
            false,
            true,
        )?;
        let inner_width = if multiline {
            (width - control.padding * 2.0 - 8.0).max(1.0)
        } else {
            (width - control.padding * 2.0).max(1.0)
        };
        let layout_text: Vec<u16> = if text.is_empty() {
            vec![b' ' as u16]
        } else {
            text.clone()
        };
        let layout = runtime::create_layout(
            &self.text,
            &layout_text,
            &format,
            inner_width,
            if multiline { 100000.0 } else { height.max(1.0) },
        )?;
        let safe_cursor = cursor.min(text.len());
        let mut hit_position = 0u32;
        let mut trailing = false;
        if !text.is_empty() {
            if multiline
                && safe_cursor >= text.len()
                && matches!(text.last(), Some(unit) if *unit == 0x0Au16 || *unit == 0x0Du16)
            {
                hit_position = text.len() as u32;
            } else if safe_cursor >= text.len() {
                hit_position = (text.len() - 1) as u32;
                trailing = true;
            } else {
                hit_position = safe_cursor as u32;
            }
        }
        let mut caret_x = 0.0f32;
        let mut caret_y = 0.0f32;
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: live layout.
        unsafe {
            layout.HitTestTextPosition(
                hit_position,
                trailing,
                &mut caret_x,
                &mut caret_y,
                &mut metrics,
            )
        }
        .ok()?;
        let scroll = if multiline {
            self.shared.borrow().scroll_offset(&widget_id, &control.id)
        } else {
            0
        };
        let local_x = control.rect.left as f32 + control.padding + caret_x;
        let local_y =
            control.rect.top as f32 + if multiline { control.padding } else { 0.0 } + caret_y
                - scroll as f32;
        let left = bounds.left + local_x.round() as i32;
        let top = bounds.top + local_y.round() as i32;
        Some(RECT {
            left,
            top,
            right: left + 1,
            bottom: top + (metrics.height.max(control.font_size)).round() as i32,
        })
    }

    /// Legacy `HitTestHostInputPosition`.
    fn hit_test_host_input_position(
        &self,
        control: &runtime::HostControl,
        x: i32,
        y: i32,
    ) -> usize {
        let text = self
            .shared
            .borrow()
            .focused_input
            .as_ref()
            .filter(|focused| focused.id == control.id)
            .map(|focused| focused.text.clone())
            .unwrap_or_default();
        let size = control.font_size.max(9.0);
        let Some(format) = runtime::text_format(
            &self.text,
            size,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_WORD_WRAPPING_NO_WRAP,
            false,
            true,
        ) else {
            return text.len();
        };
        let inner_width =
            ((control.rect.right - control.rect.left) as f32 - control.padding * 2.0).max(1.0);
        let height = (control.rect.bottom - control.rect.top).max(1) as f32;
        let layout_text: Vec<u16> = if text.is_empty() {
            vec![b' ' as u16]
        } else {
            text.clone()
        };
        let Some(layout) =
            runtime::create_layout(&self.text, &layout_text, &format, inner_width, height)
        else {
            return text.len();
        };
        let local_x = x as f32 - control.rect.left as f32 - control.padding;
        let local_y = y as f32 - control.rect.top as f32;
        let mut trailing = BOOL(0);
        let mut inside = BOOL(0);
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: live layout.
        if unsafe {
            layout.HitTestPoint(local_x, local_y, &mut trailing, &mut inside, &mut metrics)
        }
        .is_err()
        {
            return text.len();
        }
        let mut position = metrics.textPosition as usize;
        if trailing.as_bool() {
            position += 1;
        }
        position.min(text.len())
    }

    /// Legacy `HasFocusedHostInput`.
    #[must_use]
    pub fn has_focused_host_input(&self) -> bool {
        self.shared.borrow().focused_input.is_some()
    }

    /// Legacy `IsFocusedHostInputAt`.
    #[must_use]
    pub fn is_focused_host_input_at(&self, widget_id: &str, x: i32, y: i32) -> bool {
        let shared = self.shared.borrow();
        let Some(focused) = shared.focused_input.as_ref() else {
            return false;
        };
        if focused.widget_id != widget_id {
            return false;
        }
        let Some(controls) = shared.host_controls.get(widget_id) else {
            return false;
        };
        controls.iter().rev().any(|control| {
            control.kind == HostControlKind::Input
                && control.id == focused.id
                && runtime::rect_contains(&control.rect, x, y)
        })
    }

    /// Legacy `IsHostInputAt`.
    #[must_use]
    pub fn is_host_input_at(&self, widget_id: &str, x: i32, y: i32) -> bool {
        self.shared.borrow().host_input_at(widget_id, x, y)
    }

    /// Legacy `HandleHostUiPointer`.
    pub fn handle_host_ui_pointer(
        &mut self,
        widget_id: &str,
        x: i32,
        y: i32,
        delta: i32,
        wheel: bool,
    ) -> bool {
        let controls = self
            .shared
            .borrow()
            .host_controls
            .get(widget_id)
            .cloned()
            .unwrap_or_default();
        for control in controls.iter().rev() {
            if !runtime::rect_contains(&control.rect, x, y) {
                continue;
            }
            let scrollable = control.kind == HostControlKind::Scroll
                || (control.kind == HostControlKind::Input && control.multiline);
            if wheel {
                if !scrollable {
                    continue;
                }
                let maximum = (control.content_height - control.viewport_height).max(0);
                let offset = self.shared.borrow().scroll_offset(widget_id, &control.id);
                let result =
                    crate::widget_scroll_rules::apply_wheel_delta(offset, maximum, delta, 48);
                if !result.moved {
                    continue;
                }
                self.shared
                    .borrow_mut()
                    .set_scroll_offset(widget_id, &control.id, result.offset);
                return true;
            }
            match control.kind {
                HostControlKind::Input => {
                    self.focus_host_input(widget_id, control);
                    let position = self.hit_test_host_input_position(control, x, y);
                    let mut shared = self.shared.borrow_mut();
                    let Some(focused) = shared.focused_input.as_mut() else {
                        return true;
                    };
                    if focused.widget_id == widget_id && focused.id == control.id {
                        focused.cursor = position;
                        focused.selection_anchor = position;
                        focused.pointer_selecting = true;
                    }
                    return true;
                }
                HostControlKind::Button | HostControlKind::Toggle => {
                    let value = if control.kind == HostControlKind::Toggle {
                        !control.value
                    } else {
                        true
                    };
                    let result = self
                        .runtime_mut(widget_id)
                        .map(|runtime| runtime.invoke_ui_action(&control.id, value));
                    if let Some(Err(error)) = result {
                        self.record_load_error(widget_id, &error);
                    }
                    return true;
                }
                HostControlKind::Scroll => continue,
            }
        }
        false
    }

    /// Legacy `HandleHostInputPointerMove`.
    pub fn handle_host_input_pointer_move(&mut self, widget_id: &str, x: i32, y: i32) -> bool {
        let (control, pointing) = {
            let shared = self.shared.borrow();
            let Some(focused) = shared.focused_input.as_ref() else {
                return false;
            };
            if !focused.pointer_selecting || focused.widget_id != widget_id {
                return false;
            }
            let Some(control) = shared.host_controls.get(widget_id).and_then(|controls| {
                controls
                    .iter()
                    .rev()
                    .find(|control| {
                        control.kind == HostControlKind::Input && control.id == focused.id
                    })
                    .cloned()
            }) else {
                return false;
            };
            (control, true)
        };
        let _ = pointing;
        let position = self.hit_test_host_input_position(&control, x, y);
        let mut shared = self.shared.borrow_mut();
        if let Some(focused) = shared.focused_input.as_mut() {
            focused.cursor = position;
        }
        true
    }

    /// Legacy `HandleHostInputPointerUp`.
    pub fn handle_host_input_pointer_up(&mut self, widget_id: &str, _x: i32, _y: i32) -> bool {
        let mut shared = self.shared.borrow_mut();
        let Some(focused) = shared.focused_input.as_mut() else {
            return false;
        };
        if !focused.pointer_selecting || focused.widget_id != widget_id {
            return false;
        }
        focused.pointer_selecting = false;
        true
    }

    pub fn install_and_verify_widget_package(
        &mut self,
        path: &Path,
        error: &mut String,
        allow_source_change: bool,
        allow_permission_expansion: bool,
    ) -> bool {
        install_and_verify_widget_package(
            path,
            error,
            allow_source_change,
            allow_permission_expansion,
        )
    }
}

impl Drop for WidgetEngine {
    fn drop(&mut self) {
        for widget in &mut self.widgets {
            if let Some(runtime) = widget.runtime.as_mut() {
                if runtime.host_visible {
                    let _ = runtime.invoke("onHidden");
                }
            }
        }
        let widget_ids: Vec<String> = self
            .widgets
            .iter()
            .map(|widget| widget.widget_id.clone())
            .collect();
        for widget_id in widget_ids {
            runtime::kill_widget_timers(&mut self.shared.borrow_mut(), &widget_id);
        }
        self.http_service.stop();
    }
}

impl LuaWidgetEngine for WidgetEngine {
    fn ensure_widget_loaded(&mut self, id: &str, package_id: &str, preview: bool) -> bool {
        self.load_widget(id, package_id, preview)
    }

    fn has_custom_style(&mut self, id: &str) -> bool {
        self.runtime(id).is_some_and(|runtime| runtime.custom_style)
    }

    fn render_widget(
        &mut self,
        id: &str,
        _script_path: &str,
        context: &ID2D1DeviceContext,
        frame: RECT,
        columns: i32,
        rows: i32,
    ) {
        let Some(mut index) = self.find_widget_index(id) else {
            return;
        };
        let preview = self.runtime(id).is_some_and(|runtime| runtime.preview);
        if !preview {
            let Some(script_path) = self
                .widgets
                .get(index)
                .and_then(|widget| widget.runtime.as_ref())
                .map(|runtime| runtime.script_path.clone())
            else {
                return;
            };
            let modified = fs::metadata(&script_path)
                .and_then(|metadata| metadata.modified())
                .ok();
            let Some(modified) = modified else {
                if let Some(runtime) = self
                    .widgets
                    .get_mut(index)
                    .and_then(|widget| widget.runtime.as_mut())
                {
                    runtime.valid = false;
                }
                return;
            };
            let changed = self
                .widgets
                .get(index)
                .and_then(|widget| widget.runtime.as_ref())
                .and_then(|runtime| runtime.last_modified)
                .is_none_or(|last| last != modified);
            if changed && !self.reload_widget(id) {
                return;
            }
            let Some(found) = self.find_widget_index(id) else {
                return;
            };
            index = found;
        }

        let mut outcome: Option<String> = None;
        let commands;
        let item_weight;
        {
            let Some(runtime) = self.widgets[index].runtime.as_mut() else {
                return;
            };
            if !runtime.valid {
                return;
            }
            runtime.last_bounds = frame;
            runtime.last_render_time = Some(Instant::now());
            {
                let mut shared = self.shared.borrow_mut();
                shared.current_widget = id.to_owned();
                shared.widget_rect = frame;
                shared.columns = columns.max(1);
                shared.rows = rows.max(1);
                shared.draw.clear();
                shared.clip_depth = 0;
                shared.host_controls.remove(id);
            }
            if !runtime.host_visible {
                runtime.host_visible = true;
                if let Err(error) = runtime.invoke("onVisible") {
                    outcome = Some(error);
                }
            }
            if outcome.is_none() && (runtime.last_columns != columns || runtime.last_rows != rows) {
                runtime.last_columns = columns.max(1);
                runtime.last_rows = rows.max(1);
                if let Err(error) = runtime.invoke_size_changed(columns.max(1), rows.max(1)) {
                    outcome = Some(error);
                }
            }
            if outcome.is_none() {
                if let Err(error) = runtime.invoke_render() {
                    outcome = Some(error);
                }
            }
            let mut shared = self.shared.borrow_mut();
            commands = std::mem::take(&mut shared.draw);
            item_weight = shared.item_font_weight;
            shared.clip_depth = 0;
            drop(shared);
            if let Some(error) = &outcome {
                runtime.valid = false;
                runtime.last_error = error.clone();
            }
        }
        runtime::render_commands(context, frame, &commands, &self.text, item_weight);
        if let Some(error) = outcome {
            let (cell_width, cell_height) = {
                let shared = self.shared.borrow();
                (shared.cell_width, shared.cell_height)
            };
            runtime::draw_error_placeholder(
                context,
                frame,
                &error,
                cell_width,
                cell_height,
                &self.text,
            );
            self.record_widget_error(id, &error);
        }
    }

    fn read_bool_flag(&self, package_id: &str, name: &str, default: bool) -> bool {
        self.widgets
            .iter()
            .filter_map(|widget| widget.runtime.as_deref())
            .find(|runtime| runtime.valid && runtime.package_id == package_id)
            .map_or(default, |runtime| runtime.read_bool_flag(name, default))
    }

    fn runtime_get_storage_value(&self, id: &str, key: &str) -> String {
        self.runtime(id)
            .map(|runtime| runtime.storage_value(&self.shared, key))
            .unwrap_or_default()
    }

    fn read_custom_colors(&self, id: &str) -> Option<LuaCustomColors> {
        self.runtime(id)
            .and_then(|runtime| runtime.read_custom_colors(&self.shared))
    }

    fn set_widget_theme(&mut self, id: &str, theme: crate::widgets::lua_script::LuaWidgetTheme) {
        self.shared
            .borrow_mut()
            .themes
            .insert(id.to_owned(), runtime::engine_theme_from_renderer(theme));
    }

    fn set_grid_cell_size(&mut self, width: i32, height: i32) {
        let mut shared = self.shared.borrow_mut();
        shared.cell_width = width;
        shared.cell_height = height;
    }

    fn set_grid_cell_gap(&mut self, gap: i32) {
        self.shared.borrow_mut().cell_gap = gap;
    }

    fn set_bar_height(&mut self, height: i32) {
        self.shared.borrow_mut().bar_height = height;
    }

    fn set_item_font_weight(&mut self, weight: i32) {
        self.shared.borrow_mut().item_font_weight = weight;
    }

    fn set_item_font_size_scale(&mut self, scale: f32) {
        self.shared.borrow_mut().item_font_size_scale = scale;
    }

    fn get_scroll_controls(&self, id: &str) -> Vec<LuaScrollControl> {
        let shared = self.shared.borrow();
        shared
            .host_controls
            .get(id)
            .map(|controls| {
                controls
                    .iter()
                    .filter(|control| {
                        control.kind == HostControlKind::Scroll
                            || (control.kind == HostControlKind::Input && control.multiline)
                    })
                    .map(|control| LuaScrollControl {
                        id: control.id.clone(),
                        rect: control.rect,
                        content_height: control.content_height,
                        viewport_height: control.viewport_height,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn runtime_get_scroll_offset(&self, id: &str, control_id: &str) -> i32 {
        self.shared.borrow().scroll_offset(id, control_id)
    }

    fn set_widget_selected(&mut self, id: &str, selected: bool) {
        let mut shared = self.shared.borrow_mut();
        if selected {
            shared.selected_widgets.insert(id.to_owned());
        } else {
            shared.selected_widgets.remove(id);
        }
    }

    fn set_selected_widget_package_id(&mut self, package_id: &str) {
        self.shared.borrow_mut().selected_package_id = package_id.to_owned();
    }
}

/// Package details needed to start one widget Lua state.
pub(crate) struct RuntimePackage {
    pub entry: PathBuf,
    pub root_directory: PathBuf,
    pub manifest: PackageManifest,
    pub granted_permissions: Vec<String>,
}

/// Resolves the entry script and localized manifest for a package id.
pub(crate) fn resolve_runtime_package(package_id: &str) -> Option<RuntimePackage> {
    let manager = global_manager();
    let package = manager.resolve(package_id)?;
    let entry = manager.resolve_entry(package_id)?;
    let locale = crate::l10n::effective_language();
    let manifest = crate::widget_package::localize_package_manifest(package.manifest, &locale);
    Some(RuntimePackage {
        entry,
        root_directory: package.root,
        manifest,
        granted_permissions: package.granted_permissions,
    })
}

/// Path to the pending legacy storage snapshot created by package migration.
pub(crate) fn pending_legacy_storage_path() -> PathBuf {
    global_manager().pending_legacy_storage_path()
}

fn erase_focused_selection(focused: &mut FocusedHostInput) -> bool {
    if focused.selection_anchor == focused.cursor {
        return false;
    }
    let start = focused.selection_anchor.min(focused.cursor);
    let end = focused.selection_anchor.max(focused.cursor);
    focused.text.drain(start..end);
    focused.cursor = start;
    focused.selection_anchor = start;
    true
}

fn clipboard_set_text(text: &[u16]) {
    if text.is_empty() {
        return;
    }
    // SAFETY: the clipboard is owned by this thread while open.
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let units: Vec<u16> = text.iter().copied().chain(std::iter::once(0)).collect();
        let byte_count = units.len() * std::mem::size_of::<u16>();
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, byte_count) else {
            let _ = CloseClipboard();
            return;
        };
        if memory.is_invalid() {
            let _ = CloseClipboard();
            return;
        }
        let target = GlobalLock(memory);
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            let _ = CloseClipboard();
            return;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr().cast::<u8>(), target.cast::<u8>(), byte_count);
        let _ = GlobalUnlock(memory);
        if SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))).is_err() {
            let _ = GlobalFree(Some(memory));
        }
        let _ = CloseClipboard();
    }
}

fn clipboard_text() -> Vec<u16> {
    // SAFETY: the clipboard is owned by this thread while open.
    unsafe {
        if OpenClipboard(None).is_err() {
            return Vec::new();
        }
        let mut text = Vec::new();
        if let Ok(handle) = GetClipboardData(u32::from(CF_UNICODETEXT.0)) {
            if !handle.0.is_null() {
                let global = HGLOBAL(handle.0);
                let pointer = GlobalLock(global);
                if !pointer.is_null() {
                    let units = pointer.cast::<u16>();
                    let mut length = 0usize;
                    while *units.add(length) != 0 {
                        length += 1;
                    }
                    text.extend_from_slice(std::slice::from_raw_parts(units, length));
                    let _ = GlobalUnlock(global);
                }
            }
        }
        let _ = CloseClipboard();
        text
    }
}

fn clipboard_text_filtered(multiline: bool) -> Vec<u16> {
    let raw = clipboard_text();
    let mut text = Vec::with_capacity(raw.len());
    for unit in raw {
        if unit == u16::from(b'\r') {
            continue;
        }
        if unit == u16::from(b'\n') {
            text.push(if multiline { u16::from(b'\n') } else { 0x20u16 });
        } else if unit == u16::from(b'\t') {
            let spaces = if multiline { 4 } else { 1 };
            text.extend(std::iter::repeat_n(0x20u16, spaces));
        } else {
            text.push(unit);
        }
    }
    text
}

fn global_manager() -> MutexGuard<'static, WidgetPackageManager> {
    static MANAGER: OnceLock<Mutex<WidgetPackageManager>> = OnceLock::new();
    let manager = MANAGER.get_or_init(|| {
        let mut manager = WidgetPackageManager::new(PackagePaths::for_current_deployment());
        let mut error = String::new();
        let _ = manager.initialize(&mut error);
        Mutex::new(manager)
    });
    manager.lock().unwrap()
}

fn extension_eq(path: &Path, expected_without_dot: &str) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected_without_dot))
}

fn filename_eq(path: &Path, expected: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

/// Mirrors `WidgetEngine::InstallWidgetPackage`.
pub fn install_widget_package(
    manifest_path: &Path,
    error: &mut String,
    allow_source_change: bool,
    allow_permission_expansion: bool,
    installed_result: Option<&mut InstalledPackage>,
) -> bool {
    let mut manager = global_manager();
    let input = manifest_path;
    let mut incoming = PackageManifest::default();
    let mut installed = InstalledPackage::default();
    let mut report;
    let mut install_error = String::new();
    let mut ok = false;
    if extension_eq(input, "npwidget") {
        report = manager.validate_archive(input, Some(&mut incoming));
        if report.ok() {
            let source_ref = PackageSourceRef {
                provider_id: "local-import".to_owned(),
                external_item_id: incoming.id.clone(),
            };
            ok = manager.install_archive(
                input,
                &source_ref,
                allow_source_change,
                &mut installed,
                &mut report,
                &mut install_error,
                allow_permission_expansion,
                None,
            );
        }
    } else {
        let root = if filename_eq(input, "widget.json") {
            input.parent().unwrap_or(input)
        } else {
            input
        };
        report = manager.validate_directory(root, Some(&mut incoming));
        if report.ok() {
            let source_ref = PackageSourceRef {
                provider_id: "local-import".to_owned(),
                external_item_id: incoming.id.clone(),
            };
            ok = manager.install_directory(
                root,
                &source_ref,
                allow_source_change,
                &mut installed,
                &mut report,
                &mut install_error,
                allow_permission_expansion,
                None,
            );
        }
    }
    if !ok {
        if install_error.is_empty() {
            install_error = "package validation failed".to_owned();
        }
        *error = install_error;
        if !report.ok() {
            error.push('\n');
            error.push_str(&report.to_json());
        }
        return false;
    }
    if let Some(target) = installed_result {
        *target = installed;
    }
    error.clear();
    true
}

fn install_and_verify_widget_package(
    path: &Path,
    error: &mut String,
    allow_source_change: bool,
    allow_permission_expansion: bool,
) -> bool {
    let input = path;
    let mut incoming = PackageManifest::default();
    let report;
    {
        let manager = global_manager();
        report = if extension_eq(input, "npwidget") {
            manager.validate_archive(input, Some(&mut incoming))
        } else {
            let root = if filename_eq(input, "widget.json") {
                input.parent().unwrap_or(input)
            } else {
                input
            };
            manager.validate_directory(root, Some(&mut incoming))
        };
    }
    if !report.ok() {
        *error = report.to_json();
        return false;
    }
    let mut installed = InstalledPackage::default();
    if !install_widget_package(
        path,
        error,
        allow_source_change,
        allow_permission_expansion,
        Some(&mut installed),
    ) {
        return false;
    }
    // Full dry-load verification is part of the Lua runtime port.
    error.clear();
    true
}

/// Legacy `WidgetEngine::GetWidgetDisplayName`: manifest name, then the
/// filename stem without `.lua`.
#[must_use]
pub fn get_widget_display_name(package_id: &str) -> String {
    if let Some(package) = list_widget_packages()
        .into_iter()
        .find(|package| package.manifest.id == package_id)
    {
        if !package.manifest.name.is_empty() {
            return package.manifest.name.clone();
        }
    }
    let mut fallback = package_id.to_owned();
    if fallback.len() > 4 && fallback[fallback.len() - 4..].eq_ignore_ascii_case(".lua") {
        fallback.truncate(fallback.len() - 4);
    }
    fallback
}

/// Legacy `WidgetEngine::IsWidgetDefaultName`.
#[must_use]
pub fn is_widget_default_name(package_id: &str, title: &str) -> bool {
    !title.is_empty() && get_widget_display_name(package_id) == title
}

impl WidgetEngine {
    /// Legacy `WidgetEngine::GetWidgetDisplayName`.
    #[must_use]
    pub fn get_widget_display_name(package_id: &str) -> String {
        get_widget_display_name(package_id)
    }

    /// Legacy `WidgetEngine::IsWidgetDefaultName`.
    #[must_use]
    pub fn is_widget_default_name(package_id: &str, title: &str) -> bool {
        is_widget_default_name(package_id, title)
    }
}

pub fn get_widget_package_paths() -> PackagePaths {
    global_manager().paths().clone()
}

pub fn list_widget_packages() -> Vec<InstalledPackage> {
    global_manager().list_packages()
}

/// Legacy `WidgetEngine::GetWidgetManifest` for an installed package id.
#[must_use]
pub fn get_widget_manifest(package_id: &str) -> Option<PackageManifest> {
    if package_id.is_empty() {
        return None;
    }
    let package = list_widget_packages()
        .into_iter()
        .find(|package| package.manifest.id == package_id)?;
    let locale = crate::l10n::effective_language();
    Some(crate::widget_package::localize_package_manifest(
        package.manifest,
        &locale,
    ))
}

pub fn list_legacy_widget_packages() -> Vec<LegacyPackage> {
    global_manager().find_legacy_packages()
}

pub fn resolve_legacy_widget_package(legacy_name: &str) -> Option<String> {
    global_manager().resolve_legacy_package_id(legacy_name)
}

pub fn migrate_legacy_widget_package(legacy: &LegacyPackage) -> LegacyMigrationResult {
    global_manager().migrate_legacy(legacy, None)
}

pub fn set_widget_package_enabled(package_id: &str, enabled: bool, error: &mut String) -> bool {
    global_manager().set_enabled(package_id, enabled, error)
}

pub fn rollback_widget_package(package_id: &str, version: &str, error: &mut String) -> bool {
    global_manager().rollback(package_id, version, error)
}

pub fn uninstall_widget_package(package_id: &str, error: &mut String) -> bool {
    global_manager().uninstall(package_id, error)
}

impl WidgetEngine {
    #[must_use]
    pub fn get_widget_package_paths() -> PackagePaths {
        get_widget_package_paths()
    }

    #[must_use]
    pub fn list_widget_packages() -> Vec<InstalledPackage> {
        list_widget_packages()
    }

    #[must_use]
    pub fn list_legacy_widget_packages() -> Vec<LegacyPackage> {
        list_legacy_widget_packages()
    }

    pub fn set_widget_package_enabled(package_id: &str, enabled: bool, error: &mut String) -> bool {
        set_widget_package_enabled(package_id, enabled, error)
    }

    pub fn rollback_widget_package(package_id: &str, version: &str, error: &mut String) -> bool {
        rollback_widget_package(package_id, version, error)
    }

    pub fn uninstall_widget_package(package_id: &str, error: &mut String) -> bool {
        uninstall_widget_package(package_id, error)
    }

    pub fn migrate_legacy_widget_package(legacy: &LegacyPackage) -> LegacyMigrationResult {
        migrate_legacy_widget_package(legacy)
    }
}
