//! Port of the legacy `app_background_menu.cpp` module: grid adjustment and
//! desktop-background context menus.
//!
//! The component-preview flyout opens from the add-widget menu rows; the Lua
//! runtime preview engine is wired once the Lua runtime port lands.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use windows::Win32::Foundation::{FILETIME, POINT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_MAP_OPTIONS_READ,
    D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::Shell::{SHGetSpecialFolderPathW, CSIDL_DESKTOPDIRECTORY};

use crate::app::app_context_commands::*;
use crate::app::desktop_app::DesktopApp;
use crate::component_preview::{
    ApplyKind, ApplySettings, ApplyHandler, Bitmap as PreviewBitmap, Card as PreviewCard,
    CardRender, Model as PreviewModel, OptionSetting, PreviewOption, Window as PreviewWindow,
};
use crate::constants::{CELL_WIDTH, MIN_CELL_HEIGHT};
use crate::core::item::ItemRenderHost;
use crate::menu_fluent_glyphs as glyphs;
use crate::modern_menu::{self, Appearance, HoverInfo, MenuItem, MenuOptions};
use crate::search_match::{name_matches_query, name_search_match_rank};
use crate::types::{
    DesktopWidget, DesktopWidgetType, FolderEntry, GridCell, GridPage, GridSpan,
};
use crate::utils::{calculate_widget_cell_scale, is_rect_empty_rect, make_rect};
use crate::widget_preview_scene::{WidgetPreviewItem, WidgetPreviewScene, WidgetRenderOptions};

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
    app.configure_modern_menu_event_pump(&mut options);
    options
}

/// Shared state between the add-widget menu callbacks and the preview window.
#[derive(Default)]
struct PreviewMenuShared {
    window: PreviewWindow,
    cache_command: u32,
    cache_package: String,
    cache: PreviewModel,
    anchor: HoverInfo,
    apply: Option<ApplySettings>,
}

impl PreviewMenuShared {
    /// Clears the cached preview model, optionally closing the window.
    fn reset_cache(&mut self, close_window: bool) {
        if close_window {
            self.window.close();
        }
        self.cache_command = 0;
        self.cache_package.clear();
        self.cache = PreviewModel::default();
    }
}

fn preview_apply_handler(shared: Rc<RefCell<PreviewMenuShared>>) -> ApplyHandler {
    Box::new(move |settings| {
        shared.borrow_mut().apply = Some(settings.clone());
        modern_menu::dismiss_active();
    })
}

fn preview_option(
    setting: OptionSetting,
    label_key: &str,
    off_key: &str,
    on_key: &str,
) -> PreviewOption {
    PreviewOption {
        setting,
        label: crate::l10n::tr(label_key),
        off_label: crate::l10n::tr(off_key),
        on_label: crate::l10n::tr(on_key),
    }
}

/// Builds the preview scene and cards for the add-widget menu.
struct PreviewBuilder<'a> {
    app: &'a DesktopApp,
    preview_page: Option<GridPage>,
    preview_cell: GridCell,
    appearance_key: String,
    model: PreviewModel,
}

impl PreviewBuilder<'_> {
    /// Legacy `makeScene`.
    fn make_scene(&self, applications: bool) -> Rc<RefCell<WidgetPreviewScene>> {
        let file_titles = [
            crate::l10n::tr("app.widget_preview.item_travel_plans"),
            crate::l10n::tr("app.widget_preview.item_seaside_sunset"),
            crate::l10n::tr("app.widget_preview.item_reading_list"),
            crate::l10n::tr("app.widget_preview.item_weekend_photos"),
            crate::l10n::tr("app.widget_preview.item_home_budget"),
            crate::l10n::tr("app.widget_preview.item_favorite_cafe"),
            crate::l10n::tr("app.widget_preview.item_birthday_list"),
            crate::l10n::tr("app.widget_preview.item_travel_photos"),
            crate::l10n::tr("app.widget_preview.item_fitness_notes"),
            crate::l10n::tr("app.widget_preview.item_mountain_view"),
            crate::l10n::tr("app.widget_preview.item_restaurants"),
            crate::l10n::tr("app.widget_preview.item_city_lights"),
        ];
        let application_titles = [
            crate::l10n::tr("app.widget_preview.app_music"),
            crate::l10n::tr("app.widget_preview.app_maps"),
            crate::l10n::tr("app.widget_preview.app_photos"),
            crate::l10n::tr("app.widget_preview.app_mail"),
            crate::l10n::tr("app.widget_preview.app_calendar"),
            crate::l10n::tr("app.widget_preview.app_weather"),
            crate::l10n::tr("app.widget_preview.app_notes"),
            crate::l10n::tr("app.widget_preview.app_podcasts"),
            crate::l10n::tr("app.widget_preview.app_books"),
            crate::l10n::tr("app.widget_preview.app_calculator"),
            crate::l10n::tr("app.widget_preview.app_camera"),
            crate::l10n::tr("app.widget_preview.app_browser"),
        ];
        let mut scene = WidgetPreviewScene::default();
        for index in 0..12usize {
            let glyph = char::from_u32('A' as u32 + index as u32)
                .map(String::from)
                .unwrap_or_default();
            let item = WidgetPreviewItem {
                key: format!("__preview_item_{glyph}"),
                glyph,
                title: if applications {
                    application_titles[index].clone()
                } else {
                    file_titles[index].clone()
                },
                category_id: if applications {
                    "others".to_owned()
                } else if index % 2 == 0 {
                    "documents".to_owned()
                } else {
                    "images".to_owned()
                },
                date_group: if index < 3 {
                    "today".to_owned()
                } else {
                    "earlier".to_owned()
                },
                directory: !applications && (index == 3 || index == 7),
            };
            scene.add_item(item);
        }
        let bitmap_size = self.preview_page.as_ref().map_or(128, |page| {
            (self.app.get_grid_page_item_icon_size(page) * 2).max(64)
        });
        scene.prepare_placeholder_models(bitmap_size, self.app.is_light_content_theme());
        Rc::new(RefCell::new(scene))
    }

    /// Legacy `fillItemKeys`.
    fn fill_item_keys(widget: &mut DesktopWidget, scene: &WidgetPreviewScene, count: usize) {
        let items = scene.items();
        let limit = count.min(items.len());
        for item in &items[..limit] {
            widget.item_keys.push(item.key.clone());
        }
    }

    /// Legacy `addCard`.
    #[allow(clippy::too_many_arguments)]
    fn add_card(
        &mut self,
        title_key: &str,
        description_key: Option<&str>,
        mode_key: &str,
        scene: Rc<RefCell<WidgetPreviewScene>>,
        mut root: DesktopWidget,
        storage: HashMap<String, String>,
    ) {
        root.id = format!("__component_preview_{mode_key}");
        root.selected = false;
        root.show_title = true;
        if let Some(page) = self.preview_page.as_ref() {
            root.grid_span.columns = root.grid_span.columns.clamp(1, page.columns.max(1));
            root.grid_span.rows = root.grid_span.rows.clamp(1, page.rows.max(1));
            root.grid_cell = self.preview_cell.clone();
            root.grid_cell.page_id = page.id.clone();
            root.grid_cell.column = root
                .grid_cell
                .column
                .clamp(0, (page.columns - root.grid_span.columns).max(0));
            root.grid_cell.row = root
                .grid_cell
                .row
                .clamp(0, (page.rows - root.grid_span.rows).max(0));
            root.cell_scale = calculate_widget_cell_scale(page.cell_width, page.cell_height);
            root.bounds =
                crate::app::grid_geometry::get_grid_rect(&self.app.grid_pages, &root.grid_cell, root.grid_span);
        } else {
            root.grid_cell = GridCell::default();
            root.cell_scale = 1.0;
            root.bounds = make_rect(
                0,
                0,
                root.grid_span.columns.max(1) * CELL_WIDTH,
                root.grid_span.rows.max(1) * MIN_CELL_HEIGHT,
            );
        }
        let desktop_frame = self.app.get_standalone_widget_frame_rect(&root);
        let root_id = root.id.clone();
        let (columns, rows, cell_scale, widget_type, package_id, list_mode, scroll_container_mode,
            date_headers, show_file_categories, show_search_box) = {
            let mut scene_ref = scene.borrow_mut();
            let added = scene_ref.add_widget(root);
            (
                added.grid_span.columns.max(1),
                added.grid_span.rows.max(1),
                added.cell_scale,
                added.widget_type,
                added.package_id.clone(),
                added.list_mode,
                added.scroll_container_mode,
                added.date_headers,
                added.show_file_categories,
                added.show_search_box,
            )
        };
        let preview_width = (desktop_frame.right - desktop_frame.left).max(1);
        let preview_height = (desktop_frame.bottom - desktop_frame.top).max(1);
        let page_key = self
            .preview_page
            .as_ref()
            .map_or("fallback", |page| page.id.as_str());
        let appearance_key = self.appearance_key.clone();
        let app_ptr = self.app.self_ptr.get();
        let scene_for_render = scene.clone();
        let root_id_for_render = root_id.clone();
        let render: CardRender = Box::new(
            move |width: i32,
                  height: i32,
                  dpi: u32,
                  settings: &ApplySettings,
                  hovered: bool|
                  -> PreviewBitmap {
                if let Some(preview) = scene_for_render.borrow_mut().find_widget(&root_id_for_render) {
                    preview.list_mode = settings.list_mode;
                    preview.scroll_container_mode = settings.scroll_container_mode;
                    preview.date_headers = settings.date_headers;
                    preview.show_file_categories = settings.show_file_categories;
                    preview.show_search_box = settings.show_search_box;
                }
                if app_ptr.is_null() {
                    return PreviewBitmap::default();
                }
                // SAFETY: the app outlives the preview window and this callback.
                unsafe {
                    (*app_ptr).render_widget_menu_preview(
                        &scene_for_render,
                        &root_id_for_render,
                        &storage,
                        width,
                        height,
                        dpi,
                        hovered,
                    )
                }
            },
        );
        let description = description_key
            .filter(|key| !key.is_empty())
            .map_or_else(String::new, crate::l10n::tr);
        let mut card = PreviewCard {
            title: crate::l10n::tr(title_key),
            description,
            size_label: crate::l10n::tr_format(
                "app.widget_preview.size",
                &[&columns.to_string(), &rows.to_string()],
            ),
            columns,
            rows,
            preview_width,
            preview_height,
            cache_key: format!(
                "{mode_key}:{appearance_key}:{page_key}:{preview_width}x{preview_height}:{cell_scale}"
            ),
            render: Some(Rc::new(RefCell::new(render))),
            apply_settings: ApplySettings::default(),
            options: Vec::new(),
        };
        card.apply_settings.kind = match widget_type {
            DesktopWidgetType::Collection => ApplyKind::Collection,
            DesktopWidgetType::CollectionGroup => ApplyKind::CollectionGroup,
            DesktopWidgetType::FileGroup => ApplyKind::FileGroup,
            DesktopWidgetType::FileCategories => ApplyKind::FileCategories,
            DesktopWidgetType::FolderMapping => ApplyKind::FolderMapping,
            DesktopWidgetType::LuaScript => ApplyKind::LuaScript,
            _ => ApplyKind::None,
        };
        card.apply_settings.package_id = package_id;
        card.apply_settings.columns = card.columns;
        card.apply_settings.rows = card.rows;
        card.apply_settings.list_mode = list_mode;
        card.apply_settings.scroll_container_mode = scroll_container_mode;
        card.apply_settings.date_headers = date_headers;
        card.apply_settings.show_file_categories = show_file_categories;
        card.apply_settings.show_search_box = show_search_box;
        self.model.cards.push(card);
    }
}

/// Legacy `showPreview` lambda shared by both add-widget menus.
fn show_widget_preview_for_command(
    app_ptr: *mut DesktopApp,
    shared_rc: &Rc<RefCell<PreviewMenuShared>>,
    all: &[LuaWidgetMenuEntry],
    state: &Rc<RefCell<LuaMenuState>>,
    preview_command: u32,
) -> bool {
    let add_command = add_command_for_preview_command(preview_command);
    if add_command == 0 {
        return false;
    }
    let mut package_id = String::new();
    if (CONTEXT_ADD_LUA_WIDGET_FIRST
        ..CONTEXT_ADD_LUA_WIDGET_FIRST + LUA_WIDGET_MENU_PAGE_SIZE as u32)
        .contains(&add_command)
    {
        let state = state.borrow();
        let filtered = filter_lua_widget_menu_entries(all, &state.search, state.filter());
        let index = state.page * LUA_WIDGET_MENU_PAGE_SIZE
            + usize::try_from(add_command - CONTEXT_ADD_LUA_WIDGET_FIRST).unwrap_or(0);
        if index >= filtered.len() {
            return true;
        }
        package_id = filtered[index].package_id.clone();
    }

    let mut shared = shared_rc.borrow_mut();
    if add_command != shared.cache_command || package_id != shared.cache_package {
        shared.cache_command = add_command;
        shared.cache_package = package_id.clone();
        if app_ptr.is_null() {
            shared.cache = PreviewModel::default();
        } else {
            // SAFETY: the app outlives the modal menu loop.
            shared.cache = unsafe {
                (*app_ptr).build_add_widget_menu_preview(add_command, &package_id)
            };
        }
    }
    if !shared.cache.is_empty() && !app_ptr.is_null() {
        let model = shared.cache.clone();
        let anchor = shared.anchor;
        // SAFETY: the app outlives the modal menu loop.
        let (owner, dpi, light_theme, appearance_style) = unsafe {
            (
                (*app_ptr).hwnd,
                (*app_ptr).menu_dpi,
                (*app_ptr).menu_light_theme,
                (*app_ptr).menu_appearance_style,
            )
        };
        let appearance =
            Appearance::from_index(usize::try_from(appearance_style).unwrap_or(0));
        let on_apply = preview_apply_handler(shared_rc.clone());
        shared.window.show(
            model,
            anchor.popup_screen_rect,
            owner,
            dpi,
            light_theme,
            Some(on_apply),
            anchor.item_screen_rect,
            appearance,
        );
    }
    true
}

/// Legacy `onCommand`/`onTextChanged` Lua pagination and filter handling.
#[allow(clippy::too_many_arguments)]
fn handle_lua_menu_command(
    app_ptr: *mut DesktopApp,
    command: u32,
    current_items: &mut Vec<MenuItem>,
    all: &Rc<Vec<LuaWidgetMenuEntry>>,
    state: &Rc<RefCell<LuaMenuState>>,
    replace_submenu: bool,
    preview: Option<&Rc<RefCell<PreviewMenuShared>>>,
) -> bool {
    if let Some(preview) = preview {
        if show_widget_preview_for_command(app_ptr, preview, all, state, command) {
            return true;
        }
    }
    if (CONTEXT_ADD_LUA_WIDGET_FILTER_ALL..=CONTEXT_ADD_LUA_WIDGET_FILTER_DEVELOPMENT)
        .contains(&command)
    {
        let filter = match command - CONTEXT_ADD_LUA_WIDGET_FILTER_ALL {
            1 => LuaWidgetMenuFilter::Builtin,
            2 => LuaWidgetMenuFilter::Installed,
            3 => LuaWidgetMenuFilter::Development,
            _ => LuaWidgetMenuFilter::All,
        };
        {
            let mut state = state.borrow_mut();
            state.filter = Some(filter);
            state.page = 0;
        }
        if let Some(preview) = preview {
            preview.borrow_mut().reset_cache(true);
        }
        let replacement = refresh_lua_menu(all, state);
        return if replace_submenu {
            replace_add_widget_submenu(current_items, replacement)
        } else {
            *current_items = replacement;
            true
        };
    }
    let page_count = {
        let state = state.borrow();
        let filtered = filter_lua_widget_menu_entries(all, &state.search, state.filter());
        lua_widget_menu_page_count(filtered.len())
    };
    {
        let mut state = state.borrow_mut();
        if command == CONTEXT_ADD_LUA_WIDGET_PREVIOUS_PAGE && state.page > 0 {
            state.page -= 1;
        } else if command == CONTEXT_ADD_LUA_WIDGET_NEXT_PAGE && state.page + 1 < page_count {
            state.page += 1;
        } else {
            return false;
        }
    }
    if let Some(preview) = preview {
        preview.borrow_mut().reset_cache(false);
    }
    let replacement = refresh_lua_menu(all, state);
    if replace_submenu {
        replace_add_widget_submenu(current_items, replacement)
    } else {
        *current_items = replacement;
        true
    }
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
                glyph: "\u{F601}".to_owned(),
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
                glyph: "\u{F15B}".to_owned(),
                ..Default::default()
            });
        }
        if snapshot.page_offset < snapshot.max_offset {
            items.push(MenuItem {
                command: CONTEXT_PAGE_NEXT,
                label: crate::l10n::tr("app.menu.next_page"),
                glyph: "\u{F181}".to_owned(),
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
            glyph: "\u{E824}".to_owned(),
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
            glyph: "\u{F2D5}".to_owned(),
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
            glyph: "\u{F13D}".to_owned(),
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
                glyph: "\u{F462}".to_owned(),
                ..Default::default()
            },
            MenuItem {
                label: {
                    let percent = current_spacing_percent.to_string();
                    crate::l10n::tr_format("app.menu.icon_spacing_pct", &[&percent])
                },
                glyph: "\u{EC45}".to_owned(),
                children: spacing_children,
                ..Default::default()
            },
            MenuItem {
                label: {
                    let size = current_font_size.to_string();
                    crate::l10n::tr_format("app.menu.title_font_size_pt", &[&size])
                },
                glyph: "\u{F7E4}".to_owned(),
                children: font_size_children,
                ..Default::default()
            },
            MenuItem {
                label: crate::l10n::tr(weight_key),
                glyph: "\u{F7A4}".to_owned(),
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
                glyph: "\u{F6A9}".to_owned(),
                ..Default::default()
            },
        ];
        items.push(MenuItem {
            label: crate::l10n::tr("app.menu.display_settings"),
            glyph: "\u{F587}".to_owned(),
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
            glyph: "\u{F6A9}".to_owned(),
            ..Default::default()
        });

        items
    }

    /// Legacy `RenderWidgetMenuPreview`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_widget_menu_preview(
        &self,
        scene: &Rc<RefCell<WidgetPreviewScene>>,
        root_widget_id: &str,
        _preview_storage: &HashMap<String, String>,
        width: i32,
        height: i32,
        dpi: u32,
        hovered: bool,
    ) -> PreviewBitmap {
        let Some(device) = self.d2d_device.as_ref() else {
            return PreviewBitmap::default();
        };
        if self.dwrite_factory.is_none() || width <= 0 || height <= 0 {
            return PreviewBitmap::default();
        }
        let data_ptr: *mut DesktopWidget =
            match scene.borrow_mut().find_widget(root_widget_id) {
                Some(widget) => widget as *mut DesktopWidget,
                None => return PreviewBitmap::default(),
            };
        let lua_engine = self.widget_engine.as_ref().map(|engine| {
            engine.as_ref() as *const crate::widget_engine::WidgetEngine
                as *mut crate::widget_engine::WidgetEngine
                as *mut dyn crate::widgets::lua_script::LuaWidgetEngine
        });
        let mut result = PreviewBitmap {
            width,
            height,
            pixels: Vec::new(),
        };
        let Ok(context) = (unsafe { device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) })
        else {
            return PreviewBitmap::default();
        };
        let target_properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let size = D2D_SIZE_U {
            width: width as u32,
            height: height as u32,
        };
        let Ok(target) =
            (unsafe { context.CreateBitmap(size, None, 0, &target_properties) })
        else {
            return PreviewBitmap::default();
        };
        // SAFETY: plain D2D target configuration.
        unsafe {
            context.SetTarget(&target);
            let render_dpi = if dpi == 0 { 96 } else { dpi } as f32;
            context.SetDpi(render_dpi, render_dpi);
            context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
            (*data_ptr).selected = false;
        }
        // SAFETY: the scene owns the widget data.
        let desktop_frame = self.get_standalone_widget_frame_rect(unsafe { &*data_ptr });
        if is_rect_empty_rect(&desktop_frame)
            || desktop_frame.right - desktop_frame.left != width
            || desktop_frame.bottom - desktop_frame.top != height
        {
            return PreviewBitmap::default();
        }
        let app_ptr = self.self_ptr.get();
        let widget_app = if app_ptr.is_null() {
            None
        } else {
            Some(app_ptr as *mut dyn crate::widgets::widget_base::WidgetApp)
        };
        let Some(mut widget) =
            crate::widgets::widget_base::create_widget(Some(data_ptr), widget_app)
        else {
            return PreviewBitmap::default();
        };
        // 显式限定 RefMut 的作用域：直接写在 let 初始化里会被延长到函数末尾，
        // 之后 1403 行的 scene.borrow() 就会因“already mutably borrowed”panic。
        let scene_ptr: *mut WidgetPreviewScene = {
            let mut scene_guard = scene.borrow_mut();
            &mut *scene_guard as *mut _
        };
        // SAFETY: plain D2D draw batch against the off-screen target.
        unsafe {
            context.BeginDraw();
        }
        let clear = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        // SAFETY: plain D2D clear.
        unsafe {
            context.Clear(Some(&clear));
        }
        let transform = windows_numerics::Matrix3x2::translation(
            -desktop_frame.left as f32,
            -desktop_frame.top as f32,
        );
        // SAFETY: plain D2D transform update.
        unsafe {
            context.SetTransform(&transform);
        }
        let options = WidgetRenderOptions {
            preview_scene: Some(scene_ptr),
            lua_engine,
            pointer: if hovered {
                POINT {
                    x: (desktop_frame.left + desktop_frame.right) / 2,
                    y: (desktop_frame.top + desktop_frame.bottom) / 2,
                }
            } else {
                POINT {
                    x: -32000,
                    y: -32000,
                }
            },
            frame: desktop_frame,
            interactive: true,
            register_backdrop: false,
        };
        widget.draw_preview(&context, desktop_frame, &options);
        let draw_result = unsafe { context.EndDraw(None, None) };
        // SAFETY: restore context state after the preview batch.
        unsafe {
            context.SetTransform(&windows_numerics::Matrix3x2::identity());
            context.SetTarget(None::<&windows::Win32::Graphics::Direct2D::ID2D1Image>);
        }
        let keys: Vec<String> = scene
            .borrow()
            .items()
            .iter()
            .map(|sample| sample.key.clone())
            .collect();
        {
            let mut scene_ref = scene.borrow_mut();
            for key in keys {
                if let Some(item) = scene_ref.find_desktop_item(&key) {
                    if let Some(bitmap) = &item.icon_bitmap {
                        self.erase_d2d_icon_cache_for_bitmap(bitmap.handle());
                    }
                }
                if let Some(entry) = scene_ref.find_folder_entry(&key) {
                    if let Some(bitmap) = &entry.icon_bitmap {
                        self.erase_d2d_icon_cache_for_bitmap(bitmap.handle());
                    }
                }
            }
        }
        if draw_result.is_err() {
            return PreviewBitmap::default();
        }

        let read_properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let Ok(readback) =
            (unsafe { context.CreateBitmap(size, None, 0, &read_properties) })
        else {
            return PreviewBitmap::default();
        };
        // SAFETY: copies the rendered target into the CPU-readable bitmap.
        if unsafe { readback.CopyFromBitmap(None, &target, None) }.is_err() {
            return PreviewBitmap::default();
        }
        // SAFETY: maps the readback bitmap for CPU access.
        let Ok(mapped) = (unsafe { readback.Map(D2D1_MAP_OPTIONS_READ) }) else {
            return PreviewBitmap::default();
        };
        result
            .pixels
            .resize(width as usize * height as usize, 0);
        let row_bytes = width as usize * std::mem::size_of::<u32>();
        // SAFETY: the mapped buffer holds `height` rows of `mapped.pitch` bytes.
        unsafe {
            for row in 0..height as usize {
                let source = mapped.bits.add(row * mapped.pitch as usize);
                let destination = (result.pixels.as_mut_ptr() as *mut u8).add(row * row_bytes);
                std::ptr::copy_nonoverlapping(source, destination, row_bytes);
            }
            let _ = readback.Unmap();
        }
        result
    }

    /// Legacy `BuildAddWidgetMenuPreview`.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn build_add_widget_menu_preview(
        &self,
        command: u32,
        package_id: &str,
    ) -> PreviewModel {
        let mut preview_point = self.last_context_menu_screen_point;
        // SAFETY: plain coordinate conversion against the overlay.
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut preview_point);
        }
        let mut preview_page = self.grid_page_from_point(preview_point).cloned();
        let mut preview_cell = self.cell_from_point(preview_point);
        if preview_page.is_none() {
            preview_page = self.get_first_page_grid_page().cloned();
            if let Some(page) = preview_page.as_ref() {
                preview_cell.page_id = page.id.clone();
                preview_cell.column = 0;
                preview_cell.row = 0;
            }
        }
        let appearance = ItemRenderHost::resolved_personalization(self);
        let appearance_key = format!(
            "{}:{}:{:.6}:{:.6}:{:.6}:{:.6}:{:.6}:{:.6}:{:.6}:{:.6}:{}:{}:{}",
            self.menu_dpi,
            i32::from(self.menu_light_theme),
            appearance.widget_bg_r,
            appearance.widget_bg_g,
            appearance.widget_bg_b,
            appearance.widget_alpha,
            appearance.widget_border_alpha,
            appearance.corner_radius,
            appearance.bar_height,
            appearance.categorized_tab_font_size,
            i32::from(appearance.glass_enabled),
            i32::from(appearance.acrylic_enabled),
            appearance.content_theme,
        );
        let mut builder = PreviewBuilder {
            app: self,
            preview_page,
            preview_cell,
            appearance_key,
            model: PreviewModel {
                resize_hint: crate::l10n::tr("app.widget_preview.resize_hint"),
                apply_label: crate::l10n::tr("app.widget_preview.add_to_desktop"),
                ..Default::default()
            },
        };
        let layout_option = || {
            preview_option(
                OptionSetting::ListMode,
                "app.widget_preview.setting_layout",
                "app.widget_preview.mode_icons",
                "app.widget_preview.mode_list",
            )
        };
        let collection_mode_option = || {
            preview_option(
                OptionSetting::ScrollContainerMode,
                "app.widget_preview.setting_collection_mode",
                "app.widget_preview.mode_large_folder",
                "app.widget_preview.mode_scroll_container",
            )
        };
        let date_headers_option = || {
            preview_option(
                OptionSetting::DateHeaders,
                "app.widget_preview.setting_date_headers",
                "app.widget_preview.setting_hide",
                "app.widget_preview.setting_show",
            )
        };
        let category_tabs_option = || {
            preview_option(
                OptionSetting::ShowFileCategories,
                "app.widget_preview.setting_category_tabs",
                "app.widget_preview.setting_hide",
                "app.widget_preview.setting_show",
            )
        };
        let search_box_option = || {
            preview_option(
                OptionSetting::ShowSearchBox,
                "app.widget_preview.setting_search_box",
                "app.widget_preview.setting_hide",
                "app.widget_preview.setting_show",
            )
        };

        match command {
            CONTEXT_ADD_COLLECTION_WIDGET => {
                builder.model.title = crate::l10n::tr("app.menu.collection");
                builder.model.introduction =
                    crate::l10n::tr("app.widget_preview.collection_intro");
                let compact_scene = builder.make_scene(true);
                let mut compact = DesktopWidget {
                    widget_type: DesktopWidgetType::Collection,
                    title: builder.model.title.clone(),
                    grid_span: GridSpan {
                        columns: 1,
                        rows: 1,
                    },
                    ..Default::default()
                };
                PreviewBuilder::fill_item_keys(&mut compact, &compact_scene.borrow(), 5);
                builder.add_card(
                    "app.widget_preview.collection_compact",
                    Some("app.widget_preview.collection_compact_hint"),
                    "collection:compact",
                    compact_scene,
                    compact,
                    HashMap::new(),
                );

                let scroll_grid_scene = builder.make_scene(true);
                let mut scroll_grid = DesktopWidget {
                    widget_type: DesktopWidgetType::Collection,
                    title: builder.model.title.clone(),
                    grid_span: GridSpan {
                        columns: 3,
                        rows: 3,
                    },
                    ..Default::default()
                };
                PreviewBuilder::fill_item_keys(&mut scroll_grid, &scroll_grid_scene.borrow(), 12);
                builder.add_card(
                    "app.widget_preview.collection_scroll_grid",
                    Some("app.widget_preview.collection_scroll_grid_hint"),
                    "collection:scroll-grid",
                    scroll_grid_scene,
                    scroll_grid,
                    HashMap::new(),
                );
                if let Some(card) = builder.model.cards.last_mut() {
                    card.options = vec![collection_mode_option(), layout_option()];
                }
                return builder.model;
            }
            CONTEXT_ADD_FILE_CATEGORY_WIDGET => {
                builder.model.title = crate::l10n::tr("app.menu.file_categories");
                builder.model.introduction =
                    crate::l10n::tr("app.widget_preview.file_categories_intro");
                let grid_scene = builder.make_scene(false);
                let mut grid = DesktopWidget {
                    widget_type: DesktopWidgetType::FileCategories,
                    title: builder.model.title.clone(),
                    grid_span: GridSpan {
                        columns: 3,
                        rows: 3,
                    },
                    active_category_id: "documents".to_owned(),
                    show_file_categories: true,
                    show_search_box: true,
                    ..Default::default()
                };
                PreviewBuilder::fill_item_keys(&mut grid, &grid_scene.borrow(), 8);
                builder.add_card(
                    "app.widget_preview.category_grid",
                    Some("app.widget_preview.category_grid_hint"),
                    "categories:grid",
                    grid_scene,
                    grid,
                    HashMap::new(),
                );
                if let Some(card) = builder.model.cards.last_mut() {
                    card.options = vec![
                        layout_option(),
                        date_headers_option(),
                        category_tabs_option(),
                        search_box_option(),
                    ];
                }
                return builder.model;
            }
            CONTEXT_ADD_FOLDER_MAPPING_WIDGET => {
                builder.model.title = crate::l10n::tr("app.menu.folder_mapping");
                builder.model.introduction =
                    crate::l10n::tr("app.widget_preview.folder_mapping_intro");
                let grid_scene = builder.make_scene(false);
                // SAFETY: plain system time query.
                let now = unsafe { GetSystemTimeAsFileTime() };
                let entries: Vec<FolderEntry> = {
                    let scene_ref = grid_scene.borrow();
                    scene_ref
                        .items()
                        .iter()
                        .enumerate()
                        .map(|(index, item)| FolderEntry {
                            name: item.title.clone(),
                            full_path: item.key.clone(),
                            is_directory: item.directory,
                            last_write_time: if index < 3 {
                                now
                            } else {
                                FILETIME::default()
                            },
                            ..Default::default()
                        })
                        .collect()
                };
                let grid = DesktopWidget {
                    widget_type: DesktopWidgetType::FolderMapping,
                    title: builder.model.title.clone(),
                    grid_span: GridSpan {
                        columns: 3,
                        rows: 3,
                    },
                    folder_entries: entries,
                    ..Default::default()
                };
                builder.add_card(
                    "app.widget_preview.folder_grid",
                    Some("app.widget_preview.folder_grid_hint"),
                    "folder:grid",
                    grid_scene,
                    grid,
                    HashMap::new(),
                );
                if let Some(card) = builder.model.cards.last_mut() {
                    card.options = vec![
                        layout_option(),
                        date_headers_option(),
                        category_tabs_option(),
                        search_box_option(),
                    ];
                }
                return builder.model;
            }
            CONTEXT_ADD_COLLECTION_GROUP_WIDGET => {
                builder.model.title = crate::l10n::tr("app.menu.collection_group");
                builder.model.introduction =
                    crate::l10n::tr("app.widget_preview.collection_group_intro");
                let scene = builder.make_scene(true);
                let mut first = DesktopWidget {
                    id: "__preview_collection_a".to_owned(),
                    widget_type: DesktopWidgetType::Collection,
                    title: crate::l10n::tr("app.widget_preview.collection_a"),
                    ..Default::default()
                };
                PreviewBuilder::fill_item_keys(&mut first, &scene.borrow(), 5);
                let second = DesktopWidget {
                    id: "__preview_collection_b".to_owned(),
                    widget_type: DesktopWidgetType::Collection,
                    title: crate::l10n::tr("app.widget_preview.collection_b"),
                    item_keys: {
                        let scene_ref = scene.borrow();
                        scene_ref.items().iter().skip(3).map(|item| item.key.clone()).collect()
                    },
                    ..Default::default()
                };
                {
                    let mut scene_ref = scene.borrow_mut();
                    scene_ref.add_widget(first);
                    scene_ref.add_widget(second);
                }
                let group = DesktopWidget {
                    widget_type: DesktopWidgetType::CollectionGroup,
                    title: builder.model.title.clone(),
                    grid_span: GridSpan {
                        columns: 3,
                        rows: 3,
                    },
                    child_widget_ids: vec![
                        "__preview_collection_a".to_owned(),
                        "__preview_collection_b".to_owned(),
                    ],
                    active_category_id: "__preview_collection_a".to_owned(),
                    ..Default::default()
                };
                builder.add_card(
                    "app.widget_preview.group_grid",
                    Some("app.widget_preview.group_grid_hint"),
                    "collection-group:grid",
                    scene,
                    group,
                    HashMap::new(),
                );
                if let Some(card) = builder.model.cards.last_mut() {
                    card.options = vec![layout_option(), search_box_option()];
                }
                return builder.model;
            }
            CONTEXT_ADD_FILE_GROUP_WIDGET => {
                builder.model.title = crate::l10n::tr("app.menu.file_group");
                builder.model.introduction =
                    crate::l10n::tr("app.widget_preview.file_group_intro");
                let scene = builder.make_scene(false);
                let mut categories = DesktopWidget {
                    id: "__preview_file_categories".to_owned(),
                    widget_type: DesktopWidgetType::FileCategories,
                    title: crate::l10n::tr("app.widget_preview.desktop"),
                    active_category_id: "documents".to_owned(),
                    ..Default::default()
                };
                PreviewBuilder::fill_item_keys(&mut categories, &scene.borrow(), 8);
                let entries: Vec<FolderEntry> = {
                    let scene_ref = scene.borrow();
                    scene_ref
                        .items()
                        .iter()
                        .map(|item| FolderEntry {
                            name: item.title.clone(),
                            full_path: item.key.clone(),
                            is_directory: item.directory,
                            ..Default::default()
                        })
                        .collect()
                };
                let folder = DesktopWidget {
                    id: "__preview_folder_source".to_owned(),
                    widget_type: DesktopWidgetType::FolderMapping,
                    title: crate::l10n::tr("app.widget_preview.folder"),
                    folder_entries: entries,
                    ..Default::default()
                };
                {
                    let mut scene_ref = scene.borrow_mut();
                    scene_ref.add_widget(categories);
                    scene_ref.add_widget(folder);
                }
                let group = DesktopWidget {
                    widget_type: DesktopWidgetType::FileGroup,
                    title: builder.model.title.clone(),
                    grid_span: GridSpan {
                        columns: 3,
                        rows: 3,
                    },
                    show_file_categories: true,
                    show_search_box: false,
                    child_widget_ids: vec![
                        "__preview_file_categories".to_owned(),
                        "__preview_folder_source".to_owned(),
                    ],
                    active_category_id: "__preview_file_categories".to_owned(),
                    ..Default::default()
                };
                builder.add_card(
                    "app.widget_preview.source_grid",
                    Some("app.widget_preview.source_grid_hint"),
                    "file-group:grid",
                    scene,
                    group,
                    HashMap::new(),
                );
                if let Some(card) = builder.model.cards.last_mut() {
                    card.options = vec![
                        layout_option(),
                        date_headers_option(),
                        category_tabs_option(),
                        search_box_option(),
                    ];
                }
                return builder.model;
            }
            _ => {}
        }

        if package_id.is_empty() {
            return builder.model;
        }
        let manifest = crate::widget_engine::get_widget_manifest(package_id).unwrap_or_default();
        builder.model.title = manifest.name.clone();
        if builder.model.title.is_empty() {
            builder.model.title = package_id.to_owned();
        }
        builder.model.introduction = if manifest.preview_introduction.is_empty() {
            manifest.description.clone()
        } else {
            manifest.preview_introduction.clone()
        };
        let mut variants = manifest.preview_variants.clone();
        if variants.is_empty() {
            variants.push(crate::widget_package::PreviewVariant {
                id: "default".to_owned(),
                title: crate::l10n::tr("app.widget_preview.default_mode"),
                columns: manifest.default_columns,
                rows: manifest.default_rows,
                ..Default::default()
            });
        }
        for (index, variant) in variants.into_iter().take(4).enumerate() {
            let scene = builder.make_scene(false);
            let root = DesktopWidget {
                widget_type: DesktopWidgetType::LuaScript,
                package_id: package_id.to_owned(),
                title: builder.model.title.clone(),
                grid_span: GridSpan {
                    columns: variant.columns.clamp(1, 8),
                    rows: variant.rows.clamp(1, 8),
                },
                ..Default::default()
            };
            let title = if variant.title.is_empty() {
                crate::l10n::tr("app.widget_preview.default_mode")
            } else {
                variant.title.clone()
            };
            let description = variant.description.clone();
            let variant_id = if variant.id.is_empty() {
                index.to_string()
            } else {
                variant.id.clone()
            };
            let mode_key = format!("lua:{package_id}:{variant_id}");
            builder.add_card(
                "app.widget_preview.default_mode",
                None,
                &mode_key,
                scene,
                root,
                variant.storage.clone(),
            );
            if let Some(card) = builder.model.cards.last_mut() {
                card.title = title;
                card.description = description;
            }
        }
        builder.model
    }

    /// Legacy `ShowAddWidgetMenu`.
    pub(crate) fn show_add_widget_menu(&mut self, screen_point: POINT) {
        self.prepare_menu_appearance(screen_point);
        self.last_context_menu_screen_point = screen_point;
        let all = Rc::new(build_lua_widget_menu_entries());
        let state = Rc::new(RefCell::new(LuaMenuState::default()));
        let items = {
            let state = state.borrow();
            let filtered = filter_lua_widget_menu_entries(&all, &state.search, state.filter());
            build_add_widget_menu_items(&all, &filtered, &state)
        };

        let shared = Rc::new(RefCell::new(PreviewMenuShared::default()));
        let app_ptr = self.self_ptr.get();
        let mut options = build_menu_options(self, screen_point);
        {
            let all = all.clone();
            let state = state.clone();
            let shared = shared.clone();
            options.on_command = Some(Box::new(move |command, current_items| {
                handle_lua_menu_command(
                    app_ptr,
                    command,
                    current_items,
                    &all,
                    &state,
                    false,
                    Some(&shared),
                )
            }));
        }
        {
            let all = all.clone();
            let state = state.clone();
            let shared = shared.clone();
            options.on_text_changed = Some(Box::new(move |command, text, current_items| {
                if command != CONTEXT_ADD_LUA_WIDGET_SEARCH {
                    return;
                }
                {
                    let mut state = state.borrow_mut();
                    state.search = text.to_owned();
                    state.page = 0;
                }
                shared.borrow_mut().reset_cache(true);
                *current_items = refresh_lua_menu(&all, &state);
            }));
        }
        {
            let shared = shared.clone();
            options.on_hover = Some(Box::new(move |hover| {
                if hover.command != 0 {
                    shared.borrow_mut().anchor = *hover;
                }
            }));
        }

        let command = modern_menu::show(&items, options).command;
        shared.borrow_mut().window.close();
        self.restore_desktop_window_layer();
        let preview_apply = shared.borrow_mut().apply.take();
        if let Some(settings) = preview_apply {
            self.apply_widget_preview_settings(screen_point, &settings);
            return;
        }
        self.dispatch_add_widget_menu_command(command, screen_point, &all, &state);
        // SAFETY: plain focus restore against the overlay window.
        unsafe {
            self.restore_interaction_input_focus();
        }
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
        // 旧版 ShowGridAdjustmentMenu 同样先 PrepareMenuIconsForPoint。
        self.prepare_menu_appearance(screen_point);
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
        // 旧版 ShowBackgroundContextMenu 先按落点显示器 DPI 准备菜单字号。
        self.prepare_menu_appearance(screen_point);
        let all = Rc::new(build_lua_widget_menu_entries());
        let state = Rc::new(RefCell::new(LuaMenuState::default()));
        let snapshot = self.capture_background_menu_snapshot(screen_point);
        let items = self.build_background_menu_items(
            &all,
            &state.borrow(),
            &snapshot,
        );

        let shared = Rc::new(RefCell::new(PreviewMenuShared::default()));
        let app_ptr = self.self_ptr.get();
        let mut options = build_menu_options(self, screen_point);
        {
            let all = all.clone();
            let state = state.clone();
            let shared = shared.clone();
            options.on_command = Some(Box::new(move |command, current_items| {
                handle_lua_menu_command(
                    app_ptr,
                    command,
                    current_items,
                    &all,
                    &state,
                    true,
                    Some(&shared),
                )
            }));
        }
        {
            let all = all.clone();
            let state = state.clone();
            let shared = shared.clone();
            options.on_text_changed = Some(Box::new(move |command, text, current_items| {
                if command != CONTEXT_ADD_LUA_WIDGET_SEARCH {
                    return;
                }
                {
                    let mut state = state.borrow_mut();
                    state.search = text.to_owned();
                    state.page = 0;
                }
                shared.borrow_mut().reset_cache(true);
                let _ = replace_add_widget_submenu(current_items, refresh_lua_menu(&all, &state));
            }));
        }
        {
            let shared = shared.clone();
            options.on_hover = Some(Box::new(move |hover| {
                if hover.command != 0 {
                    shared.borrow_mut().anchor = *hover;
                }
            }));
        }

        let result = modern_menu::show(&items, options);
        shared.borrow_mut().window.close();
        let preview_apply = shared.borrow_mut().apply.take();
        if let Some(settings) = preview_apply {
            self.restore_desktop_window_layer();
            self.apply_widget_preview_settings(screen_point, &settings);
            return;
        }
        let needs_desktop_focus = !matches!(
            result.command,
            CONTEXT_GRID_ADJUSTMENT_MENU
                | CONTEXT_GRID_ADD_ROW
                | CONTEXT_GRID_REMOVE_ROW
                | CONTEXT_GRID_ADD_COLUMN
                | CONTEXT_GRID_REMOVE_COLUMN
                | CONTEXT_MORE_COMMAND
                | CONTEXT_SETTINGS_COMMAND
                | CONTEXT_DISPLAY_APPEARANCE_MORE
        );
        self.dispatch_background_menu_command(
            result.command,
            screen_point,
            &result.item_screen_rect,
            &all,
            &state,
        );
        self.restore_desktop_window_layer();
        if needs_desktop_focus {
            // SAFETY: plain focus restore against the overlay window.
            unsafe {
                self.restore_interaction_input_focus();
            }
        }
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
