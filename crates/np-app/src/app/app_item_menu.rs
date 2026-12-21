//! Port of the legacy `src/app/app_item_menu.cpp`.

use windows::Win32::Foundation::{POINT, RECT};

use crate::app::app_context_commands::{
    copy_paths_to_clipboard, desktop_item_path, is_administrator_runnable_path, menu_row,
    menu_separator, run_path_as_administrator, show_path_properties, CONTEXT_COPY_COMMAND,
    CONTEXT_COPY_PATH_COMMAND, CONTEXT_CUT_COMMAND, CONTEXT_DELETE_COMMAND,
    CONTEXT_DOCK_CLOSE_APPLICATION, CONTEXT_DOCK_REMOVE_FREQUENT_ITEM, CONTEXT_MORE_COMMAND,
    CONTEXT_OPEN_COMMAND, CONTEXT_PROPERTIES_COMMAND, CONTEXT_RENAME_COMMAND,
    CONTEXT_REVEAL_LOCATION_COMMAND, CONTEXT_RUN_AS_ADMINISTRATOR_COMMAND,
};
use crate::app::desktop_app::DesktopApp;
use crate::core::item::ItemRenderHost;
use crate::menu_fluent_glyphs;
use crate::menu_quick_icon::MenuQuickIcon;
use crate::modern_menu::{self, Appearance, IconFont, MenuItem, MenuOptions, MenuResult};
use crate::utils::to_upper_invariant;

const GLYPH_OPEN: &str = "\u{F582}";
const GLYPH_FOLDER_OPEN: &str = "\u{F42E}";
const GLYPH_RENAME: &str = "\u{F669}";
const GLYPH_CUT: &str = "\u{F33A}";
const GLYPH_COPY: &str = "\u{F32B}";
const GLYPH_DELETE: &str = "\u{F34C}";
const GLYPH_DISMISS: &str = "\u{F369}";
const GLYPH_TRASH: &str = "\u{F34C}";
const GLYPH_CLOSE: &str = "\u{F369}";

impl DesktopApp {
    /// Legacy `PrepareMenuIconsForPoint`.
    pub(crate) fn prepare_menu_appearance(&mut self, screen_point: POINT) {
        self.menu_dpi =
            crate::app::app_context_commands::menu_dpi_for_point(screen_point, self.hwnd);
        let appearance = ItemRenderHost::resolved_personalization(self);
        self.menu_appearance_style = appearance.context_menu_style.clamp(0, 4);
        self.menu_light_theme = match self.menu_appearance_style {
            1 | 3 => true,
            2 | 4 => false,
            _ => {
                // Keep the tray/context menus in the same polarity as the
                // docked Shell Bar when it is active.
                if self.island.settings.enabled && !self.island.hwnd.0.is_null() {
                    self.island.tokens.light
                } else {
                    crate::app::app_context_commands::is_windows_app_light_theme_enabled()
                }
            }
        };
    }

    /// Legacy `ConfigureModernMenuEventPump`.
    pub(crate) fn configure_modern_menu_event_pump(&self, options: &mut MenuOptions) {
        options.event_pump.scheduled_work_handle = self.scheduler.wait_handle();
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        options.event_pump.dispatch_scheduled_work = Some(Box::new(move || {
            // SAFETY: the app outlives the modal menu loop and the pump runs
            // on the same UI thread.
            unsafe {
                (*app_ptr).scheduler.dispatch_due();
            }
        }));
        options.event_pump.flush_presentation = Some(Box::new(move || {
            // SAFETY: same live-app invariant as above.
            unsafe {
                let _ = (*app_ptr).flush_pending_composition_commit();
            }
        }));
    }

    /// Legacy `ShowModernMenu` for the Rust-owned menu item model.
    pub(crate) fn show_app_menu(&mut self, items: &[MenuItem], screen_point: POINT) -> MenuResult {
        let mut options = MenuOptions {
            owner: self.hwnd,
            anchor: screen_point,
            dpi: self.menu_dpi,
            light_theme: self.menu_light_theme,
            appearance: Appearance::from_index(
                usize::try_from(self.menu_appearance_style).unwrap_or(0),
            ),
            ..Default::default()
        };
        self.configure_modern_menu_event_pump(&mut options);
        modern_menu::show(items, options)
    }

    /// Legacy `ShowItemContextMenu`.
    #[allow(clippy::too_many_arguments, clippy::vec_init_then_push)]
    pub(crate) fn show_item_context_menu(
        &mut self,
        screen_point: POINT,
        item_index: i32,
        dock_frequent_item: bool,
        dock_rename_anchor: Option<RECT>,
        _dock_mapping_entry_index: Option<usize>,
        dock_application_item: bool,
    ) {
        if item_index < 0 || item_index as usize >= self.items.len() {
            return;
        }
        self.prepare_menu_appearance(screen_point);

        let selected_count = self.items.iter().filter(|item| item.selected).count();
        let mut selected_file_paths: Vec<String> = Vec::new();
        for item in &self.items {
            if !item.selected {
                continue;
            }
            if let Some(path) = desktop_item_path(item) {
                selected_file_paths.push(path);
            }
        }

        let mut can_file = self.items[item_index as usize]
            .desktop_icon_clsid
            .is_empty();
        let mut item_path = String::new();
        if can_file {
            match desktop_item_path(&self.items[item_index as usize]) {
                Some(path) => item_path = path,
                None => can_file = false,
            }
        }
        let can_reveal =
            selected_count == 1 && can_file && crate::item_location::can_reveal(&item_path);
        let can_copy_path = selected_count > 0 && selected_file_paths.len() == selected_count;
        let can_run_as_administrator =
            selected_count == 1 && is_administrator_runnable_path(&item_path);
        let can_show_properties = selected_count == 1 && can_file && !item_path.is_empty();
        let can_close_dock_application = dock_application_item
            && self.get_dock_window_visual_state(item_index as usize)
                != crate::app::desktop_app::DockWindowVisualState::Closed;

        let mut items: Vec<MenuItem> = Vec::new();
        items.push(menu_row(
            CONTEXT_OPEN_COMMAND,
            &crate::l10n::tr("app.menu.open"),
            selected_count == 1,
            GLYPH_OPEN,
            IconFont::FluentRegular,
        ));
        items.push(menu_row(
            CONTEXT_COPY_PATH_COMMAND,
            &crate::l10n::tr("app.menu.copy_path"),
            can_copy_path,
            menu_fluent_glyphs::K_COPY,
            IconFont::FluentRegular,
        ));
        items.push(menu_row(
            CONTEXT_REVEAL_LOCATION_COMMAND,
            &crate::l10n::tr("app.menu.open_file_location"),
            can_reveal,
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
            can_show_properties,
            menu_fluent_glyphs::K_INFO,
            IconFont::FluentRegular,
        ));
        items.push(menu_separator());
        items.push(menu_row(
            CONTEXT_RENAME_COMMAND,
            &crate::l10n::tr("app.menu.rename"),
            selected_count == 1 && can_file,
            GLYPH_RENAME,
            IconFont::FluentRegular,
        ));
        items.push(menu_separator());
        items.push(menu_row(
            CONTEXT_CUT_COMMAND,
            &crate::l10n::tr("app.menu.cut"),
            can_file,
            GLYPH_CUT,
            IconFont::FluentRegular,
        ));
        items.push(menu_row(
            CONTEXT_COPY_COMMAND,
            &crate::l10n::tr("app.menu.copy"),
            can_file,
            GLYPH_COPY,
            IconFont::FluentRegular,
        ));
        items.push(menu_row(
            CONTEXT_DELETE_COMMAND,
            &crate::l10n::tr("app.settings.delete"),
            can_file,
            GLYPH_DELETE,
            IconFont::FluentRegular,
        ));
        items.push(menu_separator());
        items.push(menu_row(
            CONTEXT_MORE_COMMAND,
            &crate::l10n::tr("app.menu.more_options"),
            true,
            menu_fluent_glyphs::K_MORE_OPTIONS,
            IconFont::FluentRegular,
        ));
        if dock_frequent_item {
            items.push(menu_separator());
            items.push(menu_row(
                CONTEXT_DOCK_REMOVE_FREQUENT_ITEM,
                &crate::l10n::tr("app.dock.remove_frequent"),
                true,
                GLYPH_TRASH,
                IconFont::FluentRegular,
            ));
        }
        if can_close_dock_application {
            items.push(menu_separator());
            items.push(menu_row(
                CONTEXT_DOCK_CLOSE_APPLICATION,
                &crate::l10n::tr("app.dock.close_application"),
                true,
                GLYPH_CLOSE,
                IconFont::FluentRegular,
            ));
        }

        // Quick actions.
        for item in &mut items {
            match item.command {
                CONTEXT_RENAME_COMMAND => {
                    item.quick_action = true;
                    item.quick_icon = MenuQuickIcon::Rename;
                }
                CONTEXT_CUT_COMMAND => {
                    item.quick_action = true;
                    item.quick_icon = MenuQuickIcon::Cut;
                }
                CONTEXT_COPY_COMMAND => {
                    item.quick_action = true;
                    item.quick_icon = MenuQuickIcon::Copy;
                }
                CONTEXT_DELETE_COMMAND => {
                    item.quick_action = true;
                    item.quick_icon = MenuQuickIcon::Delete;
                }
                CONTEXT_MORE_COMMAND => {
                    item.quick_icon = MenuQuickIcon::Open;
                }
                _ => {}
            }
        }

        let result = self.show_app_menu(&items, screen_point);
        let command = result.command;
        let mut inline_editor_started = false;

        match command {
            CONTEXT_OPEN_COMMAND => {
                let selected: Vec<usize> = self
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.selected)
                    .map(|(index, _)| index)
                    .collect();
                for index in selected {
                    self.launch_desktop_item(index, true);
                }
            }
            CONTEXT_REVEAL_LOCATION_COMMAND => {
                crate::item_location::reveal(self.hwnd, &item_path);
            }
            CONTEXT_COPY_PATH_COMMAND => {
                copy_paths_to_clipboard(self.shell_dialog_owner_hwnd(), &selected_file_paths);
            }
            CONTEXT_RUN_AS_ADMINISTRATOR_COMMAND => {
                if can_run_as_administrator {
                    run_path_as_administrator(self.shell_dialog_owner_hwnd(), &item_path);
                }
            }
            CONTEXT_PROPERTIES_COMMAND => {
                if can_show_properties {
                    show_path_properties(self.shell_dialog_owner_hwnd(), &item_path);
                }
            }
            CONTEXT_RENAME_COMMAND => {
                self.begin_rename_selected(dock_rename_anchor);
                inline_editor_started = !self.rename_edit.is_invalid();
            }
            CONTEXT_CUT_COMMAND | CONTEXT_COPY_COMMAND => {
                self.copy_cut_selected_desktop_items(matches!(
                    command,
                    crate::app::app_context_commands::CONTEXT_CUT_COMMAND
                ));
            }
            CONTEXT_DELETE_COMMAND => {
                self.queue_selected_desktop_delete(item_index);
            }
            CONTEXT_MORE_COMMAND => {
                self.show_shell_context_menu(screen_point, item_index, None, None);
            }
            CONTEXT_DOCK_REMOVE_FREQUENT_ITEM => {
                let item = &self.items[item_index as usize];
                let key = to_upper_invariant(if item.layout_key.is_empty() {
                    &item.parsing_name
                } else {
                    &item.layout_key
                });
                if !key.is_empty() && self.dock_usage_stats.remove(&key).is_some() {
                    self.save_dock_usage_stats();
                    self.invalidate_dock_containers();
                    self.invalidate_drag_static_scene();
                }
                self.clear_selection();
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
            CONTEXT_DOCK_CLOSE_APPLICATION => {
                let identity = self.resolve_dock_app_identity(item_index as usize);
                self.close_dock_application_windows(&identity);
            }
            _ => {}
        }
        self.restore_desktop_window_layer();
        if crate::right_click_contract::should_restore_interaction_focus_after_menu(
            inline_editor_started,
        ) {
            // SAFETY: restores focus to the app-owned input proxy.
            unsafe { self.focus_desktop_input_window() };
        }
    }
}
