//! Port of the legacy `src/item_location.h/.cpp`.
//!
//! Resolves shortcut targets and reveals file-system items in Explorer.

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, MAX_PATH};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
    WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::UI::Shell::{
    IShellLinkW, SHGetPathFromIDListW, ShellExecuteW, SLGP_RAWPATH, SLR_NOTRACK, SLR_NOUPDATE,
    SLR_NO_UI,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Shell link class identifier `CLSID_ShellLink`.
const CLSID_SHELL_LINK: windows::core::GUID =
    windows::core::GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

/// How a folder target was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FolderTargetKind {
    /// No target.
    #[default]
    None,
    /// A direct file-system directory.
    Directory,
    /// A `.lnk` shortcut whose target is a directory.
    Shortcut,
}

/// Resolved folder target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderTarget {
    /// Resolved path.
    pub path: String,
    /// Resolution kind.
    pub kind: FolderTargetKind,
    /// Whether the resolved path currently exists.
    pub available: bool,
}

impl FolderTarget {
    /// Legacy `explicit operator bool()`.
    pub fn is_valid(&self) -> bool {
        self.available && !self.path.is_empty()
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn from_wide_until_nul(buffer: &[u16]) -> String {
    let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

fn has_link_extension(path: &str) -> bool {
    // PathFindExtensionW returns the dot before the extension inside the
    // final path component, or the terminating NUL when there is none.
    let bytes = path.as_bytes();
    let Some(dot) = bytes.iter().rposition(|&b| b == b'.') else {
        return false;
    };
    if bytes[dot..].iter().any(|&b| b == b'\\' || b == b'/') {
        return false;
    }
    let extension = &path[dot..];
    extension.eq_ignore_ascii_case(".lnk")
}

fn expand_environment_path(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }

    let source = wide(path);
    // SAFETY: `source` is NUL-terminated; the first call only asks for the
    // required buffer length.
    let required = unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), None) };
    if required == 0 {
        return path.to_string();
    }

    let mut expanded = vec![0u16; required as usize];
    // SAFETY: `source` is NUL-terminated and `expanded` has `required` units.
    let written = unsafe {
        ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(expanded.as_mut_slice()))
    };
    if written == 0 {
        return path.to_string();
    }
    from_wide_until_nul(&expanded)
}

fn resolve_shell_link_target(link_path: &str) -> String {
    // SAFETY: standard COM activation of the in-proc ShellLink coclass.
    let shell_link: IShellLinkW = match unsafe {
        CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
    } {
        Ok(link) => link,
        Err(_) => return String::new(),
    };

    let persist_file: IPersistFile = match shell_link.cast::<IPersistFile>() {
        Ok(file) => file,
        Err(_) => return String::new(),
    };

    let link_wide = wide(link_path);
    // SAFETY: `link_wide` is NUL-terminated.
    if unsafe { persist_file.Load(PCWSTR(link_wide.as_ptr()), STGM_READ) }.is_err() {
        return String::new();
    }

    // Resolve without UI so stale links can still use the path stored in the
    // shortcut without interrupting a context-menu action.
    // SAFETY: null owner window and valid shell link resolve flags.
    let _ = unsafe {
        shell_link.Resolve(
            HWND::default(),
            (SLR_NO_UI | SLR_NOUPDATE | SLR_NOTRACK).0 as u32,
        )
    };

    let mut target = vec![0u16; 32768];
    let mut find_data = WIN32_FIND_DATAW::default();
    // SAFETY: `target` is a valid mutable buffer and `find_data` is writable.
    if unsafe {
        shell_link.GetPath(&mut target, &mut find_data, SLGP_RAWPATH.0 as u32)
    }
    .is_ok()
        && target[0] != 0
    {
        let target_text = from_wide_until_nul(&target);
        let expanded = expand_environment_path(&target_text);
        if !expanded.is_empty() {
            return expanded;
        }
    }

    // SAFETY: `GetIDList` returns a COM-allocated PIDL we free below.
    let pidl = unsafe { shell_link.GetIDList() };
    if let Ok(pidl) = pidl {
        if !pidl.is_null() {
            let mut file_system_path = [0u16; MAX_PATH as usize];
            // SAFETY: `pidl` is valid and the buffer is `MAX_PATH` units.
            let converted =
                unsafe { SHGetPathFromIDListW(pidl, &mut file_system_path) }.as_bool();
            // SAFETY: the PIDL was allocated by the shell link object.
            unsafe { CoTaskMemFree(Some(pidl as *const core::ffi::c_void)) };
            if converted && file_system_path[0] != 0 {
                return from_wide_until_nul(&file_system_path);
            }
        }
    }

    String::new()
}

fn file_attributes(path: &str) -> u32 {
    let wide = wide(path);
    // SAFETY: `wide` is NUL-terminated.
    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) }
}

/// Returns the path Explorer should reveal. A `.lnk` resolves to its target
/// when that target exists on the file system.
pub fn resolve_reveal_path(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }

    if has_link_extension(path) {
        let target = resolve_shell_link_target(path);
        if !target.is_empty() && file_attributes(&target) != INVALID_FILE_ATTRIBUTES {
            return target;
        }
    }

    path.to_string()
}

/// Resolves a real file-system directory or a `.lnk` whose target is one.
pub fn resolve_folder_target(path: &str) -> FolderTarget {
    if path.is_empty() {
        return FolderTarget::default();
    }

    let shortcut = has_link_extension(path);
    let candidate = if shortcut {
        resolve_shell_link_target(path)
    } else {
        path.to_string()
    };
    if candidate.is_empty() {
        return FolderTarget::default();
    }

    let attributes = file_attributes(&candidate);
    if attributes == INVALID_FILE_ATTRIBUTES && !shortcut {
        return FolderTarget::default();
    }
    if attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY.0) == 0 {
        return FolderTarget::default();
    }

    FolderTarget {
        path: candidate,
        kind: if shortcut {
            FolderTargetKind::Shortcut
        } else {
            FolderTargetKind::Directory
        },
        available: attributes != INVALID_FILE_ATTRIBUTES,
    }
}

/// True when [`resolve_reveal_path`] produces an existing file-system item.
pub fn can_reveal(path: &str) -> bool {
    let resolved = resolve_reveal_path(path);
    !resolved.is_empty() && file_attributes(&resolved) != INVALID_FILE_ATTRIBUTES
}

/// Opens Explorer with the resolved item selected.
pub fn reveal(owner: HWND, path: &str) -> bool {
    let resolved = resolve_reveal_path(path);
    if resolved.is_empty() || file_attributes(&resolved) == INVALID_FILE_ATTRIBUTES {
        return false;
    }

    let parameters = wide(&format!("/select,\"{resolved}\""));
    let operation = wide("open");
    let file = wide("explorer.exe");
    // SAFETY: all strings are NUL-terminated; the returned HINSTANCE is
    // checked as an INT_PTR against 32 per the ShellExecute convention.
    let result = unsafe {
        ShellExecuteW(
            Some(owner),
            PCWSTR(operation.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(parameters.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("np_item_location_{name}_{unique}"));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn link_extension_detection() {
        assert!(has_link_extension("C:\\foo\\bar.LNK"));
        assert!(has_link_extension("bar.lnk"));
        assert!(!has_link_extension("bar.txt"));
        assert!(!has_link_extension("C:\\foo.lnk\\bar"));
        assert!(!has_link_extension("noext"));
    }

    #[test]
    fn direct_directory_and_file_resolution() {
        let dir = temp_dir("dir");
        let dir_text = dir.to_string_lossy().to_string();
        let target = resolve_folder_target(&dir_text);
        assert_eq!(target.kind, FolderTargetKind::Directory);
        assert!(target.available);
        assert_eq!(target.path, dir_text);
        assert!(target.is_valid());

        let file = dir.join("file.txt");
        std::fs::write(&file, b"x").unwrap();
        let file_target = resolve_folder_target(&file.to_string_lossy());
        assert_eq!(file_target.kind, FolderTargetKind::None);
        assert!(!file_target.is_valid());

        let resolved = resolve_reveal_path(&dir_text);
        assert_eq!(resolved, dir_text);
        assert!(can_reveal(&dir_text));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_paths_are_unavailable() {
        assert_eq!(resolve_reveal_path(""), "");
        assert!(!can_reveal(""));
        let missing = resolve_folder_target("C:\\definitely_missing_np_path_12345");
        assert_eq!(missing, FolderTarget::default());
    }

    #[test]
    fn expand_environment_preserves_empty_and_unknown() {
        assert_eq!(expand_environment_path(""), "");
        assert_eq!(
            expand_environment_path("%NP_UNKNOWN_VAR_12345%\\x"),
            "%NP_UNKNOWN_VAR_12345%\\x"
        );
    }
}
