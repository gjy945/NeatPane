//! Port of the legacy `src/app/app_desktop_reload.cpp`.
//!
//! `ReloadItems` re-enumerates the shell desktop and rebuilds the containers.
//! The entry point is kept here so every caller already follows the legacy
//! reload ordering; the enumeration body lands with the desktop-enumeration
//! translation unit.

use crate::app::desktop_app::DesktopApp;

impl DesktopApp {
    /// Legacy `ReloadItems`.
    pub(crate) fn reload_items(&mut self) {}

    /// Legacy `ReloadItems(bool)` variant used by the startup pipeline.
    pub(crate) fn reload_items_with_layout(&mut self, _reload_layout_from_disk: bool) {}
}
