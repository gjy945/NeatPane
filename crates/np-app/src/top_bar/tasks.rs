//! Running-window discovery, grouping and actions for the Shell Bar app strip.

use std::collections::HashMap;

use windows::Win32::Foundation::{HWND, LPARAM, POINT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetAncestor, GetForegroundWindow, GetSystemMenu, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SetForegroundWindow, ShowWindowAsync, SwitchToThisWindow, TrackPopupMenu, GA_ROOT,
    SW_RESTORE, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_SYSCOMMAND,
};

use crate::app::dock_platform_helpers::{
    is_dock_task_window, query_dock_window_executable_path, request_dock_window_close,
    request_dock_window_minimize,
};

#[derive(Clone, Debug)]
pub struct TaskWindow {
    pub hwnd: HWND,
    pub title: String,
    pub exe_path: String,
    pub minimized: bool,
    pub active: bool,
}

#[derive(Clone, Debug)]
pub struct TaskGroup {
    pub key: String,
    pub exe_path: String,
    pub title: String,
    pub windows: Vec<HWND>,
    pub active: bool,
    pub minimized: bool,
}

impl TaskGroup {
    pub fn primary_window(&self) -> HWND {
        // Prefer a non-minimized window, otherwise the first one.
        let foreground = unsafe { GetForegroundWindow() };
        let foreground_root = unsafe { GetAncestor(foreground, GA_ROOT) };
        self.windows
            .iter()
            .copied()
            .find(|hwnd| *hwnd == foreground_root)
            .or_else(|| {
                self.windows
                    .iter()
                    .copied()
                    .find(|hwnd| !unsafe { IsIconic(*hwnd) }.as_bool())
            })
            .unwrap_or(self.windows[0])
    }
}

/// Groups raw windows by executable path, preserving the EnumWindows Z-order.
/// The foreground window's group comes first and is marked active.
pub fn group_task_windows(windows: Vec<TaskWindow>) -> Vec<TaskGroup> {
    let mut groups: Vec<TaskGroup> = Vec::new();
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    for window in windows {
        let key = if window.exe_path.is_empty() {
            format!("title:{}", window.title.to_lowercase())
        } else {
            window.exe_path.to_lowercase()
        };
        if let Some(&index) = index_by_key.get(&key) {
            let group = &mut groups[index];
            group.windows.push(window.hwnd);
            group.active |= window.active;
            group.minimized &= window.minimized;
            if window.active {
                group.title = window.title;
            }
        } else {
            index_by_key.insert(key.clone(), groups.len());
            groups.push(TaskGroup {
                key,
                exe_path: window.exe_path.clone(),
                title: window.title,
                windows: vec![window.hwnd],
                active: window.active,
                minimized: window.minimized,
            });
        }
    }
    // Active group first, then keep Z-order for the rest.
    groups.sort_by_key(|group| !group.active);
    groups
}

struct EnumContext {
    exclude_pid: u32,
    exclude: Vec<HWND>,
    foreground_root: HWND,
    windows: Vec<TaskWindow>,
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let context = &mut *(lparam.0 as *mut EnumContext);
    if hwnd.0.is_null() || context.exclude.contains(&hwnd) {
        return true.into();
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 || pid == context.exclude_pid {
        return true.into();
    }
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || !is_dock_task_window(hwnd) {
        return true.into();
    }
    let mut cloaked = 0u32;
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
    {
        return true.into();
    }
    let mut title_buffer = [0u16; 512];
    let length = unsafe { GetWindowTextW(hwnd, &mut title_buffer) }.max(0) as usize;
    if length == 0 {
        return true.into();
    }
    let title = String::from_utf16_lossy(&title_buffer[..length]);
    let exe_path = query_dock_window_executable_path(hwnd);
    context.windows.push(TaskWindow {
        hwnd,
        title,
        exe_path,
        minimized: unsafe { IsIconic(hwnd) }.as_bool(),
        active: hwnd == context.foreground_root,
    });
    true.into()
}

/// Enumerates visible, uncloaked top-level application windows, excluding our
/// own process and the bar's own popup windows.
pub fn enumerate_task_windows(exclude_pid: u32, exclude: &[HWND]) -> Vec<TaskGroup> {
    let foreground = unsafe { GetForegroundWindow() };
    let foreground_root = if foreground.0.is_null() {
        HWND::default()
    } else {
        unsafe { GetAncestor(foreground, GA_ROOT) }
    };
    let mut context = EnumContext {
        exclude_pid,
        exclude: exclude.to_vec(),
        foreground_root,
        windows: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_window_proc),
            LPARAM((&mut context as *mut EnumContext) as isize),
        );
    }
    group_task_windows(context.windows)
}

/// Toggles a group: active group minimizes all its windows, an inactive group
/// restores its primary window and brings it to the foreground.
pub fn toggle_task_group(group: &TaskGroup) {
    if group.active {
        for hwnd in &group.windows {
            let _ = request_dock_window_minimize(*hwnd);
        }
        return;
    }
    let target = group.primary_window();
    activate_task_window(target);
}

/// Restores and foregrounds a single window.
pub fn activate_task_window(window: HWND) {
    if window.0.is_null() || !unsafe { IsWindow(Some(window)) }.as_bool() {
        return;
    }
    let minimized = unsafe { IsIconic(window) }.as_bool();
    if minimized {
        unsafe {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
    } else {
        unsafe {
            let _ = ShowWindowAsync(window, SW_SHOW);
        }
    }
    let foreground = unsafe { GetForegroundWindow() };
    let foreground_thread = unsafe { GetWindowThreadProcessId(foreground, None) };
    let current_thread = unsafe { GetCurrentThreadId() };
    let attached = foreground_thread != 0
        && foreground_thread != current_thread
        && unsafe { AttachThreadInput(current_thread, foreground_thread, true) }.as_bool();
    unsafe {
        let _ = BringWindowToTop(window);
        let _ = SetForegroundWindow(window);
        if !attached {
            SwitchToThisWindow(window, true);
        }
    }
    if attached {
        unsafe {
            let _ = AttachThreadInput(current_thread, foreground_thread, false);
        }
    }
}

/// Middle-click action: asks the window to close.
pub fn close_task_window(window: HWND) -> bool {
    request_dock_window_close(window)
}

/// Right-click action: pops up the window's own system menu at `screen_point`.
/// The chosen command is forwarded to the window as `WM_SYSCOMMAND`.
pub fn show_task_window_menu(window: HWND, screen_point: POINT) -> bool {
    if window.0.is_null() || !unsafe { IsWindow(Some(window)) }.as_bool() {
        return false;
    }
    let menu = unsafe { GetSystemMenu(window, false) };
    if menu.0.is_null() {
        return false;
    }
    // The bar is a no-activate window; briefly attach to the target thread so
    // the popup menu can dismiss correctly when clicking elsewhere.
    let target_thread = unsafe { GetWindowThreadProcessId(window, None) };
    let current_thread = unsafe { GetCurrentThreadId() };
    let attached = target_thread != 0
        && target_thread != current_thread
        && unsafe { AttachThreadInput(current_thread, target_thread, true) }.as_bool();
    unsafe {
        let _ = SetForegroundWindow(window);
    }
    let command = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            screen_point.x,
            screen_point.y,
            Some(0),
            window,
            None,
        )
    };
    let command_id = command.0 as usize;
    if command_id != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(window),
                WM_SYSCOMMAND,
                windows::Win32::Foundation::WPARAM(command_id),
                LPARAM(0),
            );
        }
    }
    if attached {
        unsafe {
            let _ = AttachThreadInput(current_thread, target_thread, false);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(hwnd: isize, title: &str, exe: &str, minimized: bool, active: bool) -> TaskWindow {
        TaskWindow {
            hwnd: HWND(hwnd as *mut core::ffi::c_void),
            title: title.to_owned(),
            exe_path: exe.to_owned(),
            minimized,
            active,
        }
    }

    #[test]
    fn groups_by_executable_and_puts_active_group_first() {
        let groups = group_task_windows(vec![
            window(1, "Doc A", r"C:\Apps\Editor.exe", false, false),
            window(2, "Browser", r"C:\Apps\Browser.exe", false, false),
            window(3, "Doc B", r"C:\Apps\Editor.exe", true, false),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].exe_path, r"C:\Apps\Editor.exe");
        assert_eq!(groups[0].windows.len(), 2);
        assert_eq!(groups[1].exe_path, r"C:\Apps\Browser.exe");
        assert!(!groups[0].minimized, "one visible window keeps group unminimized");
    }

    #[test]
    fn active_window_marks_group_active_and_moves_it_first() {
        let groups = group_task_windows(vec![
            window(1, "Doc", r"C:\Apps\Editor.exe", false, false),
            window(2, "Browser", r"C:\Apps\Browser.exe", false, true),
            window(3, "Doc 2", r"C:\Apps\Editor.exe", true, false),
        ]);
        assert_eq!(groups[0].exe_path, r"C:\Apps\Browser.exe");
        assert!(groups[0].active);
        assert!(!groups[1].active);
        assert_eq!(groups[1].title, "Doc");
    }

    #[test]
    fn all_minimized_group_reports_minimized() {
        let groups = group_task_windows(vec![
            window(1, "Doc", r"C:\Apps\Editor.exe", true, false),
            window(2, "Doc 2", r"C:\Apps\Editor.exe", true, false),
        ]);
        assert!(groups[0].minimized);
    }
}
