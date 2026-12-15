//! Port of the legacy `src/widget_package.h/.cpp` and
//! `src/widget_package_paths.cpp`.
//!
//! Currently covers the package format constants and the `PackagePaths`
//! resolution used by the component package manager.

use crate::data_paths::{get_data_directory_path, get_executable_directory_path};
use crate::json_value::{parse_json, JsonValue};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, MoveFileExW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows::Win32::System::Com::CoCreateGuid;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Package manifest schema version.
pub const K_PACKAGE_SCHEMA_VERSION: i32 = 1;
/// Host API version exposed to components.
pub const K_HOST_API_VERSION: i32 = 1;
/// Maximum archive size accepted by the validator.
pub const K_MAX_ARCHIVE_BYTES: u64 = 20 * 1024 * 1024;
/// Maximum total extracted size accepted by the validator.
pub const K_MAX_EXTRACTED_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum entry Lua file size.
pub const K_MAX_ENTRY_LUA_BYTES: u64 = 1024 * 1024;
/// Maximum preview asset size.
pub const K_MAX_PREVIEW_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum number of files allowed in a package.
pub const K_MAX_PACKAGE_FILES: usize = 512;

/// Localized metadata override for one locale.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalizedMetadata {
    pub title: String,
    pub description: String,
    pub strings: std::collections::HashMap<String, String>,
}

/// One preview variant supplied by a package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewVariant {
    pub id: String,
    pub title: String,
    pub title_key: String,
    pub description: String,
    pub description_key: String,
    pub columns: i32,
    pub rows: i32,
    pub storage: std::collections::HashMap<String, String>,
    pub storage_keys: std::collections::HashMap<String, String>,
}

/// Parsed component package manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    pub schema_version: i32,
    pub id: String,
    pub slug: String,
    pub version: String,
    pub api_version: i32,
    pub data_version: i32,
    pub entry: String,
    pub min_host_version: String,
    pub name: String,
    pub name_key: String,
    pub description: String,
    pub description_key: String,
    pub author: String,
    pub license: String,
    pub preview: String,
    pub preview_introduction: String,
    pub preview_introduction_key: String,
    pub preview_storage: std::collections::HashMap<String, String>,
    pub preview_storage_keys: std::collections::HashMap<String, String>,
    pub preview_variants: Vec<PreviewVariant>,
    pub default_columns: i32,
    pub default_rows: i32,
    pub min_columns: i32,
    pub min_rows: i32,
    pub max_columns: i32,
    pub max_rows: i32,
    pub refresh_interval_ms: i32,
    pub permissions: Vec<String>,
    pub network_domains: Vec<String>,
    pub locales: std::collections::HashMap<String, LocalizedMetadata>,
    /// Legacy `LuaWidgetManifest::settings`: declarative widget settings.
    pub settings: Vec<ManifestSetting>,
    /// Legacy `LuaWidgetManifest::presets`: declarative setting presets.
    pub presets: Vec<ManifestSettingPreset>,
}

/// Legacy `LuaWidgetManifest::Setting`.
#[derive(Clone, Debug, PartialEq)]
pub struct ManifestSetting {
    pub key: String,
    pub label: String,
    pub setting_type: String,
    pub default_value: String,
    pub min_value: f64,
    pub max_value: f64,
    pub options: Vec<String>,
}

impl Default for ManifestSetting {
    fn default() -> Self {
        Self {
            key: String::new(),
            label: String::new(),
            setting_type: String::new(),
            default_value: String::new(),
            min_value: 0.0,
            max_value: 100.0,
            options: Vec::new(),
        }
    }
}

impl Eq for ManifestSetting {}

/// Legacy `LuaWidgetManifest::SettingPreset`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ManifestSettingPreset {
    pub id: String,
    pub label: String,
    pub values: std::collections::HashMap<String, String>,
    pub is_default: bool,
}

impl Eq for ManifestSettingPreset {}

/// Legacy `IsHostStructureSettingKey`.
#[must_use]
pub fn is_host_structure_setting_key(key: &str) -> bool {
    matches!(key, "cornerRadius" | "barHeight")
}

/// Legacy `IsHostAppearanceSettingKey`.
#[must_use]
pub fn is_host_appearance_setting_key(key: &str) -> bool {
    matches!(
        key,
        "bg" | "border"
            | "alpha"
            | "borderAlpha"
            | "gradientEndA"
            | "glassEnabled"
            | "glassBlurRadius"
            | "acrylicEnabled"
            | "followPersonalization"
            | "shadowAlpha"
            | "shadowBlur"
            | "shadowOffsetY"
            | "highlightAlpha"
            | "noiseAlpha"
    )
}

impl Default for PackageManifest {
    fn default() -> Self {
        Self {
            schema_version: 0,
            id: String::new(),
            slug: String::new(),
            version: String::new(),
            api_version: 0,
            data_version: 1,
            entry: "main.lua".to_owned(),
            min_host_version: String::new(),
            name: String::new(),
            name_key: String::new(),
            description: String::new(),
            description_key: String::new(),
            author: String::new(),
            license: String::new(),
            preview: String::new(),
            preview_introduction: String::new(),
            preview_introduction_key: String::new(),
            preview_storage: std::collections::HashMap::new(),
            preview_storage_keys: std::collections::HashMap::new(),
            preview_variants: Vec::new(),
            default_columns: 1,
            default_rows: 1,
            min_columns: 1,
            min_rows: 1,
            max_columns: 0,
            max_rows: 0,
            refresh_interval_ms: 0,
            permissions: Vec::new(),
            network_domains: Vec::new(),
            locales: std::collections::HashMap::new(),
            settings: Vec::new(),
            presets: Vec::new(),
        }
    }
}

/// Reference back to the provider a package came from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageSourceRef {
    pub provider_id: String,
    pub external_item_id: String,
}

/// Details of a package offered by a provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageDetails {
    pub manifest: PackageManifest,
    pub source: PackageSourceRef,
    pub versions: Vec<String>,
    pub withdrawn: bool,
}

/// A package installed on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstalledPackage {
    pub manifest: PackageManifest,
    pub source: PackageSourceRef,
    pub root: PathBuf,
    pub sha256: String,
    pub granted_permissions: Vec<String>,
    pub granted_network_domains: Vec<String>,
    pub builtin: bool,
    pub development: bool,
    pub enabled: bool,
    pub active: bool,
}

/// Package locations for the current deployment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackagePaths {
    /// Built-in components shipped beside the executable.
    pub builtin: PathBuf,
    /// Installed user components.
    pub installed: PathBuf,
    /// Development component packages.
    pub development: PathBuf,
    /// Staging directory used during installation.
    pub staging: PathBuf,
    /// Quarantined invalid packages.
    pub quarantine: PathBuf,
    /// Migration state directory.
    pub migrations: PathBuf,
    /// Package registry manifest.
    pub registry: PathBuf,
}

impl PackagePaths {
    /// Resolves package paths for the current deployment, mirroring
    /// `PackagePaths::ForCurrentDeployment`.
    pub fn for_current_deployment() -> Self {
        let executable = get_executable_directory_path();
        let data = get_data_directory_path();
        let widgets = data.join("widgets");
        Self {
            builtin: executable.join("widgets"),
            installed: widgets.join("installed"),
            development: widgets.join("dev"),
            staging: widgets.join("staging"),
            quarantine: widgets.join("quarantine"),
            migrations: widgets.join("migrations"),
            registry: widgets.join("packages.json"),
        }
    }
}


/// Severity of a validation issue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ValidationSeverity {
    Info,
    Warning,
    #[default]
    Error,
}

/// One validation issue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidationIssue {
    pub severity: ValidationSeverity,
    pub code: String,
    pub path: PathBuf,
    pub message: String,
}

/// Result of validating a package directory or archive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidationReport {
    pub issues: Vec<ValidationIssue>,
    pub total_bytes: u64,
    pub file_count: usize,
}

impl ValidationReport {
    /// Mirrors `ValidationReport::Ok`.
    pub fn ok(&self) -> bool {
        !self
            .issues
            .iter()
            .any(|issue| issue.severity == ValidationSeverity::Error)
    }

    /// Mirrors `ValidationReport::Add`.
    pub fn add(
        &mut self,
        severity: ValidationSeverity,
        code: impl Into<String>,
        path: PathBuf,
        message: impl Into<String>,
    ) {
        self.issues.push(ValidationIssue {
            severity,
            code: code.into(),
            path,
            message: message.into(),
        });
    }

    /// Mirrors `ValidationReport::ToJson`.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        out.push_str("{\"ok\":");
        out.push_str(if self.ok() { "true" } else { "false" });
        out.push_str(",\"fileCount\":");
        out.push_str(&self.file_count.to_string());
        out.push_str(",\"totalBytes\":");
        out.push_str(&self.total_bytes.to_string());
        out.push_str(",\"issues\":[");
        for (index, issue) in self.issues.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            let severity = match issue.severity {
                ValidationSeverity::Error => "error",
                ValidationSeverity::Warning => "warning",
                ValidationSeverity::Info => "info",
            };
            out.push_str("{\"severity\":\"");
            out.push_str(severity);
            out.push_str("\",\"code\":\"");
            out.push_str(&json_escape(&issue.code));
            out.push_str("\",\"path\":\"");
            out.push_str(&json_escape(&path_utf8(&issue.path)));
            out.push_str("\",\"message\":\"");
            out.push_str(&json_escape(&issue.message));
            out.push_str("\"}");
        }
        out.push_str("]}");
        out
    }
}

/// A materialized package archive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageArtifact {
    pub local_path: PathBuf,
    pub package_id: String,
    pub version: String,
    pub sha256: String,
}

/// Capability flags advertised by a package source or publisher.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProviderCapabilities {
    pub query: bool,
    pub details: bool,
    pub versions: bool,
    pub updates: bool,
    pub publishing: bool,
    pub progress: bool,
}

/// Query passed to package sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageQuery {
    pub text: String,
    pub locale: String,
    pub offset: usize,
    pub limit: usize,
}

impl Default for PackageQuery {
    fn default() -> Self {
        Self {
            text: String::new(),
            locale: "en".to_owned(),
            offset: 0,
            limit: 50,
        }
    }
}

/// Identifies one installed package version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageVersionRef {
    pub package_id: String,
    pub version: String,
}

/// Available update for an installed package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageUpdate {
    pub current: PackageVersionRef,
    pub available: PackageDetails,
}

/// Availability of a provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderStatus {
    pub available: bool,
    pub message: String,
}

/// Provider identifier, capabilities and status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageSourceInfo {
    pub provider_id: String,
    pub capabilities: ProviderCapabilities,
    pub status: ProviderStatus,
}

/// Publication request for a local catalog publisher.
#[derive(Default)]
pub struct PublishRequest {
    pub artifact: PackageArtifact,
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub change_notes: String,
    pub external_item_id: Option<String>,
    pub progress: Option<Box<dyn Fn(u64, u64) -> bool>>,
}


/// Result of a publication request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishResult {
    pub ok: bool,
    pub external_item_id: String,
    pub error: String,
}

/// A legacy loose `.lua` component pair.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyPackage {
    pub script_path: PathBuf,
    pub manifest_path: PathBuf,
    pub legacy_name: String,
}

/// Result of migrating one legacy loose component.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyMigrationResult {
    pub ok: bool,
    pub legacy_name: String,
    pub package_id: String,
    pub backup_directory: PathBuf,
    pub report: ValidationReport,
    pub error: String,
}

/// Result of importing legacy loose widget pairs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyLooseImportResult {
    pub ok: bool,
    pub copied_pairs: usize,
    pub error: String,
}

const BUNDLED_LEGACY_COMPONENTS: [(&str, &str, &str); 8] = [
    ("analog_clock.lua", "lua_widget.analog_clock.name", "64107f41-197a-426a-8f86-6eeb020f56b0"),
    ("digital_clock.lua", "lua_widget.digital_clock.name", "b731dc11-92fa-404b-abf7-34741cd25277"),
    ("media_control.lua", "lua_widget.media_control.name", "9ccc7bd1-2a5a-473a-9bf7-a7d9ed5605ef"),
    ("pomodoro.lua", "lua_widget.pomodoro.name", "3fbb18cd-7c46-4a9f-9fe3-3e2c19facb23"),
    ("quick_launcher.lua", "lua_widget.quick_launcher.name", "5b22d9ef-3802-48a3-8632-dcf9a3c41668"),
    ("rss_reader.lua", "lua_widget.rss_reader.name", "3a8b02f9-560c-49b9-9b22-bc4405d863ea"),
    ("sticky_note.lua", "lua_widget.sticky_note.name", "4664f034-3c7c-4469-9a82-44db90f68094"),
    ("system_monitor.lua", "lua_widget.system_monitor.name", "7d6803f2-63fd-428d-b947-6e07437ead2a"),
];

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &ch in value.as_bytes() {
        match ch {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            _ if ch < 0x20 => {
                out.push_str("\\u00");
                out.push(HEX[((ch >> 4) & 0x0f) as usize] as char);
                out.push(HEX[(ch & 0x0f) as usize] as char);
            }
            _ => out.push(ch as char),
        }
    }
    out
}

fn path_utf8(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn path_wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn read_file_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return None;
    }
    fs::read(path).ok()
}

fn read_file_text(path: &Path, max_bytes: u64) -> Option<String> {
    let bytes = read_file_bytes(path, max_bytes)?;
    String::from_utf8(bytes).ok()
}

fn atomic_write(target: &Path, data: &[u8], error: &mut String) -> bool {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(err) = fs::create_dir_all(parent) {
                *error = format!("cannot create parent directory: {err}");
                return false;
            }
        }
    }
    let mut temporary_os = target.as_os_str().to_os_string();
    temporary_os.push(".tmp");
    let temporary = PathBuf::from(temporary_os);
    {
        let mut file = match fs::File::create(&temporary) {
            Ok(file) => file,
            Err(_) => {
                *error = "cannot open temporary file".to_owned();
                return false;
            }
        };
        if file.write_all(data).is_err() || file.flush().is_err() {
            *error = "cannot write temporary file".to_owned();
            let _ = fs::remove_file(&temporary);
            return false;
        }
    }
    let from = path_wide(&temporary);
    let to = path_wide(target);
    let moved = unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved.is_err() {
        *error = format!(
            "cannot atomically replace file: {}",
            unsafe { windows::Win32::Foundation::GetLastError().0 }
        );
        let _ = fs::remove_file(&temporary);
        return false;
    }
    true
}

fn lower(value: &str) -> String {
    value.to_ascii_lowercase()
}

fn starts_with_path(child: &Path, root: &Path) -> bool {
    let mut child_components = child.components();
    for root_component in root.components() {
        let Some(child_component) = child_components.next() else {
            return false;
        };
        let left = child_component.as_os_str().to_string_lossy();
        let right = root_component.as_os_str().to_string_lossy();
        if !left.eq_ignore_ascii_case(&right) {
            return false;
        }
    }
    true
}

fn has_reparse_point(path: &Path) -> bool {
    let wide = path_wide(path);
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

/// Legacy `valueString`: strings pass through, booleans become `1`/`0`.
fn json_value_string(value: &JsonValue) -> String {
    if value.is_string() {
        return value.string.clone();
    }
    if value.is_boolean() {
        return if value.boolean { "1" } else { "0" }.to_owned();
    }
    if value.is_number() {
        return format!("{}", value.number);
    }
    String::new()
}

fn read_string(object: &JsonValue, name: &str, output: &mut String) -> bool {
    let Some(value) = object.find(name) else {
        return false;
    };
    if !value.is_string() {
        return false;
    }
    *output = value.string.clone();
    true
}

fn read_integer(object: &JsonValue, name: &str, output: &mut i32) -> bool {
    let Some(value) = object.find(name) else {
        return false;
    };
    if !value.is_number()
        || !value.number.is_finite()
        || value.number != value.number.floor()
        || value.number < f64::from(i32::MIN)
        || value.number > f64::from(i32::MAX)
    {
        return false;
    }
    *output = value.number as i32;
    true
}

fn read_string_array(object: &JsonValue, name: &str, valid: &mut bool) -> Vec<String> {
    let mut result = Vec::new();
    let Some(value) = object.find(name) else {
        return result;
    };
    if !value.is_array() {
        *valid = false;
        return result;
    }
    for item in &value.array {
        if !item.is_string() {
            *valid = false;
            continue;
        }
        result.push(item.string.clone());
    }
    result
}

fn read_size(root: &JsonValue, name: &str, columns: &mut i32, rows: &mut i32) {
    let Some(value) = root.find(name) else {
        return;
    };
    if !value.is_object() {
        return;
    }
    read_integer(value, "columns", columns);
    read_integer(value, "rows", rows);
}

fn append_string_map_json(out: &mut String, values: &HashMap<String, String>) {
    let mut sorted: Vec<(&String, &String)> = values.iter().collect();
    sorted.sort();
    for (index, (key, value)) in sorted.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push('"');
        out.push_str(&json_escape(key));
        out.push_str("\": \"");
        out.push_str(&json_escape(value));
        out.push('"');
    }
}

fn append_array_json(out: &mut String, values: &[String]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push('"');
        out.push_str(&json_escape(value));
        out.push('"');
    }
    out.push(']');
}

fn manifest_json(manifest: &PackageManifest) -> String {
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!("  \"schemaVersion\": {},\n", manifest.schema_version));
    out.push_str(&format!("  \"id\": \"{}\",\n", json_escape(&manifest.id)));
    out.push_str(&format!("  \"slug\": \"{}\",\n", json_escape(&manifest.slug)));
    out.push_str(&format!("  \"version\": \"{}\",\n", json_escape(&manifest.version)));
    out.push_str(&format!("  \"apiVersion\": {},\n", manifest.api_version));
    out.push_str(&format!("  \"dataVersion\": {},\n", manifest.data_version));
    out.push_str(&format!("  \"entry\": \"{}\",\n", json_escape(&manifest.entry)));
    out.push_str(&format!("  \"minHostVersion\": \"{}\",\n", json_escape(&manifest.min_host_version)));
    out.push_str(&format!("  \"name\": \"{}\",\n", json_escape(&manifest.name)));
    out.push_str(&format!("  \"description\": \"{}\",\n", json_escape(&manifest.description)));
    out.push_str(&format!("  \"author\": \"{}\",\n", json_escape(&manifest.author)));
    out.push_str(&format!("  \"license\": \"{}\",\n", json_escape(&manifest.license)));
    out.push_str(&format!("  \"preview\": \"{}\",\n", json_escape(&manifest.preview)));
    out.push_str("  \"previewData\": {\"storage\": {");
    append_string_map_json(&mut out, &manifest.preview_storage);
    out.push_str("}, \"storageKeys\": {");
    append_string_map_json(&mut out, &manifest.preview_storage_keys);
    out.push_str("}, \"introduction\": \"");
    out.push_str(&json_escape(&manifest.preview_introduction));
    out.push_str("\", \"introductionKey\": \"");
    out.push_str(&json_escape(&manifest.preview_introduction_key));
    out.push_str("\", \"variants\": [");
    for (index, variant) in manifest.preview_variants.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str("{\"id\": \"");
        out.push_str(&json_escape(&variant.id));
        out.push_str("\", \"title\": \"");
        out.push_str(&json_escape(&variant.title));
        out.push_str("\", \"titleKey\": \"");
        out.push_str(&json_escape(&variant.title_key));
        out.push_str("\", \"description\": \"");
        out.push_str(&json_escape(&variant.description));
        out.push_str("\", \"descriptionKey\": \"");
        out.push_str(&json_escape(&variant.description_key));
        out.push_str(&format!(
            "\", \"size\": {{\"columns\": {}, \"rows\": {}}}, \"storage\": {{",
            variant.columns, variant.rows
        ));
        append_string_map_json(&mut out, &variant.storage);
        out.push_str("}, \"storageKeys\": {");
        append_string_map_json(&mut out, &variant.storage_keys);
        out.push_str("}}");
    }
    out.push_str("]},\n");
    out.push_str(&format!(
        "  \"defaultSize\": {{\"columns\": {}, \"rows\": {}}},\n",
        manifest.default_columns, manifest.default_rows
    ));
    out.push_str(&format!(
        "  \"minSize\": {{\"columns\": {}, \"rows\": {}}},\n",
        manifest.min_columns, manifest.min_rows
    ));
    out.push_str(&format!(
        "  \"maxSize\": {{\"columns\": {}, \"rows\": {}}},\n",
        manifest.max_columns, manifest.max_rows
    ));
    out.push_str("  \"permissions\": ");
    append_array_json(&mut out, &manifest.permissions);
    out.push_str(",\n  \"networkDomains\": ");
    append_array_json(&mut out, &manifest.network_domains);
    out.push_str("\n}\n");
    out
}

fn timestamp() -> String {
    let time: SYSTEMTIME = unsafe { GetLocalTime() };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond,
        time.wMilliseconds
    )
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

fn write16(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn write32(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn read16(data: &[u8]) -> u16 {
    u16::from_le_bytes([data[0], data[1]])
}

fn read32(data: &[u8]) -> u32 {
    u32::from_le_bytes([data[0], data[1], data[2], data[3]])
}

struct ZipItem {
    path: String,
    data: Vec<u8>,
    crc: u32,
    offset: u32,
}

fn collect_regular_files(dir: &Path, output: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_regular_files(&path, output)?;
        } else if metadata.is_file() {
            output.push(path);
        }
    }
    Ok(())
}

fn write_store_zip(root: &Path, output: &Path, error: &mut String) -> bool {
    let mut files = Vec::new();
    if let Err(err) = collect_regular_files(root, &mut files) {
        *error = format!("cannot enumerate package: {err}");
        return false;
    }
    let mut items = Vec::new();
    for path in files {
        let relative = match path.strip_prefix(root) {
            Ok(relative) => relative,
            Err(_) => {
                *error = "cannot create archive-relative path".to_owned();
                return false;
            }
        };
        let name = path_utf8(relative);
        if name.is_empty() {
            *error = "cannot create archive-relative path".to_owned();
            return false;
        }
        let Some(data) = read_file_bytes(&path, K_MAX_EXTRACTED_BYTES) else {
            *error = format!("cannot read package file: {name}");
            return false;
        };
        let crc = crc32(&data);
        items.push(ZipItem {
            path: name,
            data,
            crc,
            offset: 0,
        });
    }
    items.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));

    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(err) = fs::create_dir_all(parent) {
                *error = format!("cannot create archive directory: {err}");
                return false;
            }
        }
    }
    let mut temporary_os = output.as_os_str().to_os_string();
    temporary_os.push(".tmp");
    let temporary = PathBuf::from(temporary_os);
    let mut bytes: Vec<u8> = Vec::new();
    for item in &mut items {
        if bytes.len() > u32::MAX as usize
            || item.data.len() > u32::MAX as usize
            || item.path.len() > u16::MAX as usize
        {
            *error = "package is too large for ZIP32".to_owned();
            return false;
        }
        item.offset = bytes.len() as u32;
        write32(&mut bytes, 0x0403_4b50);
        write16(&mut bytes, 20);
        write16(&mut bytes, 0x0800);
        write16(&mut bytes, 0);
        write16(&mut bytes, 0);
        write16(&mut bytes, 0);
        write32(&mut bytes, item.crc);
        write32(&mut bytes, item.data.len() as u32);
        write32(&mut bytes, item.data.len() as u32);
        write16(&mut bytes, item.path.len() as u16);
        write16(&mut bytes, 0);
        bytes.extend_from_slice(item.path.as_bytes());
        bytes.extend_from_slice(&item.data);
    }
    if bytes.len() > u32::MAX as usize {
        *error = "package is too large for ZIP32".to_owned();
        return false;
    }
    let central_offset = bytes.len() as u32;
    for item in &items {
        write32(&mut bytes, 0x0201_4b50);
        write16(&mut bytes, 20);
        write16(&mut bytes, 20);
        write16(&mut bytes, 0x0800);
        write16(&mut bytes, 0);
        write16(&mut bytes, 0);
        write16(&mut bytes, 0);
        write32(&mut bytes, item.crc);
        write32(&mut bytes, item.data.len() as u32);
        write32(&mut bytes, item.data.len() as u32);
        write16(&mut bytes, item.path.len() as u16);
        write16(&mut bytes, 0);
        write16(&mut bytes, 0);
        write16(&mut bytes, 0);
        write16(&mut bytes, 0);
        write32(&mut bytes, 0);
        write32(&mut bytes, item.offset);
        bytes.extend_from_slice(item.path.as_bytes());
    }
    if bytes.len() > u32::MAX as usize || items.len() > u16::MAX as usize {
        *error = "package is too large for ZIP32".to_owned();
        return false;
    }
    let central_size = bytes.len() as u32 - central_offset;
    write32(&mut bytes, 0x0605_4b50);
    write16(&mut bytes, 0);
    write16(&mut bytes, 0);
    write16(&mut bytes, items.len() as u16);
    write16(&mut bytes, items.len() as u16);
    write32(&mut bytes, central_size);
    write32(&mut bytes, central_offset);
    write16(&mut bytes, 0);
    if fs::write(&temporary, &bytes).is_err() {
        *error = "cannot create archive".to_owned();
        let _ = fs::remove_file(&temporary);
        return false;
    }
    let from = path_wide(&temporary);
    let to = path_wide(output);
    let moved = unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved.is_err() {
        *error = "cannot atomically publish archive".to_owned();
        let _ = fs::remove_file(&temporary);
        return false;
    }
    true
}

fn is_known_permission(permission: &str) -> bool {
    matches!(
        permission,
        "calendar.read"
            | "calendar.write"
            | "desktop.action"
            | "desktop.read"
            | "everything.search"
            | "media.action"
            | "media.read"
            | "network.http"
            | "system.read"
            | "ui.contextMenu"
            | "ui.input"
            | "ui.notify"
    )
}

fn is_explicit_dns_name(domain: &str) -> bool {
    if domain.is_empty()
        || domain.len() > 253
        || domain != lower(domain)
        || !domain.contains('.')
    {
        return false;
    }
    let mut has_letter = false;
    let mut begin = 0;
    while begin < domain.len() {
        let end = domain[begin..].find('.').map(|idx| begin + idx);
        let label = &domain[begin..end.unwrap_or(domain.len())];
        if label.is_empty()
            || label.len() > 63
            || !label.as_bytes()[0].is_ascii_alphanumeric()
            || !label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
        {
            return false;
        }
        for &ch in label.as_bytes() {
            if ch.is_ascii_alphabetic() {
                has_letter = true;
            }
            if !(ch.is_ascii_alphanumeric() || ch == b'-') {
                return false;
            }
        }
        match end {
            Some(index) => begin = index + 1,
            None => break,
        }
    }
    has_letter
}

fn is_bcp47_tag(locale: &str) -> bool {
    if locale.len() < 2 || locale.len() > 63 {
        return false;
    }
    let mut begin = 0;
    let mut part = 0;
    while begin < locale.len() {
        let end = locale[begin..].find('-').map(|idx| begin + idx);
        let value = &locale[begin..end.unwrap_or(locale.len())];
        if value.is_empty() || value.len() > 8 {
            return false;
        }
        if part == 0 {
            if value.len() < 2 || !value.bytes().all(|ch| ch.is_ascii_alphabetic()) {
                return false;
            }
        } else if !value.bytes().all(|ch| ch.is_ascii_alphanumeric()) {
            return false;
        }
        part += 1;
        match end {
            Some(index) => begin = index + 1,
            None => break,
        }
    }
    true
}

fn localized_manifest(mut manifest: PackageManifest, requested_locale: &str) -> PackageManifest {
    if requested_locale.is_empty() || manifest.locales.is_empty() {
        return manifest;
    }
    let mut available: Vec<String> = manifest.locales.keys().cloned().collect();
    available.sort();
    let selected_locale =
        crate::language_fallback::resolve_best_language(&available, requested_locale);
    if selected_locale.is_empty() {
        return manifest;
    }
    let Some(selected) = manifest.locales.get(&selected_locale).cloned() else {
        return manifest;
    };
    if !selected.title.is_empty() {
        manifest.name = selected.title;
    }
    if !selected.description.is_empty() {
        manifest.description = selected.description;
    }
    let translate = |strings: &HashMap<String, String>, key: &str, value: &mut String| {
        if key.is_empty() {
            return;
        }
        if let Some(found) = strings.get(key) {
            *value = found.clone();
        }
    };
    translate(
        &selected.strings,
        &manifest.preview_introduction_key.clone(),
        &mut manifest.preview_introduction,
    );
    let storage_keys: Vec<(String, String)> = manifest
        .preview_storage_keys
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (storage_key, localization_key) in storage_keys {
        if let Some(value) = manifest.preview_storage.get_mut(&storage_key) {
            translate(&selected.strings, &localization_key, value);
        }
    }
    for variant in &mut manifest.preview_variants {
        let title_key = variant.title_key.clone();
        translate(&selected.strings, &title_key, &mut variant.title);
        let description_key = variant.description_key.clone();
        translate(
            &selected.strings,
            &description_key,
            &mut variant.description,
        );
        let storage_keys: Vec<(String, String)> = variant
            .storage_keys
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (storage_key, localization_key) in storage_keys {
            if let Some(value) = variant.storage.get_mut(&storage_key) {
                translate(&selected.strings, &localization_key, value);
            }
        }
    }
    manifest
}

pub fn localize_package_manifest(
    manifest: PackageManifest,
    requested_locale: &str,
) -> PackageManifest {
    localized_manifest(manifest, requested_locale)
}

pub(crate) fn query_matches(manifest: &PackageManifest, query: &PackageQuery) -> bool {
    let needle = lower(&query.text);
    if needle.is_empty() {
        return true;
    }
    lower(&manifest.name).contains(&needle)
        || lower(&manifest.slug).contains(&needle)
        || lower(&manifest.description).contains(&needle)
}

fn split_identifiers(value: &str) -> Vec<&str> {
    value.split('.').collect()
}

fn compare_numeric_identifier(left: &str, right: &str) -> i32 {
    if left.len() != right.len() {
        return if left.len() < right.len() { -1 } else { 1 };
    }
    if left == right {
        return 0;
    }
    if left < right { -1 } else { 1 }
}

fn is_numeric_identifier(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|ch| ch.is_ascii_digit())
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|ch| ch.is_ascii_hexdigit())
}

pub fn is_newer_semver(candidate: &str, current: &str) -> bool {
    let candidate = candidate.split('+').next().unwrap_or("");
    let current = current.split('+').next().unwrap_or("");
    let candidate_has_pre = candidate.contains('-');
    let current_has_pre = current.contains('-');
    let candidate_core = split_identifiers(candidate.split('-').next().unwrap_or(""));
    let current_core = split_identifiers(current.split('-').next().unwrap_or(""));
    for index in 0..3 {
        let comparison = compare_numeric_identifier(
            candidate_core.get(index).copied().unwrap_or(""),
            current_core.get(index).copied().unwrap_or(""),
        );
        if comparison != 0 {
            return comparison > 0;
        }
    }
    if candidate_has_pre != current_has_pre {
        return !candidate_has_pre;
    }
    if !candidate_has_pre {
        return false;
    }
    let candidate_pre = split_identifiers(candidate.split_once('-').map(|x| x.1).unwrap_or(""));
    let current_pre = split_identifiers(current.split_once('-').map(|x| x.1).unwrap_or(""));
    let count = candidate_pre.len().min(current_pre.len());
    for index in 0..count {
        if candidate_pre[index] == current_pre[index] {
            continue;
        }
        let candidate_numeric = is_numeric_identifier(candidate_pre[index]);
        let current_numeric = is_numeric_identifier(current_pre[index]);
        if candidate_numeric != current_numeric {
            return !candidate_numeric;
        }
        if candidate_numeric {
            return compare_numeric_identifier(candidate_pre[index], current_pre[index]) > 0;
        }
        return candidate_pre[index] > current_pre[index];
    }
    candidate_pre.len() > current_pre.len()
}

fn find_available_updates(
    entries: &[PackageDetails],
    installed: &[PackageVersionRef],
) -> Vec<PackageUpdate> {
    let mut updates = Vec::new();
    for current in installed {
        let mut newest: Option<&PackageDetails> = None;
        for entry in entries {
            if entry.manifest.id != current.package_id
                || !is_newer_semver(&entry.manifest.version, &current.version)
            {
                continue;
            }
            if newest.is_none_or(|found| {
                is_newer_semver(&entry.manifest.version, &found.manifest.version)
            }) {
                newest = Some(entry);
            }
        }
        if let Some(found) = newest {
            updates.push(PackageUpdate {
                current: current.clone(),
                available: found.clone(),
            });
        }
    }
    updates
}

fn copy_artifact_with_progress(
    source: &Path,
    target: &Path,
    progress: Option<&dyn Fn(u64, u64) -> bool>,
    error: &mut String,
) -> bool {
    let total = match fs::metadata(source) {
        Ok(metadata) if metadata.len() <= K_MAX_ARCHIVE_BYTES => metadata.len(),
        _ => {
            *error = "artifact is missing or exceeds 20 MiB".to_owned();
            return false;
        }
    };
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(err) = fs::create_dir_all(parent) {
                *error = format!("cannot create catalog package directory: {err}");
                return false;
            }
        }
    }
    let mut temporary_os = target.as_os_str().to_os_string();
    temporary_os.push(".uploading");
    let temporary = PathBuf::from(temporary_os);
    let mut input = match fs::File::open(source) {
        Ok(file) => file,
        Err(_) => {
            *error = "cannot open artifact copy streams".to_owned();
            return false;
        }
    };
    let mut output = match fs::File::create(&temporary) {
        Ok(file) => file,
        Err(_) => {
            *error = "cannot open artifact copy streams".to_owned();
            return false;
        }
    };
    let report_progress = |complete: u64| -> bool {
        match progress {
            Some(callback) => callback(complete, total),
            None => true,
        }
    };
    if !report_progress(0) {
        *error = "publication cancelled".to_owned();
        drop(output);
        let _ = fs::remove_file(&temporary);
        return false;
    }
    use std::io::Read;
    let mut buffer = [0u8; 64 * 1024];
    let mut complete: u64 = 0;
    loop {
        let count = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(_) => {
                *error = "cannot finish catalog artifact copy".to_owned();
                drop(output);
                let _ = fs::remove_file(&temporary);
                return false;
            }
        };
        if output.write_all(&buffer[..count]).is_err() {
            *error = "cannot copy catalog artifact".to_owned();
            drop(output);
            let _ = fs::remove_file(&temporary);
            return false;
        }
        complete += count as u64;
        if !report_progress(complete) {
            *error = "publication cancelled".to_owned();
            drop(output);
            let _ = fs::remove_file(&temporary);
            return false;
        }
    }
    if output.flush().is_err() {
        *error = "cannot finish catalog artifact copy".to_owned();
        drop(output);
        let _ = fs::remove_file(&temporary);
        return false;
    }
    drop(output);
    let from = path_wide(&temporary);
    let to = path_wide(target);
    if unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .is_err()
    {
        *error = "cannot atomically publish catalog artifact".to_owned();
        let _ = fs::remove_file(&temporary);
        return false;
    }
    true
}

fn matches_expected_manifest(
    actual: &PackageManifest,
    expected: &PackageManifest,
    error: &mut String,
) -> bool {
    if actual.id != expected.id {
        *error = "package identity does not match the source metadata".to_owned();
        return false;
    }
    if actual.version != expected.version {
        *error = "package version does not match the source metadata".to_owned();
        return false;
    }
    let actual_permissions: HashSet<&str> = actual.permissions.iter().map(String::as_str).collect();
    let expected_permissions: HashSet<&str> =
        expected.permissions.iter().map(String::as_str).collect();
    if actual_permissions != expected_permissions {
        *error = "package permissions do not match the source metadata".to_owned();
        return false;
    }
    let actual_domains: HashSet<&str> = actual.network_domains.iter().map(String::as_str).collect();
    let expected_domains: HashSet<&str> =
        expected.network_domains.iter().map(String::as_str).collect();
    if actual_domains != expected_domains {
        *error = "package network domains do not match the source metadata".to_owned();
        return false;
    }
    true
}

/// Mirrors `ImportLegacyLooseWidgetPairs`.
pub fn import_legacy_loose_widget_pairs(
    source_widgets: &Path,
    destination_widgets: &Path,
) -> LegacyLooseImportResult {
    let mut result = LegacyLooseImportResult::default();
    if !source_widgets.exists() {
        result.ok = true;
        return result;
    }
    if !source_widgets.is_dir() || has_reparse_point(source_widgets) {
        result.error = "legacy component source is not a safe directory".to_owned();
        return result;
    }
    let mut pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    let entries = match fs::read_dir(source_widgets) {
        Ok(entries) => entries,
        Err(err) => {
            result.error = format!("cannot enumerate legacy component directory: {err}");
            return result;
        }
    };
    for entry in entries {
        let Ok(entry) = entry else {
            result.error = "cannot enumerate legacy component directory".to_owned();
            return result;
        };
        let script = entry.path();
        let extension = script
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if extension != "lua" {
            continue;
        }
        let metadata = match fs::symlink_metadata(&script) {
            Ok(metadata) => metadata,
            Err(_) => break,
        };
        if !metadata.is_file() || has_reparse_point(&script) {
            result.error = format!(
                "legacy component script is not a safe file: {}",
                path_utf8(&script)
            );
            return result;
        }
        let Some(stem) = script.file_stem() else {
            continue;
        };
        let manifest = script
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join(format!("{}.widget.json", stem.to_string_lossy()));
        let manifest_meta = match fs::symlink_metadata(&manifest) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if !manifest_meta.is_file() || has_reparse_point(&manifest) {
            result.error = format!(
                "legacy component manifest is not a safe file: {}",
                path_utf8(&manifest)
            );
            return result;
        }
        pairs.push((script, manifest));
    }
    if pairs.is_empty() {
        result.ok = true;
        return result;
    }
    if let Err(err) = fs::create_dir_all(destination_widgets) {
        result.error = format!("cannot create legacy component destination: {err}");
        return result;
    }
    for (script, manifest) in pairs {
        let script_name = script.file_name().unwrap_or_else(|| std::ffi::OsStr::new(""));
        let manifest_name = manifest.file_name().unwrap_or_else(|| std::ffi::OsStr::new(""));
        if let Err(err) = fs::copy(&script, destination_widgets.join(script_name)) {
            result.error = format!(
                "cannot copy legacy component pair: {}: {err}",
                path_utf8(Path::new(script_name))
            );
            return result;
        }
        if let Err(err) = fs::copy(&manifest, destination_widgets.join(manifest_name)) {
            result.error = format!(
                "cannot copy legacy component pair: {}: {err}",
                path_utf8(Path::new(script_name))
            );
            return result;
        }
        result.copied_pairs += 1;
    }
    result.ok = true;
    result
}

/// Mirrors `WidgetPackageValidator`.
#[derive(Debug, Clone, Default)]
pub struct WidgetPackageValidator;

impl WidgetPackageValidator {
    pub fn new() -> Self {
        Self
    }

    pub fn is_uuid(value: &str) -> bool {
        if value.len() != 36 {
            return false;
        }
        for (index, ch) in value.bytes().enumerate() {
            if matches!(index, 8 | 13 | 18 | 23) {
                if ch != b'-' {
                    return false;
                }
            } else if !ch.is_ascii_hexdigit() {
                return false;
            }
        }
        true
    }

    pub fn is_semver(value: &str) -> bool {
        if value.is_empty() || value.len() > 128 {
            return false;
        }
        let plus = value.find('+');
        if let Some(plus_index) = plus {
            if value[plus_index + 1..].contains('+') {
                return false;
            }
        }
        let dash = value.find('-');
        if let (Some(dash_index), Some(plus_index)) = (dash, plus) {
            if dash_index > plus_index {
                return false;
            }
        }
        let core_end = match (plus, dash) {
            (Some(plus_index), Some(dash_index)) => plus_index.min(dash_index),
            (Some(plus_index), None) => plus_index,
            (None, Some(dash_index)) => dash_index,
            (None, None) => value.len(),
        };
        let numeric_identifier = |identifier: &str| {
            if identifier.is_empty() || (identifier.len() > 1 && identifier.starts_with('0')) {
                return false;
            }
            identifier.bytes().all(|ch| ch.is_ascii_digit())
        };
        let mut start = 0usize;
        for component in 0..3 {
            let end = if component == 2 {
                core_end
            } else {
                match value[start..].find('.') {
                    Some(offset) => start + offset,
                    None => return false,
                }
            };
            if end > core_end || !numeric_identifier(&value[start..end]) {
                return false;
            }
            start = end.wrapping_add(1);
        }
        if start != core_end.wrapping_add(1) {
            return false;
        }
        let valid_suffix = |begin: usize, end: usize, enforce_leading_zero: bool| {
            if begin >= end {
                return false;
            }
            let mut cursor = begin;
            while cursor < end {
                let dot = value[cursor..end].find('.').map(|offset| cursor + offset);
                let identifier_end = dot.unwrap_or(end);
                let identifier = &value[cursor..identifier_end];
                if identifier.is_empty()
                    || !identifier
                        .bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
                {
                    return false;
                }
                let numeric = identifier.bytes().all(|ch| ch.is_ascii_digit());
                if enforce_leading_zero
                    && numeric
                    && identifier.len() > 1
                    && identifier.starts_with('0')
                {
                    return false;
                }
                cursor = identifier_end.wrapping_add(1);
            }
            true
        };
        if let Some(dash_index) = dash {
            if !valid_suffix(dash_index + 1, plus.unwrap_or(value.len()), true) {
                return false;
            }
        }
        if let Some(plus_index) = plus {
            if !valid_suffix(plus_index + 1, value.len(), false) {
                return false;
            }
        }
        true
    }

    pub fn is_newer_semver(candidate: &str, current: &str) -> bool {
        if !Self::is_semver(candidate) || !Self::is_semver(current) {
            return false;
        }
        is_newer_semver(candidate, current)
    }

    pub fn is_safe_relative_path(path: &Path) -> bool {
        if path.as_os_str().is_empty() || path.is_absolute() || path.has_root() {
            return false;
        }
        for component in path.components() {
            match component {
                Component::Normal(part) if !part.is_empty() => {}
                _ => return false,
            }
        }
        true
    }
}

fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

fn weakly_canonical(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return strip_verbatim_prefix(canonical);
    }
    let mut missing = Vec::new();
    let mut current = path.to_path_buf();
    while !current.as_os_str().is_empty() {
        if let Ok(canonical) = fs::canonicalize(&current) {
            let mut result = strip_verbatim_prefix(canonical);
            for part in missing.iter().rev() {
                result.push(part);
            }
            return result;
        }
        match current.file_name() {
            Some(name) => {
                missing.push(OsString::from(name));
                current.pop();
            }
            None => break,
        }
    }
    path.to_path_buf()
}

impl WidgetPackageValidator {
    pub fn read_manifest(
        &self,
        manifest_path: &Path,
        manifest: &mut PackageManifest,
        report: &mut ValidationReport,
    ) -> bool {
        let text = match read_file_text(manifest_path, 1024 * 1024) {
            Some(text) => text,
            None => {
                report.add(
                    ValidationSeverity::Error,
                    "manifest.read",
                    manifest_path.to_path_buf(),
                    "widget.json is missing, too large, or unreadable",
                );
                return false;
            }
        };
        let root = match parse_json(&text) {
            Ok(root) if root.is_object() => root,
            Ok(_) => {
                report.add(
                    ValidationSeverity::Error,
                    "manifest.json",
                    manifest_path.to_path_buf(),
                    "invalid JSON: ",
                );
                return false;
            }
            Err(parse_error) => {
                report.add(
                    ValidationSeverity::Error,
                    "manifest.json",
                    manifest_path.to_path_buf(),
                    format!("invalid JSON: {parse_error}"),
                );
                return false;
            }
        };

        *manifest = PackageManifest::default();
        manifest.schema_version = 0;
        manifest.api_version = 0;
        read_integer(&root, "schemaVersion", &mut manifest.schema_version);
        read_string(&root, "id", &mut manifest.id);
        read_string(&root, "slug", &mut manifest.slug);
        read_string(&root, "version", &mut manifest.version);
        read_integer(&root, "apiVersion", &mut manifest.api_version);
        read_integer(&root, "dataVersion", &mut manifest.data_version);
        read_string(&root, "entry", &mut manifest.entry);
        read_string(&root, "minHostVersion", &mut manifest.min_host_version);
        read_string(&root, "name", &mut manifest.name);
        read_string(&root, "nameKey", &mut manifest.name_key);
        read_string(&root, "description", &mut manifest.description);
        read_string(&root, "descriptionKey", &mut manifest.description_key);
        if !read_string(&root, "author", &mut manifest.author) {
            read_string(&root, "publisher", &mut manifest.author);
        }
        read_string(&root, "license", &mut manifest.license);
        read_string(&root, "preview", &mut manifest.preview);
        if let Some(preview_data) = root.find("previewData") {
            if !preview_data.is_object() {
                report.add(
                    ValidationSeverity::Error,
                    "manifest.previewData",
                    manifest_path.to_path_buf(),
                    "previewData must be an object",
                );
            } else {
                read_string(
                    preview_data,
                    "introduction",
                    &mut manifest.preview_introduction,
                );
                read_string(
                    preview_data,
                    "introductionKey",
                    &mut manifest.preview_introduction_key,
                );
                let read_preview_storage = |storage: Option<&JsonValue>,
                                            output: &mut HashMap<String, String>,
                                            report: &mut ValidationReport,
                                            path: &str| {
                    let Some(storage) = storage else {
                        return;
                    };
                    if !storage.is_object() {
                        report.add(
                            ValidationSeverity::Error,
                            "manifest.previewStorage",
                            manifest_path.to_path_buf(),
                            format!("{path} must be an object"),
                        );
                        return;
                    }
                    let mut total_preview_bytes: usize = 0;
                    for (key, value) in &storage.object {
                        let serialized = if value.is_string() {
                            value.string.clone()
                        } else if value.is_boolean() {
                            if value.boolean { "true" } else { "false" }.to_owned()
                        } else if value.is_number() {
                            format!("{}", value.number)
                        } else {
                            report.add(
                                ValidationSeverity::Error,
                                "manifest.previewStorageValue",
                                manifest_path.to_path_buf(),
                                format!(
                                    "{path} values must be strings, numbers, or booleans"
                                ),
                            );
                            continue;
                        };
                        total_preview_bytes += key.len() + serialized.len();
                        if key.is_empty() || key.len() > 128 || serialized.len() > 16 * 1024 {
                            report.add(
                                ValidationSeverity::Error,
                                "manifest.previewStorageSize",
                                manifest_path.to_path_buf(),
                                format!("{path} keys or values exceed their size limit"),
                            );
                            continue;
                        }
                        output.insert(key.clone(), serialized);
                    }
                    if output.len() > 64 || total_preview_bytes > 64 * 1024 {
                        report.add(
                            ValidationSeverity::Error,
                            "manifest.previewStorageQuota",
                            manifest_path.to_path_buf(),
                            format!("{path} exceeds the 64-entry or 64-KiB limit"),
                        );
                    }
                };
                let read_preview_storage_keys = |storage_keys: Option<&JsonValue>,
                                                 storage: &HashMap<String, String>,
                                                 output: &mut HashMap<String, String>,
                                                 report: &mut ValidationReport,
                                                 path: &str| {
                    let Some(storage_keys) = storage_keys else {
                        return;
                    };
                    if !storage_keys.is_object() {
                        report.add(
                            ValidationSeverity::Error,
                            "manifest.previewStorageKeys",
                            manifest_path.to_path_buf(),
                            format!("{path} must be an object"),
                        );
                        return;
                    }
                    for (storage_key, value) in &storage_keys.object {
                        if storage_key.is_empty()
                            || storage_key.len() > 128
                            || !value.is_string()
                            || value.string.is_empty()
                            || value.string.len() > 256
                        {
                            report.add(
                                ValidationSeverity::Error,
                                "manifest.previewStorageKey",
                                manifest_path.to_path_buf(),
                                format!(
                                    "{path} must map valid preview storage names to non-empty localization keys"
                                ),
                            );
                            continue;
                        }
                        if !storage.contains_key(storage_key) {
                            report.add(
                                ValidationSeverity::Error,
                                "manifest.previewStorageFallback",
                                manifest_path.to_path_buf(),
                                format!(
                                    "{path} references a storage name without an English fallback value: {storage_key}"
                                ),
                            );
                            continue;
                        }
                        output.insert(storage_key.clone(), value.string.clone());
                    }
                    if output.len() > 64 {
                        report.add(
                            ValidationSeverity::Error,
                            "manifest.previewStorageKeysQuota",
                            manifest_path.to_path_buf(),
                            format!("{path} supports at most 64 entries"),
                        );
                    }
                };
                read_preview_storage(
                    preview_data.find("storage"),
                    &mut manifest.preview_storage,
                    report,
                    "previewData.storage",
                );
                let preview_storage_snapshot = manifest.preview_storage.clone();
                read_preview_storage_keys(
                    preview_data.find("storageKeys"),
                    &preview_storage_snapshot,
                    &mut manifest.preview_storage_keys,
                    report,
                    "previewData.storageKeys",
                );

                if let Some(variants) = preview_data.find("variants") {
                    if !variants.is_array() {
                        report.add(
                            ValidationSeverity::Error,
                            "manifest.previewVariants",
                            manifest_path.to_path_buf(),
                            "previewData.variants must be an array",
                        );
                    } else {
                        if variants.array.len() > 4 {
                            report.add(
                                ValidationSeverity::Error,
                                "manifest.previewVariantsQuota",
                                manifest_path.to_path_buf(),
                                "previewData.variants supports at most four entries",
                            );
                        }
                        let mut ids: HashSet<String> = HashSet::new();
                        for value in &variants.array {
                            if !value.is_object() {
                                report.add(
                                    ValidationSeverity::Error,
                                    "manifest.previewVariant",
                                    manifest_path.to_path_buf(),
                                    "each preview variant must be an object",
                                );
                                continue;
                            }
                            let mut variant = PreviewVariant::default();
                            read_string(value, "id", &mut variant.id);
                            read_string(value, "title", &mut variant.title);
                            read_string(value, "titleKey", &mut variant.title_key);
                            read_string(value, "description", &mut variant.description);
                            read_string(
                                value,
                                "descriptionKey",
                                &mut variant.description_key,
                            );
                            read_size(value, "size", &mut variant.columns, &mut variant.rows);
                            if variant.id.is_empty()
                                || variant.id.len() > 64
                                || !variant.id.bytes().all(|ch| {
                                    ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_'
                                })
                                || !ids.insert(variant.id.clone())
                            {
                                report.add(
                                    ValidationSeverity::Error,
                                    "manifest.previewVariantId",
                                    manifest_path.to_path_buf(),
                                    "preview variant ids must be unique and contain only letters, digits, '-' or '_'",
                                );
                            }
                            read_preview_storage(
                                value.find("storage"),
                                &mut variant.storage,
                                report,
                                "previewData.variants[].storage",
                            );
                            let variant_storage_snapshot = variant.storage.clone();
                            read_preview_storage_keys(
                                value.find("storageKeys"),
                                &variant_storage_snapshot,
                                &mut variant.storage_keys,
                                report,
                                "previewData.variants[].storageKeys",
                            );
                            if manifest.preview_variants.len() < 4 {
                                manifest.preview_variants.push(variant);
                            }
                        }
                    }
                }
            }
        }
        read_integer(
            &root,
            "refreshIntervalMs",
            &mut manifest.refresh_interval_ms,
        );
        if let Some(settings) = root.find("settings") {
            if settings.is_array() {
                for object in &settings.array {
                    if !object.is_object() {
                        continue;
                    }
                    let mut setting = ManifestSetting::default();
                    read_string(object, "key", &mut setting.key);
                    read_string(object, "label", &mut setting.label);
                    read_string(object, "type", &mut setting.setting_type);
                    if let Some(default_value) = object.find("default") {
                        setting.default_value = json_value_string(default_value);
                    }
                    if let Some(value) = object.find("min") {
                        if value.is_number() {
                            setting.min_value = value.number;
                        }
                    }
                    if let Some(value) = object.find("max") {
                        if value.is_number() {
                            setting.max_value = value.number;
                        }
                    }
                    if let Some(options) = object.find("options") {
                        if options.is_array() {
                            for option in &options.array {
                                if option.is_string() {
                                    setting.options.push(option.string.clone());
                                }
                            }
                        }
                    }
                    if !setting.key.is_empty() && !setting.label.is_empty() {
                        if setting.setting_type.is_empty() {
                            setting.setting_type = "text".to_owned();
                        }
                        if !is_host_structure_setting_key(&setting.key)
                            && !is_host_appearance_setting_key(&setting.key)
                        {
                            manifest.settings.push(setting);
                        }
                    }
                }
            }
        }
        if let Some(presets) = root.find("presets") {
            if presets.is_array() {
                for object in &presets.array {
                    if !object.is_object() {
                        continue;
                    }
                    let mut preset = ManifestSettingPreset::default();
                    read_string(object, "id", &mut preset.id);
                    read_string(object, "label", &mut preset.label);
                    if preset.label.is_empty() {
                        read_string(object, "name", &mut preset.label);
                    }
                    if let Some(value) = object.find("default") {
                        if value.is_boolean() {
                            preset.is_default = value.boolean;
                        }
                    }
                    if let Some(values) = object.find("values") {
                        if values.is_object() {
                            for (key, value) in &values.object {
                                if !is_host_structure_setting_key(key) {
                                    preset.values.insert(key.clone(), json_value_string(value));
                                }
                            }
                        }
                    }
                    if !preset.id.is_empty()
                        && !preset.label.is_empty()
                        && !preset.values.is_empty()
                    {
                        manifest.presets.push(preset);
                    }
                }
            }
        }
        read_size(
            &root,
            "defaultSize",
            &mut manifest.default_columns,
            &mut manifest.default_rows,
        );
        read_size(
            &root,
            "minSize",
            &mut manifest.min_columns,
            &mut manifest.min_rows,
        );
        read_size(
            &root,
            "maxSize",
            &mut manifest.max_columns,
            &mut manifest.max_rows,
        );
        let mut arrays_valid = true;
        manifest.permissions = read_string_array(&root, "permissions", &mut arrays_valid);
        manifest.network_domains =
            read_string_array(&root, "networkDomains", &mut arrays_valid);

        if let Some(locales) = root.find("locales") {
            if locales.is_object() {
                for (locale, values) in &locales.object {
                    if !is_bcp47_tag(locale) {
                        report.add(
                            ValidationSeverity::Error,
                            "manifest.locale",
                            manifest_path.to_path_buf(),
                            format!("invalid BCP-47 locale tag: {locale}"),
                        );
                        continue;
                    }
                    if !values.is_object() {
                        report.add(
                            ValidationSeverity::Error,
                            "manifest.locale",
                            manifest_path.to_path_buf(),
                            format!("locale values must be an object: {locale}"),
                        );
                        continue;
                    }
                    let mut locale_values_valid = true;
                    for (key, value) in &values.object {
                        if key.is_empty() || !value.is_string() {
                            locale_values_valid = false;
                        }
                    }
                    if !locale_values_valid {
                        report.add(
                            ValidationSeverity::Error,
                            "manifest.locale",
                            manifest_path.to_path_buf(),
                            format!(
                                "locale entries must contain string translations: {locale}"
                            ),
                        );
                        continue;
                    }
                    let mut localized = LocalizedMetadata::default();
                    for (key, value) in &values.object {
                        localized.strings.insert(key.clone(), value.string.clone());
                    }
                    read_string(values, "name", &mut localized.title);
                    if localized.title.is_empty() {
                        read_string(values, "title", &mut localized.title);
                    }
                    read_string(values, "description", &mut localized.description);
                    if localized.title.is_empty() && !manifest.name_key.is_empty() {
                        read_string(values, &manifest.name_key, &mut localized.title);
                    }
                    if localized.description.is_empty()
                        && !manifest.description_key.is_empty()
                    {
                        read_string(
                            values,
                            &manifest.description_key,
                            &mut localized.description,
                        );
                    }
                    manifest.locales.insert(locale.clone(), localized);
                }
            }
        }
        if manifest.schema_version != K_PACKAGE_SCHEMA_VERSION {
            report.add(
                ValidationSeverity::Error,
                "manifest.schemaVersion",
                manifest_path.to_path_buf(),
                "schemaVersion must be 1",
            );
        }
        if !Self::is_uuid(&manifest.id) {
            report.add(
                ValidationSeverity::Error,
                "manifest.id",
                manifest_path.to_path_buf(),
                "id must be an immutable UUID",
            );
        }
        if manifest.slug.is_empty()
            || manifest
                .slug
                .bytes()
                .any(|ch| !(ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-'))
        {
            report.add(
                ValidationSeverity::Error,
                "manifest.slug",
                manifest_path.to_path_buf(),
                "slug must contain lowercase letters, digits, and hyphens only",
            );
        }
        if !Self::is_semver(&manifest.version) {
            report.add(
                ValidationSeverity::Error,
                "manifest.version",
                manifest_path.to_path_buf(),
                "version must be SemVer",
            );
        }
        if manifest.api_version != K_HOST_API_VERSION {
            report.add(
                ValidationSeverity::Error,
                "manifest.apiVersion",
                manifest_path.to_path_buf(),
                "apiVersion is not supported by this host",
            );
        }
        if manifest.data_version < 1 {
            report.add(
                ValidationSeverity::Error,
                "manifest.dataVersion",
                manifest_path.to_path_buf(),
                "dataVersion must be a positive integer",
            );
        }
        let entry_path = PathBuf::from(&manifest.entry);
        if !Self::is_safe_relative_path(&entry_path)
            || entry_path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default()
                != "lua"
        {
            report.add(
                ValidationSeverity::Error,
                "manifest.entry",
                manifest_path.to_path_buf(),
                "entry must be a package-relative .lua path",
            );
        }
        if manifest.name.is_empty() {
            report.add(
                ValidationSeverity::Error,
                "manifest.name",
                manifest_path.to_path_buf(),
                "an English fallback name is required",
            );
        }
        if manifest.description.is_empty() {
            report.add(
                ValidationSeverity::Warning,
                "manifest.description",
                manifest_path.to_path_buf(),
                "an English fallback description is recommended",
            );
        }
        if manifest.license.is_empty() {
            report.add(
                ValidationSeverity::Warning,
                "manifest.license",
                manifest_path.to_path_buf(),
                "a license identifier is recommended",
            );
        }
        let min_columns = manifest.min_columns;
        let min_rows = manifest.min_rows;
        let max_columns = manifest.max_columns;
        let max_rows = manifest.max_rows;
        let default_columns = manifest.default_columns;
        let default_rows = manifest.default_rows;
        for variant in &mut manifest.preview_variants {
            if variant.columns == 0 {
                variant.columns = default_columns;
            }
            if variant.rows == 0 {
                variant.rows = default_rows;
            }
            if variant.columns < min_columns
                || variant.rows < min_rows
                || (max_columns > 0 && variant.columns > max_columns)
                || (max_rows > 0 && variant.rows > max_rows)
            {
                report.add(
                    ValidationSeverity::Error,
                    "manifest.previewVariantSize",
                    manifest_path.to_path_buf(),
                    "preview variant sizes must stay within the component's minSize and maxSize",
                );
            }
        }
        if !arrays_valid {
            report.add(
                ValidationSeverity::Error,
                "manifest.array",
                manifest_path.to_path_buf(),
                "permissions and networkDomains must be string arrays",
            );
        }
        let mut unique_permissions: HashSet<String> = HashSet::new();
        for permission in &manifest.permissions {
            if !is_known_permission(permission) {
                report.add(
                    ValidationSeverity::Error,
                    "manifest.permission",
                    manifest_path.to_path_buf(),
                    format!("unknown permission: {permission}"),
                );
            }
            if !unique_permissions.insert(permission.clone()) {
                report.add(
                    ValidationSeverity::Error,
                    "manifest.permissionDuplicate",
                    manifest_path.to_path_buf(),
                    format!("duplicate permission: {permission}"),
                );
            }
        }
        if !manifest.network_domains.is_empty()
            && !unique_permissions.contains("network.http")
        {
            report.add(
                ValidationSeverity::Error,
                "manifest.networkDomains",
                manifest_path.to_path_buf(),
                "networkDomains requires network.http permission",
            );
        }
        let mut unique_domains: HashSet<String> = HashSet::new();
        for domain in &manifest.network_domains {
            if !is_explicit_dns_name(domain) {
                report.add(
                    ValidationSeverity::Error,
                    "manifest.networkDomain",
                    manifest_path.to_path_buf(),
                    "network domains must be explicit DNS names",
                );
            }
            if !unique_domains.insert(domain.clone()) {
                report.add(
                    ValidationSeverity::Error,
                    "manifest.networkDomainDuplicate",
                    manifest_path.to_path_buf(),
                    format!("duplicate network domain: {domain}"),
                );
            }
        }
        report.ok()
    }
}

impl WidgetPackageValidator {
    pub fn validate_directory(
        &self,
        root: &Path,
        output_manifest: Option<&mut PackageManifest>,
    ) -> ValidationReport {
        let mut report = ValidationReport::default();
        if !root.is_dir() {
            report.add(
                ValidationSeverity::Error,
                "package.directory",
                root.to_path_buf(),
                "package root is not a directory",
            );
            return report;
        }
        if has_reparse_point(root) {
            report.add(
                ValidationSeverity::Error,
                "package.reparse",
                root.to_path_buf(),
                "package root cannot be a reparse point",
            );
            return report;
        }
        let canonical_root = match fs::canonicalize(root) {
            Ok(path) => strip_verbatim_prefix(path),
            Err(_) => {
                report.add(
                    ValidationSeverity::Error,
                    "package.canonical",
                    root.to_path_buf(),
                    "cannot canonicalize package root",
                );
                return report;
            }
        };
        let mut manifest = PackageManifest::default();
        self.read_manifest(&root.join("widget.json"), &mut manifest, &mut report);

        fn walk(
            root: &Path,
            canonical_root: &Path,
            dir: &Path,
            manifest: &PackageManifest,
            report: &mut ValidationReport,
        ) {
            let entries = match fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(err) => {
                    report.add(
                        ValidationSeverity::Error,
                        "package.enumerate",
                        root.to_path_buf(),
                        format!("cannot enumerate package: {err}"),
                    );
                    return;
                }
            };
            let mut paths: Vec<PathBuf> = Vec::new();
            for entry in entries {
                match entry {
                    Ok(entry) => paths.push(entry.path()),
                    Err(err) => {
                        report.add(
                            ValidationSeverity::Error,
                            "package.enumerate",
                            root.to_path_buf(),
                            format!("cannot enumerate package: {err}"),
                        );
                        return;
                    }
                }
            }
            for path in paths {
                let relative = match path.strip_prefix(root) {
                    Ok(relative) => relative.to_path_buf(),
                    Err(_) => path.clone(),
                };
                if !WidgetPackageValidator::is_safe_relative_path(&relative) {
                    report.add(
                        ValidationSeverity::Error,
                        "package.path",
                        path.clone(),
                        "package contains an unsafe path",
                    );
                    continue;
                }
                let symlink = fs::symlink_metadata(&path)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);
                if symlink || has_reparse_point(&path) {
                    report.add(
                        ValidationSeverity::Error,
                        "package.reparse",
                        relative.clone(),
                        "symbolic links, junctions, and reparse points are forbidden",
                    );
                    continue;
                }
                let canonical = fs::canonicalize(&path)
                    .map(strip_verbatim_prefix)
                    .unwrap_or_else(|_| path.clone());
                if !starts_with_path(&canonical, canonical_root) {
                    report.add(
                        ValidationSeverity::Error,
                        "package.escape",
                        relative.clone(),
                        "package entry escapes its root",
                    );
                    continue;
                }
                let metadata = match fs::metadata(&path) {
                    Ok(meta) => meta,
                    Err(_) => continue,
                };
                if metadata.is_dir() {
                    walk(root, canonical_root, &path, manifest, report);
                    continue;
                }
                if !metadata.is_file() {
                    continue;
                }
                report.file_count += 1;
                let size = metadata.len();
                report.total_bytes += size;
                if report.file_count > K_MAX_PACKAGE_FILES {
                    report.add(
                        ValidationSeverity::Error,
                        "package.fileCount",
                        relative.clone(),
                        "package contains more than 512 files",
                    );
                }
                if report.total_bytes > K_MAX_EXTRACTED_BYTES {
                    report.add(
                        ValidationSeverity::Error,
                        "package.totalBytes",
                        relative.clone(),
                        "package exceeds the 64 MiB extracted limit",
                    );
                }
                if relative == Path::new(&manifest.entry) && size > K_MAX_ENTRY_LUA_BYTES {
                    report.add(
                        ValidationSeverity::Error,
                        "package.entrySize",
                        relative.clone(),
                        "Lua entry exceeds 1 MiB",
                    );
                }
                if !manifest.preview.is_empty()
                    && relative == Path::new(&manifest.preview)
                    && size > K_MAX_PREVIEW_BYTES
                {
                    report.add(
                        ValidationSeverity::Error,
                        "package.previewSize",
                        relative.clone(),
                        "preview exceeds 2 MiB",
                    );
                }
                let extension = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if matches!(
                    extension.as_str(),
                    "dll" | "exe" | "com" | "bat" | "cmd" | "ps1" | "msi" | "scr"
                ) {
                    report.add(
                        ValidationSeverity::Error,
                        "package.executable",
                        relative.clone(),
                        "native libraries and executable files are forbidden",
                    );
                }
            }
        }
        walk(root, &canonical_root, root, &manifest, &mut report);
        if !root.join(&manifest.entry).is_file() {
            report.add(
                ValidationSeverity::Error,
                "package.entryMissing",
                PathBuf::from(&manifest.entry),
                "Lua entry file is missing",
            );
        }
        if !manifest.preview.is_empty()
            && (!Self::is_safe_relative_path(&PathBuf::from(&manifest.preview))
                || !root.join(&manifest.preview).is_file())
        {
            report.add(
                ValidationSeverity::Error,
                "package.previewMissing",
                PathBuf::from(&manifest.preview),
                "preview path is unsafe or missing",
            );
        }
        if let Some(output) = output_manifest {
            *output = manifest;
        }
        report
    }

    pub fn validate_archive(
        &self,
        archive: &Path,
        manifest: Option<&mut PackageManifest>,
    ) -> ValidationReport {
        let mut report = ValidationReport::default();
        match fs::metadata(archive) {
            Ok(metadata) if metadata.is_file() && metadata.len() <= K_MAX_ARCHIVE_BYTES => {}
            _ => {
                report.add(
                    ValidationSeverity::Error,
                    "archive.size",
                    archive.to_path_buf(),
                    "archive is missing or exceeds 20 MiB",
                );
                return report;
            }
        }
        let extension = archive
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if extension != "npwidget" {
            report.add(
                ValidationSeverity::Error,
                "archive.extension",
                archive.to_path_buf(),
                "package archive must use the .npwidget extension",
            );
        }
        if let Some(output) = manifest {
            *output = PackageManifest::default();
        }
        report
    }
}

/// Package source abstraction mirroring `IWidgetPackageSource`.
pub trait IWidgetPackageSource {
    fn provider_id(&self) -> String;
    fn capabilities(&self) -> ProviderCapabilities;
    fn status(&mut self) -> ProviderStatus;
    fn query(&mut self, query: &PackageQuery, error: &mut String) -> Vec<PackageDetails>;
    fn get_details(
        &mut self,
        external_item_id: &str,
        error: &mut String,
    ) -> Option<PackageDetails>;
    fn get_version_details(
        &mut self,
        external_item_id: &str,
        version: &str,
        error: &mut String,
    ) -> Option<PackageDetails> {
        let details = self.get_details(external_item_id, error);
        if let Some(details) = details {
            if details.manifest.version == version {
                return Some(details);
            }
            *error = "package source did not provide metadata for the requested version".to_owned();
        }
        None
    }
    fn materialize(
        &mut self,
        external_item_id: &str,
        version: &str,
        destination: &Path,
        error: &mut String,
    ) -> Option<PackageArtifact>;
    fn check_updates(
        &mut self,
        installed: &[PackageVersionRef],
        error: &mut String,
    ) -> Vec<PackageUpdate>;
}

/// Package publisher abstraction mirroring `IWidgetPackagePublisher`.
pub trait IWidgetPackagePublisher {
    fn provider_id(&self) -> String;
    fn capabilities(&self) -> ProviderCapabilities;
    fn publish(&mut self, request: &PublishRequest) -> PublishResult;
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RegistryEntry {
    package_id: String,
    active_version: String,
    source: PackageSourceRef,
    granted_permissions: Vec<String>,
    granted_network_domains: Vec<String>,
    enabled: bool,
}

impl RegistryEntry {
    fn new() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }
}

fn copy_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::metadata(&path)?;
        let target = destination.join(entry.file_name());
        if metadata.is_dir() {
            copy_tree(&path, &target)?;
        } else if metadata.is_file() {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

fn remove_dir_if_exists(path: &Path) {
    if path.exists() {
        let _ = fs::remove_dir_all(path);
    }
}

fn scan_package_root(
    root: &Path,
    builtin: bool,
    development: bool,
    validator: &WidgetPackageValidator,
    registry: &HashMap<String, RegistryEntry>,
    packages: &mut Vec<InstalledPackage>,
    error: &mut String,
) {
    if !root.is_dir() {
        return;
    }
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) => {
            if error.is_empty() {
                *error = format!("cannot enumerate package directory: {err}");
            }
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                if error.is_empty() {
                    *error = format!("cannot enumerate package directory: {err}");
                }
                return;
            }
        };
        let path = entry.path();
        if !path.is_dir() || has_reparse_point(&path) {
            continue;
        }
        if builtin || development {
            let mut manifest = PackageManifest::default();
            let report = validator.validate_directory(&path, Some(&mut manifest));
            if !report.ok() {
                continue;
            }
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            packages.push(InstalledPackage {
                granted_permissions: manifest.permissions.clone(),
                granted_network_domains: manifest.network_domains.clone(),
                manifest,
                source: PackageSourceRef {
                    provider_id: if builtin { "builtin" } else { "local-directory" }.to_owned(),
                    external_item_id: file_name,
                },
                root: path,
                sha256: String::new(),
                builtin,
                development,
                enabled: true,
                active: true,
            });
            continue;
        }
        let id = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !WidgetPackageValidator::is_uuid(&id) {
            continue;
        }
        let version_entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(err) => {
                if error.is_empty() {
                    *error = format!("cannot enumerate package directory: {err}");
                }
                return;
            }
        };
        for version_entry in version_entries {
            let version_entry = match version_entry {
                Ok(entry) => entry,
                Err(err) => {
                    if error.is_empty() {
                        *error = format!("cannot enumerate package directory: {err}");
                    }
                    return;
                }
            };
            let version_path = version_entry.path();
            if !version_path.is_dir() {
                continue;
            }
            let mut manifest = PackageManifest::default();
            let report = validator.validate_directory(&version_path, Some(&mut manifest));
            if !report.ok() || manifest.id != id {
                continue;
            }
            let registry_entry = registry.get(&id);
            let active = registry_entry
                .map(|entry| entry.active_version == manifest.version)
                .unwrap_or(false);
            let enabled = registry_entry.map(|entry| entry.enabled).unwrap_or(true);
            let (source, granted_permissions, granted_network_domains) =
                match registry_entry {
                    Some(entry) => (
                        entry.source.clone(),
                        if entry.granted_permissions.is_empty() {
                            manifest.permissions.clone()
                        } else {
                            entry.granted_permissions.clone()
                        },
                        if entry.granted_network_domains.is_empty() {
                            manifest.network_domains.clone()
                        } else {
                            entry.granted_network_domains.clone()
                        },
                    ),
                    None => (
                        PackageSourceRef {
                            provider_id: "local".to_owned(),
                            external_item_id: id.clone(),
                        },
                        manifest.permissions.clone(),
                        manifest.network_domains.clone(),
                    ),
                };
            packages.push(InstalledPackage {
                manifest,
                source,
                root: version_path,
                sha256: String::new(),
                granted_permissions,
                granted_network_domains,
                builtin: false,
                development: false,
                enabled,
                active,
            });
        }
    }
}

/// Mirrors `WidgetPackageManager`.
#[derive(Debug, Clone, Default)]
pub struct WidgetPackageManager {
    paths: PackagePaths,
    validator: WidgetPackageValidator,
    packages: Vec<InstalledPackage>,
    registry: HashMap<String, RegistryEntry>,
    legacy_aliases: HashMap<String, String>,
    automatic_legacy_migration_results: Vec<LegacyMigrationResult>,
}

impl WidgetPackageManager {
    pub fn new(paths: PackagePaths) -> Self {
        Self {
            paths,
            validator: WidgetPackageValidator::new(),
            packages: Vec::new(),
            registry: HashMap::new(),
            legacy_aliases: HashMap::new(),
            automatic_legacy_migration_results: Vec::new(),
        }
    }

    pub fn initialize(&mut self, error: &mut String) -> bool {
        for path in [
            &self.paths.installed,
            &self.paths.development,
            &self.paths.staging,
            &self.paths.quarantine,
            &self.paths.migrations,
        ] {
            if let Err(err) = fs::create_dir_all(path) {
                *error = format!("cannot create package directory: {err}");
                return false;
            }
        }
        if !self.load_registry(error) {
            return false;
        }
        if !self.refresh(error) {
            return false;
        }
        self.migrate_bundled_legacy_packages();
        true
    }

    pub fn paths(&self) -> &PackagePaths {
        &self.paths
    }

    fn load_registry(&mut self, error: &mut String) -> bool {
        self.registry.clear();
        self.legacy_aliases.clear();
        if !self.paths.registry.exists() {
            return true;
        }
        let Some(text) = read_file_text(&self.paths.registry, 4 * 1024 * 1024) else {
            *error = "cannot read package registry".to_owned();
            return false;
        };
        let root = match parse_json(&text) {
            Ok(root) if root.is_object() => root,
            _ => {
                let quarantine = self
                    .paths
                    .quarantine
                    .join(format!("packages-{}.invalid.json", timestamp()));
                let _ = fs::rename(&self.paths.registry, quarantine);
                error.clear();
                return true;
            }
        };
        if let Some(entries) = root.find("packages") {
            if entries.is_array() {
                for value in &entries.array {
                    if !value.is_object() {
                        continue;
                    }
                    let mut entry = RegistryEntry::new();
                    read_string(value, "packageId", &mut entry.package_id);
                    read_string(value, "activeVersion", &mut entry.active_version);
                    read_string(value, "providerId", &mut entry.source.provider_id);
                    read_string(
                        value,
                        "externalItemId",
                        &mut entry.source.external_item_id,
                    );
                    let mut arrays_valid = true;
                    entry.granted_permissions =
                        read_string_array(value, "grantedPermissions", &mut arrays_valid);
                    entry.granted_network_domains =
                        read_string_array(value, "grantedNetworkDomains", &mut arrays_valid);
                    if let Some(enabled) = value.find("enabled") {
                        if enabled.is_boolean() {
                            entry.enabled = enabled.boolean;
                        }
                    }
                    if WidgetPackageValidator::is_uuid(&entry.package_id)
                        && WidgetPackageValidator::is_semver(&entry.active_version)
                    {
                        self.registry.insert(entry.package_id.clone(), entry);
                    }
                }
            }
        }
        if let Some(aliases) = root.find("legacyAliases") {
            if aliases.is_object() {
                for (name, value) in &aliases.object {
                    if value.is_string() && WidgetPackageValidator::is_uuid(&value.string) {
                        self.legacy_aliases.insert(name.clone(), value.string.clone());
                    }
                }
            }
        }
        true
    }

    fn save_registry(&self, error: &mut String) -> bool {
        let mut entries: Vec<&RegistryEntry> = self.registry.values().collect();
        entries.sort_by(|a, b| a.package_id.cmp(&b.package_id));
        let mut out = String::new();
        out.push_str("{\n  \"schemaVersion\": 1,\n  \"packages\": [");
        for (index, entry) in entries.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("\n    {\"packageId\":\"");
            out.push_str(&json_escape(&entry.package_id));
            out.push_str("\",\"activeVersion\":\"");
            out.push_str(&json_escape(&entry.active_version));
            out.push_str("\",\"providerId\":\"");
            out.push_str(&json_escape(&entry.source.provider_id));
            out.push_str("\",\"externalItemId\":\"");
            out.push_str(&json_escape(&entry.source.external_item_id));
            out.push_str("\",\"enabled\":");
            out.push_str(if entry.enabled { "true" } else { "false" });
            out.push_str(",\"grantedPermissions\":[");
            for (permission_index, permission) in entry.granted_permissions.iter().enumerate() {
                if permission_index > 0 {
                    out.push(',');
                }
                out.push('"');
                out.push_str(&json_escape(permission));
                out.push('"');
            }
            out.push_str("],\"grantedNetworkDomains\":[");
            for (domain_index, domain) in entry.granted_network_domains.iter().enumerate() {
                if domain_index > 0 {
                    out.push(',');
                }
                out.push('"');
                out.push_str(&json_escape(domain));
                out.push('"');
            }
            out.push_str("]}");
        }
        if !entries.is_empty() {
            out.push('\n');
        }
        out.push_str("  ],\n  \"legacyAliases\": {");
        let mut aliases: Vec<(&String, &String)> = self.legacy_aliases.iter().collect();
        aliases.sort();
        for (index, (name, value)) in aliases.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("\n    \"");
            out.push_str(&json_escape(name));
            out.push_str("\":\"");
            out.push_str(&json_escape(value));
            out.push('"');
        }
        if !aliases.is_empty() {
            out.push('\n');
        }
        out.push_str("  }\n}\n");
        atomic_write(&self.paths.registry, out.as_bytes(), error)
    }

    fn refresh(&mut self, error: &mut String) -> bool {
        self.packages.clear();
        scan_package_root(
            &self.paths.builtin,
            true,
            false,
            &self.validator,
            &self.registry,
            &mut self.packages,
            error,
        );
        scan_package_root(
            &self.paths.installed,
            false,
            false,
            &self.validator,
            &self.registry,
            &mut self.packages,
            error,
        );
        scan_package_root(
            &self.paths.development,
            false,
            true,
            &self.validator,
            &self.registry,
            &mut self.packages,
            error,
        );
        let development_ids: HashSet<String> = self
            .packages
            .iter()
            .filter(|package| package.development)
            .map(|package| package.manifest.id.clone())
            .collect();
        for package in &mut self.packages {
            if !package.development && development_ids.contains(&package.manifest.id) {
                package.active = false;
            }
        }
        let active_ids: HashSet<String> = self
            .packages
            .iter()
            .filter(|package| !package.builtin && package.active)
            .map(|package| package.manifest.id.clone())
            .collect();
        for package in &mut self.packages {
            if package.builtin && active_ids.contains(&package.manifest.id) {
                package.active = false;
            }
        }
        error.is_empty()
    }

    pub fn list_packages(&self) -> Vec<InstalledPackage> {
        self.packages.clone()
    }

    pub fn resolve(&self, package_id: &str) -> Option<InstalledPackage> {
        if let Some(entry) = self.registry.get(package_id) {
            if !entry.enabled {
                return None;
            }
        }
        let mut builtin_fallback: Option<&InstalledPackage> = None;
        for package in &self.packages {
            if package.manifest.id != package_id {
                continue;
            }
            if package.active && package.enabled {
                return Some(package.clone());
            }
            if package.builtin && package.enabled && builtin_fallback.is_none() {
                builtin_fallback = Some(package);
            }
        }
        builtin_fallback.cloned()
    }

    pub fn resolve_entry(&self, package_id: &str) -> Option<PathBuf> {
        let package = self.resolve(package_id)?;
        let entry = package.root.join(&package.manifest.entry);
        let canonical_root = weakly_canonical(&package.root);
        let canonical_entry = weakly_canonical(&entry);
        if !starts_with_path(&canonical_entry, &canonical_root)
            || has_reparse_point(&canonical_entry)
        {
            return None;
        }
        Some(canonical_entry)
    }

    pub fn resolve_entry_path(&self, entry_path: &Path) -> Option<InstalledPackage> {
        let canonical_input = weakly_canonical(entry_path);
        for package in &self.packages {
            if !package.active || !package.enabled {
                continue;
            }
            let Some(resolved) = self.resolve_entry(&package.manifest.id) else {
                continue;
            };
            let Ok(canonical_resolved) = fs::canonicalize(&resolved) else {
                continue;
            };
            let canonical_resolved = strip_verbatim_prefix(canonical_resolved);
            let input = strip_verbatim_prefix(canonical_input.clone());
            if canonical_resolved
                .to_string_lossy()
                .eq_ignore_ascii_case(&input.to_string_lossy())
            {
                return Some(package.clone());
            }
        }
        None
    }

    pub fn validate_directory(
        &self,
        root: &Path,
        manifest: Option<&mut PackageManifest>,
    ) -> ValidationReport {
        self.validator.validate_directory(root, manifest)
    }

    pub fn validate_archive(
        &self,
        archive: &Path,
        manifest: Option<&mut PackageManifest>,
    ) -> ValidationReport {
        let mut report = self.validator.validate_archive(archive, None);
        if !report.ok() {
            return report;
        }
        let temporary_root = match std::env::temp_dir().canonicalize() {
            Ok(path) => path,
            Err(_) => std::env::temp_dir().to_path_buf(),
        };
        let staging = temporary_root.join(format!(
            "NeatPaneWidgetValidation-{}",
            Self::generate_uuid()
        ));
        let mut error = String::new();
        report = ValidationReport::default();
        let extracted = self.extract_archive(archive, &staging, &mut report, &mut error);
        if !extracted {
            report.add(
                ValidationSeverity::Error,
                "archive.content",
                archive.to_path_buf(),
                error,
            );
        } else {
            report = self.validator.validate_directory(&staging, manifest);
        }
        let _ = fs::remove_dir_all(&staging);
        report
    }

    fn create_staging_path(&self, purpose: &str) -> PathBuf {
        self.paths.staging.join(format!(
            "{}-{}-{}",
            purpose,
            timestamp(),
            Self::generate_uuid()
        ))
    }

    fn copy_package_tree(&self, source: &Path, destination: &Path, error: &mut String) -> bool {
        if let Err(err) = fs::create_dir_all(destination) {
            *error = format!("cannot create package destination: {err}");
            return false;
        }
        if let Err(err) = copy_tree(source, destination) {
            *error = format!("cannot copy package: {err}");
            return false;
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_staged_package(
        &mut self,
        staged_root: &Path,
        manifest: &PackageManifest,
        source_ref: &PackageSourceRef,
        allow_source_change: bool,
        allow_permission_expansion: bool,
        installed: &mut InstalledPackage,
        error: &mut String,
    ) -> bool {
        let existing = self.registry.get(&manifest.id).cloned();
        if let Some(existing) = &existing {
            if existing.source != *source_ref && !allow_source_change {
                *error = format!(
                    "package is already owned by provider {}; source changes require explicit confirmation",
                    existing.source.provider_id
                );
                return false;
            }
            if !is_newer_semver(&manifest.version, &existing.active_version)
                && manifest.version != existing.active_version
            {
                *error = "package updates cannot downgrade the active version; use rollback".to_owned();
                return false;
            }
        }
        if let Some(existing) = &existing {
            if !allow_permission_expansion {
                let mut granted: HashSet<String> =
                    existing.granted_permissions.iter().cloned().collect();
                if granted.is_empty() {
                    if let Some(current) = self.resolve(&manifest.id) {
                        granted.extend(current.manifest.permissions.iter().cloned());
                    }
                }
                for permission in &manifest.permissions {
                    if !granted.contains(permission) {
                        *error = format!("update requests a new permission: {permission}");
                        return false;
                    }
                }
            }
        }
        let target = self
            .paths
            .installed
            .join(&manifest.id)
            .join(&manifest.version);
        if target.exists() {
            *error = "this package version is already installed".to_owned();
            return false;
        }
        if let Some(parent) = target.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                *error = format!("cannot create package version directory: {err}");
                return false;
            }
        }
        if let Err(err) = fs::rename(staged_root, &target) {
            *error = format!("cannot atomically activate staged package: {err}");
            return false;
        }
        let entry = RegistryEntry {
            package_id: manifest.id.clone(),
            active_version: manifest.version.clone(),
            source: source_ref.clone(),
            granted_permissions: manifest.permissions.clone(),
            granted_network_domains: manifest.network_domains.clone(),
            enabled: true,
        };
        let previous = existing;
        self.registry.insert(manifest.id.clone(), entry);
        if !self.save_registry(error) {
            match previous {
                Some(previous) => {
                    self.registry.insert(manifest.id.clone(), previous);
                }
                None => {
                    self.registry.remove(&manifest.id);
                }
            }
            let quarantine = self.paths.quarantine.join(format!(
                "{}-{}-{}",
                manifest.id,
                manifest.version,
                timestamp()
            ));
            let _ = fs::rename(&target, quarantine);
            return false;
        }
        let mut refresh_error = String::new();
        let _ = self.refresh(&mut refresh_error);
        let Some(resolved) = self.resolve(&manifest.id) else {
            *error = "installed package could not be resolved".to_owned();
            return false;
        };
        *installed = resolved;
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn install_directory(
        &mut self,
        source: &Path,
        source_ref: &PackageSourceRef,
        allow_source_change: bool,
        installed: &mut InstalledPackage,
        report: &mut ValidationReport,
        error: &mut String,
        allow_permission_expansion: bool,
        expected_manifest: Option<&PackageManifest>,
    ) -> bool {
        let mut manifest = PackageManifest::default();
        *report = self.validator.validate_directory(source, Some(&mut manifest));
        if !report.ok() {
            *error = "package validation failed".to_owned();
            return false;
        }
        if let Some(expected) = expected_manifest {
            if !matches_expected_manifest(&manifest, expected, error) {
                return false;
            }
        }
        let staging = self.create_staging_path("install");
        if !self.copy_package_tree(source, &staging, error) {
            return false;
        }
        let mut copied_manifest = PackageManifest::default();
        *report = self
            .validator
            .validate_directory(&staging, Some(&mut copied_manifest));
        if !report.ok()
            || copied_manifest.id != manifest.id
            || copied_manifest.version != manifest.version
        {
            *error = "staged package failed validation".to_owned();
            let quarantine = self
                .paths
                .quarantine
                .join(format!("{}-{}", manifest.id, timestamp()));
            let _ = fs::rename(&staging, quarantine);
            return false;
        }
        if self.commit_staged_package(
            &staging,
            &copied_manifest,
            source_ref,
            allow_source_change,
            allow_permission_expansion,
            installed,
            error,
        ) {
            return true;
        }
        if staging.exists() {
            let quarantine = self.paths.quarantine.join(format!(
                "{}-{}-{}",
                copied_manifest.id,
                copied_manifest.version,
                timestamp()
            ));
            let _ = fs::rename(&staging, quarantine);
        }
        false
    }

    fn extract_archive(
        &self,
        archive: &Path,
        destination: &Path,
        report: &mut ValidationReport,
        error: &mut String,
    ) -> bool {
        let Some(data) = read_file_bytes(archive, K_MAX_ARCHIVE_BYTES) else {
            *error = "cannot read package archive".to_owned();
            return false;
        };
        let bytes = &data[..];
        let mut position: usize = 0;
        let mut names: HashSet<String> = HashSet::new();
        if let Err(err) = fs::create_dir_all(destination) {
            *error = format!("cannot create extracted directory: {err}");
            return false;
        }
        while position + 4 <= bytes.len() && read32(&bytes[position..]) == 0x0403_4b50 {
            if position + 30 > bytes.len() {
                *error = "truncated ZIP local header".to_owned();
                return false;
            }
            let flags = read16(&bytes[position + 6..]);
            let method = read16(&bytes[position + 8..]);
            let expected_crc = read32(&bytes[position + 14..]);
            let compressed_size = read32(&bytes[position + 18..]) as usize;
            let uncompressed_size = read32(&bytes[position + 22..]) as usize;
            let name_size = read16(&bytes[position + 26..]) as usize;
            let extra_size = read16(&bytes[position + 28..]) as usize;
            if (flags & 0x0001) != 0 || (flags & 0x0008) != 0 || method != 0 {
                *error = "v1 accepts unencrypted ZIP entries using the store method".to_owned();
                return false;
            }
            let payload = position + 30 + name_size + extra_size;
            if payload > bytes.len()
                || compressed_size > bytes.len() - payload
                || compressed_size != uncompressed_size
            {
                *error = "invalid ZIP entry bounds".to_owned();
                return false;
            }
            let name_bytes = &bytes[position + 30..position + 30 + name_size];
            if name_bytes.contains(&0) || name_bytes.ends_with(b"/") {
                position = payload + compressed_size;
                continue;
            }
            let Ok(name) = String::from_utf8(name_bytes.to_vec()) else {
                *error = "archive entry name is not valid UTF-8".to_owned();
                return false;
            };
            let relative = PathBuf::from(&name);
            let canonical_name = lower(&path_utf8(&relative));
            if !WidgetPackageValidator::is_safe_relative_path(&relative)
                || canonical_name.is_empty()
                || !names.insert(canonical_name)
            {
                *error = format!("archive contains an unsafe or duplicate path: {name}");
                return false;
            }
            report.file_count += 1;
            report.total_bytes += uncompressed_size as u64;
            if report.file_count > K_MAX_PACKAGE_FILES
                || report.total_bytes > K_MAX_EXTRACTED_BYTES
            {
                *error = "archive exceeds extraction quotas".to_owned();
                return false;
            }
            let target = destination.join(&relative);
            if let Some(parent) = target.parent() {
                if !parent.as_os_str().is_empty() {
                    if let Err(err) = fs::create_dir_all(parent) {
                        *error = format!("cannot create extracted directory: {err}");
                        return false;
                    }
                }
            }
            let payload_bytes = &bytes[payload..payload + uncompressed_size];
            if crc32(payload_bytes) != expected_crc {
                *error = format!("archive entry CRC mismatch: {name}");
                return false;
            }
            let write_result = (|| -> std::io::Result<()> {
                let mut file = fs::File::create(&target)?;
                file.write_all(payload_bytes)?;
                Ok(())
            })();
            if write_result.is_err() {
                *error = format!("cannot extract archive entry: {name}");
                return false;
            }
            position = payload + compressed_size;
        }
        if report.file_count == 0 {
            *error = "archive contains no files".to_owned();
            return false;
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn install_archive(
        &mut self,
        archive: &Path,
        source_ref: &PackageSourceRef,
        allow_source_change: bool,
        installed: &mut InstalledPackage,
        report: &mut ValidationReport,
        error: &mut String,
        allow_permission_expansion: bool,
        expected_manifest: Option<&PackageManifest>,
    ) -> bool {
        *report = self.validator.validate_archive(archive, None);
        if !report.ok() {
            *error = "archive validation failed".to_owned();
            return false;
        }
        let staging = self.create_staging_path("archive");
        *report = ValidationReport::default();
        if !self.extract_archive(archive, &staging, report, error) {
            let stem = archive
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let quarantine = self
                .paths
                .quarantine
                .join(format!("{}-{}", stem, timestamp()));
            let _ = fs::rename(&staging, quarantine);
            return false;
        }
        let mut manifest = PackageManifest::default();
        *report = self
            .validator
            .validate_directory(&staging, Some(&mut manifest));
        if !report.ok() {
            *error = "extracted package validation failed".to_owned();
            let stem = archive
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let quarantine = self
                .paths
                .quarantine
                .join(format!("{}-{}", stem, timestamp()));
            let _ = fs::rename(&staging, quarantine);
            return false;
        }
        if let Some(expected) = expected_manifest {
            if !matches_expected_manifest(&manifest, expected, error) {
                let stem = archive
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let quarantine = self
                    .paths
                    .quarantine
                    .join(format!("{}-{}", stem, timestamp()));
                let _ = fs::rename(&staging, quarantine);
                return false;
            }
        }
        if self.commit_staged_package(
            &staging,
            &manifest,
            source_ref,
            allow_source_change,
            allow_permission_expansion,
            installed,
            error,
        ) {
            return true;
        }
        if staging.exists() {
            let quarantine = self.paths.quarantine.join(format!(
                "{}-{}-{}",
                manifest.id,
                manifest.version,
                timestamp()
            ));
            let _ = fs::rename(&staging, quarantine);
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    pub fn install_from_source(
        &mut self,
        source: &mut dyn IWidgetPackageSource,
        external_item_id: &str,
        version: &str,
        allow_source_change: bool,
        installed: &mut InstalledPackage,
        report: &mut ValidationReport,
        error: &mut String,
        allow_permission_expansion: bool,
    ) -> bool {
        let status = source.status();
        if !status.available {
            *error = if status.message.is_empty() {
                "package source is unavailable".to_owned()
            } else {
                status.message
            };
            return false;
        }
        let Some(details) = source.get_version_details(external_item_id, version, error) else {
            return false;
        };
        let staging = self.create_staging_path("provider");
        if let Err(err) = fs::create_dir_all(&staging) {
            *error = format!("cannot create provider staging directory: {err}");
            return false;
        }
        let destination = staging.join("artifact.npwidget");
        let artifact = source.materialize(external_item_id, version, &destination, error);
        let quarantine_or_remove = |this: &Self, staging: &Path| {
            let empty = fs::read_dir(staging)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false);
            if empty {
                let _ = fs::remove_dir_all(staging);
                return;
            }
            let quarantine = this.paths.quarantine.join(format!(
                "provider-{}-{}",
                timestamp(),
                Self::generate_uuid()
            ));
            if fs::rename(staging, &quarantine).is_err() {
                let _ = fs::remove_dir_all(staging);
            }
        };
        let Some(artifact) = artifact else {
            quarantine_or_remove(self, &staging);
            return false;
        };
        if artifact.package_id != details.manifest.id
            || !WidgetPackageValidator::is_uuid(&artifact.package_id)
        {
            *error = "provider returned an invalid package identity".to_owned();
            quarantine_or_remove(self, &staging);
            return false;
        }
        if artifact.version != version {
            *error = "provider returned a different package version".to_owned();
            quarantine_or_remove(self, &staging);
            return false;
        }
        let source_ref = PackageSourceRef {
            provider_id: source.provider_id(),
            external_item_id: external_item_id.to_owned(),
        };
        let ok = if artifact.local_path.is_dir() {
            self.install_directory(
                &artifact.local_path,
                &source_ref,
                allow_source_change,
                installed,
                report,
                error,
                allow_permission_expansion,
                Some(&details.manifest),
            )
        } else {
            self.install_archive(
                &artifact.local_path,
                &source_ref,
                allow_source_change,
                installed,
                report,
                error,
                allow_permission_expansion,
                Some(&details.manifest),
            )
        };
        if !ok {
            quarantine_or_remove(self, &staging);
            return false;
        }
        let _ = fs::remove_dir_all(&staging);
        true
    }
}

impl WidgetPackageManager {
    pub fn export_archive(
        &self,
        package_id: &str,
        output: &Path,
        artifact: &mut PackageArtifact,
        report: &mut ValidationReport,
        error: &mut String,
    ) -> bool {
        let Some(package) = self.resolve(package_id) else {
            *error = "package is not installed or is disabled".to_owned();
            return false;
        };
        *report = self.validator.validate_directory(&package.root, None);
        if !report.ok() {
            *error = "package validation failed".to_owned();
            return false;
        }
        let extension = output
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if extension != "npwidget" {
            *error = "output must use the .npwidget extension".to_owned();
            return false;
        }
        if !write_store_zip(&package.root, output, error) {
            return false;
        }
        if fs::metadata(output)
            .map(|meta| meta.len() > K_MAX_ARCHIVE_BYTES)
            .unwrap_or(false)
        {
            *error = "exported package exceeds 20 MiB".to_owned();
            return false;
        }
        artifact.local_path = output.to_path_buf();
        artifact.package_id = package.manifest.id.clone();
        artifact.version = package.manifest.version.clone();
        artifact.sha256 = Self::sha256_file(output);
        !artifact.sha256.is_empty()
    }

    pub fn export_directory(
        &self,
        source: &Path,
        output: &Path,
        artifact: &mut PackageArtifact,
        report: &mut ValidationReport,
        error: &mut String,
    ) -> bool {
        let mut manifest = PackageManifest::default();
        *report = self
            .validator
            .validate_directory(source, Some(&mut manifest));
        if !report.ok() {
            *error = "package validation failed".to_owned();
            return false;
        }
        let extension = output
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if extension != "npwidget" {
            *error = "output must use the .npwidget extension".to_owned();
            return false;
        }
        if !write_store_zip(source, output, error) {
            return false;
        }
        if fs::metadata(output)
            .map(|meta| meta.len() > K_MAX_ARCHIVE_BYTES)
            .unwrap_or(false)
        {
            *error = "exported package exceeds 20 MiB".to_owned();
            return false;
        }
        artifact.local_path = output.to_path_buf();
        artifact.package_id = manifest.id.clone();
        artifact.version = manifest.version.clone();
        artifact.sha256 = Self::sha256_file(output);
        !artifact.sha256.is_empty()
    }

    pub fn set_enabled(&mut self, package_id: &str, enabled: bool, error: &mut String) -> bool {
        let Some(entry) = self.registry.get_mut(package_id) else {
            let package = self.resolve(package_id);
            if package.map(|p| p.builtin).unwrap_or(true) {
                *error = "built-in packages cannot be disabled in the v1 registry".to_owned();
                return false;
            }
            return false;
        };
        entry.enabled = enabled;
        if !self.save_registry(error) {
            return false;
        }
        self.refresh(error)
    }

    pub fn rollback(&mut self, package_id: &str, version: &str, error: &mut String) -> bool {
        let Some(entry) = self.registry.get(package_id) else {
            *error = "package has no installed version registry".to_owned();
            return false;
        };
        let target = self.paths.installed.join(package_id).join(version);
        let mut manifest = PackageManifest::default();
        let report = self
            .validator
            .validate_directory(&target, Some(&mut manifest));
        if !report.ok() || manifest.id != package_id || manifest.version != version {
            *error = "requested rollback version is invalid or missing".to_owned();
            return false;
        }
        let previous = entry.active_version.clone();
        if let Some(entry) = self.registry.get_mut(package_id) {
            entry.active_version = version.to_owned();
        }
        if !self.save_registry(error) {
            if let Some(entry) = self.registry.get_mut(package_id) {
                entry.active_version = previous;
            }
            return false;
        }
        self.refresh(error)
    }

    pub fn uninstall(&mut self, package_id: &str, error: &mut String) -> bool {
        if !self.registry.contains_key(package_id) {
            *error = "package is not installed".to_owned();
            return false;
        }
        let source = self.paths.installed.join(package_id);
        let quarantine = self
            .paths
            .quarantine
            .join(format!("{}-uninstalled-{}", package_id, timestamp()));
        if let Err(err) = fs::rename(&source, &quarantine) {
            *error = format!("cannot move package to quarantine: {err}");
            return false;
        }
        let previous = self.registry.remove(package_id).unwrap_or_default();
        if !self.save_registry(error) {
            self.registry.insert(package_id.to_owned(), previous);
            let _ = fs::rename(&quarantine, &source);
            return false;
        }
        self.refresh(error)
    }

    fn scan_legacy_packages(&self) -> Vec<LegacyPackage> {
        let mut result: Vec<LegacyPackage> = Vec::new();
        let mut roots: Vec<PathBuf> = vec![self.paths.builtin.clone()];
        if let Some(parent) = self.paths.installed.parent() {
            roots.push(parent.to_path_buf());
        }
        for root in roots {
            let Ok(entries) = fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let metadata = match fs::symlink_metadata(&path) {
                    Ok(meta) => meta,
                    Err(_) => continue,
                };
                if !metadata.is_file() {
                    continue;
                }
                let extension = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if extension != "lua" {
                    continue;
                }
                let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().into_owned())
                else {
                    continue;
                };
                let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                    continue;
                };
                let manifest_path = path
                    .parent()
                    .unwrap_or_else(|| Path::new(""))
                    .join(format!("{stem}.widget.json"));
                if !has_reparse_point(&path) && manifest_path.is_file()
                    && !has_reparse_point(&manifest_path)
                {
                    result.push(LegacyPackage {
                        script_path: path,
                        manifest_path,
                        legacy_name: file_name,
                    });
                }
            }
        }
        result.sort_by(|a, b| {
            a.legacy_name
                .to_lowercase()
                .cmp(&b.legacy_name.to_lowercase())
        });
        result
    }

    fn bundled_replacement_id(&self, legacy: &LegacyPackage) -> Option<String> {
        let filename = legacy
            .script_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let descriptor = BUNDLED_LEGACY_COMPONENTS
            .iter()
            .find(|candidate| candidate.0.eq_ignore_ascii_case(&filename))?;
        let text = read_file_text(&legacy.manifest_path, 1024 * 1024)?;
        let root = parse_json(&text).ok()?;
        if !root.is_object() {
            return None;
        }
        let mut name_key = String::new();
        if !read_string(&root, "nameKey", &mut name_key) || name_key != descriptor.1 {
            return None;
        }
        let package = self.packages.iter().find(|installed| {
            installed.builtin && installed.manifest.id == descriptor.2
        })?;
        let _ = package;
        Some(descriptor.2.to_owned())
    }

    pub fn find_legacy_packages(&self) -> Vec<LegacyPackage> {
        self.scan_legacy_packages()
            .into_iter()
            .filter(|legacy| self.bundled_replacement_id(legacy).is_none())
            .collect()
    }

    pub fn automatic_legacy_migration_results(&self) -> &[LegacyMigrationResult] {
        &self.automatic_legacy_migration_results
    }

    fn replace_bundled_legacy(
        &mut self,
        legacy: &LegacyPackage,
        package_id: &str,
    ) -> LegacyMigrationResult {
        let mut result = LegacyMigrationResult {
            legacy_name: legacy.legacy_name.clone(),
            package_id: package_id.to_owned(),
            ..Default::default()
        };
        let retirement_directory = self.create_staging_path("retired-builtin");
        if let Err(err) = fs::create_dir_all(&retirement_directory) {
            result.error = format!("cannot create retirement staging: {err}");
            return result;
        }
        let stage = |source: &Path| -> Result<(), std::io::Error> {
            let Some(name) = source.file_name() else {
                return Err(std::io::Error::other("missing filename"));
            };
            fs::copy(source, retirement_directory.join(name)).map(|_| ())
        };
        if let Err(err) = stage(&legacy.script_path).and_then(|_| stage(&legacy.manifest_path)) {
            result.error = format!("cannot stage retired built-in component: {err}");
            let _ = fs::remove_dir_all(&retirement_directory);
            return result;
        }
        let alias = legacy.legacy_name.clone();
        let previous = self.legacy_aliases.insert(alias.clone(), package_id.to_owned());
        if !self.save_registry(&mut result.error) {
            match previous {
                Some(previous) => {
                    self.legacy_aliases.insert(alias, previous);
                }
                None => {
                    self.legacy_aliases.remove(&alias);
                }
            }
            let _ = fs::remove_dir_all(&retirement_directory);
            return result;
        }
        let mut cleanup_error = String::new();
        let mut remove_old_file = |path: &Path| -> bool {
            match fs::remove_file(path) {
                Ok(()) => true,
                Err(err) => {
                    cleanup_error = format!(
                        "cannot remove replaced built-in file {}: {err}",
                        path_utf8(path)
                    );
                    false
                }
            }
        };
        let removed_script = remove_old_file(&legacy.script_path);
        let removed_manifest = remove_old_file(&legacy.manifest_path);
        if !removed_script || !removed_manifest {
            if removed_script {
                if let Some(name) = legacy.script_path.file_name() {
                    let _ = fs::copy(
                        retirement_directory.join(name),
                        &legacy.script_path,
                    );
                }
            }
            if removed_manifest {
                if let Some(name) = legacy.manifest_path.file_name() {
                    let _ = fs::copy(
                        retirement_directory.join(name),
                        &legacy.manifest_path,
                    );
                }
            }
            result.error = cleanup_error;
            let _ = fs::remove_dir_all(&retirement_directory);
            return result;
        }
        let _ = fs::remove_dir_all(&retirement_directory);
        result.ok = true;
        result.report.add(
            ValidationSeverity::Info,
            "migration.builtin",
            PathBuf::from(&legacy.legacy_name),
            "shipped legacy component was replaced by its folder package; instance storage is retained",
        );
        result
    }

    pub fn pending_legacy_storage_path(&self) -> PathBuf {
        self.paths
            .registry
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join("legacy-storage.pending.json")
    }

    fn prepare_bundled_legacy_storage(&self, error: &mut String) -> bool {
        let pending = self.pending_legacy_storage_path();
        if pending.is_file() {
            return true;
        }
        let registry_parent = self.paths.registry.parent().unwrap_or_else(|| Path::new(""));
        let storage = registry_parent
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join("NeatPane.storage.json");
        if !storage.is_file() {
            return true;
        }
        let Some(text) = read_file_text(&storage, 16 * 1024 * 1024) else {
            *error = "cannot read legacy component storage before replacement".to_owned();
            return false;
        };
        atomic_write(&pending, text.as_bytes(), error)
    }

    fn migrate_bundled_legacy_packages(&mut self) {
        self.automatic_legacy_migration_results.clear();
        let mut bundled: Vec<(LegacyPackage, String)> = Vec::new();
        for legacy in self.scan_legacy_packages() {
            if let Some(package_id) = self.bundled_replacement_id(&legacy) {
                bundled.push((legacy, package_id));
            }
        }
        if bundled.is_empty() {
            return;
        }
        let mut storage_error = String::new();
        if !self.prepare_bundled_legacy_storage(&mut storage_error) {
            for (legacy, package_id) in bundled {
                self.automatic_legacy_migration_results
                    .push(LegacyMigrationResult {
                        legacy_name: legacy.legacy_name,
                        package_id,
                        error: storage_error.clone(),
                        ..Default::default()
                    });
            }
            let message = format!(
                "NeatPane: automatic built-in widget migration stopped: {storage_error}\n"
            );
            unsafe {
                windows::Win32::System::Diagnostics::Debug::OutputDebugStringA(
                    windows::core::PCSTR(message.as_ptr()),
                );
            }
            return;
        }
        for (legacy, package_id) in bundled {
            let result = self.replace_bundled_legacy(&legacy, &package_id);
            let mut diagnostic = format!(
                "NeatPane: automatic built-in widget migration {} for {}",
                if result.ok { "succeeded" } else { "failed" },
                legacy.legacy_name
            );
            if !result.ok {
                diagnostic.push_str(": ");
                diagnostic.push_str(&result.error);
            }
            diagnostic.push('\n');
            unsafe {
                windows::Win32::System::Diagnostics::Debug::OutputDebugStringA(
                    windows::core::PCSTR(diagnostic.as_ptr()),
                );
            }
            self.automatic_legacy_migration_results.push(result);
        }
    }

    pub fn resolve_legacy_package_id(&self, legacy_name: &str) -> Option<String> {
        let filename = Path::new(legacy_name)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| legacy_name.to_owned());
        let name = filename.clone();
        for (alias, package_id) in &self.legacy_aliases {
            if alias.eq_ignore_ascii_case(&name) && self.resolve(package_id).is_some() {
                return Some(package_id.clone());
            }
        }
        for package in &self.packages {
            if !package.active
                || !package.enabled
                || package.source.provider_id != "legacy-import"
            {
                continue;
            }
            if package
                .source
                .external_item_id
                .eq_ignore_ascii_case(&name)
            {
                return Some(package.manifest.id.clone());
            }
        }
        for legacy in self.scan_legacy_packages() {
            if legacy.legacy_name.eq_ignore_ascii_case(&filename)
                && self.bundled_replacement_id(&legacy).is_none()
            {
                return None;
            }
        }
        for descriptor in BUNDLED_LEGACY_COMPONENTS {
            if !descriptor.0.eq_ignore_ascii_case(&filename) {
                continue;
            }
            if let Some(replacement) = self.resolve(descriptor.2) {
                if replacement.builtin {
                    return Some(descriptor.2.to_owned());
                }
            }
        }
        None
    }

    pub fn migrate_legacy(
        &mut self,
        legacy: &LegacyPackage,
        preferred_id: Option<&str>,
    ) -> LegacyMigrationResult {
        if let Some(package_id) = self.bundled_replacement_id(legacy) {
            return self.replace_bundled_legacy(legacy, &package_id);
        }
        let mut result = LegacyMigrationResult {
            legacy_name: legacy.legacy_name.clone(),
            ..Default::default()
        };
        let Some(text) = read_file_text(&legacy.manifest_path, 1024 * 1024) else {
            result.error = "legacy manifest is missing or invalid".to_owned();
            return result;
        };
        let root = match parse_json(&text) {
            Ok(root) if root.is_object() => root,
            _ => {
                result.error = "legacy manifest is missing or invalid".to_owned();
                return result;
            }
        };
        let id = match preferred_id {
            Some(id) if WidgetPackageValidator::is_uuid(id) => id.to_owned(),
            _ => Self::generate_uuid(),
        };
        let stem = legacy
            .script_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let slug: String = lower(&stem)
            .chars()
            .map(|ch| {
                if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' {
                    ch
                } else {
                    '-'
                }
            })
            .collect();
        let mut version = "1.0.0".to_owned();
        read_string(&root, "version", &mut version);
        if !WidgetPackageValidator::is_semver(&version) {
            version = "1.0.0".to_owned();
        }
        let mut manifest = PackageManifest {
            schema_version: K_PACKAGE_SCHEMA_VERSION,
            id,
            slug,
            version,
            api_version: K_HOST_API_VERSION,
            data_version: 1,
            entry: "main.lua".to_owned(),
            ..Default::default()
        };
        read_string(&root, "minHostVersion", &mut manifest.min_host_version);
        read_string(&root, "name", &mut manifest.name);
        read_string(&root, "description", &mut manifest.description);
        read_string(&root, "publisher", &mut manifest.author);
        read_string(&root, "license", &mut manifest.license);
        read_size(
            &root,
            "defaultSize",
            &mut manifest.default_columns,
            &mut manifest.default_rows,
        );
        read_size(
            &root,
            "minSize",
            &mut manifest.min_columns,
            &mut manifest.min_rows,
        );
        read_size(
            &root,
            "maxSize",
            &mut manifest.max_columns,
            &mut manifest.max_rows,
        );
        let mut arrays_valid = true;
        manifest.permissions = read_string_array(&root, "permissions", &mut arrays_valid);
        manifest.network_domains =
            read_string_array(&root, "networkDomains", &mut arrays_valid);
        if manifest.name.is_empty() {
            manifest.name = manifest.slug.clone();
        }
        let staging = self.create_staging_path("migration");
        let mut stage_error = String::new();
        let staged = (|| -> bool {
            if let Err(err) = fs::create_dir_all(&staging) {
                stage_error = format!("cannot stage legacy package: {err}");
                return false;
            }
            if let Err(err) = fs::copy(&legacy.script_path, staging.join("main.lua")) {
                stage_error = format!("cannot stage legacy package: {err}");
                return false;
            }
            if !atomic_write(
                &staging.join("widget.json"),
                manifest_json(&manifest).as_bytes(),
                &mut stage_error,
            ) {
                if stage_error.is_empty() {
                    stage_error = "cannot stage legacy package".to_owned();
                }
                return false;
            }
            true
        })();
        if !staged {
            result.error = if stage_error.is_empty() {
                "cannot stage legacy package".to_owned()
            } else {
                stage_error
            };
            return result;
        }
        result.report = self
            .validator
            .validate_directory(&staging, Some(&mut manifest));
        if !result.report.ok() {
            result.error = "migrated package failed validation".to_owned();
            let quarantine = self
                .paths
                .quarantine
                .join(format!("migration-{stem}-{}", timestamp()));
            let _ = fs::rename(&staging, quarantine);
            return result;
        }
        result.backup_directory = self
            .paths
            .migrations
            .join(format!("{}-{stem}", timestamp()));
        let backup_ok = (|| -> Result<(), std::io::Error> {
            fs::create_dir_all(&result.backup_directory)?;
            if let Some(name) = legacy.script_path.file_name() {
                fs::copy(&legacy.script_path, result.backup_directory.join(name))?;
            }
            if let Some(name) = legacy.manifest_path.file_name() {
                fs::copy(&legacy.manifest_path, result.backup_directory.join(name))?;
            }
            Ok(())
        })();
        if let Err(err) = backup_ok {
            result.error = format!("cannot create migration backup: {err}");
            return result;
        }
        let mut installed = InstalledPackage::default();
        if !self.commit_staged_package(
            &staging,
            &manifest,
            &PackageSourceRef {
                provider_id: "legacy-import".to_owned(),
                external_item_id: legacy.legacy_name.clone(),
            },
            false,
            false,
            &mut installed,
            &mut result.error,
        ) {
            return result;
        }
        result.ok = true;
        result.package_id = manifest.id.clone();
        let _ = fs::remove_file(&legacy.script_path);
        let _ = fs::remove_file(&legacy.manifest_path);
        result
    }

    pub fn sha256_file(path: &Path) -> String {
        let Ok(mut file) = fs::File::open(path) else {
            return String::new();
        };
        use std::io::Read;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => hasher.update(&buffer[..count]),
                Err(_) => return String::new(),
            }
        }
        let digest = hasher.finalize();
        let mut out = String::with_capacity(64);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in digest {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }

    pub fn generate_uuid() -> String {
        let Ok(guid) = (unsafe { CoCreateGuid() }) else {
            return String::new();
        };
        lower(&format!(
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            guid.data1,
            guid.data2,
            guid.data3,
            guid.data4[0],
            guid.data4[1],
            guid.data4[2],
            guid.data4[3],
            guid.data4[4],
            guid.data4[5],
            guid.data4[6],
            guid.data4[7]
        ))
    }
}

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            buffer: [0; 64],
            buffer_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buffer_len > 0 {
            let take = (64 - self.buffer_len).min(data.len());
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            data = &data[take..];
            if self.buffer_len == 64 {
                let block = self.buffer;
                self.process_block(&block);
                self.buffer_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.process_block(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffer_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;
        if self.buffer_len > 56 {
            for byte in &mut self.buffer[self.buffer_len..64] {
                *byte = 0;
            }
            let block = self.buffer;
            self.process_block(&block);
            self.buffer_len = 0;
        }
        for byte in &mut self.buffer[self.buffer_len..56] {
            *byte = 0;
        }
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        self.process_block(&block);
        let mut digest = [0u8; 32];
        for (index, word) in self.state.iter().enumerate() {
            digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        digest
    }

    fn process_block(&mut self, block: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1,
            0x923f_82a4, 0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3,
            0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786,
            0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
            0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147,
            0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13,
            0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
            0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
            0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a,
            0x5b9c_ca4f, 0x682e_6ff3, 0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208,
            0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
        ];
        let mut w = [0u32; 64];
        for index in 0..16 {
            w[index] = u32::from_be_bytes([
                block[index * 4],
                block[index * 4 + 1],
                block[index * 4 + 2],
                block[index * 4 + 3],
            ]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

/// Mirrors `BuiltinPackageSource`.
pub struct BuiltinPackageSource<'a> {
    manager: &'a WidgetPackageManager,
}

impl<'a> BuiltinPackageSource<'a> {
    pub fn new(manager: &'a WidgetPackageManager) -> Self {
        Self { manager }
    }
}

impl IWidgetPackageSource for BuiltinPackageSource<'_> {
    fn provider_id(&self) -> String {
        "builtin".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            query: true,
            details: true,
            versions: true,
            updates: false,
            publishing: false,
            progress: false,
        }
    }

    fn status(&mut self) -> ProviderStatus {
        ProviderStatus {
            available: true,
            message: "built-in packages are available".to_owned(),
        }
    }

    fn query(&mut self, query: &PackageQuery, error: &mut String) -> Vec<PackageDetails> {
        error.clear();
        let mut result = Vec::new();
        let mut matched: usize = 0;
        for package in self.manager.list_packages() {
            if !package.builtin {
                continue;
            }
            let manifest = localized_manifest(package.manifest.clone(), &query.locale);
            if !query_matches(&manifest, query) {
                continue;
            }
            if matched < query.offset {
                matched += 1;
                continue;
            }
            matched += 1;
            if result.len() >= query.limit {
                break;
            }
            result.push(PackageDetails {
                manifest,
                source: package.source.clone(),
                versions: vec![package.manifest.version.clone()],
                withdrawn: false,
            });
        }
        result
    }

    fn get_details(
        &mut self,
        external_item_id: &str,
        error: &mut String,
    ) -> Option<PackageDetails> {
        error.clear();
        for package in self.manager.list_packages() {
            if package.builtin
                && (package.manifest.id == external_item_id
                    || package.source.external_item_id == external_item_id)
            {
                return Some(PackageDetails {
                    manifest: package.manifest.clone(),
                    source: package.source.clone(),
                    versions: vec![package.manifest.version.clone()],
                    withdrawn: false,
                });
            }
        }
        *error = "built-in package not found".to_owned();
        None
    }

    fn materialize(
        &mut self,
        external_item_id: &str,
        version: &str,
        destination: &Path,
        error: &mut String,
    ) -> Option<PackageArtifact> {
        for package in self.manager.list_packages() {
            if !package.builtin
                || package.manifest.version != version
                || (package.manifest.id != external_item_id
                    && package.source.external_item_id != external_item_id)
            {
                continue;
            }
            if let Err(err) = copy_tree(&package.root, destination) {
                *error = err.to_string();
                return None;
            }
            return Some(PackageArtifact {
                local_path: destination.to_path_buf(),
                package_id: package.manifest.id.clone(),
                version: package.manifest.version.clone(),
                sha256: String::new(),
            });
        }
        *error = "built-in package version not found".to_owned();
        None
    }

    fn check_updates(
        &mut self,
        installed: &[PackageVersionRef],
        error: &mut String,
    ) -> Vec<PackageUpdate> {
        let query = PackageQuery {
            limit: usize::MAX,
            ..Default::default()
        };
        let entries = self.query(&query, error);
        find_available_updates(&entries, installed)
    }
}

/// Mirrors `LocalDirectorySource`.
pub struct LocalDirectorySource {
    root: PathBuf,
    validator: WidgetPackageValidator,
}

impl LocalDirectorySource {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            validator: WidgetPackageValidator::new(),
        }
    }
}

impl IWidgetPackageSource for LocalDirectorySource {
    fn provider_id(&self) -> String {
        "local-directory".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            query: true,
            details: true,
            versions: true,
            updates: true,
            publishing: false,
            progress: false,
        }
    }

    fn status(&mut self) -> ProviderStatus {
        match fs::metadata(&self.root) {
            Ok(metadata) if metadata.is_dir() => ProviderStatus {
                available: true,
                message: "directory is available".to_owned(),
            },
            Ok(_) => ProviderStatus {
                available: false,
                message: "directory is unavailable".to_owned(),
            },
            Err(err) => ProviderStatus {
                available: false,
                message: err.to_string(),
            },
        }
    }

    fn query(&mut self, query: &PackageQuery, error: &mut String) -> Vec<PackageDetails> {
        error.clear();
        let mut result = Vec::new();
        let mut matched: usize = 0;
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) => {
                *error = err.to_string();
                return result;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    *error = err.to_string();
                    return result;
                }
            };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let mut manifest = PackageManifest::default();
            if !self
                .validator
                .validate_directory(&path, Some(&mut manifest))
                .ok()
            {
                continue;
            }
            manifest = localized_manifest(manifest, &query.locale);
            if !query_matches(&manifest, query) {
                continue;
            }
            if matched < query.offset {
                matched += 1;
                continue;
            }
            matched += 1;
            if result.len() >= query.limit {
                break;
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            result.push(PackageDetails {
                versions: vec![manifest.version.clone()],
                manifest,
                source: PackageSourceRef {
                    provider_id: self.provider_id(),
                    external_item_id: name,
                },
                withdrawn: false,
            });
        }
        result
    }

    fn get_details(
        &mut self,
        external_item_id: &str,
        error: &mut String,
    ) -> Option<PackageDetails> {
        let mut manifest = PackageManifest::default();
        let directory = self.root.join(external_item_id);
        if !self
            .validator
            .validate_directory(&directory, Some(&mut manifest))
            .ok()
        {
            *error = "local package not found or invalid".to_owned();
            return None;
        }
        Some(PackageDetails {
            versions: vec![manifest.version.clone()],
            manifest,
            source: PackageSourceRef {
                provider_id: self.provider_id(),
                external_item_id: external_item_id.to_owned(),
            },
            withdrawn: false,
        })
    }

    fn materialize(
        &mut self,
        external_item_id: &str,
        version: &str,
        destination: &Path,
        error: &mut String,
    ) -> Option<PackageArtifact> {
        let details = self.get_details(external_item_id, error)?;
        if details.manifest.version != version {
            return None;
        }
        if let Err(err) = copy_tree(&self.root.join(external_item_id), destination) {
            *error = err.to_string();
            return None;
        }
        Some(PackageArtifact {
            local_path: destination.to_path_buf(),
            package_id: details.manifest.id,
            version: version.to_owned(),
            sha256: String::new(),
        })
    }

    fn check_updates(
        &mut self,
        installed: &[PackageVersionRef],
        error: &mut String,
    ) -> Vec<PackageUpdate> {
        let query = PackageQuery {
            limit: usize::MAX,
            ..Default::default()
        };
        let entries = self.query(&query, error);
        find_available_updates(&entries, installed)
    }
}

/// Mirrors `StaticCatalogSource`.
pub struct StaticCatalogSource {
    catalog_path: PathBuf,
}

impl StaticCatalogSource {
    pub fn new(catalog_path: PathBuf) -> Self {
        Self { catalog_path }
    }

    fn read_catalog(
        &self,
        entries: &mut Vec<PackageDetails>,
        artifacts: &mut HashMap<String, PackageArtifact>,
        error: &mut String,
    ) -> bool {
        let Some(text) = read_file_text(&self.catalog_path, 8 * 1024 * 1024) else {
            *error = "catalog is offline or unreadable".to_owned();
            return false;
        };
        let root = match parse_json(&text) {
            Ok(root) if root.is_object() => root,
            Ok(_) => {
                *error = "invalid static catalog: ".to_owned();
                return false;
            }
            Err(parse_error) => {
                *error = format!("invalid static catalog: {parse_error}");
                return false;
            }
        };
        let Some(packages) = root.find("packages") else {
            return true;
        };
        if !packages.is_array() {
            return true;
        }
        for value in &packages.array {
            if !value.is_object() {
                continue;
            }
            let mut detail = PackageDetails::default();
            read_string(value, "id", &mut detail.manifest.id);
            read_string(value, "slug", &mut detail.manifest.slug);
            read_string(value, "version", &mut detail.manifest.version);
            read_string(value, "name", &mut detail.manifest.name);
            read_string(value, "description", &mut detail.manifest.description);
            read_string(value, "author", &mut detail.manifest.author);
            read_string(value, "license", &mut detail.manifest.license);
            read_string(
                value,
                "minHostVersion",
                &mut detail.manifest.min_host_version,
            );
            read_integer(value, "apiVersion", &mut detail.manifest.api_version);
            read_integer(value, "dataVersion", &mut detail.manifest.data_version);
            let mut arrays_valid = true;
            detail.manifest.permissions =
                read_string_array(value, "permissions", &mut arrays_valid);
            detail.manifest.network_domains =
                read_string_array(value, "networkDomains", &mut arrays_valid);
            if let Some(locales) = value.find("locales") {
                if locales.is_object() {
                    for (locale, metadata) in &locales.object {
                        if !is_bcp47_tag(locale) || !metadata.is_object() {
                            continue;
                        }
                        let mut localized = LocalizedMetadata::default();
                        read_string(metadata, "title", &mut localized.title);
                        read_string(metadata, "description", &mut localized.description);
                        detail.manifest.locales.insert(locale.clone(), localized);
                    }
                }
            }
            read_string(value, "externalItemId", &mut detail.source.external_item_id);
            detail.source.provider_id = self.provider_id();
            let mut artifact = String::new();
            let mut sha256 = String::new();
            read_string(value, "artifact", &mut artifact);
            read_string(value, "sha256", &mut sha256);
            if detail.source.external_item_id.is_empty() {
                detail.source.external_item_id = detail.manifest.id.clone();
            }
            if arrays_valid
                && WidgetPackageValidator::is_uuid(&detail.manifest.id)
                && WidgetPackageValidator::is_semver(&detail.manifest.version)
                && WidgetPackageValidator::is_safe_relative_path(&PathBuf::from(&artifact))
                && is_sha256(&sha256)
            {
                detail.versions.push(detail.manifest.version.clone());
                let key = format!(
                    "{}\n{}",
                    detail.source.external_item_id, detail.manifest.version
                );
                let parent = self
                    .catalog_path
                    .parent()
                    .unwrap_or_else(|| Path::new(""));
                artifacts.insert(
                    key,
                    PackageArtifact {
                        local_path: parent.join(&artifact),
                        package_id: detail.manifest.id.clone(),
                        version: detail.manifest.version.clone(),
                        sha256: lower(&sha256),
                    },
                );
                entries.push(detail);
            }
        }
        true
    }
}

impl IWidgetPackageSource for StaticCatalogSource {
    fn provider_id(&self) -> String {
        "static-catalog".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            query: true,
            details: true,
            versions: true,
            updates: true,
            publishing: false,
            progress: false,
        }
    }

    fn status(&mut self) -> ProviderStatus {
        let mut entries = Vec::new();
        let mut artifacts = HashMap::new();
        let mut error = String::new();
        if !self.read_catalog(&mut entries, &mut artifacts, &mut error) {
            return ProviderStatus {
                available: false,
                message: error,
            };
        }
        ProviderStatus {
            available: true,
            message: "catalog is available".to_owned(),
        }
    }

    fn query(&mut self, query: &PackageQuery, error: &mut String) -> Vec<PackageDetails> {
        let mut entries = Vec::new();
        let mut artifacts = HashMap::new();
        if !self.read_catalog(&mut entries, &mut artifacts, error) {
            return Vec::new();
        }
        let mut grouped: Vec<PackageDetails> = Vec::new();
        for entry in entries {
            if let Some(existing) = grouped
                .iter_mut()
                .find(|value| value.source.external_item_id == entry.source.external_item_id)
            {
                if !existing.versions.contains(&entry.manifest.version) {
                    existing.versions.push(entry.manifest.version.clone());
                }
                if is_newer_semver(&entry.manifest.version, &existing.manifest.version) {
                    existing.manifest = entry.manifest;
                }
                continue;
            }
            grouped.push(entry);
        }
        let mut result = Vec::new();
        let mut matched: usize = 0;
        for mut entry in grouped {
            entry.manifest = localized_manifest(entry.manifest, &query.locale);
            if !query_matches(&entry.manifest, query) {
                continue;
            }
            if matched < query.offset {
                matched += 1;
                continue;
            }
            matched += 1;
            if result.len() >= query.limit {
                break;
            }
            result.push(entry);
        }
        result
    }

    fn get_details(
        &mut self,
        external_item_id: &str,
        error: &mut String,
    ) -> Option<PackageDetails> {
        let mut entries = Vec::new();
        let mut artifacts = HashMap::new();
        if !self.read_catalog(&mut entries, &mut artifacts, error) {
            return None;
        }
        let mut result: Option<PackageDetails> = None;
        for entry in entries {
            if entry.source.external_item_id != external_item_id {
                continue;
            }
            if let Some(found) = result.as_mut() {
                if !found.versions.contains(&entry.manifest.version) {
                    found.versions.push(entry.manifest.version.clone());
                }
                if is_newer_semver(&entry.manifest.version, &found.manifest.version) {
                    found.manifest = entry.manifest;
                }
                continue;
            }
            result = Some(entry);
        }
        if result.is_some() {
            return result;
        }
        *error = "catalog item not found".to_owned();
        None
    }

    fn get_version_details(
        &mut self,
        external_item_id: &str,
        version: &str,
        error: &mut String,
    ) -> Option<PackageDetails> {
        let mut entries = Vec::new();
        let mut artifacts = HashMap::new();
        if !self.read_catalog(&mut entries, &mut artifacts, error) {
            return None;
        }
        for entry in entries {
            if entry.source.external_item_id == external_item_id
                && entry.manifest.version == version
            {
                return Some(entry);
            }
        }
        *error = "catalog item version not found".to_owned();
        None
    }

    fn materialize(
        &mut self,
        external_item_id: &str,
        version: &str,
        destination: &Path,
        error: &mut String,
    ) -> Option<PackageArtifact> {
        let mut entries = Vec::new();
        let mut artifacts = HashMap::new();
        if !self.read_catalog(&mut entries, &mut artifacts, error) {
            return None;
        }
        for entry in entries {
            if entry.source.external_item_id != external_item_id
                || entry.manifest.version != version
            {
                continue;
            }
            let key = format!("{external_item_id}\n{version}");
            let Some(artifact) = artifacts.get(&key) else {
                break;
            };
            if let Err(err) = fs::copy(&artifact.local_path, destination) {
                *error = err.to_string();
                return None;
            }
            let sha256 = WidgetPackageManager::sha256_file(destination);
            if sha256 != artifact.sha256 {
                let _ = fs::remove_file(destination);
                *error = "catalog artifact SHA-256 mismatch".to_owned();
                return None;
            }
            return Some(PackageArtifact {
                local_path: destination.to_path_buf(),
                package_id: entry.manifest.id,
                version: version.to_owned(),
                sha256,
            });
        }
        *error = "catalog artifact not found".to_owned();
        None
    }

    fn check_updates(
        &mut self,
        installed: &[PackageVersionRef],
        error: &mut String,
    ) -> Vec<PackageUpdate> {
        let query = PackageQuery {
            limit: usize::MAX,
            ..Default::default()
        };
        let entries = self.query(&query, error);
        find_available_updates(&entries, installed)
    }
}

#[derive(Default)]
struct CatalogRecord {
    id: String,
    slug: String,
    version: String,
    external_id: String,
    name: String,
    description: String,
    author: String,
    license: String,
    min_host_version: String,
    api_version: i32,
    data_version: i32,
    permissions: Vec<String>,
    network_domains: Vec<String>,
    locales: HashMap<String, LocalizedMetadata>,
    tags: Vec<String>,
    change_notes: String,
    artifact: String,
    sha256: String,
}

/// Mirrors `LocalCatalogPublisher`.
pub struct LocalCatalogPublisher {
    catalog_directory: PathBuf,
}

impl LocalCatalogPublisher {
    pub fn new(catalog_directory: PathBuf) -> Self {
        Self { catalog_directory }
    }
}

impl IWidgetPackagePublisher for LocalCatalogPublisher {
    fn provider_id(&self) -> String {
        "local-catalog".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            query: false,
            details: false,
            versions: false,
            updates: false,
            publishing: true,
            progress: true,
        }
    }

    fn publish(&mut self, request: &PublishRequest) -> PublishResult {
        let mut result = PublishResult::default();
        if !WidgetPackageValidator::is_uuid(&request.artifact.package_id)
            || !WidgetPackageValidator::is_semver(&request.artifact.version)
        {
            result.error = "artifact identity is invalid".to_owned();
            return result;
        }
        let validation_manager = WidgetPackageManager::new(PackagePaths::default());
        let mut published_manifest = PackageManifest::default();
        let validation = validation_manager.validate_archive(
            &request.artifact.local_path,
            Some(&mut published_manifest),
        );
        if !validation.ok()
            || published_manifest.id != request.artifact.package_id
            || published_manifest.version != request.artifact.version
        {
            result.error = "publish artifact failed package validation".to_owned();
            return result;
        }
        let external_id = request
            .external_item_id
            .clone()
            .unwrap_or_else(|| request.artifact.package_id.clone());
        let relative = PathBuf::from("packages").join(format!(
            "{}-{}.npwidget",
            request.artifact.package_id, request.artifact.version
        ));
        let target = self.catalog_directory.join(&relative);
        let actual_sha256 = WidgetPackageManager::sha256_file(&request.artifact.local_path);
        if actual_sha256.is_empty() {
            result.error = "cannot hash the publish artifact".to_owned();
            return result;
        }
        if !request.artifact.sha256.is_empty()
            && actual_sha256 != lower(&request.artifact.sha256)
        {
            result.error = "artifact SHA-256 does not match the publish request".to_owned();
            return result;
        }
        if !copy_artifact_with_progress(
            &request.artifact.local_path,
            &target,
            request.progress.as_deref(),
            &mut result.error,
        ) {
            return result;
        }
        let mut records: Vec<CatalogRecord> = Vec::new();
        let catalog_path = self.catalog_directory.join("catalog.json");
        if let Some(existing_text) = read_file_text(&catalog_path, 8 * 1024 * 1024) {
            if let Ok(existing_root) = parse_json(&existing_text) {
                if existing_root.is_object() {
                    if let Some(packages) = existing_root.find("packages") {
                        if packages.is_array() {
                            for value in &packages.array {
                                if !value.is_object() {
                                    continue;
                                }
                                let mut record = CatalogRecord::default();
                                read_string(value, "id", &mut record.id);
                                read_string(value, "slug", &mut record.slug);
                                read_string(value, "version", &mut record.version);
                                read_string(
                                    value,
                                    "externalItemId",
                                    &mut record.external_id,
                                );
                                read_string(value, "name", &mut record.name);
                                read_string(
                                    value,
                                    "description",
                                    &mut record.description,
                                );
                                read_string(value, "author", &mut record.author);
                                read_string(value, "license", &mut record.license);
                                read_string(
                                    value,
                                    "minHostVersion",
                                    &mut record.min_host_version,
                                );
                                read_integer(
                                    value,
                                    "apiVersion",
                                    &mut record.api_version,
                                );
                                read_integer(
                                    value,
                                    "dataVersion",
                                    &mut record.data_version,
                                );
                                let mut arrays_valid = true;
                                record.permissions = read_string_array(
                                    value,
                                    "permissions",
                                    &mut arrays_valid,
                                );
                                record.network_domains = read_string_array(
                                    value,
                                    "networkDomains",
                                    &mut arrays_valid,
                                );
                                if let Some(locales) = value.find("locales") {
                                    if locales.is_object() {
                                        for (locale, metadata) in &locales.object {
                                            if !is_bcp47_tag(locale) || !metadata.is_object() {
                                                continue;
                                            }
                                            let mut localized = LocalizedMetadata::default();
                                            read_string(
                                                metadata,
                                                "title",
                                                &mut localized.title,
                                            );
                                            read_string(
                                                metadata,
                                                "description",
                                                &mut localized.description,
                                            );
                                            record.locales.insert(locale.clone(), localized);
                                        }
                                    }
                                }
                                record.tags =
                                    read_string_array(value, "tags", &mut arrays_valid);
                                read_string(
                                    value,
                                    "changeNotes",
                                    &mut record.change_notes,
                                );
                                read_string(value, "artifact", &mut record.artifact);
                                read_string(value, "sha256", &mut record.sha256);
                                if WidgetPackageValidator::is_uuid(&record.id)
                                    && WidgetPackageValidator::is_semver(&record.version)
                                    && !record.external_id.is_empty()
                                {
                                    records.push(record);
                                }
                            }
                        }
                    }
                }
            }
        }
        records.retain(|record| {
            !(record.external_id == external_id
                && record.version == request.artifact.version)
        });
        records.push(CatalogRecord {
            id: request.artifact.package_id.clone(),
            slug: published_manifest.slug.clone(),
            version: request.artifact.version.clone(),
            external_id: external_id.clone(),
            name: request.title.clone(),
            description: request.description.clone(),
            author: published_manifest.author.clone(),
            license: published_manifest.license.clone(),
            min_host_version: published_manifest.min_host_version.clone(),
            api_version: published_manifest.api_version,
            data_version: published_manifest.data_version,
            permissions: published_manifest.permissions.clone(),
            network_domains: published_manifest.network_domains.clone(),
            locales: published_manifest.locales.clone(),
            tags: request.tags.clone(),
            change_notes: request.change_notes.clone(),
            artifact: path_utf8(&relative),
            sha256: actual_sha256,
        });
        records.sort_by(|left, right| {
            (left.external_id.as_str(), left.version.as_str())
                .cmp(&(right.external_id.as_str(), right.version.as_str()))
        });
        let mut out = String::new();
        out.push_str("{\n  \"schemaVersion\": 1,\n  \"packages\": [");
        for (index, record) in records.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("\n    {\"id\":\"");
            out.push_str(&json_escape(&record.id));
            out.push_str("\",\"slug\":\"");
            out.push_str(&json_escape(&record.slug));
            out.push_str("\",\"version\":\"");
            out.push_str(&json_escape(&record.version));
            out.push_str("\",\"externalItemId\":\"");
            out.push_str(&json_escape(&record.external_id));
            out.push_str("\",\"name\":\"");
            out.push_str(&json_escape(&record.name));
            out.push_str("\",\"description\":\"");
            out.push_str(&json_escape(&record.description));
            out.push_str("\",\"author\":\"");
            out.push_str(&json_escape(&record.author));
            out.push_str("\",\"license\":\"");
            out.push_str(&json_escape(&record.license));
            out.push_str("\",\"minHostVersion\":\"");
            out.push_str(&json_escape(&record.min_host_version));
            out.push_str("\",\"apiVersion\":");
            out.push_str(&record.api_version.to_string());
            out.push_str(",\"dataVersion\":");
            out.push_str(&record.data_version.to_string());
            out.push_str(",\"permissions\":[");
            for (permission_index, permission) in record.permissions.iter().enumerate() {
                if permission_index > 0 {
                    out.push(',');
                }
                out.push('"');
                out.push_str(&json_escape(permission));
                out.push('"');
            }
            out.push_str("],\"networkDomains\":[");
            for (domain_index, domain) in record.network_domains.iter().enumerate() {
                if domain_index > 0 {
                    out.push(',');
                }
                out.push('"');
                out.push_str(&json_escape(domain));
                out.push('"');
            }
            out.push_str("],\"locales\":{");
            let mut locale_names: Vec<&String> = record.locales.keys().collect();
            locale_names.sort();
            for (locale_index, name) in locale_names.iter().enumerate() {
                if locale_index > 0 {
                    out.push(',');
                }
                let Some(metadata) = record.locales.get(*name) else {
                    continue;
                };
                out.push('"');
                out.push_str(&json_escape(name));
                out.push_str("\":{\"title\":\"");
                out.push_str(&json_escape(&metadata.title));
                out.push_str("\",\"description\":\"");
                out.push_str(&json_escape(&metadata.description));
                out.push_str("\"}");
            }
            out.push_str("},\"tags\":[");
            for (tag_index, tag) in record.tags.iter().enumerate() {
                if tag_index > 0 {
                    out.push(',');
                }
                out.push('"');
                out.push_str(&json_escape(tag));
                out.push('"');
            }
            out.push_str("],\"changeNotes\":\"");
            out.push_str(&json_escape(&record.change_notes));
            out.push_str("\",\"artifact\":\"");
            out.push_str(&json_escape(&record.artifact));
            out.push_str("\",\"sha256\":\"");
            out.push_str(&json_escape(&record.sha256));
            out.push_str("\"}");
        }
        if !records.is_empty() {
            out.push('\n');
        }
        out.push_str("  ]\n}\n");
        let mut error = String::new();
        if !atomic_write(&catalog_path, out.as_bytes(), &mut error) {
            result.error = error;
            return result;
        }
        result.ok = true;
        result.external_item_id = external_id;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_legacy() {
        assert_eq!(K_PACKAGE_SCHEMA_VERSION, 1);
        assert_eq!(K_HOST_API_VERSION, 1);
        assert_eq!(K_MAX_ARCHIVE_BYTES, 20 * 1024 * 1024);
        assert_eq!(K_MAX_EXTRACTED_BYTES, 64 * 1024 * 1024);
        assert_eq!(K_MAX_ENTRY_LUA_BYTES, 1024 * 1024);
        assert_eq!(K_MAX_PREVIEW_BYTES, 2 * 1024 * 1024);
        assert_eq!(K_MAX_PACKAGE_FILES, 512);
    }

    #[test]
    fn deployment_paths_are_relative_to_executable_and_data() {
        let paths = PackagePaths::for_current_deployment();
        let executable = get_executable_directory_path();
        let data = get_data_directory_path();
        assert_eq!(paths.builtin, executable.join("widgets"));
        assert_eq!(paths.installed, data.join("widgets").join("installed"));
        assert_eq!(paths.development, data.join("widgets").join("dev"));
        assert_eq!(paths.staging, data.join("widgets").join("staging"));
        assert_eq!(paths.quarantine, data.join("widgets").join("quarantine"));
        assert_eq!(paths.migrations, data.join("widgets").join("migrations"));
        assert_eq!(paths.registry, data.join("widgets").join("packages.json"));
    }
    #[test]
    fn uuid_and_semver_rules_match_legacy() {
        assert!(WidgetPackageValidator::is_uuid(
            "11111111-1111-4111-8111-111111111111"
        ));
        assert!(!WidgetPackageValidator::is_uuid("not-a-uuid"));
        assert!(WidgetPackageValidator::is_semver("1.2.3"));
        assert!(WidgetPackageValidator::is_semver("1.2.3-beta.1+build.5"));
        assert!(!WidgetPackageValidator::is_semver("1.2"));
        assert!(!WidgetPackageValidator::is_semver("1.02.3"));
        assert!(!WidgetPackageValidator::is_semver("1.2.3-01"));
        assert!(is_newer_semver("1.0.1", "1.0.0"));
        assert!(is_newer_semver("1.0.0", "1.0.0-beta"));
        assert!(!is_newer_semver("1.0.0-beta", "1.0.0"));
        assert!(is_newer_semver("1.0.0-beta.2", "1.0.0-beta.1"));
        assert!(WidgetPackageValidator::is_newer_semver("2.0.0", "1.9.9"));
        assert!(!WidgetPackageValidator::is_newer_semver("bad", "1.0.0"));
    }

    #[test]
    fn sha256_known_vector() {
        let root = std::env::temp_dir().join(format!(
            "np-widget-sha-{}",
            WidgetPackageManager::generate_uuid()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("abc.txt");
        fs::write(&path, b"abc").unwrap();
        assert_eq!(
            WidgetPackageManager::sha256_file(&path),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = fs::remove_dir_all(&root);
    }

    fn test_paths(root: &Path) -> PackagePaths {
        let data = root.join("data");
        PackagePaths {
            builtin: root.join("widgets"),
            installed: data.join("installed"),
            development: data.join("dev"),
            staging: data.join("staging"),
            quarantine: data.join("quarantine"),
            migrations: data.join("migrations"),
            registry: data.join("packages.json"),
        }
    }

    #[test]
    fn install_export_and_extract_roundtrip() {
        let root = std::env::temp_dir().join(format!(
            "np-widget-test-{}",
            WidgetPackageManager::generate_uuid()
        ));
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        let manifest = r#"{
  "schemaVersion": 1,
  "id": "11111111-1111-4111-8111-111111111111",
  "slug": "sample-widget",
  "version": "1.0.0",
  "apiVersion": 1,
  "dataVersion": 1,
  "entry": "main.lua",
  "name": "Sample",
  "description": "Sample widget",
  "license": "MIT",
  "permissions": ["desktop.read"]
}"#;
        fs::write(source.join("widget.json"), manifest).unwrap();
        fs::write(source.join("main.lua"), "return {}\n").unwrap();

        let paths = test_paths(&root.join("one"));
        let mut manager = WidgetPackageManager::new(paths);
        let mut error = String::new();
        assert!(manager.initialize(&mut error), "{error}");
        let mut installed = InstalledPackage::default();
        let mut report = ValidationReport::default();
        let source_ref = PackageSourceRef {
            provider_id: "local-directory".to_owned(),
            external_item_id: "source".to_owned(),
        };
        assert!(
            manager.install_directory(
                &source,
                &source_ref,
                true,
                &mut installed,
                &mut report,
                &mut error,
                false,
                None,
            ),
            "{error} {report:?}"
        );
        assert_eq!(installed.manifest.id, "11111111-1111-4111-8111-111111111111");
        let entry = manager.resolve_entry(&installed.manifest.id).unwrap();
        assert!(manager.resolve_entry_path(&entry).is_some());

        let archive = root.join("sample.npwidget");
        let mut artifact = PackageArtifact::default();
        assert!(manager.export_archive(
            &installed.manifest.id,
            &archive,
            &mut artifact,
            &mut report,
            &mut error,
        ));
        assert_eq!(artifact.package_id, installed.manifest.id);
        assert_eq!(artifact.sha256.len(), 64);
        assert!(manager.validate_archive(&archive, None).ok());

        let paths2 = test_paths(&root.join("two"));
        let mut manager2 = WidgetPackageManager::new(paths2);
        assert!(manager2.initialize(&mut error), "{error}");
        let mut installed2 = InstalledPackage::default();
        let mut report2 = ValidationReport::default();
        let mut error2 = String::new();
        assert!(manager2.install_archive(
            &archive,
            &source_ref,
            true,
            &mut installed2,
            &mut report2,
            &mut error2,
            false,
            None,
        ));
        assert_eq!(installed2.manifest.version, "1.0.0");
        let mut sha = String::new();
        assert!(manager2.set_enabled(&installed2.manifest.id, false, &mut sha));
        assert!(manager2.resolve(&installed2.manifest.id).is_none());
        assert!(manager2.uninstall(&installed2.manifest.id, &mut sha));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn manifest_settings_and_presets_parse_like_legacy() {
        let root = std::env::temp_dir().join(format!(
            "np-widget-settings-{}",
            WidgetPackageManager::generate_uuid()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("widget.json");
        fs::write(
            &path,
            r##"{
  "schemaVersion": 1,
  "id": "11111111-1111-4111-8111-111111111111",
  "slug": "settings-widget",
  "version": "1.0.0",
  "apiVersion": 1,
  "dataVersion": 1,
  "entry": "main.lua",
  "name": "Settings",
  "description": "Settings widget",
  "license": "MIT",
  "settings": [
    {"key": "accent", "label": "Accent", "type": "color", "default": "#336699"},
    {"key": "count", "label": "Count", "default": 3, "min": 1, "max": 9,
     "options": ["one", 2, "three"]},
    {"key": "cornerRadius", "label": "Radius", "default": 4},
    {"key": "missingLabel", "default": "x"}
  ],
  "presets": [
    {"id": "default", "label": "Default", "default": true,
     "values": {"accent": "#112233", "enabled": true, "cornerRadius": 8}},
    {"id": "compact", "name": "Compact", "values": {"accent": "#445566"}},
    {"id": "empty", "label": "Empty", "values": {}}
  ]
}"##,
        )
        .unwrap();
        let mut manifest = PackageManifest::default();
        let mut report = ValidationReport::default();
        assert!(
            WidgetPackageValidator.read_manifest(&path, &mut manifest, &mut report),
            "{report:?}"
        );
        assert_eq!(manifest.settings.len(), 2);
        assert_eq!(manifest.settings[0].key, "accent");
        assert_eq!(manifest.settings[0].default_value, "#336699");
        assert_eq!(manifest.settings[1].default_value, "3");
        assert_eq!(manifest.settings[1].min_value, 1.0);
        assert_eq!(manifest.settings[1].max_value, 9.0);
        assert_eq!(manifest.settings[1].options, vec!["one", "three"]);
        assert_eq!(manifest.settings[1].setting_type, "text");

        assert_eq!(manifest.presets.len(), 2);
        assert_eq!(manifest.presets[0].id, "default");
        assert!(manifest.presets[0].is_default);
        assert_eq!(
            manifest.presets[0].values.get("enabled").map(String::as_str),
            Some("1")
        );
        assert!(!manifest.presets[0].values.contains_key("cornerRadius"));
        assert_eq!(manifest.presets[1].label, "Compact");
        let _ = fs::remove_dir_all(&root);
    }
}
