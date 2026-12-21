//! Port of the legacy `src/atomic_file.cpp`.
//!
//! Writes go to a side file, are flushed, optionally copied to the backup
//! path, and only then replace the destination with `MoveFileExW`. A crash can
//! therefore leave either the old file or the new one, never a partial write.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Foundation::{GetLastError, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CopyFileW, CreateFileW, DeleteFileW, FlushFileBuffers, MoveFileExW, WriteFile, CREATE_NEW,
    FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

static TEMPORARY_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn set_error(error: &mut Option<String>, operation: &str, code: u32) {
    if let Some(error) = error {
        *error = format!("{operation} failed with Win32 error {code}");
    }
}

fn make_temporary_path(destination: &Path) -> PathBuf {
    let mut path = destination.as_os_str().to_owned();
    path.push(format!(
        ".tmp.{}.{}",
        std::process::id(),
        TEMPORARY_FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    PathBuf::from(path)
}

fn write_handle(file: HANDLE, contents: &[u8], error: &mut Option<String>) -> bool {
    let mut offset = 0usize;
    while offset < contents.len() {
        let remaining = &contents[offset..];
        let request = u32::try_from(remaining.len()).unwrap_or(u32::MAX) as usize;
        let mut written = 0u32;
        // SAFETY: the slice lives through the call and `written` is writable.
        if unsafe {
            WriteFile(
                file,
                Some(&remaining[..request]),
                Some(&raw mut written),
                None,
            )
        }
        .is_err()
            || written as usize != request
        {
            set_error(error, "WriteFile", unsafe { GetLastError() }.0);
            return false;
        }
        offset += written as usize;
    }
    // SAFETY: `file` is a live handle owned by the caller.
    if unsafe { FlushFileBuffers(file) }.is_err() {
        set_error(error, "FlushFileBuffers", unsafe { GetLastError() }.0);
        return false;
    }
    true
}

fn copy_backup_atomically(
    source: &Path,
    backup: Option<&Path>,
    error: &mut Option<String>,
) -> bool {
    let Some(backup) = backup else {
        return true;
    };
    if backup.as_os_str().is_empty() || !source.exists() {
        return true;
    }
    let temporary = make_temporary_path(backup);
    let wide_source = wide(source);
    let wide_temporary = wide(&temporary);
    // SAFETY: both strings are NUL-terminated and live through the call.
    if unsafe {
        CopyFileW(
            PCWSTR(wide_source.as_ptr()),
            PCWSTR(wide_temporary.as_ptr()),
            false,
        )
    }
    .is_err()
    {
        set_error(error, "CopyFileW", unsafe { GetLastError() }.0);
        let _ = unsafe { DeleteFileW(PCWSTR(wide_temporary.as_ptr())) };
        return false;
    }
    let wide_backup = wide(backup);
    // SAFETY: all strings are NUL-terminated and live through the call.
    if unsafe {
        MoveFileExW(
            PCWSTR(wide_temporary.as_ptr()),
            PCWSTR(wide_backup.as_ptr()),
            MOVEFILE_REPLACE_EXISTING,
        )
    }
    .is_err()
    {
        set_error(error, "MoveFileExW(backup)", unsafe { GetLastError() }.0);
        let _ = unsafe { DeleteFileW(PCWSTR(wide_temporary.as_ptr())) };
        return false;
    }
    true
}

/// Reads the whole file into `contents`.
pub fn read_all(path: &Path, contents: &mut String, error: &mut Option<String>) -> bool {
    if let Some(error) = error.as_mut() {
        error.clear();
    }
    contents.clear();
    match std::fs::read(path) {
        Ok(bytes) => {
            *contents = String::from_utf8_lossy(&bytes).into_owned();
            true
        }
        Err(io) => {
            if let Some(error) = error.as_mut() {
                *error = if io.kind() == std::io::ErrorKind::NotFound
                    || io.kind() == std::io::ErrorKind::PermissionDenied
                {
                    "cannot open file for reading".to_owned()
                } else {
                    "cannot read complete file".to_owned()
                };
            }
            false
        }
    }
}

/// Writes `contents` atomically, refreshing `backup_path` first when supplied.
pub fn write_all(
    path: &Path,
    contents: &[u8],
    backup_path: Option<&Path>,
    error: &mut Option<String>,
) -> bool {
    if let Some(error) = error.as_mut() {
        error.clear();
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(io) = std::fs::create_dir_all(parent) {
                if let Some(error) = error.as_mut() {
                    *error = format!("cannot create parent directory: {io}");
                }
                return false;
            }
        }
    }

    let temporary = make_temporary_path(path);
    let wide_temporary = wide(&temporary);
    // SAFETY: the path is NUL-terminated; the returned handle is checked.
    let file = unsafe {
        CreateFileW(
            PCWSTR(wide_temporary.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    let Ok(file) = file else {
        set_error(error, "CreateFileW", unsafe { GetLastError() }.0);
        return false;
    };

    let wrote = write_handle(file, contents, error);
    // SAFETY: `file` came from `CreateFileW` and is closed exactly once.
    let closed = unsafe { CloseHandle(file) }.is_ok();
    if !wrote || !closed {
        if wrote && !closed {
            set_error(error, "CloseHandle", unsafe { GetLastError() }.0);
        }
        let _ = unsafe { DeleteFileW(PCWSTR(wide_temporary.as_ptr())) };
        return false;
    }

    if !copy_backup_atomically(path, backup_path, error) {
        let _ = unsafe { DeleteFileW(PCWSTR(wide_temporary.as_ptr())) };
        return false;
    }

    let wide_path = wide(path);
    let flags = windows::Win32::Storage::FileSystem::MOVE_FILE_FLAGS(
        MOVEFILE_REPLACE_EXISTING.0 | MOVEFILE_WRITE_THROUGH.0,
    );
    // SAFETY: both paths are NUL-terminated and live through the call.
    if unsafe {
        MoveFileExW(
            PCWSTR(wide_temporary.as_ptr()),
            PCWSTR(wide_path.as_ptr()),
            flags,
        )
    }
    .is_err()
    {
        set_error(error, "MoveFileExW", unsafe { GetLastError() }.0);
        let _ = unsafe { DeleteFileW(PCWSTR(wide_temporary.as_ptr())) };
        return false;
    }
    true
}

/// Converts a path to an `OsStr` (used by callers building sibling paths).
#[must_use]
pub fn as_os_str(path: &Path) -> &OsStr {
    path.as_os_str()
}

#[cfg(test)]
mod tests {
    use super::{read_all, write_all};

    #[test]
    fn writes_and_reads_round_trip() {
        let root =
            std::env::temp_dir().join(format!("neatpane-atomic-file-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("data.json");
        let backup = root.join("data.json.bak");
        let mut error = None;
        assert!(write_all(&path, b"first", Some(&backup), &mut error));
        assert!(write_all(&path, b"second", Some(&backup), &mut error));
        let mut contents = String::new();
        assert!(read_all(&path, &mut contents, &mut error));
        assert_eq!(contents, "second");
        let mut old = String::new();
        assert!(read_all(&backup, &mut old, &mut error));
        assert_eq!(old, "first");
        let _ = std::fs::remove_dir_all(&root);
    }
}
