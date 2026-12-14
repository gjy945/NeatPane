//! Port of the legacy `src/app/quick_navigation_helpers.h`.

use windows::Win32::Foundation::{FILETIME, HWND, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_COMPSTR,
};

use crate::l10n::tr_format;

pub const QUICK_NAVIGATION_APP_RESULT_LIMIT: usize = 80;
pub const QUICK_NAVIGATION_APP_COLLAPSED_RESULT_COUNT: usize = 5;

pub fn quick_navigation_read_ime_composition_string(hwnd: HWND) -> String {
    // SAFETY: `hwnd` is a window handle owned by the caller's thread.
    let context = unsafe { ImmGetContext(hwnd) };
    if context.is_invalid() {
        return String::new();
    }

    let mut result = String::new();
    // SAFETY: querying the required byte count with a null buffer is valid.
    let bytes = unsafe { ImmGetCompositionStringW(context, GCS_COMPSTR, None, 0) };
    if bytes > 0 {
        let unit_count = bytes as usize / std::mem::size_of::<u16>();
        let mut buffer = vec![0u16; unit_count];
        // SAFETY: the buffer is sized for `bytes` bytes.
        unsafe {
            ImmGetCompositionStringW(
                context,
                GCS_COMPSTR,
                Some(buffer.as_mut_ptr().cast()),
                bytes as u32,
            )
        };
        while buffer.last() == Some(&0) {
            buffer.pop();
        }
        result = String::from_utf16_lossy(&buffer);
    }

    // SAFETY: balances `ImmGetContext`.
    let _ = unsafe { ImmReleaseContext(hwnd, context) };
    result
}

pub fn quick_navigation_rows_height(rows: i32, cell_height: i32, row_gap: i32) -> i32 {
    if rows <= 0 {
        return 0;
    }
    rows * cell_height + (rows - 1) * row_gap
}

pub fn quick_navigation_has_file_time(value: &FILETIME) -> bool {
    value.dwLowDateTime != 0 || value.dwHighDateTime != 0
}

pub fn quick_navigation_format_modified_time(value: &FILETIME) -> String {
    if !quick_navigation_has_file_time(value) {
        return String::new();
    }

    let mut local_time = FILETIME::default();
    let mut system_time = SYSTEMTIME::default();
    // SAFETY: the filetime pointer is valid and outputs are writable.
    if unsafe { FileTimeToLocalFileTime(value, &mut local_time) }.is_err() {
        return String::new();
    }
    // SAFETY: the local time pointer is valid and the output is writable.
    if unsafe { FileTimeToSystemTime(&local_time, &mut system_time) }.is_err() {
        return String::new();
    }

    let pad_number = |value: u32, width: usize| -> String {
        let mut text = value.to_string();
        if text.len() < width {
            let mut padded = "0".repeat(width - text.len());
            padded.push_str(&text);
            text = padded;
        }
        text
    };
    let year = pad_number(u32::from(system_time.wYear), 4);
    let month = pad_number(u32::from(system_time.wMonth), 2);
    let day = pad_number(u32::from(system_time.wDay), 2);
    let hour = pad_number(u32::from(system_time.wHour), 2);
    let minute = pad_number(u32::from(system_time.wMinute), 2);
    tr_format(
        "app.nav.file_modified",
        &[&year, &month, &day, &hour, &minute],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_height_and_file_time_helpers() {
        assert_eq!(quick_navigation_rows_height(0, 40, 8), 0);
        assert_eq!(quick_navigation_rows_height(1, 40, 8), 40);
        assert_eq!(quick_navigation_rows_height(3, 40, 8), 136);
        let empty = FILETIME::default();
        assert!(!quick_navigation_has_file_time(&empty));
        assert_eq!(quick_navigation_format_modified_time(&empty), "");
        let some = FILETIME {
            dwLowDateTime: 1,
            dwHighDateTime: 0,
        };
        assert!(quick_navigation_has_file_time(&some));
    }
}
