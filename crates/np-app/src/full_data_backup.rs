//! Port of legacy `src/full_data_backup.h/.cpp`.
//!
//! Complete NeatPane data backups and `.npbackup` archives.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, MoveFileExW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use windows::Win32::System::Threading::GetCurrentProcessId;

use crate::json_value::{parse_json, JsonValue};
use crate::portable_data_migration::{copy_data_tree, queue};
use crate::widget_package::WidgetPackageManager;

pub const K_MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const K_MAX_EXTRACTED_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const K_MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;
pub const K_MAX_FILES: usize = 100000;

const K_BACKUP_SCHEMA_VERSION: i32 = 1;
const K_MANIFEST_NAME: &str = "backup.json";

/// One complete backup directory or migration rollback source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackupInfo {
    pub id: String,
    pub root: PathBuf,
    pub data: PathBuf,
    pub created_at: String,
    pub host_version: String,
    pub source_type: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub migration_rollback: bool,
}

/// Result of a backup operation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OperationResult {
    pub ok: bool,
    pub backup: BackupInfo,
    pub error: String,
}

#[derive(Debug, Clone, Default)]
struct FileRecord {
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, Clone)]
struct BackupManifest {
    schema_version: i32,
    id: String,
    created_at: String,
    host_version: String,
    source_type: String,
    files: Vec<FileRecord>,
    total_bytes: u64,
}

impl Default for BackupManifest {
    fn default() -> Self {
        Self {
            schema_version: K_BACKUP_SCHEMA_VERSION,
            id: String::new(),
            created_at: String::new(),
            host_version: String::new(),
            source_type: String::new(),
            files: Vec::new(),
            total_bytes: 0,
        }
    }
}

fn path_utf8(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn path_wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn json_escape(value: &str) -> String {
    let mut result = String::new();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &ch in value.as_bytes() {
        match ch {
            b'\\' => result.push_str("\\\\"),
            b'"' => result.push_str("\\\""),
            0x08 => result.push_str("\\b"),
            0x0c => result.push_str("\\f"),
            b'\n' => result.push_str("\\n"),
            b'\r' => result.push_str("\\r"),
            b'\t' => result.push_str("\\t"),
            _ if ch < 0x20 => {
                result.push_str("\\u00");
                result.push(HEX[((ch >> 4) & 0x0f) as usize] as char);
                result.push(HEX[(ch & 0x0f) as usize] as char);
            }
            _ => result.push(ch as char),
        }
    }
    result
}

fn timestamp_token() -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let time: SYSTEMTIME = unsafe { GetLocalTime() };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}-{}-{}-{}",
        time.wYear,
        time.wMonth,
        time.wDay,
        time.wHour,
        time.wMinute,
        time.wSecond,
        time.wMilliseconds,
        unsafe { GetCurrentProcessId() },
        unsafe { GetTickCount64() },
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

fn display_timestamp() -> String {
    let time: SYSTEMTIME = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    )
}

fn absolute_path(path: &Path) -> std::io::Result<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    Ok(normalized)
}

fn remove_tree(path: &Path) -> std::io::Result<u64> {
    let absolute = absolute_path(path)?;
    match fs::remove_dir_all(&absolute) {
        Ok(()) => Ok(1),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(err) => Err(err),
    }
}

fn is_reparse_point(path: &Path) -> bool {
    let wide = path_wide(path);
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

fn looks_like_data_directory(path: &Path) -> bool {
    if !path.is_dir() || is_reparse_point(path) {
        return false;
    }
    path.join("NeatPane.layout.json").is_file()
        || path.join("NeatPane.general.json").is_file()
        || path.join("widgets").is_dir()
        || path.join("backups").is_dir()
}

fn is_excluded_data_path(relative: &Path) -> bool {
    let mut components = relative.components().filter_map(|component| match component {
        Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
        _ => None,
    });
    let Some(first) = components.next() else {
        return false;
    };
    if first.eq_ignore_ascii_case("crashdumps") {
        return true;
    }
    if first.eq_ignore_ascii_case("NeatPane.log")
        || first.eq_ignore_ascii_case("NeatPane.log.1")
        || first.eq_ignore_ascii_case("NeatPane_crash.log")
    {
        return true;
    }
    if first.eq_ignore_ascii_case("widgets") {
        if let Some(second) = components.next() {
            if second.eq_ignore_ascii_case("staging") || second.eq_ignore_ascii_case("quarantine")
            {
                return true;
            }
        }
    }
    false
}

fn relative_path_utf8(path: &Path, root: &Path) -> Result<String, ()> {
    let relative = path.strip_prefix(root).map_err(|_| ())?;
    if relative.as_os_str().is_empty() {
        return Err(());
    }
    for component in relative.components() {
        if matches!(component, Component::ParentDir) {
            return Err(());
        }
    }
    Ok(path_utf8(relative))
}

fn is_safe_archive_path(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 4096
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains('\0')
        || name.contains(':')
    {
        return false;
    }
    let mut begin = 0usize;
    while begin <= name.len() {
        let end = name[begin..]
            .find(['/', '\\'])
            .map(|index| begin + index);
        let part = &name[begin..end.unwrap_or(name.len())];
        if part.is_empty() || part == "." || part == ".." {
            return false;
        }
        match end {
            Some(index) => begin = index + 1,
            None => break,
        }
    }
    true
}

fn sha256_file(path: &Path) -> String {
    WidgetPackageManager::sha256_file(path)
}

fn collect_records(
    data: &Path,
    records: &mut Vec<FileRecord>,
    total_bytes: &mut u64,
    error: &mut String,
) -> Result<(), ()> {
    records.clear();
    *total_bytes = 0;
    let extended_data = match absolute_path(data) {
        Ok(path) => path,
        Err(err) => {
            *error = format!("cannot resolve backup data path: {err}");
            return Err(());
        }
    };
    fn walk(
        extended_data: &Path,
        dir: &Path,
        records: &mut Vec<FileRecord>,
        total_bytes: &mut u64,
        error: &mut String,
    ) -> Result<(), ()> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) => {
                *error = format!("cannot enumerate backup data: {err}");
                return Err(());
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    *error = format!("cannot enumerate backup data: {err}");
                    return Err(());
                }
            };
            let path = entry.path();
            if is_reparse_point(&path) {
                *error = "backup data contains a reparse point".to_owned();
                return Err(());
            }
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if metadata.is_dir() {
                walk(extended_data, &path, records, total_bytes, error)?;
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            let path_text = match relative_path_utf8(&path, extended_data) {
                Ok(text) if is_safe_archive_path(&text) => text,
                _ => {
                    *error = "backup data contains an unsafe path".to_owned();
                    return Err(());
                }
            };
            let size = metadata.len();
            if size > K_MAX_FILE_BYTES || *total_bytes > K_MAX_EXTRACTED_BYTES - size {
                *error = "backup data exceeds size limits".to_owned();
                return Err(());
            }
            let sha = sha256_file(&path);
            if sha.is_empty() {
                *error = format!("cannot hash backup file: {path_text}");
                return Err(());
            }
            *total_bytes += size;
            records.push(FileRecord {
                path: path_text,
                size,
                sha256: sha,
            });
            if records.len() > K_MAX_FILES {
                *error = "backup data contains too many files".to_owned();
                return Err(());
            }
        }
        Ok(())
    }
    walk(&extended_data, &extended_data, records, total_bytes, error)?;
    records.sort_by(|left, right| left.path.as_bytes().cmp(right.path.as_bytes()));
    if records.is_empty() {
        return Err(());
    }
    Ok(())
}

fn manifest_json(manifest: &BackupManifest) -> String {
    let mut output = String::new();
    output.push_str("{\n");
    output.push_str(&format!(
        "  \"schemaVersion\": {},\n",
        manifest.schema_version
    ));
    output.push_str(&format!("  \"id\": \"{}\",\n", json_escape(&manifest.id)));
    output.push_str(&format!(
        "  \"createdAt\": \"{}\",\n",
        json_escape(&manifest.created_at)
    ));
    output.push_str(&format!(
        "  \"hostVersion\": \"{}\",\n",
        json_escape(&manifest.host_version)
    ));
    output.push_str(&format!(
        "  \"sourceType\": \"{}\",\n",
        json_escape(&manifest.source_type)
    ));
    output.push_str(&format!("  \"fileCount\": {},\n", manifest.files.len()));
    output.push_str(&format!("  \"totalBytes\": {},\n", manifest.total_bytes));
    output.push_str("  \"files\": [\n");
    for (index, file) in manifest.files.iter().enumerate() {
        output.push_str(&format!(
            "    {{\"path\":\"{}\",\"size\":{},\"sha256\":\"{}\"}}",
            json_escape(&file.path),
            file.size,
            file.sha256
        ));
        if index + 1 < manifest.files.len() {
            output.push(',');
        }
        output.push('\n');
    }
    output.push_str("  ]\n}\n");
    output
}

fn write_text_file(path: &Path, text: &str, error: &mut String) -> bool {
    match fs::write(path, text.as_bytes()) {
        Ok(()) => true,
        Err(_) => {
            *error = "cannot write backup manifest".to_owned();
            false
        }
    }
}

fn read_text_file(path: &Path, limit: u64) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    String::from_utf8(bytes).ok()
}

fn read_unsigned(object: &JsonValue, name: &str, value: &mut u64) -> bool {
    let Some(item) = object.find(name) else {
        return false;
    };
    if !item.is_number()
        || item.number < 0.0
        || item.number > u64::MAX as f64
        || item.number != item.number.floor()
    {
        return false;
    }
    *value = item.number as u64;
    true
}

fn read_manifest(path: &Path, manifest: &mut BackupManifest, error: &mut String) -> bool {
    let Some(text) = read_text_file(path, 16 * 1024 * 1024) else {
        *error = "cannot read backup manifest".to_owned();
        return false;
    };
    let root = match parse_json(&text) {
        Ok(root) if root.is_object() => root,
        _ => {
            *error = "backup manifest is invalid JSON".to_owned();
            return false;
        }
    };
    let schema = root.find("schemaVersion");
    let id = root.find("id");
    let created_at = root.find("createdAt");
    let host_version = root.find("hostVersion");
    let source_type = root.find("sourceType");
    let files = root.find("files");
    if schema.is_none()
        || !schema.unwrap().is_number()
        || schema.unwrap().number != f64::from(K_BACKUP_SCHEMA_VERSION)
        || id.is_none()
        || !id.unwrap().is_string()
        || id.unwrap().string.is_empty()
        || created_at.is_none()
        || !created_at.unwrap().is_string()
        || host_version.is_none()
        || !host_version.unwrap().is_string()
        || source_type.is_none()
        || !source_type.unwrap().is_string()
        || files.is_none()
        || !files.unwrap().is_array()
        || files.unwrap().array.is_empty()
        || files.unwrap().array.len() > K_MAX_FILES
    {
        *error = "backup manifest fields are invalid".to_owned();
        return false;
    }
    *manifest = BackupManifest::default();
    manifest.id = id.unwrap().string.clone();
    manifest.created_at = created_at.unwrap().string.clone();
    manifest.host_version = host_version.unwrap().string.clone();
    manifest.source_type = source_type.unwrap().string.clone();
    let mut paths: HashSet<String> = HashSet::new();
    for item in &files.unwrap().array {
        if !item.is_object() {
            *error = "backup manifest file record is invalid".to_owned();
            return false;
        }
        let record_path = item.find("path");
        let hash = item.find("sha256");
        let mut record = FileRecord::default();
        let size_ok = read_unsigned(item, "size", &mut record.size);
        if record_path.is_none()
            || !record_path.unwrap().is_string()
            || hash.is_none()
            || !hash.unwrap().is_string()
            || !size_ok
            || !is_safe_archive_path(&record_path.unwrap().string)
            || hash.unwrap().string.len() != 64
            || !hash
                .unwrap()
                .string
                .bytes()
                .all(|ch| ch.is_ascii_hexdigit())
        {
            *error = "backup manifest file record fields are invalid".to_owned();
            return false;
        }
        record.path = record_path.unwrap().string.clone();
        record.sha256 = hash.unwrap().string.to_ascii_lowercase();
        let canonical = record.path.to_ascii_lowercase();
        if !paths.insert(canonical)
            || record.size > K_MAX_FILE_BYTES
            || manifest.total_bytes > K_MAX_EXTRACTED_BYTES - record.size
        {
            *error = "backup manifest exceeds limits or contains duplicates".to_owned();
            return false;
        }
        manifest.total_bytes += record.size;
        manifest.files.push(record);
    }
    let mut declared_count: u64 = 0;
    let mut declared_bytes: u64 = 0;
    if !read_unsigned(&root, "fileCount", &mut declared_count)
        || !read_unsigned(&root, "totalBytes", &mut declared_bytes)
        || declared_count != manifest.files.len() as u64
        || declared_bytes != manifest.total_bytes
    {
        *error = "backup manifest totals do not match its file records".to_owned();
        return false;
    }
    manifest
        .files
        .sort_by(|left, right| left.path.as_bytes().cmp(right.path.as_bytes()));
    true
}

fn validate_backup_directory(
    root: &Path,
    manifest: &mut BackupManifest,
    error: &mut String,
) -> bool {
    let data = root.join("data");
    if !looks_like_data_directory(&data) || !read_manifest(&root.join(K_MANIFEST_NAME), manifest, error)
    {
        if error.is_empty() {
            *error = "backup does not contain valid NeatPane data".to_owned();
        }
        return false;
    }
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) => {
            *error = format!("cannot enumerate backup root: {err}");
            return false;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                *error = format!("cannot enumerate backup root: {err}");
                return false;
            }
        };
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == K_MANIFEST_NAME {
            if !path.is_file() || is_reparse_point(&path) {
                *error = "backup manifest is not a regular file".to_owned();
                return false;
            }
            continue;
        }
        if name == "data" {
            if !path.is_dir() || is_reparse_point(&path) {
                *error = "backup data is not a regular directory".to_owned();
                return false;
            }
            continue;
        }
        *error = "backup contains an unexpected root entry".to_owned();
        return false;
    }
    let mut actual = Vec::new();
    let mut actual_bytes: u64 = 0;
    if collect_records(&data, &mut actual, &mut actual_bytes, error).is_err() {
        return false;
    }
    if actual.len() != manifest.files.len() || actual_bytes != manifest.total_bytes {
        *error = "backup files do not match the manifest totals".to_owned();
        return false;
    }
    for index in 0..actual.len() {
        if actual[index].path != manifest.files[index].path
            || actual[index].size != manifest.files[index].size
            || actual[index].sha256 != manifest.files[index].sha256
        {
            *error = format!("backup file hash mismatch: {}", actual[index].path);
            return false;
        }
    }
    true
}

fn copy_data_for_backup(source: &Path, destination: &Path, error: &mut String) -> bool {
    if !looks_like_data_directory(source) || is_reparse_point(source) {
        *error = "source is not a valid NeatPane data directory".to_owned();
        return false;
    }
    let extended_source = match absolute_path(source) {
        Ok(path) => path,
        Err(err) => {
            *error = format!("cannot resolve backup source: {err}");
            return false;
        }
    };
    let extended_destination = match absolute_path(destination) {
        Ok(path) => path,
        Err(err) => {
            *error = format!("cannot resolve backup destination: {err}");
            return false;
        }
    };
    if let Err(err) = fs::create_dir_all(&extended_destination) {
        *error = format!("cannot create backup data directory: {err}");
        return false;
    }
    fn copy_dir(source_root: &Path, dir: &Path, target_root: &Path, error: &mut String) -> bool {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) => {
                *error = format!("cannot copy backup data: {err}");
                return false;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    *error = format!("cannot copy backup data: {err}");
                    return false;
                }
            };
            let path = entry.path();
            let relative = match path.strip_prefix(source_root) {
                Ok(relative) if !relative.as_os_str().is_empty() => relative.to_path_buf(),
                _ => {
                    *error = "backup source path escaped its root".to_owned();
                    return false;
                }
            };
            if is_excluded_data_path(&relative) {
                continue;
            }
            if is_reparse_point(&path) {
                *error = "backup source contains a reparse point".to_owned();
                return false;
            }
            let target = target_root.join(&relative);
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(err) => {
                    *error = format!("cannot copy backup data: {err}");
                    return false;
                }
            };
            if metadata.file_type().is_symlink() {
                *error = "backup source contains a reparse point".to_owned();
                return false;
            }
            if metadata.is_dir() {
                if let Err(err) = fs::create_dir_all(&target) {
                    *error = format!("cannot copy backup data: {err}");
                    return false;
                }
                if !copy_dir(source_root, &path, target_root, error) {
                    return false;
                }
            } else if metadata.is_file() {
                if metadata.len() > K_MAX_FILE_BYTES {
                    *error = "backup source contains an oversized file".to_owned();
                    return false;
                }
                if let Some(parent) = target.parent() {
                    if let Err(err) = fs::create_dir_all(parent) {
                        *error = format!("cannot copy backup data: {err}");
                        return false;
                    }
                }
                if let Err(err) = fs::copy(&path, &target) {
                    *error = format!("cannot copy backup data: {err}");
                    return false;
                }
            } else {
                *error = "backup source contains an unsupported file type".to_owned();
                return false;
            }
        }
        true
    }
    copy_dir(&extended_source, &extended_source, &extended_destination, error)
}

fn build_backup_directory(
    source_data: &Path,
    destination: &Path,
    id: &str,
    host_version: &str,
    source_type: &str,
    info: &mut BackupInfo,
    error: &mut String,
) -> bool {
    let data_root = destination.join("data");
    if !copy_data_for_backup(source_data, &data_root, error) {
        return false;
    }
    let mut manifest = BackupManifest {
        id: id.to_owned(),
        created_at: display_timestamp(),
        host_version: host_version.to_owned(),
        source_type: source_type.to_owned(),
        ..Default::default()
    };
    if collect_records(
        &data_root,
        &mut manifest.files,
        &mut manifest.total_bytes,
        error,
    )
    .is_err()
        || !write_text_file(
            &destination.join(K_MANIFEST_NAME),
            &manifest_json(&manifest),
            error,
        )
    {
        return false;
    }
    info.id = id.to_owned();
    info.root = destination.to_path_buf();
    info.data = data_root;
    info.created_at = manifest.created_at;
    info.host_version = manifest.host_version;
    info.source_type = manifest.source_type;
    info.file_count = manifest.files.len();
    info.total_bytes = manifest.total_bytes;
    true
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    crc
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
    source: PathBuf,
    size: u64,
    crc: u32,
    offset: u32,
}

fn calculate_crc(path: &Path, crc: &mut u32, error: &mut String) -> bool {
    let mut input = match File::open(path) {
        Ok(file) => file,
        Err(_) => {
            *error = "cannot read backup archive source".to_owned();
            return false;
        }
    };
    let mut buffer = [0u8; 64 * 1024];
    let mut state: u32 = 0xffff_ffff;
    loop {
        match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => state = crc32_update(state, &buffer[..count]),
            Err(_) => {
                *error = "cannot read backup archive source".to_owned();
                return false;
            }
        }
    }
    *crc = !state;
    true
}

fn write_store_zip(root: &Path, output: &Path, error: &mut String) -> bool {
    let extended_root = match absolute_path(root) {
        Ok(path) => path,
        Err(err) => {
            *error = format!("cannot resolve backup archive source: {err}");
            return false;
        }
    };
    let mut items: Vec<ZipItem> = Vec::new();
    let mut archive_payload: u64 = 0;
    fn collect(
        root: &Path,
        dir: &Path,
        items: &mut Vec<ZipItem>,
        archive_payload: &mut u64,
        error: &mut String,
    ) -> bool {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) => {
                *error = format!("cannot enumerate backup archive source: {err}");
                return false;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    *error = format!("cannot enumerate backup archive source: {err}");
                    return false;
                }
            };
            let path = entry.path();
            if is_reparse_point(&path) {
                *error = "backup archive source contains a reparse point".to_owned();
                return false;
            }
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if metadata.is_dir() {
                if !collect(root, &path, items, archive_payload, error) {
                    return false;
                }
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            let item_path = match relative_path_utf8(&path, root) {
                Ok(text) => text,
                Err(()) => {
                    *error = "backup archive exceeds ZIP32 limits".to_owned();
                    return false;
                }
            };
            let size = metadata.len();
            let mut crc = 0u32;
            if !is_safe_archive_path(&item_path)
                || size > u64::from(u32::MAX)
                || *archive_payload > K_MAX_ARCHIVE_BYTES - size
                || !calculate_crc(&path, &mut crc, error)
            {
                if error.is_empty() {
                    *error = "backup archive exceeds ZIP32 limits".to_owned();
                }
                return false;
            }
            *archive_payload += size;
            items.push(ZipItem {
                path: item_path,
                source: path,
                size,
                crc,
                offset: 0,
            });
            if items.len() > K_MAX_FILES {
                *error = "backup archive contains too many files".to_owned();
                return false;
            }
        }
        true
    }
    if !collect(&extended_root, &extended_root, &mut items, &mut archive_payload, error) {
        return false;
    }
    if items.is_empty() {
        *error = "backup archive contains no files".to_owned();
        return false;
    }
    items.sort_by(|left, right| left.path.as_bytes().cmp(right.path.as_bytes()));

    let extended_output = match absolute_path(output) {
        Ok(path) => path,
        Err(err) => {
            *error = format!("cannot resolve backup archive path: {err}");
            return false;
        }
    };
    if let Some(parent) = extended_output.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(err) = fs::create_dir_all(parent) {
                *error = format!("cannot create backup archive directory: {err}");
                return false;
            }
        }
    }
    let mut temporary_os = extended_output.as_os_str().to_os_string();
    temporary_os.push(".tmp");
    let temporary = PathBuf::from(temporary_os);
    let mut archive = match File::create(&temporary) {
        Ok(file) => file,
        Err(_) => {
            *error = "cannot create backup archive".to_owned();
            return false;
        }
    };
    let mut position: u64 = 0;
    fn write_bytes(archive: &mut File, position: &mut u64, bytes: &[u8]) -> bool {
        match archive.write_all(bytes) {
            Ok(()) => {
                *position += bytes.len() as u64;
                true
            }
            Err(_) => false,
        }
    }
    for item in &mut items {
        if position > u64::from(u32::MAX) || item.path.len() > usize::from(u16::MAX) {
            *error = "backup archive exceeds ZIP32 limits".to_owned();
            return false;
        }
        item.offset = position as u32;
        let mut header = Vec::new();
        write32(&mut header, 0x0403_4b50);
        write16(&mut header, 20);
        write16(&mut header, 0x0800);
        write16(&mut header, 0);
        write16(&mut header, 0);
        write16(&mut header, 0);
        write32(&mut header, item.crc);
        write32(&mut header, item.size as u32);
        write32(&mut header, item.size as u32);
        write16(&mut header, item.path.len() as u16);
        write16(&mut header, 0);
        if !write_bytes(&mut archive, &mut position, &header) || !write_bytes(&mut archive, &mut position, item.path.as_bytes()) {
            *error = "cannot write backup archive payload".to_owned();
            return false;
        }
        let mut source = match File::open(&item.source) {
            Ok(file) => file,
            Err(_) => {
                *error = "cannot write backup archive payload".to_owned();
                return false;
            }
        };
        let mut buffer = [0u8; 64 * 1024];
        loop {
            match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if !write_bytes(&mut archive, &mut position, &buffer[..count]) {
                        *error = "cannot write backup archive payload".to_owned();
                        return false;
                    }
                }
                Err(_) => {
                    *error = "cannot write backup archive payload".to_owned();
                    return false;
                }
            }
        }
    }
    if position > u64::from(u32::MAX) {
        *error = "backup archive exceeds ZIP32 limits".to_owned();
        return false;
    }
    let central_offset = position as u32;
    for item in &items {
        let mut header = Vec::new();
        write32(&mut header, 0x0201_4b50);
        write16(&mut header, 20);
        write16(&mut header, 20);
        write16(&mut header, 0x0800);
        write16(&mut header, 0);
        write16(&mut header, 0);
        write16(&mut header, 0);
        write32(&mut header, item.crc);
        write32(&mut header, item.size as u32);
        write32(&mut header, item.size as u32);
        write16(&mut header, item.path.len() as u16);
        write16(&mut header, 0);
        write16(&mut header, 0);
        write16(&mut header, 0);
        write16(&mut header, 0);
        write32(&mut header, 0);
        write32(&mut header, item.offset);
        if !write_bytes(&mut archive, &mut position, &header) || !write_bytes(&mut archive, &mut position, item.path.as_bytes()) {
            *error = "cannot finish backup archive".to_owned();
            return false;
        }
    }
    if position > u64::from(u32::MAX) || items.len() > usize::from(u16::MAX) {
        *error = "backup archive exceeds ZIP32 limits".to_owned();
        return false;
    }
    let central_size = position as u32 - central_offset;
    let mut footer = Vec::new();
    write32(&mut footer, 0x0605_4b50);
    write16(&mut footer, 0);
    write16(&mut footer, 0);
    write16(&mut footer, items.len() as u16);
    write16(&mut footer, items.len() as u16);
    write32(&mut footer, central_size);
    write32(&mut footer, central_offset);
    write16(&mut footer, 0);
    let footer_ok = archive.write_all(&footer).is_ok() && archive.flush().is_ok();
    drop(archive);
    if !footer_ok {
        *error = "cannot finish backup archive".to_owned();
        let _ = fs::remove_file(&temporary);
        return false;
    }
    let from = path_wide(&temporary);
    let to = path_wide(&extended_output);
    if unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .is_err()
    {
        *error = format!(
            "cannot publish backup archive: {}",
            unsafe { windows::Win32::Foundation::GetLastError().0 }
        );
        let _ = fs::remove_file(&temporary);
        return false;
    }
    true
}

fn read_exact_count(reader: &mut File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0usize;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

fn extract_store_zip(archive_path: &Path, destination: &Path, error: &mut String) -> bool {
    let extended_archive = match absolute_path(archive_path) {
        Ok(path) => path,
        Err(_) => {
            *error = "cannot resolve backup archive path".to_owned();
            return false;
        }
    };
    let archive_size = match fs::metadata(&extended_archive) {
        Ok(metadata) if metadata.is_file() => metadata.len(),
        _ => 0,
    };
    if archive_size == 0 || archive_size > K_MAX_ARCHIVE_BYTES {
        *error = "backup archive is missing or exceeds 2 GiB".to_owned();
        return false;
    }
    let mut archive = match File::open(&extended_archive) {
        Ok(file) => file,
        Err(_) => {
            *error = "cannot open backup archive".to_owned();
            return false;
        }
    };
    let extended_destination = match absolute_path(destination) {
        Ok(path) => path,
        Err(_) => {
            *error = "cannot resolve backup extraction directory".to_owned();
            return false;
        }
    };
    if fs::create_dir_all(&extended_destination).is_err() {
        *error = "cannot create backup extraction directory".to_owned();
        return false;
    }
    let mut names: HashSet<String> = HashSet::new();
    let mut file_count: usize = 0;
    let mut total_bytes: u64 = 0;
    let mut buffer = [0u8; 64 * 1024];
    while let Ok(header_position) = archive.stream_position() {
        let mut signature_bytes = [0u8; 4];
        let count = match read_exact_count(&mut archive, &mut signature_bytes) {
            Ok(count) => count,
            Err(_) => {
                *error = "backup archive has a truncated ZIP header".to_owned();
                return false;
            }
        };
        if count == 0 {
            break;
        }
        if count != 4 {
            *error = "backup archive has a truncated ZIP header".to_owned();
            return false;
        }
        let signature = read32(&signature_bytes);
        if signature == 0x0201_4b50 || signature == 0x0605_4b50 {
            break;
        }
        if signature != 0x0403_4b50 {
            *error = "backup archive contains an invalid ZIP record".to_owned();
            return false;
        }
        if archive.seek(SeekFrom::Start(header_position)).is_err() {
            *error = "backup archive has a truncated local header".to_owned();
            return false;
        }
        let mut header = [0u8; 30];
        if read_exact_count(&mut archive, &mut header).unwrap_or(0) != header.len() {
            *error = "backup archive has a truncated local header".to_owned();
            return false;
        }
        let flags = read16(&header[6..]);
        let method = read16(&header[8..]);
        let expected_crc = read32(&header[14..]);
        let compressed_size = read32(&header[18..]);
        let uncompressed_size = read32(&header[22..]);
        let name_size = read16(&header[26..]) as usize;
        let extra_size = read16(&header[28..]) as i64;
        if (flags & 0x0001) != 0
            || (flags & 0x0008) != 0
            || method != 0
            || compressed_size != uncompressed_size
        {
            *error = "backup ZIP must use unencrypted store entries".to_owned();
            return false;
        }
        if name_size == 0
            || name_size > 4096
            || u64::from(uncompressed_size) > K_MAX_FILE_BYTES
            || total_bytes > K_MAX_EXTRACTED_BYTES - u64::from(uncompressed_size)
        {
            *error = "backup archive entry exceeds extraction limits".to_owned();
            return false;
        }
        let mut name_bytes = vec![0u8; name_size];
        if read_exact_count(&mut archive, &mut name_bytes).unwrap_or(0) != name_size {
            *error = "backup archive contains an unsafe path".to_owned();
            return false;
        }
        if archive.seek(SeekFrom::Current(extra_size)).is_err() {
            *error = "backup archive contains an unsafe path".to_owned();
            return false;
        }
        let Ok(mut name) = String::from_utf8(name_bytes) else {
            *error = "backup archive contains an unsafe path".to_owned();
            return false;
        };
        let check_name = if let Some(stripped) = name.strip_suffix('/') {
            stripped
        } else {
            name.as_str()
        };
        if !is_safe_archive_path(check_name) {
            *error = "backup archive contains an unsafe path".to_owned();
            return false;
        }
        name = name.replace('\\', "/");
        let directory = name.ends_with('/');
        let canonical = name.to_ascii_lowercase();
        if !names.insert(canonical) {
            *error = "backup archive contains a duplicate path".to_owned();
            return false;
        }
        let relative_text = if directory {
            &name[..name.len() - 1]
        } else {
            name.as_str()
        };
        if relative_text.is_empty() {
            *error = "backup archive path is not valid UTF-8".to_owned();
            return false;
        }
        let relative = PathBuf::from(relative_text);
        let target = extended_destination.join(&relative);
        if directory {
            if fs::create_dir_all(&target).is_err() {
                *error = "cannot create extracted backup directory".to_owned();
                return false;
            }
            continue;
        }
        file_count += 1;
        total_bytes += u64::from(uncompressed_size);
        if file_count > K_MAX_FILES {
            *error = "backup archive contains too many files".to_owned();
            return false;
        }
        if let Some(parent) = target.parent() {
            if fs::create_dir_all(parent).is_err() {
                *error = "cannot create extracted backup parent".to_owned();
                return false;
            }
        }
        let mut output = match OpenOptions::new().write(true).create_new(true).open(&target) {
            Ok(file) => file,
            Err(err) => {
                *error = format!(
                    "cannot create extracted backup file: {} [{}]",
                    err.raw_os_error().unwrap_or(0),
                    target.to_string_lossy()
                );
                return false;
            }
        };
        let mut remaining = u64::from(uncompressed_size);
        let mut crc: u32 = 0xffff_ffff;
        while remaining > 0 {
            let chunk = remaining.min(buffer.len() as u64) as usize;
            if read_exact_count(&mut archive, &mut buffer[..chunk]).unwrap_or(0) != chunk {
                *error = "backup archive entry is truncated".to_owned();
                return false;
            }
            if output.write_all(&buffer[..chunk]).is_err() {
                *error = "cannot write extracted backup file: 0".to_owned();
                return false;
            }
            crc = crc32_update(crc, &buffer[..chunk]);
            remaining -= chunk as u64;
        }
        if output.flush().is_err() {
            *error = "cannot finish extracted backup file".to_owned();
            return false;
        }
        drop(output);
        if !crc != expected_crc {
            *error = "backup archive entry CRC mismatch".to_owned();
            return false;
        }
    }
    if file_count == 0 {
        *error = "backup archive contains no files".to_owned();
        return false;
    }
    true
}

fn weakly_canonical(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = fs::canonicalize(path) {
        return Some(canonical);
    }
    absolute_path(path).ok()
}

fn is_contained_path(child: &Path, parent: &Path) -> bool {
    let Some(canonical_child) = weakly_canonical(child) else {
        return false;
    };
    let Some(canonical_parent) = weakly_canonical(parent) else {
        return false;
    };
    let child_components: Vec<String> = canonical_child
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    let parent_components: Vec<String> = canonical_parent
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    if child_components.len() < parent_components.len() {
        return false;
    }
    child_components
        .iter()
        .zip(parent_components.iter())
        .all(|(left, right)| left == right)
}

fn manifest_to_info(root: &Path, manifest: &BackupManifest) -> BackupInfo {
    BackupInfo {
        id: manifest.id.clone(),
        root: root.to_path_buf(),
        data: root.join("data"),
        created_at: manifest.created_at.clone(),
        host_version: manifest.host_version.clone(),
        source_type: manifest.source_type.clone(),
        file_count: manifest.files.len(),
        total_bytes: manifest.total_bytes,
        migration_rollback: false,
    }
}

fn queue_data_directory(state_root: &Path, source_data: &Path) -> OperationResult {
    let mut result = OperationResult::default();
    if !looks_like_data_directory(source_data) {
        result.error = "selected backup does not contain valid NeatPane data".to_owned();
        return result;
    }
    let token = timestamp_token();
    let staging = state_root
        .join("TempState")
        .join("PortableMigration")
        .join(format!("staging-{token}"));
    let copy = copy_data_tree(source_data, &staging);
    if !copy.ok {
        result.error = copy.error;
        return result;
    }
    if let Err(queue_error) = queue(state_root, &token) {
        let _ = remove_tree(&staging);
        result.error = queue_error;
        return result;
    }
    result.ok = true;
    result.backup.data = source_data.to_path_buf();
    result.backup.file_count = copy.files;
    result.backup.total_bytes = copy.bytes;
    result
}

/// Mirrors `FullDataBackupManager`.
#[derive(Debug, Clone)]
pub struct FullDataBackupManager {
    state_root: PathBuf,
    active_data: PathBuf,
    backup_root: PathBuf,
    host_version: String,
    source_type: String,
}

impl FullDataBackupManager {
    pub fn new(
        state_root: PathBuf,
        active_data: PathBuf,
        host_version: String,
        source_type: String,
    ) -> Self {
        let backup_root = state_root.join("FullBackups");
        Self {
            state_root,
            active_data,
            backup_root,
            host_version,
            source_type,
        }
    }

    pub fn backup_root(&self) -> &Path {
        &self.backup_root
    }

    pub fn list(&self) -> Vec<BackupInfo> {
        let mut result = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.backup_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() || is_reparse_point(&path) {
                    continue;
                }
                let mut manifest = BackupManifest::default();
                let mut manifest_error = String::new();
                if read_manifest(&path.join(K_MANIFEST_NAME), &mut manifest, &mut manifest_error)
                    && looks_like_data_directory(&path.join("data"))
                {
                    result.push(manifest_to_info(&path, &manifest));
                }
            }
        }
        let migration_root = self
            .state_root
            .join("TempState")
            .join("PortableMigration");
        if let Ok(entries) = fs::read_dir(&migration_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() || is_reparse_point(&path) {
                    continue;
                }
                let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned())
                else {
                    continue;
                };
                if !name.starts_with("backup-") || !looks_like_data_directory(&path) {
                    continue;
                }
                let mut info = BackupInfo {
                    id: name.clone(),
                    root: path.clone(),
                    data: path,
                    source_type: "migration".to_owned(),
                    migration_rollback: true,
                    ..Default::default()
                };
                let remainder = &name[7..];
                if remainder.len() >= 15 {
                    info.created_at = format!(
                        "{}-{}-{} {}:{}:{}",
                        &remainder[0..4],
                        &remainder[4..6],
                        &remainder[6..8],
                        &remainder[9..11],
                        &remainder[11..13],
                        &remainder[13..15]
                    );
                }
                result.push(info);
            }
        }
        result.sort_by(|left, right| right.created_at.cmp(&left.created_at));
        result
    }

    pub fn create(&self) -> OperationResult {
        let mut result = OperationResult::default();
        let token = timestamp_token();
        let staging = self.backup_root.join(format!(".staging-{token}"));
        let destination = self.backup_root.join(format!("backup-{token}"));
        if let Err(err) = fs::create_dir_all(&self.backup_root) {
            result.error = format!("cannot create complete backup directory: {err}");
            return result;
        }
        let mut info = BackupInfo::default();
        if !build_backup_directory(
            &self.active_data,
            &staging,
            &token,
            &self.host_version,
            &self.source_type,
            &mut info,
            &mut result.error,
        ) {
            let _ = remove_tree(&staging);
            return result;
        }
        if let Err(err) = fs::rename(&staging, &destination) {
            result.error = format!("cannot publish complete backup: {err}");
            let _ = remove_tree(&staging);
            return result;
        }
        info.root = destination.clone();
        info.data = destination.join("data");
        result.ok = true;
        result.backup = info;
        result
    }

    pub fn export(&self, backup: &BackupInfo, archive: &Path) -> OperationResult {
        let mut result = OperationResult::default();
        if archive.as_os_str().is_empty() {
            result.error = "backup archive path is empty".to_owned();
            return result;
        }
        let extension = archive
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if extension != "npbackup" && extension != "zip" {
            result.error = "backup archive must use .npbackup or .zip".to_owned();
            return result;
        }
        let mut export_root = backup.root.clone();
        let mut temporary_root = PathBuf::new();
        if backup.migration_rollback {
            let token = timestamp_token();
            temporary_root = self
                .state_root
                .join("TempState")
                .join("BackupExport")
                .join(&token);
            let mut generated = BackupInfo::default();
            if !build_backup_directory(
                &backup.data,
                &temporary_root,
                &token,
                &self.host_version,
                "migration",
                &mut generated,
                &mut result.error,
            ) {
                let _ = remove_tree(&temporary_root);
                return result;
            }
            export_root = temporary_root.clone();
        }
        let mut manifest = BackupManifest::default();
        if !validate_backup_directory(&export_root, &mut manifest, &mut result.error)
            || !write_store_zip(&export_root, archive, &mut result.error)
        {
            if !temporary_root.as_os_str().is_empty() {
                let _ = remove_tree(&temporary_root);
            }
            return result;
        }
        if !temporary_root.as_os_str().is_empty() {
            let _ = remove_tree(&temporary_root);
        }
        result.ok = true;
        result.backup = backup.clone();
        result
    }

    pub fn queue_restore(&self, backup: &BackupInfo) -> OperationResult {
        let mut result = OperationResult::default();
        if !backup.migration_rollback {
            let mut manifest = BackupManifest::default();
            if !validate_backup_directory(&backup.root, &mut manifest, &mut result.error) {
                return result;
            }
        }
        result = queue_data_directory(&self.state_root, &backup.data);
        if result.ok {
            result.backup = backup.clone();
        }
        result
    }

    pub fn import_and_queue(&self, archive: &Path) -> OperationResult {
        let mut result = OperationResult::default();
        let extension = archive
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if extension != "npbackup" && extension != "zip" {
            result.error = "backup archive must use .npbackup or .zip".to_owned();
            return result;
        }
        let token = timestamp_token();
        let extraction = self
            .state_root
            .join("TempState")
            .join("BackupImport")
            .join(&token);
        if !extract_store_zip(archive, &extraction, &mut result.error) {
            let _ = remove_tree(&extraction);
            return result;
        }
        let mut manifest = BackupManifest::default();
        if !validate_backup_directory(&extraction, &mut manifest, &mut result.error) {
            let _ = remove_tree(&extraction);
            return result;
        }
        result = queue_data_directory(&self.state_root, &extraction.join("data"));
        if result.ok {
            result.backup = manifest_to_info(&extraction, &manifest);
        }
        let _ = remove_tree(&extraction);
        result
    }

    pub fn queue_directory(&self, source_data: &Path) -> OperationResult {
        queue_data_directory(&self.state_root, source_data)
    }

    pub fn delete(&self, backup: &BackupInfo) -> OperationResult {
        let mut result = OperationResult::default();
        let allowed_root = if backup.migration_rollback {
            self.state_root
                .join("TempState")
                .join("PortableMigration")
        } else {
            self.backup_root.clone()
        };
        if backup.root.as_os_str().is_empty()
            || backup.root == allowed_root
            || !is_contained_path(&backup.root, &allowed_root)
        {
            result.error = "backup path is outside the managed backup directory".to_owned();
            return result;
        }
        match remove_tree(&backup.root) {
            Ok(removed) if removed > 0 => {
                result.ok = true;
                result.backup = backup.clone();
            }
            Ok(_) => {
                result.error = "cannot delete complete backup: backup not found".to_owned();
            }
            Err(err) => {
                result.error = format!("cannot delete complete backup: {err}");
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_export_import_and_delete_roundtrip() {
        let root = std::env::temp_dir().join(format!(
            "np-full-backup-{}",
            timestamp_token()
        ));
        let active_data = root.join("active");
        fs::create_dir_all(active_data.join("widgets").join("staging")).unwrap();
        fs::write(active_data.join("NeatPane.layout.json"), b"{\"layout\":1}").unwrap();
        fs::write(active_data.join("NeatPane.general.json"), b"{\"general\":1}").unwrap();
        fs::write(
            active_data.join("widgets").join("staging").join("ignored.txt"),
            b"skip",
        )
        .unwrap();
        fs::write(active_data.join("NeatPane.log"), b"log").unwrap();
        let state_root = root.join("state");
        let manager = FullDataBackupManager::new(
            state_root.clone(),
            active_data.clone(),
            "1.0.0.0".to_owned(),
            "manual".to_owned(),
        );
        let created = manager.create();
        assert!(created.ok, "{}", created.error);
        assert_eq!(created.backup.file_count, 2);
        assert!(!created.backup.root.join("data").join("NeatPane.log").exists());
        assert!(!created
            .backup
            .root
            .join("data")
            .join("widgets")
            .join("staging")
            .exists());
        let listed = manager.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.backup.id);

        let archive = root.join("backup.npbackup");
        let exported = manager.export(&created.backup, &archive);
        assert!(exported.ok, "{}", exported.error);
        assert!(archive.is_file());

        let imported = manager.import_and_queue(&archive);
        assert!(imported.ok, "{}", imported.error);
        assert_eq!(imported.backup.total_bytes, created.backup.total_bytes);

        let deleted = manager.delete(&created.backup);
        assert!(deleted.ok, "{}", deleted.error);
        assert!(manager.list().is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn archive_path_validation_rejects_unsafe_names() {
        assert!(is_safe_archive_path("data/file.txt"));
        assert!(!is_safe_archive_path("../file.txt"));
        assert!(!is_safe_archive_path("data\\..\\file.txt"));
        assert!(!is_safe_archive_path("C:/file.txt"));
        assert!(!is_safe_archive_path(""));
        let mut crc = 0u32;
        let mut error = String::new();
        let path = std::env::temp_dir().join(format!("np-crc-{}.bin", timestamp_token()));
        fs::write(&path, b"hello").unwrap();
        assert!(calculate_crc(&path, &mut crc, &mut error));
        assert_eq!(crc, 0x3610_a686);
        let state = crc32_update(0xffff_ffff, b"hello");
        assert_eq!(!state, crc);
        let _ = fs::remove_file(&path);
    }
}
