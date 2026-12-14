//! Single-instance guard for the desktop takeover.

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;

/// Holds the named mutex for the lifetime of the desktop session.
pub struct InstanceGuard(Option<HANDLE>);

/// Acquires the single-instance mutex.
///
/// Returns `Ok(None)` when another process already owns it.
pub fn acquire() -> Result<Option<InstanceGuard>, Box<dyn std::error::Error>> {
    // SAFETY: the mutex is a kernel object owned by this process and closed in
    // `Drop`.
    let handle = unsafe { CreateMutexW(None, false, w!("Local\\NeatPane.Instance.v1")) }?;
    // SAFETY: reads the thread's last error, set by `CreateMutexW`.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: this handle is a reference to the existing mutex and is ours
        // to close even when the name already existed.
        let _ = unsafe { CloseHandle(handle) };
        return Ok(None);
    }
    Ok(Some(InstanceGuard(Some(handle))))
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            // SAFETY: balances `CreateMutexW` in `acquire`.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}
