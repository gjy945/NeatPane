//! Native taskbar handling for the Shell Bar ("takeover" mode).
//!
//! Takeover never kills `explorer.exe` or touches the taskbar window. It only
//! flips `ABS_AUTOHIDE` through `SHAppBarMessage(ABM_SETSTATE)` and restores
//! the captured original value on shutdown, crash recovery or emergency exit.

use crate::data_paths::get_data_file_path;
use crate::dock_settings::{is_system_taskbar_auto_hide_enabled, set_system_taskbar_auto_hide_enabled};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

const RECOVERY_FILE_NAME: &str = "NeatPane.topbar-recovery.json";

/// Owns the auto-hide override applied by takeover mode.
#[derive(Default)]
pub struct TaskbarLease {
    original_auto_hide: Option<bool>,
}

impl TaskbarLease {
    pub fn is_active(&self) -> bool {
        self.original_auto_hide.is_some()
    }

    /// Enables native taskbar auto-hide, remembering the previous value.
    /// Idempotent while a lease is held.
    pub fn acquire(&mut self) -> bool {
        if self.original_auto_hide.is_some() {
            return true;
        }
        let original = is_system_taskbar_auto_hide_enabled();
        if !set_system_taskbar_auto_hide_enabled(true) {
            write_diagnostic_log_entry(
                "TopBar takeover: failed to enable taskbar auto-hide",
                DiagnosticLogLevel::Warning,
            );
            return false;
        }
        self.original_auto_hide = Some(original);
        write_recovery_marker(original);
        write_diagnostic_log_entry(
            &format!("TopBar takeover: native taskbar auto-hide ON (original={original})"),
            DiagnosticLogLevel::Info,
        );
        true
    }

    /// Restores the captured original auto-hide state and clears the recovery
    /// marker once the shell accepted the restore.
    pub fn restore(&mut self) {
        let Some(original) = self.original_auto_hide.take() else {
            return;
        };
        if set_system_taskbar_auto_hide_enabled(original) {
            remove_recovery_marker();
            write_diagnostic_log_entry(
                &format!("TopBar takeover: native taskbar auto-hide restored={original}"),
                DiagnosticLogLevel::Info,
            );
        } else {
            // Keep the lease and marker so a later attempt can retry.
            self.original_auto_hide = Some(original);
            write_diagnostic_log_entry(
                "TopBar takeover: failed to restore taskbar auto-hide",
                DiagnosticLogLevel::Warning,
            );
        }
    }
}

impl Drop for TaskbarLease {
    fn drop(&mut self) {
        self.restore();
    }
}

fn recovery_path() -> std::path::PathBuf {
    get_data_file_path(RECOVERY_FILE_NAME)
}

fn write_recovery_marker(original_auto_hide: bool) {
    let json = serde_json::json!({ "taskbarAutoHide": original_auto_hide });
    if let Ok(bytes) = serde_json::to_vec_pretty(&json) {
        let mut error = None;
        if !crate::atomic_file::write_all(&recovery_path(), &bytes, None, &mut error) {
            write_diagnostic_log_entry(
                &format!("TopBar recovery marker write failed: {error:?}"),
                DiagnosticLogLevel::Warning,
            );
        }
    }
}

fn read_recovery_marker() -> Option<bool> {
    let mut contents = String::new();
    let mut error = None;
    if !crate::atomic_file::read_all(&recovery_path(), &mut contents, &mut error) {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(&contents).ok()?;
    value.get("taskbarAutoHide").and_then(serde_json::Value::as_bool)
}

fn remove_recovery_marker() {
    let path = recovery_path();
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
}

/// Startup self-check: if the previous process exited abnormally while
/// holding a takeover lease, restore the native taskbar auto-hide state.
/// Runs before the app's own taskbar policy is applied.
pub fn recover_stale_lease_at_startup() {
    let Some(original) = read_recovery_marker() else {
        remove_recovery_marker();
        return;
    };
    if set_system_taskbar_auto_hide_enabled(original) {
        remove_recovery_marker();
        write_diagnostic_log_entry(
            &format!("TopBar stale takeover recovered: taskbar auto-hide={original}"),
            DiagnosticLogLevel::Info,
        );
    } else {
        write_diagnostic_log_entry(
            "TopBar stale takeover recovery failed; marker kept for next start",
            DiagnosticLogLevel::Warning,
        );
    }
}
