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
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_BINARY,
    REG_OPTION_NON_VOLATILE, REG_VALUE_TYPE,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TDCBF_CANCEL_BUTTON,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_SIZE_TO_CONTENT, TDF_USE_COMMAND_LINKS, TD_WARNING_ICON,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDCANCEL, IDNO, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONWARNING, MB_OK,
    MB_YESNOCANCEL, SW_SHOWNORMAL,
};

use np_app::app::desktop_app::DesktopApp;
use np_app::autostart_task::{register_auto_start_task, unregister_auto_start_task};
use np_app::crashlog::{crash_handler, install_crash_handler};
use np_app::data_paths::get_executable_directory_path;
use np_app::deployment_context;
use np_app::general_settings::{get_general_settings_path, load_general_settings, GeneralSettings};
use np_app::single_instance::{
    data_directories_match, describe_current_instance, find_existing_instance,
    notify_existing_instance, parse_restart_predecessor_process_id, request_existing_instance_exit,
    versions_match, wait_for_restart_predecessor, AcquireResult, Guard, InstanceInfo,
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
        let bytes = std::slice::from_raw_parts(recent.as_ptr().cast::<u8>(), recent.len() * 4);
        let _ = RegSetValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            REG_BINARY,
            Some(bytes),
        );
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
        let parameters = wide_z(&format!("--wait-for-pid={}", unsafe {
            GetCurrentProcessId()
        }));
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExistingInstanceResolution {
    ExitNewInstance,
    RetryLaunch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VersionConflictChoice {
    Switch,
    KeepRunning,
    Cancel,
}

fn initialize_startup_locale() {
    let language_directory = get_executable_directory_path().join("lang");
    np_app::l10n::init(&language_directory.to_string_lossy());
    let mut settings = GeneralSettings::default();
    if load_general_settings(&get_general_settings_path(), &mut settings) {
        np_app::l10n::set_language(&settings.language);
    }
}

fn deployment_suffix(instance: &InstanceInfo) -> String {
    if !instance.packaged {
        return String::new();
    }
    np_app::l10n::tr_format(
        "app.run.other_version_deployment_suffix",
        &[&np_app::l10n::tr("app.run.other_version_installed")],
    )
}

fn display_data_directory(path: &str) -> String {
    if path.is_empty() {
        np_app::l10n::tr("app.run.other_version_unknown_path")
    } else {
        path.to_owned()
    }
}

fn same_deployment(left: &InstanceInfo, right: &InstanceInfo) -> bool {
    if left.process_id != 0 && left.process_id == right.process_id {
        return true;
    }
    !left.data_directory.is_empty()
        && !right.data_directory.is_empty()
        && data_directories_match(&left.data_directory, &right.data_directory)
}

fn show_version_conflict_prompt(
    running: &InstanceInfo,
    requested: &InstanceInfo,
) -> VersionConflictChoice {
    initialize_startup_locale();

    let shared_data = data_directories_match(&running.data_directory, &requested.data_directory);
    let running_suffix = deployment_suffix(running);
    let requested_suffix = deployment_suffix(requested);
    let mut content = np_app::l10n::tr_format(
        "app.run.other_version_details",
        &[
            &running.version,
            &running_suffix,
            &display_data_directory(&running.data_directory),
            &requested.version,
            &requested_suffix,
            &display_data_directory(&requested.data_directory),
        ],
    );
    content.push_str("\n\n");
    content.push_str(&np_app::l10n::tr(if shared_data {
        "app.run.other_version_shared_data"
    } else {
        "app.run.other_version_separate_data"
    }));

    let instruction = np_app::l10n::tr_format(
        "app.run.other_version_instruction",
        &[&running.version, &running_suffix],
    );
    let switch_button = np_app::l10n::tr_format(
        "app.run.other_version_switch",
        &[&requested.version, &requested_suffix],
    );
    let keep_button = np_app::l10n::tr_format(
        "app.run.other_version_keep",
        &[&running.version, &running_suffix],
    );

    let title_w = wide_z(&np_app::l10n::tr("app.run.other_version_title"));
    let instruction_w = wide_z(&instruction);
    let content_w = wide_z(&content);
    let switch_w = wide_z(&switch_button);
    let keep_w = wide_z(&keep_button);

    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: 100,
            pszButtonText: PCWSTR(switch_w.as_ptr()),
        },
        TASKDIALOG_BUTTON {
            nButtonID: 101,
            pszButtonText: PCWSTR(keep_w.as_ptr()),
        },
    ];
    let mut dialog = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_SIZE_TO_CONTENT | TDF_USE_COMMAND_LINKS,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: PCWSTR(title_w.as_ptr()),
        pszMainInstruction: PCWSTR(instruction_w.as_ptr()),
        pszContent: PCWSTR(content_w.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: 101,
        ..Default::default()
    };
    // SAFETY: the union only needs the warning icon resource identifier.
    dialog.Anonymous1.pszMainIcon = TD_WARNING_ICON;

    let mut selected_button = IDCANCEL.0;
    // SAFETY: all strings and the button table outlive the modal call.
    if unsafe { TaskDialogIndirect(&dialog, Some(&mut selected_button), None, None) }.is_ok() {
        if selected_button == 100 {
            return VersionConflictChoice::Switch;
        }
        if selected_button == 101 {
            return VersionConflictChoice::KeepRunning;
        }
        return VersionConflictChoice::Cancel;
    }

    // SAFETY: the wide buffers are NUL-terminated and outlive the call.
    let fallback = unsafe {
        MessageBoxW(
            None,
            PCWSTR(content_w.as_ptr()),
            PCWSTR(instruction_w.as_ptr()),
            MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    }
    .0;
    if fallback == IDYES.0 {
        VersionConflictChoice::Switch
    } else if fallback == IDNO.0 {
        VersionConflictChoice::KeepRunning
    } else {
        VersionConflictChoice::Cancel
    }
}

fn resolve_existing_instance(
    running: &InstanceInfo,
    requested: &InstanceInfo,
    switch_target: &mut Option<InstanceInfo>,
) -> ExistingInstanceResolution {
    let versions_match = running.version.is_empty()
        || requested.version.is_empty()
        || versions_match(&running.version, &requested.version);
    let known_data_directories_differ = !running.data_directory.is_empty()
        && !requested.data_directory.is_empty()
        && !data_directories_match(&running.data_directory, &requested.data_directory);
    if versions_match && !known_data_directories_differ {
        notify_existing_instance(running);
        return ExistingInstanceResolution::ExitNewInstance;
    }

    match show_version_conflict_prompt(running, requested) {
        VersionConflictChoice::KeepRunning => {
            notify_existing_instance(running);
            ExistingInstanceResolution::ExitNewInstance
        }
        VersionConflictChoice::Cancel => ExistingInstanceResolution::ExitNewInstance,
        VersionConflictChoice::Switch => {
            if request_existing_instance_exit(running, 30_000) {
                *switch_target = Some(running.clone());
                ExistingInstanceResolution::RetryLaunch
            } else {
                let message = np_app::l10n::tr_format(
                    "app.run.other_version_switch_failed",
                    &[&running.version, &deployment_suffix(running)],
                );
                let message_w = wide_z(&message);
                let title_w = wide_z(&np_app::l10n::tr("app.run.other_version_title"));
                // SAFETY: both strings are NUL-terminated and live for the call.
                unsafe {
                    MessageBoxW(
                        None,
                        PCWSTR(message_w.as_ptr()),
                        PCWSTR(title_w.as_ptr()),
                        MB_OK | MB_ICONERROR,
                    );
                }
                ExistingInstanceResolution::ExitNewInstance
            }
        }
    }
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
    let requested_instance = describe_current_instance(deployment_context::VERSION);
    let mut acquisition = AcquireResult::Existing;
    let mut switch_target: Option<InstanceInfo> = None;
    let mut switch_handoff = false;
    for _attempt in 0..3 {
        if let Some(running) = find_existing_instance(0) {
            if switch_handoff
                && switch_target
                    .as_ref()
                    .is_some_and(|target| same_deployment(&running, target))
            {
                if request_existing_instance_exit(&running, 30_000) {
                    continue;
                }
                let message = np_app::l10n::tr_format(
                    "app.run.other_version_switch_failed",
                    &[&running.version, &deployment_suffix(&running)],
                );
                let message_w = wide_z(&message);
                let title_w = wide_z(&np_app::l10n::tr("app.run.other_version_title"));
                // SAFETY: both strings are NUL-terminated and live for the call.
                unsafe {
                    MessageBoxW(
                        None,
                        PCWSTR(message_w.as_ptr()),
                        PCWSTR(title_w.as_ptr()),
                        MB_OK | MB_ICONERROR,
                    );
                }
                return 0;
            }
            if resolve_existing_instance(&running, &requested_instance, &mut switch_target)
                == ExistingInstanceResolution::ExitNewInstance
            {
                return 0;
            }
            switch_handoff = true;
            continue;
        }

        acquisition = guard.acquire(None);
        match acquisition {
            AcquireResult::Primary | AcquireResult::Error => break,
            AcquireResult::Existing => {
                if find_existing_instance(5000).is_none() {
                    continue;
                }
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
