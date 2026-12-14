//! Port of the legacy `app_background_menu.cpp` module: grid adjustment and
//! desktop-background context menus.
//!
//! The component-preview flyout and the Lua runtime engine are ported
//! incrementally; preview rows are rendered but currently close the menu
//! without opening a preview window.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Shell::{SHGetSpecialFolderPathW, CSIDL_DESKTOPDIRECTORY};
use windows::Win32::Graphics::Gdi::ScreenToClient;

use crate::app::app_context_commands::*;
use crate::app::desktop_app::DesktopApp;
use crate::menu_fluent_glyphs as glyphs;
use crate::modern_menu::{self, Appearance, MenuItem, MenuOptions};
use crate::search_match::{name_matches_query, name_search_match_rank};

const LUA_WIDGET_MENU_PAGE_SIZE: usize = 8;
const PREVIEW_LUA_WIDGET_LAST: u32 =
    CONTEXT_PREVIEW_LUA_WIDGET_FIRST + LUA_WIDGET_MENU_PAGE_SIZE as u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LuaWidgetMenuSource {
    Builtin,
    Installed,
    Development,
}

#[derive(Debug, Clone)]
struct LuaWidgetMenuEntry {
    package_id: String,
    display_name: String,
    search_text: String,
    source: LuaWidgetMenuSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LuaWidgetMenuFilter {
    All,
    Builtin,
    Installed,
    Development,
}

#[derive(Debug, Clone, Default)]
struct LuaMenuState {
    search: String,
    filter: Option<LuaWidgetMenuFilter>,
    page: usize,
}

impl LuaMenuState {
    fn filter(&self) -> LuaWidgetMenuFilter {
        self.filter.unwrap_or(LuaWidgetMenuFilter::All)
    }
}

fn lua_source_matches(source: LuaWidgetMenuSource, filter: LuaWidgetMenuFilter) -> bool {
    match filter {
        LuaWidgetMenuFilter::Builtin => source == LuaWidgetMenuSource::Builtin,
        LuaWidgetMenuFilter::Installed => source == LuaWidgetMenuSource::Installed,
        LuaWidgetMenuFilter::Development => source == LuaWidgetMenuSource::Development,
        LuaWidgetMenuFilter::All => true,
    }
}

/// Legacy `BuildLuaWidgetMenuEntries`.
fn build_lua_widget_menu_entries() -> Vec<LuaWidgetMenuEntry> {
    let packages = crate::widget_engine::list_widget_packages();
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for package in &packages {
        if !package.active || !package.enabled {
            continue;
        }
        let package_id = package.manifest.id.clone();
        if !seen.insert(package_id.clone()) {
            continue;
        }
        let mut display_name = crate::widget_engine::get_widget_display_name(&package_id);
        if display_name.is_empty() {
            display_name = package_id.clone();
        }
        let search_text = format!(
            "{display_name}\n{package_id}\n{}\n{}",
            package.manifest.description, package.manifest.author
        );
        let source = if package.builtin {
            LuaWidgetMenuSource::Builtin
        } else if package.development {
            LuaWidgetMenuSource::Development
        } else {
            LuaWidgetMenuSource::Installed
        };
        entries.push(LuaWidgetMenuEntry {
            package_id,
            display_name,
            search_text,
            source,
        });
    }
    entries
}

/// Legacy `FilterLuaWidgetMenuEntries`.
fn filter_lua_widget_menu_entries(
    entries: &[LuaWidgetMenuEntry],
    search: &str,
    filter: LuaWidgetMenuFilter,
) -> Vec<LuaWidgetMenuEntry> {
    let mut filtered: Vec<LuaWidgetMenuEntry> = entries
        .iter()
        .filter(|entry| lua_source_matches(entry.source, filter))
        .filter(|entry| search.is_empty() || name_matches_query(&entry.search_text, search))
        .cloned()
        .collect();
    if !search.is_empty() {
        filtered.sort_by_key(|entry| {
            let name_rank = name_search_match_rank(&entry.display_name, search);
            if name_rank < crate::search_match::K_NAME_SEARCH_NO_MATCH_RANK {
                name_rank
            } else {
                name_search_match_rank(&entry.search_text, search)
            }
        });
    }
    filtered
}

/// Legacy `LuaWidgetMenuPageCount`.
fn lua_widget_menu_page_count(widget_count: usize) -> usize {
    (widget_count + LUA_WIDGET_MENU_PAGE_SIZE - 1).max(1) / LUA_WIDGET_MENU_PAGE_SIZE
}

fn append_pair(
    items: &mut Vec<MenuItem>,
    inline_group: &mut u32,
    command: u32,
    preview_command: u32,
    label: &str,
    glyph: &str,
) {
    items.push(MenuItem {
        command,
        label: label.to_owned(),
        glyph: glyph.to_owned(),
        inline_action: true,
        inline_group: *inline_group,
        ..Default::default()
    });
    items.push(MenuItem {
        command: preview_command,
        label: crate::l10n::tr("app.menu.preview"),
        inline_action: true,
        inline_group: *inline_group,
        compact_inline_action: true,
        ..Default::default()
    });
    *inline_group += 1;
}

/// Legacy `BuildAddWidgetMenuItems`.
fn build_add_widget_menu_items(
    all_lua_widgets: &[LuaWidgetMenuEntry],
    lua_widgets: &[LuaWidgetMenuEntry],
    state: &LuaMenuState,
) -> Vec<MenuItem> {
    let mut items = Vec::new();
    let mut inline_group = 1u32;
    append_pair(
        &mut items,
        &mut inline_group,
        CONTEXT_ADD_COLLECTION_WIDGET,
        CONTEXT_PREVIEW_COLLECTION_WIDGET,
        &crate::l10n::tr("app.menu.collection"),
        glyphs::K_COLLECTION,
    );
    append_pair(
        &mut items,
        &mut inline_group,
        CONTEXT_ADD_FILE_CATEGORY_WIDGET,
        CONTEXT_PREVIEW_FILE_CATEGORY_WIDGET,
        &crate::l10n::tr("app.menu.file_categories"),
        glyphs::K_DESKTOP_FILES,
    );
    append_pair(
        &mut items,
        &mut inline_group,
        CONTEXT_ADD_FOLDER_MAPPING_WIDGET,
        CONTEXT_PREVIEW_FOLDER_MAPPING_WIDGET,
        &crate::l10n::tr("app.menu.folder_mapping"),
        glyphs::K_FOLDER_MAPPING,
    );
    append_pair(
        &mut items,
        &mut inline_group,
        CONTEXT_ADD_COLLECTION_GROUP_WIDGET,
        CONTEXT_PREVIEW_COLLECTION_GROUP_WIDGET,
        &crate::l10n::tr("app.menu.collection_group"),
        glyphs::K_COLLECTION_GROUP,
    );
    append_pair(
        &mut items,
        &mut inline_group,
        CONTEXT_ADD_FILE_GROUP_WIDGET,
        CONTEXT_PREVIEW_FILE_GROUP_WIDGET,
        &crate::l10n::tr("app.menu.file_group"),
        glyphs::K_FILE_GROUP,
    );

    if all_lua_widgets.is_empty() {
        return items;
    }

    items.push(MenuItem {
        separator: true,
        ..Default::default()
    });

    items.push(MenuItem {
        command: CONTEXT_ADD_LUA_WIDGET_SEARCH,
        label: crate::l10n::tr("app.settings.widgets_search_hint"),
        glyph: "\u{F68F}".to_owned(),
        text_input: true,
        input_text: state.search.clone(),
        ..Default::default()
    });

    let source_count = |source: LuaWidgetMenuSource| {
        all_lua_widgets
            .iter()
            .filter(|entry| entry.source == source)
            .count() as i32
    };
    let builtin_count = source_count(LuaWidgetMenuSource::Builtin);
    let installed_count = source_count(LuaWidgetMenuSource::Installed);
    let development_count = source_count(LuaWidgetMenuSource::Development);
    let filter = state.filter();
    let filter_group = inline_group;
    inline_group += 1;
    let mut append_filter = |command: u32, label: &str, count: i32, item_filter: LuaWidgetMenuFilter| {
        items.push(MenuItem {
            command,
            label: format!("{label} {count}"),
            checked: filter == item_filter,
            inline_action: true,
            inline_group: filter_group,
            horizontal_scroll_action: true,
            ..Default::default()
        });
    };
    append_filter(
        CONTEXT_ADD_LUA_WIDGET_FILTER_ALL,
        &crate::l10n::tr("app.settings.widgets_filter_all"),
        all_lua_widgets.len() as i32,
        LuaWidgetMenuFilter::All,
    );
    if builtin_count > 0 {
        append_filter(
            CONTEXT_ADD_LUA_WIDGET_FILTER_BUILTIN,
            &crate::l10n::tr("app.settings.widgets_filter_builtin"),
            builtin_count,
            LuaWidgetMenuFilter::Builtin,
        );
    }
    if installed_count > 0 {
        append_filter(
            CONTEXT_ADD_LUA_WIDGET_FILTER_INSTALLED,
            &crate::l10n::tr("app.settings.widgets_filter_installed"),
            installed_count,
            LuaWidgetMenuFilter::Installed,
        );
    }
    if development_count > 0 {
        append_filter(
            CONTEXT_ADD_LUA_WIDGET_FILTER_DEVELOPMENT,
            &crate::l10n::tr("app.settings.widgets_filter_development"),
            development_count,
            LuaWidgetMenuFilter::Development,
        );
    }
    drop(append_filter);

    items.push(MenuItem {
        separator: true,
        ..Default::default()
    });
    if lua_widgets.is_empty() {
        items.push(MenuItem {
            command: CONTEXT_ADD_LUA_WIDGET_EMPTY,
            label: crate::l10n::tr("app.settings.widgets_filter_empty"),
            glyph: glyphs::K_COLLECTION_GROUP.to_owned(),
            enabled: false,
            ..Default::default()
        });
        return items;
    }

    let page_count = lua_widget_menu_page_count(lua_widgets.len());
    let page = state.page.min(page_count - 1);
    let first = page * LUA_WIDGET_MENU_PAGE_SIZE;
    let last = lua_widgets.len().min(first + LUA_WIDGET_MENU_PAGE_SIZE);
    for (offset, entry) in lua_widgets[first..last].iter().enumerate() {
        items.push(MenuItem {
            command: CONTEXT_ADD_LUA_WIDGET_FIRST + offset as u32,
            label: entry.display_name.clone(),
            glyph: "\u{EE65}".to_owned(),
            inline_action: true,
            inline_group,
            ..Default::default()
        });
        inline_group += 1;
        items.push(MenuItem {
            command: CONTEXT_PREVIEW_LUA_WIDGET_FIRST + offset as u32,
            label: crate::l10n::tr("app.menu.preview"),
            inline_action: true,
            inline_group: inline_group - 1,
            compact_inline_action: true,
            ..Default::default()
        });
    }

    if page_count > 1 {
        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_ADD_LUA_WIDGET_PREVIOUS_PAGE,
            glyph: "\u{F15B}".to_owned(),
            enabled: page > 0,
            inline_action: true,
            inline_group,
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_ADD_LUA_WIDGET_PAGE_STATUS,
            label: {
                let current_page = (page + 1).to_string();
                let total_pages = page_count.to_string();
                crate::l10n::tr_format(
                    "app.menu.lua_widgets_page",
                    &[&current_page, &total_pages],
                )
            },
            enabled: false,
            inline_action: true,
            inline_group,
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_ADD_LUA_WIDGET_NEXT_PAGE,
            glyph: "\u{F181}".to_owned(),
            enabled: page + 1 < page_count,
            inline_action: true,
            inline_group,
            ..Default::default()
        });
    }
    items
}

/// Legacy `AddCommandForPreviewCommand`.
fn add_command_for_preview_command(command: u32) -> u32 {
    match command {
        CONTEXT_PREVIEW_COLLECTION_WIDGET => CONTEXT_ADD_COLLECTION_WIDGET,
        CONTEXT_PREVIEW_FILE_CATEGORY_WIDGET => CONTEXT_ADD_FILE_CATEGORY_WIDGET,
        CONTEXT_PREVIEW_FOLDER_MAPPING_WIDGET => CONTEXT_ADD_FOLDER_MAPPING_WIDGET,
        CONTEXT_PREVIEW_COLLECTION_GROUP_WIDGET => CONTEXT_ADD_COLLECTION_GROUP_WIDGET,
        CONTEXT_PREVIEW_FILE_GROUP_WIDGET => CONTEXT_ADD_FILE_GROUP_WIDGET,
        value if (CONTEXT_PREVIEW_LUA_WIDGET_FIRST..PREVIEW_LUA_WIDGET_LAST).contains(&value) => {
            CONTEXT_ADD_LUA_WIDGET_FIRST + (value - CONTEXT_PREVIEW_LUA_WIDGET_FIRST)
        }
        _ => 0,
    }
}

/// Legacy `ReplaceAddWidgetSubmenu`.
fn replace_add_widget_submenu(root_items: &mut [MenuItem], replacement: Vec<MenuItem>) -> bool {
    for item in root_items.iter_mut() {
        let is_add_widget_submenu = item
            .children
            .iter()
            .any(|child| child.command == CONTEXT_ADD_COLLECTION_WIDGET);
        if is_add_widget_submenu {
            item.children = replacement;
            return true;
        }
    }
    false
}

fn refresh_lua_menu(
    all: &Rc<Vec<LuaWidgetMenuEntry>>,
    state: &Rc<RefCell<LuaMenuState>>,
) -> Vec<MenuItem> {
    let state = state.borrow();
    let filtered = filter_lua_widget_menu_entries(all, &state.search, state.filter());
    build_add_widget_menu_items(all, &filtered, &state)
}

fn build_menu_options(app: &DesktopApp, screen_point: POINT) -> MenuOptions {
    let mut options = MenuOptions {
        owner: app.hwnd,
        anchor: screen_point,
        dpi: app.menu_dpi,
        light_theme: app.menu_light_theme,
        appearance: Appearance::from_index(
            usize::try_from(app.menu_appearance_style).unwrap_or(0),
        ),
        ..Default::default()
    };
    options.event_pump.scheduled_work_handle = app.scheduler.wait_handle();
    options
}

fn store_lua_menu_command(
    command: u32,
    current_items: &mut Vec<MenuItem>,
    all: &Rc<Vec<LuaWidgetMenuEntry>>,
    state: &Rc<RefCell<LuaMenuState>>,
    replace_submenu: bool,
) -> bool {
    if add_command_for_preview_command(command) != 0 {
        // Preview flyouts land with the component-preview suite; consuming
        // the command keeps the menu open without changing the layout.
        return true;
    }
    let mut changed = false;
    if (CONTEXT_ADD_LUA_WIDGET_FILTER_ALL..=CONTEXT_ADD_LUA_WIDGET_FILTER_DEVELOPMENT)
        .contains(&command)
    {
        let filter = match command - CONTEXT_ADD_LUA_WIDGET_FILTER_ALL {
            1 => LuaWidgetMenuFilter::Builtin,
            2 => LuaWidgetMenuFilter::Installed,
            3 => LuaWidgetMenuFilter::Development,
            _ => LuaWidgetMenuFilter::All,
        };
        let mut state = state.borrow_mut();
        state.filter = Some(filter);
        state.page = 0;
        changed = true;
    } else {
        let page_count = {
            let state = state.borrow();
            let filtered = filter_lua_widget_menu_entries(all, &state.search, state.filter());
            lua_widget_menu_page_count(filtered.len())
        };
        let mut state = state.borrow_mut();
        if command == CONTEXT_ADD_LUA_WIDGET_PREVIOUS_PAGE && state.page > 0 {
            state.page -= 1;
            changed = true;
        } else if command == CONTEXT_ADD_LUA_WIDGET_NEXT_PAGE && state.page + 1 < page_count {
            state.page += 1;
            changed = true;
        }
    }
    if changed {
        let replacement = refresh_lua_menu(all, state);
        if replace_submenu {
            return replace_add_widget_submenu(current_items, replacement);
        }
        *current_items = replacement;
    }
    changed
}

/// Snapshot of the right-clicked page used by the background menu.
struct ClickedPageInfo {
    id: String,
    monitor_id: String,
    columns: i32,
    rows: i32,
}

struct BackgroundMenuSnapshot {
    clicked_page: ClickedPageInfo,
    monitor_count: usize,
    max_offset: i32,
    page_offset: i32,
    saved_page_ids: Vec<String>,
    first_page_monitor_id: String,
    last_page_monitor_id: String,
}

impl DesktopApp {
    fn capture_background_menu_snapshot(&self, screen_point: POINT) -> BackgroundMenuSnapshot {
        let mut client_point = screen_point;
        // SAFETY: plain coordinate conversion against the overlay.
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut client_point);
        }
        let clicked_page = self
            .grid_page_from_point(client_point)
            .map_or_else(
                || ClickedPageInfo {
                    id: String::new(),
                    monitor_id: String::new(),
                    columns: 0,
                    rows: 0,
                },
                |page| ClickedPageInfo {
                    id: page.id.clone(),
                    monitor_id: page.monitor_id.clone(),
                    columns: page.columns,
                    rows: page.rows,
                },
            );
        BackgroundMenuSnapshot {
            clicked_page,
            monitor_count: self.grid_pages.len(),
            max_offset: self.max_page_offset(),
            page_offset: self.page_offset,
            saved_page_ids: self.saved_page_ids.clone(),
            first_page_monitor_id: self.first_page_monitor_id.clone(),
            last_page_monitor_id: self.last_page_monitor_id.clone(),
        }
    }

    fn append_background_page_menu(
        &self,
        items: &mut Vec<MenuItem>,
        snapshot: &BackgroundMenuSnapshot,
    ) {
        let is_first_page = !snapshot.clicked_page.id.is_empty()
            && snapshot
                .saved_page_ids
                .first()
                .is_some_and(|id| *id == snapshot.clicked_page.id);
        // 单物理屏同时承担首屏和末屏，也应提供末屏的分页导航菜单。
        let show_page_navigation = !is_first_page || snapshot.monitor_count == 1;

        if snapshot.monitor_count >= 2 {
            let children = vec![
                MenuItem {
                    command: CONTEXT_PIN_FIRST_PAGE,
                    label: crate::l10n::tr("app.menu.page_pin_first"),
                    checked: !snapshot.first_page_monitor_id.is_empty()
                        && snapshot.first_page_monitor_id == snapshot.clicked_page.monitor_id,
                    ..Default::default()
                },
                MenuItem {
                    command: CONTEXT_PIN_LAST_PAGE,
                    label: crate::l10n::tr("app.menu.page_pin_last"),
                    checked: !snapshot.last_page_monitor_id.is_empty()
                        && snapshot.last_page_monitor_id == snapshot.clicked_page.monitor_id,
                    ..Default::default()
                },
            ];
            items.push(MenuItem {
                label: crate::l10n::tr("app.menu.page_pin_both"),
                children,
                ..Default::default()
            });
            items.push(MenuItem {
                separator: true,
                ..Default::default()
            });
        }

        if !show_page_navigation {
            return;
        }

        let clicked_page_index = snapshot
            .saved_page_ids
            .iter()
            .position(|id| *id == snapshot.clicked_page.id)
            .unwrap_or(0);

        if snapshot.page_offset > 0 {
            items.push(MenuItem {
                command: CONTEXT_PAGE_PREV,
                label: crate::l10n::tr("app.menu.prev_page"),
                ..Default::default()
            });
        }
        if snapshot.page_offset < snapshot.max_offset {
            items.push(MenuItem {
                command: CONTEXT_PAGE_NEXT,
                label: crate::l10n::tr("app.menu.next_page"),
                ..Default::default()
            });
        }

        let mut pages_on_monitors: HashSet<usize> = HashSet::new();
        let monitor_order = self.build_monitor_render_order();
        for (monitor_index, _) in monitor_order.iter().enumerate() {
            let mut display_index = monitor_index;
            if monitor_index + 1 == monitor_order.len() {
                display_index = display_index
                    .saturating_add(usize::try_from(snapshot.page_offset).unwrap_or(0));
            }
            if display_index < snapshot.saved_page_ids.len() {
                pages_on_monitors.insert(display_index);
            }
        }

        let mut jump_children = Vec::new();
        for (index, page_id) in snapshot.saved_page_ids.iter().enumerate() {
            if !self.page_has_content(page_id) && !pages_on_monitors.contains(&index) {
                continue;
            }
            jump_children.push(MenuItem {
                command: CONTEXT_PAGE_JUMP_FIRST + index as u32,
                label: self.get_page_display_name(index),
                enabled: !pages_on_monitors.contains(&index),
                checked: index == clicked_page_index,
                ..Default::default()
            });
        }
        items.push(MenuItem {
            label: crate::l10n::tr("app.menu.goto_page"),
            children: jump_children,
            ..Default::default()
        });
        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });
    }

    fn build_background_menu_items(
        &self,
        all_lua: &[LuaWidgetMenuEntry],
        state: &LuaMenuState,
        snapshot: &BackgroundMenuSnapshot,
    ) -> Vec<MenuItem> {
        let mut items = Vec::new();

        let paste_enabled = self.has_pasteable_file_clipboard_data();
        items.push(MenuItem {
            command: CONTEXT_PASTE_COMMAND,
            label: crate::l10n::tr("app.menu.paste"),
            enabled: paste_enabled,
            quick_action: true,
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_NEW_MENU,
            label: crate::l10n::tr("app.menu.new"),
            glyph: glyphs::K_NEW_ITEM.to_owned(),
            quick_action: true,
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_REFRESH_COMMAND,
            label: crate::l10n::tr("app.menu.refresh"),
            glyph: "\u{F113}".to_owned(),
            quick_action: true,
            ..Default::default()
        });
        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_MORE_COMMAND,
            label: crate::l10n::tr("app.menu.more_options"),
            glyph: glyphs::K_MORE_OPTIONS.to_owned(),
            ..Default::default()
        });
        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });

        // Sort submenu.
        let name_children = vec![
            MenuItem {
                command: CONTEXT_SORT_BY_NAME_COMMAND,
                label: crate::l10n::tr("app.menu.sort_asc"),
                glyph: glyphs::K_SORT_NAME_ASCENDING.to_owned(),
                ..Default::default()
            },
            MenuItem {
                command: CONTEXT_SORT_BY_NAME_DESC_COMMAND,
                label: crate::l10n::tr("app.menu.sort_desc"),
                glyph: glyphs::K_SORT_NAME_DESCENDING.to_owned(),
                ..Default::default()
            },
        ];
        let type_children = vec![
            MenuItem {
                command: CONTEXT_SORT_BY_TYPE_COMMAND,
                label: crate::l10n::tr("app.menu.sort_asc"),
                glyph: glyphs::K_SORT_TYPE_ASCENDING.to_owned(),
                ..Default::default()
            },
            MenuItem {
                command: CONTEXT_SORT_BY_TYPE_DESC_COMMAND,
                label: crate::l10n::tr("app.menu.sort_desc"),
                glyph: glyphs::K_SORT_TYPE_DESCENDING.to_owned(),
                ..Default::default()
            },
        ];
        items.push(MenuItem {
            label: crate::l10n::tr("app.menu.sort_by"),
            glyph: glyphs::K_SORT.to_owned(),
            children: vec![
                MenuItem {
                    label: crate::l10n::tr("app.menu.sort_name"),
                    glyph: glyphs::K_SORT_NAME.to_owned(),
                    children: name_children,
                    ..Default::default()
                },
                MenuItem {
                    label: crate::l10n::tr("app.menu.sort_type"),
                    glyph: glyphs::K_SORT_TYPE.to_owned(),
                    children: type_children,
                    ..Default::default()
                },
            ],
            ..Default::default()
        });

        // Display settings.
        let current_spacing_percent = (self.icon_spacing_scale * 100.0).round() as i32;
        let mut spacing_children = Vec::new();
        for percent in [50, 70, 80, 90, 100, 110, 120, 130, 150, 200] {
            spacing_children.push(MenuItem {
                command: CONTEXT_SPACING_PRESET_FIRST + percent as u32,
                label: format!("{percent}%"),
                checked: current_spacing_percent == percent,
                ..Default::default()
            });
        }
        spacing_children.push(MenuItem {
            separator: true,
            ..Default::default()
        });
        spacing_children.push(MenuItem {
            command: CONTEXT_SPACING_INCREASE,
            label: crate::l10n::tr("app.menu.inc_spacing"),
            glyph: "\u{F109}".to_owned(),
            ..Default::default()
        });
        spacing_children.push(MenuItem {
            command: CONTEXT_SPACING_DECREASE,
            label: crate::l10n::tr("app.menu.dec_spacing"),
            glyph: "\u{EBD0}".to_owned(),
            ..Default::default()
        });

        let current_font_size = self.item_font_size.round() as i32;
        let font_size_children = vec![
            MenuItem {
                command: CONTEXT_FONT_SIZE_SMALL,
                label: crate::l10n::tr("app.menu.font_small"),
                checked: current_font_size == 12,
                ..Default::default()
            },
            MenuItem {
                command: CONTEXT_FONT_SIZE_MEDIUM,
                label: crate::l10n::tr("app.menu.font_medium"),
                checked: current_font_size == 15,
                ..Default::default()
            },
            MenuItem {
                command: CONTEXT_FONT_SIZE_LARGE,
                label: crate::l10n::tr("app.menu.font_large"),
                checked: current_font_size == 16,
                ..Default::default()
            },
        ];

        let weight_key = match self.item_font_weight {
            700 => "app.menu.font_weight_bold",
            400 => "app.menu.font_weight_light",
            _ => "app.menu.font_weight_medium",
        };
        let font_weight_children = vec![
            MenuItem {
                command: CONTEXT_FONT_WEIGHT_BOLD,
                label: crate::l10n::tr("app.menu.font_weight_bold_label"),
                checked: self.item_font_weight == 700,
                ..Default::default()
            },
            MenuItem {
                command: CONTEXT_FONT_WEIGHT_MEDIUM,
                label: crate::l10n::tr("app.menu.font_weight_medium_label"),
                checked: self.item_font_weight == 600,
                ..Default::default()
            },
            MenuItem {
                command: CONTEXT_FONT_WEIGHT_FINE,
                label: crate::l10n::tr("app.menu.font_weight_light_label"),
                checked: self.item_font_weight == 400,
                ..Default::default()
            },
        ];

        let display_children = vec![
            MenuItem {
                command: CONTEXT_GRID_ADJUSTMENT_MENU,
                label: {
                    let columns = snapshot.clicked_page.columns.to_string();
                    let rows = snapshot.clicked_page.rows.to_string();
                    crate::l10n::tr_format("app.menu.grid_adjust", &[&columns, &rows])
                },
                glyph: "\u{F0E2}".to_owned(),
                ..Default::default()
            },
            MenuItem {
                label: {
                    let percent = current_spacing_percent.to_string();
                    crate::l10n::tr_format("app.menu.icon_spacing_pct", &[&percent])
                },
                glyph: "\u{F0E2}".to_owned(),
                children: spacing_children,
                ..Default::default()
            },
            MenuItem {
                label: {
                    let size = current_font_size.to_string();
                    crate::l10n::tr_format("app.menu.title_font_size_pt", &[&size])
                },
                glyph: "\u{F031}".to_owned(),
                children: font_size_children,
                ..Default::default()
            },
            MenuItem {
                label: crate::l10n::tr(weight_key),
                glyph: "\u{F032}".to_owned(),
                children: font_weight_children,
                ..Default::default()
            },
            MenuItem {
                separator: true,
                ..Default::default()
            },
            MenuItem {
                command: CONTEXT_DISPLAY_APPEARANCE_MORE,
                label: crate::l10n::tr("app.menu.more_appearance_options"),
                glyph: "\u{F013}".to_owned(),
                ..Default::default()
            },
        ];
        items.push(MenuItem {
            label: crate::l10n::tr("app.menu.display_settings"),
            glyph: "\u{F01E}".to_owned(),
            children: display_children,
            ..Default::default()
        });

        // Add-widget submenu.
        items.push(MenuItem {
            label: crate::l10n::tr("app.menu.add_widget"),
            glyph: "\u{F136}".to_owned(),
            children: build_add_widget_menu_items(
                all_lua,
                &filter_lua_widget_menu_entries(all_lua, &state.search, state.filter()),
                state,
            ),
            ..Default::default()
        });

        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });

        self.append_background_page_menu(&mut items, snapshot);

        items.push(MenuItem {
            command: CONTEXT_PAGE_ADD,
            label: crate::l10n::tr("app.menu.add_page"),
            glyph: "\u{F109}".to_owned(),
            ..Default::default()
        });
        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_SETTINGS_COMMAND,
            label: crate::l10n::tr("app.menu.settings"),
            glyph: "\u{F013}".to_owned(),
            ..Default::default()
        });

        items
    }

    /// Legacy `ShowAddWidgetMenu`.
    pub(crate) fn show_add_widget_menu(&mut self, screen_point: POINT) {
        self.last_context_menu_screen_point = screen_point;
        let all = Rc::new(build_lua_widget_menu_entries());
        let state = Rc::new(RefCell::new(LuaMenuState::default()));
        let items = {
            let state = state.borrow();
            let filtered = filter_lua_widget_menu_entries(&all, &state.search, state.filter());
            build_add_widget_menu_items(&all, &filtered, &state)
        };

        let mut options = build_menu_options(self, screen_point);
        {
            let all = all.clone();
            let state = state.clone();
            options.on_command = Some(Box::new(move |command, current_items| {
                store_lua_menu_command(command, current_items, &all, &state, false)
            }));
        }
        {
            let all = all.clone();
            let state = state.clone();
            options.on_text_changed = Some(Box::new(move |command, text, current_items| {
                if command != CONTEXT_ADD_LUA_WIDGET_SEARCH {
                    return;
                }
                {
                    let mut state = state.borrow_mut();
                    state.search = text.to_owned();
                    state.page = 0;
                }
                *current_items = refresh_lua_menu(&all, &state);
            }));
        }

        let command = modern_menu::show(&items, options).command;
        self.restore_desktop_window_layer();
        self.dispatch_add_widget_menu_command(command, screen_point, &all, &state);
    }

    fn dispatch_add_widget_menu_command(
        &mut self,
        command: u32,
        screen_point: POINT,
        all: &[LuaWidgetMenuEntry],
        state: &Rc<RefCell<LuaMenuState>>,
    ) {
        if (CONTEXT_ADD_LUA_WIDGET_FIRST
            ..CONTEXT_ADD_LUA_WIDGET_FIRST + LUA_WIDGET_MENU_PAGE_SIZE as u32)
            .contains(&command)
        {
            let state = state.borrow();
            let filtered = filter_lua_widget_menu_entries(all, &state.search, state.filter());
            let index = state.page * LUA_WIDGET_MENU_PAGE_SIZE
                + usize::try_from(command - CONTEXT_ADD_LUA_WIDGET_FIRST).unwrap_or(0);
            if let Some(entry) = filtered.get(index) {
                self.add_lua_widget_at(screen_point, &entry.package_id);
            }
            return;
        }
        match command {
            CONTEXT_ADD_COLLECTION_WIDGET => self.add_collection_widget_at(screen_point),
            CONTEXT_ADD_COLLECTION_GROUP_WIDGET => {
                self.add_collection_group_widget_at(screen_point);
            }
            CONTEXT_ADD_FILE_GROUP_WIDGET => self.add_file_group_widget_at(screen_point),
            CONTEXT_ADD_FILE_CATEGORY_WIDGET => self.add_file_category_widget_at(screen_point),
            CONTEXT_ADD_FOLDER_MAPPING_WIDGET => self.add_folder_mapping_widget_at(screen_point),
            _ => {}
        }
    }

    /// Applies one grid-adjustment command; returns whether the menu stays open.
    fn apply_grid_adjustment_command(&mut self, command: u32) -> bool {
        if (CONTEXT_GRID_RECOMMENDED_169_FIRST..=CONTEXT_GRID_RECOMMENDED_169_LAST)
            .contains(&command)
            || (CONTEXT_GRID_RECOMMENDED_1610_FIRST..=CONTEXT_GRID_RECOMMENDED_1610_LAST)
                .contains(&command)
        {
            const MONITOR_SIZES: [f32; 5] = [15.0, 19.0, 24.0, 27.0, 34.0];
            let (first, aspect_height) = if command >= CONTEXT_GRID_RECOMMENDED_1610_FIRST {
                (CONTEXT_GRID_RECOMMENDED_1610_FIRST, 10)
            } else {
                (CONTEXT_GRID_RECOMMENDED_169_FIRST, 9)
            };
            let range_index = usize::try_from(command - first).unwrap_or(0);
            let inches = MONITOR_SIZES.get(range_index).copied().unwrap_or(27.0);
            let recommended =
                Self::calculate_recommended_grid_dimensions(16, aspect_height, inches);
            self.set_grid_dimensions(recommended.columns, recommended.rows);
            return true;
        }
        match command {
            CONTEXT_GRID_ADD_ROW => {
                self.adjust_grid_rows(1);
                true
            }
            CONTEXT_GRID_REMOVE_ROW => {
                self.adjust_grid_rows(-1);
                true
            }
            CONTEXT_GRID_ADD_COLUMN => {
                self.adjust_grid_columns(1);
                true
            }
            CONTEXT_GRID_REMOVE_COLUMN => {
                self.adjust_grid_columns(-1);
                true
            }
            _ => false,
        }
    }

    fn build_grid_adjustment_items(&self) -> Vec<MenuItem> {
        const MONITOR_RANGES: [(&str, f32); 5] = [
            ("app.menu.monitor_1316", 15.0),
            ("app.menu.monitor_1721", 19.0),
            ("app.menu.monitor_2225", 24.0),
            ("app.menu.monitor_2630", 27.0),
            ("app.menu.monitor_31plus", 34.0),
        ];
        let mut client_point = self.last_context_menu_screen_point;
        // SAFETY: plain coordinate conversion against the overlay.
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut client_point);
        }
        let page = self
            .grid_page_from_point(client_point)
            .map(|page| (page.columns, page.rows));

        let mut items = Vec::new();
        items.push(MenuItem {
            label: format!(
                "{}\t{} × {}",
                crate::l10n::tr("app.menu.grid_current_label"),
                page.map_or(0, |(columns, _)| columns),
                page.map_or(0, |(_, rows)| rows),
            ),
            enabled: false,
            ..Default::default()
        });
        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_GRID_ADD_ROW,
            label: crate::l10n::tr("app.menu.add_row"),
            glyph: "\u{F109}".to_owned(),
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_GRID_REMOVE_ROW,
            label: crate::l10n::tr("app.menu.remove_row"),
            glyph: "\u{EBD0}".to_owned(),
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_GRID_ADD_COLUMN,
            label: crate::l10n::tr("app.menu.add_col"),
            glyph: "\u{F109}".to_owned(),
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_GRID_REMOVE_COLUMN,
            label: crate::l10n::tr("app.menu.remove_col"),
            glyph: "\u{EBD0}".to_owned(),
            ..Default::default()
        });
        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });

        let append_recommended =
            |items: &mut Vec<MenuItem>, aspect_height: i32, first_command: u32, label: &str| {
                let mut children = Vec::new();
                for (index, (size_key, inches)) in MONITOR_RANGES.iter().enumerate() {
                    let recommended = Self::calculate_recommended_grid_dimensions(
                        16,
                        aspect_height,
                        *inches,
                    );
                    children.push(MenuItem {
                        command: first_command + index as u32,
                        label: format!(
                            "{}\t{} × {}",
                            crate::l10n::tr(size_key),
                            recommended.columns,
                            recommended.rows,
                        ),
                        glyph: "\u{F462}".to_owned(),
                        checked: page
                            .is_some_and(|(columns, rows)| {
                                columns == recommended.columns && rows == recommended.rows
                            }),
                        ..Default::default()
                    });
                }
                items.push(MenuItem {
                    label: label.to_owned(),
                    glyph: "\u{F462}".to_owned(),
                    children,
                    ..Default::default()
                });
            };
        append_recommended(
            &mut items,
            9,
            CONTEXT_GRID_RECOMMENDED_169_FIRST,
            &crate::l10n::tr("app.menu.recommend_169"),
        );
        append_recommended(
            &mut items,
            10,
            CONTEXT_GRID_RECOMMENDED_1610_FIRST,
            &crate::l10n::tr("app.menu.recommend_1610"),
        );
        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });
        items.push(MenuItem {
            command: CONTEXT_GRID_ADJUSTMENT_DONE,
            label: crate::l10n::tr("app.menu.end_adjust"),
            glyph: "\u{F294}".to_owned(),
            ..Default::default()
        });
        items
    }

    /// Legacy `ShowGridAdjustmentMenu`.
    pub(crate) fn show_grid_adjustment_menu(&mut self, screen_point: POINT, initial_command: u32) {
        if initial_command != 0 {
            self.apply_grid_adjustment_command(initial_command);
        }
        let items = self.build_grid_adjustment_items();
        let app_ptr = self.self_ptr.get();
        let mut options = build_menu_options(self, screen_point);
        options.on_command = Some(Box::new(move |command, current_items| {
            if app_ptr.is_null() {
                return false;
            }
            // SAFETY: the app lives in a Box for the whole message loop and
            // the menu runs inside that loop.
            let app = unsafe { &mut *app_ptr };
            if !app.apply_grid_adjustment_command(command) {
                return false;
            }
            *current_items = app.build_grid_adjustment_items();
            true
        }));
        modern_menu::show(&items, options);
        self.restore_desktop_window_layer();
    }

    /// Legacy `ShowBackgroundContextMenu`.
    pub(crate) fn show_background_context_menu(&mut self, screen_point: POINT) {
        self.last_context_menu_screen_point = screen_point;
        let all = Rc::new(build_lua_widget_menu_entries());
        let state = Rc::new(RefCell::new(LuaMenuState::default()));
        let snapshot = self.capture_background_menu_snapshot(screen_point);
        let items = self.build_background_menu_items(
            &all,
            &state.borrow(),
            &snapshot,
        );

        let mut options = build_menu_options(self, screen_point);
        {
            let all = all.clone();
            let state = state.clone();
            options.on_command = Some(Box::new(move |command, current_items| {
                store_lua_menu_command(command, current_items, &all, &state, true)
            }));
        }
        {
            let all = all.clone();
            let state = state.clone();
            options.on_text_changed = Some(Box::new(move |command, text, current_items| {
                if command != CONTEXT_ADD_LUA_WIDGET_SEARCH {
                    return;
                }
                {
                    let mut state = state.borrow_mut();
                    state.search = text.to_owned();
                    state.page = 0;
                }
                let _ = replace_add_widget_submenu(current_items, refresh_lua_menu(&all, &state));
            }));
        }

        let result = modern_menu::show(&items, options);
        self.restore_desktop_window_layer();
        self.dispatch_background_menu_command(result.command, screen_point, &result.item_screen_rect, &all, &state);
    }

    fn dispatch_background_menu_command(
        &mut self,
        command: u32,
        screen_point: POINT,
        item_screen_rect: &windows::Win32::Foundation::RECT,
        all: &[LuaWidgetMenuEntry],
        state: &Rc<RefCell<LuaMenuState>>,
    ) {
        if command >= CONTEXT_ADD_LUA_WIDGET_FIRST
            && command < CONTEXT_ADD_LUA_WIDGET_FIRST + LUA_WIDGET_MENU_PAGE_SIZE as u32
        {
            let state = state.borrow();
            let filtered = filter_lua_widget_menu_entries(all, &state.search, state.filter());
            let index = state.page * LUA_WIDGET_MENU_PAGE_SIZE
                + usize::try_from(command - CONTEXT_ADD_LUA_WIDGET_FIRST).unwrap_or(0);
            if let Some(entry) = filtered.get(index) {
                self.add_lua_widget_at(screen_point, &entry.package_id);
            }
            return;
        }
        if (CONTEXT_SPACING_PRESET_FIRST..=CONTEXT_SPACING_PRESET_FIRST + 200).contains(&command) {
            self.set_icon_spacing((command - CONTEXT_SPACING_PRESET_FIRST) as f32 / 100.0);
            return;
        }
        if (CONTEXT_PAGE_JUMP_FIRST..=CONTEXT_PAGE_JUMP_LAST).contains(&command) {
            let page_index = i32::try_from(command - CONTEXT_PAGE_JUMP_FIRST).unwrap_or(0);
            if page_index >= 0 && (page_index as usize) < self.saved_page_ids.len() {
                let visible_page_count = self.saved_page_ids.len().min(self.grid_pages.len()) as i32;
                self.jump_to_page_offset(page_index - (visible_page_count - 1));
            }
            return;
        }
        match command {
            CONTEXT_REFRESH_COMMAND => self.reload_items(),
            CONTEXT_SORT_BY_NAME_COMMAND => self.sort_icons_by_name(true),
            CONTEXT_SORT_BY_NAME_DESC_COMMAND => self.sort_icons_by_name(false),
            CONTEXT_SORT_BY_TYPE_COMMAND => self.sort_icons_by_type(true),
            CONTEXT_SORT_BY_TYPE_DESC_COMMAND => self.sort_icons_by_type(false),
            CONTEXT_GRID_ADJUSTMENT_MENU => {
                let anchor = if crate::utils::is_rect_empty_rect(item_screen_rect) {
                    screen_point
                } else {
                    POINT {
                        x: item_screen_rect.left,
                        y: item_screen_rect.top,
                    }
                };
                self.show_grid_adjustment_menu(anchor, 0);
            }
            CONTEXT_GRID_ADD_ROW
            | CONTEXT_GRID_REMOVE_ROW
            | CONTEXT_GRID_ADD_COLUMN
            | CONTEXT_GRID_REMOVE_COLUMN => {
                self.show_grid_adjustment_menu(screen_point, command);
            }
            CONTEXT_SPACING_INCREASE => self.adjust_icon_spacing(0.1),
            CONTEXT_SPACING_DECREASE => self.adjust_icon_spacing(-0.1),
            CONTEXT_PIN_FIRST_PAGE => self.toggle_first_page_pin(screen_point),
            CONTEXT_PIN_LAST_PAGE => self.toggle_last_page_pin(screen_point),
            CONTEXT_ADD_COLLECTION_WIDGET => self.add_collection_widget_at(screen_point),
            CONTEXT_ADD_COLLECTION_GROUP_WIDGET => {
                self.add_collection_group_widget_at(screen_point);
            }
            CONTEXT_ADD_FILE_GROUP_WIDGET => self.add_file_group_widget_at(screen_point),
            CONTEXT_ADD_FILE_CATEGORY_WIDGET => self.add_file_category_widget_at(screen_point),
            CONTEXT_ADD_FOLDER_MAPPING_WIDGET => self.add_folder_mapping_widget_at(screen_point),
            CONTEXT_NEW_MENU => {
                let mut desktop_path = [0u16; 260];
                // SAFETY: the buffer is writable and correctly sized.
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
                    let path = String::from_utf16_lossy(&desktop_path[..length]);
                    self.show_new_menu_and_invoke(screen_point, &path);
                    self.reload_items();
                }
            }
            CONTEXT_PASTE_COMMAND => {
                let _ = self.paste_clipboard_to_desktop();
            }
            CONTEXT_MORE_COMMAND => self.show_desktop_background_context_menu(screen_point),
            CONTEXT_SETTINGS_COMMAND => self.show_settings_window(),
            CONTEXT_FONT_SIZE_SMALL => self.set_item_font_size(12.0),
            CONTEXT_FONT_SIZE_MEDIUM => self.set_item_font_size(15.0),
            CONTEXT_FONT_SIZE_LARGE => self.set_item_font_size(16.0),
            CONTEXT_FONT_WEIGHT_BOLD => self.set_item_font_weight(700),
            CONTEXT_FONT_WEIGHT_MEDIUM => self.set_item_font_weight(600),
            CONTEXT_FONT_WEIGHT_FINE => self.set_item_font_weight(400),
            CONTEXT_DISPLAY_APPEARANCE_MORE => self.show_settings_window(),
            CONTEXT_PAGE_PREV => self.navigate_page_offset(-1),
            CONTEXT_PAGE_NEXT => self.navigate_page_offset(1),
            CONTEXT_PAGE_ADD => self.add_new_page(),
            _ => {}
        }
    }
}
