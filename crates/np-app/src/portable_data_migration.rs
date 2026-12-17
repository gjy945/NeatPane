//! Port of the legacy `src/portable_data_migration.h/.cpp`.
//!
//! Restart-safe transaction that copies portable data into a staging
//! directory, publishes it through a `pending.txt` marker and swaps it into
//! place on the next startup.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, MoveFileExW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
    MOVEFILE_REPLACE_EXISTING, MOVE_FILE_FLAGS, MOVEFILE_WRITE_THROUGH,
};

const PENDING_MARKER: &str = "pending.txt";

/// Result of staging a portable data tree.
#[derive(Clone, Debug, Default)]
pub struct CopyResult {
    pub ok: bool,
    pub files: usize,
    pub bytes: u64,
    pub error: String,
}

/// Result of applying a queued data directory.
#[derive(Clone, Debug)]
pub struct ApplyResult {
    pub ok: bool,
    pub pending: bool,
    pub applied: bool,
    pub backup: PathBuf,
    pub error: String,
}

impl Default for ApplyResult {
    fn default() -> Self {
        Self {
            ok: true,
            pending: false,
            applied: false,
            backup: PathBuf::new(),
            error: String::new(),
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Returns an absolute, lexically normalised `\\?\`-prefixed path.
fn extended_length_path(path: &Path) -> std::io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let value = lexically_normal(&absolute);
    let text = value.as_os_str().to_string_lossy();
    if text.starts_with(r"\\?\") {
        return Ok(PathBuf::from(text.as_ref()));
    }
    if let Some(rest) = text.strip_prefix(r"\\") {
        return Ok(PathBuf::from(format!(r"\\?\UNC\{rest}")));
    }
    Ok(PathBuf::from(format!(r"\\?\{text}")))
}

fn lexically_normal(path: &Path) -> PathBuf {
    let mut stack: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match stack.last() {
                Some(Component::Normal(_)) => {
                    stack.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) | None => {}
                Some(_) => stack.push(component),
            },
            other => stack.push(other),
        }
    }
    let mut normalised = PathBuf::new();
    for component in stack {
        normalised.push(component.as_os_str());
    }
    normalised
}

fn path_for_error(path: &Path) -> String {
    if path.as_os_str().is_empty() {
        return String::new();
    }
    path.to_str()
        .map_or_else(|| "<unprintable path>".to_owned(), str::to_owned)
}

fn set_copy_error(
    result: &mut CopyResult,
    operation: &str,
    path: Option<&Path>,
    error: Option<&std::io::Error>,
) {
    result.error = operation.to_owned();
    if let Some(path) = path {
        if !path.as_os_str().is_empty() {
            result.error.push_str(&format!(" [{}]", path_for_error(path)));
        }
    }
    if let Some(error) = error {
        result.error.push_str(&format!(": {error}"));
    }
}

fn is_reparse_point(path: &Path, result: &mut CopyResult) -> bool {
    let wide = wide(path);
    // SAFETY: `wide` is NUL-terminated.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attributes == INVALID_FILE_ATTRIBUTES {
        // SAFETY: no pointer arguments.
        let error = std::io::Error::from_raw_os_error(unsafe { GetLastError() }.0 as i32);
        set_copy_error(
            result,
            "cannot inspect migration source",
            Some(path),
            Some(&error),
        );
        return true;
    }
    if (attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        set_copy_error(
            result,
            "migration source contains a forbidden reparse point",
            Some(path),
            None,
        );
        return true;
    }
    false
}

fn migration_root(state_root: &Path) -> PathBuf {
    state_root.join("TempState").join("PortableMigration")
}

fn is_safe_token(token: &str) -> bool {
    !token.is_empty()
        && token.encode_utf16().count() <= 96
        && token
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == '-')
}

fn looks_like_data_directory(path: &Path) -> bool {
    if !fs::metadata(path).map(|metadata| metadata.is_dir()).unwrap_or(false) {
        return false;
    }
    let wide = wide(path);
    // SAFETY: `wide` is NUL-terminated.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attributes == INVALID_FILE_ATTRIBUTES
        || (attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
    {
        return false;
    }
    is_regular_file(&path.join("NeatPane.layout.json"))
        || is_regular_file(&path.join("NeatPane.general.json"))
        || is_directory(&path.join("widgets"))
        || is_directory(&path.join("backups"))
}

fn is_regular_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.is_file())
        .unwrap_or(false)
}

fn is_directory(path: &Path) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
}

fn finalize_marker(
    marker: &Path,
    migration_root: &Path,
    token: &str,
    error: &mut String,
) -> bool {
    let completed = migration_root.join(format!("completed-{token}.txt"));
    if move_file_ex(
        marker,
        &completed,
        MOVEFILE_REPLACE_EXISTING.0 | MOVEFILE_WRITE_THROUGH.0,
    ) {
        return true;
    }
    let move_error = unsafe { GetLastError() }.0;
    if fs::remove_file(marker).is_ok() {
        return true;
    }
    *error = format!(
        "data migration completed but marker cleanup failed: {move_error}/{}",
        unsafe { GetLastError() }.0
    );
    false
}

fn move_file_ex(from: &Path, to: &Path, flags: u32) -> bool {
    let from = wide(from);
    let to = wide(to);
    // SAFETY: both paths are NUL-terminated.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVE_FILE_FLAGS(flags),
        )
    }
    .is_ok()
}

fn read_pending_token(marker: &Path, token: &mut String, error: &mut String) -> bool {
    let Ok(mut text) = fs::read(marker) else {
        *error = "cannot read pending migration marker".to_owned();
        return false;
    };
    while let Some(&last) = text.last() {
        if last == b'\r' || last == b'\n' || is_ascii_space(last) {
            text.pop();
        } else {
            break;
        }
    }
    *token = text.iter().map(|&byte| byte as char).collect();
    if !is_safe_token(token) {
        *error = "pending migration marker contains an invalid token".to_owned();
        return false;
    }
    true
}

fn is_ascii_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | 0x0b | 0x0c)
}

/// Copies a portable data tree into a migration staging directory.
///
/// Uses extended-length paths and rejects every reparse point.
pub fn copy_data_tree(source: &Path, destination: &Path) -> CopyResult {
    let mut result = CopyResult::default();
    let extended_source = match extended_length_path(source) {
        Ok(path) => path,
        Err(error) => {
            set_copy_error(
                &mut result,
                "cannot resolve migration source",
                Some(source),
                Some(&error),
            );
            return result;
        }
    };
    let extended_destination = match extended_length_path(destination) {
        Ok(path) => path,
        Err(error) => {
            set_copy_error(
                &mut result,
                "cannot resolve migration destination",
                Some(destination),
                Some(&error),
            );
            return result;
        }
    };

    if is_reparse_point(&extended_source, &mut result) {
        return result;
    }

    match fs::metadata(&extended_source) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            set_copy_error(
                &mut result,
                "migration source is not a directory",
                Some(source),
                None,
            );
            return result;
        }
        Err(error) => {
            set_copy_error(
                &mut result,
                "migration source is not a directory",
                Some(source),
                Some(&error),
            );
            return result;
        }
    }

    if let Err(error) = fs::create_dir_all(&extended_destination) {
        set_copy_error(
            &mut result,
            "cannot create migration staging directory",
            Some(destination),
            Some(&error),
        );
        return result;
    }

    let Ok(entries) = fs::read_dir(&extended_source) else {
        set_copy_error(
            &mut result,
            "cannot enumerate migration source",
            Some(source),
            None,
        );
        return result;
    };
    if !copy_entries(
        &extended_source,
        &extended_destination,
        entries,
        &mut result,
    ) {
        return result;
    }

    result.ok = true;
    result
}

fn copy_entries(
    source_root: &Path,
    destination_root: &Path,
    entries: fs::ReadDir,
    result: &mut CopyResult,
) -> bool {
    for entry in entries {
        let Ok(entry) = entry else {
            set_copy_error(
                result,
                "cannot continue migration enumeration",
                Some(source_root),
                None,
            );
            return false;
        };
        let current = entry.path();
        if is_reparse_point(&current, result) {
            return false;
        }

        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) => {
                set_copy_error(
                    result,
                    "cannot inspect migration source item",
                    Some(&current),
                    Some(&error),
                );
                return false;
            }
        };
        if metadata.file_type().is_symlink() {
            set_copy_error(
                result,
                "migration source contains a forbidden symbolic link",
                Some(&current),
                None,
            );
            return false;
        }

        let Ok(relative) = current.strip_prefix(source_root) else {
            set_copy_error(
                result,
                "migration source path escaped its root",
                Some(&current),
                None,
            );
            return false;
        };
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .next()
                .is_some_and(|component| component == Component::ParentDir)
        {
            set_copy_error(
                result,
                "migration source path escaped its root",
                Some(&current),
                None,
            );
            return false;
        }
        let target = destination_root.join(relative);

        if metadata.is_dir() {
            if let Err(error) = fs::create_dir_all(&target) {
                set_copy_error(
                    result,
                    "cannot create migration staging subdirectory",
                    Some(&target),
                    Some(&error),
                );
                return false;
            }
            let Ok(entries) = fs::read_dir(&current) else {
                set_copy_error(
                    result,
                    "cannot continue migration enumeration",
                    Some(&current),
                    None,
                );
                return false;
            };
            if !copy_entries(source_root, destination_root, entries, result) {
                return false;
            }
        } else if metadata.is_file() {
            let parent = target.parent().unwrap_or(destination_root);
            if let Err(error) = fs::create_dir_all(parent) {
                set_copy_error(
                    result,
                    "cannot create migration staging parent",
                    Some(parent),
                    Some(&error),
                );
                return false;
            }
            if let Err(error) = fs::copy(&current, &target) {
                set_copy_error(
                    result,
                    "cannot copy migration source file",
                    Some(&current),
                    Some(&error),
                );
                return false;
            }
            result.files += 1;
            match fs::metadata(&current) {
                Ok(metadata) => result.bytes += metadata.len(),
                Err(error) => {
                    set_copy_error(
                        result,
                        "cannot read copied migration file size",
                        Some(&current),
                        Some(&error),
                    );
                    return false;
                }
            }
        } else {
            set_copy_error(
                result,
                "migration source contains an unsupported file type",
                Some(&current),
                None,
            );
            return false;
        }
    }
    true
}

/// Atomically publishes a staged data directory for the next startup.
pub fn queue(state_root: &Path, token: &str) -> Result<(), String> {
    if !is_safe_token(token) {
        return Err("invalid migration token".to_owned());
    }
    let root = migration_root(state_root);
    let staging = root.join(format!("staging-{token}"));
    if !looks_like_data_directory(&staging) {
        return Err("staged portable data is missing or invalid".to_owned());
    }

    if let Err(error) = fs::create_dir_all(&root) {
        return Err(format!(
            "cannot create migration state directory: {error}"
        ));
    }
    let temporary = root.join("pending.tmp");
    {
        let Ok(mut output) = fs::File::create(&temporary) else {
            return Err("cannot create pending migration marker".to_owned());
        };
        let mut wrote = output.write_all(token.as_bytes()).is_ok() && output.write_all(b"\n").is_ok();
        wrote = wrote && output.flush().is_ok();
        if !wrote {
            let _ = fs::remove_file(&temporary);
            return Err("cannot write pending migration marker".to_owned());
        }
    }
    let marker = root.join(PENDING_MARKER);
    if !move_file_ex(
        &temporary,
        &marker,
        MOVEFILE_REPLACE_EXISTING.0 | MOVEFILE_WRITE_THROUGH.0,
    ) {
        let error = format!(
            "cannot publish pending migration marker: {}",
            unsafe { GetLastError() }.0
        );
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// Moves a completed rollback snapshot into the managed full-backup folder so
/// it is visible alongside normal backups. Falls back to keeping it in place.
fn promote_backup_dir(state_root: &Path, backup: &Path, token: &str) -> PathBuf {
    let destination = state_root
        .join("FullBackups")
        .join(format!("rollback-{token}"));
    if !is_directory(backup) || is_directory(&destination) {
        return backup.to_path_buf();
    }
    if fs::create_dir_all(state_root.join("FullBackups")).is_err() {
        return backup.to_path_buf();
    }
    match fs::rename(backup, &destination) {
        Ok(()) => destination,
        Err(_) => backup.to_path_buf(),
    }
}

/// Promotes rollback snapshots left by older builds or earlier restores into
/// `FullBackups/rollback-<token>` once their transaction has completed.
pub fn promote_completed_backups(state_root: &Path) {
    let root = migration_root(state_root);
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(remainder) = name
            .strip_prefix("completed-")
            .and_then(|value| value.strip_suffix(".txt"))
        else {
            continue;
        };
        if !is_safe_token(remainder) {
            continue;
        }
        let backup = root.join(format!("backup-{remainder}"));
        if is_directory(&backup) {
            let _ = promote_backup_dir(state_root, &backup, remainder);
        }
    }
}

/// Applies a queued data directory before the application opens data files.
pub fn apply_pending(state_root: &Path) -> ApplyResult {
    let mut result = ApplyResult::default();
    let root = migration_root(state_root);
    let marker = root.join(PENDING_MARKER);
    if !is_regular_file(&marker) {
        return result;
    }

    result.pending = true;
    let mut token = String::new();
    if !read_pending_token(&marker, &mut token, &mut result.error) {
        result.ok = false;
        return result;
    }

    let staging = root.join(format!("staging-{token}"));
    let backup = root.join(format!("backup-{token}"));
    let data = state_root.join("data");
    result.backup = backup.clone();

    let staging_exists = is_directory(&staging);
    let backup_exists = is_directory(&backup);
    let data_exists = is_directory(&data);

    // A previous startup may have committed the directory exchange and then
    // terminated before retiring the marker. Finalize that transaction.
    if !staging_exists && backup_exists && data_exists {
        result.applied = true;
        result.ok = finalize_marker(&marker, &root, &token, &mut result.error);
        if result.ok {
            result.backup = promote_backup_dir(state_root, &backup, &token);
        }
        return result;
    }
    if !staging_exists || !looks_like_data_directory(&staging) {
        result.ok = false;
        result.error = "staged portable data is missing or invalid".to_owned();
        return result;
    }
    if backup_exists && data_exists {
        result.ok = false;
        result.error = "migration backup and active data both already exist".to_owned();
        return result;
    }

    let mut moved_current = false;
    if !backup_exists && data_exists {
        if let Err(error) = fs::rename(&data, &backup) {
            result.ok = false;
            result.error = format!("cannot back up active data: {error}");
            return result;
        }
        moved_current = true;
    }

    if let Err(error) = fs::rename(&staging, &data) {
        result.ok = false;
        result.error = format!("cannot activate staged portable data: {error}");
        if moved_current {
            if let Err(rollback_error) = fs::rename(&backup, &data) {
                result.error
                    .push_str(&format!("; rollback failed: {rollback_error}"));
            }
        }
        return result;
    }

    result.applied = true;
    result.ok = finalize_marker(&marker, &root, &token, &mut result.error);
    if result.ok {
        result.backup = promote_backup_dir(state_root, &backup, &token);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{
        apply_pending, copy_data_tree, extended_length_path, is_safe_token, queue,
    };
    use std::path::{Path, PathBuf};

    fn temporary_root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "neatpane-portable-migration-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test root");
        path
    }

    #[test]
    fn tokens_are_digits_and_dashes_only() {
        assert!(is_safe_token("1234567890"));
        assert!(is_safe_token("2026-01-02-"));
        assert!(!is_safe_token(""));
        assert!(!is_safe_token("../escape"));
        assert!(!is_safe_token("12 34"));
        assert!(!is_safe_token(&"1".repeat(97)));
    }

    #[test]
    fn extended_paths_use_the_verbatim_prefix() {
        let path = extended_length_path(Path::new(r"C:\foo\..\bar"));
        assert_eq!(path.unwrap(), PathBuf::from(r"\\?\C:\bar"));
    }

    #[test]
    fn copy_queue_and_apply_swap_data_with_backup() {
        let root = temporary_root("apply");
        let source = root.join("source");
        std::fs::create_dir_all(source.join("nested")).expect("create source");
        std::fs::write(source.join("NeatPane.layout.json"), b"new layout").expect("write layout");
        std::fs::write(source.join("nested").join("file.txt"), b"nested").expect("write nested");

        let staging = root
            .join("TempState")
            .join("PortableMigration")
            .join("staging-123");
        let copied = copy_data_tree(&source, &staging);
        assert!(copied.ok, "{}", copied.error);
        assert_eq!(copied.files, 2);
        assert_eq!(copied.bytes, 10 + 6);

        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("create data");
        std::fs::write(data.join("old.json"), b"old").expect("write old data");

        queue(&root, "123").expect("queue migration");
        let applied = apply_pending(&root);
        assert!(applied.ok, "{}", applied.error);
        assert!(applied.pending);
        assert!(applied.applied);
        assert_eq!(
            std::fs::read(data.join("NeatPane.layout.json")).unwrap(),
            b"new layout"
        );
        assert_eq!(
            std::fs::read(applied.backup.join("old.json")).unwrap(),
            b"old"
        );

        let again = apply_pending(&root);
        assert!(again.ok);
        assert!(!again.pending);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn queue_rejects_invalid_tokens_and_staging() {
        let root = temporary_root("queue");
        assert_eq!(
            queue(&root, "abc").unwrap_err(),
            "invalid migration token"
        );
        assert_eq!(
            queue(&root, "123").unwrap_err(),
            "staged portable data is missing or invalid"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_rejects_missing_source() {
        let root = temporary_root("missing");
        let copied = copy_data_tree(&root.join("absent"), &root.join("out"));
        assert!(!copied.ok);
        assert!(copied.error.starts_with("cannot inspect migration source"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
