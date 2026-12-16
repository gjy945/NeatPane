//! Port of the legacy `src/app/app_dock_menu.cpp`.
//!
//! Dock and running-application context menus.

use windows::Win32::Foundation::POINT;

use crate::app::app_context_commands::{menu_row, menu_separator};
use crate::app::desktop_app::{DesktopApp, DockAppIdentity, DockAppIdentityKind};
use crate::constants::{
    CONTEXT_DOCK_CLOSE_APPLICATION, CONTEXT_DOCK_DETAILED_SETTINGS, CONTEXT_DOCK_KEEP_WHEN_HIDDEN_OFF,
    CONTEXT_DOCK_KEEP_WHEN_HIDDEN_ON, CONTEXT_DOCK_LAYOUT_EDGE, CONTEXT_DOCK_LAYOUT_ISLAND,
    CONTEXT_DOCK_POSITION_BOTTOM, CONTEXT_DOCK_POSITION_LEFT, CONTEXT_DOCK_POSITION_RIGHT,
    CONTEXT_DOCK_POSITION_TOP, CONTEXT_DOCK_SHOW_FREQUENT_ITEMS,
};
use crate::dock_settings::{get_dock_settings_path, save_dock_settings, DockPosition};
use crate::menu_fluent_glyphs;
use crate::modern_menu::{IconFont, MenuItem};

/// Legacy `statusLabel`: title, tab, status.
fn status_label(title: &str, status: &str) -> String {
    format!("{title}\t{status}")
}

/// Legacy toggle label: title, tab, on/off.
fn toggle_label(title: &str, enabled: bool) -> String {
    status_label(
        title,
        &crate::l10n::tr(if enabled {
            "app.interact.on"
        } else {
            "app.interact.off"
        }),
    )
}

fn submenu_row(command: u32, label: &str, glyph: &str, children: Vec<MenuItem>) -> MenuItem {
    MenuItem {
        command,
        label: label.to_owned(),
        glyph: glyph.to_owned(),
        children,
        icon_font: IconFont::FluentRegular,
        ..Default::default()
    }
}

impl DesktopApp {
    /// Legacy `ShowDockContextMenu`.
    pub(crate) fn show_dock_context_menu(&mut self, screen_point: POINT) {
        self.prepare_menu_appearance(screen_point);

        let current_position = self.dock_settings.position;
        let mut position_children = vec![
            menu_row(
                CONTEXT_DOCK_POSITION_BOTTOM,
                &crate::l10n::tr("app.dock.bottom"),
                true,
                "",
                IconFont::FluentRegular,
            ),
            menu_row(
                CONTEXT_DOCK_POSITION_TOP,
                &crate::l10n::tr("app.dock.top"),
                true,
                "",
                IconFont::FluentRegular,
            ),
            menu_row(
                CONTEXT_DOCK_POSITION_LEFT,
                &crate::l10n::tr("app.dock.left"),
                true,
                "",
                IconFont::FluentRegular,
            ),
            menu_row(
                CONTEXT_DOCK_POSITION_RIGHT,
                &crate::l10n::tr("app.dock.right"),
                true,
                "",
                IconFont::FluentRegular,
            ),
        ];
        let position_command = match current_position {
            DockPosition::Bottom => CONTEXT_DOCK_POSITION_BOTTOM,
            DockPosition::Top => CONTEXT_DOCK_POSITION_TOP,
            DockPosition::Left => CONTEXT_DOCK_POSITION_LEFT,
            DockPosition::Right => CONTEXT_DOCK_POSITION_RIGHT,
        };
        for child in &mut position_children {
            child.checked = child.command == position_command;
        }

        let edge_attached = self.dock_settings.edge_attached;
        let mut layout_children = vec![
            menu_row(
                CONTEXT_DOCK_LAYOUT_ISLAND,
                &crate::l10n::tr("app.dock.island"),
                true,
                "",
                IconFont::FluentRegular,
            ),
            menu_row(
                CONTEXT_DOCK_LAYOUT_EDGE,
                &crate::l10n::tr("app.dock.edge"),
                true,
                "",
                IconFont::FluentRegular,
            ),
        ];
        for child in &mut layout_children {
            child.checked = child.command
                == if edge_attached {
                    CONTEXT_DOCK_LAYOUT_EDGE
                } else {
                    CONTEXT_DOCK_LAYOUT_ISLAND
                };
        }

        let show_frequent_items = self.dock_settings.show_frequent_items;
        let keep_when_hidden = self.dock_settings.keep_when_desktop_hidden;
        let keep_toggle_command = if keep_when_hidden {
            CONTEXT_DOCK_KEEP_WHEN_HIDDEN_OFF
        } else {
            CONTEXT_DOCK_KEEP_WHEN_HIDDEN_ON
        };

        let items = vec![
            submenu_row(
                CONTEXT_DOCK_POSITION_BOTTOM,
                &crate::l10n::tr("app.dock.position"),
                "\u{F8E5}",
                position_children,
            ),
            submenu_row(
                CONTEXT_DOCK_LAYOUT_ISLAND,
                &crate::l10n::tr("app.dock.layout"),
                "\u{F8CB}",
                layout_children,
            ),
            menu_separator(),
            menu_row(
                CONTEXT_DOCK_SHOW_FREQUENT_ITEMS,
                &toggle_label(
                    &crate::l10n::tr("app.dock.show_frequent"),
                    show_frequent_items,
                ),
                true,
                if show_frequent_items {
                    menu_fluent_glyphs::K_SHOW_FREQUENT
                } else {
                    menu_fluent_glyphs::K_HIDE_FREQUENT
                },
                IconFont::FluentRegular,
            ),
            menu_row(
                keep_toggle_command,
                &toggle_label(
                    &crate::l10n::tr("app.dock.keep_when_hidden"),
                    keep_when_hidden,
                ),
                true,
                menu_fluent_glyphs::K_KEEP_WHEN_DESKTOP_HIDDEN,
                IconFont::FluentRegular,
            ),
            menu_separator(),
            menu_row(
                CONTEXT_DOCK_DETAILED_SETTINGS,
                &crate::l10n::tr("app.dock.detailed"),
                true,
                "\u{F6A9}",
                IconFont::FluentRegular,
            ),
        ];
        // SAFETY: plain foreground activation for the app-owned overlay window.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(self.hwnd);
        }
        let command = self.show_app_menu(&items, screen_point).command;
        self.restore_desktop_window_layer();

        let mut updated = self.dock_settings.clone();
        let mut layout_changed = false;
        match command {
            CONTEXT_DOCK_POSITION_BOTTOM
            | CONTEXT_DOCK_POSITION_TOP
            | CONTEXT_DOCK_POSITION_LEFT
            | CONTEXT_DOCK_POSITION_RIGHT => {
                updated.position = match command {
                    CONTEXT_DOCK_POSITION_TOP => DockPosition::Top,
                    CONTEXT_DOCK_POSITION_LEFT => DockPosition::Left,
                    CONTEXT_DOCK_POSITION_RIGHT => DockPosition::Right,
                    _ => DockPosition::Bottom,
                };
                layout_changed = updated.position != self.dock_settings.position;
            }
            CONTEXT_DOCK_LAYOUT_ISLAND => {
                updated.edge_attached = false;
                layout_changed = updated.edge_attached != self.dock_settings.edge_attached;
            }
            CONTEXT_DOCK_LAYOUT_EDGE => {
                updated.edge_attached = true;
                layout_changed = updated.edge_attached != self.dock_settings.edge_attached;
            }
            CONTEXT_DOCK_SHOW_FREQUENT_ITEMS => {
                updated.show_frequent_items = !updated.show_frequent_items;
                layout_changed = true;
            }
            CONTEXT_DOCK_KEEP_WHEN_HIDDEN_ON => {
                updated.keep_when_desktop_hidden = true;
            }
            CONTEXT_DOCK_KEEP_WHEN_HIDDEN_OFF => {
                updated.keep_when_desktop_hidden = false;
            }
            CONTEXT_DOCK_DETAILED_SETTINGS => {
                // The new Slint/WebView settings host owns Dock settings; the
                // legacy page-specific sync/show has no 1:1 entry point yet.
                self.show_settings_window();
                return;
            }
            _ => {
                // SAFETY: restores focus to the app-owned input proxy.
                unsafe { self.focus_desktop_input_window() };
                return;
            }
        }

        // SAFETY: restores focus to the app-owned input proxy.
        unsafe { self.focus_desktop_input_window() };

        self.dock_settings = updated;
        let _ = save_dock_settings(&get_dock_settings_path(), &self.dock_settings);
        if layout_changed {
            self.update_layout_work_area(false);
            self.layout_items();
            self.save_layout_slots();
            self.invalidate_drag_static_scene();
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                    Some(self.hwnd),
                    None,
                    true,
                );
            }
        }
    }

    /// Legacy `ShowDockRunningAppContextMenu`.
    pub(crate) fn show_dock_running_app_context_menu(
        &mut self,
        screen_point: POINT,
        running_index: usize,
    ) {
        let Some(running) = self.dock_unpinned_running_apps.get(running_index) else {
            return;
        };
        let identity = DockAppIdentity {
            kind: if !running.app_user_model_id.is_empty() {
                DockAppIdentityKind::Applications
            } else {
                DockAppIdentityKind::Executable
            },
            executable_path: running.executable_path.clone(),
            app_user_model_id: running.app_user_model_id.clone(),
            ..Default::default()
        };
        if identity.kind == DockAppIdentityKind::Executable
            && identity.executable_path.is_empty()
        {
            return;
        }

        self.prepare_menu_appearance(screen_point);

        let mut items = vec![menu_row(
            CONTEXT_DOCK_CLOSE_APPLICATION,
            &crate::l10n::tr("app.dock.close_application"),
            true,
            "\u{F369}",
            IconFont::FluentRegular,
        )];

        self.dismiss_dock_window_preview_until_leave();
        // SAFETY: plain foreground activation for the app-owned overlay window.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(self.hwnd);
        }
        let command = self.show_app_menu(&items, screen_point).command;
        items.clear();
        self.restore_desktop_window_layer();
        // SAFETY: restores focus to the app-owned input proxy.
        unsafe { self.focus_desktop_input_window() };

        if command == CONTEXT_DOCK_CLOSE_APPLICATION {
            self.close_dock_application_windows(&identity);
        }
    }
}
