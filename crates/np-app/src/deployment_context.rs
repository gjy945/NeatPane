//! Port of the legacy `src/deployment_context.h/.cpp`.
//!
//! Adapts the portable build and the MSIX package build: package detection,
//! the package `LocalState` directory, the Explorer taskbar-hook DLL path, the
//! Microsoft Store URI and the packaged `StartupTask` auto-start state.

use std::future::IntoFuture;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::thread;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows::Win32::Storage::Packaging::Appx::{
    GetCurrentPackageFamilyName, GetCurrentPackageFullName, GetPackagesByPackageFamily,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
    REG_DWORD, REG_VALUE_TYPE,
};
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, FOLDERID_LocalAppData, KF_FLAG_CREATE};

use crate::data_paths::get_executable_directory_path;

/// Mirrors `NEATPANE_VERSION` from the legacy CMake build.
pub const VERSION: &str = "1.3.13.0";
/// Mirrors `NEATPANE_STORE_ID` from `packaging/store-identity.json`.
pub const STORE_ID: &str = "9PLLGJVL4LC3";
/// Mirrors `NEATPANE_PACKAGE_FAMILY_NAME` from `packaging/store-identity.json`.
pub const PACKAGE_FAMILY_NAME: &str = "64E2EDAE.TidyDesktop_fxb2gaxa7nhr2";

const STARTUP_TASK_ID: &str = "NeatPaneStartup";
const TASKBAR_HOOK_FILENAME: &str = "NeatPaneTaskbarHook.dll";
const STORE_PRODUCT_PAGE_PREFIX: &str = "ms-windows-store://pdp/?ProductId=";

/// Full state of the MSIX `StartupTask`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackagedAutoStartState {
    Unavailable,
    Disabled,
    DisabledByUser,
    Enabled,
    DisabledByPolicy,
    EnabledByPolicy,
}

/// Returns whether the current process has an MSIX package identity.
pub fn is_packaged() -> bool {
    static PACKAGED: OnceLock<bool> = OnceLock::new();
    *PACKAGED.get_or_init(|| {
        let mut length = 0u32;
        // SAFETY: the length-only query accepts a null package name.
        (unsafe { GetCurrentPackageFullName(&mut length, None) }) == ERROR_INSUFFICIENT_BUFFER
    })
}

fn current_package_family_name_string() -> Option<String> {
    let mut length = 0u32;
    // SAFETY: the length-only query accepts a null package name.
    if unsafe { GetCurrentPackageFamilyName(&mut length, None) } != ERROR_INSUFFICIENT_BUFFER
        || length <= 1
    {
        return None;
    }

    let mut family_name = vec![0u16; length as usize];
    // SAFETY: the buffer is `length` UTF-16 units long.
    if unsafe { GetCurrentPackageFamilyName(&mut length, Some(PWSTR(family_name.as_mut_ptr()))) }
        != ERROR_SUCCESS
    {
        return None;
    }
    family_name.truncate(length.saturating_sub(1) as usize);
    Some(String::from_utf16_lossy(&family_name))
}

/// Returns the MSIX `LocalState` directory, or an empty path for portable
/// builds and failures.
pub fn get_package_local_state_path() -> PathBuf {
    if !is_packaged() {
        return PathBuf::new();
    }

    let Some(family_name) = current_package_family_name_string() else {
        return PathBuf::new();
    };

    // SAFETY: the known-folder query is read-only and returns an owned pointer.
    let Ok(local_app_data) = (unsafe {
        SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_CREATE, None)
    }) else {
        return PathBuf::new();
    };
    // SAFETY: `local_app_data` is the NUL-terminated string just returned.
    let base = unsafe { local_app_data.to_string() };
    // SAFETY: the pointer came from `SHGetKnownFolderPath` and is freed once.
    unsafe { CoTaskMemFree(Some(local_app_data.0 as *const core::ffi::c_void)) };
    let Ok(base) = base else {
        return PathBuf::new();
    };

    let path = PathBuf::from(base)
        .join("Packages")
        .join(family_name)
        .join("LocalState");
    match std::fs::create_dir_all(&path) {
        Ok(()) => path,
        Err(_) if path.is_dir() => path,
        Err(_) => PathBuf::new(),
    }
}

/// Returns a taskbar-hook DLL path Explorer can load.
///
/// Portable builds use the DLL beside the executable; packaged builds first
/// copy it to `LocalState\TempState\<version>` so Explorer never reads from
/// `WindowsApps`.
pub fn get_taskbar_hook_path() -> PathBuf {
    let source = get_executable_directory_path().join(TASKBAR_HOOK_FILENAME);
    if !is_packaged() {
        return source;
    }

    let local_state = get_package_local_state_path();
    if local_state.as_os_str().is_empty() {
        return source;
    }

    let target_directory = local_state.join("TempState").join(VERSION);
    let target = target_directory.join(TASKBAR_HOOK_FILENAME);

    if std::fs::create_dir_all(&target_directory).is_err() {
        return source;
    }
    let copied = std::fs::copy(&source, &target).is_ok();
    if copied || target.is_file() {
        return target;
    }
    source
}

/// Returns the Microsoft Store product page URI.
pub fn get_store_product_page_uri() -> String {
    if STORE_ID.is_empty() {
        return String::new();
    }
    format!("{STORE_PRODUCT_PAGE_PREFIX}{STORE_ID}")
}

fn convert_startup_task_state(state: StartupTaskState) -> PackagedAutoStartState {
    if state == StartupTaskState::Disabled {
        PackagedAutoStartState::Disabled
    } else if state == StartupTaskState::DisabledByUser {
        PackagedAutoStartState::DisabledByUser
    } else if state == StartupTaskState::Enabled {
        PackagedAutoStartState::Enabled
    } else if state == StartupTaskState::DisabledByPolicy {
        PackagedAutoStartState::DisabledByPolicy
    } else if state == StartupTaskState::EnabledByPolicy {
        PackagedAutoStartState::EnabledByPolicy
    } else {
        PackagedAutoStartState::Unavailable
    }
}

fn convert_raw_startup_task_state(state: u32) -> PackagedAutoStartState {
    match state {
        0 => PackagedAutoStartState::Disabled,
        1 => PackagedAutoStartState::DisabledByUser,
        2 => PackagedAutoStartState::Enabled,
        3 => PackagedAutoStartState::DisabledByPolicy,
        4 => PackagedAutoStartState::EnabledByPolicy,
        _ => PackagedAutoStartState::Unavailable,
    }
}

fn is_store_package_registered_for_current_user() -> bool {
    let family_name: Vec<u16> = PACKAGE_FAMILY_NAME
        .encode_utf16()
        .chain([0])
        .collect();
    let mut package_count = 0u32;
    let mut buffer_length = 0u32;
    // SAFETY: all out-parameters are writable and the null buffers request
    // only the required sizes.
    let result = unsafe {
        GetPackagesByPackageFamily(
            PCWSTR(family_name.as_ptr()),
            &mut package_count,
            None,
            &mut buffer_length,
            None,
        )
    };
    result == ERROR_INSUFFICIENT_BUFFER && package_count > 0
}

/// Blocks on a WinRT async operation without pulling in an async runtime.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    loop {
        match future.as_mut().poll(&mut context) {
            std::task::Poll::Ready(value) => return value,
            std::task::Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn run_startup_task_on_mta<F>(callback: F) -> PackagedAutoStartState
where
    F: FnOnce() -> windows::core::Result<StartupTaskState> + Send + 'static,
{
    let joined = thread::spawn(move || {
        // SAFETY: initialises an MTA on this worker thread only.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let state = callback();
        // SAFETY: balances the `CoInitializeEx` above.
        unsafe { CoUninitialize() };
        state
    })
    .join();

    match joined {
        Ok(Ok(state)) => convert_startup_task_state(state),
        _ => PackagedAutoStartState::Unavailable,
    }
}

/// Queries the MSIX `StartupTask` state.
pub fn get_packaged_auto_start_state() -> PackagedAutoStartState {
    if !is_packaged() {
        return PackagedAutoStartState::Unavailable;
    }

    run_startup_task_on_mta(|| {
        let task_id = HSTRING::from(STARTUP_TASK_ID);
        let task = block_on(StartupTask::GetAsync(&task_id)?.into_future())?;
        task.State()
    })
}

/// Queries the `StartupTask` state of a Store-installed copy for this user.
///
/// Portable builds use this to detect whether the installed build already
/// owns auto-start.
pub fn get_installed_packaged_auto_start_state() -> PackagedAutoStartState {
    if is_packaged() {
        return get_packaged_auto_start_state();
    }
    if !is_store_package_registered_for_current_user() {
        return PackagedAutoStartState::Unavailable;
    }

    let sub_key = format!(
        "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\\
         CurrentVersion\\AppModel\\SystemAppData\\{PACKAGE_FAMILY_NAME}\\{STARTUP_TASK_ID}"
    );
    let sub_key: Vec<u16> = sub_key.encode_utf16().chain([0]).collect();
    let mut key = HKEY::default();
    // SAFETY: `key` receives a handle that is closed below.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_key.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
    } != ERROR_SUCCESS
    {
        return PackagedAutoStartState::Unavailable;
    }

    let mut state = 0u32;
    let mut value_type = REG_VALUE_TYPE::default();
    let mut size = std::mem::size_of::<u32>() as u32;
    let value_name: Vec<u16> = "State".encode_utf16().chain([0]).collect();
    // SAFETY: the buffer is exactly `size` bytes and `size` is writable.
    let result = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some((&mut state as *mut u32).cast::<u8>()),
            Some(&mut size),
        )
    };
    // SAFETY: `key` was opened above and is closed exactly once.
    let _ = unsafe { RegCloseKey(key) };
    if result != ERROR_SUCCESS
        || value_type != REG_DWORD
        || size != std::mem::size_of::<u32>() as u32
    {
        return PackagedAutoStartState::Unavailable;
    }
    convert_raw_startup_task_state(state)
}

/// Enables or disables the MSIX `StartupTask` and returns the resulting state.
pub fn set_packaged_auto_start_enabled(enable: bool) -> PackagedAutoStartState {
    if !is_packaged() {
        return PackagedAutoStartState::Unavailable;
    }

    run_startup_task_on_mta(move || {
        let task_id = HSTRING::from(STARTUP_TASK_ID);
        let task = block_on(StartupTask::GetAsync(&task_id)?.into_future())?;
        let state = task.State()?;
        if enable {
            if state == StartupTaskState::Disabled {
                let _ = block_on(task.RequestEnableAsync()?.into_future())?;
            }
        } else if state == StartupTaskState::Enabled {
            task.Disable()?;
        }

        let refreshed_task = block_on(StartupTask::GetAsync(&task_id)?.into_future())?;
        refreshed_task.State()
    })
}

/// Returns whether the state means auto-start is on.
pub fn is_packaged_auto_start_state_enabled(state: PackagedAutoStartState) -> bool {
    matches!(
        state,
        PackagedAutoStartState::Enabled | PackagedAutoStartState::EnabledByPolicy
    )
}

#[cfg(test)]
mod tests {
    use super::{
        convert_raw_startup_task_state, convert_startup_task_state, get_store_product_page_uri,
        get_taskbar_hook_path, is_packaged, is_packaged_auto_start_state_enabled,
        PackagedAutoStartState, STORE_ID,
    };
    use windows::ApplicationModel::StartupTaskState;

    #[test]
    fn startup_task_states_map_one_to_one() {
        assert_eq!(
            convert_startup_task_state(StartupTaskState::Disabled),
            PackagedAutoStartState::Disabled
        );
        assert_eq!(
            convert_startup_task_state(StartupTaskState::DisabledByUser),
            PackagedAutoStartState::DisabledByUser
        );
        assert_eq!(
            convert_startup_task_state(StartupTaskState::Enabled),
            PackagedAutoStartState::Enabled
        );
        assert_eq!(
            convert_startup_task_state(StartupTaskState::DisabledByPolicy),
            PackagedAutoStartState::DisabledByPolicy
        );
        assert_eq!(
            convert_startup_task_state(StartupTaskState::EnabledByPolicy),
            PackagedAutoStartState::EnabledByPolicy
        );
        assert_eq!(
            convert_startup_task_state(StartupTaskState(99)),
            PackagedAutoStartState::Unavailable
        );
    }

    #[test]
    fn raw_states_map_one_to_one() {
        assert_eq!(
            convert_raw_startup_task_state(0),
            PackagedAutoStartState::Disabled
        );
        assert_eq!(
            convert_raw_startup_task_state(4),
            PackagedAutoStartState::EnabledByPolicy
        );
        assert_eq!(
            convert_raw_startup_task_state(5),
            PackagedAutoStartState::Unavailable
        );
    }

    #[test]
    fn enabled_states_cover_policy() {
        assert!(is_packaged_auto_start_state_enabled(
            PackagedAutoStartState::Enabled
        ));
        assert!(is_packaged_auto_start_state_enabled(
            PackagedAutoStartState::EnabledByPolicy
        ));
        assert!(!is_packaged_auto_start_state_enabled(
            PackagedAutoStartState::DisabledByUser
        ));
    }

    #[test]
    fn store_uri_matches_legacy_format() {
        assert_eq!(
            get_store_product_page_uri(),
            format!("ms-windows-store://pdp/?ProductId={STORE_ID}")
        );
    }

    #[test]
    fn portable_hook_path_sits_beside_executable() {
        if is_packaged() {
            return;
        }
        let path = get_taskbar_hook_path();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("NeatPaneTaskbarHook.dll")
        );
    }
}
