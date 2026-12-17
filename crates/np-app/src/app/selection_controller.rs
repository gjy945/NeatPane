//! Port of the legacy `src/app/selection_controller.h`.

use crate::types::{DesktopItem, DesktopWidget, DockEntry, FolderEntry};

/// A selectable entry with a `selected` flag.
pub trait Selectable {
    fn is_selected(&self) -> bool;
    fn set_selected(&mut self, selected: bool);
}

/// A widget that owns a list of selectable folder entries.
pub trait WidgetSelection: Selectable {
    type Entry: Selectable;
    fn folder_entries_mut(&mut self) -> &mut [Self::Entry];
}

impl Selectable for crate::app::desktop_app::DockRunningAppInfo {
    fn is_selected(&self) -> bool {
        self.selected
    }
    fn set_selected(&mut self, selected: bool) {
        self.selected = selected;
    }
}

impl Selectable for DesktopItem {
    fn is_selected(&self) -> bool {
        self.selected
    }
    fn set_selected(&mut self, selected: bool) {
        self.selected = selected;
    }
}

impl Selectable for DockEntry {
    fn is_selected(&self) -> bool {
        self.selected
    }
    fn set_selected(&mut self, selected: bool) {
        self.selected = selected;
    }
}

impl Selectable for FolderEntry {
    fn is_selected(&self) -> bool {
        self.selected
    }
    fn set_selected(&mut self, selected: bool) {
        self.selected = selected;
    }
}

impl Selectable for DesktopWidget {
    fn is_selected(&self) -> bool {
        self.selected
    }
    fn set_selected(&mut self, selected: bool) {
        self.selected = selected;
    }
}

impl WidgetSelection for DesktopWidget {
    type Entry = FolderEntry;
    fn folder_entries_mut(&mut self) -> &mut [Self::Entry] {
        &mut self.folder_entries
    }
}

/// Applies selection mutations consistently across every selectable surface.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SelectionController {
    revision: u64,
}

impl SelectionController {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_all<D: Selectable, E: Selectable, R: Selectable, W: WidgetSelection>(
        &mut self,
        desktop_items: &mut [D],
        dock_entries: &mut [E],
        running_apps: &mut [R],
        widgets: &mut [W],
    ) -> bool {
        let mut changed = Self::clear_range(desktop_items);
        changed = Self::clear_range(dock_entries) || changed;
        changed = Self::clear_range(running_apps) || changed;
        for widget in widgets {
            changed = Self::clear_value(widget) || changed;
            changed = Self::clear_range(widget.folder_entries_mut()) || changed;
        }
        self.advance_revision_if(changed);
        changed
    }

    pub fn select_desktop<D: Selectable>(&mut self, items: &mut [D], index: usize) -> bool {
        if index >= items.len() || items[index].is_selected() {
            return false;
        }
        items[index].set_selected(true);
        self.advance_revision_if(true);
        true
    }

    pub fn toggle_desktop<D: Selectable>(&mut self, items: &mut [D], index: usize) -> bool {
        if index >= items.len() {
            return false;
        }
        let selected = items[index].is_selected();
        items[index].set_selected(!selected);
        self.advance_revision_if(true);
        true
    }

    pub fn select_widget<W: WidgetSelection>(&mut self, widgets: &mut [W], index: usize) -> bool {
        if index >= widgets.len() {
            return false;
        }
        let mut changed = false;
        for (current, widget) in widgets.iter_mut().enumerate() {
            let selected = current == index;
            if widget.is_selected() != selected {
                widget.set_selected(selected);
                changed = true;
            }
            changed = Self::clear_range(widget.folder_entries_mut()) || changed;
        }
        self.advance_revision_if(changed);
        changed
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn clear_value<V: Selectable>(value: &mut V) -> bool {
        if !value.is_selected() {
            return false;
        }
        value.set_selected(false);
        true
    }

    fn clear_range<R: Selectable>(range: &mut [R]) -> bool {
        let mut changed = false;
        for value in range {
            changed = Self::clear_value(value) || changed;
        }
        changed
    }

    fn advance_revision_if(&mut self, changed: bool) {
        if !changed {
            return;
        }
        self.revision = self.revision.wrapping_add(1);
        if self.revision == 0 {
            self.revision = 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DesktopWidget, FolderEntry};

    fn folder_entry(selected: bool) -> FolderEntry {
        FolderEntry {
            selected,
            ..FolderEntry::default()
        }
    }

    #[test]
    fn clears_all_surfaces_and_bumps_revision() {
        let mut controller = SelectionController::default();
        let mut desktop = vec![DesktopItem {
            selected: true,
            ..DesktopItem::default()
        }];
        let mut dock = vec![DockEntry {
            selected: false,
            ..DockEntry::default()
        }];
        let mut running = vec![DesktopItem {
            selected: true,
            ..DesktopItem::default()
        }];
        let mut widget = DesktopWidget::new();
        widget.selected = true;
        widget.folder_entries = vec![folder_entry(true)];
        let mut widgets = vec![widget];

        assert!(controller.clear_all(&mut desktop, &mut dock, &mut running, &mut widgets));
        assert!(!desktop[0].selected);
        assert!(!running[0].selected);
        assert!(!widgets[0].selected);
        assert!(!widgets[0].folder_entries[0].selected);
        assert_eq!(controller.revision(), 1);
        assert!(!controller.clear_all(&mut desktop, &mut dock, &mut running, &mut widgets));
        assert_eq!(controller.revision(), 1);
    }

    #[test]
    fn desktop_selection_and_widget_exclusivity() {
        let mut controller = SelectionController::default();
        let mut items = vec![
            DesktopItem::default(),
            DesktopItem {
                selected: true,
                ..DesktopItem::default()
            },
        ];
        assert!(!controller.select_desktop(&mut items, 1));
        assert!(controller.select_desktop(&mut items, 0));
        assert!(controller.toggle_desktop(&mut items, 0));
        assert!(!items[0].selected);
        assert!(!controller.select_desktop(&mut items, 5));

        let mut widgets = vec![
            DesktopWidget {
                selected: true,
                folder_entries: vec![folder_entry(true)],
                ..DesktopWidget::new()
            },
            DesktopWidget::new(),
        ];
        assert!(controller.select_widget(&mut widgets, 1));
        assert!(!widgets[0].selected);
        assert!(!widgets[0].folder_entries[0].selected);
        assert!(widgets[1].selected);
        assert!(!controller.select_widget(&mut widgets, 9));
        let before = controller.revision();
        assert!(!controller.select_widget(&mut widgets, 1));
        assert_eq!(controller.revision(), before);
    }
}
