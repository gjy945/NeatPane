//! Port of the legacy `src/single_instance.h` / `src/single_instance.cpp`.

use std::ffi::c_void;
use std::path::Path;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_INSUFFICIENT_BUFFER,
    ERROR_INVALID_PARAMETER, ERROR_SUCCESS, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, GetFullPathNameW, VerQueryValueW,
    VS_FFI_SIGNATURE, VS_FIXEDFILEINFO,
};
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
    WaitForSingleObject, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, IsWindow, PostMessageW,
    SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_CLOSE,
};

use crate::constants::{ACTIVATE_EXISTING_INSTANCE_MESSAGE, CONTROL_WINDOW_CLASS_NAME};

pub const MUTEX_NAME: &str = "Local\\gjy945.NeatPane.SingleInstance.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AcquireResult {
    #[default]
    Primary,
    Existing,
    Error,
}

#[derive(Debug)]
pub struct Guard {
    mutex: Option<HANDLE>,
    last_error: u32,
}

impl Default for Guard {
    fn default() -> Self {
        Self::new()
    }
}

impl Guard {
    #[must_use]
    pub fn new() -> Self {
        Self {
            mutex: None,
            last_error: 0,
        }
    }

    pub fn acquire(&mut self, mutex_name: Option<&str>) -> AcquireResult {
        if let Some(mutex) = self.mutex.take() {
            // SAFETY: handle is owned by this guard.
            let _ = unsafe { CloseHandle(mutex) };
        }
        self.last_error = ERROR_SUCCESS.0;
        let mutex_name = mutex_name.unwrap_or(MUTEX_NAME);
        if mutex_name.is_empty() {
            self.last_error = ERROR_INVALID_PARAMETER.0;
            return AcquireResult::Error;
        }

        // SAFETY: error state is thread-local and reset before the API call.
        unsafe { SetLastError(ERROR_SUCCESS) };
        let name = wide_z(mutex_name);
        // SAFETY: name is NUL-terminated.
        let mutex = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) };
        let mutex = match mutex {
            Ok(mutex) => mutex,
            Err(_) => {
                self.last_error = unsafe { GetLastError() }.0;
                return AcquireResult::Error;
            }
        };
        // SAFETY: reads the thread-local last error of CreateMutexW.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: handle is owned here.
            let _ = unsafe { CloseHandle(mutex) };
            return AcquireResult::Existing;
        }
        self.mutex = Some(mutex);
        AcquireResult::Primary
    }

    #[must_use]
    pub fn last_error(&self) -> u32 {
        self.last_error
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(mutex) = self.mutex.take() {
            // SAFETY: handle is owned by this guard.
            let _ = unsafe { CloseHandle(mutex) };
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceInfo {
    pub control_window: HWND,
    pub process_id: u32,
    pub version: String,
    pub executable_path: String,
    pub data_directory: String,
    pub packaged: bool,
}

fn query_process_image_path(process: HANDLE) -> String {
    let mut path = vec![0u16; 32768];
    let mut length = path.len() as u32;
    // SAFETY: buffer is writable for `length` units.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        )
    };
    if ok.is_err() {
        return String::new();
    }
    path.truncate(length as usize);
    String::from_utf16_lossy(&path)
}

pub fn read_executable_version(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let wide = wide_z(path);
    let mut ignored = 0u32;
    // SAFETY: path is NUL-terminated.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), Some(&mut ignored)) };
    if size == 0 {
        return String::new();
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: data buffer has the requested size.
    if unsafe { GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, data.as_mut_ptr().cast()) }
        .is_err()
    {
        return String::new();
    }

    let mut version: *mut c_void = std::ptr::null_mut();
    let mut version_size = 0u32;
    let query = wide_z("\\");
    // SAFETY: data is a version resource block and out pointers are valid.
    let ok = unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            PCWSTR(query.as_ptr()),
            &mut version,
            &mut version_size,
        )
    };
    if !ok.as_bool()
        || version.is_null()
        || version_size < std::mem::size_of::<VS_FIXEDFILEINFO>() as u32
    {
        return String::new();
    }
    // SAFETY: verified pointer and size.
    let version = unsafe { &*(version as *const VS_FIXEDFILEINFO) };
    if version.dwSignature != VS_FFI_SIGNATURE as u32 {
        return String::new();
    }

    format!(
        "{}.{}.{}.{}",
        (version.dwFileVersionMS >> 16) & 0xffff,
        version.dwFileVersionMS & 0xffff,
        (version.dwFileVersionLS >> 16) & 0xffff,
        version.dwFileVersionLS & 0xffff
    )
}

fn query_package_family_name(process: HANDLE) -> String {
    let mut length = 0u32;
    // SAFETY: first call queries the required length.
    let size_result = unsafe { GetPackageFamilyName(process, &mut length, None) };
    if size_result != ERROR_INSUFFICIENT_BUFFER || length <= 1 {
        return String::new();
    }
    let mut family_name = vec![0u16; length as usize];
    // SAFETY: buffer sized to `length`.
    let result = unsafe {
        GetPackageFamilyName(process, &mut length, Some(PWSTR(family_name.as_mut_ptr())))
    };
    if result != ERROR_SUCCESS {
        return String::new();
    }
    family_name.truncate(length.saturating_sub(1) as usize);
    String::from_utf16_lossy(&family_name)
}

fn build_data_directory(executable_path: &str, package_family_name: &str) -> String {
    if !package_family_name.is_empty() {
        // SAFETY: known folder lookup returns an allocated string freed below.
        if let Ok(local_app_data) =
            unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }
        {
            // SAFETY: pointer is valid NUL-terminated UTF-16 from the API.
            let base = unsafe { local_app_data.to_string() }.unwrap_or_default();
            // SAFETY: pointer came from SHGetKnownFolderPath.
            unsafe { CoTaskMemFree(Some(local_app_data.0.cast())) };
            return Path::new(&base)
                .join("Packages")
                .join(package_family_name)
                .join("LocalState")
                .join("data")
                .to_string_lossy()
                .into_owned();
        }
    }

    let path = Path::new(executable_path);
    if !executable_path.is_empty() {
        if let Some(parent) = path.parent() {
            return parent.join("data").to_string_lossy().into_owned();
        }
    }
    String::new()
}

pub fn normalize_path(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let input = wide_z(value);
    let mut result = vec![0u16; 32768];
    // SAFETY: buffers are valid for the requested capacity.
    let length =
        unsafe { GetFullPathNameW(PCWSTR(input.as_ptr()), Some(&mut result), None) } as usize;
    if length > 0 && length < result.len() {
        result.truncate(length);
    } else {
        result = value.encode_utf16().collect();
    }
    for unit in &mut result {
        if *unit == u16::from(b'/') {
            *unit = u16::from(b'\\');
        }
    }
    while result.len() > 3 && result.last() == Some(&u16::from(b'\\')) {
        result.pop();
    }
    // `std::towlower` in the default C locale maps ASCII upper case only.
    for unit in &mut result {
        if (u16::from(b'A')..=u16::from(b'Z')).contains(unit) {
            *unit = *unit - u16::from(b'A') + u16::from(b'a');
        }
    }
    String::from_utf16_lossy(&result)
}

pub fn parse_version(text: &str, parts: &mut [u32; 4]) -> bool {
    *parts = [0; 4];
    if text.is_empty() {
        return false;
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut begin = 0usize;
    let mut part = 0usize;
    while begin < units.len() && part < parts.len() {
        let end = units[begin..]
            .iter()
            .position(|&unit| unit == u16::from(b'.'))
            .map(|offset| begin + offset);
        let count = end.unwrap_or(units.len()) - begin;
        if count == 0 {
            return false;
        }

        let mut value: u64 = 0;
        for &unit in &units[begin..begin + count] {
            if !(u16::from(b'0')..=u16::from(b'9')).contains(&unit) {
                return false;
            }
            value = value * 10 + u64::from(unit - u16::from(b'0'));
            if value > u64::from(u32::MAX) {
                return false;
            }
        }
        parts[part] = value as u32;
        part += 1;
        let Some(end) = end else {
            return true;
        };
        begin = end + 1;
        if begin == units.len() {
            return false;
        }
    }
    begin == units.len()
}

fn describe_process(window: HWND, process_id: u32, known_version: &str) -> InstanceInfo {
    let mut info = InstanceInfo {
        control_window: window,
        process_id,
        ..InstanceInfo::default()
    };

    // SAFETY: opens the target process with minimal query rights.
    let Ok(process) =
        (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) })
    else {
        return info;
    };

    info.executable_path = query_process_image_path(process);
    let package_family_name = query_package_family_name(process);
    info.packaged = !package_family_name.is_empty();
    info.data_directory = build_data_directory(&info.executable_path, &package_family_name);
    info.version = if known_version.is_empty() {
        read_executable_version(&info.executable_path)
    } else {
        known_version.to_string()
    };
    // SAFETY: handle is owned here.
    let _ = unsafe { CloseHandle(process) };
    info
}

pub fn parse_restart_predecessor_process_id(command_line: &str) -> u32 {
    const PREFIX: &str = "--wait-for-pid=";
    let units: Vec<u16> = command_line.encode_utf16().collect();
    let prefix: Vec<u16> = PREFIX.encode_utf16().collect();
    let is_token_boundary = |unit: u16| unit == u16::from(b' ') || unit == u16::from(b'\t');

    let find = |text: &[u16], needle: &[u16], from: usize| -> Option<usize> {
        if from > text.len() || needle.len() > text.len() - from {
            return None;
        }
        (from..=text.len() - needle.len())
            .find(|&index| &text[index..index + needle.len()] == needle)
    };

    let mut position = find(&units, &prefix, 0);
    while let Some(index) = position {
        let starts_token = index == 0 || is_token_boundary(units[index - 1]);
        if starts_token {
            let digits_begin = index + prefix.len();
            let mut digits_end = digits_begin;
            let mut value: u64 = 0;
            while digits_end < units.len()
                && (u16::from(b'0')..=u16::from(b'9')).contains(&units[digits_end])
            {
                value = value * 10 + u64::from(units[digits_end] - u16::from(b'0'));
                if value > u64::from(u32::MAX) {
                    return 0;
                }
                digits_end += 1;
            }
            let ends_token = digits_end == units.len()
                || is_token_boundary(units[digits_end])
                || units[digits_end] == u16::from(b'"');
            if digits_end > digits_begin && ends_token && value != 0 {
                return value as u32;
            }
        }
        position = find(&units, &prefix, index + prefix.len());
    }
    0
}

pub fn wait_for_restart_predecessor(process_id: u32, timeout_milliseconds: u32) -> bool {
    if process_id == 0 || process_id == unsafe { GetCurrentProcessId() } {
        return true;
    }
    // SAFETY: opens with synchronization rights.
    let process = unsafe { OpenProcess(PROCESS_ACCESS_RIGHTS(0x0010_0000), false, process_id) };
    let Ok(process) = process else {
        // SAFETY: reads thread-local last error.
        return unsafe { GetLastError() } == ERROR_INVALID_PARAMETER;
    };
    // SAFETY: handle is valid.
    let wait_result = unsafe { WaitForSingleObject(process, timeout_milliseconds) };
    // SAFETY: handle is owned here.
    let _ = unsafe { CloseHandle(process) };
    wait_result == WAIT_OBJECT_0
}

pub fn describe_current_instance(version: &str) -> InstanceInfo {
    // SAFETY: process id query is infallible.
    let process_id = unsafe { GetCurrentProcessId() };
    describe_process(HWND::default(), process_id, version)
}

pub fn find_existing_instance(timeout_milliseconds: u32) -> Option<InstanceInfo> {
    // SAFETY: tick count query has no preconditions.
    let started = unsafe { GetTickCount64() };
    let class_name = wide_z(CONTROL_WINDOW_CLASS_NAME);
    let title = wide_z("NeatPaneControl");
    loop {
        // SAFETY: NUL-terminated strings.
        let window = unsafe { FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR(title.as_ptr())) }
            .unwrap_or_default();
        if !window.0.is_null() {
            let mut process_id = 0u32;
            // SAFETY: out pointer is valid.
            unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
            if process_id != 0 && process_id != unsafe { GetCurrentProcessId() } {
                return Some(describe_process(window, process_id, ""));
            }
        }

        let elapsed = unsafe { GetTickCount64() } - started;
        if elapsed >= u64::from(timeout_milliseconds) {
            return None;
        }
        // SAFETY: sleep for a bounded interval.
        unsafe {
            windows::Win32::System::Threading::Sleep(
                (50u64).min(u64::from(timeout_milliseconds) - elapsed) as u32,
            )
        };
    }
}

pub fn versions_match(left: &str, right: &str) -> bool {
    let mut left_parts = [0u32; 4];
    let mut right_parts = [0u32; 4];
    if !parse_version(left, &mut left_parts) || !parse_version(right, &mut right_parts) {
        return left == right;
    }
    left_parts == right_parts
}

pub fn data_directories_match(left: &str, right: &str) -> bool {
    if left.is_empty() || right.is_empty() {
        return false;
    }
    normalize_path(left) == normalize_path(right)
}

pub fn notify_existing_instance(instance: &InstanceInfo) -> bool {
    if instance.control_window.0.is_null()
        || !unsafe { IsWindow(Some(instance.control_window)) }.as_bool()
    {
        return false;
    }
    if instance.process_id != 0 && instance.process_id != unsafe { GetCurrentProcessId() } {
        // SAFETY: grants foreground rights to the existing primary instance.
        let _ = unsafe { AllowSetForegroundWindow(instance.process_id) };
    }
    // SAFETY: window handle was validated above.
    unsafe {
        PostMessageW(
            Some(instance.control_window),
            ACTIVATE_EXISTING_INSTANCE_MESSAGE,
            WPARAM(0),
            LPARAM(0),
        )
    }
    .is_ok()
}

pub fn notify_existing_instance_with_timeout(timeout_milliseconds: u32) -> bool {
    find_existing_instance(timeout_milliseconds)
        .is_some_and(|instance| notify_existing_instance(&instance))
}

pub fn request_existing_instance_exit(instance: &InstanceInfo, timeout_milliseconds: u32) -> bool {
    if instance.process_id == 0 || instance.process_id == unsafe { GetCurrentProcessId() } {
        return false;
    }

    // SAFETY: opens with synchronization rights.
    let process = unsafe {
        OpenProcess(
            PROCESS_ACCESS_RIGHTS(0x0010_0000),
            false,
            instance.process_id,
        )
    };
    let Ok(process) = process else {
        // SAFETY: reads thread-local last error.
        return unsafe { GetLastError() } == ERROR_INVALID_PARAMETER;
    };

    // SAFETY: handle is valid.
    if unsafe { WaitForSingleObject(process, 0) } == WAIT_OBJECT_0 {
        // SAFETY: handle is owned here.
        let _ = unsafe { CloseHandle(process) };
        return true;
    }

    let mut ignored = 0usize;
    // SAFETY: window handle validated; message is posted with timeout.
    let delivered = !instance.control_window.0.is_null()
        && unsafe { IsWindow(Some(instance.control_window)) }.as_bool()
        && unsafe {
            SendMessageTimeoutW(
                instance.control_window,
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                3000,
                Some(&mut ignored),
            )
        }
        .0 != 0;
    if !delivered {
        // SAFETY: handle is owned here.
        let _ = unsafe { CloseHandle(process) };
        return false;
    }

    // SAFETY: handle is valid.
    let result = unsafe { WaitForSingleObject(process, timeout_milliseconds) };
    // SAFETY: handle is owned here.
    let _ = unsafe { CloseHandle(process) };
    result == WAIT_OBJECT_0
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_predecessor_argument_parsing() {
        assert_eq!(
            parse_restart_predecessor_process_id("app.exe --wait-for-pid=1234"),
            1234
        );
        assert_eq!(
            parse_restart_predecessor_process_id("--wait-for-pid=42"),
            42
        );
        assert_eq!(
            parse_restart_predecessor_process_id("--wait-for-pid=\"42\""),
            0
        );
        assert_eq!(
            parse_restart_predecessor_process_id("x--wait-for-pid=42"),
            0
        );
        assert_eq!(parse_restart_predecessor_process_id("--wait-for-pid=0"), 0);
        assert_eq!(
            parse_restart_predecessor_process_id("--wait-for-pid=99999999999"),
            0
        );
        assert_eq!(
            parse_restart_predecessor_process_id("--wait-for-pid=abc"),
            0
        );
        assert_eq!(parse_restart_predecessor_process_id("nothing"), 0);
    }

    #[test]
    fn version_parsing_and_matching() {
        let mut parts = [0u32; 4];
        assert!(parse_version("1.3.12.0", &mut parts));
        assert_eq!(parts, [1, 3, 12, 0]);
        assert!(parse_version("1.3", &mut parts));
        assert_eq!(parts, [1, 3, 0, 0]);
        assert!(!parse_version("", &mut parts));
        assert!(!parse_version("1..2", &mut parts));
        assert!(!parse_version("1.2.", &mut parts));
        assert!(!parse_version("1.a", &mut parts));
        assert!(!parse_version("1.2.3.4.5", &mut parts));
        assert!(versions_match("1.3", "1.3.0.0"));
        assert!(!versions_match("1.3", "1.3.0.1"));
        assert!(versions_match("abc", "abc"));
        assert!(!versions_match("abc", "abd"));
    }

    #[test]
    fn path_normalization_and_matching() {
        assert_eq!(normalize_path(""), "");
        assert_eq!(normalize_path("C:\\Temp\\"), "c:\\temp");
        assert_eq!(normalize_path("C:\\"), "c:\\");
        assert!(data_directories_match("C:\\Temp\\", "c:/temp"));
        assert!(!data_directories_match("", "c:/temp"));
    }

    #[test]
    fn guard_rejects_empty_mutex_name() {
        let mut guard = Guard::new();
        assert_eq!(guard.acquire(Some("")), AcquireResult::Error);
        assert_eq!(guard.last_error(), ERROR_INVALID_PARAMETER.0);
    }

    #[test]
    fn mutex_round_trip_on_unique_name() {
        let name = format!("Local\\NeatPane.Test.{}", std::process::id());
        let mut first = Guard::new();
        assert_eq!(first.acquire(Some(&name)), AcquireResult::Primary);
        let mut second = Guard::new();
        assert_eq!(second.acquire(Some(&name)), AcquireResult::Existing);
    }
}
