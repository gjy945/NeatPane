//! Dock folder popup state, geometry refresh, source commit, sorting and
//! context menus (legacy `OpenDockFolderPopupAt`, `RefreshDockFolderPopup`,
//! `ShowDockFolderPopupContextMenu`, `ShowDockFolderPopupSortMenu`).

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SW_SHOWNORMAL};

use crate::app::app_context_commands::{
    copy_paths_to_clipboard, is_administrator_runnable_path, menu_row, menu_separator,
    run_path_as_administrator, show_path_properties, with_quick_action, CONTEXT_COPY_COMMAND,
    CONTEXT_COPY_PATH_COMMAND, CONTEXT_CUT_COMMAND, CONTEXT_DELETE_COMMAND, CONTEXT_MORE_COMMAND,
    CONTEXT_NEW_MENU, CONTEXT_OPEN_COMMAND, CONTEXT_PASTE_COMMAND, CONTEXT_PROPERTIES_COMMAND,
    CONTEXT_RENAME_COMMAND, CONTEXT_REVEAL_LOCATION_COMMAND,
    CONTEXT_RUN_AS_ADMINISTRATOR_COMMAND, CONTEXT_WIDGET_SORT_BY_DATE,
    CONTEXT_WIDGET_SORT_BY_DATE_DESC, CONTEXT_WIDGET_SORT_BY_NAME,
    CONTEXT_WIDGET_SORT_BY_NAME_DESC, CONTEXT_WIDGET_SORT_BY_TYPE,
    CONTEXT_WIDGET_SORT_BY_TYPE_DESC,
};
use crate::app::desktop_app::{wide_z, DesktopApp};
use crate::constants::DOCK_FOLDER_POPUP_WIDGET_ID;
use crate::core::container::ContainerPtr;
use crate::core::item::{FolderEntryIcon, Item, ItemRenderHost, ItemPtr};
use crate::folder_sort_rules;
use crate::menu_fluent_glyphs;
use crate::menu_quick_icon::MenuQuickIcon;
use crate::modern_menu::IconFont;
use crate::types::{DockEntryType, DesktopWidget, DesktopWidgetType};
use crate::utils::to_upper_invariant;
use crate::widgets::folder_mapping::FolderMapping;
use crate::widgets::widget_base::WidgetApp;

const GLYPH_OPEN: &str = "\u{F582}";
const GLYPH_FOLDER_OPEN: &str = "\u{F42E}";
const GLYPH_RENAME: &str = "\u{F669}";
const GLYPH_CUT: &str = "\u{F33A}";
const GLYPH_COPY: &str = "\u{F32B}";
const GLYPH_DELETE: &str = "\u{F34C}";
const GLYPH_PASTE: &str = "\u{F32B}";

fn point_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

fn folder_icon_container_ptr(container: &mut Box<FolderMapping>) -> ContainerPtr {
    let reference: &mut dyn crate::core::container::Container = &mut **container;
    reference as *mut dyn crate::core::container::Container
}

impl DesktopApp {
    /// Container pointer of the live Dock folder popup, when present.
    #[must_use]
    pub(crate) fn dock_folder_popup_container_ptr(&self) -> ContainerPtr {
        self.dock_folder_popup_container_ptr
    }

    /// Whether `container` is the temporary Dock folder popup container.
    #[must_use]
    pub(crate) fn is_dock_folder_popup_container(&self, container: ContainerPtr) -> bool {
        !container.is_null()
            && !self.dock_folder_popup_container_ptr.is_null()
            && std::ptr::addr_eq(container, self.dock_folder_popup_container_ptr)
    }

    /// Legacy `GetDockFolderPopupSelectedItems`.
    pub(crate) fn get_dock_folder_popup_selected_items(&mut self) -> Vec<ItemPtr> {
        self.dock_folder_popup_drag_items.clear();
        if !self.dock_folder_popup_open || self.dock_folder_popup_container_ptr.is_null() {
            return Vec::new();
        }
        let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
        let container_ptr = self.dock_folder_popup_container_ptr;
        let app_host = self.self_ptr.get() as *mut dyn ItemRenderHost;
        let entry_count = self.dock_folder_popup_widget.folder_entries.len();
        let mut selected = Vec::new();
        for index in 0..entry_count {
            if !self.dock_folder_popup_widget.folder_entries[index].selected {
                continue;
            }
            let entry_ptr = &mut self.dock_folder_popup_widget.folder_entries[index]
                as *mut crate::types::FolderEntry;
            let mut icon = Box::new(FolderEntryIcon::new(
                entry_ptr,
                Some(container_ptr),
                Some(app_host),
            ));
            let bounds = self.get_collection_popup_item_rect(popup, index);
            Item::set_bounds(&mut *icon, bounds);
            self.dock_folder_popup_drag_items.push(icon);
            if let Some(icon) = self.dock_folder_popup_drag_items.last_mut() {
                let item = &mut **icon as *mut FolderEntryIcon as *mut dyn Item;
                // SAFETY: the boxed adapter lives in `dock_folder_popup_drag_items`.
                selected.push(unsafe { std::mem::transmute::<*mut dyn Item, ItemPtr>(item) });
            }
        }
        selected
    }

    /// Selected paths in the Dock folder popup's own entry list.
    #[must_use]
    pub(crate) fn get_dock_folder_popup_selected_paths(&self) -> Vec<String> {
        if !self.is_collection_popup_interactive() || !self.dock_folder_popup_open {
            return Vec::new();
        }
        self.dock_folder_popup_widget
            .folder_entries
            .iter()
            .filter(|entry| entry.selected && !entry.full_path.is_empty())
            .map(|entry| entry.full_path.clone())
            .collect()
    }

    /// Legacy `OpenDockFolderPopupAt`.
    pub(crate) fn open_dock_folder_popup_at(&mut self, entry_index: usize, anchor_point: POINT) {
        if entry_index >= self.dock_entries.len() {
            return;
        }
        let entry_ref = self.dock_entries[entry_index].clone();
        if !self.is_folder_dock_entry(&entry_ref) {
            return;
        }

        self.dismiss_active_context_menu_for_popup_transition();
        self.preserve_dock_folder_popup_drag_source_for_transition();

        let target = self.resolve_dock_folder_target(&entry_ref);
        let source_id = format!(
            "{}:{}",
            entry_ref.entry_type as i32,
            to_upper_invariant(&entry_ref.reference)
        );
        let reverse_closing_animation = self.popup_animation.is_closing()
            && self.dock_folder_popup_open
            && self.dock_folder_popup_source_id == source_id;

        self.dock_folder_popup_open = true;
        self.dock_folder_popup_available = target.available;
        self.dock_folder_popup_source_id = source_id;
        self.dock_folder_popup_mapping_widget_id.clear();
        self.popup_widget_index = usize::MAX;
        self.popup_scroll_offset = 0;
        self.popup_has_anchor = true;
        self.popup_anchored_to_dock = false;
        self.popup_anchor_point = anchor_point;
        self.popup_category_id.clear();

        self.dock_folder_popup_container = None;
        self.dock_folder_popup_container_ptr = crate::app::app_host::null_container_ptr();
        self.dock_folder_popup_drag_items.clear();
        self.dock_folder_popup_marquee_initial_selection.clear();

        let mut widget = DesktopWidget::new();
        widget.widget_type = DesktopWidgetType::FolderMapping;
        widget.id = DOCK_FOLDER_POPUP_WIDGET_ID.to_owned();
        widget.source_folder_path = target.path.clone();
        widget.folder_sort_mode = folder_sort_rules::normalize_mode(entry_ref.folder_sort_mode);
        widget.folder_sort_ascending = entry_ref.folder_sort_ascending;
        widget.item_keys = entry_ref.folder_item_keys.clone();
        widget.grid_cell.page_id = crate::constants::DOCK_PAGE_ID.to_owned();

        if entry_ref.entry_type == DockEntryType::FolderMapping {
            if let Some(widget_index) = self.find_widget_index_by_id(&entry_ref.reference) {
                if widget_index < self.widgets.len()
                    && self.widgets[widget_index].widget_type == DesktopWidgetType::FolderMapping
                {
                    let source = &self.widgets[widget_index];
                    self.dock_folder_popup_mapping_widget_id = source.id.clone();
                    widget.title = source.title.clone();
                    widget.folder_sort_mode = source.folder_sort_mode;
                    widget.folder_sort_ascending = source.folder_sort_ascending;
                    widget.item_keys = source.item_keys.clone();
                }
            }
        } else if let Some(item_index) = self.find_item_index_by_key(&entry_ref.reference) {
            if item_index < self.items.len() {
                widget.title = self.items[item_index].name.clone();
            }
        }
        if widget.title.is_empty() {
            widget.title = crate::l10n::tr("widget.folder_mapping");
        }
        *self.dock_folder_popup_widget = widget;

        let mut dock_page_id: Option<String> = None;
        if let Some(dock_ptr) = self.get_dock_container_at_point(anchor_point) {
            // SAFETY: the dock lives in the runtime tree.
            let dock = unsafe { &mut *dock_ptr };
            let dock_bounds = dock.get_interactive_bounds();
            let dock_center = POINT {
                x: (dock_bounds.left + dock_bounds.right) / 2,
                y: (dock_bounds.top + dock_bounds.bottom) / 2,
            };
            for page in &self.grid_pages {
                if point_in_rect(&page.bounds, dock_center) {
                    dock_page_id = Some(page.id.clone());
                    break;
                }
            }
            if let Some(dock_item) = dock.entry_at_point(anchor_point) {
                // SAFETY: the entry item belongs to the dock container.
                let dock_item_ref = unsafe { &mut *dock_item };
                let bounds = dock_item_ref.bounds();
                if dock_item_ref.entry_index() == entry_index {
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
        if dock_page_id.is_none() {
            dock_page_id = self
                .get_first_page_grid_page()
                .map(|page| page.id.clone());
        }
        if let Some(page_id) = dock_page_id {
            self.popup_page_id = page_id;
        }

        self.refresh_dock_folder_popup();
        self.start_collection_popup_animation(reverse_closing_animation);
        if self.floating_dock_visible {
            let dock = self.get_dock_container_at_point(anchor_point).unwrap_or_else(|| {
                self.select_floating_dock_container_for_monitor(self.floating_dock_monitor)
            });
            self.floating_dock_container = dock;
            // SAFETY: the floating host and container are live.
            unsafe { self.update_floating_dock_window_bounds(false) };
            self.invalidate_floating_dock_window(true);
        }
        self.invalidate_drag_static_scene();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain full invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
    }

    /// Legacy `RefreshDockFolderPopup`.
    pub(crate) fn refresh_dock_folder_popup(&mut self) {
        if !self.dock_folder_popup_open {
            return;
        }
        self.preserve_dock_folder_popup_drag_source_for_transition();
        self.dock_folder_popup_drag_items.clear();
        self.dock_folder_popup_marquee_initial_selection.clear();
        for entry in &mut self.dock_folder_popup_widget.folder_entries {
            entry.selected = false;
        }

        if !self.dock_folder_popup_mapping_widget_id.is_empty() {
            let mapping_id = self.dock_folder_popup_mapping_widget_id.clone();
            if let Some(widget_index) = self.find_widget_index_by_id(&mapping_id) {
                if widget_index < self.widgets.len()
                    && self.widgets[widget_index].widget_type == DesktopWidgetType::FolderMapping
                {
                    let source = &self.widgets[widget_index];
                    self.dock_folder_popup_widget.source_folder_path =
                        source.source_folder_path.clone();
                    self.dock_folder_popup_widget.folder_sort_mode = source.folder_sort_mode;
                    self.dock_folder_popup_widget.folder_sort_ascending =
                        source.folder_sort_ascending;
                    self.dock_folder_popup_widget.item_keys = source.item_keys.clone();
                } else {
                    self.dock_folder_popup_mapping_widget_id.clear();
                }
            } else {
                self.dock_folder_popup_mapping_widget_id.clear();
            }
        }

        if self.dock_folder_popup_available {
            let widget_ptr = &mut *self.dock_folder_popup_widget as *mut DesktopWidget;
            self.enumerate_folder_mapping_widget_ptr(widget_ptr, DOCK_FOLDER_POPUP_WIDGET_ID, true);
        } else {
            self.dock_folder_popup_widget.folder_entries.clear();
        }

        let widget_ptr = &mut *self.dock_folder_popup_widget as *mut DesktopWidget;
        let app_ptr = self.self_ptr.get();
        let widget_app: Option<*mut dyn WidgetApp> = if app_ptr.is_null() {
            None
        } else {
            Some(app_ptr as *mut dyn WidgetApp)
        };
        let mut container = Box::new(FolderMapping::new(Some(widget_ptr), widget_app));
        container.invalidate_filter_cache();
        let container_ptr = folder_icon_container_ptr(&mut container);
        self.dock_folder_popup_container = Some(container);
        self.dock_folder_popup_container_ptr = container_ptr;
        self.refresh_dock_folder_popup_geometry();
    }

    /// Legacy `RefreshDockFolderPopupGeometry`.
    pub(crate) fn refresh_dock_folder_popup_geometry(&mut self) {
        if !self.dock_folder_popup_open {
            return;
        }
        let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
        self.popup_rect = popup;
        self.dock_folder_popup_widget.bounds = popup;
        let max_scroll =
            self.get_collection_popup_max_scroll_offset(&self.dock_folder_popup_widget, popup);
        self.popup_scroll_offset = self.popup_scroll_offset.clamp(0, max_scroll);
        self.invalidate_drag_static_scene();
        if self.floating_dock_visible {
            // SAFETY: the floating host is live.
            unsafe { self.update_floating_dock_window_bounds(false) };
            self.invalidate_floating_dock_window(true);
        }
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: plain full invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
    }

    /// Legacy `CommitDockFolderPopupStateToSource`.
    pub(crate) fn commit_dock_folder_popup_state_to_source(&mut self) {
        if !self.dock_folder_popup_open {
            return;
        }
        if !self.dock_folder_popup_mapping_widget_id.is_empty() {
            let mapping_id = self.dock_folder_popup_mapping_widget_id.clone();
            if let Some(source_index) = self.find_widget_index_by_id(&mapping_id) {
                if source_index < self.widgets.len()
                    && self.widgets[source_index].widget_type == DesktopWidgetType::FolderMapping
                {
                    let mode = folder_sort_rules::normalize_mode(
                        self.dock_folder_popup_widget.folder_sort_mode,
                    );
                    let ascending = self.dock_folder_popup_widget.folder_sort_ascending;
                    let item_keys = self.dock_folder_popup_widget.item_keys.clone();
                    let source = &mut self.widgets[source_index];
                    source.folder_sort_mode = mode;
                    source.folder_sort_ascending = ascending;
                    source.item_keys = item_keys;
                    self.refresh_folder_mapping_widget(source_index);
                    self.save_layout_slots();
                    return;
                }
            }
            self.dock_folder_popup_mapping_widget_id.clear();
        }

        let source_id = self.dock_folder_popup_source_id.clone();
        let mode =
            folder_sort_rules::normalize_mode(self.dock_folder_popup_widget.folder_sort_mode);
        let ascending = self.dock_folder_popup_widget.folder_sort_ascending;
        let item_keys = self.dock_folder_popup_widget.item_keys.clone();
        let matched_index = (0..self.dock_entries.len()).find(|&index| {
            let entry = &self.dock_entries[index];
            let entry_source_id = format!(
                "{}:{}",
                entry.entry_type as i32,
                to_upper_invariant(&entry.reference)
            );
            entry_source_id == source_id && self.is_folder_dock_entry(entry)
        });
        if let Some(index) = matched_index {
            let entry = &mut self.dock_entries[index];
            entry.folder_sort_mode = mode;
            entry.folder_sort_ascending = ascending;
            entry.folder_item_keys = item_keys;
            self.save_layout_slots();
        }
    }

    /// Legacy `SortDockFolderPopupContents`.
    pub(crate) fn sort_dock_folder_popup_contents(&mut self, mode: i32, ascending: bool) {
        if !self.dock_folder_popup_open {
            return;
        }
        self.preserve_dock_folder_popup_drag_source_for_transition();
        let mode = folder_sort_rules::normalize_mode(mode);
        if mode == folder_sort_rules::MANUAL {
            return;
        }

        let source_index = if self.dock_folder_popup_mapping_widget_id.is_empty() {
            None
        } else {
            self.find_widget_index_by_id(&self.dock_folder_popup_mapping_widget_id)
        };
        if let Some(source_index) = source_index {
            if source_index < self.widgets.len()
                && self.widgets[source_index].widget_type == DesktopWidgetType::FolderMapping
            {
                self.sort_widget_contents(source_index, mode, ascending);
                self.refresh_dock_folder_popup();
            } else {
                self.dock_folder_popup_mapping_widget_id.clear();
                self.sort_popup_entries_direct(mode, ascending);
            }
        } else {
            self.dock_folder_popup_mapping_widget_id.clear();
            self.sort_popup_entries_direct(mode, ascending);
        }
        self.popup_scroll_offset = 0;
        self.refresh_dock_folder_popup_geometry();
    }

    fn sort_popup_entries_direct(&mut self, mode: i32, ascending: bool) {
        self.dock_folder_popup_widget.folder_sort_mode = mode;
        self.dock_folder_popup_widget.folder_sort_ascending = ascending;
        folder_sort_rules::stable_sort(
            &mut self.dock_folder_popup_widget.folder_entries,
            mode,
            ascending,
        );
        folder_sort_rules::rewrite_order_keys(
            &self.dock_folder_popup_widget.folder_entries,
            &mut self.dock_folder_popup_widget.item_keys,
        );
        if let Some(container) = self.dock_folder_popup_container.as_mut() {
            container.invalidate_filter_cache();
        }
        self.commit_dock_folder_popup_state_to_source();
    }

    fn dock_folder_popup_sort_submenus(
        &self,
    ) -> (crate::modern_menu::MenuItem, crate::modern_menu::MenuItem, crate::modern_menu::MenuItem)
    {
        let direction_item = |command: u32, label: &str, glyph: &str| {
            menu_row(command, label, true, glyph, IconFont::FluentRegular)
        };
        let mut name = menu_row(
            CONTEXT_WIDGET_SORT_BY_NAME,
            &crate::l10n::tr("app.menu.sort_name"),
            true,
            menu_fluent_glyphs::K_SORT_NAME,
            IconFont::FluentRegular,
        );
        name.children = vec![
            direction_item(
                CONTEXT_WIDGET_SORT_BY_NAME,
                &crate::l10n::tr("app.menu.sort_asc"),
                menu_fluent_glyphs::K_SORT_NAME_ASCENDING,
            ),
            direction_item(
                CONTEXT_WIDGET_SORT_BY_NAME_DESC,
                &crate::l10n::tr("app.menu.sort_desc"),
                menu_fluent_glyphs::K_SORT_NAME_DESCENDING,
            ),
        ];
        let mut kind = menu_row(
            CONTEXT_WIDGET_SORT_BY_TYPE,
            &crate::l10n::tr("app.menu.sort_type"),
            true,
            menu_fluent_glyphs::K_SORT_TYPE,
            IconFont::FluentRegular,
        );
        kind.children = vec![
            direction_item(
                CONTEXT_WIDGET_SORT_BY_TYPE,
                &crate::l10n::tr("app.menu.sort_asc"),
                menu_fluent_glyphs::K_SORT_TYPE_ASCENDING,
            ),
            direction_item(
                CONTEXT_WIDGET_SORT_BY_TYPE_DESC,
                &crate::l10n::tr("app.menu.sort_desc"),
                menu_fluent_glyphs::K_SORT_TYPE_DESCENDING,
            ),
        ];
        let mut date = menu_row(
            CONTEXT_WIDGET_SORT_BY_DATE,
            &crate::l10n::tr("app.interact.sort_date"),
            true,
            menu_fluent_glyphs::K_SORT_DATE,
            IconFont::FluentRegular,
        );
        date.children = vec![
            direction_item(
                CONTEXT_WIDGET_SORT_BY_DATE,
                &crate::l10n::tr("app.menu.sort_asc"),
                menu_fluent_glyphs::K_SORT_DATE_ASCENDING,
            ),
            direction_item(
                CONTEXT_WIDGET_SORT_BY_DATE_DESC,
                &crate::l10n::tr("app.menu.sort_desc"),
                menu_fluent_glyphs::K_SORT_DATE_DESCENDING,
            ),
        ];
        (name, kind, date)
    }

    fn mark_dock_folder_popup_sort_checked(
        &self,
        submenus: &mut [&mut crate::modern_menu::MenuItem; 3],
    ) {
        let mode =
            folder_sort_rules::normalize_mode(self.dock_folder_popup_widget.folder_sort_mode);
        let ascending = self.dock_folder_popup_widget.folder_sort_ascending;
        let checked_command = match mode {
            folder_sort_rules::NAME => Some(if ascending {
                CONTEXT_WIDGET_SORT_BY_NAME
            } else {
                CONTEXT_WIDGET_SORT_BY_NAME_DESC
            }),
            folder_sort_rules::TYPE => Some(if ascending {
                CONTEXT_WIDGET_SORT_BY_TYPE
            } else {
                CONTEXT_WIDGET_SORT_BY_TYPE_DESC
            }),
            folder_sort_rules::MODIFIED => Some(if ascending {
                CONTEXT_WIDGET_SORT_BY_DATE
            } else {
                CONTEXT_WIDGET_SORT_BY_DATE_DESC
            }),
            _ => None,
        };
        if let Some(command) = checked_command {
            for submenu in submenus.iter_mut() {
                for child in &mut submenu.children {
                    if child.command == command {
                        child.checked = true;
                    }
                }
            }
        }
    }

    /// Legacy `ShowDockFolderPopupSortMenu`.
    pub(crate) fn show_dock_folder_popup_sort_menu(&mut self, screen_point: POINT) {
        if !self.dock_folder_popup_open {
            return;
        }
        self.prepare_menu_appearance(screen_point);
        let (mut name, mut kind, mut date) = self.dock_folder_popup_sort_submenus();
        self.mark_dock_folder_popup_sort_checked(&mut [&mut name, &mut kind, &mut date]);
        let items = vec![name, kind, date];
        let command = self.show_app_menu(&items, screen_point).command;
        self.restore_desktop_window_layer();
        match command {
            CONTEXT_WIDGET_SORT_BY_NAME => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::NAME, true)
            }
            CONTEXT_WIDGET_SORT_BY_NAME_DESC => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::NAME, false)
            }
            CONTEXT_WIDGET_SORT_BY_TYPE => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::TYPE, true)
            }
            CONTEXT_WIDGET_SORT_BY_TYPE_DESC => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::TYPE, false)
            }
            CONTEXT_WIDGET_SORT_BY_DATE => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::MODIFIED, true)
            }
            CONTEXT_WIDGET_SORT_BY_DATE_DESC => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::MODIFIED, false)
            }
            _ => {}
        }
        // SAFETY: returns focus to the desktop interaction window.
        unsafe { self.restore_interaction_input_focus() };
    }

    /// Legacy `ShowDockFolderPopupContextMenu`.
    pub(crate) fn show_dock_folder_popup_context_menu(
        &mut self,
        screen_point: POINT,
        member_index: Option<usize>,
    ) {
        if !self.dock_folder_popup_open {
            return;
        }
        self.prepare_menu_appearance(screen_point);

        let item_menu = member_index
            .is_some_and(|index| index < self.dock_folder_popup_widget.folder_entries.len());
        let selected_paths = self.get_dock_folder_popup_selected_paths();
        let single_selection = selected_paths.len() == 1;
        let has_selection = !selected_paths.is_empty();
        let can_run_as_administrator = single_selection
            && selected_paths
                .first()
                .is_some_and(|path| is_administrator_runnable_path(path));
        let source_folder_path = self.dock_folder_popup_widget.source_folder_path.clone();
        let available = self.dock_folder_popup_available;

        let mut items = Vec::new();
        if item_menu {
            items.push(menu_row(
                CONTEXT_OPEN_COMMAND,
                &crate::l10n::tr("app.menu.open"),
                has_selection,
                GLYPH_OPEN,
                IconFont::FluentRegular,
            ));
            items.push(menu_row(
                CONTEXT_COPY_PATH_COMMAND,
                &crate::l10n::tr("app.menu.copy_path"),
                has_selection,
                menu_fluent_glyphs::K_COPY,
                IconFont::FluentRegular,
            ));
            items.push(menu_row(
                CONTEXT_REVEAL_LOCATION_COMMAND,
                &crate::l10n::tr("app.menu.open_file_location"),
                single_selection
                    && selected_paths
                        .first()
                        .is_some_and(|path| crate::item_location::can_reveal(path)),
                GLYPH_FOLDER_OPEN,
                IconFont::FluentRegular,
            ));
            items.push(menu_separator());
            items.push(menu_row(
                CONTEXT_RUN_AS_ADMINISTRATOR_COMMAND,
                &crate::l10n::tr("app.menu.run_as_administrator"),
                can_run_as_administrator,
                menu_fluent_glyphs::K_SHIELD,
                IconFont::FluentRegular,
            ));
            items.push(menu_row(
                CONTEXT_PROPERTIES_COMMAND,
                &crate::l10n::tr("app.menu.properties"),
                single_selection,
                menu_fluent_glyphs::K_INFO,
                IconFont::FluentRegular,
            ));
            items.push(menu_separator());
            items.push(with_quick_action(
                menu_row(
                    CONTEXT_RENAME_COMMAND,
                    &crate::l10n::tr("app.menu.rename"),
                    single_selection,
                    GLYPH_RENAME,
                    IconFont::FluentRegular,
                ),
                MenuQuickIcon::Rename,
            ));
            items.push(menu_separator());
            items.push(with_quick_action(
                menu_row(
                    CONTEXT_CUT_COMMAND,
                    &crate::l10n::tr("app.menu.cut"),
                    has_selection,
                    GLYPH_CUT,
                    IconFont::FluentRegular,
                ),
                MenuQuickIcon::Cut,
            ));
            items.push(with_quick_action(
                menu_row(
                    CONTEXT_COPY_COMMAND,
                    &crate::l10n::tr("app.menu.copy"),
                    has_selection,
                    GLYPH_COPY,
                    IconFont::FluentRegular,
                ),
                MenuQuickIcon::Copy,
            ));
            items.push(with_quick_action(
                menu_row(
                    CONTEXT_DELETE_COMMAND,
                    &crate::l10n::tr("app.settings.delete"),
                    has_selection,
                    GLYPH_DELETE,
                    IconFont::FluentRegular,
                ),
                MenuQuickIcon::Delete,
            ));
            items.push(menu_separator());
            items.push(menu_row(
                CONTEXT_MORE_COMMAND,
                &crate::l10n::tr("app.menu.more_options"),
                single_selection,
                menu_fluent_glyphs::K_MORE_OPTIONS,
                IconFont::FluentRegular,
            ));
        } else {
            let can_paste = available && self.has_pasteable_file_clipboard_data();
            let mut paste = menu_row(
                CONTEXT_PASTE_COMMAND,
                &crate::l10n::tr("app.menu.paste"),
                can_paste,
                GLYPH_PASTE,
                IconFont::FluentRegular,
            );
            paste.quick_action = true;
            items.push(paste);
            let mut new_row = menu_row(
                CONTEXT_NEW_MENU,
                &crate::l10n::tr("app.menu.new"),
                available,
                menu_fluent_glyphs::K_NEW_ITEM,
                IconFont::FluentRegular,
            );
            new_row.quick_action = true;
            items.push(new_row);
            items.push(menu_row(
                CONTEXT_MORE_COMMAND,
                &crate::l10n::tr("app.menu.more_options"),
                available,
                menu_fluent_glyphs::K_MORE_OPTIONS,
                IconFont::FluentRegular,
            ));
            items.push(menu_separator());
            let (name, kind, date) = self.dock_folder_popup_sort_submenus();
            let mut sort_menu = menu_row(
                0,
                &crate::l10n::tr("app.menu.sort_by"),
                true,
                menu_fluent_glyphs::K_SORT,
                IconFont::FluentRegular,
            );
            sort_menu.children = vec![name, kind, date];
            items.push(sort_menu);
        }

        let command = self.show_app_menu(&items, screen_point).command;
        let mut inline_editor_started = false;
        match command {
            CONTEXT_OPEN_COMMAND => {
                let operation = wide_z("open");
                for path in &selected_paths {
                    let path_wide = wide_z(path);
                    // SAFETY: both strings are NUL-terminated.
                    unsafe {
                        ShellExecuteW(
                            Some(self.hwnd),
                            windows::core::PCWSTR(operation.as_ptr()),
                            windows::core::PCWSTR(path_wide.as_ptr()),
                            windows::core::PCWSTR::null(),
                            windows::core::PCWSTR::null(),
                            SW_SHOWNORMAL,
                        );
                    }
                }
            }
            CONTEXT_REVEAL_LOCATION_COMMAND => {
                if single_selection {
                    if let Some(path) = selected_paths.first() {
                        let _ = crate::item_location::reveal(self.hwnd, path);
                    }
                }
            }
            CONTEXT_COPY_PATH_COMMAND => {
                copy_paths_to_clipboard(self.shell_dialog_owner_hwnd(), &selected_paths);
            }
            CONTEXT_RUN_AS_ADMINISTRATOR_COMMAND => {
                if can_run_as_administrator {
                    if let Some(path) = selected_paths.first() {
                        run_path_as_administrator(self.shell_dialog_owner_hwnd(), path);
                    }
                }
            }
            CONTEXT_PROPERTIES_COMMAND => {
                if single_selection {
                    if let Some(path) = selected_paths.first() {
                        show_path_properties(self.shell_dialog_owner_hwnd(), path);
                    }
                }
            }
            CONTEXT_RENAME_COMMAND => {
                if single_selection {
                    if let Some(index) = self
                        .dock_folder_popup_widget
                        .folder_entries
                        .iter()
                        .position(|entry| entry.selected)
                    {
                        self.begin_rename_dock_folder_popup_entry(index);
                        inline_editor_started = !self.rename_edit.is_invalid();
                    }
                }
            }
            CONTEXT_CUT_COMMAND => {
                self.copy_cut_selected_folder_entries(true);
            }
            CONTEXT_COPY_COMMAND => {
                self.copy_cut_selected_folder_entries(false);
            }
            CONTEXT_DELETE_COMMAND => {
                self.delete_selected_folder_entries(false);
            }
            CONTEXT_MORE_COMMAND => {
                if item_menu && single_selection {
                    if let Some(path) = selected_paths.first() {
                        self.show_shell_item_context_menu_for_path(path, screen_point);
                    }
                } else {
                    self.show_shell_context_menu_for_path(&source_folder_path, screen_point);
                    self.refresh_dock_folder_popup();
                }
            }
            CONTEXT_PASTE_COMMAND => {
                self.paste_clipboard_to_folder_path(&source_folder_path);
            }
            CONTEXT_NEW_MENU => {
                self.show_new_menu_and_invoke(screen_point, &source_folder_path);
                for index in 0..self.widgets.len() {
                    if self.widgets[index].widget_type == DesktopWidgetType::FolderMapping {
                        self.refresh_folder_mapping_widget(index);
                    }
                }
                self.refresh_dock_folder_popup();
            }
            CONTEXT_WIDGET_SORT_BY_NAME => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::NAME, true)
            }
            CONTEXT_WIDGET_SORT_BY_NAME_DESC => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::NAME, false)
            }
            CONTEXT_WIDGET_SORT_BY_TYPE => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::TYPE, true)
            }
            CONTEXT_WIDGET_SORT_BY_TYPE_DESC => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::TYPE, false)
            }
            CONTEXT_WIDGET_SORT_BY_DATE => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::MODIFIED, true)
            }
            CONTEXT_WIDGET_SORT_BY_DATE_DESC => {
                self.sort_dock_folder_popup_contents(folder_sort_rules::MODIFIED, false)
            }
            _ => {}
        }
        self.restore_desktop_window_layer();
        if crate::right_click_contract::should_restore_interaction_focus_after_menu(
            inline_editor_started,
        ) {
            // SAFETY: restores focus to the app-owned input proxy.
            unsafe { self.restore_interaction_input_focus() };
        }
    }

    /// Legacy `ClearDockFolderPopupDragSourceSnapshot`.
    pub(crate) fn clear_dock_folder_popup_drag_source_snapshot(&mut self) {
        self.dock_folder_popup_drag_source_items.clear();
        self.dock_folder_popup_drag_source_container = None;
        *self.dock_folder_popup_drag_source_widget = DesktopWidget::new();
    }

    /// Clears the Dock folder popup state during `FinalizeCloseCollectionPopup`.
    pub(crate) fn reset_dock_folder_popup_state(&mut self) {
        self.dock_folder_popup_open = false;
        self.dock_folder_popup_available = false;
        self.dock_folder_popup_source_id.clear();
        self.dock_folder_popup_mapping_widget_id.clear();
        self.dock_folder_popup_container = None;
        self.dock_folder_popup_container_ptr = crate::app::app_host::null_container_ptr();
        self.dock_folder_popup_drag_items.clear();
        self.dock_folder_popup_marquee_initial_selection.clear();
        self.dock_folder_popup_widget.folder_entries.clear();
        self.marquee_dock_folder_popup = false;
    }
}
