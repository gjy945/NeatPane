//! Port of legacy `src/steam_workshop_source.h/.cpp`.
//!
//! Process-boundary package source for subscribed Steam Workshop items.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, ReadFile, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE};
use windows::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW,
    CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
};

use crate::data_paths::get_executable_directory_path;
use crate::json_value::{parse_json, JsonType, JsonValue};
use crate::steam_workshop_sync::SteamWorkshopSubscriptionSnapshot;
use crate::widget_package::{
    localize_package_manifest, query_matches, PackageArtifact, PackageDetails, PackageManifest,
    PackageQuery, PackageSourceRef, PackageUpdate, PackageVersionRef, ProviderCapabilities,
    ProviderStatus, WidgetPackageManager, WidgetPackageValidator, IWidgetPackageSource,
};

const MAXIMUM_BRIDGE_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const BRIDGE_FAILURE_EXIT_CODE: u32 = 5;
const BRIDGE_TIMEOUT_EXIT_CODE: u32 = 6;
const BRIDGE_STATUS_CACHE_SECONDS: u64 = 300;

#[derive(Default)]
struct UniqueHandle {
    value: HANDLE,
}

impl UniqueHandle {
    fn new(handle: HANDLE) -> Self {
        Self { value: handle }
    }

    fn is_valid(&self) -> bool {
        let raw = self.value.0 as isize;
        !self.value.0.is_null() && raw != -1
    }

    fn close(&mut self) {
        if self.is_valid() {
            unsafe {
                let _ = CloseHandle(self.value);
            }
        }
        self.value = HANDLE::default();
    }
}


impl Drop for UniqueHandle {
    fn drop(&mut self) {
        self.close();
    }
}

fn quote_argument(argument: &str) -> String {
    let mut result = String::from("\"");
    let mut backslashes: usize = 0;
    for character in argument.chars() {
        if character == '\\' {
            backslashes += 1;
            continue;
        }
        if character == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                result.push('\\');
            }
            result.push('"');
            backslashes = 0;
            continue;
        }
        for _ in 0..backslashes {
            result.push('\\');
        }
        backslashes = 0;
        result.push(character);
    }
    for _ in 0..(backslashes * 2) {
        result.push('\\');
    }
    result.push('"');
    result
}

fn build_command_line(executable: &Path, arguments: &[String]) -> String {
    let mut command_line = quote_argument(&executable.to_string_lossy());
    for argument in arguments {
        command_line.push(' ');
        command_line.push_str(&quote_argument(argument));
    }
    command_line
}

fn json_field<'a>(object: &'a JsonValue, key: &str, kind: JsonType) -> Option<&'a JsonValue> {
    let value = object.find(key)?;
    (value.kind == kind).then_some(value)
}

fn json_string(object: &JsonValue, key: &str) -> Option<String> {
    json_field(object, key, JsonType::String).map(|value| value.string.clone())
}

fn json_boolean(object: &JsonValue, key: &str) -> Option<bool> {
    json_field(object, key, JsonType::Boolean).map(|value| value.boolean)
}

fn json_uint32(object: &JsonValue, key: &str) -> Option<u32> {
    let value = json_field(object, key, JsonType::Number)?;
    if !value.number.is_finite()
        || value.number < 0.0
        || value.number.floor() != value.number
        || value.number > f64::from(u32::MAX)
    {
        return None;
    }
    Some(value.number as u32)
}

fn digits_only(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|ch| ch.is_ascii_digit())
}

fn split_external_item_id(
    external_item_id: &str,
    published_file_id: &mut String,
    owner_steam_id: &mut String,
) -> bool {
    match external_item_id.find('@') {
        Some(separator) => {
            *published_file_id = external_item_id[..separator].to_owned();
            *owner_steam_id = external_item_id[separator + 1..].to_owned();
        }
        None => {
            *published_file_id = external_item_id.to_owned();
            owner_steam_id.clear();
        }
    }
    digits_only(published_file_id) && (owner_steam_id.is_empty() || digits_only(owner_steam_id))
}

fn bound_external_item_id(published_file_id: &str, owner_steam_id: &str) -> String {
    if owner_steam_id.is_empty() {
        return published_file_id.to_owned();
    }
    format!("{published_file_id}@{owner_steam_id}")
}

fn path_wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn has_reparse_point(path: &Path) -> bool {
    let wide = path_wide(path);
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

fn contains_reparse_point(absolute_path: &Path) -> bool {
    let mut base = PathBuf::new();
    for component in absolute_path.components() {
        match component {
            std::path::Component::Prefix(prefix) => {
                base.push(prefix.as_os_str());
            }
            std::path::Component::RootDir => {
                base.push(component.as_os_str());
            }
            _ => {
                base.push(component.as_os_str());
                let wide = path_wide(&base);
                let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
                if attributes == INVALID_FILE_ATTRIBUTES
                    || (attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
                {
                    return true;
                }
            }
        }
    }
    false
}

fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|current| current.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

struct BridgeResult {
    exit_code: u32,
    output: Vec<u8>,
    final_object: JsonValue,
}

struct ResolvedItem {
    details: PackageDetails,
    artifact: PathBuf,
}

/// Mirrors `SteamWorkshopSource`.
pub struct SteamWorkshopSource {
    bridge_executable: PathBuf,
    validator: WidgetPackageValidator,
    cached_status: ProviderStatus,
    status_checked_at: Option<Instant>,
}

impl Default for SteamWorkshopSource {
    fn default() -> Self {
        Self::new()
    }
}

impl SteamWorkshopSource {
    pub fn new() -> Self {
        Self::with_bridge_executable(
            get_executable_directory_path().join("NeatPaneSteamBridge.exe"),
        )
    }

    pub fn with_bridge_executable(bridge_executable: PathBuf) -> Self {
        Self {
            bridge_executable,
            validator: WidgetPackageValidator::new(),
            cached_status: ProviderStatus::default(),
            status_checked_at: None,
        }
    }

    pub fn provider_id(&self) -> String {
        "steam-workshop".to_owned()
    }

    pub fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            query: true,
            details: true,
            versions: false,
            updates: true,
            publishing: false,
            progress: true,
        }
    }

    fn run_bridge(
        &self,
        arguments: &[String],
        timeout_seconds: i32,
        result: &mut BridgeResult,
        error: &mut String,
    ) -> bool {
        *result = BridgeResult {
            exit_code: u32::MAX,
            output: Vec::new(),
            final_object: JsonValue::default(),
        };
        if !self.bridge_executable.is_file() {
            *error = "NeatPaneSteamBridge.exe is missing".to_owned();
            return false;
        }
        if has_reparse_point(&self.bridge_executable) {
            *error = "Steam bridge executable cannot be a reparse point".to_owned();
            return false;
        }

        let security = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: true.into(),
        };
        let mut read_raw = HANDLE::default();
        let mut write_raw = HANDLE::default();
        if unsafe { CreatePipe(&mut read_raw, &mut write_raw, Some(&security), 0) }.is_err() {
            *error = "cannot create the Steam bridge output pipe".to_owned();
            return false;
        }
        let read_pipe = UniqueHandle::new(read_raw);
        let mut write_pipe = UniqueHandle::new(write_raw);
        if unsafe { SetHandleInformation(read_pipe.value, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) }
            .is_err()
        {
            *error = "cannot protect the Steam bridge output pipe".to_owned();
            return false;
        }

        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: unsafe { GetStdHandle(STD_INPUT_HANDLE) }.unwrap_or_default(),
            hStdOutput: write_pipe.value,
            hStdError: write_pipe.value,
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        let command_line_text = build_command_line(&self.bridge_executable, arguments);
        let mut command_line: Vec<u16> = command_line_text
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let executable_wide = path_wide(&self.bridge_executable);
        let working_directory = self
            .bridge_executable
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let working_wide: Vec<u16> = working_directory
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let created = unsafe {
            CreateProcessW(
                PCWSTR(executable_wide.as_ptr()),
                Some(PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                true,
                CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                None,
                PCWSTR(working_wide.as_ptr()),
                &startup,
                &mut process,
            )
        };
        if created.is_err() {
            *error = "cannot start NeatPaneSteamBridge.exe".to_owned();
            return false;
        }
        let process_handle = UniqueHandle::new(process.hProcess);
        let _thread_handle = UniqueHandle::new(process.hThread);
        write_pipe.close();

        let deadline = Instant::now() + Duration::from_secs(timeout_seconds.max(1) as u64);
        loop {
            let mut available: u32 = 0;
            if unsafe {
                PeekNamedPipe(
                    read_pipe.value,
                    None,
                    0,
                    None,
                    Some(&mut available),
                    None,
                )
            }
            .is_err()
            {
                if unsafe { WaitForSingleObject(process_handle.value, 0) } == WAIT_OBJECT_0 {
                    break;
                }
                *error = "cannot read Steam bridge output".to_owned();
                return false;
            }
            if available > 0 {
                let mut buffer = [0u8; 8192];
                let mut read: u32 = 0;
                let to_read = available.min(buffer.len() as u32) as usize;
                if unsafe {
                    ReadFile(
                        read_pipe.value,
                        Some(&mut buffer[..to_read]),
                        Some(&mut read),
                        None,
                    )
                }
                .is_err()
                {
                    *error = "cannot read Steam bridge output".to_owned();
                    return false;
                }
                if result.output.len() + read as usize > MAXIMUM_BRIDGE_OUTPUT_BYTES {
                    unsafe {
                        let _ = TerminateProcess(process_handle.value, BRIDGE_FAILURE_EXIT_CODE);
                        let _ = WaitForSingleObject(process_handle.value, 5000);
                    }
                    *error = "Steam bridge output exceeded its safety limit".to_owned();
                    return false;
                }
                result.output.extend_from_slice(&buffer[..read as usize]);
                continue;
            }
            if unsafe { WaitForSingleObject(process_handle.value, 0) } == WAIT_OBJECT_0 {
                break;
            }
            if Instant::now() >= deadline {
                unsafe {
                    let _ = TerminateProcess(process_handle.value, BRIDGE_TIMEOUT_EXIT_CODE);
                    let _ = WaitForSingleObject(process_handle.value, 5000);
                }
                *error = "Steam bridge operation timed out".to_owned();
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if unsafe { GetExitCodeProcess(process_handle.value, &mut result.exit_code) }.is_err() {
            *error = "cannot read Steam bridge exit code".to_owned();
            return false;
        }

        let mut end = result.output.len();
        let mut parsed = false;
        while end > 0 {
            while end > 0 && matches!(result.output[end - 1], b'\r' | b'\n') {
                end -= 1;
            }
            let newline = if end == 0 {
                None
            } else {
                result.output[..end]
                    .iter()
                    .rposition(|&byte| byte == b'\n')
            };
            let begin = newline.map(|index| index + 1).unwrap_or(0);
            let line = &result.output[begin..end];
            if !line.is_empty() {
                if let Ok(text) = std::str::from_utf8(line) {
                    if let Ok(parsed_value) = parse_json(text) {
                        if parsed_value.is_object() {
                            result.final_object = parsed_value;
                            parsed = true;
                            break;
                        }
                    }
                }
            }
            if begin == 0 {
                break;
            }
            end = begin - 1;
        }
        if !parsed {
            *error = "Steam bridge returned no valid JSON result".to_owned();
            return false;
        }
        if result.exit_code == 0 && json_boolean(&result.final_object, "ok").unwrap_or(false) {
            return true;
        }
        if let Some(error_object) = json_field(&result.final_object, "error", JsonType::Object) {
            if let Some(message) = json_string(error_object, "message") {
                *error = message;
            }
        }
        if error.is_empty() {
            if let Some(reason) = json_string(&result.final_object, "reason") {
                *error = reason;
            }
        }
        if error.is_empty() {
            *error = format!("Steam bridge exited with code {}", result.exit_code);
        }
        false
    }

    pub fn status(&mut self) -> ProviderStatus {
        let now = Instant::now();
        if let Some(checked_at) = self.status_checked_at {
            if now.duration_since(checked_at) < Duration::from_secs(BRIDGE_STATUS_CACHE_SECONDS) {
                return self.cached_status.clone();
            }
        }
        let mut result = BridgeResult {
            exit_code: u32::MAX,
            output: Vec::new(),
            final_object: JsonValue::default(),
        };
        let mut error = String::new();
        let status_ok = self.run_bridge(&["status".to_owned()], 5, &mut result, &mut error)
            && json_uint32(&result.final_object, "protocolVersion") == Some(1u32)
            && json_boolean(&result.final_object, "initialized").unwrap_or(false)
            && json_boolean(&result.final_object, "loggedOn").unwrap_or(false)
            && json_uint32(&result.final_object, "appId").unwrap_or(0) != 0;
        if status_ok {
            self.cached_status = ProviderStatus {
                available: true,
                message: "Steam Workshop subscriptions are available".to_owned(),
            };
        } else {
            if error.is_empty() {
                error = "Steam bridge is not logged on or uses an incompatible protocol".to_owned();
            }
            self.cached_status = ProviderStatus {
                available: false,
                message: error,
            };
        }
        self.status_checked_at = Some(now);
        self.cached_status.clone()
    }

    fn resolve_installed_folder(
        &self,
        published_file_id: &str,
        owner_steam_id: &str,
        folder: &Path,
        error: &mut String,
    ) -> Option<ResolvedItem> {
        let absolute_folder = absolute_path(folder);
        if absolute_folder.as_os_str().is_empty() || contains_reparse_point(&absolute_folder) {
            *error = "Steam Workshop install folder is unsafe or unavailable".to_owned();
            return None;
        }
        let canonical_folder = match fs::canonicalize(&absolute_folder) {
            Ok(path) => path,
            Err(_) => {
                *error = "Steam Workshop install folder is unsafe or unavailable".to_owned();
                return None;
            }
        };
        if !canonical_folder.is_dir() || has_reparse_point(&canonical_folder) {
            *error = "Steam Workshop install folder is unsafe or unavailable".to_owned();
            return None;
        }

        let mut artifact: Option<PathBuf> = None;
        let mut entry_count: usize = 0;
        let entries = match fs::read_dir(&canonical_folder) {
            Ok(entries) => entries,
            Err(_) => {
                *error = "Steam Workshop install folder is unsafe or unavailable".to_owned();
                return None;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                break;
            };
            entry_count += 1;
            let path = entry.path();
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.eq_ignore_ascii_case("package.npwidget") {
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if metadata.is_file()
                    && !metadata.file_type().is_symlink()
                    && !has_reparse_point(&path)
                {
                    artifact = Some(path);
                }
            }
        }
        if entry_count != 1 || artifact.is_none() {
            *error = "Workshop content must contain exactly one package.npwidget file".to_owned();
            return None;
        }
        let artifact = artifact.unwrap();
        let mut manifest = PackageManifest::default();
        let validation = self
            .validator
            .validate_archive(&artifact, Some(&mut manifest));
        if !validation.ok() {
            *error = format!(
                "Workshop component package failed validation: {}",
                validation.to_json()
            );
            return None;
        }
        let versions = vec![manifest.version.clone()];
        let details = PackageDetails {
            manifest,
            source: PackageSourceRef {
                provider_id: self.provider_id(),
                external_item_id: bound_external_item_id(published_file_id, owner_steam_id),
            },
            versions,
            withdrawn: false,
        };
        Some(ResolvedItem { details, artifact })
    }

    fn resolve_current(
        &self,
        external_item_id: &str,
        verify_owner: bool,
        error: &mut String,
    ) -> Option<ResolvedItem> {
        let mut published_file_id = String::new();
        let mut expected_owner = String::new();
        if !split_external_item_id(
            external_item_id,
            &mut published_file_id,
            &mut expected_owner,
        ) {
            *error = "invalid Steam Workshop external item identity".to_owned();
            return None;
        }
        let mut list_result = BridgeResult {
            exit_code: u32::MAX,
            output: Vec::new(),
            final_object: JsonValue::default(),
        };
        if !self.run_bridge(
            &[
                "workshop".to_owned(),
                "list-subscribed".to_owned(),
                "--details".to_owned(),
            ],
            40,
            &mut list_result,
            error,
        ) {
            return None;
        }
        let items = json_field(&list_result.final_object, "items", JsonType::Array);
        let app_id = json_uint32(&list_result.final_object, "appId");
        if items.is_none()
            || json_uint32(&list_result.final_object, "protocolVersion") != Some(1)
            || app_id.is_none()
            || app_id == Some(0)
        {
            *error = "Steam bridge returned an incompatible subscription result".to_owned();
            return None;
        }
        let app_id = app_id.unwrap();
        let items = items.unwrap();
        for item in &items.array {
            if !item.is_object()
                || json_string(item, "publishedFileId").unwrap_or_default() != published_file_id
            {
                continue;
            }
            let details = json_field(item, "details", JsonType::Object);
            if details.is_none()
                || json_uint32(details.unwrap(), "result") != Some(1)
                || json_uint32(details.unwrap(), "consumerAppId") != Some(app_id)
                || json_boolean(details.unwrap(), "banned").unwrap_or(true)
            {
                *error = "Steam Workshop item is banned or unavailable".to_owned();
                return None;
            }
            let details = details.unwrap();
            let owner_steam_id = json_string(details, "ownerSteamId").unwrap_or_default();
            if !digits_only(&owner_steam_id)
                || (verify_owner
                    && !expected_owner.is_empty()
                    && owner_steam_id != expected_owner)
            {
                *error = "Steam Workshop item owner identity changed".to_owned();
                return None;
            }
            if json_boolean(item, "needsUpdate").unwrap_or(true)
                || json_boolean(item, "downloading").unwrap_or(false)
                || json_boolean(item, "downloadPending").unwrap_or(false)
            {
                *error = "Steam Workshop item is still downloading or needs an update".to_owned();
                return None;
            }
            let install_info = json_field(item, "installInfo", JsonType::Object);
            let folder = install_info.and_then(|info| json_string(info, "folder"));
            let wide_folder = folder
                .filter(|value| !value.is_empty())
                .map(PathBuf::from);
            if install_info.is_none()
                || !json_boolean(install_info.unwrap(), "available").unwrap_or(false)
                || wide_folder.is_none()
            {
                *error = "Steam Workshop item has not finished installing".to_owned();
                return None;
            }
            return self.resolve_installed_folder(
                &published_file_id,
                &owner_steam_id,
                wide_folder.as_ref().unwrap(),
                error,
            );
        }
        *error = "Steam Workshop item is not subscribed".to_owned();
        None
    }

    pub fn query_subscriptions(
        &mut self,
        query: &PackageQuery,
        error: &mut String,
    ) -> SteamWorkshopSubscriptionSnapshot {
        let mut snapshot = SteamWorkshopSubscriptionSnapshot::default();
        let mut result = BridgeResult {
            exit_code: u32::MAX,
            output: Vec::new(),
            final_object: JsonValue::default(),
        };
        if !self.run_bridge(
            &[
                "workshop".to_owned(),
                "list-subscribed".to_owned(),
                "--details".to_owned(),
            ],
            40,
            &mut result,
            error,
        ) {
            snapshot.error = error.clone();
            return snapshot;
        }
        let items = json_field(&result.final_object, "items", JsonType::Array);
        let app_id = json_uint32(&result.final_object, "appId");
        if items.is_none()
            || json_uint32(&result.final_object, "protocolVersion") != Some(1)
            || app_id.is_none()
            || app_id == Some(0)
        {
            *error = "Steam bridge returned an incompatible subscription result".to_owned();
            snapshot.error = error.clone();
            return snapshot;
        }
        let app_id = app_id.unwrap();
        let items = items.unwrap();
        snapshot.authoritative = true;
        let mut matched: usize = 0;
        for item in &items.array {
            if !item.is_object() {
                continue;
            }
            let Some(published_file_id) = json_string(item, "publishedFileId") else {
                continue;
            };
            if !digits_only(&published_file_id) {
                continue;
            }
            snapshot
                .subscribed_published_file_ids
                .push(published_file_id.clone());
            let details = json_field(item, "details", JsonType::Object);
            if details.is_none()
                || json_uint32(details.unwrap(), "result") != Some(1)
                || json_uint32(details.unwrap(), "consumerAppId") != Some(app_id)
                || json_boolean(details.unwrap(), "banned").unwrap_or(true)
            {
                continue;
            }
            let Some(owner_steam_id) = json_string(details.unwrap(), "ownerSteamId") else {
                continue;
            };
            if !digits_only(&owner_steam_id) {
                continue;
            }
            if json_boolean(item, "needsUpdate").unwrap_or(true)
                || json_boolean(item, "downloading").unwrap_or(false)
                || json_boolean(item, "downloadPending").unwrap_or(false)
            {
                continue;
            }
            let install_info = json_field(item, "installInfo", JsonType::Object);
            let folder = install_info.and_then(|info| json_string(info, "folder"));
            let Some(folder) = folder.filter(|value| !value.is_empty()).map(PathBuf::from) else {
                continue;
            };
            if install_info.is_none()
                || !json_boolean(install_info.unwrap(), "available").unwrap_or(false)
            {
                continue;
            }
            let mut item_error = String::new();
            let Some(mut resolved) = self.resolve_installed_folder(
                &published_file_id,
                &owner_steam_id,
                &folder,
                &mut item_error,
            ) else {
                continue;
            };
            resolved.details.manifest =
                localize_package_manifest(resolved.details.manifest, &query.locale);
            if !query_matches(&resolved.details.manifest, query) {
                continue;
            }
            let current = matched;
            matched += 1;
            if current < query.offset {
                continue;
            }
            if snapshot.installable.len() < query.limit {
                snapshot.installable.push(resolved.details);
            }
        }
        error.clear();
        snapshot
    }
}

impl IWidgetPackageSource for SteamWorkshopSource {
    fn provider_id(&self) -> String {
        SteamWorkshopSource::provider_id(self)
    }

    fn capabilities(&self) -> ProviderCapabilities {
        SteamWorkshopSource::capabilities(self)
    }

    fn status(&mut self) -> ProviderStatus {
        SteamWorkshopSource::status(self)
    }

    fn query(&mut self, query: &PackageQuery, error: &mut String) -> Vec<PackageDetails> {
        let snapshot = self.query_subscriptions(query, error);
        snapshot.installable
    }

    fn get_details(
        &mut self,
        external_item_id: &str,
        error: &mut String,
    ) -> Option<PackageDetails> {
        let resolved = self.resolve_current(external_item_id, true, error)?;
        Some(resolved.details)
    }

    fn materialize(
        &mut self,
        external_item_id: &str,
        version: &str,
        destination: &Path,
        error: &mut String,
    ) -> Option<PackageArtifact> {
        let resolved = self.resolve_current(external_item_id, true, error)?;
        if resolved.details.manifest.version != version {
            *error = "Steam Workshop currently exposes a different package version".to_owned();
            return None;
        }
        if let Err(err) = fs::copy(&resolved.artifact, destination) {
            *error = format!("cannot copy the Workshop artifact into staging: {err}");
            return None;
        }
        let mut copied_manifest = PackageManifest::default();
        let copied_validation = self
            .validator
            .validate_archive(destination, Some(&mut copied_manifest));
        if !copied_validation.ok()
            || copied_manifest.id != resolved.details.manifest.id
            || copied_manifest.version != version
        {
            let _ = fs::remove_file(destination);
            *error = format!(
                "staged Workshop artifact failed validation: {}",
                copied_validation.to_json()
            );
            return None;
        }
        let sha256 = WidgetPackageManager::sha256_file(destination);
        if sha256.is_empty() {
            let _ = fs::remove_file(destination);
            *error = "cannot hash the staged Workshop artifact".to_owned();
            return None;
        }
        Some(PackageArtifact {
            local_path: destination.to_path_buf(),
            package_id: resolved.details.manifest.id,
            version: version.to_owned(),
            sha256,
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
        let available = self.query(&query, error);
        if !error.is_empty() {
            return Vec::new();
        }
        let mut updates = Vec::new();
        for current in installed {
            if let Some(found) = available.iter().find(|item| {
                item.manifest.id == current.package_id
                    && WidgetPackageValidator::is_newer_semver(
                        &item.manifest.version,
                        &current.version,
                    )
            }) {
                updates.push(PackageUpdate {
                    current: current.clone(),
                    available: found.clone(),
                });
            }
        }
        updates
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_quotes_like_legacy() {
        assert_eq!(quote_argument("plain"), "\"plain\"");
        assert_eq!(quote_argument("a b"), "\"a b\"");
        assert_eq!(quote_argument("a\\\"b"), "\"a\\\\\\\"b\"");
        assert_eq!(
            quote_argument("C:\\Program Files\\"),
            "\"C:\\Program Files\\\\\""
        );
        let line = build_command_line(Path::new("C:\\x\\bridge.exe"), &["workshop".to_owned()]);
        assert_eq!(line, "\"C:\\x\\bridge.exe\" \"workshop\"");
    }

    #[test]
    fn external_item_identity_splits_and_binds() {
        let mut published = String::new();
        let mut owner = String::new();
        assert!(split_external_item_id("123@456", &mut published, &mut owner));
        assert_eq!((published.as_str(), owner.as_str()), ("123", "456"));
        assert_eq!(bound_external_item_id("123", "456"), "123@456");
        assert_eq!(bound_external_item_id("123", ""), "123");
        assert!(!split_external_item_id("abc@456", &mut published, &mut owner));
        assert!(!split_external_item_id("123@x", &mut published, &mut owner));
    }

    #[test]
    fn missing_bridge_reports_error() {
        let source = SteamWorkshopSource::with_bridge_executable(PathBuf::from(
            "Z:\\definitely-missing\\NeatPaneSteamBridge.exe",
        ));
        let mut error = String::new();
        let mut result = BridgeResult {
            exit_code: 0,
            output: Vec::new(),
            final_object: JsonValue::default(),
        };
        assert!(!source.run_bridge(&["status".to_owned()], 1, &mut result, &mut error));
        assert_eq!(error, "NeatPaneSteamBridge.exe is missing");
    }
}
