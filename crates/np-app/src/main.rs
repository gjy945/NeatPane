//! Port of the legacy `src/main.cpp`.
//!
//! Entry point: CEF sub-process dispatch, autostart helpers, single-instance
//! arbitration, crash handling and the `DesktopApp` message loop.

#![windows_subsystem = "windows"]

use windows::core::PCWSTR;
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::System::Environment::GetCommandLineW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegDeleteKeyValueW, HKEY_CURRENT_USER};

use np_app::app::desktop_app::DesktopApp;
use np_app::autostart_task::{register_auto_start_task, unregister_auto_start_task};
use np_app::crashlog::install_crash_handler;
use np_app::single_instance::{
    find_existing_instance, notify_existing_instance, parse_restart_predecessor_process_id,
    wait_for_restart_predecessor, AcquireResult, Guard,
};
use np_app::utils::restore_explorer_icon_layer_now;
use np_app::wallpaper::web_wallpaper_host::cef_subprocess_dispatch;

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn command_line_string() -> String {
    // SAFETY: `GetCommandLineW` returns a process-lifetime string.
    let command_line = unsafe { GetCommandLineW() };
    if command_line.0.is_null() {
        return String::new();
    }
    // SAFETY: the pointer is a NUL-terminated UTF-16 string.
    unsafe { command_line.to_string().unwrap_or_default() }
}

fn delete_crash_counter() {
    let subkey = wide_z("Software\\NeatPane");
    let value = wide_z("CrashTicks");
    // SAFETY: both strings are NUL-terminated and the key may not exist.
    unsafe {
        let _ = RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
        );
    }
}

/// Legacy `ResolveExistingInstance` without the cross-version task dialog:
/// the dialog's l10n resources are ported with the settings surface; until
/// then matching deployments behave exactly like the legacy fast path.
fn resolve_existing_instance() -> bool {
    if let Some(running) = find_existing_instance(0) {
        notify_existing_instance(&running);
        return false;
    }
    true
}

/// Runs `wWinMain`.
pub fn run_windows_app(instance: HINSTANCE, show_command: i32) -> i32 {
    // CEF renderer/GPU sub-processes are dispatched before anything else.
    let cef_exit = cef_subprocess_dispatch(Some(instance));
    if cef_exit >= 0 {
        return cef_exit;
    }

    let command_line = command_line_string();
    if command_line.contains("--register-autostart") {
        let mut path = vec![0u16; windows::Win32::Foundation::MAX_PATH as usize];
        let length =
            unsafe { windows::Win32::System::LibraryLoader::GetModuleFileNameW(None, &mut path) }
                as usize;
        let executable = String::from_utf16_lossy(&path[..length]);
        register_auto_start_task(&executable);
        return 0;
    }
    if command_line.contains("--unregister-autostart") {
        unregister_auto_start_task();
        return 0;
    }
    if command_line.contains("--restore-explorer-icons") {
        restore_explorer_icon_layer_now();
        return 0;
    }

    let predecessor = parse_restart_predecessor_process_id(&command_line);
    if predecessor != 0 && !wait_for_restart_predecessor(predecessor, 30_000) {
        return windows::Win32::Foundation::ERROR_TIMEOUT.0 as i32;
    }

    let mut guard = Guard::new();
    let mut acquisition = AcquireResult::Existing;
    for _attempt in 0..3 {
        if !resolve_existing_instance() {
            return 0;
        }
        acquisition = guard.acquire(None);
        match acquisition {
            AcquireResult::Primary => break,
            AcquireResult::Error => break,
            AcquireResult::Existing => {
                if find_existing_instance(5000).is_none() {
                    continue;
                }
                return 0;
            }
        }
    }
    if acquisition == AcquireResult::Error {
        return guard.last_error() as i32;
    }
    if acquisition != AcquireResult::Primary {
        return 0;
    }

    install_crash_handler();

    let mut app = Box::new(DesktopApp::new());
    unsafe { app.install_self_pointer() };
    let result = unsafe { app.run(instance, show_command) };

    if result == 0 {
        delete_crash_counter();
    }
    result
}

fn main() {
    let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default();
    let show_command = windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL.0;
    let exit_code = run_windows_app(instance, show_command);
    std::process::exit(exit_code);
}
