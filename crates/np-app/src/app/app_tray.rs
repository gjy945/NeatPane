//! Port of the legacy `src/app/app_tray.cpp`.

use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetCursorPos, GetWindowRect, IsWindowVisible, WindowFromPoint, GA_ROOT,
};

use crate::app::desktop_app::DesktopApp;
use crate::modern_menu::{self, Appearance, IconFont, MenuItem, MenuOptions};

const DESKTOP_ICON_CLSID_THIS_PC: &str = "{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
const DESKTOP_ICON_CLSID_USER_FILES: &str = "{59031A47-3F72-44A7-89C5-5595FE6B30EE}";
const DESKTOP_ICON_CLSID_NETWORK: &str = "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";
const DESKTOP_ICON_CLSID_CONTROL_PANEL: &str = "{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}";
const DESKTOP_ICON_CLSID_RECYCLE_BIN: &str = "{645FF040-5081-101B-9F08-00AA002F954E}";

/// Legacy `CaptureTraySurfaceAtPoint`.
fn capture_tray_surface_at_point(screen_point: POINT) -> Option<RECT> {
    // SAFETY: plain window queries.
    unsafe {
        let window = WindowFromPoint(screen_point);
        if window.0.is_null() {
            return None;
        }
        let root = GetAncestor(window, GA_ROOT);
        if root.0.is_null() || !IsWindowVisible(root).as_bool() {
            return None;
        }
        let mut surface = RECT::default();
        if GetWindowRect(root, &mut surface).is_err() {
            return None;
        }
        if screen_point.x < surface.left
            || screen_point.x >= surface.right
            || screen_point.y < surface.top
            || screen_point.y >= surface.bottom
        {
            return None;
        }
        Some(surface)
    }
}

/// Legacy `statusLabel`: title, tab, status.
fn status_label(title: &str, status: &str) -> String {
    format!("{title}\t{status}")
}

fn menu_row(command: u32, label: &str, glyph: &str) -> MenuItem {
    MenuItem {
        command,
        label: label.to_owned(),
        glyph: glyph.to_owned(),
        icon_font: IconFont::FluentRegular,
        ..Default::default()
    }
}

fn separator() -> MenuItem {
    MenuItem {
        separator: true,
        ..Default::default()
    }
}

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

    /// Legacy `OnTrayCallback`.
    pub(crate) unsafe fn on_tray_callback(&mut self, lparam: LPARAM) {
        match crate::app::tray_icon_controller::TrayIconController::classify_callback(lparam) {
            crate::app::tray_icon_controller::TrayCallbackAction::OpenSettings => {
                self.show_settings_window();
            }
            crate::app::tray_icon_controller::TrayCallbackAction::ShowContextMenu => {
                let mut point = POINT::default();
                // SAFETY: plain cursor query.
                let _ = unsafe { GetCursorPos(&mut point) };
                self.show_tray_menu(point);
            }
            crate::app::tray_icon_controller::TrayCallbackAction::None => {}
        }
    }

    /// Legacy `ShowTrayMenu`.
    pub(crate) fn show_tray_menu(&mut self, screen_point: POINT) {
        // Capture before SetForegroundWindow closes the hidden-icons flyout.
        let tray_surface = capture_tray_surface_at_point(screen_point);
        self.prepare_menu_appearance(screen_point);

        let shown = crate::l10n::tr("app.interact.shown");
        let hidden = crate::l10n::tr("app.interact.hidden");
        let mut icon_items: Vec<MenuItem> = Vec::new();
        let icon_rows = [
            (
                crate::constants::TRAY_DESKTOP_ICON_THIS_PC,
                DESKTOP_ICON_CLSID_THIS_PC,
                crate::l10n::tr("app.interact.computer"),
                false,
            ),
            (
                crate::constants::TRAY_DESKTOP_ICON_USER_FILES,
                DESKTOP_ICON_CLSID_USER_FILES,
                crate::l10n::tr("app.interact.user_files"),
                false,
            ),
            (
                crate::constants::TRAY_DESKTOP_ICON_NETWORK,
                DESKTOP_ICON_CLSID_NETWORK,
                crate::l10n::tr("app.interact.network"),
                false,
            ),
            (
                crate::constants::TRAY_DESKTOP_ICON_CONTROL_PANEL,
                DESKTOP_ICON_CLSID_CONTROL_PANEL,
                crate::l10n::tr("app.interact.control_panel"),
                false,
            ),
            (
                crate::constants::TRAY_DESKTOP_ICON_RECYCLE_BIN,
                DESKTOP_ICON_CLSID_RECYCLE_BIN,
                crate::l10n::tr("app.interact.recycle_bin"),
                true,
            ),
        ];
        for (command, clsid, label, default_visible) in icon_rows {
            let mut value = 0u32;
            let visible = if crate::utils::try_read_desktop_icon_registry_value_any_root(
                clsid, &mut value,
            ) {
                value == 0
            } else {
                default_visible
            };
            icon_items.push(menu_row(
                command,
                &status_label(&label, if visible { &shown } else { &hidden }),
                "",
            ));
        }

        let mut items = vec![MenuItem {
            command: 0,
            label: crate::l10n::tr("app.interact.desktop_icon_settings"),
            glyph: "\u{f359}".to_owned(),
            children: icon_items,
            icon_font: IconFont::FluentRegular,
            ..Default::default()
        }];
        items.push(separator());

        let native_active = !self.custom_desktop_visible;
        items.push(menu_row(
            crate::constants::TRAY_TOGGLE_DESKTOP_MODE_COMMAND,
            &status_label(
                &crate::l10n::tr("app.interact.desktop_mode"),
                &crate::l10n::tr(if native_active {
                    "app.interact.native_desktop"
                } else {
                    "app.interact.software_desktop"
                }),
            ),
            if native_active {
                "\u{f359}"
            } else {
                "\u{f2f5}"
            },
        ));

        let wallpaper_playing = crate::wallpaper::video_wallpaper_player::DynamicWallpaperManager::is_playing()
            || crate::wallpaper::web_wallpaper_host::is_web_wallpaper_playing();
        items.push(menu_row(
            crate::constants::TRAY_TOGGLE_WALLPAPER_COMMAND,
            &status_label(
                &crate::l10n::tr("app.interact.wallpaper_toggle"),
                &crate::l10n::tr(if wallpaper_playing {
                    "app.interact.wallpaper_running"
                } else {
                    "app.interact.wallpaper_stopped"
                }),
            ),
            "\u{f867}",
        ));
        // 下一张壁纸: 轮换运行时可用(未开启置灰).
        let rotation_running = self
            .settings_window
            .as_ref()
            .map(|window| window.is_rotation_running())
            .unwrap_or(false);
        let mut next_item = menu_row(
            crate::constants::TRAY_WALLPAPER_NEXT_COMMAND,
            &crate::l10n::tr("app.interact.wallpaper_next"),
            "\u{f061}",
        );
        next_item.enabled = rotation_running;
        // 旧版该字形未收录翻译表，回退 Font Awesome 箭头。
        next_item.icon_font = IconFont::FontAwesomeSolid;
        items.push(next_item);
        items.push(menu_row(
            crate::constants::TRAY_TOGGLE_LAUNCHER_COMMAND,
            &status_label(
                &crate::l10n::tr("app.interact.win_key_launcher"),
                &crate::l10n::tr(if self.general_settings.launcher_win_key_enabled {
                    "app.interact.win_key_on"
                } else {
                    "app.interact.win_key_off"
                }),
            ),
            "",
        ));
        items.push(separator());
        items.push(menu_row(
            crate::constants::TRAY_SETTINGS_COMMAND,
            &crate::l10n::tr("app.menu.settings"),
            "\u{f6a9}",
        ));
        items.push(menu_row(
            crate::constants::TRAY_RESTART_EXPLORER_COMMAND,
            &crate::l10n::tr("app.interact.restart_explorer_menu"),
            "\u{f13d}",
        ));
        items.push(menu_row(
            crate::constants::TRAY_RESTART_COMMAND,
            &crate::l10n::tr("app.interact.restart_app"),
            "\u{f13d}",
        ));
        items.push(menu_row(
            crate::constants::TRAY_EXIT_COMMAND,
            &crate::l10n::tr("app.interact.exit_app"),
            "\u{f369}",
        ));

        let menu_owner = if self.control_hwnd.0.is_null() {
            self.hwnd
        } else {
            self.control_hwnd
        };
        // SAFETY: foreground activation precedes the native popup.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(menu_owner);
        }
        let mut options = MenuOptions {
            owner: menu_owner,
            anchor: screen_point,
            dpi: self.menu_dpi,
            light_theme: self.menu_light_theme,
            topmost: true,
            appearance: Appearance::from_index(
                usize::try_from(self.menu_appearance_style).unwrap_or(0),
            ),
            ..Default::default()
        };
        if let Some(surface) = tray_surface {
            options.anchor_rect = surface;
        }
        self.configure_modern_menu_event_pump(&mut options);
        let result = modern_menu::show(&items, options);
        self.restore_desktop_window_layer();

        match result.command {
            crate::constants::TRAY_TOGGLE_WALLPAPER_COMMAND => {
                let playing = crate::wallpaper::video_wallpaper_player::DynamicWallpaperManager::is_playing()
                    || crate::wallpaper::web_wallpaper_host::is_web_wallpaper_playing();
                if playing {
                    crate::wallpaper::video_wallpaper_player::DynamicWallpaperManager::stop();
                    crate::wallpaper::web_wallpaper_host::stop_web_wallpaper();
                    crate::utils::write_diagnostic_log_entry(
                        "[tray] wallpaper toggled OFF",
                        crate::utils::DiagnosticLogLevel::Info,
                    );
                } else if crate::wallpaper::video_wallpaper_player::DynamicWallpaperManager::restore_on_startup(
                    Some(self.instance),
                    self.d3d_device.as_ref(),
                ) {
                    crate::utils::write_diagnostic_log_entry(
                        "[tray] wallpaper toggled ON",
                        crate::utils::DiagnosticLogLevel::Info,
                    );
                } else {
                    crate::utils::write_diagnostic_log_entry(
                        "[tray] wallpaper restore failed (no active wallpaper)",
                        crate::utils::DiagnosticLogLevel::Warning,
                    );
                }
            }
            crate::constants::TRAY_WALLPAPER_NEXT_COMMAND => {
                if let Some(window) = self.settings_window.as_ref() {
                    window.advance_rotation_now();
                }
            }
            crate::constants::TRAY_TOGGLE_DESKTOP_MODE_COMMAND => {
                // SAFETY: toggles the software desktop with persistence.
                unsafe { self.set_software_desktop_enabled(!self.custom_desktop_visible, true) };
            }
            crate::constants::TRAY_TOGGLE_LAUNCHER_COMMAND => {
                self.general_settings.launcher_win_key_enabled =
                    !self.general_settings.launcher_win_key_enabled;
                crate::general_settings::save_general_settings(
                    &crate::general_settings::get_general_settings_path(),
                    &self.general_settings,
                );
                self.apply_launcher_settings();
            }
            crate::constants::TRAY_SETTINGS_COMMAND => self.show_settings_window(),
            crate::constants::TRAY_RESTART_COMMAND => unsafe { self.request_restart() },
            crate::constants::TRAY_RESTART_EXPLORER_COMMAND => {
                if !crate::dock_settings::restart_windows_explorer() {
                    let message = crate::l10n::tr_w("app.interact.restart_explorer_fail");
                    let title: Vec<u16> = "NeatPane"
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    // SAFETY: plain modal warning.
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                            Some(menu_owner),
                            windows::core::PCWSTR(message.as_ptr()),
                            windows::core::PCWSTR(title.as_ptr()),
                            windows::Win32::UI::WindowsAndMessaging::MB_OK
                                | windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING,
                        );
                    }
                }
            }
            crate::constants::TRAY_EXIT_COMMAND => self.request_exit(),
            command
                if matches!(
                    command,
                    crate::constants::TRAY_DESKTOP_ICON_THIS_PC
                        | crate::constants::TRAY_DESKTOP_ICON_USER_FILES
                        | crate::constants::TRAY_DESKTOP_ICON_NETWORK
                        | crate::constants::TRAY_DESKTOP_ICON_CONTROL_PANEL
                        | crate::constants::TRAY_DESKTOP_ICON_RECYCLE_BIN
                ) =>
            {
                let clsid = match command {
                    crate::constants::TRAY_DESKTOP_ICON_THIS_PC => DESKTOP_ICON_CLSID_THIS_PC,
                    crate::constants::TRAY_DESKTOP_ICON_USER_FILES => {
                        DESKTOP_ICON_CLSID_USER_FILES
                    }
                    crate::constants::TRAY_DESKTOP_ICON_NETWORK => DESKTOP_ICON_CLSID_NETWORK,
                    crate::constants::TRAY_DESKTOP_ICON_CONTROL_PANEL => {
                        DESKTOP_ICON_CLSID_CONTROL_PANEL
                    }
                    _ => DESKTOP_ICON_CLSID_RECYCLE_BIN,
                };
                let mut value = 0u32;
                let visible = if crate::utils::try_read_desktop_icon_registry_value_any_root(
                    clsid, &mut value,
                ) {
                    value == 0
                } else {
                    true
                };
                crate::utils::write_desktop_icon_registry_value(clsid, !visible);
                self.reload_items();
            }
            _ => {}
        }
    }
}
