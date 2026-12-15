//! Port of the legacy `src/widget_engine.h/.cpp`.
//!
//! This file hosts the package-management entry points and the engine that
//! owns the per-widget Lua runtimes. The Lua host API and D2D replay live in
//! [`runtime`]; the remaining host services (`ui.*`, `desktop.*`, `media.*`,
//! `http.*`, `calendar.*`, `everything.*`, timers, panels and inline editing)
//! are ported in follow-up batches.

mod runtime;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

use crate::widget_package::{
    InstalledPackage, LegacyMigrationResult, LegacyPackage, PackageManifest, PackagePaths,
    PackageSourceRef, WidgetPackageManager,
};
use crate::widgets::lua_script::{LuaCustomColors, LuaScrollControl, LuaWidgetEngine};

use runtime::{EngineShared, FocusedHostInput, HostControlKind, TextShared, WidgetRuntime};

/// Runtime widget instance.
pub struct LuaWidget {
    pub widget_id: String,
    pub package_id: String,
    pub(crate) runtime: Option<Box<WidgetRuntime>>,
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
}

impl Default for WidgetEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl WidgetEngine {
    #[must_use]
    pub fn new() -> Self {
        let shared = EngineShared {
            storage: runtime::load_storage(),
            ..Default::default()
        };
        Self {
            widgets: Vec::new(),
            shared: Rc::new(RefCell::new(shared)),
            text: Rc::new(RefCell::new(TextShared::new())),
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
                self.widgets.push(LuaWidget {
                    widget_id: widget_id.to_owned(),
                    package_id,
                    runtime: Some(Box::new(loaded)),
                });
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

    pub fn unload_widget(&mut self, widget_id: &str) {
        let Some(index) = self.find_widget_index(widget_id) else {
            return;
        };
        if let Some(runtime) = self.widgets[index].runtime.as_mut() {
            if runtime.host_visible {
                let _ = runtime.invoke("onHidden");
            }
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
        self.widgets[index].runtime = Some(Box::new(loaded));
        true
    }

    #[must_use]
    pub fn get_system_snapshot_error(&self) -> String {
        String::new()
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

    /// Legacy `RenderWidgetPanel`.
    pub fn render_widget_panel(
        &mut self,
        _widget_id: &str,
        _context: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
        _content: RECT,
    ) -> bool {
        false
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

    /// Legacy `RuntimeFocusHostInput` for an already registered control.
    fn focus_host_input(&mut self, widget_id: &str, control: &runtime::HostControl) -> bool {
        if control.storage_key.is_empty() {
            return false;
        }
        let preview = self.is_preview(widget_id);
        let mut shared = self.shared.borrow_mut();
        let text = shared.storage_value(widget_id, preview, &control.storage_key);
        shared.focused_input = Some(FocusedHostInput {
            widget_id: widget_id.to_owned(),
            id: control.id.clone(),
            storage_key: control.storage_key.clone(),
            text: text.clone(),
            select_all: control.select_all,
            live_update: control.live_update,
            multiline: control.multiline,
            pointer_selecting: false,
            original_text: text,
        });
        true
    }

    /// Legacy `BlurHostInput`.
    pub fn blur_host_input(&mut self, cancel: bool) {
        let Some(focused) = self.shared.borrow_mut().focused_input.take() else {
            return;
        };
        let write = if cancel {
            focused.live_update.then(|| focused.original_text.clone())
        } else {
            Some(focused.text.clone())
        };
        if let Some(value) = write {
            let preview = self.is_preview(&focused.widget_id);
            let mut state = self.shared.borrow_mut();
            if state.write_storage(&focused.widget_id, preview, &focused.storage_key, &value)
                && !preview
            {
                state.save();
            }
        }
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
                    if let Some(focused) = self.shared.borrow_mut().focused_input.as_mut() {
                        if focused.widget_id == widget_id && focused.id == control.id {
                            focused.pointer_selecting = true;
                        }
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
    pub fn handle_host_input_pointer_move(&mut self, widget_id: &str, _x: i32, _y: i32) -> bool {
        let mut shared = self.shared.borrow_mut();
        let Some(focused) = shared.focused_input.as_mut() else {
            return false;
        };
        focused.pointer_selecting && focused.widget_id == widget_id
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

    fn get_scroll_controls(&self, _id: &str) -> Vec<LuaScrollControl> {
        Vec::new()
    }

    fn runtime_get_scroll_offset(&self, _id: &str, _control_id: &str) -> i32 {
        0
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
