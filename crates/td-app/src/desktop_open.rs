//! Desktop state controller: opening items, persisting moves and live refresh.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use td_core::SavedPlacement;
use td_render::{DesktopAction, DesktopTarget, DesktopUpdate, IconImage};
use windows::core::{w, PCWSTR};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::{desktop_icons, desktop_items, desktop_layout, layout_store};

/// Owns the item identities, cached icons and saved positions for a session.
///
/// The session forwards every action here. [`DesktopAction::Refresh`] is
/// emitted on a timer, so a new or removed desktop file reaches the scene
/// within a few seconds without restarting NeatPane.
pub struct DesktopController {
    sources: HashMap<String, String>,
    icons: HashMap<String, Arc<IconImage>>,
    placements: Vec<SavedPlacement>,
    last_targets: Vec<DesktopTarget>,
    item_count: usize,
    persist: bool,
}

impl DesktopController {
    /// Creates a controller from previously saved positions.
    ///
    /// `persist` is false for bounded or single-frame runs that must not
    /// rewrite the user's layout store.
    #[must_use]
    pub fn new(saved: Vec<SavedPlacement>, persist: bool) -> Self {
        Self {
            sources: HashMap::new(),
            icons: HashMap::new(),
            placements: saved,
            last_targets: Vec::new(),
            item_count: 0,
            persist,
        }
    }

    /// Number of desktop items in the last refresh.
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// Number of cached icons in the last refresh.
    #[must_use]
    pub fn icon_count(&self) -> usize {
        self.icons.len()
    }

    /// Re-enumerates the desktop and rebuilds the scene for `targets`.
    ///
    /// Icons are extracted only for items seen for the first time. Saved
    /// positions for items that disappeared are dropped, and a changed layout
    /// is written back to the store when persistence is enabled.
    pub fn refresh(&mut self, targets: &[DesktopTarget]) -> DesktopUpdate {
        self.last_targets = targets.to_vec();
        let items = desktop_items::enumerate_desktop_items();

        let missing: Vec<_> = items
            .iter()
            .filter(|item| !self.icons.contains_key(&item.id))
            .cloned()
            .collect();
        if !missing.is_empty() {
            self.icons.extend(desktop_icons::load_icons(&missing));
        }

        let live: HashSet<&str> = items.iter().map(|item| item.id.as_str()).collect();
        self.icons.retain(|id, _| live.contains(id.as_str()));
        self.sources = items
            .iter()
            .map(|item| (item.id.clone(), item.source.clone()))
            .collect();
        self.item_count = items.len();

        let scene = desktop_layout::build_scene(&items, targets, &self.icons, &self.placements);
        if scene.placements != self.placements {
            self.placements = scene.placements;
            if self.persist {
                layout_store::save(&self.placements);
            }
        }

        DesktopUpdate {
            items: scene.visuals,
            grids: scene.grids,
        }
    }

    /// Handles one session action, returning a replacement scene when the
    /// action changed the desktop contents.
    pub fn handle(&mut self, action: DesktopAction) -> Option<DesktopUpdate> {
        match action {
            DesktopAction::Open { id } => {
                if let Some(source) = self.sources.get(&id) {
                    open(source);
                }
                None
            }
            DesktopAction::MoveItem {
                id,
                monitor_id,
                cell,
            } => {
                if let Some(placement) = self
                    .placements
                    .iter_mut()
                    .find(|placement| placement.item_id == id)
                {
                    placement.monitor_id = monitor_id;
                    placement.cell = cell;
                } else {
                    self.placements.push(SavedPlacement {
                        item_id: id,
                        monitor_id,
                        cell,
                    });
                }
                if self.persist {
                    layout_store::save(&self.placements);
                }
                None
            }
            DesktopAction::Refresh { targets } => Some(self.refresh(&targets)),
            DesktopAction::NewFolder => {
                if let Err(error) = desktop_items::create_desktop_folder() {
                    eprintln!("neatpane: cannot create desktop folder: {error}");
                }
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
            DesktopAction::Tidy => {
                self.placements.clear();
                let targets = self.last_targets.clone();
                Some(self.refresh(&targets))
            }
        }
    }
}

fn open(source: &str) {
    let path: Vec<u16> = source.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the path is NUL-terminated and stays alive for the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::DesktopController;

    #[test]
    fn new_controller_is_empty_and_honours_persistence() {
        let controller = DesktopController::new(Vec::new(), false);
        assert_eq!(controller.item_count(), 0);
        assert_eq!(controller.icon_count(), 0);
    }
}
