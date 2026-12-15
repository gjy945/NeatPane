//! Port of the legacy `src/widget_engine.h/.cpp` (package-management subset).
//!
//! The full Lua runtime / rendering engine is ported incrementally; this file
//! currently hosts the package-management entry points used by settings and
//! the app shell.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows::Win32::Foundation::RECT;

use crate::widget_package::{
    InstalledPackage, LegacyMigrationResult, LegacyPackage, PackageManifest, PackagePaths,
    PackageSourceRef, WidgetPackageManager,
};

/// Runtime widget instance (fields used by callers are ported as needed).
#[derive(Clone, Debug, Default)]
pub struct LuaWidget {
    pub widget_id: String,
    pub package_id: String,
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
    storage: HashMap<String, String>,
}

impl Default for WidgetEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl WidgetEngine {
    #[must_use]
    pub fn new() -> Self {
        Self {
            widgets: Vec::new(),
            storage: HashMap::new(),
        }
    }

    #[must_use]
    pub fn get_widgets(&self) -> &[LuaWidget] {
        &self.widgets
    }

    /// Legacy `RuntimeSetStorageValue` (host-side storage write-back).
    pub fn runtime_set_storage_value(&mut self, widget_id: &str, key: &str, value: &str) {
        if widget_id.is_empty() || key.is_empty() {
            return;
        }
        self.storage
            .insert(format!("{widget_id}\u{0}{key}"), value.to_owned());
    }

    /// Reads a value previously written by [`Self::runtime_set_storage_value`].
    #[must_use]
    pub fn runtime_storage_value(&self, widget_id: &str, key: &str) -> Option<&str> {
        self.storage
            .get(&format!("{widget_id}\u{0}{key}"))
            .map(String::as_str)
    }

    pub fn unload_widget(&mut self, widget_id: &str) {
        self.widgets.retain(|widget| widget.widget_id != widget_id);
    }

    pub fn reload_widget(&mut self, widget_id: &str) -> bool {
        self.widgets
            .iter()
            .any(|widget| widget.widget_id == widget_id)
    }

    #[must_use]
    pub fn get_system_snapshot_error(&self) -> String {
        String::new()
    }

    /// Legacy `EnsureWidgetLoaded`.
    pub fn ensure_widget_loaded(&mut self, widget_id: &str, _package_id: &str) -> bool {
        self.widgets.iter().any(|widget| widget.widget_id == widget_id)
    }

    /// Legacy `RuntimeGetWidgetTheme`.
    #[must_use]
    pub fn runtime_get_widget_theme(&self, _widget_id: &str) -> LuaWidgetTheme {
        LuaWidgetTheme::default()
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
        _widget_id: &str,
        _callback_name: &str,
        _x: i32,
        _y: i32,
        _width: i32,
        _height: i32,
    ) {
    }

    /// Legacy `BlurHostInput`.
    pub fn blur_host_input(&mut self, _cancel: bool) {}

    /// Legacy `HasFocusedHostInput`.
    #[must_use]
    pub fn has_focused_host_input(&self) -> bool {
        false
    }

    /// Legacy `IsFocusedHostInputAt`.
    #[must_use]
    pub fn is_focused_host_input_at(&self, _widget_id: &str, _x: i32, _y: i32) -> bool {
        false
    }

    /// Legacy `HandleHostUiPointer`.
    pub fn handle_host_ui_pointer(
        &mut self,
        _widget_id: &str,
        _x: i32,
        _y: i32,
        _button: i32,
        _pressed: bool,
    ) -> bool {
        false
    }

    /// Legacy `HandleHostInputPointerMove`.
    pub fn handle_host_input_pointer_move(
        &mut self,
        _widget_id: &str,
        _x: i32,
        _y: i32,
    ) -> bool {
        false
    }

    /// Legacy `HandleHostInputPointerUp`.
    pub fn handle_host_input_pointer_up(
        &mut self,
        _widget_id: &str,
        _x: i32,
        _y: i32,
    ) -> bool {
        false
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
