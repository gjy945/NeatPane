//! Robust Shell item launch helpers used by desktop, widget and folder
//! activation paths.
//!
//! `ShellExecuteW` with a child/reparented overlay window can fail for
//! namespace items (This PC, Recycle Bin) or transiently for shortcuts. This
//! helper keeps an explicit top-level dialog owner and falls back through the
//! absolute PIDL and shell namespace before giving up, logging failures so
//! silent double-click misses are diagnosable.

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    SHGetPathFromIDListW, ShellExecuteExW, ShellExecuteW, SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST,
    SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn path_from_pidl(pidl: *const c_void) -> String {
    if pidl.is_null() {
        return String::new();
    }
    let mut buffer = [0u16; 260];
    // SAFETY: non-null PIDL owned by the desktop item; buffer is writable.
    if !unsafe { SHGetPathFromIDListW(pidl.cast(), &mut buffer) }.as_bool() {
        return String::new();
    }
    let length = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
    if length == 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buffer[..length])
    }
}

fn shell_execute_ex(
    owner: HWND,
    verb: Option<&str>,
    file: Option<&str>,
    parameters: Option<&str>,
    pidl: *const c_void,
    mask: u32,
) -> windows::core::Result<()> {
    let verb_wide = verb.map(wide_z);
    let file_wide = file.map(wide_z);
    let parameters_wide = parameters.map(wide_z);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: mask,
        hwnd: owner,
        lpVerb: verb_wide
            .as_ref()
            .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
        lpFile: file_wide
            .as_ref()
            .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
        lpParameters: parameters_wide
            .as_ref()
            .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
        lpIDList: pidl as *mut c_void,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: all pointers refer to live buffers for the duration of the call.
    unsafe { ShellExecuteExW(&mut info) }
}

/// Opens a Shell item described by its parsing name / CLSID / absolute PIDL.
///
/// Returns `true` when one of the launch strategies succeeded.
pub(crate) fn launch_shell_item(
    owner: HWND,
    parsing_name: &str,
    desktop_icon_clsid: &str,
    pidl: *const c_void,
) -> bool {
    let mut file_path = parsing_name.trim().to_owned();
    if desktop_icon_clsid.is_empty()
        && (file_path.is_empty()
            || file_path.starts_with("::")
            || file_path.starts_with("shell:"))
    {
        let pidl_path = path_from_pidl(pidl);
        if !pidl_path.is_empty() {
            file_path = pidl_path;
        }
    }

    let mut last_error = String::new();

    // 1. Regular file-system path / shortcut: the fast path used historically.
    if desktop_icon_clsid.is_empty()
        && !file_path.is_empty()
        && !file_path.starts_with("::")
        && !file_path.starts_with("shell:")
    {
        match shell_execute_ex(
            owner,
            Some("open"),
            Some(&file_path),
            None,
            std::ptr::null(),
            SEE_MASK_FLAG_NO_UI,
        ) {
            Ok(()) => return true,
            Err(error) => last_error = format!("path: {error}"),
        }
    }

    // 2. Absolute PIDL: handles namespace items (This PC, Recycle Bin,
    //    Control Panel, Network...) and shell shortcuts uniformly.
    if !pidl.is_null() {
        for (mask, label) in [
            (SEE_MASK_IDLIST | SEE_MASK_FLAG_NO_UI, "pidl"),
            (SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI, "pidl-invoke"),
        ] {
            match shell_execute_ex(owner, Some("open"), None, None, pidl, mask) {
                Ok(()) => {
                    write_diagnostic_log_entry(
                        &format!(
                            "Shell launch fallback ({label}) succeeded for '{parsing_name}' clsid='{desktop_icon_clsid}'"
                        ),
                        DiagnosticLogLevel::Warning,
                    );
                    return true;
                }
                Err(error) => last_error = format!("{label}: {error}"),
            }
        }
    }

    // 3. Shell namespace targets through Explorer.
    let shell_target = if !desktop_icon_clsid.is_empty() {
        format!("shell:::{desktop_icon_clsid}")
    } else if parsing_name.trim().starts_with("shell:") {
        parsing_name.trim().to_owned()
    } else if parsing_name.trim().starts_with("::{") {
        format!("shell:{}", parsing_name.trim())
    } else if file_path.is_empty() {
        String::new()
    } else {
        // Last-resort path fallback uses ShellExecuteW below.
        String::new()
    };
    if !shell_target.is_empty() {
        match shell_execute_ex(
            owner,
            Some("open"),
            Some("explorer.exe"),
            Some(&shell_target),
            std::ptr::null(),
            SEE_MASK_FLAG_NO_UI,
        ) {
            Ok(()) => {
                write_diagnostic_log_entry(
                    &format!(
                        "Shell launch fallback (explorer) succeeded for '{parsing_name}' clsid='{desktop_icon_clsid}'"
                    ),
                    DiagnosticLogLevel::Warning,
                );
                return true;
            }
            Err(error) => last_error = format!("explorer: {error}"),
        }
    }

    // 4. Preserve the legacy ShellExecuteW call as the final attempt. It also
    //    surfaces Shell-provided error UI (owned by the hidden helper window)
    //    when the target itself is broken or missing.
    if !file_path.is_empty() && !file_path.starts_with("::") && !file_path.starts_with("shell:") {
        let operation = wide_z("open");
        let file_wide = wide_z(&file_path);
        // SAFETY: strings are NUL-terminated; owner is valid or null.
        let result = unsafe {
            ShellExecuteW(
                Some(owner),
                PCWSTR(operation.as_ptr()),
                PCWSTR(file_wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize > 32 {
            write_diagnostic_log_entry(
                &format!("Shell launch fallback (ShellExecuteW) succeeded for '{parsing_name}'"),
                DiagnosticLogLevel::Warning,
            );
            return true;
        }
        last_error = format!("{last_error}; ShellExecuteW returned {}", result.0 as isize);
    }

    write_diagnostic_log_entry(
        &format!(
            "Shell launch failed for parsing_name='{parsing_name}' clsid='{desktop_icon_clsid}' pidl={pidl:p}: {last_error}"
        ),
        DiagnosticLogLevel::Error,
    );
    false
}

/// Opens a plain file-system path (folder entry, dock folder, etc.).
pub(crate) fn open_shell_path(owner: HWND, path: &str) -> bool {
    launch_shell_item(owner, path, "", std::ptr::null())
}

/// Launches a path/shortcut elevated through the `runas` Shell verb.
pub(crate) fn open_shell_path_as_admin(owner: HWND, path: &str) -> bool {
    let verb = wide_z("runas");
    let file = wide_z(path);
    // SAFETY: both strings are NUL-terminated and live for the call.
    let result = unsafe {
        ShellExecuteW(
            Some(owner),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}
