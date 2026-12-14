//! Port of the legacy `src/app/app_layout.cpp`.
//!
//! The grid/work-area layout translation unit owns `LoadLayoutSlots`,
//! `SaveLayoutSlots` and `UpdateLayoutWorkArea`. The bootstrap calls them in
//! the same order as the C++ code; their bodies arrive with the page-grid and
//! layout-storage port. Until then they must not write to disk, otherwise an
//! empty model would replace the user's saved layout.

use crate::app::desktop_app::DesktopApp;

impl DesktopApp {
    /// Legacy `LoadLayoutSlots`.
    pub(crate) fn load_layout_slots(&mut self) {}

    /// Legacy `SaveLayoutSlots`.
    pub(crate) fn save_layout_slots(&mut self) {}

    /// Legacy `UpdateLayoutWorkArea`.
    pub(crate) fn update_layout_work_area(&mut self, _preserve_active_dimensions: bool) {}
}
