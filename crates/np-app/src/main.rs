//! Port of the legacy `src/main.cpp`.
//!
//! Entry point: CEF sub-process dispatch, autostart helpers, single-instance
//! arbitration, crash handling and the `DesktopApp` message loop.

#![windows_subsystem = "windows"]

use windows::core::PCWSTR;
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::System::Diagnostics::Debug::{
    SetUnhandledExceptionFilter, EXCEPTION_EXECUTE_HANDLER, EXCEPTION_POINTERS,
};
use windows::Win32::System::Environment::GetCommandLineW;
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Recovery::{RegisterApplicationRestart, RESTART_NO_CRASH};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_BINARY, REG_OPTION_NON_VOLATILE,
    REG_VALUE_TYPE,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use np_app::app::desktop_app::DesktopApp;
use np_app::autostart_task::{register_auto_start_task, unregister_auto_start_task};
use np_app::crashlog::{crash_handler, install_crash_handler};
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

const CRASH_WINDOW_SECONDS: u32 = 60;
const MAX_CRASHES_IN_WINDOW: usize = 3;
const CRASH_REG_SUBKEY: &str = "Software\\NeatPane";
const CRASH_REG_VALUE_NAME: &str = "CrashTicks";

/// Legacy `ShouldPreventAutoRestart`：60 秒内崩溃 3 次就不再自动拉起。
fn should_prevent_auto_restart() -> bool {
    let subkey = wide_z(CRASH_REG_SUBKEY);
    let value_name = wide_z(CRASH_REG_VALUE_NAME);
    // SAFETY: all registry buffers are correctly sized and NUL-terminated.
    unsafe {
        let mut key = HKEY::default();
        let mut status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_READ | KEY_WRITE,
            &mut key,
        );
        if status != windows::Win32::Foundation::ERROR_SUCCESS {
            status = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut key,
                None,
            );
            if status != windows::Win32::Foundation::ERROR_SUCCESS {
                return false;
            }
        }

        let mut ticks: Vec<u32> = Vec::new();
        let mut value_type = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        if RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut size),
        ) == windows::Win32::Foundation::ERROR_SUCCESS
            && value_type == REG_BINARY
            && size >= 4
        {
            ticks.resize((size / 4) as usize, 0);
            let mut data_size = size;
            let _ = RegQueryValueExW(
                key,
                PCWSTR(value_name.as_ptr()),
                None,
                None,
                Some(ticks.as_mut_ptr().cast::<u8>()),
                Some(&mut data_size),
            );
        }

        let now = GetTickCount();
        let mut recent: Vec<u32> = ticks
            .into_iter()
            .filter(|tick| now.wrapping_sub(*tick) <= CRASH_WINDOW_SECONDS * 1000)
            .collect();
        if recent.len() >= MAX_CRASHES_IN_WINDOW {
            let _ = RegCloseKey(key);
            return true;
        }
        recent.push(now);
        let bytes =
            std::slice::from_raw_parts(recent.as_ptr().cast::<u8>(), recent.len() * 4);
        let _ = RegSetValueExW(key, PCWSTR(value_name.as_ptr()), None, REG_BINARY, Some(bytes));
        let _ = RegCloseKey(key);
        false
    }
}

/// Legacy `UnhandledFilter`：写崩溃日志后按策略自动重启。
unsafe extern "system" fn unhandled_filter(info: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: `info` comes from the OS for the exception being handled.
    unsafe { crash_handler(info) };
    if !should_prevent_auto_restart() {
        let mut self_path = [0u16; 260];
        // SAFETY: the buffer is writable and correctly sized.
        let length = unsafe { GetModuleFileNameW(None, &mut self_path) } as usize;
        if length > 0 {
            self_path[length.min(self_path.len() - 1)] = 0;
        }
        let parameters = wide_z(&format!(
            "--wait-for-pid={}",
            unsafe { GetCurrentProcessId() }
        ));
        // SAFETY: both strings are NUL-terminated for the call duration.
        unsafe {
            ShellExecuteW(
                None,
                windows::core::w!("open"),
                PCWSTR(self_path.as_ptr()),
                PCWSTR(parameters.as_ptr()),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }
    EXCEPTION_EXECUTE_HANDLER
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

    /* 注册全局未处理异常过滤器与崩溃日志处理器 */
    unsafe { SetUnhandledExceptionFilter(Some(unhandled_filter)) };
    install_crash_handler();
    /* 崩溃后自动重启（不含 HANG） */
    let _ = unsafe { RegisterApplicationRestart(None, RESTART_NO_CRASH) };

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
