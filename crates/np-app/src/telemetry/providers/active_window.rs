//! Foreground window title provider for the Shell Bar center segment.

use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActiveWindowSample {
    pub title: String,
}

fn window_class(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: buffer is writable and sized.
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

fn window_title(hwnd: HWND) -> String {
    // SAFETY: plain length query on a live window.
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    if length <= 0 {
        return String::new();
    }
    let mut buffer = vec![0u16; length as usize + 1];
    // SAFETY: buffer is sized for the advertised length + NUL.
    let copied = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..copied as usize])
}

/// Strips directory prefixes so long paths never widen the center segment.
fn sanitize_title(title: &str) -> String {
    let trimmed = title.trim();
    if let Some(index) = trimmed.rfind('\\') {
        let tail = trimmed[index + 1..].trim();
        if !tail.is_empty() && !trimmed[..index].contains(' ') {
            return tail.to_owned();
        }
    }
    trimmed.to_owned()
}

pub struct ActiveWindowSampler;

impl ActiveWindowSampler {
    pub fn new() -> Self {
        Self
    }

    pub fn sample(&mut self) -> Result<ActiveWindowSample, String> {
        // SAFETY: plain foreground query.
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.0.is_null() {
            return Ok(ActiveWindowSample::default());
        }
        let mut process_id = 0u32;
        // SAFETY: pid output is writable.
        unsafe { GetWindowThreadProcessId(foreground, Some(&mut process_id)) };
        // SAFETY: plain process id query.
        let own_pid = unsafe { GetCurrentProcessId() };
        if process_id == own_pid || !unsafe { IsWindowVisible(foreground) }.as_bool() {
            return Ok(ActiveWindowSample::default());
        }
        let class = window_class(foreground);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NeatPaneTopBar"
        ) {
            return Ok(ActiveWindowSample::default());
        }
        let title = sanitize_title(&window_title(foreground));
        Ok(ActiveWindowSample { title })
    }
}

impl Default for ActiveWindowSampler {
    fn default() -> Self {
        Self::new()
    }
}

// Keep the raw handle import anchored for future event-driven hooks.
#[allow(dead_code)]
fn _hwnd_anchor(hwnd: HWND) -> *mut c_void {
    hwnd.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_paths_but_keeps_document_titles() {
        assert_eq!(
            sanitize_title(r"C:\Users\me\Documents\report.docx"),
            "report.docx"
        );
        assert_eq!(
            sanitize_title("main.rs - NeatPane - Visual Studio Code"),
            "main.rs - NeatPane - Visual Studio Code"
        );
        assert_eq!(sanitize_title("  Title  "), "Title");
    }
}
