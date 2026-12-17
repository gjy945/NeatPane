//! Port of the legacy `app_popup_transition.cpp` module: collection-popup
//! transitions, Dock-folder popup drag-source preservation and geometry
//! refresh.

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::app::app_rename_editor::inflate_rect;
use crate::app::desktop_app::DesktopApp;
use crate::core::item::{FolderEntryIcon, Item, ItemKind, ItemPtr};
use crate::popup_animation_rules::{resolve_existing_source_action, ExistingSourceAction};
use crate::types::{DesktopWidget, DesktopWidgetType};
use crate::utils::paths_equal_insensitive;
use crate::widgets::folder_mapping::FolderMapping;

impl DesktopApp {
    /// Legacy `PreserveDockFolderPopupDragSourceForTransition`.
    pub(crate) fn preserve_dock_folder_popup_drag_source_for_transition(&mut self) -> bool {
        if !self.drag_session.is_active()
            || self.dock_folder_popup_container_ptr.is_null()
            || self.drag_session.source() != Some(self.dock_folder_popup_container_ptr)
        {
            return false;
        }

        let mut snapshot = DesktopWidget::new();
        snapshot.id = self.dock_folder_popup_widget.id.clone();
        snapshot.widget_type = DesktopWidgetType::FolderMapping;
        snapshot.title = self.dock_folder_popup_widget.title.clone();
        snapshot.custom_title = self.dock_folder_popup_widget.custom_title.clone();
        snapshot.source_folder_path = self
            .dock_folder_popup_widget
            .source_folder_path
            .clone();
        snapshot.grid_cell = self.dock_folder_popup_widget.grid_cell.clone();
        snapshot.grid_span = self.dock_folder_popup_widget.grid_span;
        snapshot.bounds = self.dock_folder_popup_widget.bounds;
        snapshot.cell_scale = self.dock_folder_popup_widget.cell_scale;
        snapshot.folder_sort_mode = self.dock_folder_popup_widget.folder_sort_mode;
        snapshot.folder_sort_ascending = self.dock_folder_popup_widget.folder_sort_ascending;
        snapshot.item_keys = self.dock_folder_popup_widget.item_keys.clone();

        let mut item_bounds = Vec::new();
        for &source_item in self.drag_session.items() {
            if source_item.is_null() {
                continue;
            }
            // SAFETY: dragged items stay alive while the session is active.
            let item_ref = unsafe { &*source_item };
            if item_ref.kind() != ItemKind::FolderEntryIcon {
                continue;
            }
            let path = item_ref.path();
            let Some(entry_index) = self
                .dock_folder_popup_widget
                .folder_entries
                .iter()
                .position(|candidate| paths_equal_insensitive(&candidate.full_path, &path))
            else {
                continue;
            };
            let mut entry = self.dock_folder_popup_widget.folder_entries[entry_index].clone();
            entry.selected = true;
            snapshot.folder_entries.push(entry);
            item_bounds.push(item_ref.bounds());
        }
        if snapshot.folder_entries.is_empty() {
            self.end_drag_session();
            return true;
        }

        self.dock_folder_popup_drag_source_items.clear();
        self.dock_folder_popup_drag_source_container = None;
        *self.dock_folder_popup_drag_source_widget = snapshot;
        let app_ptr = self.self_ptr.get();
        let app_host: Option<*mut dyn crate::core::item::ItemRenderHost> = if app_ptr.is_null() {
            None
        } else {
            Some(app_ptr as *mut dyn crate::core::item::ItemRenderHost)
        };
        let widget_ptr = &mut *self.dock_folder_popup_drag_source_widget as *mut DesktopWidget;
        let widget_app: Option<*mut dyn crate::widgets::widget_base::WidgetApp> =
            if app_ptr.is_null() {
                None
            } else {
                Some(app_ptr as *mut dyn crate::widgets::widget_base::WidgetApp)
            };
        let mut container = Box::new(FolderMapping::new(Some(widget_ptr), widget_app));
        let container_ptr: crate::core::container::ContainerPtr =
            &mut *container as &mut dyn crate::core::container::Container;
        self.dock_folder_popup_drag_source_container = Some(container);

        let mut rebound_items: Vec<ItemPtr> = Vec::new();
        let entry_count = self.dock_folder_popup_drag_source_widget.folder_entries.len();
        for index in 0..entry_count {
            let entry_ptr = &mut self.dock_folder_popup_drag_source_widget.folder_entries[index]
                as *mut crate::types::FolderEntry;
            let mut icon = Box::new(FolderEntryIcon::new(
                entry_ptr,
                Some(container_ptr),
                app_host,
            ));
            Item::set_bounds(&mut *icon, item_bounds[index]);
            self.dock_folder_popup_drag_source_items.push(icon);
            if let Some(icon) = self.dock_folder_popup_drag_source_items.last_mut() {
                let item = &mut **icon as *mut FolderEntryIcon as *mut dyn Item;
                // SAFETY: the boxed adapter lives in the drag source item list.
                rebound_items.push(unsafe {
                    std::mem::transmute::<*mut dyn Item, ItemPtr>(item)
                });
            }
        }
        let source_list = self.build_drag_source_list_full(&rebound_items, container_ptr);
        self.drag_session
            .rebind_source(Some(container_ptr), rebound_items, source_list);
        true
    }

    /// Legacy `OpenCollectionPopupAt`.
    pub(crate) fn open_collection_popup_at(&mut self, widget_index: usize, anchor_point: POINT) {
        self.open_collection_popup_at_ex(widget_index, anchor_point, "", false);
    }

    /// Legacy `OpenCollectionPopupAt` with the optional arguments.
    pub(crate) fn open_collection_popup_at_ex(
        &mut self,
        widget_index: usize,
        anchor_point: POINT,
        category_id: &str,
        closing_started_by_current_press: bool,
    ) {
        if widget_index >= self.widgets.len()
            || self.widgets[widget_index].widget_type != DesktopWidgetType::Collection
        {
            return;
        }

        self.dismiss_active_context_menu_for_popup_transition();

        let same_popup_source =
            !self.dock_folder_popup_open && self.popup_widget_index == widget_index;
        match resolve_existing_source_action(
            same_popup_source,
            self.popup_animation.is_interactive(),
            closing_started_by_current_press,
        ) {
            ExistingSourceAction::CloseExisting => {
                self.close_collection_popup(true);
                return;
            }
            ExistingSourceAction::KeepClosing => return,
            ExistingSourceAction::ReopenExisting => {
                self.start_collection_popup_animation(true);
                self.invalidate_collection_popup_animation(true);
                return;
            }
            ExistingSourceAction::OpenAtRequestedAnchor => {}
        }

        self.preserve_dock_folder_popup_drag_source_for_transition();
        self.dock_folder_popup_open = false;
        self.dock_folder_popup_available = false;
        self.dock_folder_popup_container = None;
        self.dock_folder_popup_container_ptr = crate::app::app_host::null_container_ptr();
        self.dock_folder_popup_drag_items.clear();
        self.dock_folder_popup_marquee_initial_selection.clear();
        self.dock_folder_popup_source_id.clear();
        self.dock_folder_popup_mapping_widget_id.clear();
        self.dock_folder_popup_widget.folder_entries.clear();
        self.popup_widget_index = widget_index;
        self.popup_scroll_offset = 0;
        self.popup_has_anchor = anchor_point.x != i32::MIN || anchor_point.y != i32::MIN;
        self.popup_anchored_to_dock = false;
        self.popup_anchor_point = anchor_point;
        self.popup_category_id = category_id.to_string();
        self.popup_page_id = self.widgets[widget_index].grid_cell.page_id.clone();
        if let Some(group_index) = self.find_collection_group_index_for_child(&self.widgets[widget_index].id) {
            self.popup_page_id = self.widgets[group_index].grid_cell.page_id.clone();
        }
        if let Some(dock_ptr) = self.get_dock_container_at_point(anchor_point) {
            // SAFETY: the dock lives in the runtime tree.
            let dock = unsafe { &mut *dock_ptr };
            let dock_bounds = dock.get_interactive_bounds();
            if dock.contains_interactive_point(anchor_point) {
                let dock_center = POINT {
                    x: (dock_bounds.left + dock_bounds.right) / 2,
                    y: (dock_bounds.top + dock_bounds.bottom) / 2,
                };
                let mut dock_page_id = None;
                for page in &self.grid_pages {
                    if dock_center.x >= page.bounds.left
                        && dock_center.x < page.bounds.right
                        && dock_center.y >= page.bounds.top
                        && dock_center.y < page.bounds.bottom
                    {
                        dock_page_id = Some(page.id.clone());
                        break;
                    }
                }
                if dock_page_id.is_none() {
                    dock_page_id = self.get_first_page_grid_page().map(|page| page.id.clone());
                }
                if let Some(page_id) = dock_page_id {
                    self.popup_page_id = page_id;
                }
                let widget_id = self.widgets[widget_index].id.clone();
                if let Some(dock_item) = dock.entry_at_point(anchor_point) {
                    // SAFETY: the entry item belongs to the dock container.
                    let dock_item_ref = unsafe { &mut *dock_item };
                    let is_collection = dock_item_ref.entry_type()
                        == crate::types::DockEntryType::Collection;
                    let matches = is_collection && dock_item_ref.reference() == widget_id;
                    if matches {
                        let bounds = Item::bounds(dock_item_ref);
                        let item_bounds = dock.get_element_visual_rect(bounds, anchor_point);
                        self.popup_dock_position = self.dock_settings.position;
                        self.popup_anchored_to_dock = true;
                        self.popup_anchor_point = match self.popup_dock_position {
                            crate::dock_settings::DockPosition::Top => POINT {
                                x: (item_bounds.left + item_bounds.right) / 2,
                                y: item_bounds.bottom,
                            },
                            crate::dock_settings::DockPosition::Left => POINT {
                                x: item_bounds.right,
                                y: (item_bounds.top + item_bounds.bottom) / 2,
                            },
                            crate::dock_settings::DockPosition::Right => POINT {
                                x: item_bounds.left,
                                y: (item_bounds.top + item_bounds.bottom) / 2,
                            },
                            crate::dock_settings::DockPosition::Bottom => POINT {
                                x: (item_bounds.left + item_bounds.right) / 2,
                                y: item_bounds.top,
                            },
                        };
                    }
                }
            }
        }

        let widget = self.widgets[widget_index].clone();
        let popup_rect = self.get_collection_popup_rect(&widget);
        let max_scroll = self.get_collection_popup_max_scroll_offset(&widget, popup_rect);
        self.popup_scroll_offset = self.popup_scroll_offset.clamp(0, max_scroll);
        self.popup_rect = popup_rect;
        self.popup_dwell_controller.reset();

        self.start_collection_popup_animation(false);
        if self.floating_dock_visible {
            let dock = self.get_dock_container_at_point(anchor_point);
            if let Some(dock) = dock {
                self.floating_dock_container = dock;
            } else {
                self.floating_dock_container =
                    self.select_floating_dock_container_for_monitor(self.floating_dock_monitor);
            }
            // SAFETY: the floating host and container are live.
            unsafe { self.update_floating_dock_window_bounds(false) };
            self.invalidate_floating_dock_window(true);
        }
        self.invalidate_drag_static_scene();
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            let mut dirty = self.popup_rect;
            inflate_rect(&mut dirty, 6, 6);
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&dirty), false) };
        }
    }

    /// Legacy `RefreshOpenCollectionPopupGeometry`.
    pub(crate) fn refresh_open_collection_popup_geometry(&mut self) {
        if !self.floating_dock_visible
            || self.floating_dock_hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
            || !self.popup_anchored_to_dock
            || self.get_open_popup_widget().is_none()
        {
            return;
        }
        if self.dock_folder_popup_open {
            self.refresh_dock_folder_popup_geometry();
            return;
        }
        if self.popup_widget_index >= self.widgets.len() {
            return;
        }

        let widget = self.widgets[self.popup_widget_index].clone();
        let popup_rect = self.get_collection_popup_rect(&widget);
        let max_scroll = self.get_collection_popup_max_scroll_offset(&widget, popup_rect);
        self.popup_scroll_offset = self.popup_scroll_offset.clamp(0, max_scroll);
        self.popup_rect = popup_rect;
        self.invalidate_drag_static_scene();
        // SAFETY: the floating host is live.
        unsafe { self.update_floating_dock_window_bounds(false) };
        self.invalidate_floating_dock_window(true);
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
    }
}
