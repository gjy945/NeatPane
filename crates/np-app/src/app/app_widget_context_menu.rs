//! Port of the legacy `app_widget_context_menu.cpp` module: the widget
//! editor host, group-tab rename menus and the generic widget context menu.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::Shell::{SHGetSpecialFolderPathW, CSIDL_DESKTOPDIRECTORY};
use windows::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION;

use crate::app::app_context_commands::{
    menu_row, menu_separator, CONTEXT_LUA_WIDGET_MENU_FIRST, CONTEXT_LUA_WIDGET_MENU_LAST,
    CONTEXT_MORE_COMMAND, CONTEXT_NEW_MENU, CONTEXT_PASTE_COMMAND, CONTEXT_WIDGET_COPY_STYLE_FIRST,
    CONTEXT_WIDGET_COPY_STYLE_LAST, CONTEXT_WIDGET_DELETE, CONTEXT_WIDGET_EDIT,
    CONTEXT_WIDGET_KEEP_WHEN_HIDDEN_OFF, CONTEXT_WIDGET_KEEP_WHEN_HIDDEN_ON,
    CONTEXT_WIDGET_MANUAL_COLLECT, CONTEXT_WIDGET_OPEN, CONTEXT_WIDGET_OPEN_FOLDER,
    CONTEXT_WIDGET_PRIVACY_MODE_OFF, CONTEXT_WIDGET_PRIVACY_MODE_ON, CONTEXT_WIDGET_RENAME,
    CONTEXT_WIDGET_SHOW_ON_HOVER_OFF, CONTEXT_WIDGET_SHOW_ON_HOVER_ON, CONTEXT_WIDGET_SORT_BY_DATE,
    CONTEXT_WIDGET_SORT_BY_DATE_DESC, CONTEXT_WIDGET_SORT_BY_NAME,
    CONTEXT_WIDGET_SORT_BY_NAME_DESC, CONTEXT_WIDGET_SORT_BY_TYPE,
    CONTEXT_WIDGET_SORT_BY_TYPE_DESC, CONTEXT_WIDGET_STYLE_CUSTOMIZE,
    CONTEXT_WIDGET_STYLE_FOLLOW_GLOBAL, CONTEXT_WIDGET_STYLE_PRESET_FIRST,
    CONTEXT_WIDGET_STYLE_PRESET_LAST, CONTEXT_WIDGET_TOGGLE_AUTO_COLLECT,
    CONTEXT_WIDGET_TOGGLE_COLLECTION_MODE, CONTEXT_WIDGET_TOGGLE_DATE_GROUP,
    CONTEXT_WIDGET_TOGGLE_FILE_CATEGORIES, CONTEXT_WIDGET_TOGGLE_ITEM_TITLES,
    CONTEXT_WIDGET_TOGGLE_LIST_MODE, CONTEXT_WIDGET_TOGGLE_SEARCH_BOX, CONTEXT_WIDGET_TOGGLE_TITLE,
};
use crate::app::desktop_app::DesktopApp;
use crate::menu_fluent_glyphs;
use crate::modern_menu::{self, Appearance, IconFont, MenuItem, MenuOptions};
use crate::personalization::{
    WidgetStyle, APPEARANCE_PRESET_ACRYLIC_DARK, APPEARANCE_PRESET_ACRYLIC_LIGHT,
    APPEARANCE_PRESET_DARK, APPEARANCE_PRESET_GLASS_DARK, APPEARANCE_PRESET_GLASS_LIGHT,
    APPEARANCE_PRESET_LIGHT, APPEARANCE_PRESET_TRANSPARENT,
};
use crate::types::DesktopWidgetType;
use crate::widgets::widget_base::WidgetInstance;

const GLYPH_OPEN: &str = "\u{F582}";
const GLYPH_FOLDER_OPEN: &str = "\u{F42E}";
const GLYPH_SEARCH: &str = "\u{F68F}";
const GLYPH_RENAME: &str = "\u{F0A39}";
const GLYPH_PASTE: &str = "\u{F2D5}";
const GLYPH_DELETE: &str = "\u{F34C}";
const GLYPH_EDIT: &str = "\u{F6A9}";
const GLYPH_HOVER: &str = "\u{E5F2}";
const GLYPH_KEEP: &str = "\u{F359}";
const GLYPH_PRIVACY_ON: &str = "\u{E78F}";
const GLYPH_PRIVACY_OFF: &str = "\u{E795}";

/// Ordered presets offered by the widget 「外观样式」 submenu.
const STYLE_PRESET_MENU: [(i32, &str); 7] = [
    (APPEARANCE_PRESET_DARK, "app.settings.dark"),
    (APPEARANCE_PRESET_LIGHT, "app.settings.light"),
    (
        APPEARANCE_PRESET_TRANSPARENT,
        "app.interact.style_transparent",
    ),
    (APPEARANCE_PRESET_GLASS_DARK, "app.settings.dark_glass"),
    (APPEARANCE_PRESET_GLASS_LIGHT, "app.settings.light_glass"),
    (APPEARANCE_PRESET_ACRYLIC_DARK, "app.settings.dark_acrylic"),
    (
        APPEARANCE_PRESET_ACRYLIC_LIGHT,
        "app.settings.light_acrylic",
    ),
];

/// Legacy `statusLabel`: title, tab, status.
fn status_label(title: &str, status: &str) -> String {
    format!("{title}\t{status}")
}

/// Legacy `visibilityLabel`.
fn visibility_label(title: &str, visible: bool) -> String {
    status_label(
        title,
        &crate::l10n::tr(if visible {
            "app.interact.shown"
        } else {
            "app.interact.hidden"
        }),
    )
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

impl DesktopApp {
    /// Legacy `ShowWidgetEditorHost`: opens the settings window on the
    /// widget editor page for a Lua component.
    pub(crate) fn show_widget_editor_host(&mut self, widget_index: usize) {
        let Some(widget) = self.widgets.get(widget_index) else {
            return;
        };
        if widget.widget_type != DesktopWidgetType::LuaScript {
            return;
        }
        let widget_id = widget.id.clone();
        let package_id = widget.package_id.clone();
        let name = widget.title.clone();
        if let Some(engine) = self.widget_engine.as_mut() {
            engine.ensure_widget_loaded(&widget_id, &package_id);
        }
        self.show_settings_window();
        let payload = format!(
            "{{\"id\":\"{}\",\"packageId\":\"{}\",\"name\":\"{}\"}}",
            crate::utils::json_escape_utf8(&widget_id),
            crate::utils::json_escape_utf8(&package_id),
            crate::utils::json_escape_utf8(&name),
        );
        crate::settings_slint::post_event_to_ui("widgets.editorOpen", &payload);
    }

    /// Legacy `ShowCollectionGroupTabContextMenu`.
    pub(crate) fn show_collection_group_tab_context_menu(
        &mut self,
        screen_point: POINT,
        group_index: usize,
        collection_id: &str,
    ) {
        if group_index >= self.widgets.len()
            || self.widgets[group_index].widget_type != DesktopWidgetType::CollectionGroup
        {
            return;
        }
        let Some(child_index) = self.find_widget_index_by_id(collection_id) else {
            return;
        };
        if self.widgets[child_index].widget_type != DesktopWidgetType::Collection
            || !self.widgets[group_index]
                .child_widget_ids
                .iter()
                .any(|child_id| child_id == collection_id)
        {
            return;
        }

        self.prepare_menu_appearance(screen_point);
        let items = vec![menu_row(
            CONTEXT_WIDGET_RENAME,
            &crate::l10n::tr("app.menu.rename"),
            true,
            GLYPH_RENAME,
            IconFont::FluentRegular,
        )];
        let command = self.show_app_menu(&items, screen_point).command;
        self.restore_desktop_window_layer();

        if command == CONTEXT_WIDGET_RENAME {
            self.clear_selection();
            self.widgets[child_index].selected = true;
            self.keyboard_nav_inside_widget = true;
            self.keyboard_nav_widget_index = group_index;
            let member_index = self.widgets[group_index]
                .child_widget_ids
                .iter()
                .position(|child_id| child_id == collection_id)
                .unwrap_or(0);
            self.keyboard_nav_member_index = i32::try_from(member_index).unwrap_or(i32::MAX);
            self.keyboard_nav_collection_group_tabs = true;
            self.begin_rename_selected(None);
        } else {
            // SAFETY: restores focus to the app-owned input proxy.
            unsafe { self.restore_interaction_input_focus() };
        }
    }

    /// Legacy `ShowFileGroupSourceTabContextMenu`.
    pub(crate) fn show_file_group_source_tab_context_menu(
        &mut self,
        screen_point: POINT,
        group_index: usize,
        child_id: &str,
    ) {
        if group_index >= self.widgets.len()
            || self.widgets[group_index].widget_type != DesktopWidgetType::FileGroup
        {
            return;
        }
        let Some(child_index) = self.find_widget_index_by_id(child_id) else {
            return;
        };
        if !matches!(
            self.widgets[child_index].widget_type,
            DesktopWidgetType::FileCategories | DesktopWidgetType::FolderMapping
        ) || !self.widgets[group_index]
            .child_widget_ids
            .iter()
            .any(|id| id == child_id)
        {
            return;
        }

        self.prepare_menu_appearance(screen_point);
        let items = vec![menu_row(
            CONTEXT_WIDGET_RENAME,
            &crate::l10n::tr("app.menu.rename"),
            true,
            GLYPH_RENAME,
            IconFont::FluentRegular,
        )];
        let command = self.show_app_menu(&items, screen_point).command;
        self.restore_desktop_window_layer();

        if command == CONTEXT_WIDGET_RENAME {
            self.clear_selection();
            self.widgets[child_index].selected = true;
            self.keyboard_nav_inside_widget = true;
            self.keyboard_nav_widget_index = group_index;
            let member_index = self.widgets[group_index]
                .child_widget_ids
                .iter()
                .position(|id| id == child_id)
                .unwrap_or(0);
            self.keyboard_nav_member_index = i32::try_from(member_index).unwrap_or(i32::MAX);
            self.keyboard_nav_collection_group_tabs = true;
            self.begin_rename_selected(None);
        } else {
            // SAFETY: restores focus to the app-owned input proxy.
            unsafe { self.restore_interaction_input_focus() };
        }
    }

    /// Legacy `ShowWidgetContextMenu`.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn show_widget_context_menu(
        &mut self,
        screen_point: POINT,
        widget_index: usize,
        dock_rename_anchor: Option<RECT>,
    ) {
        if widget_index >= self.widgets.len() {
            return;
        }
        self.prepare_menu_appearance(screen_point);

        // Script-provided rows are computed once and reused by the command
        // half (legacy `GetContextMenu` before `ShowModernMenu`).
        let lua_menu_items =
            if self.widgets[widget_index].widget_type == DesktopWidgetType::LuaScript {
                let widget_id = self.widgets[widget_index].id.clone();
                let package_id = self.widgets[widget_index].package_id.clone();
                match self.widget_engine.as_mut() {
                    Some(engine) => {
                        engine.ensure_widget_loaded(&widget_id, &package_id);
                        engine.get_context_menu(&widget_id)
                    }
                    None => Vec::new(),
                }
            } else {
                Vec::new()
            };

        let widget = &self.widgets[widget_index];
        let mut effective_source_index = widget_index;
        if widget.widget_type == DesktopWidgetType::FileGroup {
            if let Some(source_index) = self.find_widget_index_by_id(&widget.active_category_id) {
                effective_source_index = source_index;
            }
        }
        let effective_source_type = self
            .widgets
            .get(effective_source_index)
            .map(|source| source.widget_type)
            .unwrap_or(widget.widget_type);

        let display_type_label = status_label(
            &crate::l10n::tr("app.interact.display_type"),
            &crate::l10n::tr(if widget.list_mode {
                "app.interact.list_view_state"
            } else {
                "app.interact.icon_view_state"
            }),
        );
        let category_visibility_label = visibility_label(
            &crate::l10n::tr("app.interact.file_categories"),
            widget.show_file_categories,
        );
        let search_visibility_label = visibility_label(
            &crate::l10n::tr("app.interact.search_box"),
            widget.show_search_box,
        );
        let date_visibility_label = visibility_label(
            &crate::l10n::tr("app.interact.date_header"),
            widget.date_headers,
        );
        let collection_mode_label = status_label(
            &crate::l10n::tr("app.interact.display_mode"),
            &crate::l10n::tr(if widget.scroll_container_mode {
                "app.interact.popup_container"
            } else {
                "app.interact.large_folder"
            }),
        );

        let mut items: Vec<MenuItem> = Vec::new();

        match widget.widget_type {
            DesktopWidgetType::Collection => {
                items.push(menu_row(
                    CONTEXT_WIDGET_OPEN,
                    &crate::l10n::tr("app.interact.open_all"),
                    true,
                    GLYPH_OPEN,
                    IconFont::FluentRegular,
                ));
                let compact_collection =
                    widget.grid_span.columns <= 1 && widget.grid_span.rows <= 1;
                if !compact_collection {
                    items.push(menu_row(
                        CONTEXT_WIDGET_TOGGLE_COLLECTION_MODE,
                        &collection_mode_label,
                        true,
                        menu_fluent_glyphs::K_COLLECTION,
                        IconFont::FluentRegular,
                    ));
                    if widget.scroll_container_mode {
                        items.push(menu_row(
                            CONTEXT_WIDGET_TOGGLE_LIST_MODE,
                            &display_type_label,
                            true,
                            menu_fluent_glyphs::K_CONTENT_LAYOUT,
                            IconFont::FluentRegular,
                        ));
                    }
                }
                let title_label = crate::l10n::tr(if widget.show_title {
                    "app.interact.hide_widget_title"
                } else {
                    "app.interact.show_widget_title"
                });
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_TITLE,
                    &title_label,
                    true,
                    if widget.show_title {
                        menu_fluent_glyphs::K_HIDE_WIDGET_TITLE
                    } else {
                        menu_fluent_glyphs::K_SHOW_WIDGET_TITLE
                    },
                    IconFont::FluentRegular,
                ));
            }
            DesktopWidgetType::CollectionGroup => {
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_LIST_MODE,
                    &display_type_label,
                    true,
                    menu_fluent_glyphs::K_CONTENT_LAYOUT,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_SEARCH_BOX,
                    &search_visibility_label,
                    true,
                    GLYPH_SEARCH,
                    IconFont::FluentRegular,
                ));
            }
            DesktopWidgetType::FileGroup => {
                if effective_source_type == DesktopWidgetType::FileCategories {
                    items.push(menu_row(
                        CONTEXT_PASTE_COMMAND,
                        &crate::l10n::tr("app.menu.paste"),
                        self.has_pasteable_file_clipboard_data(),
                        GLYPH_PASTE,
                        IconFont::FluentRegular,
                    ));
                    items.push(menu_row(
                        CONTEXT_NEW_MENU,
                        &crate::l10n::tr("app.menu.new"),
                        true,
                        menu_fluent_glyphs::K_NEW_ITEM,
                        IconFont::FluentRegular,
                    ));
                    items.push(menu_separator());
                    items.push(menu_row(
                        CONTEXT_WIDGET_MANUAL_COLLECT,
                        &crate::l10n::tr("app.interact.collect_now"),
                        true,
                        menu_fluent_glyphs::K_COLLECT_ITEMS,
                        IconFont::FluentRegular,
                    ));
                    let auto_collect = self
                        .widgets
                        .get(effective_source_index)
                        .is_some_and(|source| source.auto_collect);
                    items.push(menu_row(
                        CONTEXT_WIDGET_TOGGLE_AUTO_COLLECT,
                        &toggle_label(&crate::l10n::tr("app.interact.auto_collect"), auto_collect),
                        true,
                        menu_fluent_glyphs::K_AUTO_COLLECT,
                        IconFont::FluentRegular,
                    ));
                } else if effective_source_type == DesktopWidgetType::FolderMapping {
                    items.push(menu_row(
                        CONTEXT_WIDGET_OPEN_FOLDER,
                        &crate::l10n::tr("app.interact.open_folder"),
                        true,
                        GLYPH_FOLDER_OPEN,
                        IconFont::FluentRegular,
                    ));
                    items.push(menu_row(
                        CONTEXT_PASTE_COMMAND,
                        &crate::l10n::tr("app.menu.paste"),
                        self.has_pasteable_file_clipboard_data(),
                        GLYPH_PASTE,
                        IconFont::FluentRegular,
                    ));
                }
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_LIST_MODE,
                    &display_type_label,
                    true,
                    menu_fluent_glyphs::K_CONTENT_LAYOUT,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_FILE_CATEGORIES,
                    &category_visibility_label,
                    true,
                    menu_fluent_glyphs::K_CATEGORY_BAR,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_SEARCH_BOX,
                    &search_visibility_label,
                    true,
                    GLYPH_SEARCH,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_DATE_GROUP,
                    &date_visibility_label,
                    true,
                    menu_fluent_glyphs::K_DATE_HEADER,
                    IconFont::FluentRegular,
                ));
                if effective_source_type == DesktopWidgetType::FolderMapping {
                    items.push(menu_row(
                        CONTEXT_NEW_MENU,
                        &crate::l10n::tr("app.menu.new"),
                        true,
                        menu_fluent_glyphs::K_NEW_ITEM,
                        IconFont::FluentRegular,
                    ));
                    items.push(menu_row(
                        CONTEXT_MORE_COMMAND,
                        &crate::l10n::tr("app.menu.more_options"),
                        true,
                        menu_fluent_glyphs::K_MORE_OPTIONS,
                        IconFont::FluentRegular,
                    ));
                }
            }
            DesktopWidgetType::FileCategories => {
                items.push(menu_row(
                    CONTEXT_PASTE_COMMAND,
                    &crate::l10n::tr("app.menu.paste"),
                    self.has_pasteable_file_clipboard_data(),
                    GLYPH_PASTE,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_NEW_MENU,
                    &crate::l10n::tr("app.menu.new"),
                    true,
                    menu_fluent_glyphs::K_NEW_ITEM,
                    IconFont::FluentRegular,
                ));
                items.push(menu_separator());
                items.push(menu_row(
                    CONTEXT_WIDGET_MANUAL_COLLECT,
                    &crate::l10n::tr("app.interact.collect_now"),
                    true,
                    menu_fluent_glyphs::K_COLLECT_ITEMS,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_AUTO_COLLECT,
                    &toggle_label(
                        &crate::l10n::tr("app.interact.auto_collect"),
                        widget.auto_collect,
                    ),
                    true,
                    menu_fluent_glyphs::K_AUTO_COLLECT,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_LIST_MODE,
                    &display_type_label,
                    true,
                    menu_fluent_glyphs::K_CONTENT_LAYOUT,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_FILE_CATEGORIES,
                    &category_visibility_label,
                    true,
                    menu_fluent_glyphs::K_CATEGORY_BAR,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_SEARCH_BOX,
                    &search_visibility_label,
                    true,
                    GLYPH_SEARCH,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_DATE_GROUP,
                    &date_visibility_label,
                    true,
                    menu_fluent_glyphs::K_DATE_HEADER,
                    IconFont::FluentRegular,
                ));
            }
            DesktopWidgetType::FolderMapping => {
                items.push(menu_row(
                    CONTEXT_WIDGET_OPEN_FOLDER,
                    &crate::l10n::tr("app.interact.open_folder"),
                    true,
                    GLYPH_FOLDER_OPEN,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_PASTE_COMMAND,
                    &crate::l10n::tr("app.menu.paste"),
                    self.has_pasteable_file_clipboard_data(),
                    GLYPH_PASTE,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_LIST_MODE,
                    &display_type_label,
                    true,
                    menu_fluent_glyphs::K_CONTENT_LAYOUT,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_FILE_CATEGORIES,
                    &category_visibility_label,
                    true,
                    menu_fluent_glyphs::K_CATEGORY_BAR,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_SEARCH_BOX,
                    &search_visibility_label,
                    true,
                    GLYPH_SEARCH,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_WIDGET_TOGGLE_DATE_GROUP,
                    &date_visibility_label,
                    true,
                    menu_fluent_glyphs::K_DATE_HEADER,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_NEW_MENU,
                    &crate::l10n::tr("app.menu.new"),
                    true,
                    menu_fluent_glyphs::K_NEW_ITEM,
                    IconFont::FluentRegular,
                ));
                items.push(menu_row(
                    CONTEXT_MORE_COMMAND,
                    &crate::l10n::tr("app.menu.more_options"),
                    true,
                    menu_fluent_glyphs::K_MORE_OPTIONS,
                    IconFont::FluentRegular,
                ));
            }
            DesktopWidgetType::LuaScript => {
                items.push(menu_row(
                    CONTEXT_WIDGET_EDIT,
                    &crate::l10n::tr("app.interact.detailed_settings"),
                    true,
                    GLYPH_EDIT,
                    IconFont::FluentRegular,
                ));
                for (index, item) in lua_menu_items.iter().enumerate() {
                    let command = CONTEXT_LUA_WIDGET_MENU_FIRST.saturating_add(index as u32);
                    if command > CONTEXT_LUA_WIDGET_MENU_LAST {
                        break;
                    }
                    if item.separator {
                        items.push(menu_separator());
                        continue;
                    }
                    let fluent = item.icon_font.eq_ignore_ascii_case("fluent")
                        || item.icon_font.eq_ignore_ascii_case("fluent-regular");
                    items.push(menu_row(
                        command,
                        &item.label,
                        item.enabled,
                        &item.icon,
                        if fluent {
                            IconFont::FluentRegular
                        } else {
                            IconFont::FontAwesomeSolid
                        },
                    ));
                }
            }
            DesktopWidgetType::Guide | DesktopWidgetType::Count => {}
        }

        let widget_type = widget.widget_type;
        if matches!(
            widget_type,
            DesktopWidgetType::FileCategories
                | DesktopWidgetType::FolderMapping
                | DesktopWidgetType::Collection
                | DesktopWidgetType::CollectionGroup
                | DesktopWidgetType::FileGroup
        ) && (widget_type == DesktopWidgetType::CollectionGroup
            || widget_type == DesktopWidgetType::FileGroup
            || !widget.date_headers)
        {
            let sort_menu = vec![
                MenuItem {
                    command: 0,
                    label: crate::l10n::tr("app.menu.sort_name"),
                    glyph: menu_fluent_glyphs::K_SORT_NAME.to_owned(),
                    children: vec![
                        menu_row(
                            CONTEXT_WIDGET_SORT_BY_NAME,
                            &crate::l10n::tr("app.menu.sort_asc"),
                            true,
                            menu_fluent_glyphs::K_SORT_NAME_ASCENDING,
                            IconFont::FluentRegular,
                        ),
                        menu_row(
                            CONTEXT_WIDGET_SORT_BY_NAME_DESC,
                            &crate::l10n::tr("app.menu.sort_desc"),
                            true,
                            menu_fluent_glyphs::K_SORT_NAME_DESCENDING,
                            IconFont::FluentRegular,
                        ),
                    ],
                    ..Default::default()
                },
                MenuItem {
                    command: 0,
                    label: crate::l10n::tr("app.menu.sort_type"),
                    glyph: menu_fluent_glyphs::K_SORT_TYPE.to_owned(),
                    children: vec![
                        menu_row(
                            CONTEXT_WIDGET_SORT_BY_TYPE,
                            &crate::l10n::tr("app.menu.sort_asc"),
                            true,
                            menu_fluent_glyphs::K_SORT_TYPE_ASCENDING,
                            IconFont::FluentRegular,
                        ),
                        menu_row(
                            CONTEXT_WIDGET_SORT_BY_TYPE_DESC,
                            &crate::l10n::tr("app.menu.sort_desc"),
                            true,
                            menu_fluent_glyphs::K_SORT_TYPE_DESCENDING,
                            IconFont::FluentRegular,
                        ),
                    ],
                    ..Default::default()
                },
                MenuItem {
                    command: 0,
                    label: crate::l10n::tr("app.interact.sort_date"),
                    glyph: menu_fluent_glyphs::K_SORT_DATE.to_owned(),
                    children: vec![
                        menu_row(
                            CONTEXT_WIDGET_SORT_BY_DATE,
                            &crate::l10n::tr("app.menu.sort_asc"),
                            true,
                            menu_fluent_glyphs::K_SORT_DATE_ASCENDING,
                            IconFont::FluentRegular,
                        ),
                        menu_row(
                            CONTEXT_WIDGET_SORT_BY_DATE_DESC,
                            &crate::l10n::tr("app.menu.sort_desc"),
                            true,
                            menu_fluent_glyphs::K_SORT_DATE_DESCENDING,
                            IconFont::FluentRegular,
                        ),
                    ],
                    ..Default::default()
                },
            ];
            items.push(MenuItem {
                command: 0,
                label: crate::l10n::tr("app.menu.sort_by"),
                glyph: menu_fluent_glyphs::K_SORT.to_owned(),
                children: sort_menu,
                ..Default::default()
            });
        }

        items.push(menu_separator());
        if Self::can_rename_widget(&self.widgets[widget_index]) {
            items.push(menu_row(
                CONTEXT_WIDGET_RENAME,
                &crate::l10n::tr("app.menu.rename"),
                true,
                GLYPH_RENAME,
                IconFont::FluentRegular,
            ));
            items.push(menu_separator());
        }

        let widget = &self.widgets[widget_index];
        let hover_toggle_command = if widget.show_on_hover_only {
            CONTEXT_WIDGET_SHOW_ON_HOVER_OFF
        } else {
            CONTEXT_WIDGET_SHOW_ON_HOVER_ON
        };
        let keep_toggle_command = if widget.keep_when_desktop_hidden {
            CONTEXT_WIDGET_KEEP_WHEN_HIDDEN_OFF
        } else {
            CONTEXT_WIDGET_KEEP_WHEN_HIDDEN_ON
        };
        let privacy_toggle_command = if widget.privacy_mode {
            CONTEXT_WIDGET_PRIVACY_MODE_OFF
        } else {
            CONTEXT_WIDGET_PRIVACY_MODE_ON
        };
        items.push(menu_row(
            hover_toggle_command,
            &toggle_label(
                &crate::l10n::tr("app.interact.hover_only"),
                widget.show_on_hover_only,
            ),
            true,
            GLYPH_HOVER,
            IconFont::FluentRegular,
        ));
        items.push(menu_row(
            keep_toggle_command,
            &toggle_label(
                &crate::l10n::tr("app.interact.keep_when_hidden"),
                widget.keep_when_desktop_hidden,
            ),
            true,
            GLYPH_KEEP,
            IconFont::FluentRegular,
        ));
        let privacy_applies = matches!(
            widget.widget_type,
            DesktopWidgetType::Collection
                | DesktopWidgetType::FileCategories
                | DesktopWidgetType::FolderMapping
                | DesktopWidgetType::CollectionGroup
                | DesktopWidgetType::FileGroup
        );
        if privacy_applies {
            items.push(menu_row(
                privacy_toggle_command,
                &toggle_label(
                    &crate::l10n::tr("app.interact.privacy_mode"),
                    widget.privacy_mode,
                ),
                true,
                if widget.privacy_mode {
                    GLYPH_PRIVACY_ON
                } else {
                    GLYPH_PRIVACY_OFF
                },
                IconFont::FluentRegular,
            ));
        }
        if Self::widget_supports_style(widget.widget_type) {
            let show_item_names = widget.style.show_item_titles.unwrap_or(true);
            items.push(menu_row(
                CONTEXT_WIDGET_TOGGLE_ITEM_TITLES,
                &toggle_label(
                    &crate::l10n::tr("app.interact.show_item_titles"),
                    show_item_names,
                ),
                true,
                if show_item_names {
                    menu_fluent_glyphs::K_SHOW_WIDGET_TITLE
                } else {
                    menu_fluent_glyphs::K_HIDE_WIDGET_TITLE
                },
                IconFont::FluentRegular,
            ));
            let mut style_children = Vec::new();
            let mut follow_row = menu_row(
                CONTEXT_WIDGET_STYLE_FOLLOW_GLOBAL,
                &crate::l10n::tr("app.interact.style_follow_global"),
                true,
                "",
                IconFont::FluentRegular,
            );
            follow_row.checked = widget.style.is_empty();
            style_children.push(follow_row);
            style_children.push(menu_separator());
            for (offset, (preset, label_key)) in STYLE_PRESET_MENU.iter().enumerate() {
                let mut row = menu_row(
                    CONTEXT_WIDGET_STYLE_PRESET_FIRST + offset as u32,
                    &crate::l10n::tr(label_key),
                    true,
                    "",
                    IconFont::FluentRegular,
                );
                row.checked = widget.style.preset == Some(*preset);
                style_children.push(row);
            }
            style_children.push(menu_separator());
            style_children.push(menu_row(
                CONTEXT_WIDGET_STYLE_CUSTOMIZE,
                &crate::l10n::tr("app.interact.style_customize"),
                true,
                GLYPH_EDIT,
                IconFont::FluentRegular,
            ));
            let mut copy_children = Vec::new();
            for (offset, target) in self
                .widget_style_copy_targets(widget_index)
                .iter()
                .enumerate()
            {
                let label = match target {
                    None => crate::l10n::tr("app.interact.copy_style_global"),
                    Some(target_id) => self
                        .widgets
                        .iter()
                        .position(|candidate| &candidate.id == target_id)
                        .map(|index| self.widget_style_display_name(index))
                        .unwrap_or_default(),
                };
                copy_children.push(menu_row(
                    CONTEXT_WIDGET_COPY_STYLE_FIRST + offset as u32,
                    &label,
                    true,
                    "",
                    IconFont::FluentRegular,
                ));
            }
            style_children.push(MenuItem {
                command: 0,
                label: crate::l10n::tr("app.interact.copy_style_from"),
                glyph: menu_fluent_glyphs::K_COPY.to_owned(),
                children: copy_children,
                ..Default::default()
            });
            items.push(MenuItem {
                command: 0,
                label: crate::l10n::tr("app.interact.appearance_style"),
                glyph: menu_fluent_glyphs::K_CONTENT_LAYOUT.to_owned(),
                children: style_children,
                ..Default::default()
            });
        }
        items.push(menu_row(
            CONTEXT_WIDGET_DELETE,
            &crate::l10n::tr("app.interact.delete_widget"),
            true,
            GLYPH_DELETE,
            IconFont::FluentRegular,
        ));

        // Legacy quick-action marks.
        for item in &mut items {
            if matches!(
                item.command,
                CONTEXT_WIDGET_EDIT
                    | CONTEXT_NEW_MENU
                    | CONTEXT_PASTE_COMMAND
                    | CONTEXT_WIDGET_RENAME
                    | CONTEXT_WIDGET_DELETE
            ) {
                item.quick_action = true;
            }
        }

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
        let command = modern_menu::show(&items, options).command;

        if (CONTEXT_LUA_WIDGET_MENU_FIRST..=CONTEXT_LUA_WIDGET_MENU_LAST).contains(&command) {
            let item_index = (command - CONTEXT_LUA_WIDGET_MENU_FIRST) as usize;
            if let Some(item) = lua_menu_items.get(item_index) {
                let widget_id = self.widgets[widget_index].id.clone();
                if let Some(engine) = self.widget_engine.as_mut() {
                    engine.invoke_menu(&widget_id, item.id);
                }
                // SAFETY: plain invalidation of the app-owned overlay window.
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, false);
                }
            }
            self.restore_desktop_window_layer();
            // SAFETY: returns focus to the desktop interaction window.
            unsafe { self.restore_interaction_input_focus() };
            return;
        }

        self.apply_widget_menu_command(
            command,
            widget_index,
            effective_source_index,
            screen_point,
            dock_rename_anchor,
        );
        self.restore_desktop_window_layer();
    }

    /// Command half of [`DesktopApp::show_widget_context_menu`].
    fn apply_widget_menu_command(
        &mut self,
        command: u32,
        widget_index: usize,
        effective_source_index: usize,
        screen_point: POINT,
        dock_rename_anchor: Option<RECT>,
    ) {
        match command {
            CONTEXT_WIDGET_OPEN => {
                let mut client_point = screen_point;
                // SAFETY: plain coordinate conversion against the overlay.
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut client_point);
                }
                self.open_collection_popup_at(widget_index, client_point);
            }
            CONTEXT_WIDGET_OPEN_FOLDER => {
                if self
                    .widgets
                    .get(effective_source_index)
                    .is_some_and(|source| {
                        source.widget_type == DesktopWidgetType::FolderMapping
                            && !source.source_folder_path.is_empty()
                    })
                {
                    let path = self.widgets[effective_source_index]
                        .source_folder_path
                        .clone();
                    self.open_shell_path(&path);
                }
            }
            CONTEXT_WIDGET_TOGGLE_LIST_MODE => {
                self.widgets[widget_index].list_mode = !self.widgets[widget_index].list_mode;
                self.invalidate_widget_content(widget_index, WidgetInvalidation::Slots);
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_TOGGLE_TITLE => {
                self.widgets[widget_index].show_title = !self.widgets[widget_index].show_title;
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_TOGGLE_AUTO_COLLECT => {
                if self
                    .widgets
                    .get(effective_source_index)
                    .is_none_or(|source| source.widget_type != DesktopWidgetType::FileCategories)
                {
                    return;
                }
                self.widgets[effective_source_index].auto_collect =
                    !self.widgets[effective_source_index].auto_collect;
                if self.widgets[effective_source_index].auto_collect {
                    self.enforce_single_auto_collect_file_category(effective_source_index);
                    self.collect_file_category_widget(effective_source_index, false);
                }
                self.rebuild_containers_and_items();
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_TOGGLE_DATE_GROUP => {
                self.widgets[widget_index].date_headers = !self.widgets[widget_index].date_headers;
                self.widgets[widget_index].scroll_offset = 0;
                let widget_type = self.widgets[widget_index].widget_type;
                if widget_type == DesktopWidgetType::FileGroup {
                    if let Some(group) = self.file_group_mut(widget_index) {
                        group.invalidate_hosted_view();
                    }
                } else if widget_type == DesktopWidgetType::FolderMapping {
                    if let Some(instance_index) = self.widget_instance_index_for_data(widget_index)
                    {
                        if let WidgetInstance::FolderMapping(mapping) =
                            &mut *self.widget_instances[instance_index]
                        {
                            mapping.invalidate_filter_cache();
                        }
                    }
                } else {
                    self.rebuild_containers_and_items();
                }
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_TOGGLE_FILE_CATEGORIES => {
                if !matches!(
                    self.widgets[widget_index].widget_type,
                    DesktopWidgetType::FileCategories
                        | DesktopWidgetType::FolderMapping
                        | DesktopWidgetType::FileGroup
                ) {
                    return;
                }
                self.widgets[widget_index].show_file_categories =
                    !self.widgets[widget_index].show_file_categories;
                self.widgets[widget_index].scroll_offset = 0;
                self.widgets[widget_index].tab_scroll_offset = 0;
                self.invalidate_widget_content(widget_index, WidgetInvalidation::FileCategories);
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_TOGGLE_SEARCH_BOX => {
                if !matches!(
                    self.widgets[widget_index].widget_type,
                    DesktopWidgetType::FileCategories
                        | DesktopWidgetType::FolderMapping
                        | DesktopWidgetType::CollectionGroup
                        | DesktopWidgetType::FileGroup
                ) {
                    return;
                }
                self.widgets[widget_index].show_search_box =
                    !self.widgets[widget_index].show_search_box;
                self.widgets[widget_index].scroll_offset = 0;
                if !self.widgets[widget_index].show_search_box {
                    self.clear_widget_search_text(widget_index);
                }
                self.invalidate_widget_content(widget_index, WidgetInvalidation::SearchBox);
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_MANUAL_COLLECT => {
                if !self.collect_file_category_widget(effective_source_index, true) {
                    // SAFETY: plain notification beep.
                    unsafe {
                        let _ = MessageBeep(MB_ICONINFORMATION);
                    }
                }
            }
            CONTEXT_WIDGET_RENAME => {
                if Self::can_rename_widget(&self.widgets[widget_index]) {
                    self.select_widget_only(widget_index);
                    self.begin_rename_selected(dock_rename_anchor);
                }
            }
            CONTEXT_WIDGET_EDIT => {
                self.show_widget_editor_host(widget_index);
            }
            CONTEXT_WIDGET_DELETE => {
                self.delete_widget(widget_index);
            }
            CONTEXT_PASTE_COMMAND => {
                if self
                    .widgets
                    .get(effective_source_index)
                    .is_some_and(|source| {
                        source.widget_type == DesktopWidgetType::FolderMapping
                            && !source.source_folder_path.is_empty()
                    })
                {
                    self.paste_clipboard_to_folder_mapping(effective_source_index);
                } else if self
                    .widgets
                    .get(effective_source_index)
                    .is_some_and(|source| source.widget_type == DesktopWidgetType::FileCategories)
                {
                    self.paste_clipboard_to_desktop();
                }
            }
            CONTEXT_NEW_MENU => {
                if self
                    .widgets
                    .get(effective_source_index)
                    .is_some_and(|source| {
                        source.widget_type == DesktopWidgetType::FolderMapping
                            && !source.source_folder_path.is_empty()
                    })
                {
                    let folder_path = self.widgets[effective_source_index]
                        .source_folder_path
                        .clone();
                    self.show_new_menu_and_invoke(screen_point, &folder_path);
                    self.refresh_folder_mapping_widget(effective_source_index);
                    self.rebuild_containers_and_items();
                    self.save_layout_slots();
                    self.invalidate_widget_menu_window();
                } else if self
                    .widgets
                    .get(effective_source_index)
                    .is_some_and(|source| source.widget_type == DesktopWidgetType::FileCategories)
                {
                    let mut desktop_path = [0u16; 260];
                    // SAFETY: fixed desktop folder query into the buffer.
                    if unsafe {
                        SHGetSpecialFolderPathW(
                            None,
                            &mut desktop_path,
                            i32::try_from(CSIDL_DESKTOPDIRECTORY).unwrap_or(16),
                            false,
                        )
                    }
                    .as_bool()
                    {
                        let length = desktop_path
                            .iter()
                            .position(|unit| *unit == 0)
                            .unwrap_or(desktop_path.len());
                        let desktop_path = String::from_utf16_lossy(&desktop_path[..length]);
                        self.show_new_menu_and_invoke(screen_point, &desktop_path);
                        self.reload_items();
                    }
                }
            }
            CONTEXT_MORE_COMMAND => {
                if self
                    .widgets
                    .get(effective_source_index)
                    .is_some_and(|source| {
                        source.widget_type == DesktopWidgetType::FolderMapping
                            && !source.source_folder_path.is_empty()
                    })
                {
                    let folder_path = self.widgets[effective_source_index]
                        .source_folder_path
                        .clone();
                    self.show_shell_context_menu_for_path(&folder_path, screen_point);
                }
            }
            CONTEXT_WIDGET_SORT_BY_NAME => {
                self.sort_widget_contents(effective_source_index, 0, true);
            }
            CONTEXT_WIDGET_SORT_BY_NAME_DESC => {
                self.sort_widget_contents(effective_source_index, 0, false);
            }
            CONTEXT_WIDGET_SORT_BY_TYPE => {
                self.sort_widget_contents(effective_source_index, 1, true);
            }
            CONTEXT_WIDGET_SORT_BY_TYPE_DESC => {
                self.sort_widget_contents(effective_source_index, 1, false);
            }
            CONTEXT_WIDGET_SORT_BY_DATE => {
                self.sort_widget_contents(effective_source_index, 2, true);
            }
            CONTEXT_WIDGET_SORT_BY_DATE_DESC => {
                self.sort_widget_contents(effective_source_index, 2, false);
            }
            CONTEXT_WIDGET_SHOW_ON_HOVER_ON => {
                self.widgets[widget_index].show_on_hover_only = true;
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_SHOW_ON_HOVER_OFF => {
                self.widgets[widget_index].show_on_hover_only = false;
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_KEEP_WHEN_HIDDEN_ON => {
                self.widgets[widget_index].keep_when_desktop_hidden = true;
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_KEEP_WHEN_HIDDEN_OFF => {
                self.widgets[widget_index].keep_when_desktop_hidden = false;
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_PRIVACY_MODE_ON => {
                self.widgets[widget_index].privacy_mode = true;
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_PRIVACY_MODE_OFF => {
                self.widgets[widget_index].privacy_mode = false;
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_TOGGLE_COLLECTION_MODE => {
                self.widgets[widget_index].scroll_container_mode =
                    !self.widgets[widget_index].scroll_container_mode;
                if !self.widgets[widget_index].scroll_container_mode {
                    self.widgets[widget_index].scroll_offset = 0;
                }
                self.invalidate_widget_content(widget_index, WidgetInvalidation::Slots);
                self.save_layout_slots();
                self.invalidate_widget_menu_window();
            }
            CONTEXT_WIDGET_TOGGLE_ITEM_TITLES => {
                if !Self::widget_supports_style(self.widgets[widget_index].widget_type) {
                    return;
                }
                let style = &mut self.widgets[widget_index].style;
                let current = style.show_item_titles.unwrap_or(true);
                style.show_item_titles = Some(!current);
                self.commit_widget_style_change();
            }
            CONTEXT_WIDGET_STYLE_FOLLOW_GLOBAL => {
                if !Self::widget_supports_style(self.widgets[widget_index].widget_type) {
                    return;
                }
                self.widgets[widget_index].style = WidgetStyle::default();
                self.commit_widget_style_change();
            }
            command
                if (CONTEXT_WIDGET_STYLE_PRESET_FIRST..=CONTEXT_WIDGET_STYLE_PRESET_LAST)
                    .contains(&command) =>
            {
                let offset = (command - CONTEXT_WIDGET_STYLE_PRESET_FIRST) as usize;
                let Some((preset, _)) = STYLE_PRESET_MENU.get(offset) else {
                    return;
                };
                if !Self::widget_supports_style(self.widgets[widget_index].widget_type) {
                    return;
                }
                self.widgets[widget_index]
                    .style
                    .apply_palette_preset(*preset);
                self.commit_widget_style_change();
            }
            CONTEXT_WIDGET_STYLE_CUSTOMIZE => {
                if !Self::widget_supports_style(self.widgets[widget_index].widget_type) {
                    return;
                }
                let widget_id = self.widgets[widget_index].id.clone();
                self.show_widget_style_settings(&widget_id);
            }
            command
                if (CONTEXT_WIDGET_COPY_STYLE_FIRST..=CONTEXT_WIDGET_COPY_STYLE_LAST)
                    .contains(&command) =>
            {
                let offset = (command - CONTEXT_WIDGET_COPY_STYLE_FIRST) as usize;
                let Some(target) = self
                    .widget_style_copy_targets(widget_index)
                    .get(offset)
                    .cloned()
                else {
                    return;
                };
                let copied = match target {
                    None => {
                        let global = self.get_resolved_personalization();
                        let mut copied = WidgetStyle::from_resolved(&global);
                        copied.show_item_titles = None;
                        copied
                    }
                    Some(target_id) => {
                        WidgetStyle::from_resolved(&self.get_widget_personalization(&target_id))
                    }
                };
                self.widgets[widget_index].style = copied;
                self.commit_widget_style_change();
            }
            _ => {}
        }
    }

    /// Copy-style targets offered by the widget style submenu: global first,
    /// then every other styleable widget in layout order.
    pub(crate) fn widget_style_copy_targets(&self, exclude_index: usize) -> Vec<Option<String>> {
        let capacity =
            (CONTEXT_WIDGET_COPY_STYLE_LAST - CONTEXT_WIDGET_COPY_STYLE_FIRST + 1) as usize;
        let mut targets = vec![None];
        for (index, widget) in self.widgets.iter().enumerate() {
            if index == exclude_index || !Self::widget_supports_style(widget.widget_type) {
                continue;
            }
            if targets.len() >= capacity {
                break;
            }
            targets.push(Some(widget.id.clone()));
        }
        targets
    }

    /// Invalidates caches and persists after a widget style change.
    fn commit_widget_style_change(&mut self) {
        self.invalidate_resolved_personalization_cache();
        self.invalidate_all_widget_instances_slots();
        self.save_layout_slots();
        self.invalidate_widget_menu_window();
    }

    /// Legacy widget deletion (`kContextWidgetDelete`).
    fn delete_widget(&mut self, widget_index: usize) {
        if widget_index >= self.widgets.len() {
            return;
        }
        // widgets_ 的下标会在删除后整体移动，不能让关闭动画继续引用即将失效
        // 的弹窗数据源。
        if self.get_open_popup_widget().is_some() {
            self.close_collection_popup(true);
            self.finalize_close_collection_popup();
        }
        let deleted_widget_id = self.widgets[widget_index].id.clone();
        let widget_type = self.widgets[widget_index].widget_type;
        if widget_type == DesktopWidgetType::CollectionGroup {
            self.release_collection_group_children(widget_index);
        } else if widget_type == DesktopWidgetType::FileGroup {
            self.release_file_group_children(widget_index);
        }
        if widget_type == DesktopWidgetType::LuaScript {
            if let Some(engine) = self.widget_engine.as_mut() {
                engine.delete_widget_instance(&deleted_widget_id);
            }
        }
        self.release_desktop_items_from_widget(widget_index);
        for group in &mut self.widgets {
            if group.id == deleted_widget_id
                || !matches!(
                    group.widget_type,
                    DesktopWidgetType::CollectionGroup | DesktopWidgetType::FileGroup
                )
            {
                continue;
            }
            group.child_widget_ids.retain(|id| id != &deleted_widget_id);
            group.active_category_id = crate::widgets::collection_group_rules::resolve_active_item(
                &group.child_widget_ids,
                &group.active_category_id,
            );
        }
        self.widgets.remove(widget_index);
        self.dock_entries.retain(|entry| {
            !(matches!(
                entry.entry_type,
                crate::types::DockEntryType::Collection
                    | crate::types::DockEntryType::FolderMapping
            ) && entry.reference == deleted_widget_id)
        });
        self.ensure_nav_tab_order();
        self.apply_page_mapping();
        self.layout_items();
        self.rebuild_containers_and_items();
        self.save_layout_slots();
        self.invalidate_widget_menu_window();
    }

    /// Refreshes the widget content after a menu toggle.
    pub(crate) fn invalidate_widget_content(
        &mut self,
        widget_index: usize,
        kind: WidgetInvalidation,
    ) {
        let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
            return;
        };
        match kind {
            WidgetInvalidation::Slots => match &mut *self.widget_instances[instance_index] {
                WidgetInstance::FileGroup(group) => group.invalidate_hosted_view(),
                WidgetInstance::CollectionGroup(group) => {
                    group.scrolling.container.invalidate_slots();
                }
                WidgetInstance::Collection(collection) => {
                    collection.scrolling.container.invalidate_slots();
                }
                WidgetInstance::FileCategories(categories) => {
                    categories.scrolling.container.invalidate_slots();
                }
                WidgetInstance::FolderMapping(mapping) => {
                    mapping.scrolling.container.invalidate_slots();
                }
                WidgetInstance::Guide(guide) => guide.container.invalidate_slots(),
                WidgetInstance::LuaScript(_) => {}
            },
            WidgetInvalidation::FileCategories => match &mut *self.widget_instances[instance_index]
            {
                WidgetInstance::FileCategories(categories) => {
                    categories.invalidate_category_cache()
                }
                WidgetInstance::FolderMapping(mapping) => mapping.invalidate_filter_cache(),
                WidgetInstance::FileGroup(group) => group.invalidate_hosted_view(),
                _ => {}
            },
            WidgetInvalidation::SearchBox => match &mut *self.widget_instances[instance_index] {
                WidgetInstance::FileCategories(categories) => {
                    categories.invalidate_category_cache()
                }
                WidgetInstance::FolderMapping(mapping) => mapping.invalidate_filter_cache(),
                WidgetInstance::CollectionGroup(group) => group.invalidate_filter_cache(),
                WidgetInstance::FileGroup(group) => group.invalidate_hosted_view(),
                _ => {}
            },
        }
    }

    /// Clears the search text of one widget's scrolling container.
    fn clear_widget_search_text(&mut self, widget_index: usize) {
        let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
            return;
        };
        match &mut *self.widget_instances[instance_index] {
            WidgetInstance::FileCategories(categories) => categories.scrolling.clear_search_text(),
            WidgetInstance::FolderMapping(mapping) => mapping.scrolling.clear_search_text(),
            WidgetInstance::CollectionGroup(group) => group.scrolling.clear_search_text(),
            WidgetInstance::FileGroup(group) => group.scrolling.clear_search_text(),
            WidgetInstance::Collection(collection) => collection.scrolling.clear_search_text(),
            _ => {}
        }
    }

    fn invalidate_widget_menu_window(&self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidation of the app-owned overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
    }
}

/// Which cache a widget toggle must invalidate.
#[derive(Clone, Copy)]
pub(crate) enum WidgetInvalidation {
    Slots,
    FileCategories,
    SearchBox,
}
