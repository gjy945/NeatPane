//! 壁纸库页：本地 / Steam 工坊 / 在线商店 / 已下载 四个来源。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use super::super::ui::{MainWindow, UiContext};
use super::super::{FolderEntry, LocalFileEntry, WallpaperItem};
use super::{
    jbool, jnum, jstr, request, CardCell, ContextMenuState, LibraryState, PendingDelete, PAGE_SIZE,
};
use crate::data_paths::get_data_directory_path;
use crate::json_value::JsonValue;

thread_local! {
    static SEARCH_TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

/// 窗口关闭会话时丢弃搜索与缩略图定时器（其闭包持有上一会话的界面上下文）。
pub(super) fn reset_session_timers() {
    SEARCH_TIMER.with(|slot| *slot.borrow_mut() = None);
    CACHED_THUMB_TIMER.with(|slot| *slot.borrow_mut() = None);
}

fn online_page_size(provider: &str) -> i32 {
    match provider {
        "wallhaven" => 24,
        "unsplash" => 30,
        "wikimedia" => 24,
        _ => PAGE_SIZE,
    }
}

fn page_count_of(library: &LibraryState) -> i32 {
    let size = library.page_size.max(1);
    ((library.count.max(0) + size - 1) / size).max(1)
}

fn page_buttons(page: i32, total: i32) -> Vec<i32> {
    let total = total.max(1);
    let page = page.clamp(1, total);
    if total <= 7 {
        return (1..=total).collect();
    }
    let mut out = vec![1];
    if page > 3 {
        out.push(0);
    }
    for p in (page - 1).max(2)..=(page + 1).min(total - 1) {
        out.push(p);
    }
    if page < total - 2 {
        out.push(0);
    }
    out.push(total);
    out
}

pub(crate) fn load_initial_library(ui: &MainWindow, ctx: &Rc<UiContext>) {
    load_library(ui, ctx, true);
}

pub(crate) fn refresh_folders(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(ui, ctx, "wallpaper.folders", "{}", |ui, ctx, result| {
        if let Ok(data) = result {
            let mut folders = Vec::new();
            if let Some(list) = data.find("folders") {
                for folder in &list.array {
                    folders.push(jstr(folder, "path"));
                }
            }
            ctx.state.borrow_mut().folders = folders.clone();
            ui.set_folders(ModelRc::new(VecModel::from(
                folders
                    .iter()
                    .map(|path| FolderEntry {
                        path: SharedString::from(path.clone()),
                    })
                    .collect::<Vec<_>>(),
            )));
            let mut files = Vec::new();
            if let Some(list) = data.find("files") {
                for file in &list.array {
                    if !file.string.is_empty() {
                        files.push(file.string.clone());
                    }
                }
            }
            ui.set_local_files(ModelRc::new(VecModel::from(
                files
                    .iter()
                    .map(|path| LocalFileEntry {
                        path: SharedString::from(path.clone()),
                        name: SharedString::from(
                            std::path::Path::new(path)
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.clone()),
                        ),
                    })
                    .collect::<Vec<_>>(),
            )));
            ctx.state.borrow_mut().local_files = files;
        }
    });
}

pub(crate) fn load_online_meta(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(ui, ctx, "online.meta", "{}", |ui, ctx, result| {
        let Ok(data) = result else { return };
        let providers: Vec<(String, String)> = data
            .find("providers")
            .map(|list| {
                list.array
                    .iter()
                    .map(|p| (jstr(p, "id"), jstr(p, "name")))
                    .collect()
            })
            .unwrap_or_default();
        if providers.is_empty() {
            return;
        }
        let current_id = ctx.state.borrow().library.online_provider.clone();
        let provider_index = providers
            .iter()
            .position(|(id, _)| id == &current_id)
            .unwrap_or(0) as i32;
        let resolved_id = providers[provider_index as usize].0.clone();
        {
            let mut state = ctx.state.borrow_mut();
            state.online_meta = data;
            state.library.online_providers = providers.clone();
            state.library.online_provider = resolved_id;
        }
        ui.set_online_providers(ModelRc::new(VecModel::from(
            providers
                .iter()
                .map(|(_, name)| SharedString::from(name.clone()))
                .collect::<Vec<_>>(),
        )));
        ui.set_online_provider_index(provider_index);
        apply_provider_meta(ui, ctx);
    });
}

fn provider_meta<'a>(meta: &'a JsonValue, provider: &str) -> Option<&'a JsonValue> {
    meta.find("providers")
        .map(|list| list.array.iter())
        .into_iter()
        .flatten()
        .find(|p| jstr(p, "id") == provider)
}

fn category_ui_labels(library: &LibraryState) -> Vec<SharedString> {
    let mut list = vec![SharedString::from("全部分类")];
    for (index, id) in library.categories.iter().enumerate() {
        let label = library
            .category_labels
            .get(index)
            .cloned()
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| cat_zh(id));
        list.push(SharedString::from(label));
    }
    list
}

fn category_ui_index(library: &LibraryState) -> i32 {
    if library.category.is_empty() {
        0
    } else {
        library
            .categories
            .iter()
            .position(|value| value == &library.category)
            .map(|index| index as i32 + 1)
            .unwrap_or(0)
    }
}

fn apply_provider_meta(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let (sorts, categories, category_labels) = {
        let state = ctx.state.borrow();
        let meta = &state.online_meta;
        let provider = provider_meta(meta, &state.library.online_provider);
        let sorts: Vec<(String, String)> = provider
            .and_then(|p| p.find("sorts"))
            .map(|list| {
                list.array
                    .iter()
                    .map(|s| (jstr(s, "id"), jstr(s, "label")))
                    .collect()
            })
            .unwrap_or_default();
        let meta_categories: Vec<(String, String)> = provider
            .and_then(|p| p.find("categories"))
            .map(|list| {
                list.array
                    .iter()
                    .map(|c| (jstr(c, "id"), jstr(c, "label")))
                    .collect()
            })
            .unwrap_or_default();
        if state.library.online_provider == "sucrose" {
            // Sucrose categories arrive with query results.
            (
                sorts,
                state.library.categories.clone(),
                state.library.category_labels.clone(),
            )
        } else {
            (
                sorts,
                meta_categories.iter().map(|(id, _)| id.clone()).collect(),
                meta_categories
                    .iter()
                    .map(|(_, label)| label.clone())
                    .collect(),
            )
        }
    };
    let (sort_labels, sort_index, cat_labels, cat_index) = {
        let mut state = ctx.state.borrow_mut();
        state.library.online_sorts = sorts.clone();
        if !sorts.iter().any(|(id, _)| id == &state.library.online_sort) {
            state.library.online_sort = sorts.first().map(|(id, _)| id.clone()).unwrap_or_default();
        }
        let sort_index = sorts
            .iter()
            .position(|(id, _)| id == &state.library.online_sort)
            .unwrap_or(0) as i32;
        state.library.online_sort_index = sort_index;
        state.library.categories = categories.clone();
        state.library.category_labels = category_labels.clone();
        if !state.library.category.is_empty()
            && !state.library.categories.contains(&state.library.category)
        {
            state.library.category.clear();
        }
        (
            sorts
                .iter()
                .map(|(_, label)| SharedString::from(label.clone()))
                .collect::<Vec<_>>(),
            sort_index,
            category_ui_labels(&state.library),
            category_ui_index(&state.library),
        )
    };
    ui.set_online_sorts(ModelRc::new(VecModel::from(sort_labels)));
    ui.set_online_sort_index(sort_index);
    ui.set_wp_categories(ModelRc::new(VecModel::from(cat_labels)));
    ui.set_wp_category_index(cat_index);
}

pub(crate) fn handle_wp_provider(ui: &MainWindow, ctx: &Rc<UiContext>, index: i32) {
    let provider = {
        let mut state = ctx.state.borrow_mut();
        let Some((id, _)) = state
            .library
            .online_providers
            .get(index.max(0) as usize)
            .cloned()
        else {
            return;
        };
        if state.library.online_provider == id && state.library.categories.is_empty() {
            // Still refresh filters if the meta request just completed.
        }
        state.library.online_provider = id;
        state.library.page = 1;
        state.library.online_sort.clear();
        state.library.category.clear();
        state.library.categories.clear();
        state.library.category_labels.clear();
        state.library.online_sorts.clear();
        state.library.online_sort_index = 0;
        state.library.source == 2
    };
    ui.set_online_provider_index(index);
    apply_provider_meta(ui, ctx);
    if provider {
        load_library(ui, ctx, true);
    }
}

pub(crate) fn handle_wp_sort(ui: &MainWindow, ctx: &Rc<UiContext>, index: i32) {
    let (changed, source) = {
        let mut state = ctx.state.borrow_mut();
        let Some((id, _)) = state
            .library
            .online_sorts
            .get(index.max(0) as usize)
            .cloned()
        else {
            return;
        };
        let changed = state.library.online_sort != id;
        state.library.online_sort = id;
        state.library.online_sort_index = index.max(0);
        if changed {
            state.library.page = 1;
        }
        (changed, state.library.source)
    };
    if !changed {
        return;
    }
    ui.set_online_sort_index(index.max(0));
    if source == 2 {
        load_library(ui, ctx, true);
    }
}

pub(crate) fn handle_cols_changed(ui: &MainWindow, ctx: &Rc<UiContext>, cols: i32) {
    let cols = cols.max(1);
    {
        let mut state = ctx.state.borrow_mut();
        if state.library.cols == cols {
            return;
        }
        state.library.cols = cols;
    }
    push_library_model(ui, ctx);
}

pub(crate) fn handle_wp_source(ui: &MainWindow, ctx: &Rc<UiContext>, source: i32) {
    if !(0..=3).contains(&source) {
        return;
    }
    {
        let mut state = ctx.state.borrow_mut();
        if state.library.source == source {
            return;
        }
        state.library.source = source;
        state.library.category.clear();
        state.library.page = 1;
        state.library.seq += 1;
    }
    ui.set_wp_source(source);
    ui.set_wp_store_mode(source == 2);
    ui.set_wp_we_mode(source == 1);
    ui.set_wp_is_local(source == 0);
    let search = ctx
        .state
        .borrow()
        .library
        .searches
        .get(source as usize)
        .cloned()
        .unwrap_or_default();
    ui.set_wp_search(SharedString::from(search));
    ui.set_wp_category_index(0);
    load_library(ui, ctx, true);
}

pub(crate) fn handle_wp_search(ui: &MainWindow, ctx: &Rc<UiContext>, text: SharedString) {
    let text = text.to_string();
    let source = ctx.state.borrow().library.source as usize;
    {
        let mut state = ctx.state.borrow_mut();
        if state.library.searches[source] == text {
            return;
        }
        state.library.searches[source] = text;
        state.library.page = 1;
        state.library.seq += 1;
        state.library.search_edit_at = Some(std::time::Instant::now());
    }
    let generation = ctx.state.borrow().library.seq;
    let weak = ui.as_weak();
    let ctx = ctx.clone();
    let timer = Timer::default();
    timer.start(
        TimerMode::SingleShot,
        Duration::from_millis(300),
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let current = ctx.state.borrow().library.seq;
            if current == generation {
                load_library(&ui, &ctx, true);
            }
        },
    );
    SEARCH_TIMER.with(|slot| *slot.borrow_mut() = Some(timer));
}

pub(crate) fn handle_wp_category(ui: &MainWindow, ctx: &Rc<UiContext>, index: i32) {
    {
        let mut state = ctx.state.borrow_mut();
        let category = if index <= 0 {
            String::new()
        } else {
            state
                .library
                .categories
                .get((index - 1) as usize)
                .cloned()
                .unwrap_or_default()
        };
        if state.library.category == category {
            return;
        }
        state.library.category = category;
        state.library.page = 1;
        state.library.seq += 1;
    }
    ui.set_wp_category_index(index);
    load_library(ui, ctx, true);
}

pub(crate) fn handle_wp_page(ui: &MainWindow, ctx: &Rc<UiContext>, page: i32) {
    let target = {
        let mut state = ctx.state.borrow_mut();
        if state.library.source == 3 {
            return;
        }
        let pages = page_count_of(&state.library);
        let target = page.clamp(1, pages);
        if target == state.library.page.max(1) {
            return;
        }
        state.library.page = target;
        target
    };
    let _ = target;
    load_library(ui, ctx, true);
}

pub(crate) fn handle_wp_page_jump(ui: &MainWindow, ctx: &Rc<UiContext>, text: SharedString) {
    let text = text.trim();
    let Ok(page) = text.parse::<i32>() else {
        super::toast(ui, "请输入有效页码");
        return;
    };
    let pages = {
        let state = ctx.state.borrow();
        page_count_of(&state.library)
    };
    if page < 1 || page > pages {
        super::toast(ui, &format!("页码超出范围（1 - {pages}）"));
        return;
    }
    handle_wp_page(ui, ctx, page);
}

pub(crate) fn handle_wp_add_folder(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(ui, ctx, "wallpaper.folder", "{}", |_ui, _ctx, _| {});
}

pub(crate) fn handle_wp_change_folder(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(
        ui,
        ctx,
        "wallpaper.folder",
        "{\"replace\":true}",
        |_ui, _ctx, _| {},
    );
}

pub(crate) fn handle_wp_add_file(ui: &MainWindow, ctx: &Rc<UiContext>) {
    request(ui, ctx, "wallpaper.file", "{}", |_ui, _ctx, _| {});
}

pub(crate) fn handle_wp_remove_file(ui: &MainWindow, ctx: &Rc<UiContext>, index: i32) {
    let path = ctx
        .state
        .borrow()
        .local_files
        .get(index.max(0) as usize)
        .cloned()
        .unwrap_or_default();
    if path.is_empty() {
        return;
    }
    let args = format!("{{\"path\":\"{}\"}}", crate::utils::json_escape_utf8(&path));
    request(ui, ctx, "wallpaper.removeFile", &args, |ui, ctx, result| {
        if result.is_ok() {
            super::toast(ui, "已移除");
            refresh_folders(ui, ctx);
            load_library(ui, ctx, true);
        } else if let Err(error) = result {
            super::toast(ui, &format!("⚠ {error}"));
        }
    });
}

pub(crate) fn handle_wp_remove_folder(ui: &MainWindow, ctx: &Rc<UiContext>, index: i32) {
    let path = ctx
        .state
        .borrow()
        .folders
        .get(index.max(0) as usize)
        .cloned()
        .unwrap_or_default();
    if path.is_empty() {
        return;
    }
    let args = format!("{{\"path\":\"{}\"}}", crate::utils::json_escape_utf8(&path));
    request(
        ui,
        ctx,
        "wallpaper.removeFolder",
        &args,
        |ui, ctx, result| {
            if result.is_ok() {
                super::toast(ui, "已移除");
                refresh_folders(ui, ctx);
                load_library(ui, ctx, true);
            } else if let Err(error) = result {
                super::toast(ui, &format!("⚠ {error}"));
            }
        },
    );
}

pub(crate) fn handle_wp_refresh_store(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let source = ctx.state.borrow().library.source;
    if source == 2 {
        super::toast(ui, "正在刷新在线壁纸…");
        {
            let mut state = ctx.state.borrow_mut();
            state.library.downloaded_store_ids.clear();
            state.library.downloads_loaded = false;
            state.library.online_force_refresh = true;
            state.library.seq += 1;
        }
        load_library(ui, ctx, true);
        return;
    }
    {
        let mut state = ctx.state.borrow_mut();
        state.library.seq += 1;
        if source == 3 {
            state.library.downloads_loaded = false;
        }
        if source == 0 {
            state.library.downloaded_store_ids.clear();
        }
    }
    super::toast(ui, "正在刷新…");
    if source == 0 {
        request(ui, ctx, "wallpaper.rescanLocal", "{}", |ui, ctx, _| {
            super::refresh_folders(ui, ctx);
        });
    } else {
        load_library(ui, ctx, true);
    }
}

pub(crate) fn handle_wp_launch_we(ui: &MainWindow, ctx: &Rc<UiContext>) {
    launch_we(ui, ctx, false);
}

fn launch_we(ui: &MainWindow, ctx: &Rc<UiContext>, after_steam_path: bool) {
    request(
        ui,
        ctx,
        "wallpaper.launchWe",
        "{}",
        move |ui, ctx, result| {
            let Ok(data) = result else {
                super::toast(ui, "⚠ 启动失败");
                return;
            };
            if jbool(&data, "ok") {
                super::toast(ui, "正在启动 Wallpaper Engine…");
                return;
            }
            let error = jstr(&data, "error");
            match error.as_str() {
                "not_installed" => {
                    if after_steam_path {
                        super::toast(
                            ui,
                            "所选目录下仍未找到 wallpaper_engine，请确认 Steam 库中已安装 WE",
                        );
                    } else {
                        super::toast(ui, "未自动找到 Wallpaper Engine，请选择 Steam 安装文件夹");
                        request(ui, ctx, "wallpaper.setSteamPath", "{}", |_ui, _ctx, _| {});
                    }
                }
                "exe_missing" => {
                    super::toast(ui, "Wallpaper Engine 主程序缺失，请选择 Steam 安装文件夹");
                    request(ui, ctx, "wallpaper.setSteamPath", "{}", |_ui, _ctx, _| {});
                }
                other => super::toast(ui, &format!("⚠ 启动失败: {other}")),
            }
        },
    );
}

pub(crate) fn handle_wp_open_location(ui: &MainWindow, ctx: &Rc<UiContext>, idx: i32) {
    let (source, cell) = {
        let state = ctx.state.borrow();
        (state.library.source, find_cell(&state.library, idx))
    };
    let Some(cell) = cell else { return };
    match source {
        2 => {}
        3 => {
            if !cell.dir.is_empty() {
                let args = format!(
                    "{{\"dir\":\"{}\"}}",
                    crate::utils::json_escape_utf8(&cell.dir)
                );
                request(ui, ctx, "store.openFolder", &args, |_ui, _ctx, _| {});
            }
        }
        _ => {
            if !cell.path.is_empty() {
                let args = format!(
                    "{{\"path\":\"{}\"}}",
                    crate::utils::json_escape_utf8(&cell.path)
                );
                request(ui, ctx, "wallpaper.openLocation", &args, |_ui, _ctx, _| {});
            }
        }
    }
}

pub(crate) fn handle_wp_context_menu(
    ui: &MainWindow,
    ctx: &Rc<UiContext>,
    idx: i32,
    x: f32,
    y: f32,
) {
    let (source, cell) = {
        let state = ctx.state.borrow();
        (state.library.source, find_cell(&state.library, idx))
    };
    let Some(cell) = cell else { return };
    let mut labels: Vec<SharedString> = Vec::new();
    let mut danger_index = -1;
    match source {
        0 | 1 => {
            if cell.path.is_empty() {
                return;
            }
            labels.push(SharedString::from("打开文件所在位置"));
            labels.push(SharedString::from("删除"));
            danger_index = 1;
        }
        3 => {
            if cell.dir.is_empty() {
                return;
            }
            labels.push(SharedString::from("打开文件所在位置"));
            labels.push(SharedString::from("删除"));
            danger_index = 1;
        }
        2 => {
            if cell.kind != 1 {
                return;
            }
            labels.push(SharedString::from("下载并应用"));
        }
        _ => return,
    }
    ctx.state.borrow_mut().ctx_menu = Some(ContextMenuState { idx });
    ui.set_ctx_menu_items(ModelRc::new(VecModel::from(labels)));
    ui.set_ctx_menu_danger_index(danger_index);
    ui.set_ctx_menu_x(x.max(0.0));
    ui.set_ctx_menu_y(y.max(0.0));
    ui.set_ctx_menu_visible(true);
}

pub(crate) fn handle_wp_context_dismiss(ui: &MainWindow, ctx: &Rc<UiContext>) {
    ctx.state.borrow_mut().ctx_menu = None;
    ui.set_ctx_menu_visible(false);
}

pub(crate) fn handle_wp_context_action(ui: &MainWindow, ctx: &Rc<UiContext>, index: i32) {
    ui.set_ctx_menu_visible(false);
    let Some(menu) = ctx.state.borrow_mut().ctx_menu.take() else {
        return;
    };
    let source = ctx.state.borrow().library.source;
    match source {
        0 | 1 | 3 => match index {
            0 => handle_wp_open_location(ui, ctx, menu.idx),
            1 => show_delete_confirm(ui, ctx, menu.idx),
            _ => {}
        },
        2 if index == 0 => handle_wp_card_action(ui, ctx, menu.idx, 1),
        _ => {}
    }
}

fn show_delete_confirm(ui: &MainWindow, ctx: &Rc<UiContext>, idx: i32) {
    let (source, cell) = {
        let state = ctx.state.borrow();
        (state.library.source, find_cell(&state.library, idx))
    };
    let Some(cell) = cell else { return };
    let (title, text) = if source == 3 {
        (
            "删除已下载壁纸",
            format!(
                "确定从本地删除已下载的「{}」吗？该操作不可撤销。",
                cell.title
            ),
        )
    } else {
        (
            "删除壁纸文件",
            format!(
                "确定删除壁纸「{}」吗？\n文件将移入回收站，可从回收站恢复。",
                cell.title
            ),
        )
    };
    ctx.state.borrow_mut().pending_delete = Some(PendingDelete {
        source,
        path: cell.path,
        dir: cell.dir,
        title: cell.title,
    });
    ui.set_delete_confirm_title(SharedString::from(title));
    ui.set_delete_confirm_text(SharedString::from(text));
    ui.set_delete_confirm_visible(true);
}

pub(crate) fn handle_delete_confirmed(ui: &MainWindow, ctx: &Rc<UiContext>, ok: bool) {
    ui.set_delete_confirm_visible(false);
    let Some(pending) = ctx.state.borrow_mut().pending_delete.take() else {
        return;
    };
    if !ok {
        return;
    }
    if pending.source == 3 {
        if pending.dir.is_empty() {
            return;
        }
        let args = format!(
            "{{\"dir\":\"{}\"}}",
            crate::utils::json_escape_utf8(&pending.dir)
        );
        request(
            ui,
            ctx,
            "store.delete",
            &args,
            |ui, ctx, result| match result {
                Ok(_) => {
                    super::toast(ui, "✅ 已删除");
                    {
                        let mut state = ctx.state.borrow_mut();
                        state.library.downloaded_store_ids.clear();
                        state.library.downloads_loaded = false;
                    }
                    load_library(ui, ctx, true);
                }
                Err(error) => super::toast(ui, &format!("⚠ {error}")),
            },
        );
    } else {
        if pending.path.is_empty() {
            return;
        }
        let args = format!(
            "{{\"path\":\"{}\"}}",
            crate::utils::json_escape_utf8(&pending.path)
        );
        let title = pending.title.clone();
        request(
            ui,
            ctx,
            "wallpaper.deleteFile",
            &args,
            move |ui, ctx, result| match result {
                Ok(data) => {
                    let error = jstr(&data, "error");
                    if !error.is_empty() {
                        super::toast(ui, &format!("⚠ {error}"));
                    } else {
                        super::toast(ui, &format!("✅ 已删除「{title}」"));
                        super::refresh_wallpaper_state(ui, ctx);
                        super::refresh_folders(ui, ctx);
                        load_library(ui, ctx, true);
                    }
                }
                Err(error) => super::toast(ui, &format!("⚠ {error}")),
            },
        );
    }
}

pub(crate) fn handle_wp_card_action_clicked(_ui: &MainWindow, _ctx: &Rc<UiContext>, _idx: i32) {}

pub(crate) fn handle_wp_card_action(ui: &MainWindow, ctx: &Rc<UiContext>, idx: i32, kind: i32) {
    let (source, cell) = {
        let state = ctx.state.borrow();
        (state.library.source, find_cell(&state.library, idx))
    };
    let Some(cell) = cell else { return };
    crate::utils::write_diagnostic_log_entry(
        &format!("[settings] wallpaper card action idx={idx} kind={kind} source={source}"),
        crate::utils::DiagnosticLogLevel::Info,
    );
    match kind {
        // 3 = already in use; still allow applying again so a stopped
        // wallpaper can be re-activated without switching back and forth.
        0 | 3 => {
            if cell.path.is_empty() {
                return;
            }
            let low_res_note = if cell.is_video {
                None
            } else {
                low_resolution_warning(&cell.path)
            };
            let apply_source = match source {
                1 => "wallpaper_engine",
                2 | 3 => "sucrose_store",
                _ => "local_folder",
            };
            let args = format!(
                "{{\"path\":\"{}\",\"source\":\"{apply_source}\"}}",
                crate::utils::json_escape_utf8(&cell.path)
            );
            request(
                ui,
                ctx,
                "wallpaper.apply",
                &args,
                move |ui, ctx, result| match result {
                    Ok(_) => {
                        if let Some(note) = low_res_note {
                            super::toast(ui, &note);
                        } else if source == 3 {
                            super::toast(ui, "✅ 已应用");
                        }
                        super::refresh_wallpaper_state(ui, ctx);
                        load_library(ui, ctx, true);
                    }
                    Err(error) => super::toast(ui, &format!("⚠ {error}")),
                },
            );
        }
        1 => {
            if cell.key.is_empty() {
                return;
            }
            {
                let mut state = ctx.state.borrow_mut();
                if let Some(target) = state
                    .library
                    .cells
                    .iter_mut()
                    .find(|candidate| candidate.idx == idx)
                {
                    if target.downloading {
                        return;
                    }
                    target.downloading = true;
                    target.progress = -2;
                }
            }
            push_library_model(ui, ctx);
            let args = format!(
                "{{\"dir\":\"{}\",\"media\":\"{}\"}}",
                crate::utils::json_escape_utf8(&cell.dir),
                crate::utils::json_escape_utf8(&cell.media)
            );
            request(ui, ctx, "store.apply", &args, |ui, _ctx, result| {
                if let Err(error) = result {
                    super::toast(ui, &format!("⚠ {error}"));
                }
            });
        }
        _ => {}
    }
}

pub(crate) fn handle_wp_delete(ui: &MainWindow, ctx: &Rc<UiContext>, idx: i32) {
    show_delete_confirm(ui, ctx, idx);
}

// ── 加载 ─────────────────────────────────────────────────────────────────

pub(crate) fn load_library(ui: &MainWindow, ctx: &Rc<UiContext>, reset: bool) {
    let (source, search, category, page, offset, seq) = {
        let mut state = ctx.state.borrow_mut();
        if reset {
            state.library.cells.clear();
            state.library.offset = 0;
            state.library.thumb_queue.clear();
            state.library.cached_decode_queue.clear();
            state.library.seq += 1;
            state.library.page_size = if state.library.source == 2 {
                online_page_size(&state.library.online_provider)
            } else {
                PAGE_SIZE
            };
        }
        state.library.loading = true;
        let lib = &state.library;
        let page = lib.page.max(1);
        let offset = (page - 1) * PAGE_SIZE;
        (
            lib.source,
            lib.searches[lib.source as usize].clone(),
            lib.category.clone(),
            page,
            offset,
            lib.seq,
        )
    };
    ui.set_wp_source(source);
    ui.set_wp_store_mode(source == 2);
    ui.set_wp_we_mode(source == 1);
    ui.set_wp_is_local(source == 0);
    if reset {
        let message = match source {
            2 => "正在获取壁纸目录…",
            3 => "正在读取已下载壁纸…",
            1 => "正在扫描 Steam 工坊…",
            _ => "正在扫描壁纸…",
        };
        ui.set_grid_loading(true);
        ui.set_grid_state(SharedString::from(message));
    }
    push_library_model(ui, ctx);

    if source == 3 {
        load_downloads(ui, ctx, seq);
        return;
    }
    if source == 2 {
        ensure_store_preload(ui, ctx);
        let (provider, sort, force) = {
            let mut state = ctx.state.borrow_mut();
            let force = state.library.online_force_refresh;
            state.library.online_force_refresh = false;
            (
                state.library.online_provider.clone(),
                state.library.online_sort.clone(),
                force,
            )
        };
        let args = format!(
            "{{\"seq\":{seq},\"provider\":\"{}\",\"sort\":\"{}\",\"category\":\"{}\",\"search\":\"{}\",\"page\":{page},\"limit\":{PAGE_SIZE},\"force\":{}}}",
            crate::utils::json_escape_utf8(&provider),
            crate::utils::json_escape_utf8(&sort),
            crate::utils::json_escape_utf8(&category),
            crate::utils::json_escape_utf8(&search),
            crate::utils::json_escape_utf8(if force { "true" } else { "false" }),
        );
        request(ui, ctx, "online.query", &args, |_ui, _ctx, _| {});
        return;
    }
    let source_name = match source {
        1 => "we",
        _ => "local",
    };
    let args = format!(
        "{{\"source\":\"{source_name}\",\"offset\":{offset},\"limit\":{PAGE_SIZE},\"search\":\"{}\",\"category\":\"{}\"}}",
        crate::utils::json_escape_utf8(&search),
        crate::utils::json_escape_utf8(&category)
    );
    request(ui, ctx, "wallpaper.list", &args, move |ui, ctx, result| {
        if ctx.state.borrow().library.seq != seq {
            return;
        }
        let Ok(data) = result else {
            {
                let mut state = ctx.state.borrow_mut();
                state.library.loading = false;
                state.library.count = 0;
                state.library.page = 1;
            }
            ui.set_grid_loading(false);
            ui.set_grid_state(SharedString::from("⚠ 加载壁纸失败"));
            push_library_model(ui, ctx);
            return;
        };
        let scanning = jbool(&data, "scanning");
        let has_folders = data.find("hasFolders").map(|v| v.boolean).unwrap_or(true);
        let total = jnum(&data, "count") as i32;
        let page_offset = jnum(&data, "offset") as i32;
        let page_len = data
            .find("items")
            .map(|items| items.array.len() as i32)
            .unwrap_or(0);
        let next_offset = page_offset + page_len;
        {
            let mut state = ctx.state.borrow_mut();
            state.library.loading = false;
            state.library.scanning = scanning;
            state.library.count = total;
            state.library.page_size = PAGE_SIZE;
            state.library.offset = next_offset;
            if let Some(categories) = data.find("categories") {
                state.library.categories = categories
                    .array
                    .iter()
                    .map(|value| value.string.clone())
                    .filter(|value| !value.is_empty())
                    .collect();
            }
            for item in data
                .find("items")
                .map(|items| items.array.clone())
                .unwrap_or_default()
            {
                let cell = make_list_cell(&state, source, &item);
                state.library.cells.push(cell);
            }
            if source == 2 {
                let downloaded_ids = state.library.downloaded_store_ids.clone();
                for cell in state.library.cells.iter_mut() {
                    cell.downloaded = downloaded_ids.contains(&cell.store_id);
                    if cell.downloaded {
                        cell.action = "已下载".to_owned();
                        cell.kind = 3;
                    }
                }
            }
        }

        let categories = {
            let state = ctx.state.borrow();
            category_ui_labels(&state.library)
        };
        let (category_index, cell_count, category) = {
            let state = ctx.state.borrow();
            (
                category_ui_index(&state.library),
                state.library.cells.len(),
                state.library.category.clone(),
            )
        };
        let _ = category;
        ui.set_wp_categories(ModelRc::new(VecModel::from(categories)));
        ui.set_wp_category_index(category_index);
        ui.set_wp_count(total);
        ui.set_wp_scanning(scanning);
        ui.set_grid_loading(false);
        let state = ctx.state.borrow();
        let empty_message = match source {
            2 => "暂无匹配的在线壁纸",
            1 => "没有找到 Steam 工坊壁纸",
            _ => {
                if !has_folders {
                    ""
                } else if scanning {
                    "正在扫描壁纸…"
                } else {
                    "没有找到壁纸"
                }
            }
        };
        drop(state);
        let message = if cell_count == 0 { empty_message } else { "" };
        ui.set_grid_state(SharedString::from(message));
        refresh_library_thumbs(ui, ctx);
        push_library_model(ui, ctx);
    });
}

fn ensure_store_preload(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let downloads_loaded = ctx.state.borrow().library.downloads_loaded;
    if !downloads_loaded {
        ctx.state.borrow_mut().library.downloads_loaded = true;
        request(ui, ctx, "store.downloads", "{}", |ui, ctx, result| {
            if let Ok(data) = result {
                let ids = parse_downloaded_ids(&data);
                let changed = {
                    let mut state = ctx.state.borrow_mut();
                    state.library.downloaded_store_ids = ids;
                    let known = state.library.downloaded_store_ids.clone();
                    let mut changed = Vec::new();
                    for (position, cell) in state.library.cells.iter_mut().enumerate() {
                        if known.contains(&cell.store_id) && !cell.downloaded {
                            cell.downloaded = true;
                            cell.action = "已下载".to_owned();
                            cell.kind = 3;
                            changed.push(position);
                        }
                    }
                    changed
                };
                for position in changed {
                    refresh_card_row(ctx, position);
                }
                let _ = ui;
            }
        });
    }
}

fn parse_downloaded_ids(data: &JsonValue) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::new();
    if let Some(items) = data.find("items") {
        for item in &items.array {
            let id = jstr(item, "storeId");
            if !id.is_empty() {
                ids.insert(id);
            }
        }
    }
    ids
}

fn load_downloads(ui: &MainWindow, ctx: &Rc<UiContext>, seq: u64) {
    request(ui, ctx, "store.downloads", "{}", move |ui, ctx, result| {
        if ctx.state.borrow().library.seq != seq {
            return;
        }
        let Ok(data) = result else {
            ctx.state.borrow_mut().library.loading = false;
            ui.set_wp_count(0);
            ui.set_grid_loading(false);
            ui.set_grid_state(SharedString::from("⚠ 读取已下载壁纸失败"));
            return;
        };
        let items = data
            .find("items")
            .map(|items| items.array.clone())
            .unwrap_or_default();
        let current_path = ctx
            .state
            .borrow()
            .wall_state
            .find("currentPath")
            .map(|v| v.string.clone())
            .unwrap_or_default();
        let search = ctx
            .state
            .borrow()
            .library
            .searches
            .get(3)
            .cloned()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut cells = Vec::new();
        for item in &items {
            let title = jstr(item, "title");
            if !search.is_empty() && !title.to_ascii_lowercase().contains(&search) {
                continue;
            }
            let path = jstr(item, "path");
            let dir = jstr(item, "dir");
            let store_id = jstr(item, "storeId");
            let is_video = jbool(item, "isVideo");
            let size = jnum(item, "size") as i64;
            let thumb_url = jstr(item, "thumb");
            let in_use = !current_path.is_empty() && path == current_path;
            cells.push(CardCell {
                idx: cells.len() as i32,
                title,
                badge: if is_video {
                    "视频".to_owned()
                } else {
                    "图片".to_owned()
                },
                sub: format!("{:.1} MB", size as f64 / 1_048_576.0),
                action: if in_use {
                    "使用中".to_owned()
                } else {
                    "应用".to_owned()
                },
                kind: if in_use { 3 } else { 0 },
                in_use,
                has_thumb: false,
                thumb: slint::Image::default(),
                progress: -1,
                downloading: false,
                downloaded: true,
                deletable: true,
                key: format!("{dir}|{path}"),
                path,
                media: String::new(),
                thumb_url,
                store_id: store_id.clone(),
                dir,
                is_video,
                size,
            });
        }
        {
            let mut state = ctx.state.borrow_mut();
            state.library.loading = false;
            state.library.cells = cells;
            state.library.count = state.library.cells.len() as i32;
            state.library.page = 1;
            state.library.page_size = PAGE_SIZE;
            state.library.offset = state.library.count;
            if !state.library.downloaded_store_ids.is_empty() {
                // keep
            } else {
                state.library.downloaded_store_ids = items
                    .iter()
                    .map(|item| jstr(item, "storeId"))
                    .filter(|id| !id.is_empty())
                    .collect();
            }
        }
        let empty = ctx.state.borrow().library.cells.is_empty();
        // 已下载列表一次全部载入；同步总数，避免沿用在线商店的计数
        // 在底部显示「加载更多（1 / 3230）」。
        let count = ctx.state.borrow().library.count;
        ui.set_wp_count(count);
        ui.set_grid_loading(false);
        ui.set_grid_state(SharedString::from(if empty {
            if search.is_empty() {
                "还没有下载过在线壁纸"
            } else {
                "没有匹配的已下载壁纸"
            }
        } else {
            ""
        }));
        refresh_library_thumbs(ui, ctx);
        push_library_model(ui, ctx);
    });
}

fn make_list_cell(state: &super::UiState, source: i32, item: &JsonValue) -> CardCell {
    let title = jstr(item, "title");
    let index = jnum(item, "index") as i32;
    let is_video = jbool(item, "isVideo");
    let needs_engine = jbool(item, "needsEngine");
    if source == 2 {
        let dir = jstr(item, "dir");
        let media = jstr(item, "media");
        let store_id = jstr(item, "storeId");
        let category = jstr(item, "category");
        let kind_name = jstr(item, "type");
        let needs_browser = jbool(item, "needsBrowser");
        let downloaded = state.library.downloaded_store_ids.contains(&store_id);
        let badge = if needs_browser {
            "需浏览器引擎".to_owned()
        } else {
            match kind_name.as_str() {
                "web" => "HTML 场景".to_owned(),
                "video" => "视频".to_owned(),
                "image" => "图片".to_owned(),
                _ => String::new(),
            }
        };
        let (action, kind) = if needs_browser {
            (String::new(), 2)
        } else if downloaded {
            ("已下载".to_owned(), 3)
        } else {
            ("下载并应用".to_owned(), 1)
        };
        let sub = {
            let custom = jstr(item, "sub");
            if custom.is_empty() {
                cat_zh(&category)
            } else {
                custom
            }
        };
        CardCell {
            idx: index,
            title,
            badge,
            sub,
            action,
            kind,
            in_use: false,
            has_thumb: false,
            thumb: slint::Image::default(),
            progress: -1,
            downloading: false,
            downloaded,
            deletable: false,
            key: format!("{dir}|{media}"),
            path: String::new(),
            media,
            thumb_url: jstr(item, "thumb"),
            store_id,
            dir,
            is_video,
            size: 0,
        }
    } else {
        let path = jstr(item, "path");
        let in_use = {
            let current = state
                .wall_state
                .find("currentPath")
                .map(|v| v.string.clone())
                .unwrap_or_default();
            !current.is_empty() && current == path
        };
        let badge = if needs_engine {
            "需 WE 引擎".to_owned()
        } else if is_video {
            "视频".to_owned()
        } else {
            "图片".to_owned()
        };
        let (action, kind) = if needs_engine {
            (String::new(), 2)
        } else if in_use {
            ("使用中".to_owned(), 3)
        } else if is_video {
            ("应用动态壁纸".to_owned(), 0)
        } else {
            ("设为桌面壁纸".to_owned(), 0)
        };
        CardCell {
            idx: index,
            title,
            badge,
            sub: String::new(),
            action,
            kind,
            in_use,
            has_thumb: false,
            thumb: slint::Image::default(),
            progress: -1,
            downloading: false,
            downloaded: false,
            deletable: false,
            key: String::new(),
            path,
            media: String::new(),
            thumb_url: String::new(),
            store_id: String::new(),
            dir: String::new(),
            is_video,
            size: 0,
        }
    }
}

fn merge_badge(badge: &str, extra: &str) -> String {
    if badge.is_empty() {
        extra.to_owned()
    } else {
        format!("{badge} · {extra}")
    }
}

fn find_cell(library: &LibraryState, idx: i32) -> Option<CardCell> {
    library.cells.iter().find(|cell| cell.idx == idx).cloned()
}

// ── 缩略图 ───────────────────────────────────────────────────────────────

fn refresh_library_thumbs(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let source = ctx.state.borrow().library.source;
    match source {
        2 | 3 => {
            let urls: Vec<(usize, String)> = {
                let state = ctx.state.borrow();
                state
                    .library
                    .cells
                    .iter()
                    .enumerate()
                    .filter(|(_, cell)| !cell.thumb_url.is_empty() && !cell.has_thumb)
                    .map(|(position, cell)| (position, cell.thumb_url.clone()))
                    .collect()
            };
            // 缓存缩略图可能很大（平均数百 KB）：首屏少量同步解码，
            // 其余交给 16ms 定时器逐个解码，避免一次性阻塞 UI 线程。
            let mut decode_now = 0;
            let mut queue = Vec::new();
            for (position, url) in urls {
                let cached = if source == 2 {
                    super::super::images::cached_remote_thumb(&url)
                } else {
                    let path = thumb_url_path(&url);
                    (!path.is_empty() && std::path::Path::new(&path).is_file()).then_some(path)
                };
                let Some(path) = cached else {
                    if source == 2 {
                        super::super::images::fetch_remote_thumb(url);
                    }
                    continue;
                };
                if decode_now < 8 {
                    decode_now += 1;
                    if let Some(image) = super::load_image_scaled(&path) {
                        set_cell_thumb(ctx, position, image);
                        refresh_card_row(ctx, position);
                    }
                } else {
                    queue.push(position);
                }
            }
            if !queue.is_empty() {
                ctx.state.borrow_mut().library.cached_decode_queue = queue;
                pump_cached_thumb_decode(ui, ctx);
            }
        }
        _ => {
            let queue: Vec<usize> = {
                let state = ctx.state.borrow();
                state
                    .library
                    .cells
                    .iter()
                    .enumerate()
                    .filter(|(_, cell)| cell.idx >= 0 && !cell.has_thumb)
                    .map(|(position, _)| position)
                    .collect()
            };
            ctx.state.borrow_mut().library.thumb_queue = queue;
            pump_thumb_queue(ui, ctx);
        }
    }
}

fn set_cell_thumb(ctx: &Rc<UiContext>, position: usize, image: slint::Image) {
    if let Some(cell) = ctx.state.borrow_mut().library.cells.get_mut(position) {
        cell.thumb = image;
        cell.has_thumb = true;
    }
}

fn store_thumb_path(cell: &CardCell) -> String {
    if cell.thumb_url.is_empty() {
        return String::new();
    }
    if let Some(path) = super::super::images::cached_remote_thumb(&cell.thumb_url) {
        return path;
    }
    thumb_url_path(&cell.thumb_url)
}

thread_local! {
    static CACHED_THUMB_TIMER: std::cell::RefCell<Option<slint::Timer>> =
        const { std::cell::RefCell::new(None) };
}

/// 逐个解码已缓存的远程缩略图（每 16ms 一张），避免阻塞输入事件。
fn pump_cached_thumb_decode(ui: &MainWindow, ctx: &Rc<UiContext>) {
    if ctx.state.borrow().library.cached_decode_queue.is_empty() {
        return;
    }
    let weak = ui.as_weak();
    let ctx = ctx.clone();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::SingleShot,
        std::time::Duration::from_millis(16),
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let position = {
                let mut state = ctx.state.borrow_mut();
                if state.library.cached_decode_queue.is_empty() {
                    return;
                }
                state.library.cached_decode_queue.remove(0)
            };
            let path = {
                let state = ctx.state.borrow();
                state
                    .library
                    .cells
                    .get(position)
                    .map(store_thumb_path)
                    .unwrap_or_default()
            };
            if !path.is_empty() {
                if let Some(image) = super::load_image_scaled(&path) {
                    set_cell_thumb(&ctx, position, image);
                }
            }
            refresh_card_row(&ctx, position);
            pump_cached_thumb_decode(&ui, &ctx);
        },
    );
    CACHED_THUMB_TIMER.with(|slot| *slot.borrow_mut() = Some(timer));
}

fn thumb_url_path(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("https://tidy.thumbs/") {
        std::path::Path::new(
            &crate::wallpaper::thumbnail_cache_service::get_default_thumbnail_cache_directory(),
        )
        .join(rest)
        .to_string_lossy()
        .into_owned()
    } else if let Some(rest) = url.strip_prefix("https://tidy.local/") {
        let data = get_data_directory_path();
        data.join(rest).to_string_lossy().into_owned()
    } else if url.starts_with("http://") || url.starts_with("https://") {
        String::new()
    } else {
        url.to_owned()
    }
}

fn pump_thumb_queue(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let position = {
        let mut state = ctx.state.borrow_mut();
        if state.library.thumb_queue.is_empty() {
            return;
        }
        state.library.thumb_queue.remove(0)
    };
    let (idx, source) = {
        let state = ctx.state.borrow();
        let cell = state
            .library
            .cells
            .get(position)
            .cloned()
            .unwrap_or_default();
        (cell.idx, state.library.source)
    };
    let source_name = if source == 1 { "we" } else { "local" };
    let args = format!("{{\"index\":{idx},\"source\":\"{source_name}\"}}");
    request(ui, ctx, "wallpaper.thumb", &args, move |ui, ctx, result| {
        if let Ok(data) = result {
            let url = jstr(&data, "thumb");
            let file = jstr(&data, "file");
            let path = if !file.is_empty() {
                file
            } else {
                thumb_url_path(&url)
            };
            if !path.is_empty() {
                if let Some(image) = super::load_image_scaled(&path) {
                    let mut state = ctx.state.borrow_mut();
                    if let Some(cell) = state.library.cells.get_mut(position) {
                        cell.thumb = image;
                        cell.has_thumb = true;
                    }
                }
            }
        }
        refresh_card_row(ctx, position);
        pump_thumb_queue(ui, ctx);
    });
}

// ── Slint 模型 ───────────────────────────────────────────────────────────

/// 只刷新一张卡片，避免每张缩略图到达时重写整个网格。
pub(crate) fn refresh_card_row(ctx: &Rc<UiContext>, position: usize) {
    let (model, item) = {
        let state = ctx.state.borrow();
        let Some(model) = state.library.cards_model.clone() else {
            return;
        };
        let Some(cell) = state.library.cells.get(position) else {
            return;
        };
        (model, to_item(cell))
    };
    if position < model.row_count() {
        model.set_row_data(position, item);
    }
}

pub(crate) fn refresh_cards_model(ctx: &Rc<UiContext>) {
    let items = {
        let state = ctx.state.borrow();
        build_items(&state.library).0
    };
    let model = ctx.state.borrow().library.cards_model.clone();
    if let Some(model) = model {
        if model.row_count() == items.len() {
            for (index, item) in items.into_iter().enumerate() {
                model.set_row_data(index, item);
            }
        }
    }
}

pub(crate) fn push_library_model(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let (items, rows, loaded, loading, page, page_count, buttons) = {
        let state = ctx.state.borrow();
        let (items, rows) = build_items(&state.library);
        let page = state.library.page.max(1);
        let page_count = if state.library.source == 3 {
            1
        } else {
            page_count_of(&state.library)
        };
        (
            items,
            rows,
            state.library.cells.len() as i32,
            state.library.loading,
            page.min(page_count.max(1)),
            page_count,
            page_buttons(page, page_count),
        )
    };
    let model = Rc::new(VecModel::from(items));
    ui.set_wallpaper_cards(ModelRc::from(model.clone()));
    ui.set_wp_row_index(ModelRc::new(VecModel::from(rows)));
    ui.set_wp_loaded(loaded);
    ui.set_wp_loading(loading);
    ui.set_wp_page(page);
    ui.set_wp_page_count(page_count);
    ui.set_wp_page_buttons(ModelRc::new(VecModel::from(buttons)));
    ctx.state.borrow_mut().library.cards_model = Some(model);
}

fn build_items(library: &LibraryState) -> (Vec<WallpaperItem>, Vec<i32>) {
    let cols = library.cols.max(1) as usize;
    let cells = &library.cells;
    let rows = cells.len().div_ceil(cols);
    let mut items = Vec::with_capacity(rows * cols);
    for row in 0..rows {
        for col in 0..cols {
            let position = row * cols + col;
            items.push(match cells.get(position) {
                Some(cell) => to_item(cell),
                None => empty_item(),
            });
        }
    }
    let row_index = (0..rows as i32).collect();
    (items, row_index)
}

fn to_item(cell: &CardCell) -> WallpaperItem {
    WallpaperItem {
        idx: cell.idx,
        title: SharedString::from(cell.title.clone()),
        badge: SharedString::from(cell.badge.clone()),
        sub: SharedString::from(cell.sub.clone()),
        action: SharedString::from(cell.action.clone()),
        kind: cell.kind,
        in_use: cell.in_use,
        thumb: cell.thumb.clone(),
        has_thumb: cell.has_thumb,
        progress: cell.progress,
        downloading: cell.downloading,
        downloaded: cell.downloaded,
        deletable: cell.deletable,
        key: SharedString::from(cell.key.clone()),
    }
}

fn empty_item() -> WallpaperItem {
    WallpaperItem {
        idx: -1,
        title: SharedString::default(),
        badge: SharedString::default(),
        sub: SharedString::default(),
        action: SharedString::default(),
        kind: 2,
        in_use: false,
        thumb: slint::Image::default(),
        has_thumb: false,
        progress: 0,
        downloading: false,
        downloaded: false,
        deletable: false,
        key: SharedString::default(),
    }
}

// ── 事件 ─────────────────────────────────────────────────────────────────

fn handle_online_result(ui: &MainWindow, ctx: &Rc<UiContext>, data: &JsonValue) {
    let seq = jnum(data, "seq") as u64;
    let provider = jstr(data, "provider");
    let error = jstr(data, "error");
    {
        let state = ctx.state.borrow();
        if state.library.source != 2 || state.library.seq != seq {
            return;
        }
    }
    if !error.is_empty() {
        let empty = {
            let mut state = ctx.state.borrow_mut();
            state.library.loading = false;
            state.library.scanning = false;
            if state.library.cells.is_empty() {
                state.library.count = 0;
                state.library.page = 1;
            }
            state.library.cells.is_empty()
        };
        ui.set_grid_loading(false);
        if empty {
            ui.set_wp_count(0);
            ui.set_wp_scanning(false);
            ui.set_grid_state(SharedString::from(format!("⚠ {error}")));
        } else {
            super::toast(ui, &format!("⚠ {error}"));
        }
        push_library_model(ui, ctx);
        return;
    }
    if provider == "sucrose" {
        let mut updated_categories = None;
        if let Some(cats) = data.find("categories") {
            if !cats.array.is_empty() {
                let ids: Vec<String> = cats
                    .array
                    .iter()
                    .map(|c| jstr(c, "id"))
                    .filter(|id| !id.is_empty())
                    .collect();
                let labels: Vec<String> = cats
                    .array
                    .iter()
                    .map(|c| {
                        let id = jstr(c, "id");
                        let label = jstr(c, "label");
                        let zh = cat_zh(&id);
                        if zh != id {
                            zh
                        } else if !label.is_empty() {
                            label
                        } else {
                            id
                        }
                    })
                    .collect();
                let mut state = ctx.state.borrow_mut();
                state.library.categories = ids;
                state.library.category_labels = labels;
                if !state.library.category.is_empty()
                    && !state.library.categories.contains(&state.library.category)
                {
                    state.library.category.clear();
                }
                updated_categories = Some((
                    category_ui_labels(&state.library),
                    category_ui_index(&state.library),
                ));
            }
        }
        if let Some((labels, index)) = updated_categories {
            ui.set_wp_categories(ModelRc::new(VecModel::from(labels)));
            ui.set_wp_category_index(index);
        }
    }
    let items = data
        .find("items")
        .map(|value| value.array.clone())
        .unwrap_or_default();
    let new_cells: Vec<CardCell> = {
        let state = ctx.state.borrow();
        let downloaded_ids = state.library.downloaded_store_ids.clone();
        let mut cells = Vec::with_capacity(items.len());
        for item in &items {
            let mut cell = make_list_cell(&state, 2, item);
            if downloaded_ids.contains(&cell.store_id) {
                cell.downloaded = true;
                cell.action = "已下载".to_owned();
                cell.kind = 3;
            }
            cells.push(cell);
        }
        cells
    };
    let (count, empty) = {
        let mut state = ctx.state.borrow_mut();
        state.library.loading = false;
        state.library.scanning = false;
        let base = state.library.cells.len() as i32;
        for (offset, mut cell) in new_cells.into_iter().enumerate() {
            cell.idx = base + offset as i32;
            state.library.cells.push(cell);
        }
        let loaded = state.library.cells.len() as i32;
        let total = jnum(data, "count") as i32;
        let has_more = jbool(data, "hasMore");
        let page = (jnum(data, "page") as i32).max(1);
        let page_size = (jnum(data, "pageSize") as i32).max(1);
        let span = (page - 1) * page_size + loaded;
        let mut count = total.max(span).max(0);
        if has_more {
            count = count.max(span + 1);
        }
        state.library.page = page;
        state.library.page_size = page_size;
        state.library.count = count;
        state.library.offset = loaded;
        (state.library.count, state.library.cells.is_empty())
    };
    ui.set_wp_count(count);
    ui.set_wp_scanning(false);
    ui.set_grid_loading(false);
    ui.set_grid_state(SharedString::from(if empty {
        "暂无匹配的在线壁纸"
    } else {
        ""
    }));
    refresh_library_thumbs(ui, ctx);
    push_library_model(ui, ctx);
}

fn handle_online_details(ui: &MainWindow, ctx: &Rc<UiContext>, data: &JsonValue) {
    let seq = jnum(data, "seq") as u64;
    {
        let state = ctx.state.borrow();
        if state.library.source != 2 || state.library.seq != seq {
            return;
        }
    }
    let mut updated = false;
    {
        let mut state = ctx.state.borrow_mut();
        if let Some(list) = data.find("updates") {
            for entry in &list.array {
                let store_id = jstr(entry, "storeId");
                let uploader = jstr(entry, "uploader");
                if store_id.is_empty() || uploader.is_empty() {
                    continue;
                }
                if let Some(cell) = state
                    .library
                    .cells
                    .iter_mut()
                    .find(|cell| cell.store_id == store_id)
                {
                    let tag = format!("@{uploader}");
                    if !cell.sub.contains(&tag) {
                        if !cell.sub.is_empty() {
                            cell.sub.push_str(" · ");
                        }
                        cell.sub.push_str(&tag);
                        updated = true;
                    }
                }
            }
        }
    }
    if updated {
        refresh_cards_model(ctx);
        let _ = ui;
    }
}

pub(crate) fn on_library_event(ui: &MainWindow, ctx: &Rc<UiContext>, name: &str, data: &JsonValue) {
    match name {
        "scan.done" => {
            let source = jstr(data, "source");
            let current = ctx.state.borrow().library.source;
            if (source == "we" && current == 1) || (source == "local" && current == 0) {
                ctx.state.borrow_mut().library.scanning = false;
                if source == "local" {
                    refresh_folders(ui, ctx);
                }
                load_library(ui, ctx, true);
            }
        }
        "settings.activated" => {
            let should_rescan = {
                let state = ctx.state.borrow();
                state.library.source == 0
                    && !state.library.loading
                    && (!state.folders.is_empty() || !state.local_files.is_empty())
            };
            if should_rescan {
                request(ui, ctx, "wallpaper.rescanLocal", "{}", |ui, ctx, _| {
                    if ctx.state.borrow().library.source == 0 {
                        super::refresh_folders(ui, ctx);
                    }
                });
            }
        }
        "online.result" => {
            handle_online_result(ui, ctx, data);
        }
        "online.details" => {
            handle_online_details(ui, ctx, data);
        }
        "steamPath.saved" => {
            super::toast(ui, "Steam 目录已保存，正在启动 Wallpaper Engine…");
            refresh_folders(ui, ctx);
            if ctx.state.borrow().library.source == 1 {
                launch_we(ui, ctx, true);
            }
        }
        "store.ready" => {
            if ctx.state.borrow().library.source == 2 {
                load_library(ui, ctx, true);
            }
        }
        "store.error" => {
            if ctx.state.borrow().library.source == 2 {
                let message = {
                    let text = jstr(data, "msg");
                    if text.is_empty() {
                        "在线壁纸加载失败".to_owned()
                    } else {
                        text
                    }
                };
                ctx.state.borrow_mut().library.loading = false;
                ui.set_grid_loading(false);
                if ctx.state.borrow().library.cells.is_empty() {
                    ui.set_grid_state(SharedString::from(format!("⚠ {message}")));
                } else {
                    super::toast(ui, &format!("⚠ {message}"));
                }
            }
        }
        "store.progress" => {
            let key = jstr(data, "key");
            let received = jnum(data, "received");
            let total = jnum(data, "total");
            let progress = if total > 0.0 {
                ((received / total) * 100.0).clamp(0.0, 100.0) as i32
            } else {
                -2
            };
            let changed_position = {
                let mut state = ctx.state.borrow_mut();
                let mut changed = None;
                for (position, cell) in state.library.cells.iter_mut().enumerate() {
                    if cell.key == key {
                        if !cell.downloading || cell.progress != progress {
                            cell.downloading = true;
                            cell.progress = progress;
                            changed = Some(position);
                        }
                        break;
                    }
                }
                changed
            };
            if let Some(position) = changed_position {
                refresh_card_row(ctx, position);
            }
        }
        "store.downloaded" => {
            let key = jstr(data, "key");
            let path = jstr(data, "path");
            let store_id = key
                .split('|')
                .next()
                .map(|dir| {
                    ctx.state
                        .borrow()
                        .library
                        .cells
                        .iter()
                        .find(|cell| cell.dir == dir)
                        .map(|cell| cell.store_id.clone())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            let changed_positions = {
                let mut state = ctx.state.borrow_mut();
                if !store_id.is_empty() {
                    state.library.downloaded_store_ids.insert(store_id.clone());
                }
                let mut changed = Vec::new();
                for (position, cell) in state.library.cells.iter_mut().enumerate() {
                    if cell.key == key {
                        cell.downloading = false;
                        cell.progress = -1;
                        cell.downloaded = true;
                        cell.action = "已下载, 见\"已下载\"列表".to_owned();
                        cell.kind = 3;
                        changed.push(position);
                    }
                }
                changed
            };
            for position in changed_positions {
                refresh_card_row(ctx, position);
            }
            if !path.is_empty() {
                let args = format!(
                    "{{\"path\":\"{}\",\"source\":\"sucrose_store\"}}",
                    crate::utils::json_escape_utf8(&path)
                );
                request(ui, ctx, "wallpaper.apply", &args, |ui, ctx, result| {
                    match result {
                        Ok(_) => super::toast(ui, "✅ 已应用商店壁纸"),
                        Err(error) => super::toast(ui, &format!("⚠ 应用失败: {error}")),
                    }
                    super::refresh_wallpaper_state(ui, ctx);
                });
            }
            {
                let mut state = ctx.state.borrow_mut();
                state.library.downloads_loaded = false;
            }
        }
        "store.applyFailed" => {
            let key = jstr(data, "key");
            let changed_positions = {
                let mut state = ctx.state.borrow_mut();
                let mut changed = Vec::new();
                for (position, cell) in state.library.cells.iter_mut().enumerate() {
                    if cell.key == key {
                        cell.downloading = false;
                        cell.progress = -1;
                        changed.push(position);
                    }
                }
                changed
            };
            for position in changed_positions {
                refresh_card_row(ctx, position);
            }
            super::toast(ui, "⚠ 下载失败，请检查网络");
        }
        "store.applied" => {
            super::toast(ui, "✅ 已应用商店壁纸");
        }
        _ => {}
    }
}

// ── 静态壁纸分辨率提示 ───────────────────────────────────────────────────

/// 读取常见静态图片格式的像素尺寸（仅解析文件头，不整图解码）。
fn image_file_dimensions(path: &str) -> Option<(u32, u32)> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(1_048_576).read_to_end(&mut bytes).ok()?;
    if bytes.len() >= 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" && &bytes[12..16] == b"IHDR" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 26 && &bytes[..2] == b"BM" {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
        let (w, h) = (w.unsigned_abs(), h.unsigned_abs());
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut i = 2usize;
        while i + 9 <= bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            if marker == 0xFF {
                i += 1;
                continue;
            }
            if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
                i += 2;
                continue;
            }
            let length = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if length < 2 {
                break;
            }
            let is_sof = (0xC0..=0xC3).contains(&marker)
                || (0xC5..=0xC7).contains(&marker)
                || (0xC9..=0xCB).contains(&marker)
                || (0xCD..=0xCF).contains(&marker);
            if is_sof {
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                return (w > 0 && h > 0).then_some((w, h));
            }
            i += 2 + length;
        }
    }
    None
}

/// 图片分辨率明显低于屏幕时，提示全屏放大后的模糊风险。
fn low_resolution_warning(path: &str) -> Option<String> {
    let (w, h) = image_file_dimensions(path)?;
    let (sw, sh) = unsafe {
        (
            windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
            ),
            windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
            ),
        )
    };
    if sw <= 0 || sh <= 0 {
        return None;
    }
    let (sw, sh) = (sw as f64, sh as f64);
    let scale = (sw / f64::from(w)).max(sh / f64::from(h));
    if scale >= 1.5 {
        Some(format!(
            "⚠ 原图 {w}×{h} 分辨率较低，全屏显示会放大 {scale:.1} 倍，可能不够清晰"
        ))
    } else {
        None
    }
}

// ── 分类中文名 ───────────────────────────────────────────────────────────

fn cat_zh(category: &str) -> String {
    let value = match category {
        "Abstract" => "抽象",
        "Ambience" => "氛围",
        "Animals" => "动物",
        "Animation" => "动画",
        "Anime" => "动漫",
        "Architecture and Buildings" => "建筑与建筑物",
        "Artificial Intelligence" => "人工智能",
        "Artworks" => "艺术作品",
        "Bard" => "诗人",
        "Black and White" => "黑白",
        "Brands" => "品牌",
        "Cartoon and Comics" => "卡通与漫画",
        "Cities and Places" => "城市与地点",
        "Clouds and Skies" => "云和天空",
        "Colorful" => "多彩的",
        "Colorful Gradients" => "多彩渐变",
        "Comic Books" => "漫画书",
        "Cute" => "可爱",
        "Digital Art" => "数字艺术",
        "Dynamic" => "动态",
        "Education" => "教育",
        "Enchanted Forests" => "仙境森林",
        "Fantasy" => "幻想",
        "Fashion" => "时尚",
        "Film and TV" => "电影和电视",
        "Food and Drinks" => "食品与饮料",
        "Galaxy" => "星系",
        "Game" => "游戏",
        "Geometric Patterns" => "几何图案",
        "Halloween" => "万圣节",
        "Holidays" => "假期",
        "Horror" => "恐怖",
        "Inspirational Quotes" => "启发引用",
        "Kids and Cartoon" => "儿童和卡通",
        "Landscape" => "风景",
        "Lifestyle" => "生活方式",
        "Line Art" => "线条艺术",
        "Love" => "爱",
        "Medieval" => "中世纪",
        "Minimalist" => "极简",
        "Music" => "音乐",
        "Nature" => "自然",
        "Nightscapes" => "夜景",
        "Patterns and Textures" => "图案和纹理",
        "Persons" => "人物",
        "Pixel Art" => "像素艺术",
        "Retro" => "复古",
        "Science" => "科学",
        "Science Fiction" => "科幻小说",
        "Seasons" => "季节",
        "Sky" => "天空",
        "Software" => "软件",
        "Space" => "太空",
        "Sports" => "体育",
        "Superheroes" => "超级英雄",
        "System" => "系统",
        "Tavern" => "酒馆",
        "Technology" => "技术",
        "Temple" => "寺庙",
        "Time" => "时间",
        "Underwater and Marine" => "水下和海洋",
        "Vehicles" => "车辆",
        "Vintage" => "复古",
        "War" => "战争",
        "Workshop" => "工作坊",
        _ => return category.to_owned(),
    };
    value.to_owned()
}

#[cfg(test)]
mod tests {
    use super::image_file_dimensions;

    #[test]
    fn reads_png_dimensions() {
        let dir = std::env::temp_dir().join("np_test_dims");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("a.png");
        let mut data = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        data.extend_from_slice(b"IHDR");
        data.extend_from_slice(&640u32.to_be_bytes());
        data.extend_from_slice(&360u32.to_be_bytes());
        std::fs::write(&path, &data).unwrap();
        assert_eq!(
            image_file_dimensions(&path.to_string_lossy()),
            Some((640, 360))
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn reads_jpeg_sof_dimensions() {
        let dir = std::env::temp_dir().join("np_test_dims");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("a.jpg");
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        // SOF0: length 8, precision 8, height 371, width 562
        data.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x08, 0x08]);
        data.extend_from_slice(&371u16.to_be_bytes());
        data.extend_from_slice(&562u16.to_be_bytes());
        data.extend_from_slice(&[0x03]);
        std::fs::write(&path, &data).unwrap();
        assert_eq!(
            image_file_dimensions(&path.to_string_lossy()),
            Some((562, 371))
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rejects_non_image_headers() {
        let dir = std::env::temp_dir().join("np_test_dims");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("a.bin");
        std::fs::write(&path, b"not an image at all........").unwrap();
        assert_eq!(image_file_dimensions(&path.to_string_lossy()), None);
        let _ = std::fs::remove_file(&path);
    }
}
