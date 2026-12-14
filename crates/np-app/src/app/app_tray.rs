//! Port of the legacy `src/app/app_tray.cpp` (notification icon lifetime).

use windows::Win32::Foundation::LPARAM;

use crate::app::desktop_app::DesktopApp;

impl DesktopApp {
    /// Legacy `AddTrayIcon`.
    pub(crate) fn add_tray_icon(&mut self, force: bool) {
        let owner = if self.control_hwnd.0.is_null() {
            self.hwnd
        } else {
            self.control_hwnd
        };
        self.tray_icon_controller.add(owner, force);
    }

    /// Legacy `RemoveTrayIcon`.
    pub(crate) fn remove_tray_icon(&mut self) {
        self.tray_icon_controller.remove(self.hwnd);
    }

    /// Legacy `ShowBalloonNotification`.
    pub(crate) fn show_balloon_notification(&mut self, title: &str, message: &str) {
        let owner = if self.control_hwnd.0.is_null() {
            self.hwnd
        } else {
            self.control_hwnd
        };
        self.tray_icon_controller
            .show_balloon(owner, title, message);
    }

    /// Classifies a tray callback; the menu itself is ported with
    /// `app_tray.cpp`'s menu section.
    pub(crate) fn on_tray_callback(&mut self, lparam: LPARAM) {
        match crate::app::tray_icon_controller::TrayIconController::classify_callback(lparam) {
            crate::app::tray_icon_controller::TrayCallbackAction::ReloadItems => {
                self.reload_items();
            }
            crate::app::tray_icon_controller::TrayCallbackAction::ShowContextMenu => {
                // `ShowTrayMenu` arrives with the modern-menu tray section.
            }
            crate::app::tray_icon_controller::TrayCallbackAction::None => {}
        }
    }
}
