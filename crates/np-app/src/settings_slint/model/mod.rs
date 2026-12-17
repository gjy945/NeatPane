//! Slint 设置界面的数据模型与交互逻辑。
//!
//! 严格对齐旧 Web 设置页（assets/web-settings/bridge.js）：读取/写入命令、
//! 选项顺序、条件显示与提示文案保持一致。

mod extras;
mod library;
mod settings_ui;

pub(crate) use extras::*;
pub(crate) use library::*;
pub(crate) use settings_ui::*;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use super::ui::{MainWindow, UiContext};
use super::{SettingCard, SettingItem, WallpaperItem};
use crate::json_value::{parse_json, JsonValue};

// ── 常量 ─────────────────────────────────────────────────────────────────

/// 壁纸库每页条数（与 Web 设置页一致）。
pub(super) const PAGE_SIZE: i32 = 60;

/// 壁纸播放规则：(设置键, 文案, 是否支持「仅静音」)。
pub(super) const RULE_KEYS: [(&str, &str, bool); 8] = [
    ("focus", "其他窗口在前台时", false),
    ("maximize", "其他窗口最大化时", false),
    ("fullscreen", "其他窗口全屏时", false),
    ("audio", "其他程序播放音频时", true),
    ("sleep", "系统休眠时", false),
    ("screensaver", "屏幕保护运行时", false),
    ("battery", "笔记本电脑使用电池时", false),
    ("batterySaver", "电池节能模式开启时", false),
];

/// 任务栏动态主题规则：(设置键, 文案)。
pub(super) const TASKBAR_DYNAMIC_RULES: [(&str, &str); 3] = [
    ("dynamicVisibleWindow", "有可见窗口时"),
    ("dynamicMaximizedWindow", "有最大化窗口时"),
    ("dynamicShellUi", "显示 Shell UI 时"),
];

/// 壁纸帧率上限选项（0 = 不限制）。
pub(super) const FPS_LIMIT_VALUES: [i32; 5] = [0, 60, 30, 24, 15];

/// 壁纸帧率上限文案。
pub(super) const FPS_LIMIT_LABELS: [&str; 5] = ["不限制", "60 fps", "30 fps", "24 fps", "15 fps"];

/// 定时轮换间隔（分钟）。
pub(super) const ROTATION_INTERVALS: [i64; 9] = [1, 5, 10, 30, 60, 180, 360, 720, 1440];

/// 定时轮换间隔文案。
pub(super) const ROTATION_INTERVAL_LABELS: [&str; 9] = [
    "1 分钟",
    "5 分钟",
    "10 分钟",
    "30 分钟",
    "1 小时",
    "3 小时",
    "6 小时",
    "12 小时",
    "24 小时",
];

// ── 状态 ─────────────────────────────────────────────────────────────────

#[derive(Default)]
pub(super) struct UiState {
    pub(super) settings: Option<JsonValue>,
    pub(super) host_dark: bool,
    pub(super) host_languages: Vec<(String, String)>,
    pub(super) host_version: String,
    pub(super) wall_state: JsonValue,
    pub(super) rotation: JsonValue,
    pub(super) folders: Vec<String>,
    pub(super) widget_items: Vec<JsonValue>,
    pub(super) legacy_widgets: Vec<String>,
    pub(super) widget_filter: i32,
    pub(super) layout_backups: Vec<JsonValue>,
    pub(super) full_backups: Vec<JsonValue>,
    pub(super) library: LibraryState,
    pub(super) pending_slider: Option<(String, f32)>,
    pub(super) cards: Option<CardModels>,
    pub(super) install_pending: Option<(String, String)>,
}

pub(super) struct LibraryState {
    pub(super) source: i32,
    pub(super) searches: [String; 4],
    pub(super) category: String,
    pub(super) categories: Vec<String>,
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
        pending
            .borrow_mut()
            .insert(id, Box::new(callback));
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
        ui.set_dark(ctx.state.borrow().host_dark);
        rebuild_settings(ui, ctx);
    });

    request(ui, ctx, "settings.read", "{}", |ui, ctx, result| {
        if let Ok(data) = result {
            ctx.state.borrow_mut().settings = Some(data);
            rebuild_settings(ui, ctx);
        } else {
            ui.set_grid_state(SharedString::from("⚠ 加载设置失败"));
        }
    });
    refresh_wallpaper_state(ui, ctx);
    refresh_rotation(ui, ctx);
    refresh_folders(ui, ctx);
    refresh_widgets(ui, ctx);
    refresh_backups(ui, ctx);
    load_initial_library(ui, ctx);
}

pub(super) fn handle_theme_toggled(ui: &MainWindow, _ctx: &Rc<UiContext>) {
    ui.set_dark(!ui.get_dark());
}

pub(super) fn on_image_ready(_ui: &MainWindow, ctx: &Rc<UiContext>, key: &str, path: &str) {
    let Some(image) = load_image(path) else { return };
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
            ui.set_status_memory(SharedString::from(format!("{memory:.1} MB")));
            ui.set_status_playing(playing);
            ui.set_status_play(SharedString::from(if playing {
                "壁纸播放中"
            } else {
                "壁纸已停止"
            }));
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

pub(super) fn load_image(path: &str) -> Option<slint::Image> {
    slint::Image::load_from_path(std::path::Path::new(path)).ok()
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
pub(super) fn update_item_view(
    ctx: &Rc<UiContext>,
    id: &str,
    num: Option<f32>,
    text: &str,
) {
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
        items: ModelRc::from(model),
    }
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
