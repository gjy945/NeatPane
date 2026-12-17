//! Port of the legacy `src/data_paths.h/.cpp`.
//!
//! Resolves the user data directory for both deployments and migrates legacy
//! data files and directories into it.

use std::path::{Path, PathBuf};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, FindClose, FindFirstFileW, FindNextFileW, GetFileAttributesW, MoveFileExW,
    RemoveDirectoryW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES, MOVEFILE_COPY_ALLOWED,
    MOVE_FILE_FLAGS, MOVEFILE_WRITE_THROUGH, WIN32_FIND_DATAW,
};
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringA;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::UI::Shell::PathRemoveFileSpecW;

use crate::deployment_context::{get_package_local_state_path, is_packaged};
use crate::portable_data_migration;

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn path_exists(path: &Path) -> bool {
    let wide = wide(path);
    // SAFETY: `wide` is NUL-terminated.
    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) != INVALID_FILE_ATTRIBUTES }
}

fn directory_exists(path: &Path) -> bool {
    let wide = wide(path);
    // SAFETY: `wide` is NUL-terminated.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
}

fn join_path(base: &Path, leaf: &str) -> PathBuf {
    if base.as_os_str().is_empty() {
        return PathBuf::from(leaf);
    }
    base.join(leaf)
}

fn looks_like_bare_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['\\', '/', ':'])
}

fn ensure_directory(path: &Path) {
    if path.as_os_str().is_empty() || directory_exists(path) {
        return;
    }
    let wide = wide(path);
    // SAFETY: `wide` is NUL-terminated.
    let _ = unsafe { CreateDirectoryW(PCWSTR(wide.as_ptr()), None) };
}

fn move_path(legacy_path: &Path, current_path: &Path) {
    let source = wide(legacy_path);
    let target = wide(current_path);
    let flags = MOVE_FILE_FLAGS(MOVEFILE_COPY_ALLOWED.0 | MOVEFILE_WRITE_THROUGH.0);
    // SAFETY: both paths are NUL-terminated.
    let _ = unsafe { MoveFileExW(PCWSTR(source.as_ptr()), PCWSTR(target.as_ptr()), flags) };
}

fn migrate_path_if_needed(legacy_path: &Path, current_path: &Path) {
    if !path_exists(legacy_path) || path_exists(current_path) {
        return;
    }
    move_path(legacy_path, current_path);
}

fn find_data_file_name(data: &WIN32_FIND_DATAW) -> String {
    let length = data
        .cFileName
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(data.cFileName.len());
    String::from_utf16_lossy(&data.cFileName[..length])
}

/// Moves files with a legacy brand prefix in `source_dir` to the new prefix in
/// `target_dir`. Covers `SnowDesktop` (upstream) and `TidyDesktop` (previous
/// brand) names for layouts, settings, themes, wallpapers and logs.
fn migrate_brand_prefixed_files(source_dir: &Path, target_dir: &Path) {
    if source_dir.as_os_str().is_empty()
        || target_dir.as_os_str().is_empty()
        || !directory_exists(source_dir)
    {
        return;
    }

    const LEGACY_PREFIXES: [&str; 2] = ["SnowDesktop", "TidyDesktop"];
    const CURRENT_PREFIX: &str = "NeatPane";

    for prefix in LEGACY_PREFIXES {
        let prefix_length = prefix.len();
        let pattern = wide(&join_path(source_dir, &format!("{prefix}*")));
        let mut data = WIN32_FIND_DATAW::default();
        // SAFETY: `pattern` is NUL-terminated and `data` is writable.
        let Ok(find) = (unsafe { FindFirstFileW(PCWSTR(pattern.as_ptr()), &mut data) }) else {
            continue;
        };

        loop {
            if (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) == 0 {
                let name = find_data_file_name(&data);
                if name.len() >= prefix_length {
                    let current_name = format!("{CURRENT_PREFIX}{}", &name[prefix_length..]);
                    migrate_path_if_needed(
                        &join_path(source_dir, &name),
                        &join_path(target_dir, &current_name),
                    );
                }
            }
            // SAFETY: `find` is a live search handle.
            if unsafe { FindNextFileW(find, &mut data) }.is_err() {
                break;
            }
        }

        // SAFETY: `find` came from `FindFirstFileW` and is closed once.
        let _ = unsafe { FindClose(find) };
    }
}

fn migrate_directory_path_if_needed(legacy_path: &Path, current_path: &Path) {
    if !directory_exists(legacy_path) {
        return;
    }

    if !path_exists(current_path) {
        move_path(legacy_path, current_path);
        return;
    }

    if !directory_exists(current_path) {
        return;
    }

    let search_path = wide(&join_path(legacy_path, "*"));
    let mut find_data = WIN32_FIND_DATAW::default();
    // SAFETY: `search_path` is NUL-terminated and `find_data` is writable.
    let Ok(find) = (unsafe { FindFirstFileW(PCWSTR(search_path.as_ptr()), &mut find_data) }) else {
        return;
    };

    loop {
        let name = find_data_file_name(&find_data);
        if name != "." && name != ".." {
            let target = join_path(current_path, &name);
            if !path_exists(&target) {
                move_path(&join_path(legacy_path, &name), &target);
            }
        }
        // SAFETY: `find` is a live search handle.
        if unsafe { FindNextFileW(find, &mut find_data) }.is_err() {
            break;
        }
    }

    // SAFETY: `find` came from `FindFirstFileW` and is closed once.
    let _ = unsafe { FindClose(find) };
    let legacy = wide(legacy_path);
    // SAFETY: `legacy` is NUL-terminated.
    let _ = unsafe { RemoveDirectoryW(PCWSTR(legacy.as_ptr())) };
}

/// Returns the executable directory, or `"."` on failure.
pub fn get_executable_directory_path() -> PathBuf {
    const MAX_PATH: usize = 260;
    let mut path = [0u16; MAX_PATH];
    // SAFETY: the buffer is `MAX_PATH` UTF-16 units long.
    let length = unsafe { GetModuleFileNameW(None, &mut path) };
    if length == 0 || length as usize >= MAX_PATH {
        return PathBuf::from(".");
    }
    // SAFETY: the buffer is NUL-terminated by `GetModuleFileNameW`.
    let _ = unsafe { PathRemoveFileSpecW(PWSTR(path.as_mut_ptr())) };
    let length = path.iter().position(|&unit| unit == 0).unwrap_or(MAX_PATH);
    PathBuf::from(String::from_utf16_lossy(&path[..length]))
}

/// Returns the writable data directory for the current deployment.
pub fn get_data_directory_path() -> PathBuf {
    let package_local_state = get_package_local_state_path();
    let data_dir = if !package_local_state.as_os_str().is_empty() {
        join_path(&package_local_state, "data")
    } else {
        join_path(&get_executable_directory_path(), "data")
    };
    ensure_directory(&data_dir);
    data_dir
}

/// Returns a path below the data directory, migrating the legacy same-name
/// file when it exists beside the executable or in the package `LocalState`.
pub fn get_data_file_path(filename: &str) -> PathBuf {
    if !looks_like_bare_name(filename) {
        return PathBuf::from(filename);
    }

    let mut legacy_dir = get_package_local_state_path();
    if legacy_dir.as_os_str().is_empty() {
        legacy_dir = get_executable_directory_path();
    }
    let data_dir = get_data_directory_path();
    let legacy_path = join_path(&legacy_dir, filename);
    let current_path = join_path(&data_dir, filename);
    migrate_path_if_needed(&legacy_path, &current_path);
    current_path
}

/// Returns a subdirectory below the data directory, migrating the legacy
/// same-name directory when it exists beside the executable or in `LocalState`.
pub fn get_data_subdirectory_path(dirname: &str) -> PathBuf {
    if !looks_like_bare_name(dirname) {
        return PathBuf::from(dirname);
    }

    let mut legacy_dir = get_package_local_state_path();
    if legacy_dir.as_os_str().is_empty() {
        legacy_dir = get_executable_directory_path();
    }
    let data_dir = get_data_directory_path();
    let legacy_path = join_path(&legacy_dir, dirname);
    let current_path = join_path(&data_dir, dirname);
    migrate_directory_path_if_needed(&legacy_path, &current_path);
    ensure_directory(&current_path);
    current_path
}

/// Migrates every known legacy user-data path at startup.
pub fn migrate_legacy_data_paths() {
    let mut state_root = get_package_local_state_path();
    if state_root.as_os_str().is_empty() {
        state_root = get_executable_directory_path();
    }
    let portable_migration = portable_data_migration::apply_pending(&state_root);
    if !portable_migration.ok {
        let message = format!(
            "NeatPane: pending portable data migration failed: {}\n",
            portable_migration.error
        );
        let message: Vec<u8> = message.bytes().chain([0]).collect();
        // SAFETY: `message` is NUL-terminated.
        unsafe { OutputDebugStringA(windows::core::PCSTR(message.as_ptr())) };
    }
    portable_data_migration::promote_completed_backups(&state_root);

    // Rename legacy branded files to `NeatPane.*` so layouts, settings,
    // wallpapers, themes and logs survive the upgrade.
    let data_dir = get_data_directory_path();
    migrate_brand_prefixed_files(&data_dir, &data_dir);

    let mut legacy_dir = get_package_local_state_path();
    if legacy_dir.as_os_str().is_empty() {
        legacy_dir = get_executable_directory_path();
    }
    if !legacy_dir.as_os_str().is_empty() {
        migrate_brand_prefixed_files(&legacy_dir, &data_dir);
    }

    get_data_subdirectory_path("backups");
    // Older MSIX builds exposed user-created loose Lua components directly
    // under LocalState\widgets. Move that directory before the package manager
    // scans LocalState\data\widgets so the migration wizard can still find it.
    // Portable builds keep their bundled packages beside the executable, so
    // treating that directory as legacy user data would move every built-in
    // package out of the scan root.
    if is_packaged() {
        get_data_subdirectory_path("widgets");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        get_data_file_path, get_executable_directory_path, join_path, looks_like_bare_name,
    };
    use std::path::PathBuf;

    #[test]
    fn bare_names_reject_path_separators_and_drives() {
        assert!(looks_like_bare_name("NeatPane.layout.json"));
        assert!(!looks_like_bare_name(""));
        assert!(!looks_like_bare_name("sub\\file.json"));
        assert!(!looks_like_bare_name("sub/file.json"));
        assert!(!looks_like_bare_name("C:file.json"));
    }

    #[test]
    fn join_path_matches_legacy_join() {
        assert_eq!(
            join_path(&PathBuf::from("C:\\app"), "data"),
            PathBuf::from("C:\\app\\data")
        );
        assert_eq!(
            join_path(&PathBuf::from("C:\\app\\"), "data"),
            PathBuf::from("C:\\app\\data")
        );
        assert_eq!(join_path(&PathBuf::new(), "data"), PathBuf::from("data"));
    }

    #[test]
    fn executable_directory_is_absolute() {
        let directory = get_executable_directory_path();
        assert!(directory.is_absolute());
    }

    #[test]
    fn nested_name_is_returned_unchanged() {
        assert_eq!(
            get_data_file_path("nested\\file.json"),
            PathBuf::from("nested\\file.json")
        );
    }
}
