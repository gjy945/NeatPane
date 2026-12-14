//! Port of the legacy `src/shell_context_menu_invoke.h`.

use std::path::Path;
use std::ptr;

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Globalization::{WideCharToMultiByte, CP_ACP};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    CMINVOKECOMMANDINFOEX, FOLDERID_Desktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};

pub fn desktop_shell_invocation_directory() -> String {
    // SAFETY: `SHGetKnownFolderPath` returns a valid string freed below.
    let Ok(path) = (unsafe {
        SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)
    }) else {
        return String::new();
    };
    if path.is_null() {
        return String::new();
    }
    // SAFETY: SHGetKnownFolderPath returned a valid NUL-terminated string.
    let text = unsafe { path.to_string() }.unwrap_or_default();
    // SAFETY: the pointer came from SHGetKnownFolderPath.
    unsafe { CoTaskMemFree(Some(path.0.cast())) };
    text
}

pub fn shell_invocation_directory_for_item(item_path: &str) -> String {
    if item_path.is_empty() {
        return String::new();
    }
    let wide: Vec<u16> = item_path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the path is NUL-terminated.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
        return item_path.to_string();
    }
    Path::new(item_path)
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Owns the wide/ANSI directory buffers referenced by a `CMINVOKECOMMANDINFOEX`.
#[derive(Debug, Default)]
pub struct ShellInvocationDirectoryStorage {
    directory_wide: Vec<u16>,
    ansi_storage: Vec<u8>,
}

impl ShellInvocationDirectoryStorage {
    pub fn new(directory: &str) -> Self {
        Self {
            directory_wide: if directory.is_empty() {
                Vec::new()
            } else {
                directory
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect()
            },
            ansi_storage: Vec::new(),
        }
    }

    pub fn apply(&mut self, invoke: &mut CMINVOKECOMMANDINFOEX) {
        invoke.lpDirectory = PCSTR::null();
        invoke.lpDirectoryW = if self.directory_wide.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(self.directory_wide.as_ptr())
        };
        self.ansi_storage.clear();
        if self.directory_wide.is_empty() {
            return;
        }

        // SAFETY: the wide string is NUL-terminated and querying the required size is valid.
        let byte_count = unsafe {
            WideCharToMultiByte(
                CP_ACP,
                0,
                &self.directory_wide,
                None,
                PCSTR::null(),
                None,
            )
        };
        if byte_count <= 0 {
            return;
        }
        self.ansi_storage.resize(byte_count as usize, 0);
        // SAFETY: the destination buffer has the length reported by the first call.
        let written = unsafe {
            WideCharToMultiByte(
                CP_ACP,
                0,
                &self.directory_wide,
                Some(&mut self.ansi_storage),
                PCSTR::null(),
                None,
            )
        };
        if written > 0 {
            invoke.lpDirectory = PCSTR(self.ansi_storage.as_ptr());
        }
    }
}

pub fn set_shell_invocation_directory(
    invoke: &mut CMINVOKECOMMANDINFOEX,
    directory: &str,
    storage: &mut ShellInvocationDirectoryStorage,
) {
    *storage = ShellInvocationDirectoryStorage::new(directory);
    storage.apply(invoke);
    let _ = ptr::null::<u8>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_directory_uses_parent_for_files_and_self_for_dirs() {
        assert_eq!(shell_invocation_directory_for_item(""), "");
        let dir = std::env::temp_dir();
        let dir_string = dir.to_string_lossy().into_owned();
        assert_eq!(shell_invocation_directory_for_item(&dir_string), dir_string);
        let file = dir.join("definitely_missing_file_12345.txt");
        let expected_parent = dir_string.trim_end_matches(['\\', '/']);
        assert_eq!(
            shell_invocation_directory_for_item(&file.to_string_lossy()),
            expected_parent
        );
    }

    #[test]
    fn storage_populates_wide_and_ansi_directory() {
        let mut invoke = CMINVOKECOMMANDINFOEX::default();
        let mut storage = ShellInvocationDirectoryStorage::new("");
        storage.apply(&mut invoke);
        assert!(invoke.lpDirectoryW.is_null());
        assert!(invoke.lpDirectory.is_null());

        let mut storage = ShellInvocationDirectoryStorage::new("C:\\Temp");
        storage.apply(&mut invoke);
        assert!(!invoke.lpDirectoryW.is_null());
        assert!(!invoke.lpDirectory.is_null());
        let wide = unsafe { invoke.lpDirectoryW.to_string() }.unwrap();
        assert_eq!(wide, "C:\\Temp");
        let ansi_bytes = storage.ansi_storage.clone();
        let ansi = unsafe {
            std::ffi::CStr::from_ptr(invoke.lpDirectory.0.cast())
                .to_bytes()
        };
        assert_eq!(ansi, &ansi_bytes[..ansi.len()]);
    }
}
