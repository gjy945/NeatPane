//! Port of the legacy `src/app/app_data_object.cpp` bookkeeping half.

use std::collections::HashSet;

use windows::Win32::Foundation::POINT;

use crate::app::desktop_app::DesktopApp;

impl DesktopApp {
    /// Legacy `RefreshCollectedKeysCache`.
    pub(crate) fn refresh_collected_keys_cache(&mut self) {
        self.collected_keys_cache.clear();
        for widget in &self.widgets {
            for key in &widget.item_keys {
                if !key.is_empty() {
                    self.collected_keys_cache
                        .insert(crate::utils::to_upper_invariant(key));
                }
            }
        }
        for entry in &self.dock_entries {
            if entry.entry_type == crate::types::DockEntryType::DesktopItem
                && !entry.keep_on_desktop
                && !entry.reference.is_empty()
            {
                self.collected_keys_cache
                    .insert(crate::utils::to_upper_invariant(&entry.reference));
            }
        }
    }

    /// Legacy `SnapshotDesktopKeys`.
    #[must_use]
    pub(crate) fn snapshot_desktop_keys(&self) -> HashSet<String> {
        self.items
            .iter()
            .filter(|item| !item.layout_key.is_empty())
            .map(|item| crate::utils::to_upper_invariant(&item.layout_key))
            .collect()
    }

    /// Legacy `GetDragTargetPoint`.
    #[must_use]
    pub(crate) fn get_drag_target_point(&self, current: POINT) -> POINT {
        if self.drag_session.has_context() {
            return self.drag_session.resolve_target_point(
                POINT {
                    x: self.drag_group_origin_x,
                    y: self.drag_group_origin_y,
                },
                current,
            );
        }
        let mouse_down = self.drag_session.mouse_down_point();
        POINT {
            x: self.drag_group_origin_x + (current.x - mouse_down.x),
            y: self.drag_group_origin_y + (current.y - mouse_down.y),
        }
    }
}

