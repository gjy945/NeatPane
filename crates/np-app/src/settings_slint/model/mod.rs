//! Slint 设置界面的数据模型与交互逻辑。
//!
//! 严格对齐旧 Web 设置页（assets/web-settings/bridge.js）：读取/写入命令、
//! 选项顺序、条件显示与提示文案保持一致。

mod extras;
mod library;
mod settings_ui;
mod widget_editor;

pub(crate) use extras::*;
pub(crate) use library::*;
pub(crate) use settings_ui::*;
pub(crate) use widget_editor::{
    handle_back as handle_widget_editor_back,
    handle_reset_defaults as handle_widget_editor_reset_defaults,
    handle_row_action as handle_widget_editor_row_action,
    handle_select as handle_widget_editor_select,
};

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use super::ui::{MainWindow, UiContext};
use super::{SettingCard, SettingItem, WallpaperItem, WidgetEditorRow};
use crate::json_value::{parse_json, JsonValue};

// ── 常量 ─────────────────────────────────────────────────────────────────

/// 壁纸库每页条数（与 Web 设置页一致）。
pub(super) const PAGE_SIZE: i32 = 24;

/// 壁纸播放规则：(设置键, 文案)。
pub(super) const RULE_KEYS: [(&str, &str); 8] = [
    ("focus", "其他窗口在前台时"),
    ("maximize", "其他窗口最大化时"),
    ("fullscreen", "其他窗口全屏时"),
    ("audio", "其他程序播放音频时"),
    ("sleep", "系统休眠时"),
    ("screensaver", "屏幕保护启动时"),
    ("battery", "使用电池供电时"),
    ("batterySaver", "开启节电模式时"),
];

/// 壁纸帧率上限选项（0 = 不限制）。
pub(super) const FPS_LIMIT_VALUES: [i32; 3] = [0, 30, 60];

/// 壁纸帧率上限文案。
pub(super) const FPS_LIMIT_LABELS: [&str; 3] = ["不限制", "30 FPS", "60 FPS"];

// ── 状态 ─────────────────────────────────────────────────────────────────

#[derive(Default, Clone)]
pub(super) struct ContextMenuState {
    pub(super) idx: i32,
}

#[derive(Default, Clone)]
pub(super) struct PendingDelete {
    pub(super) source: i32,
    pub(super) path: String,
    pub(super) dir: String,
    pub(super) title: String,
}

#[derive(Default)]
pub(super) struct UiState {
    pub(super) settings: Option<JsonValue>,
    pub(super) host_dark: bool,
    pub(super) host_languages: Vec<(String, String)>,
    pub(super) host_version: String,
    pub(super) wall_state: JsonValue,
    pub(super) online_wallhaven_key: String,
    pub(super) online_unsplash_key: String,
    pub(super) online_meta: JsonValue,
    pub(super) status_playing: bool,
    pub(super) status_paused: bool,
    pub(super) rotation: JsonValue,
    pub(super) folders: Vec<String>,
    pub(super) local_files: Vec<String>,
    pub(super) widget_items: Vec<JsonValue>,
    pub(super) legacy_widgets: Vec<String>,
    pub(super) widget_filter: i32,
    pub(super) widget_editor_open: bool,
    pub(super) widget_editor_id: String,
    pub(super) widget_editor_package_id: String,
    pub(super) widget_editor_name: String,
    pub(super) widget_editor_rows: Vec<WidgetEditorRow>,
    pub(super) layout_backups: Vec<JsonValue>,
    pub(super) full_backups: Vec<JsonValue>,
    pub(super) backup_active_op: u64,
    pub(super) backup_last_done_op: u64,
    pub(super) library: LibraryState,
    pub(super) pending_slider: Option<(String, f32)>,
    pub(super) focus_dock_pending: bool,
    pub(super) cards: Option<CardModels>,
    /// 设置窗口当前是否被用户关闭（原生隐藏）；再次 Show 时需要刷新数据。
    pub(super) window_hidden: bool,
    /// 窗口是否已经完成过首次显示（用于仅在首次/重新打开时居中）。
    pub(super) window_shown_once: bool,
    /// settings.read 连续失败次数（用于退避重试，成功后清零）。
    pub(super) settings_read_retries: u32,
    /// 内容加载看门狗：已排队的检查与剩余检查次数，防止响应丢失后永久空白。
    pub(super) content_watchdog_pending: bool,
    pub(super) content_watchdog_attempts: u32,
    pub(super) install_pending: Option<(String, String)>,
    pub(super) ctx_menu: Option<ContextMenuState>,
    pub(super) pending_delete: Option<PendingDelete>,
    /// Per-widget style scope selected on the appearance page ("" = global).
    pub(super) style_scope: String,
    /// Target list mirrored from `widgetStyles` for the scope dropdown.
    pub(super) style_targets: Vec<(String, String)>,
    /// Options of the 「从其他组件复制样式」 dropdown: target ids ("" = global).
    pub(super) style_copy_sources: Vec<String>,
    /// Selected color picker setting id while the inline picker is open.
    pub(super) color_pick_id: String,
    pub(super) color_pick_recent: Vec<String>,
}

pub(super) struct LibraryState {
    pub(super) source: i32,
    pub(super) searches: [String; 4],
    pub(super) category: String,
    pub(super) categories: Vec<String>,
    pub(super) category_labels: Vec<String>,
    pub(super) online_provider: String,
    pub(super) online_providers: Vec<(String, String)>,
    pub(super) online_sorts: Vec<(String, String)>,
    pub(super) online_sort: String,
    pub(super) online_sort_index: i32,
    pub(super) page: i32,
    pub(super) page_size: i32,
    pub(super) online_force_refresh: bool,
    pub(super) offset: i32,
    pub(super) count: i32,
    pub(super) scanning: bool,
    pub(super) loading: bool,
    pub(super) cells: Vec<CardCell>,
    pub(super) cols: i32,
    pub(super) seq: u64,
    pub(super) search_edit_at: Option<std::time::Instant>,
    pub(super) downloads_loaded: bool,
    pub(super) store_requested: bool,
    pub(super) downloaded_store_ids: HashSet<String>,
    pub(super) cards_model: Option<Rc<VecModel<WallpaperItem>>>,
    pub(super) thumb_queue: Vec<usize>,
    pub(super) cached_decode_queue: Vec<usize>,
}

impl Default for LibraryState {
    fn default() -> Self {
        Self {
            source: 0,
            searches: Default::default(),
            category: String::new(),
            categories: Vec::new(),
            category_labels: Vec::new(),
            online_provider: "sucrose".to_owned(),
            online_providers: Vec::new(),
            online_sorts: Vec::new(),
            online_sort: String::new(),
            online_sort_index: 0,
            page: 1,
            page_size: PAGE_SIZE,
            online_force_refresh: false,
            offset: 0,
            count: 0,
            scanning: false,
            loading: false,
            cells: Vec::new(),
            cols: 4,
            seq: 0,
            search_edit_at: None,
            downloads_loaded: false,
            store_requested: false,
            downloaded_store_ids: HashSet::new(),
            cards_model: None,
            thumb_queue: Vec::new(),
            cached_decode_queue: Vec::new(),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct CardCell {
    pub(super) idx: i32,
    pub(super) title: String,
    pub(super) badge: String,
    pub(super) sub: String,
    pub(super) action: String,
    pub(super) kind: i32,
    pub(super) in_use: bool,
    pub(super) has_thumb: bool,
    pub(super) thumb: slint::Image,
    pub(super) progress: i32,
    pub(super) downloading: bool,
    pub(super) downloaded: bool,
    pub(super) deletable: bool,
    pub(super) key: String,
    pub(super) path: String,
    pub(super) media: String,
    pub(super) thumb_url: String,
    pub(super) store_id: String,
    pub(super) dir: String,
    pub(super) is_video: bool,
    pub(super) size: i64,
}

#[derive(Clone)]
pub(super) struct ItemLoc {
    pub(super) items: Rc<VecModel<SettingItem>>,
    pub(super) index: usize,
}

#[derive(Clone, Default)]
pub(super) struct CardModels {
    pub(super) wallpaper: Option<Rc<VecModel<SettingCard>>>,
    pub(super) general: Option<Rc<VecModel<SettingCard>>>,
    pub(super) personalization: Option<Rc<VecModel<SettingCard>>>,
    pub(super) category: Option<Rc<VecModel<SettingCard>>>,
    pub(super) about: Option<Rc<VecModel<SettingCard>>>,
    pub(super) locs: HashMap<String, ItemLoc>,
}

#[derive(Default)]
pub(super) struct Registry {
    pub(super) locs: HashMap<String, ItemLoc>,
}

// ── 请求通道 ─────────────────────────────────────────────────────────────

pub(super) type ResponseFn =
    Box<dyn FnOnce(&MainWindow, &Rc<UiContext>, Result<JsonValue, String>)>;

thread_local! {
    static PENDING: RefCell<HashMap<i32, ResponseFn>> = RefCell::new(HashMap::new());
    static CURRENT: RefCell<Option<(slint::Weak<MainWindow>, Rc<UiContext>)>> =
        const { RefCell::new(None) };
    static TOAST_TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

pub(super) fn request<F>(ui: &MainWindow, ctx: &Rc<UiContext>, cmd: &str, args: &str, callback: F)
where
    F: FnOnce(&MainWindow, &Rc<UiContext>, Result<JsonValue, String>) + 'static,
{
    let _ = ui;
    let id = super::next_request_id();
    PENDING.with(|pending| {
        pending.borrow_mut().insert(id, Box::new(callback));
    });
    let frame = format!(
        "{{\"id\":{id},\"cmd\":\"{}\",\"args\":{}}}",
        crate::utils::json_escape_utf8(cmd),
        if args.trim().is_empty() { "{}" } else { args }
    );
    super::post_request_to_main(ctx.host, frame);
}

pub(super) fn resolve_response(id: i32, frame: &str) {
    let callback = PENDING.with(|pending| pending.borrow_mut().remove(&id));
    let Some(callback) = callback else {
        return;
    };
    let Some((ui, ctx)) = current() else {
        return;
    };
    let Ok(value) = parse_json(frame) else {
        return;
    };
    let ok = value
        .find("ok")
        .is_some_and(|ok| ok.is_boolean() && ok.boolean);
    if ok {
        callback(
            &ui,
            &ctx,
            Ok(value.find("data").cloned().unwrap_or_default()),
        );
    } else {
        let error = value
            .find("error")
            .map(|error| {
                if error.is_string() {
                    error.string.clone()
                } else {
                    String::new()
                }
            })
            .unwrap_or_default();
        callback(&ui, &ctx, Err(error));
    }
}

fn current() -> Option<(MainWindow, Rc<UiContext>)> {
    CURRENT.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|(weak, ctx)| weak.upgrade().map(|ui| (ui, ctx.clone())))
    })
}

// ── 生命周期与刷新 ───────────────────────────────────────────────────────

/// 设置窗口关闭后清理线程本地状态：UI 线程常驻，不能让上一会话的界面状态、
/// 未决回调与定时器（捕获了 `Rc<UiContext>`）跨会话滞留。
pub(super) fn unboot() {
    CURRENT.with(|slot| *slot.borrow_mut() = None);
    TOAST_TIMER.with(|slot| *slot.borrow_mut() = None);
    PENDING.with(|pending| pending.borrow_mut().clear());
    library::reset_session_timers();
    extras::reset_pending_action();
}

pub(super) fn boot(ui: &MainWindow, ctx: &Rc<UiContext>) {
    CURRENT.with(|slot| *slot.borrow_mut() = Some((ui.as_weak(), ctx.clone())));

    request(ui, ctx, "host.info", "{}", |ui, ctx, result| {
        let Ok(data) = result else { return };
        {
            let mut state = ctx.state.borrow_mut();
            state.host_dark = data.find("dark").is_some_and(|v| v.boolean);
            state.host_version = data
                .find("version")
                .map(|v| v.string.clone())
                .unwrap_or_default();
            let mut languages = Vec::new();
            if let Some(list) = data.find("languages") {
                for language in &list.array {
                    let code = language
                        .find("code")
                        .map(|v| v.string.clone())
                        .unwrap_or_default();
                    let name = language
                        .find("name")
                        .map(|v| v.string.clone())
                        .unwrap_or_default();
                    if !code.is_empty() {
                        languages.push((code, name));
                    }
                }
            }
            state.host_languages = languages;
        }
        ui.set_host_dark(ctx.state.borrow().host_dark);
        rebuild_settings(ui, ctx);
    });

    request_settings(ui, ctx);
    request(ui, ctx, "online.config", "{}", |ui, ctx, result| {
        if let Ok(data) = result {
            {
                let mut state = ctx.state.borrow_mut();
                state.online_wallhaven_key = jstr(&data, "wallhaven");
                state.online_unsplash_key = jstr(&data, "unsplash");
            }
            rebuild_wallpaper_cards(ui, ctx);
            load_online_meta(ui, ctx);
        }
    });
    refresh_wallpaper_state(ui, ctx);
    refresh_folders(ui, ctx);
    refresh_widgets(ui, ctx);
    refresh_backups(ui, ctx);
    load_initial_library(ui, ctx);
}

/// 设置窗口从隐藏状态重新打开时刷新模型数据，避免展示上次关闭时的陈旧内容。
pub(super) fn refresh_on_show(ui: &MainWindow, ctx: &Rc<UiContext>) {
    refresh_settings(ui, ctx);
    refresh_wallpaper_state(ui, ctx);
    refresh_folders(ui, ctx);
    refresh_widgets(ui, ctx);
    refresh_backups(ui, ctx);
    load_initial_library(ui, ctx);
    load_online_meta(ui, ctx);
}

/// 窗口显示后确认设置内容确实已加载；若 settings.read 响应丢失导致卡片模型
/// 一直为空，则延时重发请求，保证设置页不会永久空白。多次仍失败后放弃，
/// 避免宿主异常时无限发请求。
pub(super) fn ensure_content_loaded(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let should_arm = {
        let mut state = ctx.state.borrow_mut();
        let missing = state.settings.is_none() || state.cards.is_none();
        if !missing || state.window_hidden {
            state.content_watchdog_pending = false;
            state.content_watchdog_attempts = 0;
            false
        } else if state.content_watchdog_pending || state.content_watchdog_attempts >= 8 {
            false
        } else {
            state.content_watchdog_pending = true;
            state.content_watchdog_attempts += 1;
            true
        }
    };
    if !should_arm {
        return;
    }
    let weak = ui.as_weak();
    let ctx = ctx.clone();
    slint::Timer::single_shot(Duration::from_millis(800), move || {
        let Some(ui) = weak.upgrade() else { return };
        {
            let mut state = ctx.state.borrow_mut();
            state.content_watchdog_pending = false;
            if state.window_hidden {
                return;
            }
        }
        // 回调里请求成功会重建卡片并重置计数；否则继续守候。
        if ctx.state.borrow().settings.is_none() || ctx.state.borrow().cards.is_none() {
            request_settings(&ui, &ctx);
            ensure_content_loaded(&ui, &ctx);
        }
    });
}

pub(super) fn on_image_ready(_ui: &MainWindow, ctx: &Rc<UiContext>, key: &str, path: &str) {
    // Skip decoding when the thumbnail belongs to a page that is no longer
    // displayed; otherwise stale downloads would block the UI thread.
    let wanted = {
        let state = ctx.state.borrow();
        state
            .library
            .cells
            .iter()
            .any(|cell| cell.thumb_url == key && !cell.has_thumb)
    };
    if !wanted {
        return;
    }
    let Some(image) = load_image_scaled(path) else {
        return;
    };
    let positions = {
        let mut state = ctx.state.borrow_mut();
        let mut positions = Vec::new();
        for (position, cell) in state.library.cells.iter_mut().enumerate() {
            if cell.thumb_url == key && !cell.has_thumb {
                cell.thumb = image.clone();
                cell.has_thumb = true;
                positions.push(position);
            }
        }
        positions
    };
    for position in positions {
        refresh_card_row(ctx, position);
    }
}

pub(super) fn flush_pending_slider(_ui: &MainWindow, ctx: &Rc<UiContext>) {
    let pending = ctx.state.borrow_mut().pending_slider.take();
    if let Some((id, value)) = pending {
        if let Some((ui, _)) = current() {
            apply_slider_value(&ui, ctx, &id, value);
        }
    }
}

pub(super) fn on_event(ui: &MainWindow, ctx: &Rc<UiContext>, name: &str, data: &str) {
    let Ok(value) = parse_json(data) else {
        return;
    };
    match name {
        "status" => {
            let memory = value.find("memoryMb").map(|v| v.number).unwrap_or(0.0);
            let playing = value.find("playing").is_some_and(|v| v.boolean);
            let paused = value.find("paused").is_some_and(|v| v.boolean);
            let state = if playing && paused {
                2
            } else if playing {
                1
            } else {
                0
            };
            ui.set_status_memory(SharedString::from(format!("{memory:.1} MB")));
            ui.set_status_playing(playing);
            ui.set_status_state(state);
            ui.set_status_play(SharedString::from(match state {
                1 => "壁纸播放中",
                2 => "壁纸已暂停",
                _ => "壁纸已停止",
            }));
            let changed = {
                let mut ui_state = ctx.state.borrow_mut();
                let changed =
                    ui_state.status_playing != playing || ui_state.status_paused != paused;
                ui_state.status_playing = playing;
                ui_state.status_paused = paused;
                changed
            };
            if changed {
                refresh_wallpaper_state(ui, ctx);
            }
        }
        "theme.changed" => {
            let mode = value
                .find("mode")
                .map(|mode| mode.number as i32)
                .unwrap_or(0)
                .clamp(0, 2);
            ui.set_theme_mode(mode);
        }
        "exit.confirm" => {
            ui.set_exit_confirm_visible(true);
        }
        "wallpaper.applyFailed" => {
            let msg = jstr(&value, "msg");
            let text = if msg.is_empty() {
                "应用动态壁纸失败".to_owned()
            } else {
                format!("应用失败：{msg}")
            };
            toast(ui, &text);
        }
        "backup.progress" | "backup.done" => {
            extras::on_backup_event(ui, ctx, name, &value);
        }
        "widgets.editorOpen" => {
            widget_editor::open(ui, ctx, &value);
        }
        _ => {
            library::on_library_event(ui, ctx, name, &value);
        }
    }
}

// ── 共享辅助 ─────────────────────────────────────────────────────────────

pub(super) fn jstr(value: &JsonValue, key: &str) -> String {
    value
        .find(key)
        .map(|v| v.string.clone())
        .unwrap_or_default()
}

pub(super) fn jnum(value: &JsonValue, key: &str) -> f64 {
    value.find(key).map(|v| v.number).unwrap_or(0.0)
}

pub(super) fn jbool(value: &JsonValue, key: &str) -> bool {
    value.find(key).is_some_and(|v| v.boolean)
}

/// 壁纸库缩略图的最大边长（与本地缩略图生成尺寸一致）。
pub(super) const LIBRARY_THUMB_MAX: u32 = 320;

/// 按比例缩小 RGBA 图像到 `max_w`×`max_h` 以内（双线性，不放大）。
fn scale_rgba_buffer(
    source: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
    max_w: u32,
    max_h: u32,
) -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
    let (source_w, source_h) = (source.width(), source.height());
    if source_w == 0 || source_h == 0 {
        return slint::SharedPixelBuffer::new(1, 1);
    }
    let scale = (max_w as f64 / source_w as f64)
        .min(max_h as f64 / source_h as f64)
        .min(1.0);
    let target_w = ((source_w as f64 * scale).round() as u32).max(1);
    let target_h = ((source_h as f64 * scale).round() as u32).max(1);
    if target_w == source_w && target_h == source_h {
        return source.clone();
    }
    let src = source.as_slice();
    let mut target = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(target_w, target_h);
    let dst = target.make_mut_slice();
    for y in 0..target_h {
        let fy = ((y as f64 + 0.5) * source_h as f64 / target_h as f64 - 0.5)
            .clamp(0.0, (source_h - 1) as f64);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(source_h - 1);
        let wy = (fy - y0 as f64) as f32;
        for x in 0..target_w {
            let fx = ((x as f64 + 0.5) * source_w as f64 / target_w as f64 - 0.5)
                .clamp(0.0, (source_w - 1) as f64);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(source_w - 1);
            let wx = (fx - x0 as f64) as f32;
            let p00 = src[(y0 * source_w + x0) as usize];
            let p10 = src[(y0 * source_w + x1) as usize];
            let p01 = src[(y1 * source_w + x0) as usize];
            let p11 = src[(y1 * source_w + x1) as usize];
            let lerp = |a: u8, b: u8, c: u8, d: u8| -> u8 {
                let top = a as f32 * (1.0 - wx) + b as f32 * wx;
                let bottom = c as f32 * (1.0 - wx) + d as f32 * wx;
                (top * (1.0 - wy) + bottom * wy) as u8
            };
            dst[(y * target_w + x) as usize] = slint::Rgba8Pixel {
                r: lerp(p00.r, p10.r, p01.r, p11.r),
                g: lerp(p00.g, p10.g, p01.g, p11.g),
                b: lerp(p00.b, p10.b, p01.b, p11.b),
                a: lerp(p00.a, p10.a, p01.a, p11.a),
            };
        }
    }
    target
}

/// 加载壁纸缩略图：解码后立即缩到 `LIBRARY_THUMB_MAX` 以内。
///
/// 商店/已下载壁纸的 thumbnail.jpg 是 1920×1080，直接以 RGBA 常驻
/// 每张约 8MB；整页 60 张会占数百 MB。缩到 320px 后每张约 0.2MB。
pub(super) fn load_image_scaled(path: &str) -> Option<slint::Image> {
    let image = slint::Image::load_from_path(std::path::Path::new(path)).ok()?;
    let source = image.to_rgba8()?;
    Some(slint::Image::from_rgba8(scale_rgba_buffer(
        &source,
        LIBRARY_THUMB_MAX,
        LIBRARY_THUMB_MAX,
    )))
}

pub(super) fn toast(ui: &MainWindow, text: &str) {
    ui.set_toast_text(SharedString::from(text));
    ui.set_toast_visible(true);
    let weak = ui.as_weak();
    let timer = Timer::default();
    timer.start(
        TimerMode::SingleShot,
        Duration::from_millis(2600),
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_toast_visible(false);
            }
        },
    );
    TOAST_TIMER.with(|slot| *slot.borrow_mut() = Some(timer));
}

pub(super) fn bool_str(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

/// 更新某个设置项在模型中的显示文本 / 数值（滑块拖动时避免整页重建）。
pub(super) fn update_item_view(ctx: &Rc<UiContext>, id: &str, num: Option<f32>, text: &str) {
    let loc = {
        let state = ctx.state.borrow();
        state
            .cards
            .as_ref()
            .and_then(|cards| cards.locs.get(id).cloned())
    };
    let Some(loc) = loc else { return };
    if let Some(mut item) = loc.items.row_data(loc.index) {
        if let Some(num) = num {
            item.num = num;
        }
        item.text = SharedString::from(text);
        loc.items.set_row_data(loc.index, item);
    }
}

pub(super) fn push_setting_card(
    registry: &mut Registry,
    title: &str,
    hint: &str,
    items: Vec<SettingItem>,
) -> SettingCard {
    let model = Rc::new(VecModel::from(items));
    for (index, item) in model.iter().enumerate() {
        if !item.id.is_empty() {
            registry.locs.insert(
                item.id.to_string(),
                ItemLoc {
                    items: model.clone(),
                    index,
                },
            );
        }
    }
    SettingCard {
        title: SharedString::from(title),
        hint: SharedString::from(hint),
        hint_tone: -1,
        items: ModelRc::from(model),
    }
}

/// 将扩展名字符串拆成展示标签（去重、统一小写、最多 8 个）。
pub(crate) fn category_tags(extensions: &str) -> ModelRc<SharedString> {
    let mut tags: Vec<SharedString> = Vec::new();
    for raw in extensions
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '，' | '；' | '、' | '/'))
    {
        let token = raw.trim().trim_start_matches('*').trim_start_matches('.');
        if token.is_empty() {
            continue;
        }
        let tag = format!(".{}", token.to_lowercase());
        if tags.iter().any(|existing| existing.as_str() == tag) {
            continue;
        }
        tags.push(SharedString::from(tag));
        if tags.len() >= 8 {
            break;
        }
    }
    ModelRc::new(VecModel::from(tags))
}

pub(super) fn model_of<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

pub(super) fn strings(values: &[&str]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        values
            .iter()
            .map(|value| SharedString::from(*value))
            .collect::<Vec<_>>(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_buffer_fits_limits_and_preserves_aspect() {
        let mut source = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(1920, 1080);
        for pixel in source.make_mut_slice() {
            *pixel = slint::Rgba8Pixel {
                r: 200,
                g: 100,
                b: 50,
                a: 255,
            };
        }
        let scaled = scale_rgba_buffer(&source, LIBRARY_THUMB_MAX, LIBRARY_THUMB_MAX);
        assert_eq!((scaled.width(), scaled.height()), (320, 180));
        let pixel = scaled.as_slice()[0];
        assert_eq!((pixel.r, pixel.g, pixel.b, pixel.a), (200, 100, 50, 255));
    }

    #[test]
    fn scaled_buffer_does_not_enlarge_small_images() {
        let source = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(100, 50);
        let scaled = scale_rgba_buffer(&source, LIBRARY_THUMB_MAX, LIBRARY_THUMB_MAX);
        assert_eq!((scaled.width(), scaled.height()), (100, 50));
    }
}
