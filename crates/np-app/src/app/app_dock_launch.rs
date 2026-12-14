//! Port of the legacy `src/app/app_dock_launch.cpp`.

use windows::core::PCWSTR;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::app::desktop_app::DesktopApp;

impl DesktopApp {
    /// Legacy `LaunchDesktopItem`.
    ///
    /// The dock window transition/identity bookkeeping around the base shell
    /// launch is ported together with `app_dock_window_tracking.cpp`.
    pub(crate) fn launch_desktop_item(&mut self, item_index: usize, animate_dock_launch: bool) -> bool {
        let Some(item) = self.items.get(item_index) else {
            return false;
        };
        if item.parsing_name.is_empty() {
            return false;
        }
        let parsing_name: Vec<u16> = item
            .parsing_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let operation: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
        let _ = animate_dock_launch;

        // SAFETY: the strings are NUL-terminated and the owner window may be null.
        let result = unsafe {
            ShellExecuteW(
                Some(self.hwnd),
                PCWSTR(operation.as_ptr()),
                PCWSTR(parsing_name.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            return false;
        }
        self.record_dock_item_usage(item_index);
        true
    }
}
