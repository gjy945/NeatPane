//! Port of the legacy `src/widget_engine.cpp` Lua runtime.
//!
//! This module owns the isolated Lua state of one widget instance, installs
//! the legacy host API (`draw.*`, `layout.*`, `storage.*`, `widget.*`,
//! `sys.*`, `ui.*`, `desktop.*`, `media.*`, `http.*`, `calendar.*`,
//! `everything.*`, `l10n.*`, `imgui.*`), records draw commands and replays
//! them through Direct2D in [`render_commands`], and replays `imguiRender`
//! for the settings widget editor.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use mlua::{HookTriggers, Lua, LuaOptions, MultiValue, RegistryKey, StdLib, Table, Value, VmState};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GENERIC_READ, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_SIZE_U, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_PROPERTIES1, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetObjectW, BITMAP, HBITMAP, HGDIOBJ,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows_numerics::Vector2;

use crate::data_paths::get_data_file_path;
use crate::utils::calculate_widget_cell_scale;
use crate::widget_package::{
    is_host_appearance_setting_key, is_host_structure_setting_key, ManifestSetting,
    ManifestSettingPreset, PackageManifest, WidgetPackageValidator,
};
use crate::widgets::lua_script::{LuaCustomColors, LuaWidgetTheme};

use super::shell_icon_loader::AsyncShellIconLoader;
use super::{
    LuaDesktopItemInfo, LuaInlineTextEditRequest, LuaWidgetMenuItem, LuaWidgetTheme as EngineTheme,
};

/// Legacy `kCellWidth`.
const CELL_WIDTH: i32 = 92;
/// Legacy `kMinCellHeight`.
const MIN_CELL_HEIGHT: i32 = 116;
/// Legacy storage quota: maximum keys per widget.
const MAX_STORAGE_KEYS: usize = 256;
/// Legacy storage quota: maximum key bytes.
const MAX_STORAGE_KEY_BYTES: usize = 128;
/// Legacy storage quota: maximum value bytes.
const MAX_STORAGE_VALUE_BYTES: usize = 64 * 1024;
/// Legacy storage quota: maximum total bytes per widget.
const MAX_STORAGE_BYTES: usize = 1024 * 1024;
/// Legacy Lua execution budget in VM instructions.
const MAX_INSTRUCTIONS: u64 = 1_000_000;
/// Legacy Lua execution budget in milliseconds.
const MAX_EXECUTION_MILLIS: u64 = 100;
/// Legacy widget VM memory limit.
pub(crate) const MAX_MEMORY_BYTES: usize = 32 * 1024 * 1024;
/// Number of consecutive errors before a widget is disabled.
pub(crate) const MAX_CONSECUTIVE_ERRORS: u32 = 5;

/// One recorded drawing primitive.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DrawCommand {
    /// Filled rectangle with optional corner radius.
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: u32,
        radius: f32,
        alpha: f32,
    },
    /// Rectangle outline.
    StrokeRect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: u32,
        radius: f32,
        thickness: f32,
        alpha: f32,
    },
    /// Filled ellipse.
    Circle {
        x: f32,
        y: f32,
        radius: f32,
        color: u32,
        alpha: f32,
    },
    /// Straight line.
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        color: u32,
        alpha: f32,
    },
    /// Text run.
    Text {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        color: u32,
        max_width: f32,
        bold: bool,
        single_line: bool,
        requested_height: f32,
        alpha: f32,
    },
    /// Host single-line text (vertically centered, optional horizontal centering).
    HostText {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        text: String,
        size: f32,
        color: u32,
        center: bool,
    },
    /// One embedded-font glyph (Font Awesome or Fluent icon).
    FontGlyph {
        x: f32,
        y: f32,
        size: f32,
        color: u32,
        text: String,
        fluent: bool,
    },
    /// Package-relative image (legacy `draw.image`), resolved before queuing.
    Image {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        path: String,
        alpha: f32,
    },
    /// Shell icon (legacy `draw.icon`).
    ShellIcon {
        widget_id: String,
        path: String,
        x: f32,
        y: f32,
        size: f32,
        alpha: f32,
    },
    /// Simulated icon drawn for preview instances (legacy
    /// `DrawSimulatedPreviewIcon`).
    PreviewIcon {
        path: String,
        title: String,
        x: f32,
        y: f32,
        size: f32,
        alpha: f32,
    },
    /// Inline text field content with selection, composition and caret.
    InputText {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        text: Vec<u16>,
        size: f32,
        color: u32,
        multiline: bool,
        padding: f32,
        scroll_offset: i32,
        selection: Option<(usize, usize)>,
        selection_color: u32,
        composition: Option<(usize, usize)>,
        caret: Option<usize>,
        caret_color: u32,
    },
    /// Clip push.
    PushClip {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
    /// Clip pop.
    PopClip,
}

/// One widget log entry (legacy `WidgetLogEntry`).
#[derive(Debug, Clone)]
pub struct WidgetLogEntry {
    pub widget_id: String,
    pub level: String,
    pub message: String,
}

/// Host control kind (legacy `LuaWidget::HostControl::Type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostControlKind {
    Input,
    Button,
    Toggle,
    Scroll,
}

/// One host control registered by a script (legacy `LuaWidget::HostControl`).
#[derive(Debug, Clone)]
pub(crate) struct HostControl {
    pub kind: HostControlKind,
    pub id: String,
    pub storage_key: String,
    pub rect: RECT,
    pub select_all: bool,
    pub live_update: bool,
    pub multiline: bool,
    pub value: bool,
    pub font_size: f32,
    pub padding: f32,
    pub content_height: i32,
    pub viewport_height: i32,
}

impl Default for HostControl {
    fn default() -> Self {
        Self {
            kind: HostControlKind::Input,
            id: String::new(),
            storage_key: String::new(),
            rect: RECT::default(),
            select_all: false,
            live_update: true,
            multiline: false,
            value: false,
            font_size: 15.0,
            padding: 8.0,
            content_height: 0,
            viewport_height: 0,
        }
    }
}

/// One script-requested timer (legacy `LuaWidget::Timer`).
#[derive(Debug, Clone)]
pub(crate) struct WidgetTimer {
    pub interval_ms: u64,
    pub repeat: bool,
    pub due: Instant,
}

/// Legacy maximum number of named timers per widget.
pub(crate) const MAX_WIDGET_TIMERS: usize = 32;
/// Legacy minimum timer interval in milliseconds.
pub(crate) const MIN_TIMER_INTERVAL_MS: i64 = 100;
/// Legacy maximum timer interval in milliseconds.
pub(crate) const MAX_TIMER_INTERVAL_MS: i64 = 86_400_000;

/// Legacy `OpenWidgetPanelCallback` (`widget.openPanel`).
pub(crate) type OpenPanelCallback = Rc<dyn Fn(&str, &str, i32, i32)>;
/// Legacy `CloseWidgetPanelCallback` (`widget.closePanel`).
pub(crate) type ClosePanelCallback = Rc<dyn Fn(&str)>;
/// Legacy `DesktopSnapshotProvider`.
pub(crate) type DesktopSnapshotProvider = Rc<dyn Fn() -> Vec<LuaDesktopItemInfo>>;
/// Legacy `ApplicationSearchProvider` / `EverythingSearchProvider`.
pub(crate) type DesktopSearchProvider = Rc<dyn Fn(&str, i32) -> Vec<LuaDesktopItemInfo>>;
/// Legacy `DesktopOpenCallback` / `DesktopRevealCallback`.
pub(crate) type PathActionCallback = Rc<dyn Fn(&str) -> bool>;
/// Legacy `DesktopRefreshCallback`.
pub(crate) type RefreshCallback = Rc<dyn Fn()>;
/// Legacy repaint callback (`SetInvalidateCallback`).
pub(crate) type InvalidateCallback = Rc<dyn Fn(&str)>;
/// Legacy `SetWidgetTitleCallback`.
pub(crate) type SetWidgetTitleCallback = Rc<dyn Fn(&str, &str)>;
/// Legacy `OpenWidgetSettingsCallback`.
pub(crate) type OpenWidgetSettingsCallback = Rc<dyn Fn(&str)>;
/// Legacy `NotifyCallback` (`sys.notify`).
pub(crate) type NotifyCallback = Rc<dyn Fn(&str, &str)>;
/// Legacy `InlineTextEditCallback` (`widget.editText`).
pub(crate) type InlineTextEditCallback = Rc<dyn Fn(&LuaInlineTextEditRequest)>;

/// Legacy `RuntimeHttpRequest` bridge.
pub(crate) type HttpRequestCallback =
    Rc<dyn Fn(&str, crate::http_runtime::HttpRequestOptions) -> i32>;
/// Legacy `RuntimeHttpCancel` bridge.
pub(crate) type HttpCancelCallback = Rc<dyn Fn(&str, i32) -> bool>;

/// Legacy `RuntimeCalendarEvents`.
pub(crate) type CalendarEventsCallback = Rc<
    dyn Fn(&str, &str) -> Vec<crate::calendar_service::CalendarEvent>,
>;
/// Legacy `RuntimeCalendarUpdate`.
pub(crate) type CalendarUpdateCallback = Rc<
    dyn Fn(
        &str,
        i32,
        crate::calendar_service::CalendarEvent,
    ) -> crate::calendar_service::MutationResult,
>;

/// Host bridges for the calendar service Lua API.
pub(crate) struct CalendarHost {
    pub selected_date: Rc<dyn Fn() -> String>,
    pub set_selected_date: Rc<dyn Fn(&str) -> bool>,
    pub events: CalendarEventsCallback,
    pub create: Rc<
        dyn Fn(crate::calendar_service::CalendarEvent) -> crate::calendar_service::MutationResult,
    >,
    pub update: CalendarUpdateCallback,
    pub remove: Rc<dyn Fn(&str) -> crate::calendar_service::MutationResult>,
}

/// Host bridge for the asynchronous HTTP service.
#[derive(Default)]
pub(crate) struct HttpHost {
    pub request: Option<HttpRequestCallback>,
    pub cancel: Option<HttpCancelCallback>,
}

/// Host bridges for the system/media snapshot Lua APIs. Installed by the
/// engine itself so the lazily started service stays engine-owned.
pub(crate) struct SystemSnapshotHost {
    pub cpu: Rc<dyn Fn(&str) -> crate::system_snapshot::CpuSnapshot>,
    pub memory: Rc<dyn Fn(&str) -> crate::system_snapshot::MemorySnapshot>,
    pub battery: Rc<dyn Fn(&str) -> crate::system_snapshot::BatterySnapshot>,
    pub network: Rc<dyn Fn(&str) -> crate::system_snapshot::NetworkSnapshot>,
    pub gpu: Rc<dyn Fn(&str) -> crate::system_snapshot::GpuSnapshot>,
    pub media: Rc<dyn Fn(&str) -> crate::system_snapshot::MediaSnapshot>,
    pub media_play_pause: Rc<dyn Fn() -> bool>,
    pub media_next: Rc<dyn Fn() -> bool>,
    pub media_previous: Rc<dyn Fn() -> bool>,
}

/// Builds the system/media snapshot bridges around the lazily started service.
pub(crate) fn system_snapshot_host(
    shared: Rc<RefCell<EngineShared>>,
    service: Rc<RefCell<crate::system_snapshot::SystemSnapshotService>>,
    system_changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    media_changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> SystemSnapshotHost {
    use std::sync::atomic::Ordering;

    let ensure: Rc<dyn Fn()> = {
        let shared = shared.clone();
        let service = service.clone();
        let system_changed = system_changed.clone();
        let media_changed = media_changed.clone();
        Rc::new(move || {
            if shared.borrow().snapshot_started {
                return;
            }
            shared.borrow_mut().snapshot_started = true;
            system_changed.store(false, Ordering::SeqCst);
            media_changed.store(false, Ordering::SeqCst);
            let system_flag = system_changed.clone();
            let media_flag = media_changed.clone();
            service
                .borrow_mut()
                .start(Some(std::sync::Arc::new(move |system: bool, media: bool| {
                    if system {
                        system_flag.store(true, Ordering::SeqCst);
                    }
                    if media {
                        media_flag.store(true, Ordering::SeqCst);
                    }
                })));
        })
    };

    let is_preview = {
        let shared = shared.clone();
        Rc::new(move |widget_id: &str| shared.borrow().preview_widgets.contains(widget_id))
    };

    let cpu = {
        let shared = shared.clone();
        let service = service.clone();
        let ensure = ensure.clone();
        let is_preview = is_preview.clone();
        Rc::new(move |widget_id: &str| {
            if is_preview(widget_id) {
                return crate::system_snapshot::CpuSnapshot {
                    available: true,
                    usage_percent: 42.0,
                    logical_processors: 12,
                    name: crate::l10n::tr("app.widget_preview.api.cpu"),
                };
            }
            ensure();
            shared
                .borrow_mut()
                .uses_system_snapshot
                .insert(widget_id.to_owned());
            service.borrow().get_cpu()
        })
    };
    let memory = {
        let shared = shared.clone();
        let service = service.clone();
        let ensure = ensure.clone();
        let is_preview = is_preview.clone();
        Rc::new(move |widget_id: &str| {
            if is_preview(widget_id) {
                return crate::system_snapshot::MemorySnapshot {
                    available: true,
                    total_bytes: 16 * 1024 * 1024 * 1024,
                    used_bytes: 9 * 1024 * 1024 * 1024,
                    free_bytes: 7 * 1024 * 1024 * 1024,
                    usage_percent: 56.25,
                };
            }
            ensure();
            shared
                .borrow_mut()
                .uses_system_snapshot
                .insert(widget_id.to_owned());
            service.borrow().get_memory()
        })
    };
    let battery = {
        let shared = shared.clone();
        let service = service.clone();
        let ensure = ensure.clone();
        let is_preview = is_preview.clone();
        Rc::new(move |widget_id: &str| {
            if is_preview(widget_id) {
                return crate::system_snapshot::BatterySnapshot {
                    available: true,
                    percent: 78.0,
                    charging: true,
                    plugged_in: true,
                    saver: false,
                };
            }
            ensure();
            shared
                .borrow_mut()
                .uses_system_snapshot
                .insert(widget_id.to_owned());
            service.borrow().get_battery()
        })
    };
    let network = {
        let shared = shared.clone();
        let service = service.clone();
        let ensure = ensure.clone();
        let is_preview = is_preview.clone();
        Rc::new(move |widget_id: &str| {
            if is_preview(widget_id) {
                return crate::system_snapshot::NetworkSnapshot {
                    available: true,
                    connected: true,
                    download_bytes_per_sec: 3 * 1024 * 1024,
                    upload_bytes_per_sec: 640 * 1024,
                    received_bytes: 8 * 1024 * 1024 * 1024,
                    sent_bytes: 2 * 1024 * 1024 * 1024,
                };
            }
            ensure();
            shared
                .borrow_mut()
                .uses_system_snapshot
                .insert(widget_id.to_owned());
            service.borrow().get_network()
        })
    };
    let gpu = {
        let shared = shared.clone();
        let service = service.clone();
        let ensure = ensure.clone();
        let is_preview = is_preview.clone();
        Rc::new(move |widget_id: &str| {
            if is_preview(widget_id) {
                return crate::system_snapshot::GpuSnapshot {
                    available: true,
                    name: crate::l10n::tr("app.widget_preview.api.gpu"),
                    usage_percent: 36.0,
                    vram_total_bytes: 8 * 1024 * 1024 * 1024,
                    vram_used_bytes: 3 * 1024 * 1024 * 1024,
                };
            }
            ensure();
            shared
                .borrow_mut()
                .uses_system_snapshot
                .insert(widget_id.to_owned());
            service.borrow().get_gpu()
        })
    };
    let media = {
        let shared = shared.clone();
        let service = service.clone();
        let ensure = ensure.clone();
        let is_preview = is_preview.clone();
        Rc::new(move |widget_id: &str| {
            if is_preview(widget_id) {
                return preview_media_snapshot();
            }
            ensure();
            shared
                .borrow_mut()
                .uses_media_snapshot
                .insert(widget_id.to_owned());
            service.borrow().get_media()
        })
    };
    let media_play_pause = {
        let service = service.clone();
        let ensure = ensure.clone();
        Rc::new(move || {
            ensure();
            service.borrow().request_media_play_pause()
        })
    };
    let media_next = {
        let service = service.clone();
        let ensure = ensure.clone();
        Rc::new(move || {
            ensure();
            service.borrow().request_media_next()
        })
    };
    let media_previous = {
        let service = service.clone();
        let ensure = ensure.clone();
        Rc::new(move || {
            ensure();
            service.borrow().request_media_previous()
        })
    };
    SystemSnapshotHost {
        cpu,
        memory,
        battery,
        network,
        gpu,
        media,
        media_play_pause,
        media_next,
        media_previous,
    }
}

/// Host bridges installed by the app for the desktop-facing Lua APIs.
#[derive(Default)]
pub(crate) struct DesktopHost {
    pub items: Option<DesktopSnapshotProvider>,
    pub selection: Option<DesktopSnapshotProvider>,
    pub application_search: Option<DesktopSearchProvider>,
    pub everything_search: Option<DesktopSearchProvider>,
    pub open_path: Option<PathActionCallback>,
    pub reveal_path: Option<PathActionCallback>,
    pub refresh: Option<RefreshCallback>,
    pub set_title: Option<SetWidgetTitleCallback>,
    pub open_settings: Option<OpenWidgetSettingsCallback>,
    pub notify: Option<NotifyCallback>,
    pub invalidate: Option<InvalidateCallback>,
    pub edit_text: Option<InlineTextEditCallback>,
}

/// Legacy `HostInputFocusCallback`: returns keyboard focus to the host and
/// drops any search-box focus.
pub(crate) type HostInputFocusCallback = Rc<dyn Fn()>;

/// Legacy `WidgetTimerRequestCallback`.
pub(crate) type TimerRequestCallback = Box<dyn FnMut(&str, u32) -> u64>;
/// Legacy `WidgetTimerKillCallback`.
pub(crate) type TimerKillCallback = Box<dyn FnMut(u64)>;

/// Host scheduler bridge installed by the app (`WidgetTimerRequestCallback` /
/// `WidgetTimerKillCallback`).
#[derive(Default)]
pub(crate) struct TimerHost {
    pub request: Option<TimerRequestCallback>,
    pub kill: Option<TimerKillCallback>,
}

/// Focused inline text input (legacy `FocusedHostInput`).
#[derive(Debug, Clone, Default)]
pub(crate) struct FocusedHostInput {
    pub widget_id: String,
    pub id: String,
    pub storage_key: String,
    pub text: Vec<u16>,
    pub cursor: usize,
    pub selection_anchor: usize,
    pub select_all: bool,
    pub live_update: bool,
    pub multiline: bool,
    pub pointer_selecting: bool,
    pub original_text: Vec<u16>,
    pub composition_text: Vec<u16>,
    pub composition_cursor: usize,
}

/// One control emitted while replaying a widget's `imguiRender` callback.
#[derive(Debug, Clone, PartialEq)]
pub enum LuaEditorControlKind {
    Text { text: String },
    TextWrapped { text: String },
    Separator,
    Spacing,
    Button { label: String },
    Input { label: String, text: String, multiline: bool },
    Checkbox { label: String, value: bool },
    Color { label: String, color: i64 },
    SliderFloat { label: String, value: f32, min: f32, max: f32 },
    SliderInt { label: String, value: i64, min: i64, max: i64 },
    Combo { label: String, selected: i64, items: Vec<String> },
    Selectable { label: String, selected: bool },
    Radio { label: String, active: bool },
    CollapsingHeader { label: String, open: bool },
    TreeNode { label: String, open: bool },
}

/// One collected editor control (legacy ImGui widget row).
#[derive(Debug, Clone, PartialEq)]
pub struct LuaEditorControl {
    pub index: usize,
    pub label: String,
    pub disabled: bool,
    pub same_line: bool,
    pub kind: LuaEditorControlKind,
}

/// User interaction returned to one collected control on the next replay.
#[derive(Debug, Clone, PartialEq)]
pub enum LuaEditorInteractionKind {
    Clicked,
    Bool(bool),
    Text(String),
    Integer(i64),
    Number(f64),
    Index(i64),
}

/// Interaction targeted at one control index of `imguiRender`.
#[derive(Debug, Clone, PartialEq)]
pub struct LuaEditorInteraction {
    pub index: usize,
    pub kind: LuaEditorInteractionKind,
}

/// Per-frame state used by the `imgui.*` host API.
pub(crate) struct EditorUiRun {
    pub widget_id: String,
    pub controls: Vec<LuaEditorControl>,
    pub next_index: usize,
    pub pending: Option<LuaEditorInteraction>,
    pub pending_used: bool,
    pub pending_label: Option<String>,
    pub disabled_depth: u32,
    pub same_line: bool,
}

/// Per-frame runtime context handed to the Lua host API.
pub(crate) struct EngineShared {
    pub storage: HashMap<String, String>,
    /// Storage overlay used by preview instances and `migrateStorage`.
    pub overlay: Option<HashMap<String, String>>,
    pub preview_storage: HashMap<String, HashMap<String, String>>,
    pub themes: HashMap<String, EngineTheme>,
    pub logs: Vec<WidgetLogEntry>,
    pub widget_rect: RECT,
    pub columns: i32,
    pub rows: i32,
    pub cell_width: i32,
    pub cell_height: i32,
    pub cell_gap: i32,
    pub bar_height: i32,
    pub item_font_weight: i32,
    pub item_font_size_scale: f32,
    pub current_widget: String,
    pub draw: Vec<DrawCommand>,
    pub clip_depth: i32,
    pub host_controls: HashMap<String, Vec<HostControl>>,
    pub scroll_offsets: HashMap<String, HashMap<String, i32>>,
    pub focused_input: Option<FocusedHostInput>,
    /// Widget ids currently selected on the desktop (legacy `widgetSelectedProvider_`).
    pub selected_widgets: HashSet<String>,
    /// Package id of the only selected Lua widget (legacy
    /// `selectedWidgetPackageProvider_`).
    pub selected_package_id: String,
    /// Named script timers per widget (legacy `LuaWidget::timers`).
    pub timers: HashMap<String, HashMap<String, WidgetTimer>>,
    /// Host scheduler token of the earliest named timer per widget.
    pub named_timer_ids: HashMap<String, u64>,
    /// Host scheduler token of the manifest refresh timer per widget.
    pub refresh_timer_ids: HashMap<String, u64>,
    pub timer_host: Rc<RefCell<TimerHost>>,
    pub open_panel_callback: Option<OpenPanelCallback>,
    pub close_panel_callback: Option<ClosePanelCallback>,
    pub desktop_host: DesktopHost,
    /// Widget ids whose runtime is a settings-preview instance.
    pub preview_widgets: HashSet<String>,
    pub system_host: Option<SystemSnapshotHost>,
    pub http_host: HttpHost,
    pub calendar_host: Option<CalendarHost>,
    /// Whether the background snapshot service has been started.
    pub snapshot_started: bool,
    /// Widgets that queried the system snapshot (legacy `usesSystemSnapshot`).
    pub uses_system_snapshot: HashSet<String>,
    /// Widgets that queried the media snapshot (legacy `usesMediaSnapshot`).
    pub uses_media_snapshot: HashSet<String>,
    /// Notification rate windows (legacy `notificationWindow`).
    pub notification_windows: HashMap<String, (Instant, u32)>,
    /// Package root per loaded widget (legacy `widgets_[].packageRoot`).
    pub package_roots: HashMap<String, PathBuf>,
    /// Declared setting defaults per widget (legacy `FindDeclaredDefaultValue`).
    pub declared_defaults: HashMap<String, HashMap<String, String>>,
    /// Host keyboard-focus bridge (legacy `hostInputFocusCallback_`).
    pub host_input_focus: Option<HostInputFocusCallback>,
    /// Active `imguiRender` replay used by the widget editor.
    pub editor_run: Option<EditorUiRun>,
    /// Persistent open state of `imgui.collapsingHeader` / `treeNode`.
    pub editor_tree_open: HashMap<String, bool>,
}

impl Default for EngineShared {
    fn default() -> Self {
        Self {
            storage: HashMap::new(),
            overlay: None,
            preview_storage: HashMap::new(),
            themes: HashMap::new(),
            logs: Vec::new(),
            widget_rect: RECT::default(),
            columns: 1,
            rows: 1,
            cell_width: CELL_WIDTH,
            cell_height: MIN_CELL_HEIGHT,
            cell_gap: 8,
            bar_height: 24,
            item_font_weight: 600,
            item_font_size_scale: 1.0,
            current_widget: String::new(),
            draw: Vec::new(),
            clip_depth: 0,
            host_controls: HashMap::new(),
            scroll_offsets: HashMap::new(),
            focused_input: None,
            selected_widgets: HashSet::new(),
            selected_package_id: String::new(),
            timers: HashMap::new(),
            named_timer_ids: HashMap::new(),
            refresh_timer_ids: HashMap::new(),
            timer_host: Rc::new(RefCell::new(TimerHost::default())),
            open_panel_callback: None,
            close_panel_callback: None,
            desktop_host: DesktopHost::default(),
            preview_widgets: HashSet::new(),
            system_host: None,
            http_host: HttpHost::default(),
            calendar_host: None,
            snapshot_started: false,
            uses_system_snapshot: HashSet::new(),
            uses_media_snapshot: HashSet::new(),
            notification_windows: HashMap::new(),
            package_roots: HashMap::new(),
            declared_defaults: HashMap::new(),
            host_input_focus: None,
            editor_run: None,
            editor_tree_open: HashMap::new(),
        }
    }
}

impl EngineShared {
    fn active(&self, widget_id: &str, preview: bool) -> Option<&HashMap<String, String>> {
        if preview {
            self.preview_storage.get(widget_id)
        } else {
            self.overlay.as_ref().or(Some(&self.storage))
        }
    }

    fn active_mut(&mut self, widget_id: &str, preview: bool) -> &mut HashMap<String, String> {
        if preview {
            return self
                .preview_storage
                .entry(widget_id.to_owned())
                .or_default();
        }
        match self.overlay.as_mut() {
            Some(overlay) => overlay,
            None => &mut self.storage,
        }
    }

    pub(crate) fn write_storage(
        &mut self,
        widget_id: &str,
        preview: bool,
        key: &str,
        value: &str,
    ) -> bool {
        let map = self.active_mut(widget_id, preview);
        if !storage_write_within_quota(map, widget_id, key, value) {
            return false;
        }
        map.insert(format!("{widget_id}.{key}"), value.to_owned());
        true
    }

    pub(crate) fn remove_storage(&mut self, widget_id: &str, preview: bool, key: &str) {
        self.active_mut(widget_id, preview)
            .remove(&format!("{widget_id}.{key}"));
    }

    pub(crate) fn storage_keys(&self, widget_id: &str, preview: bool) -> Vec<String> {
        let prefix = format!("{widget_id}.");
        self.active(widget_id, preview)
            .map(|map| {
                map.keys()
                    .filter_map(|key| key.strip_prefix(&prefix).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn save(&self) {
        let _ = save_storage(&self.storage);
    }

    pub(crate) fn storage_value(&self, widget_id: &str, preview: bool, key: &str) -> String {
        if let Some(value) = self
            .active(widget_id, preview)
            .and_then(|storage| storage.get(&format!("{widget_id}.{key}")).cloned())
        {
            return value;
        }
        self.declared_defaults
            .get(widget_id)
            .and_then(|defaults| defaults.get(key))
            .cloned()
            .unwrap_or_default()
    }

    /// Legacy `BlurHostInput`: commits (or reverts) the focused text field.
    pub(crate) fn blur_focused_input(&mut self, cancel: bool) {
        let Some(focused) = self.focused_input.take() else {
            return;
        };
        let write = if cancel {
            focused
                .live_update
                .then(|| String::from_utf16_lossy(&focused.original_text))
        } else {
            Some(String::from_utf16_lossy(&focused.text))
        };
        if let Some(value) = write {
            let preview = self.preview_widgets.contains(&focused.widget_id);
            if self.write_storage(&focused.widget_id, preview, &focused.storage_key, &value)
                && !preview
            {
                self.save();
            }
        }
    }

    fn notify_host_input_focus(&self) {
        if let Some(callback) = &self.host_input_focus {
            callback();
        }
    }

    /// Legacy `RuntimeFocusHostInput`: returns `(focused, changed)`.
    pub(crate) fn focus_host_input_by_id(
        &mut self,
        widget_id: &str,
        control_id: &str,
    ) -> (bool, bool) {
        let Some(control) = self.host_controls.get(widget_id).and_then(|controls| {
            controls
                .iter()
                .rev()
                .find(|control| {
                    control.kind == HostControlKind::Input && control.id == control_id
                })
                .cloned()
        }) else {
            return (false, false);
        };
        if control.storage_key.is_empty() {
            return (false, false);
        }
        if self.focused_input.as_ref().is_some_and(|focused| {
            focused.widget_id == widget_id && focused.id == control_id
        }) {
            if let Some(focused) = self.focused_input.as_mut() {
                focused.multiline = control.multiline;
            }
            self.notify_host_input_focus();
            return (true, false);
        }
        self.blur_focused_input(false);
        let preview = self.preview_widgets.contains(widget_id);
        let text: Vec<u16> = self
            .storage_value(widget_id, preview, &control.storage_key)
            .encode_utf16()
            .collect();
        let cursor = text.len();
        let selection_anchor = if control.select_all { 0 } else { cursor };
        self.focused_input = Some(FocusedHostInput {
            widget_id: widget_id.to_owned(),
            id: control_id.to_owned(),
            storage_key: control.storage_key,
            text: text.clone(),
            cursor,
            selection_anchor,
            select_all: control.select_all,
            live_update: control.live_update,
            multiline: control.multiline,
            pointer_selecting: false,
            original_text: text,
            composition_text: Vec::new(),
            composition_cursor: 0,
        });
        self.notify_host_input_focus();
        (true, true)
    }

    /// Legacy `RuntimeRegisterHostControl`.
    pub(crate) fn register_host_control(&mut self, widget_id: &str, control: HostControl) {
        if control.kind == HostControlKind::Scroll
            || (control.kind == HostControlKind::Input && control.multiline)
        {
            let maximum = (control.content_height - control.viewport_height).max(0);
            let offsets = self.scroll_offsets.entry(widget_id.to_owned()).or_default();
            let offset = offsets.entry(control.id.clone()).or_insert(0);
            *offset = (*offset).clamp(0, maximum);
        }
        let controls = self.host_controls.entry(widget_id.to_owned()).or_default();
        if controls.len() < 128 {
            controls.push(control);
        }
    }

    pub(crate) fn scroll_offset(&self, widget_id: &str, id: &str) -> i32 {
        self.scroll_offsets
            .get(widget_id)
            .and_then(|offsets| offsets.get(id))
            .copied()
            .unwrap_or(0)
    }

    /// Legacy `RuntimeSetScrollOffset`.
    pub(crate) fn set_scroll_offset(&mut self, widget_id: &str, id: &str, offset: i32) {
        if id.is_empty() {
            return;
        }
        let maximum = {
            let Some(controls) = self.host_controls.get(widget_id) else {
                return;
            };
            let Some(control) = controls.iter().rev().find(|control| {
                control.id == id
                    && (control.kind == HostControlKind::Scroll
                        || (control.kind == HostControlKind::Input && control.multiline))
            }) else {
                return;
            };
            (control.content_height - control.viewport_height).max(0)
        };
        self.scroll_offsets
            .entry(widget_id.to_owned())
            .or_default()
            .insert(id.to_owned(), offset.clamp(0, maximum));
    }

    /// Legacy `IsHostInputAt`.
    pub(crate) fn host_input_at(&self, widget_id: &str, x: i32, y: i32) -> bool {
        let Some(controls) = self.host_controls.get(widget_id) else {
            return false;
        };
        controls.iter().rev().any(|control| {
            control.kind == HostControlKind::Input && rect_contains(&control.rect, x, y)
        })
    }
}

pub(crate) fn rect_contains(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

/// DWrite objects shared between the script-side `measureText` and the
/// Direct2D replay.
pub(crate) struct TextShared {
    pub factory: Option<IDWriteFactory>,
    pub formats: HashMap<u64, IDWriteTextFormat>,
    /// Device the bitmap caches below were built for (legacy `bitmapDevice`).
    pub bitmap_device: Option<ID2D1Device>,
    pub images: HashMap<String, ID2D1Bitmap1>,
    pub shell_icons: HashMap<String, ID2D1Bitmap1>,
    pub shell_icon_failures: HashSet<String>,
    pub shell_icon_loader: Option<Rc<AsyncShellIconLoader>>,
}

impl TextShared {
    pub(crate) fn new() -> Self {
        let factory =
            unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) }.ok();
        Self {
            factory,
            formats: HashMap::new(),
            bitmap_device: None,
            images: HashMap::new(),
            shell_icons: HashMap::new(),
            shell_icon_failures: HashSet::new(),
            shell_icon_loader: None,
        }
    }

    /// Lazily starts the shell icon worker (legacy `shellIconLoader`).
    pub(crate) fn ensure_shell_icon_loader(&mut self) -> Rc<AsyncShellIconLoader> {
        self.shell_icon_loader
            .get_or_insert_with(|| Rc::new(AsyncShellIconLoader::new()))
            .clone()
    }

    /// Widget ids whose icon finished loading since the last engine tick.
    pub(crate) fn take_ready_shell_icon_widgets(&self) -> Vec<String> {
        self.shell_icon_loader
            .as_ref()
            .map(|loader| loader.take_ready_widgets())
            .unwrap_or_default()
    }
}

impl Default for TextShared {
    fn default() -> Self {
        Self::new()
    }
}

/// Legacy Lua execution budget (instruction and wall-clock limit).
struct ExecutionBudget {
    instructions: Cell<u64>,
    started: Instant,
}

fn with_budget<T>(lua: &Lua, callback: impl FnOnce() -> mlua::Result<T>) -> mlua::Result<T> {
    let budget = Rc::new(ExecutionBudget {
        instructions: Cell::new(0),
        started: Instant::now(),
    });
    let hook_budget = budget.clone();
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(1_000),
        move |_, _| {
            let executed = hook_budget.instructions.get() + 1_000;
            hook_budget.instructions.set(executed);
            if executed > MAX_INSTRUCTIONS
                || hook_budget.started.elapsed() > Duration::from_millis(MAX_EXECUTION_MILLIS)
            {
                Err(mlua::Error::runtime("Lua execution budget exceeded"))
            } else {
                Ok(VmState::Continue)
            }
        },
    )?;
    let result = callback();
    lua.remove_hook();
    result
}

/// One loaded widget instance with its isolated Lua state.
pub(crate) struct WidgetRuntime {
    pub widget_id: String,
    pub lua: Lua,
    pub globals: RegistryKey,
    pub package_id: String,
    pub package_root: PathBuf,
    pub script_path: PathBuf,
    pub manifest: PackageManifest,
    /// Script-declared settings (legacy `scriptSettings`).
    pub script_settings: Vec<ManifestSetting>,
    /// Script-declared presets (legacy `scriptPresets`).
    pub script_presets: Vec<ManifestSettingPreset>,
    pub permissions: HashSet<String>,
    pub preview: bool,
    pub custom_style: bool,
    pub follow_personalization_default: bool,
    pub valid: bool,
    pub host_visible: bool,
    /// Script-declared name (legacy `LuaWidget::name`).
    pub name: String,
    /// Last successful script render (legacy `lastRenderTime`).
    pub last_render_time: Option<Instant>,
    pub last_modified: Option<SystemTime>,
    pub last_bounds: RECT,
    pub last_columns: i32,
    pub last_rows: i32,
    pub last_error: String,
    pub consecutive_errors: u32,
}

fn editor_take_interaction(
    run: &mut EditorUiRun,
    index: usize,
) -> Option<LuaEditorInteractionKind> {
    if run.pending_used {
        return None;
    }
    let pending = run.pending.as_ref()?;
    if pending.index != index {
        return None;
    }
    run.pending_used = true;
    run.pending.take().map(|value| value.kind)
}

fn editor_display_label(pending: &mut Option<String>, raw: &str) -> String {
    if raw.starts_with("##") {
        return pending.take().unwrap_or_default();
    }
    if !raw.is_empty() {
        *pending = None;
        return raw.to_owned();
    }
    pending.take().unwrap_or_default()
}

fn editor_push_control(run: &mut EditorUiRun, raw_label: &str, kind: LuaEditorControlKind) {
    let index = run.next_index;
    run.next_index += 1;
    let label = editor_display_label(&mut run.pending_label, raw_label);
    let same_line = std::mem::take(&mut run.same_line);
    let disabled = run.disabled_depth > 0;
    run.controls.push(LuaEditorControl {
        index,
        label,
        disabled,
        same_line,
        kind,
    });
}

fn editor_text_from_interaction(kind: &LuaEditorInteractionKind) -> Option<String> {
    match kind {
        LuaEditorInteractionKind::Text(value) => Some(value.clone()),
        LuaEditorInteractionKind::Integer(value) => Some(value.to_string()),
        LuaEditorInteractionKind::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn editor_color_from_interaction(kind: &LuaEditorInteractionKind) -> Option<i64> {
    match kind {
        LuaEditorInteractionKind::Integer(value) => Some(*value & 0xFF_FFFF),
        LuaEditorInteractionKind::Number(value) => Some((*value as i64) & 0xFF_FFFF),
        LuaEditorInteractionKind::Text(text) => {
            let trimmed = text.trim();
            let trimmed = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .unwrap_or(trimmed);
            i64::from_str_radix(trimmed, 16)
                .ok()
                .map(|value| value & 0xFF_FFFF)
        }
        _ => None,
    }
}

fn editor_clamp_text(mut text: String) -> String {
    const LIMIT: usize = 16 * 1024;
    if text.len() <= LIMIT {
        return text;
    }
    let mut end = LIMIT;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

impl WidgetRuntime {
    /// Loads one widget script (legacy `WidgetEngine::LoadWidget`).
    pub(crate) fn load(
        widget_id: &str,
        package_id: &str,
        preview: bool,
        shared: Rc<RefCell<EngineShared>>,
        text_shared: Rc<RefCell<TextShared>>,
    ) -> Result<Self, String> {
        let Some(package) = super::resolve_runtime_package(package_id) else {
            return Err("Widget package is missing, disabled, or has not been migrated".to_owned());
        };
        let manifest = package.manifest;
        if manifest.id.is_empty() {
            return Err("Legacy loose Lua scripts cannot run directly".to_owned());
        }
        if !manifest.min_host_version.is_empty()
            && compare_versions(
                crate::deployment_context::VERSION,
                &manifest.min_host_version,
            ) < 0
        {
            return Err(format!(
                "Widget requires NeatPane {} or newer",
                manifest.min_host_version
            ));
        }
        let granted: HashSet<String> = package.granted_permissions.into_iter().collect();
        let permissions = manifest
            .permissions
            .iter()
            .filter(|permission| granted.contains(*permission))
            .cloned()
            .collect::<HashSet<_>>();

        let source = fs::read(&package.entry)
            .map_err(|_| format!("Cannot read widget script: {}", package.entry.display()))?;
        if source.is_empty() {
            return Err("Widget script is empty".to_owned());
        }

        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8,
            LuaOptions::default(),
        )
        .map_err(|error| format!("Cannot allocate isolated Lua state: {error}"))?;
        lua.set_memory_limit(MAX_MEMORY_BYTES)
            .map_err(|error| format!("Cannot configure Lua memory limit: {error}"))?;

        let language = crate::l10n::effective_language();
        let catalog = build_l10n_catalog(&manifest, &language);
        if preview {
            let mut preview_storage = HashMap::new();
            let prefix = format!("{widget_id}.");
            for (key, value) in &manifest.preview_storage {
                preview_storage.insert(format!("{prefix}{key}"), value.clone());
            }
            shared
                .borrow_mut()
                .preview_storage
                .insert(widget_id.to_owned(), preview_storage);
        }
        install_host_api(
            &lua,
            widget_id,
            preview,
            &permissions,
            shared.clone(),
            text_shared,
            catalog,
            language,
        )
        .map_err(|error| error.to_string())?;

        // The chunk runs with the sandbox table as _ENV. Script top-level
        // assignments land in the sandbox (legacy lua_setupvalue).
        let sandbox = lua.create_table().map_err(|error| error.to_string())?;
        let globals = lua.globals();
        for name in [
            "assert", "error", "ipairs", "next", "pairs", "pcall", "select", "tonumber",
            "tostring", "type", "xpcall",
        ] {
            if let Ok(value) = globals.get::<Value>(name) {
                sandbox
                    .set(name, value)
                    .map_err(|error| error.to_string())?;
            }
        }
        for name in [
            "string",
            "table",
            "math",
            "utf8",
            "draw",
            "sys",
            "layout",
            "storage",
            "widget",
            "desktop",
            "media",
            "http",
            "ui",
            "everything",
            "calendar",
            "l10n",
        ] {
            let Ok(table) = globals.get::<Table>(name) else {
                continue;
            };
            let proxy = read_only_proxy(&lua, &table).map_err(|error| error.to_string())?;
            sandbox
                .set(name, proxy)
                .map_err(|error| error.to_string())?;
        }
        if permissions.contains("ui.input") {
            if let Ok(table) = globals.get::<Table>("imgui") {
                let proxy = read_only_proxy(&lua, &table).map_err(|error| error.to_string())?;
                sandbox
                    .set("imgui", proxy)
                    .map_err(|error| error.to_string())?;
            }
        }
        sandbox
            .set("widgetId", widget_id)
            .map_err(|error| error.to_string())?;

        let chunk = lua
            .load(&source)
            .set_name(package.entry.to_string_lossy())
            .set_environment(sandbox.clone());
        with_budget(&lua, || chunk.exec()).map_err(|error| error.to_string())?;

        // Legacy reads the sandbox `name` field after the chunk ran.
        let script_name = sandbox
            .get::<Value>("name")
            .ok()
            .map(|value| lua_string_value(&value))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Unnamed".to_owned());
        let (script_settings, script_presets) = read_lua_declared_settings(&sandbox);
        let globals_key = lua
            .create_registry_value(sandbox)
            .map_err(|error| error.to_string())?;
        let mut runtime = Self {
            widget_id: widget_id.to_owned(),
            lua,
            globals: globals_key,
            package_id: package_id.to_owned(),
            package_root: package.root_directory.clone(),
            script_path: package.entry.clone(),
            manifest,
            script_settings,
            script_presets,
            permissions,
            preview,
            custom_style: false,
            follow_personalization_default: false,
            valid: true,
            host_visible: false,
            name: script_name,
            last_render_time: None,
            last_modified: fs::metadata(&package.entry)
                .and_then(|metadata| metadata.modified())
                .ok(),
            last_bounds: RECT::default(),
            last_columns: 0,
            last_rows: 0,
            last_error: String::new(),
            consecutive_errors: 0,
        };
        let mut declared_defaults: HashMap<String, String> = HashMap::new();
        for preset in runtime
            .manifest
            .presets
            .iter()
            .chain(runtime.script_presets.iter())
        {
            if !preset.is_default && preset.id != "default" {
                continue;
            }
            for (key, value) in &preset.values {
                if !value.is_empty() {
                    declared_defaults
                        .entry(key.clone())
                        .or_insert_with(|| value.clone());
                }
            }
        }
        for setting in runtime
            .manifest
            .settings
            .iter()
            .chain(runtime.script_settings.iter())
        {
            if !setting.default_value.is_empty() {
                declared_defaults
                    .entry(setting.key.clone())
                    .or_insert_with(|| setting.default_value.clone());
            }
        }
        {
            let mut shared = shared.borrow_mut();
            shared
                .package_roots
                .insert(widget_id.to_owned(), runtime.package_root.clone());
            shared
                .declared_defaults
                .insert(widget_id.to_owned(), declared_defaults);
        }

        runtime.custom_style = runtime
            .globals_table()
            .ok()
            .and_then(|table| table.get::<Value>("useCustomStyle").ok())
            .and_then(|value| value.as_boolean())
            .unwrap_or(false);
        runtime.follow_personalization_default = runtime
            .globals_table()
            .ok()
            .and_then(|table| table.get::<Value>("followPersonalizationDefault").ok())
            .and_then(|value| value.as_boolean())
            .unwrap_or(false);

        if !preview && runtime.manifest.data_version > 0 {
            let data_version_key = format!("{widget_id}.__host.dataVersion");
            let stored_version = shared
                .borrow()
                .storage
                .get(&data_version_key)
                .and_then(|value| value.parse::<i32>().ok())
                .unwrap_or(1)
                .max(1);
            if runtime.manifest.data_version < stored_version {
                return Err(
                    "Widget package dataVersion is older than the instance storage".to_owned(),
                );
            }
            if runtime.manifest.data_version > stored_version {
                runtime.migrate_storage(&shared, stored_version)?;
                let _ = save_storage(&shared.borrow().storage);
            } else if !shared.borrow().storage.contains_key(&data_version_key) {
                shared
                    .borrow_mut()
                    .storage
                    .insert(data_version_key, runtime.manifest.data_version.to_string());
                let _ = save_storage(&shared.borrow().storage);
            }
        }

        // A stale error from a previous session is cleared on a clean load.
        let stale_error_key = format!("{widget_id}.lastError");
        let removed = shared
            .borrow_mut()
            .storage
            .remove(&stale_error_key)
            .is_some();
        if removed && !runtime.preview {
            let _ = save_storage(&shared.borrow().storage);
        }
        Ok(runtime)
    }

    fn globals_table(&self) -> mlua::Result<Table> {
        self.lua.registry_value(&self.globals)
    }

    fn migrate_storage(
        &mut self,
        shared: &Rc<RefCell<EngineShared>>,
        from_version: i32,
    ) -> Result<(), String> {
        {
            let mut state = shared.borrow_mut();
            state.overlay = Some(state.storage.clone());
        }
        let result = (|| -> Result<(), String> {
            let table = self.globals_table().map_err(|error| error.to_string())?;
            let value = table
                .get::<Value>("migrateStorage")
                .map_err(|error| error.to_string())?;
            if let Value::Function(function) = value {
                with_budget(&self.lua, || {
                    function.call::<()>((from_version, self.manifest.data_version))
                })
                .map_err(|error| format!("Widget storage migration failed: {error}"))?;
            }
            Ok(())
        })();
        let mut state = shared.borrow_mut();
        let overlay = state.overlay.take();
        match result {
            Ok(()) => {
                if let Some(mut overlay) = overlay {
                    overlay.insert(
                        format!("{}.__host.dataVersion", self.widget_id),
                        self.manifest.data_version.to_string(),
                    );
                    state.storage = overlay;
                }
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// Invokes one optional lifecycle callback (`onVisible`, `onHidden`, ...).
    pub(crate) fn invoke(&mut self, callback: &str) -> Result<(), String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>(callback)
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = value {
            with_budget(&self.lua, || function.call::<()>(()))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Invokes `onSizeChanged(columns, rows)`.
    pub(crate) fn invoke_size_changed(&mut self, columns: i32, rows: i32) -> Result<(), String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("onSizeChanged")
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = value {
            with_budget(&self.lua, || function.call::<()>((columns, rows)))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Invokes the per-frame `render()` callback.
    pub(crate) fn invoke_render(&mut self) -> Result<(), String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        table
            .set("widgetId", self.widget_id.as_str())
            .map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("render")
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = value {
            with_budget(&self.lua, || function.call::<()>(()))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Invokes `onHttpResponse(id, response)`; reports whether it exists.
    pub(crate) fn invoke_http_response(
        &mut self,
        response: &crate::http_runtime::HttpResponse,
    ) -> Result<bool, String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("onHttpResponse")
            .map_err(|error| error.to_string())?;
        let Value::Function(function) = value else {
            return Ok(false);
        };
        let response_table = self
            .lua
            .create_table()
            .map_err(|error| error.to_string())?;
        response_table
            .set("status", response.status)
            .map_err(|error| error.to_string())?;
        response_table
            .set("body", response.body.as_str())
            .map_err(|error| error.to_string())?;
        response_table
            .set("error", response.error.as_str())
            .map_err(|error| error.to_string())?;
        response_table
            .set("fromCache", response.from_cache)
            .map_err(|error| error.to_string())?;
        response_table
            .set(
                "ok",
                response.error.is_empty() && (200..300).contains(&response.status),
            )
            .map_err(|error| error.to_string())?;
        with_budget(&self.lua, || {
            function.call::<()>((response.id, response_table))
        })
        .map_err(|error| error.to_string())?;
        Ok(true)
    }

    /// Invokes `onDesktopChanged(reason)`.
    pub(crate) fn invoke_desktop_changed(&mut self, reason: &str) -> Result<(), String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("onDesktopChanged")
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = value {
            with_budget(&self.lua, || function.call::<()>((reason,)))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Invokes `onCalendarChanged(reason)`; reports whether it exists.
    pub(crate) fn invoke_calendar_changed(&mut self, reason: &str) -> Result<bool, String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("onCalendarChanged")
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = value {
            with_budget(&self.lua, || function.call::<()>((reason,)))
                .map_err(|error| error.to_string())?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Invokes the `renderPanel()` callback; reports whether it exists.
    pub(crate) fn invoke_panel(&mut self) -> Result<bool, String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        table
            .set("widgetId", self.widget_id.as_str())
            .map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("renderPanel")
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = value {
            with_budget(&self.lua, || function.call::<()>(()))
                .map_err(|error| error.to_string())?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Replays the optional `imguiRender` callback and collects its controls
    /// (legacy `WidgetEngine::RenderWidgetEditor` ImGui section).
    pub(crate) fn render_editor_ui(
        &mut self,
        shared: &Rc<RefCell<EngineShared>>,
        interaction: Option<LuaEditorInteraction>,
    ) -> Result<Option<Vec<LuaEditorControl>>, String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        table
            .set("widgetId", self.widget_id.as_str())
            .map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("imguiRender")
            .map_err(|error| error.to_string())?;
        let Value::Function(function) = value else {
            return Ok(None);
        };
        shared.borrow_mut().editor_run = Some(EditorUiRun {
            widget_id: self.widget_id.clone(),
            controls: Vec::new(),
            next_index: 0,
            pending: interaction,
            pending_used: false,
            pending_label: None,
            disabled_depth: 0,
            same_line: false,
        });
        let result = with_budget(&self.lua, || function.call::<()>(()))
            .map_err(|error| error.to_string());
        let run = shared.borrow_mut().editor_run.take();
        match (result, run) {
            (Ok(()), Some(run)) => Ok(Some(run.controls)),
            (Ok(()), None) => Ok(Some(Vec::new())),
            (Err(error), _) => Err(error),
        }
    }

    /// Invokes `onTimer(name)`; reports whether the callback exists.
    pub(crate) fn invoke_timer(&mut self, name: &str) -> Result<bool, String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        table
            .set("widgetId", self.widget_id.as_str())
            .map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("onTimer")
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = value {
            with_budget(&self.lua, || function.call::<()>((name,)))
                .map_err(|error| error.to_string())?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Invokes one `onMouse*` / `onClick` / `onWheel` callback.
    pub(crate) fn invoke_mouse_event(
        &mut self,
        callback: &str,
        x: i32,
        y: i32,
        button: i32,
        delta: i32,
    ) -> Result<(), String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>(callback)
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = value {
            with_budget(&self.lua, || function.call::<()>((x, y, button, delta)))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Legacy `GetContextMenu`: evaluates `getContextMenu()` and collects
    /// the returned rows.
    pub(crate) fn invoke_context_menu(&mut self) -> Result<Vec<LuaWidgetMenuItem>, String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("getContextMenu")
            .map_err(|error| error.to_string())?;
        let Value::Function(function) = value else {
            return Ok(Vec::new());
        };
        let result = with_budget(&self.lua, || function.call::<Value>(()))
            .map_err(|error| error.to_string())?;
        let Value::Table(rows) = result else {
            return Ok(Vec::new());
        };
        let mut menu = Vec::new();
        let count = rows.raw_len();
        for index in 1..=count {
            let Ok(Value::Table(row)) = rows.raw_get::<Value>(index) else {
                continue;
            };
            let id = match row.get::<Value>("id") {
                Ok(Value::Integer(value)) => value as i32,
                _ => index as i32,
            };
            let label = row
                .get::<Value>("label")
                .ok()
                .map(|value| lua_string_value(&value))
                .unwrap_or_default();
            let icon = row
                .get::<Value>("icon")
                .ok()
                .map(|value| lua_string_value(&value))
                .unwrap_or_default();
            let icon_font = match row.get::<Value>("iconFont") {
                Ok(value @ (Value::String(_) | Value::Integer(_) | Value::Number(_))) => {
                    lua_string_value(&value)
                }
                _ => "fa".to_owned(),
            };
            let enabled = !matches!(row.get::<Value>("enabled"), Ok(Value::Boolean(false)));
            let separator = match row.get::<Value>("separator") {
                Ok(Value::Boolean(value)) => value,
                Ok(Value::Nil) | Err(_) => false,
                Ok(_) => true,
            };
            if separator || !label.is_empty() {
                menu.push(LuaWidgetMenuItem {
                    id,
                    label,
                    icon,
                    icon_font,
                    enabled,
                    separator,
                });
            }
        }
        Ok(menu)
    }

    /// Legacy `InvokeMenu`: runs `onMenu(id)`.
    pub(crate) fn invoke_menu(&mut self, menu_id: i32) -> Result<(), String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        let value = table
            .get::<Value>("onMenu")
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = value {
            with_budget(&self.lua, || function.call::<()>((menu_id,)))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Invokes `onUiAction(id, value)` for a host button/toggle.
    pub(crate) fn invoke_ui_action(&mut self, id: &str, value: bool) -> Result<(), String> {
        let table = self.globals_table().map_err(|error| error.to_string())?;
        let callback = table
            .get::<Value>("onUiAction")
            .map_err(|error| error.to_string())?;
        if let Value::Function(function) = callback {
            with_budget(&self.lua, || function.call::<()>((id, value)))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Reads one boolean global flag (legacy `ReadBoolFlag`).
    pub(crate) fn read_bool_flag(&self, name: &str, default: bool) -> bool {
        let Ok(table) = self.globals_table() else {
            return default;
        };
        match table.get::<Value>(name) {
            Ok(Value::Nil) | Err(_) => default,
            Ok(value) => value.as_boolean().unwrap_or(default),
        }
    }

    fn read_integer(&self, name: &str) -> Option<i64> {
        let table = self.globals_table().ok()?;
        match table.get::<Value>(name).ok()? {
            Value::Integer(value) => Some(value),
            Value::Number(value) => Some(value as i64),
            _ => None,
        }
    }

    fn read_float(&self, name: &str) -> Option<f32> {
        let table = self.globals_table().ok()?;
        match table.get::<Value>(name).ok()? {
            Value::Integer(value) => Some(value as f32),
            Value::Number(value) => Some(value as f32),
            _ => None,
        }
    }

    fn read_bool(&self, name: &str) -> Option<bool> {
        let table = self.globals_table().ok()?;
        table.get::<Value>(name).ok()?.as_boolean()
    }

    /// Legacy `ReadCustomColors`.
    pub(crate) fn read_custom_colors(
        &self,
        shared: &Rc<RefCell<EngineShared>>,
    ) -> Option<LuaCustomColors> {
        let read_hex = |name: &str, default: u32| {
            let value = self.read_integer(name).unwrap_or(default as i64) as u32;
            (
                ((value >> 16) & 0xFF) as f32 / 255.0,
                ((value >> 8) & 0xFF) as f32 / 255.0,
                (value & 0xFF) as f32 / 255.0,
            )
        };
        let (bg_r, bg_g, bg_b) = read_hex("bg", 0x151A21);
        let (border_r, border_g, border_b) = read_hex("border", 0xFFFFFF);
        let alpha = self.read_float("alpha").unwrap_or(0.36);
        let border_alpha = self.read_float("borderAlpha").unwrap_or(alpha);
        let gradient_end_a = self.read_float("gradientEndA").unwrap_or(0.0);
        let glass_enabled = self.read_bool("glassEnabled").unwrap_or(false);
        let acrylic_enabled = self.read_bool("acrylicEnabled").unwrap_or(false);
        let mut colors = LuaCustomColors {
            bg_r,
            bg_g,
            bg_b,
            alpha,
            border_r,
            border_g,
            border_b,
            border_alpha,
            gradient_end_a,
            glass_enabled,
            acrylic_enabled,
        };
        let state = shared.borrow();
        let Some(storage) = state.active(&self.widget_id, self.preview) else {
            return Some(colors);
        };
        let prefix = format!("{}.", self.widget_id);
        let read_stored_color = |key: &str, rgb: &mut (f32, f32, f32)| {
            if let Some(value) = storage.get(&format!("{prefix}{key}")) {
                let value = value.parse::<i64>().unwrap_or(0) as u32;
                *rgb = (
                    ((value >> 16) & 0xFF) as f32 / 255.0,
                    ((value >> 8) & 0xFF) as f32 / 255.0,
                    (value & 0xFF) as f32 / 255.0,
                );
            }
        };
        let mut bg = (colors.bg_r, colors.bg_g, colors.bg_b);
        let mut border = (colors.border_r, colors.border_g, colors.border_b);
        read_stored_color("bg", &mut bg);
        read_stored_color("border", &mut border);
        colors.bg_r = bg.0;
        colors.bg_g = bg.1;
        colors.bg_b = bg.2;
        colors.border_r = border.0;
        colors.border_g = border.1;
        colors.border_b = border.2;
        if let Some(value) = storage.get(&format!("{prefix}alpha")) {
            colors.alpha = value.parse().unwrap_or(colors.alpha);
        }
        if let Some(value) = storage.get(&format!("{prefix}borderAlpha")) {
            colors.border_alpha = value.parse().unwrap_or(colors.border_alpha);
        }
        if let Some(value) = storage.get(&format!("{prefix}gradientEndA")) {
            colors.gradient_end_a = value.parse().unwrap_or(colors.gradient_end_a);
        }
        if let Some(value) = storage.get(&format!("{prefix}glassEnabled")) {
            colors.glass_enabled = value == "1" || value == "true";
        }
        if let Some(value) = storage.get(&format!("{prefix}acrylicEnabled")) {
            colors.acrylic_enabled = value == "1" || value == "true";
        }
        Some(colors)
    }

    /// Reads the instance storage value with declared defaults and the
    /// `followPersonalization` special case (legacy `RuntimeGetStorageValue`).
    pub(crate) fn storage_value(&self, shared: &Rc<RefCell<EngineShared>>, key: &str) -> String {
        let full_key = format!("{}.{key}", self.widget_id);
        let state = shared.borrow();
        if let Some(storage) = state.active(&self.widget_id, self.preview) {
            if let Some(value) = storage.get(&full_key) {
                return value.clone();
            }
        }
        if key == "followPersonalization"
            && self.custom_style
            && self.follow_personalization_default
        {
            return "1".to_owned();
        }
        state
            .declared_defaults
            .get(&self.widget_id)
            .and_then(|defaults| defaults.get(key))
            .cloned()
            .unwrap_or_default()
    }

    /// Legacy `RuntimeHasPermission`.
    pub(crate) fn has_permission(&self, permission: &str) -> bool {
        permission.is_empty() || self.permissions.contains(permission)
    }
}

/// Compares dotted numeric versions like legacy `CompareVersions`.
fn compare_versions(left: &str, right: &str) -> i32 {
    let left_parts: Vec<&str> = left.split('.').collect();
    let right_parts: Vec<&str> = right.split('.').collect();
    let count = left_parts.len().max(right_parts.len());
    for index in 0..count {
        let left_value = left_parts
            .get(index)
            .and_then(|part| part.parse::<i64>().ok())
            .unwrap_or(0);
        let right_value = right_parts
            .get(index)
            .and_then(|part| part.parse::<i64>().ok())
            .unwrap_or(0);
        if left_value != right_value {
            return if left_value < right_value { -1 } else { 1 };
        }
    }
    0
}

/// Builds the merged `l10n` catalog: en-US first, selected locale on top.
fn build_l10n_catalog(manifest: &PackageManifest, language: &str) -> HashMap<String, String> {
    let mut catalog = HashMap::new();
    if let Some(english) = manifest.locales.get("en-US") {
        for (key, value) in &english.strings {
            catalog.insert(key.clone(), value.clone());
        }
    }
    let mut available: Vec<String> = manifest.locales.keys().cloned().collect();
    available.sort();
    let selected = crate::language_fallback::resolve_best_language(&available, language);
    if selected != "en-US" {
        if let Some(localized) = manifest.locales.get(&selected) {
            for (key, value) in &localized.strings {
                catalog.insert(key.clone(), value.clone());
            }
        }
    }
    catalog
}

fn read_only_proxy(lua: &Lua, source: &Table) -> mlua::Result<Table> {
    let proxy = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.set("__index", source.clone())?;
    meta.set(
        "__newindex",
        lua.create_function(|_, _: MultiValue| -> mlua::Result<()> {
            Err(mlua::Error::runtime(
                "NeatPane host API tables are read-only",
            ))
        })?,
    )?;
    meta.set("__metatable", false)?;
    proxy.set_metatable(Some(meta))?;
    Ok(proxy)
}

fn arg_number(args: &mut impl Iterator<Item = Value>, default: f64) -> f64 {
    match args.next() {
        Some(Value::Integer(value)) => value as f64,
        Some(Value::Number(value)) => value,
        _ => default,
    }
}

fn arg_integer(args: &mut impl Iterator<Item = Value>, default: i64) -> i64 {
    match args.next() {
        Some(Value::Integer(value)) => value,
        Some(Value::Number(value)) => value as i64,
        _ => default,
    }
}

fn arg_boolean(args: &mut impl Iterator<Item = Value>, default: bool) -> bool {
    match args.next() {
        Some(Value::Boolean(value)) => value,
        Some(Value::Nil) | None => default,
        _ => default,
    }
}

fn arg_text(args: &mut impl Iterator<Item = Value>) -> String {
    match args.next() {
        Some(Value::String(text)) => text.to_string_lossy(),
        Some(Value::Integer(value)) => value.to_string(),
        Some(Value::Number(value)) => value.to_string(),
        _ => String::new(),
    }
}

/// `lua_isstring` semantics: strings and numbers coerce, everything else is empty.
fn lua_string_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.to_string_lossy(),
        Value::Integer(number) => number.to_string(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

/// Legacy `LuaReadStorageField`.
fn lua_storage_field(table: &Table, key: &str) -> String {
    table
        .get::<Value>(key)
        .ok()
        .map(|value| lua_storage_string(&value))
        .unwrap_or_default()
}

/// Legacy `LuaReadBoolField`.
fn lua_bool_field(table: &Table, key: &str, default: bool) -> bool {
    match table.get::<Value>(key) {
        Ok(Value::Nil) | Err(_) => default,
        Ok(value) => value.as_boolean().unwrap_or(true),
    }
}

/// Legacy `ReadLuaSettingTable`.
fn read_lua_setting(table: &Table) -> ManifestSetting {
    let mut setting = ManifestSetting {
        key: lua_storage_field(table, "key"),
        label: lua_storage_field(table, "label"),
        setting_type: lua_storage_field(table, "type"),
        default_value: lua_storage_field(table, "default"),
        ..ManifestSetting::default()
    };
    match table.get::<Value>("min") {
        Ok(Value::Integer(value)) => setting.min_value = value as f64,
        Ok(Value::Number(value)) => setting.min_value = value,
        _ => {}
    }
    match table.get::<Value>("max") {
        Ok(Value::Integer(value)) => setting.max_value = value as f64,
        Ok(Value::Number(value)) => setting.max_value = value,
        _ => {}
    }
    if let Ok(Value::Table(options)) = table.get::<Value>("options") {
        for index in 1..=options.raw_len() {
            let Ok(value) = options.raw_get::<Value>(index) else {
                break;
            };
            if value.is_nil() {
                break;
            }
            let option = lua_storage_string(&value);
            if !option.is_empty() {
                setting.options.push(option);
            }
        }
    }
    if setting.label.is_empty() {
        setting.label = setting.key.clone();
    }
    if setting.setting_type.is_empty() {
        setting.setting_type = "text".to_owned();
    }
    setting
}

/// Legacy `ReadLuaSettingsArray`.
fn read_lua_settings_array(array: &Table, out: &mut Vec<ManifestSetting>) {
    for index in 1..=array.raw_len() {
        let Ok(Value::Table(table)) = array.raw_get::<Value>(index) else {
            continue;
        };
        let setting = read_lua_setting(&table);
        if !setting.key.is_empty()
            && !is_host_structure_setting_key(&setting.key)
            && !is_host_appearance_setting_key(&setting.key)
        {
            out.push(setting);
        }
    }
}

/// Legacy `ReadLuaValueMap`.
fn read_lua_value_map(table: &Table) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for pair in table.pairs::<Value, Value>() {
        let Ok((key, value)) = pair else {
            continue;
        };
        let key = lua_string_value(&key);
        if key.is_empty() || is_host_structure_setting_key(&key) {
            continue;
        }
        let value = lua_storage_string(&value);
        if !value.is_empty() {
            values.insert(key, value);
        }
    }
    values
}

/// Legacy `ReadLuaPresetTable`.
fn read_lua_preset(table: &Table) -> ManifestSettingPreset {
    let mut preset = ManifestSettingPreset {
        id: lua_storage_field(table, "id"),
        label: lua_storage_field(table, "label"),
        ..ManifestSettingPreset::default()
    };
    if preset.label.is_empty() {
        preset.label = lua_storage_field(table, "name");
    }
    preset.is_default =
        lua_bool_field(table, "default", false) || lua_bool_field(table, "isDefault", false);
    if let Ok(Value::Table(values)) = table.get::<Value>("values") {
        preset.values = read_lua_value_map(&values);
    }
    if preset.id.is_empty() {
        preset.id = preset.label.clone();
    }
    if preset.label.is_empty() {
        preset.label = preset.id.clone();
    }
    preset
}

/// Legacy `ReadLuaPresetsArray`.
fn read_lua_presets_array(array: &Table, out: &mut Vec<ManifestSettingPreset>) {
    for index in 1..=array.raw_len() {
        let Ok(Value::Table(table)) = array.raw_get::<Value>(index) else {
            continue;
        };
        let preset = read_lua_preset(&table);
        if !preset.id.is_empty() && !preset.label.is_empty() && !preset.values.is_empty() {
            out.push(preset);
        }
    }
}

/// Legacy `ReadLuaDeclaredSettings`: script-declared settings and presets.
fn read_lua_declared_settings(
    widget: &Table,
) -> (Vec<ManifestSetting>, Vec<ManifestSettingPreset>) {
    let mut settings = Vec::new();
    let mut presets = Vec::new();
    if let Ok(Value::Table(settings_table)) = widget.get::<Value>("settings") {
        if let Ok(Value::Table(fields)) = settings_table.get::<Value>("fields") {
            read_lua_settings_array(&fields, &mut settings);
        } else if matches!(settings_table.raw_get::<Value>(1), Ok(Value::Table(_))) {
            read_lua_settings_array(&settings_table, &mut settings);
        }
        if let Ok(Value::Table(preset_table)) = settings_table.get::<Value>("presets") {
            read_lua_presets_array(&preset_table, &mut presets);
        }
    }
    if let Ok(Value::Table(preset_table)) = widget.get::<Value>("presets") {
        read_lua_presets_array(&preset_table, &mut presets);
    }
    (settings, presets)
}

fn option_number(options: Option<&Table>, key: &str, fallback: f64) -> f64 {
    let Some(options) = options else {
        return fallback;
    };
    match options.get::<Value>(key) {
        Ok(Value::Integer(value)) => value as f64,
        Ok(Value::Number(value)) => value,
        _ => fallback,
    }
}

fn option_integer(options: Option<&Table>, key: &str, fallback: i32) -> i32 {
    option_number(options, key, f64::from(fallback)) as i32
}

fn option_boolean(options: Option<&Table>, key: &str, fallback: bool) -> bool {
    let Some(options) = options else {
        return fallback;
    };
    match options.get::<Value>(key) {
        Ok(Value::Nil) | Err(_) => fallback,
        Ok(value) => value.as_boolean().unwrap_or(fallback),
    }
}

fn option_string(options: Option<&Table>, key: &str, fallback: &str) -> String {
    let Some(options) = options else {
        return fallback.to_owned();
    };
    match options.get::<Value>(key) {
        Ok(Value::String(text)) => text.to_string_lossy(),
        _ => fallback.to_owned(),
    }
}

fn host_rect(x: f32, y: f32, width: f32, height: f32) -> RECT {
    RECT {
        left: x.round() as i32,
        top: y.round() as i32,
        right: (x + width).round() as i32,
        bottom: (y + height).round() as i32,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_host_rect(
    shared: &Rc<RefCell<EngineShared>>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    color: u32,
    radius: f32,
    alpha: f32,
) {
    shared.borrow_mut().draw.push(DrawCommand::Rect {
        x,
        y,
        width,
        height,
        color,
        radius,
        alpha,
    });
}

#[allow(clippy::too_many_arguments)]
fn push_host_stroke_rect(
    shared: &Rc<RefCell<EngineShared>>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    color: u32,
    radius: f32,
    thickness: f32,
    alpha: f32,
) {
    shared.borrow_mut().draw.push(DrawCommand::StrokeRect {
        x,
        y,
        width,
        height,
        color,
        radius,
        thickness,
        alpha,
    });
}

#[allow(clippy::too_many_arguments)]
fn push_host_text(
    shared: &Rc<RefCell<EngineShared>>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    text: &str,
    size: f32,
    color: u32,
    center: bool,
    scale: bool,
) {
    let mut state = shared.borrow_mut();
    let size = if scale {
        (size * calculate_widget_cell_scale(state.cell_width.max(4), state.cell_height.max(4)))
            .max(9.0)
    } else {
        size.max(9.0)
    };
    state.draw.push(DrawCommand::HostText {
        x,
        y,
        width,
        height,
        text: text.to_owned(),
        size,
        color,
        center,
    });
}

/// Legacy `HostInputDisplayText`: committed text with the composition string
/// inserted over the current selection.
struct HostInputDisplay {
    text: Vec<u16>,
    cursor: usize,
    composition_start: usize,
    composition_length: usize,
}

/// Legacy `BuildHostInputDisplayText`.
fn build_host_input_display(input: &FocusedHostInput) -> HostInputDisplay {
    let mut result = HostInputDisplay {
        text: input.text.clone(),
        cursor: input.cursor.min(input.text.len()),
        composition_start: 0,
        composition_length: 0,
    };
    if input.composition_text.is_empty() {
        return result;
    }
    let anchor = input.selection_anchor.min(result.text.len());
    let selection_start = result.cursor.min(anchor);
    let selection_end = result.cursor.max(anchor);
    result.text.drain(selection_start..selection_end);
    result
        .text
        .splice(selection_start..selection_start, input.composition_text.iter().copied());
    result.composition_start = selection_start;
    result.composition_length = input.composition_text.len();
    result.cursor =
        selection_start + input.composition_cursor.min(input.composition_text.len());
    result
}

/// Legacy `HostTextIsWhitespaceOnly`.
fn host_text_is_whitespace_only(text: &[u16]) -> bool {
    text.iter()
        .all(|ch| matches!(ch, 0x20 | 0x09 | 0x0D | 0x0A | 0x0B | 0x0C))
}

/// Legacy `CreateHostSingleLineTextLayout`.
fn host_single_line_layout(
    text_shared: &Rc<RefCell<TextShared>>,
    text: &[u16],
    size: f32,
    width: f32,
    height: f32,
) -> Option<IDWriteTextLayout> {
    let format = text_format(
        text_shared,
        size.max(9.0),
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_WORD_WRAPPING_NO_WRAP,
        false,
        true,
    )?;
    let layout_text: Vec<u16> = if text.is_empty() {
        vec![b' ' as u16]
    } else {
        text.to_vec()
    };
    create_layout(text_shared, &layout_text, &format, width.max(1.0), height.max(1.0))
}

/// Legacy `CreateHostMultilineTextLayout`.
fn host_multiline_layout(
    text_shared: &Rc<RefCell<TextShared>>,
    text: &[u16],
    size: f32,
    width: f32,
) -> Option<IDWriteTextLayout> {
    let format = text_format(
        text_shared,
        size.max(9.0),
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_WORD_WRAPPING_WRAP,
        false,
        false,
    )?;
    // DirectWrite does not expose an empty final line for a trailing newline.
    // Keep a layout-only space there so the caret can occupy it.
    let mut layout_text = text.to_vec();
    if layout_text.is_empty() || matches!(layout_text.last(), Some(0x0A | 0x0D)) {
        layout_text.push(b' ' as u16);
    }
    create_layout(text_shared, &layout_text, &format, width.max(1.0), 100000.0)
}

/// Resolves the caret origin and height for an input layout (legacy inline
/// `HitTestTextPosition` calls in `lua_UiTextInput` / `lua_UiTextArea`).
fn host_input_caret_metrics(
    layout: &IDWriteTextLayout,
    text: &[u16],
    cursor: usize,
    multiline: bool,
    font_size: f32,
) -> Option<(f32, f32, f32)> {
    let safe_cursor = cursor.min(text.len());
    let mut hit_position = 0u32;
    let mut trailing = false;
    if !text.is_empty() {
        if multiline
            && safe_cursor >= text.len()
            && matches!(text.last(), Some(0x0A | 0x0D))
        {
            hit_position = u32::try_from(text.len()).ok()?;
            trailing = false;
        } else if safe_cursor >= text.len() {
            hit_position = u32::try_from(text.len() - 1).ok()?;
            trailing = true;
        } else {
            hit_position = u32::try_from(safe_cursor).ok()?;
        }
    }
    let mut caret_x = 0.0f32;
    let mut caret_y = 0.0f32;
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    // SAFETY: live layout.
    unsafe { layout.HitTestTextPosition(hit_position, trailing, &mut caret_x, &mut caret_y, &mut metrics) }
        .ok()?;
    Some((caret_x, caret_y, metrics.height.max(font_size)))
}

/// Draws and registers one `ui.textInput` / `ui.textArea` control.
fn host_input_control(
    shared: &Rc<RefCell<EngineShared>>,
    text_shared: &Rc<RefCell<TextShared>>,
    widget_id: &str,
    preview: bool,
    args: MultiValue,
    multiline: bool,
) -> String {
    let mut values = args.into_iter();
    let control_id = arg_text(&mut values);
    let storage_key = arg_text(&mut values);
    let x = arg_number(&mut values, 0.0) as f32;
    let y = arg_number(&mut values, 0.0) as f32;
    let width = arg_number(&mut values, 0.0) as f32;
    let height = arg_number(&mut values, 0.0) as f32;
    let options = match values.next() {
        Some(Value::Table(table)) => Some(table),
        _ => None,
    };
    let options = options.as_ref();
    let placeholder = option_string(options, "placeholder", "");
    let font_size = (option_number(options, "fontSize", 15.0) as f32).clamp(9.0, 96.0);
    let text_color = option_integer(options, "textColor", 0xFFFFFF) as u32;
    let placeholder_color = option_integer(options, "placeholderColor", 0x94A3B8) as u32;
    let background_color = option_integer(options, "backgroundColor", 0xFFFFFF) as u32;
    let border_color = option_integer(options, "borderColor", 0xFFFFFF) as u32;
    let focused_border_color = option_integer(options, "focusedBorderColor", 0x64A8FF) as u32;
    let background_alpha = (option_number(options, "backgroundAlpha", 0.05) as f32).clamp(0.0, 1.0);
    let focused_background_alpha = (option_number(
        options,
        "focusedBackgroundAlpha",
        if multiline { 0.08 } else { 0.12 },
    ) as f32)
        .clamp(0.0, 1.0);
    let border_alpha = (option_number(options, "borderAlpha", if multiline { 0.0 } else { 0.12 })
        as f32)
        .clamp(0.0, 1.0);
    let focused_border_alpha = (option_number(
        options,
        "focusedBorderAlpha",
        if multiline { 0.35 } else { 0.70 },
    ) as f32)
        .clamp(0.0, 1.0);
    let radius = (option_number(options, "radius", 6.0) as f32).max(0.0);
    let padding =
        (option_number(options, "padding", if multiline { 8.0 } else { 10.0 }) as f32).max(0.0);
    let border_thickness = (option_number(options, "borderThickness", 1.0) as f32).max(0.5);
    let select_all = option_boolean(options, "selectAll", false);
    let live_update = option_boolean(options, "liveUpdate", true);
    let placeholder_when_whitespace =
        multiline && option_boolean(options, "placeholderWhenWhitespace", false);

    let focused_input = {
        let state = shared.borrow();
        if control_id.is_empty() {
            None
        } else {
            state
                .focused_input
                .as_ref()
                .filter(|input| input.widget_id == widget_id && input.id == control_id)
                .cloned()
        }
    };
    let focused = focused_input.is_some();
    let value = match &focused_input {
        Some(input) => String::from_utf16_lossy(&input.text),
        None if storage_key.is_empty() => String::new(),
        None => shared
            .borrow()
            .storage_value(widget_id, preview, &storage_key),
    };
    let widget_selected = shared.borrow().selected_widgets.contains(widget_id);
    let draw_focused_border = focused && !widget_selected;
    let display = focused_input.as_ref().map(build_host_input_display);
    push_host_rect(
        shared,
        x,
        y,
        width,
        height,
        background_color,
        radius,
        if focused {
            focused_background_alpha
        } else {
            background_alpha
        },
    );
    push_host_stroke_rect(
        shared,
        x,
        y,
        width,
        height,
        if draw_focused_border {
            focused_border_color
        } else {
            border_color
        },
        radius,
        border_thickness,
        if draw_focused_border {
            focused_border_alpha
        } else {
            border_alpha
        },
    );

    let scrollbar_reserve = if multiline { 8.0 } else { 0.0 };
    let inner_width = (width - padding * 2.0 - scrollbar_reserve).max(1.0);
    let focused_display_text = display
        .as_ref()
        .map(|display| display.text.clone())
        .unwrap_or_default();
    let value_text: Vec<u16> = if focused {
        focused_display_text.clone()
    } else {
        value.encode_utf16().collect()
    };
    let semantically_empty = value_text.is_empty()
        || (placeholder_when_whitespace && host_text_is_whitespace_only(&value_text));
    let showing_placeholder = semantically_empty && !focused;
    let display_text: Vec<u16> = if showing_placeholder {
        placeholder.encode_utf16().collect()
    } else {
        value_text
    };

    let mut content_height = 0;
    let mut viewport_height = 0;
    let mut scroll_offset = 0;
    if multiline {
        let metrics_height = host_multiline_layout(text_shared, &display_text, font_size, inner_width)
            .and_then(|layout| {
                let mut metrics = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
                // SAFETY: live layout.
                unsafe { layout.GetMetrics(&mut metrics) }
                    .is_ok()
                    .then_some(metrics.height)
            })
            .unwrap_or(0.0);
        content_height = ((metrics_height + padding * 2.0).ceil() as i32).max(height.ceil() as i32);
        viewport_height = (height.round() as i32).max(1);
    }
    if !control_id.is_empty() && !storage_key.is_empty() {
        shared.borrow_mut().register_host_control(
            widget_id,
            HostControl {
                kind: HostControlKind::Input,
                id: control_id.clone(),
                storage_key: storage_key.clone(),
                rect: host_rect(x, y, width, height),
                select_all,
                live_update,
                multiline,
                font_size,
                padding,
                content_height,
                viewport_height,
                ..Default::default()
            },
        );
    }
    if multiline && focused {
        scroll_offset = shared.borrow().scroll_offset(widget_id, &control_id);
        let focused_display = display.as_ref().expect("focused display");
        if let Some(layout) =
            host_multiline_layout(text_shared, &focused_display.text, font_size, inner_width)
        {
            if let Some((_, caret_y, caret_height)) = host_input_caret_metrics(
                &layout,
                &focused_display.text,
                focused_display.cursor,
                true,
                font_size,
            ) {
                let caret_top = padding + caret_y;
                let caret_bottom = caret_top + caret_height;
                let visible_height = (height - padding * 2.0).max(1.0);
                let mut desired_offset = scroll_offset;
                if caret_top < scroll_offset as f32 {
                    desired_offset = caret_top.floor() as i32;
                } else if caret_bottom > scroll_offset as f32 + visible_height {
                    desired_offset = (caret_bottom - visible_height).ceil() as i32;
                }
                shared
                    .borrow_mut()
                    .set_scroll_offset(widget_id, &control_id, desired_offset);
                scroll_offset = shared.borrow().scroll_offset(widget_id, &control_id);
            }
        }
    }

    let selection = if focused
        && display
            .as_ref()
            .is_some_and(|display| display.composition_length == 0)
    {
        focused_input.as_ref().and_then(|input| {
            (input.selection_anchor != input.cursor).then(|| {
                (
                    input.selection_anchor.min(input.cursor),
                    input.selection_anchor.max(input.cursor),
                )
            })
        })
    } else {
        None
    };
    let composition = display
        .as_ref()
        .filter(|display| display.composition_length > 0)
        .map(|display| (display.composition_start, display.composition_length));
    let caret = display.as_ref().map(|display| display.cursor);
    shared.borrow_mut().draw.push(DrawCommand::InputText {
        x,
        y,
        width,
        height,
        text: display_text,
        size: font_size,
        color: if showing_placeholder {
            placeholder_color
        } else {
            text_color
        },
        multiline,
        padding,
        scroll_offset,
        selection,
        selection_color: focused_border_color,
        composition,
        caret,
        caret_color: text_color,
    });
    value
}

/// Legacy `RescheduleNamedTimer`: retires the previous host token and asks
/// for one-shot-like interval token due at the earliest timer.
pub(crate) fn reschedule_named_timer(state: &mut EngineShared, widget_id: &str) {
    let previous = state.named_timer_ids.remove(widget_id).unwrap_or(0);
    let host = state.timer_host.clone();
    let mut host = host.borrow_mut();
    if previous != 0 {
        if let Some(kill) = host.kill.as_mut() {
            kill(previous);
        }
    }
    let Some(next_due) = state
        .timers
        .get(widget_id)
        .and_then(|timers| timers.values().map(|timer| timer.due).min())
    else {
        return;
    };
    let Some(request) = host.request.as_mut() else {
        return;
    };
    let remaining = next_due.saturating_duration_since(Instant::now());
    let mut delay_ms = remaining.as_millis() as i64;
    if remaining > Duration::from_millis(delay_ms.max(0) as u64) {
        delay_ms += 1;
    }
    let delay_ms = delay_ms.clamp(MIN_TIMER_INTERVAL_MS, MAX_TIMER_INTERVAL_MS) as u32;
    let token = request(widget_id, delay_ms);
    if token != 0 {
        state.named_timer_ids.insert(widget_id.to_owned(), token);
    }
}

/// Legacy `RuntimeSetTimer` timer-table half.
pub(crate) fn runtime_set_timer(
    shared: &Rc<RefCell<EngineShared>>,
    widget_id: &str,
    name: &str,
    interval_ms: i32,
    repeat: bool,
) -> bool {
    if name.is_empty() {
        return false;
    }
    let mut state = shared.borrow_mut();
    let timers = state.timers.entry(widget_id.to_owned()).or_default();
    if !timers.contains_key(name) && timers.len() >= MAX_WIDGET_TIMERS {
        return false;
    }
    let interval = i64::from(interval_ms).clamp(MIN_TIMER_INTERVAL_MS, MAX_TIMER_INTERVAL_MS);
    timers.insert(
        name.to_owned(),
        WidgetTimer {
            interval_ms: interval as u64,
            repeat,
            due: Instant::now() + Duration::from_millis(interval as u64),
        },
    );
    reschedule_named_timer(&mut state, widget_id);
    true
}

/// Legacy `RuntimeCancelTimer`.
pub(crate) fn runtime_cancel_timer(
    shared: &Rc<RefCell<EngineShared>>,
    widget_id: &str,
    name: &str,
) -> bool {
    let mut state = shared.borrow_mut();
    let removed = state
        .timers
        .get_mut(widget_id)
        .is_some_and(|timers| timers.remove(name).is_some());
    if removed {
        reschedule_named_timer(&mut state, widget_id);
    }
    removed
}

/// Names of the timers due at `now` (legacy `OnWidgetTimer` collection pass).
pub(crate) fn due_timer_names(state: &EngineShared, widget_id: &str) -> Vec<String> {
    let now = Instant::now();
    state
        .timers
        .get(widget_id)
        .map(|timers| {
            timers
                .iter()
                .filter(|(_, timer)| now >= timer.due)
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Advances (repeat) or removes (one-shot) one due timer before dispatch.
/// Returns false when the timer disappeared since collection (another
/// `onTimer` cancelled it).
pub(crate) fn take_due_timer(state: &mut EngineShared, widget_id: &str, name: &str) -> bool {
    let now = Instant::now();
    let Some(timers) = state.timers.get_mut(widget_id) else {
        return false;
    };
    let Some(timer) = timers.get(name).cloned() else {
        return false;
    };
    if timer.repeat {
        let interval = Duration::from_millis(timer.interval_ms.max(1));
        let mut next_due = timer.due + interval;
        while next_due <= now {
            next_due += interval;
        }
        if let Some(timer) = timers.get_mut(name) {
            timer.due = next_due;
        }
    } else {
        timers.remove(name);
    }
    true
}

/// Legacy `LuaValueToStorageString` used by panel option fields.
fn lua_storage_string(value: &Value) -> String {
    match value {
        Value::Boolean(flag) => {
            if *flag {
                "1".to_owned()
            } else {
                "0".to_owned()
            }
        }
        Value::Integer(number) => number.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.to_string_lossy(),
        _ => String::new(),
    }
}

/// Legacy `RuntimeOpenWidgetPanel`.
pub(crate) fn runtime_open_widget_panel(
    shared: &Rc<RefCell<EngineShared>>,
    widget_id: &str,
    title: &str,
    width: i32,
    height: i32,
) {
    let callback = shared.borrow().open_panel_callback.clone();
    let Some(callback) = callback else {
        return;
    };
    let width = width.clamp(320, 900);
    let height = height.clamp(280, 900);
    callback(widget_id, title, width, height);
}

/// Legacy `RuntimeCloseWidgetPanel`.
pub(crate) fn runtime_close_widget_panel(
    shared: &Rc<RefCell<EngineShared>>,
    widget_id: &str,
) {
    let callback = shared.borrow().close_panel_callback.clone();
    if let Some(callback) = callback {
        callback(widget_id);
    }
}

/// Retires every host token owned by one widget (legacy unload path).
pub(crate) fn kill_widget_timers(state: &mut EngineShared, widget_id: &str) {
    let refresh = state.refresh_timer_ids.remove(widget_id).unwrap_or(0);
    let named = state.named_timer_ids.remove(widget_id).unwrap_or(0);
    state.timers.remove(widget_id);
    if refresh == 0 && named == 0 {
        return;
    }
    let host = state.timer_host.clone();
    let mut host = host.borrow_mut();
    if let Some(kill) = host.kill.as_mut() {
        if refresh != 0 {
            kill(refresh);
        }
        if named != 0 {
            kill(named);
        }
    }
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.to_string_lossy(),
        Value::Integer(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::Boolean(value) => value.to_string(),
        Value::Nil => "nil".to_owned(),
        _ => String::new(),
    }
}

fn lua_tostring(lua: &Lua, value: &Value) -> String {
    let Ok(function) = lua.globals().get::<mlua::Function>("tostring") else {
        return value_text(value);
    };
    function
        .call::<String>(value.clone())
        .unwrap_or_else(|_| value_text(value))
}

/// Legacy preview snapshot returned when a widget runs in preview mode.
fn preview_desktop_items(selected_only: bool) -> Vec<LuaDesktopItemInfo> {
    let desktop = "C:\\Users\\Maya\\Desktop\\";
    let document = crate::l10n::tr("app.widget_preview.api.desktop_document");
    let folder = crate::l10n::tr("app.widget_preview.api.desktop_folder");
    let shortcut = crate::l10n::tr("app.widget_preview.api.desktop_shortcut");
    let document_item = LuaDesktopItemInfo {
        id: "preview-document".to_owned(),
        title: document.clone(),
        path: format!("{desktop}{document}"),
        source: "desktop".to_owned(),
        r#type: "file".to_owned(),
        selected: selected_only,
    };
    if selected_only {
        return vec![document_item];
    }
    vec![
        document_item,
        LuaDesktopItemInfo {
            id: "preview-folder".to_owned(),
            title: folder.clone(),
            path: format!("{desktop}{folder}"),
            source: "desktop".to_owned(),
            r#type: "folder".to_owned(),
            selected: false,
        },
        LuaDesktopItemInfo {
            id: "preview-shortcut".to_owned(),
            title: shortcut.clone(),
            path: format!("{desktop}{shortcut}.lnk"),
            source: "desktop".to_owned(),
            r#type: "shortcut".to_owned(),
            selected: false,
        },
    ]
}

/// Legacy `RuntimeDesktopItems` / `RuntimeDesktopSelection`.
fn desktop_snapshot(
    shared: &Rc<RefCell<EngineShared>>,
    preview: bool,
    selected_only: bool,
) -> Vec<LuaDesktopItemInfo> {
    if preview {
        return preview_desktop_items(selected_only);
    }
    let provider = {
        let state = shared.borrow();
        if selected_only {
            state.desktop_host.selection.clone()
        } else {
            state.desktop_host.items.clone()
        }
    };
    provider.map(|provider| provider()).unwrap_or_default()
}

fn push_desktop_items(lua: &Lua, items: &[LuaDesktopItemInfo]) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (index, item) in items.iter().enumerate() {
        let entry = lua.create_table()?;
        entry.set("id", item.id.as_str())?;
        entry.set("title", item.title.as_str())?;
        entry.set("path", item.path.as_str())?;
        entry.set("source", item.source.as_str())?;
        entry.set("type", item.r#type.as_str())?;
        entry.set("selected", item.selected)?;
        table.set(index + 1, entry)?;
    }
    Ok(table)
}

/// Legacy `PushCalendarEvent`.
fn push_calendar_event(
    lua: &Lua,
    event: &crate::calendar_service::CalendarEvent,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("id", event.id.as_str())?;
    table.set("revision", event.revision)?;
    table.set("title", event.title.as_str())?;
    table.set("date", event.date.as_str())?;
    table.set("allDay", event.all_day)?;
    table.set("startMinutes", event.start_minutes)?;
    table.set("endMinutes", event.end_minutes)?;
    table.set("notes", event.notes.as_str())?;
    table.set("reminderMinutes", event.reminder_minutes)?;
    Ok(table)
}

/// Legacy `PushCalendarMutation`.
fn push_calendar_mutation(
    lua: &Lua,
    result: &crate::calendar_service::MutationResult,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("ok", result.ok)?;
    table.set("id", result.id.as_str())?;
    table.set("revision", result.revision)?;
    table.set("error", result.error.as_str())?;
    Ok(table)
}

/// Legacy `ReadCalendarEvent`.
fn read_calendar_event(
    table: &Table,
) -> crate::calendar_service::CalendarEvent {
    let read_string = |field: &str| match table.get::<Value>(field) {
        Ok(Value::String(text)) => text.to_string_lossy(),
        _ => String::new(),
    };
    let read_integer = |field: &str, fallback: i32| match table.get::<Value>(field) {
        Ok(Value::Integer(value)) => value as i32,
        _ => fallback,
    };
    crate::calendar_service::CalendarEvent {
        title: read_string("title"),
        date: read_string("date"),
        all_day: table
            .get::<Value>("allDay")
            .map(|value| value.as_boolean() == Some(true))
            .unwrap_or(false),
        start_minutes: read_integer("startMinutes", 0),
        end_minutes: read_integer("endMinutes", 0),
        notes: read_string("notes"),
        reminder_minutes: read_integer("reminderMinutes", -1),
        ..Default::default()
    }
}

/// Legacy `ReadLuaPathArg`: a string or a table with a `path` field.
fn lua_path_arg(value: Option<Value>) -> String {
    match value {
        Some(Value::Table(table)) => match table.get::<Value>("path") {
            Ok(Value::String(text)) => text.to_string_lossy(),
            _ => String::new(),
        },
        Some(Value::String(text)) => text.to_string_lossy(),
        _ => String::new(),
    }
}

fn has_permission_set(permissions: &HashSet<String>, permission: &str) -> bool {
    permission.is_empty() || permissions.contains(permission)
}

/// Legacy `std::filesystem::weakly_canonical`: canonicalizes the longest
/// existing prefix and appends the missing tail unchanged.
fn weakly_canonical_path(path: &Path) -> Option<PathBuf> {
    let mut existing = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if existing.exists() {
            let mut result = existing.canonicalize().ok()?;
            for part in tail.iter().rev() {
                result.push(part);
            }
            return Some(result);
        }
        tail.push(existing.file_name()?.to_owned());
        existing = existing.parent()?.to_path_buf();
    }
}

/// `_wcsicmp`-style component prefix check.
fn path_starts_with_ignore_case(root: &Path, target: &Path) -> bool {
    let mut target_components = target.components();
    for root_component in root.components() {
        let Some(target_component) = target_components.next() else {
            return false;
        };
        let root_text = root_component.as_os_str().to_string_lossy();
        let target_text = target_component.as_os_str().to_string_lossy();
        if !root_text.eq_ignore_ascii_case(&target_text) {
            return false;
        }
    }
    true
}

/// Rejects paths that traverse a reparse point below the package root.
fn path_has_reparse_point(root: &Path, target: &Path) -> bool {
    let mut current = root.to_path_buf();
    while current != target {
        let Ok(relative) = target.strip_prefix(&current) else {
            break;
        };
        let Some(component) = relative.components().next() else {
            break;
        };
        current.push(component.as_os_str());
        let wide: Vec<u16> = current
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `wide` is nul-terminated.
        let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
        if attributes != INVALID_FILE_ATTRIBUTES
            && attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        {
            return true;
        }
    }
    false
}

/// Legacy `WidgetEngine::RuntimeResolvePackageAsset`.
fn resolve_package_asset(
    state: &EngineShared,
    widget_id: &str,
    relative_path: &str,
) -> Option<PathBuf> {
    let relative = Path::new(relative_path);
    if !WidgetPackageValidator::is_safe_relative_path(relative) {
        return None;
    }
    let root = state.package_roots.get(widget_id)?;
    if root.as_os_str().is_empty() {
        return None;
    }
    let root = weakly_canonical_path(root)?;
    let target = weakly_canonical_path(&root.join(relative))?;
    if !path_starts_with_ignore_case(&root, &target) {
        return None;
    }
    if path_has_reparse_point(&root, &target) {
        return None;
    }
    Some(target)
}

/// Legacy `ReadLuaPreviewIconTitle` fallback: basename before the first dot.
fn preview_icon_fallback_title(path: &str) -> String {
    let basename = path.rsplit(['\\', '/']).next().unwrap_or(path);
    basename.split('.').next().unwrap_or(basename).to_owned()
}

/// Legacy `RuntimeNotify` quota plus host callback.
fn runtime_notify(shared: &Rc<RefCell<EngineShared>>, widget_id: &str, title: &str, message: &str) {
    {
        let mut state = shared.borrow_mut();
        let now = Instant::now();
        let window = state
            .notification_windows
            .entry(widget_id.to_owned())
            .or_insert((now, 0));
        if now.duration_since(window.0) >= Duration::from_secs(60) {
            *window = (now, 0);
        }
        if window.1 >= 5 {
            state.storage.insert(
                format!("{widget_id}.lastError"),
                "Widget notification quota exceeded".to_owned(),
            );
            state.logs.push(WidgetLogEntry {
                widget_id: widget_id.to_owned(),
                level: "error".to_owned(),
                message: "Widget notification quota exceeded".to_owned(),
            });
            while state.logs.len() > 200 {
                state.logs.remove(0);
            }
            return;
        }
        window.1 += 1;
    }
    let callback = shared.borrow().desktop_host.notify.clone();
    if let Some(callback) = callback {
        callback(title, message);
    }
}

/// Legacy preview media snapshot.
fn preview_media_snapshot() -> crate::system_snapshot::MediaSnapshot {
    crate::system_snapshot::MediaSnapshot {
        available: true,
        title: crate::l10n::tr("app.widget_preview.api.media_title"),
        artist: crate::l10n::tr("app.widget_preview.api.media_artist"),
        album: crate::l10n::tr("app.widget_preview.api.media_album"),
        source_app: crate::l10n::tr("app.widget_preview.api.media_genre"),
        playback_status: "playing".to_owned(),
        can_play_pause: true,
        can_next: true,
        can_previous: true,
    }
}

/// Installs the raw host API tables as globals.
#[allow(clippy::too_many_arguments)]
fn install_host_api(
    lua: &Lua,
    widget_id: &str,
    preview: bool,
    permissions: &HashSet<String>,
    shared: Rc<RefCell<EngineShared>>,
    text_shared: Rc<RefCell<TextShared>>,
    catalog: HashMap<String, String>,
    language: String,
) -> mlua::Result<()> {
    let globals = lua.globals();

    // draw.*
    let draw = lua.create_table()?;
    let sink = shared.clone();
    draw.set(
        "text",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let text = arg_text(&mut values);
            let size = arg_number(&mut values, 14.0) as f32;
            let color = arg_integer(&mut values, 0xFFFFFF) as u32;
            let max_width = arg_number(&mut values, 0.0) as f32;
            let bold = arg_boolean(&mut values, false);
            let single_line = arg_boolean(&mut values, false);
            let requested_height = arg_number(&mut values, 0.0) as f32;
            let alpha = arg_number(&mut values, 1.0) as f32;
            sink.borrow_mut().draw.push(DrawCommand::Text {
                x,
                y,
                text,
                size,
                color,
                max_width,
                bold,
                single_line,
                requested_height,
                alpha,
            });
            Ok(())
        })?,
    )?;
    let measure_sink = shared.clone();
    let measure_text_shared = text_shared.clone();
    draw.set(
        "measureText",
        lua.create_function(move |lua, args: MultiValue| {
            let mut values = args.into_iter();
            let text = arg_text(&mut values);
            let size = arg_number(&mut values, 14.0) as f32;
            let max_width = arg_number(&mut values, 0.0) as f32;
            let bold = arg_boolean(&mut values, false);
            let weight = if bold {
                DWRITE_FONT_WEIGHT_BOLD
            } else {
                DWRITE_FONT_WEIGHT(measure_sink.borrow().item_font_weight)
            };
            let (width, height) =
                measure_text(&measure_text_shared, &text, size, weight, max_width);
            let table = lua.create_table()?;
            table.set("width", width)?;
            table.set("height", height)?;
            Ok(table)
        })?,
    )?;
    let sink = shared.clone();
    draw.set(
        "rect",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 0.0) as f32;
            let height = arg_number(&mut values, 0.0) as f32;
            let color = arg_integer(&mut values, 0xFFFFFF) as u32;
            let radius = arg_number(&mut values, 0.0) as f32;
            let alpha = arg_number(&mut values, 1.0) as f32;
            sink.borrow_mut().draw.push(DrawCommand::Rect {
                x,
                y,
                width,
                height,
                color,
                radius,
                alpha,
            });
            Ok(())
        })?,
    )?;
    let sink = shared.clone();
    draw.set(
        "strokeRect",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 0.0) as f32;
            let height = arg_number(&mut values, 0.0) as f32;
            let color = arg_integer(&mut values, 0xFFFFFF) as u32;
            let radius = arg_number(&mut values, 0.0) as f32;
            let thickness = arg_number(&mut values, 1.0) as f32;
            let alpha = arg_number(&mut values, 1.0) as f32;
            sink.borrow_mut().draw.push(DrawCommand::StrokeRect {
                x,
                y,
                width,
                height,
                color,
                radius,
                thickness,
                alpha,
            });
            Ok(())
        })?,
    )?;
    let sink = shared.clone();
    draw.set(
        "line",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x1 = arg_number(&mut values, 0.0) as f32;
            let y1 = arg_number(&mut values, 0.0) as f32;
            let x2 = arg_number(&mut values, 0.0) as f32;
            let y2 = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 1.0) as f32;
            let color = arg_integer(&mut values, 0xFFFFFF) as u32;
            let alpha = arg_number(&mut values, 1.0) as f32;
            sink.borrow_mut().draw.push(DrawCommand::Line {
                x1,
                y1,
                x2,
                y2,
                width,
                color,
                alpha,
            });
            Ok(())
        })?,
    )?;
    let sink = shared.clone();
    draw.set(
        "circle",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let radius = arg_number(&mut values, 0.0) as f32;
            let color = arg_integer(&mut values, 0xFFFFFF) as u32;
            let alpha = arg_number(&mut values, 1.0) as f32;
            sink.borrow_mut().draw.push(DrawCommand::Circle {
                x,
                y,
                radius,
                color,
                alpha,
            });
            Ok(())
        })?,
    )?;
    let sink = shared.clone();
    draw.set(
        "pushClip",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 0.0).max(0.0) as f32;
            let height = arg_number(&mut values, 0.0).max(0.0) as f32;
            let mut state = sink.borrow_mut();
            state.draw.push(DrawCommand::PushClip {
                x,
                y,
                width,
                height,
            });
            state.clip_depth += 1;
            Ok(())
        })?,
    )?;
    let sink = shared.clone();
    draw.set(
        "popClip",
        lua.create_function(move |_, ()| {
            let mut state = sink.borrow_mut();
            if state.clip_depth > 0 {
                state.draw.push(DrawCommand::PopClip);
                state.clip_depth -= 1;
            }
            Ok(())
        })?,
    )?;
    // Embedded font glyphs (legacy `LuaDrawFontGlyph`).
    for (name, fluent) in [("fa", false), ("fluent", true)] {
        let sink = shared.clone();
        draw.set(
            name,
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let glyph = arg_text(&mut values);
                let x = arg_number(&mut values, 0.0) as f32;
                let y = arg_number(&mut values, 0.0) as f32;
                let size = arg_number(&mut values, 20.0) as f32;
                let color = arg_integer(&mut values, 0xFFFFFF) as u32;
                if glyph.is_empty() {
                    return Ok(());
                }
                sink.borrow_mut().draw.push(DrawCommand::FontGlyph {
                    x,
                    y,
                    size,
                    color,
                    text: glyph,
                    fluent,
                });
                Ok(())
            })?,
        )?;
    }
    // Package image (legacy `lua_DrawImage`).
    let sink = shared.clone();
    let image_widget_id = widget_id.to_owned();
    draw.set(
        "image",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let path = arg_text(&mut values);
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 0.0) as f32;
            let height = arg_number(&mut values, 0.0) as f32;
            let alpha = arg_number(&mut values, 1.0) as f32;
            if path.is_empty() {
                return Ok(());
            }
            let resolved = {
                let state = sink.borrow();
                resolve_package_asset(&state, &image_widget_id, &path)
            };
            let Some(full_path) = resolved else {
                return Ok(());
            };
            sink.borrow_mut().draw.push(DrawCommand::Image {
                x,
                y,
                width,
                height,
                path: full_path.to_string_lossy().into_owned(),
                alpha,
            });
            Ok(())
        })?,
    )?;
    // Shell icon (legacy `lua_DrawIcon`).
    let sink = shared.clone();
    let icon_widget_id = widget_id.to_owned();
    let icon_permissions = permissions.clone();
    draw.set(
        "icon",
        lua.create_function(move |_, args: MultiValue| {
            if !has_permission_set(&icon_permissions, "desktop.read") {
                return Err(mlua::Error::RuntimeError(
                    "Permission denied: desktop.read".to_owned(),
                ));
            }
            let mut values = args.into_iter();
            let first = values.next();
            let (path, table_title) = match first {
                Some(Value::Table(table)) => (
                    table
                        .get::<Value>("path")
                        .ok()
                        .map(|value| lua_string_value(&value))
                        .unwrap_or_default(),
                    table
                        .get::<Value>("title")
                        .ok()
                        .map(|value| lua_string_value(&value))
                        .unwrap_or_default(),
                ),
                Some(value) => (lua_string_value(&value), String::new()),
                None => (String::new(), String::new()),
            };
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let size = arg_number(&mut values, 32.0) as f32;
            let alpha = arg_number(&mut values, 1.0) as f32;
            if path.is_empty() {
                return Ok(());
            }
            if preview {
                let title = if table_title.is_empty() {
                    preview_icon_fallback_title(&path)
                } else {
                    table_title
                };
                sink.borrow_mut().draw.push(DrawCommand::PreviewIcon {
                    path,
                    title,
                    x,
                    y,
                    size,
                    alpha,
                });
            } else {
                sink.borrow_mut().draw.push(DrawCommand::ShellIcon {
                    widget_id: icon_widget_id.clone(),
                    path,
                    x,
                    y,
                    size,
                    alpha,
                });
            }
            Ok(())
        })?,
    )?;
    globals.set("draw", draw)?;

    // layout.*
    let layout = lua.create_table()?;
    let state = shared.clone();
    layout.set(
        "width",
        lua.create_function(move |_, ()| {
            let state = state.borrow();
            Ok(f64::from(state.widget_rect.right - state.widget_rect.left))
        })?,
    )?;
    let state = shared.clone();
    layout.set(
        "height",
        lua.create_function(move |_, ()| {
            let state = state.borrow();
            Ok(f64::from(state.widget_rect.bottom - state.widget_rect.top))
        })?,
    )?;
    let state = shared.clone();
    layout.set(
        "columns",
        lua.create_function(move |_, ()| Ok(state.borrow().columns))?,
    )?;
    let state = shared.clone();
    layout.set(
        "rows",
        lua.create_function(move |_, ()| Ok(state.borrow().rows))?,
    )?;
    let state = shared.clone();
    layout.set(
        "sizeClass",
        lua.create_function(move |_, ()| {
            let state = state.borrow();
            let area = state.columns.max(1) * state.rows.max(1);
            Ok(if area <= 2 {
                "small"
            } else if area <= 6 {
                "medium"
            } else {
                "large"
            })
        })?,
    )?;
    let state = shared.clone();
    layout.set(
        "cellWidth",
        lua.create_function(move |_, ()| Ok(state.borrow().cell_width.max(4)))?,
    )?;
    let state = shared.clone();
    layout.set(
        "cellHeight",
        lua.create_function(move |_, ()| Ok(state.borrow().cell_height.max(4)))?,
    )?;
    let state = shared.clone();
    layout.set(
        "cellScale",
        lua.create_function(move |_, ()| {
            let state = state.borrow();
            Ok(calculate_widget_cell_scale(
                state.cell_width.max(4),
                state.cell_height.max(4),
            ))
        })?,
    )?;
    let state = shared.clone();
    layout.set(
        "cu",
        lua.create_function(move |_, value: f64| {
            let state = state.borrow();
            let scale =
                calculate_widget_cell_scale(state.cell_width.max(4), state.cell_height.max(4));
            Ok((value as f32 * scale).round() as i64)
        })?,
    )?;
    let state = shared.clone();
    layout.set(
        "fontCu",
        lua.create_function(move |_, value: f64| {
            let state = state.borrow();
            let scale =
                calculate_widget_cell_scale(state.cell_width.max(4), state.cell_height.max(4));
            Ok(f64::from(
                (value as f32 * scale * state.item_font_size_scale).max(9.0),
            ))
        })?,
    )?;
    let state = shared.clone();
    layout.set(
        "cellGap",
        lua.create_function(move |_, ()| Ok(state.borrow().cell_gap.max(0)))?,
    )?;
    let state = shared.clone();
    layout.set(
        "barHeight",
        lua.create_function(move |_, ()| Ok(state.borrow().bar_height.max(16)))?,
    )?;
    globals.set("layout", layout)?;

    // storage.*
    let storage = lua.create_table()?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    storage.set(
        "get",
        lua.create_function(move |lua, key: String| {
            let full_key = format!("{id}.{key}");
            let value = store
                .borrow()
                .active(&id, preview)
                .and_then(|storage| storage.get(&full_key).cloned());
            match value {
                Some(value) => Ok(Value::String(lua.create_string(value)?)),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    storage.set(
        "set",
        lua.create_function(move |_, (key, value): (String, String)| {
            if key.is_empty() || is_removed_panel_effect_setting_key(&key) {
                return Ok(());
            }
            let mut state = store.borrow_mut();
            if !state.write_storage(&id, preview, &key, &value) {
                return Err(mlua::Error::runtime("widget storage quota exceeded"));
            }
            if !preview {
                state.save();
            }
            Ok(())
        })?,
    )?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    storage.set(
        "remove",
        lua.create_function(move |_, key: String| {
            let mut state = store.borrow_mut();
            state.remove_storage(&id, preview, &key);
            if !preview {
                state.save();
            }
            Ok(())
        })?,
    )?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    storage.set(
        "keys",
        lua.create_function(move |lua, ()| {
            let state = store.borrow();
            let prefix = format!("{id}.");
            let table = lua.create_table()?;
            let mut index = 1;
            if let Some(map) = state.active(&id, preview) {
                for key in map.keys() {
                    if let Some(key) = key.strip_prefix(&prefix) {
                        table.set(index, key.to_owned())?;
                        index += 1;
                    }
                }
            }
            Ok(table)
        })?,
    )?;
    globals.set("storage", storage)?;

    // widget.*
    let widget = lua.create_table()?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "info",
        lua.create_function(move |lua, ()| {
            let state = state.borrow();
            let table = lua.create_table()?;
            table.set("id", id.clone())?;
            table.set(
                "width",
                f64::from(state.widget_rect.right - state.widget_rect.left),
            )?;
            table.set(
                "height",
                f64::from(state.widget_rect.bottom - state.widget_rect.top),
            )?;
            table.set("selected", state.selected_widgets.contains(&id))?;
            table.set("selectedPackageId", state.selected_package_id.clone())?;
            Ok(table)
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "setTitle",
        lua.create_function(move |_, title: String| {
            let callback = state.borrow().desktop_host.set_title.clone();
            if let Some(callback) = callback {
                callback(&id, &title);
            }
            Ok(())
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "openSettings",
        lua.create_function(move |_, ()| {
            let callback = state.borrow().desktop_host.open_settings.clone();
            if let Some(callback) = callback {
                callback(&id);
            }
            Ok(())
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "openPanel",
        lua.create_function(move |_, value: Value| {
            let mut title = String::new();
            let mut width = 520;
            let mut height = 620;
            if let Value::Table(table) = value {
                if let Ok(value) = table.get::<Value>("title") {
                    title = lua_storage_string(&value);
                }
                if let Ok(value) = table.get::<Value>("width") {
                    if let Some(number) = match value {
                        Value::Integer(number) => Some(number as f64),
                        Value::Number(number) => Some(number),
                        _ => None,
                    } {
                        width = number as i32;
                    }
                }
                if let Ok(value) = table.get::<Value>("height") {
                    if let Some(number) = match value {
                        Value::Integer(number) => Some(number as f64),
                        Value::Number(number) => Some(number),
                        _ => None,
                    } {
                        height = number as i32;
                    }
                }
            }
            runtime_open_widget_panel(&state, &id, &title, width, height);
            Ok(())
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "closePanel",
        lua.create_function(move |_, ()| {
            runtime_close_widget_panel(&state, &id);
            Ok(())
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "invalidate",
        lua.create_function(move |_, ()| {
            let callback = state.borrow().desktop_host.invalidate.clone();
            if let Some(callback) = callback {
                callback(&id);
            }
            Ok(())
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "log",
        lua.create_function(move |lua, args: MultiValue| {
            let mut values = args.into_iter();
            let level = match values.next() {
                Some(Value::String(text)) => text.to_string_lossy(),
                _ => "info".to_owned(),
            };
            let message = match values.next() {
                Some(Value::String(text)) => text.to_string_lossy(),
                Some(value) => lua_tostring(lua, &value),
                None => String::new(),
            };
            let mut state = state.borrow_mut();
            state.logs.push(WidgetLogEntry {
                widget_id: id.clone(),
                level,
                message,
            });
            while state.logs.len() > 200 {
                state.logs.remove(0);
            }
            Ok(())
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "theme",
        lua.create_function(move |lua, ()| {
            let theme = state.borrow().themes.get(&id).cloned().unwrap_or_default();
            let table = lua.create_table()?;
            table.set("bg", theme.bg)?;
            table.set("border", theme.border)?;
            table.set("alpha", f64::from(theme.alpha))?;
            table.set("borderAlpha", f64::from(theme.border_alpha))?;
            table.set("gradientEndA", f64::from(theme.gradient_end_a))?;
            table.set("cornerRadius", f64::from(theme.corner_radius))?;
            table.set("contentTheme", theme.content_theme)?;
            Ok(table)
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "editText",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let key = arg_text(&mut values);
            let x = arg_number(&mut values, 0.0) as i32;
            let y = arg_number(&mut values, 0.0) as i32;
            let width = arg_number(&mut values, 0.0) as i32;
            let height = arg_number(&mut values, 0.0) as i32;
            let multiline = matches!(values.next(), Some(value) if value.as_boolean() == Some(true));
            let initial = match values.next() {
                Some(Value::String(text)) => text.to_string_lossy(),
                _ => state
                    .borrow()
                    .storage_value(&id, preview, &key),
            };
            let select_all = match values.next() {
                None | Some(Value::Nil) => true,
                Some(value) => value.as_boolean().unwrap_or(false),
            };
            let text_color = arg_integer(&mut values, 0x000000) as i32;
            let font_size = arg_number(&mut values, 15.0) as f32;
            let background_color = arg_integer(&mut values, 0xFFFFFF) as i32;
            if key.is_empty() {
                return Ok(());
            }
            let callback = state.borrow().desktop_host.edit_text.clone();
            if let Some(callback) = callback {
                callback(&LuaInlineTextEditRequest {
                    widget_id: id.clone(),
                    storage_key: key.clone(),
                    text: initial,
                    local_rect: RECT {
                        left: x,
                        top: y,
                        right: x + width.max(1),
                        bottom: y + height.max(1),
                    },
                    multiline,
                    select_all,
                    live_update: false,
                    text_color,
                    background_color,
                    font_size,
                });
            }
            Ok(())
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "setTimer",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let name = arg_text(&mut values);
            let interval_ms = arg_number(&mut values, 0.0) as i32;
            let repeat = match values.next() {
                Some(Value::Nil) | None => true,
                Some(value) => value.as_boolean().unwrap_or(false),
            };
            Ok(runtime_set_timer(&state, &id, &name, interval_ms, repeat))
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    widget.set(
        "cancelTimer",
        lua.create_function(move |_, name: String| Ok(runtime_cancel_timer(&state, &id, &name)))?,
    )?;
    globals.set("widget", widget)?;

    // sys.*
    let sys = lua.create_table()?;
    sys.set(
        "getTime",
        lua.create_function(|lua, ()| {
            // SAFETY: GetLocalTime returns a value struct.
            let now = unsafe { GetLocalTime() };
            let table = lua.create_table()?;
            table.set("year", i64::from(now.wYear))?;
            table.set("month", i64::from(now.wMonth))?;
            table.set("day", i64::from(now.wDay))?;
            table.set("wday", i64::from(now.wDayOfWeek) + 1)?;
            table.set("hour", i64::from(now.wHour))?;
            table.set("min", i64::from(now.wMinute))?;
            table.set("sec", i64::from(now.wSecond))?;
            Ok(table)
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    let perms = permissions.clone();
    sys.set(
        "notify",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let title = arg_text(&mut values);
            let message = arg_text(&mut values);
            if !has_permission_set(&perms, "ui.notify") {
                return Err(mlua::Error::RuntimeError(
                    "widget permission denied: ui.notify".to_owned(),
                ));
            }
            runtime_notify(&state, &id, &title, &message);
            Ok(())
        })?,
    )?;
    for (name, permission) in [
        ("cpu", "system.read"),
        ("memory", "system.read"),
        ("battery", "system.read"),
        ("network", "system.read"),
        ("gpu", "system.read"),
    ] {
        let state = shared.clone();
        let id = widget_id.to_owned();
        let perms = permissions.clone();
        sys.set(
            name,
            lua.create_function(move |lua, ()| {
                if !has_permission_set(&perms, permission) {
                    return Ok(Value::Nil);
                }
                let table = lua.create_table()?;
                match name {
                    "cpu" => {
                        let snapshot = state
                            .borrow()
                            .system_host
                            .as_ref()
                            .map(|host| (host.cpu)(&id))
                            .unwrap_or_default();
                        table.set("available", snapshot.available)?;
                        table.set("usagePercent", snapshot.usage_percent)?;
                        table.set("logicalProcessors", snapshot.logical_processors)?;
                        table.set("name", snapshot.name)?;
                    }
                    "memory" => {
                        let snapshot = state
                            .borrow()
                            .system_host
                            .as_ref()
                            .map(|host| (host.memory)(&id))
                            .unwrap_or_default();
                        table.set("available", snapshot.available)?;
                        table.set("totalBytes", snapshot.total_bytes as f64)?;
                        table.set("usedBytes", snapshot.used_bytes as f64)?;
                        table.set("freeBytes", snapshot.free_bytes as f64)?;
                        table.set("usagePercent", snapshot.usage_percent)?;
                    }
                    "battery" => {
                        let snapshot = state
                            .borrow()
                            .system_host
                            .as_ref()
                            .map(|host| (host.battery)(&id))
                            .unwrap_or_default();
                        table.set("available", snapshot.available)?;
                        table.set("percent", snapshot.percent)?;
                        table.set("charging", snapshot.charging)?;
                        table.set("pluggedIn", snapshot.plugged_in)?;
                        table.set("saver", snapshot.saver)?;
                    }
                    "network" => {
                        let snapshot = state
                            .borrow()
                            .system_host
                            .as_ref()
                            .map(|host| (host.network)(&id))
                            .unwrap_or_default();
                        table.set("available", snapshot.available)?;
                        table.set("connected", snapshot.connected)?;
                        table.set(
                            "downloadBytesPerSec",
                            snapshot.download_bytes_per_sec as f64,
                        )?;
                        table.set("uploadBytesPerSec", snapshot.upload_bytes_per_sec as f64)?;
                        table.set("receivedBytes", snapshot.received_bytes as f64)?;
                        table.set("sentBytes", snapshot.sent_bytes as f64)?;
                    }
                    _ => {
                        let snapshot = state
                            .borrow()
                            .system_host
                            .as_ref()
                            .map(|host| (host.gpu)(&id))
                            .unwrap_or_default();
                        table.set("available", snapshot.available)?;
                        table.set("name", snapshot.name)?;
                        table.set("usagePercent", snapshot.usage_percent)?;
                        table.set("vramTotalBytes", snapshot.vram_total_bytes as f64)?;
                        table.set("vramUsedBytes", snapshot.vram_used_bytes as f64)?;
                    }
                }
                Ok(Value::Table(table))
            })?,
        )?;
    }
    globals.set("sys", sys)?;

    // media.*
    let media = lua.create_table()?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    let perms = permissions.clone();
    media.set(
        "current",
        lua.create_function(move |lua, ()| {
            if !has_permission_set(&perms, "media.read") {
                return Ok(Value::Nil);
            }
            let snapshot = state
                .borrow()
                .system_host
                .as_ref()
                .map(|host| (host.media)(&id))
                .unwrap_or_default();
            let table = lua.create_table()?;
            table.set("available", snapshot.available)?;
            table.set("title", snapshot.title)?;
            table.set("artist", snapshot.artist)?;
            table.set("album", snapshot.album)?;
            table.set("sourceApp", snapshot.source_app)?;
            table.set("playbackStatus", snapshot.playback_status)?;
            table.set("canPlayPause", snapshot.can_play_pause)?;
            table.set("canNext", snapshot.can_next)?;
            table.set("canPrevious", snapshot.can_previous)?;
            Ok(Value::Table(table))
        })?,
    )?;
    for (name, action) in [
        ("playPause", "media_play_pause"),
        ("next", "media_next"),
        ("previous", "media_previous"),
    ] {
        let state = shared.clone();
        let perms = permissions.clone();
        media.set(
            name,
            lua.create_function(move |_, ()| {
                if !has_permission_set(&perms, "media.action") {
                    return Ok(Value::Nil);
                }
                let result = match action {
                    "media_play_pause" => state
                        .borrow()
                        .system_host
                        .as_ref()
                        .map(|host| (host.media_play_pause)()),
                    "media_next" => state
                        .borrow()
                        .system_host
                        .as_ref()
                        .map(|host| (host.media_next)()),
                    _ => state
                        .borrow()
                        .system_host
                        .as_ref()
                        .map(|host| (host.media_previous)()),
                };
                Ok(Value::Boolean(result.unwrap_or(false)))
            })?,
        )?;
    }
    globals.set("media", media)?;

    // http.*
    let http = lua.create_table()?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    let perms = permissions.clone();
    http.set(
        "request",
        lua.create_function(move |lua, table: Table| {
            if !has_permission_set(&perms, "network.http") {
                return Ok(Value::Nil);
            }
            let mut options = crate::http_runtime::HttpRequestOptions {
                widget_id: id.clone(),
                ..Default::default()
            };
            options.url = match table.get::<Value>("url") {
                Ok(Value::String(text)) => text.to_string_lossy(),
                Ok(value) => lua_tostring(lua, &value),
                Err(_) => String::new(),
            };
            if let Ok(Value::String(text)) = table.get::<Value>("method") {
                options.method = text.to_string_lossy();
            }
            if let Ok(Value::String(text)) = table.get::<Value>("body") {
                options.body = text.to_string_lossy();
            }
            if let Ok(Value::Integer(value)) = table.get::<Value>("timeoutMs") {
                options.timeout_ms = value as i32;
            }
            if let Ok(Value::Integer(value)) = table.get::<Value>("cacheSeconds") {
                options.cache_seconds = value as i32;
            }
            if let Ok(Value::Table(headers)) = table.get::<Value>("headers") {
                for pair in headers.pairs::<Value, Value>() {
                    let Ok((key, value)) = pair else {
                        continue;
                    };
                    if let (Value::String(key), Value::String(value)) = (key, value) {
                        options.headers.push_str(&key.to_string_lossy());
                        options.headers.push_str(": ");
                        options.headers.push_str(&value.to_string_lossy());
                        options.headers.push_str("\r\n");
                    }
                }
            }
            let callback = state.borrow().http_host.request.clone();
            let request_id = callback.map(|callback| callback(&id, options)).unwrap_or(0);
            if request_id > 0 {
                Ok(Value::Integer(i64::from(request_id)))
            } else {
                Ok(Value::Nil)
            }
        })?,
    )?;
    let state = shared.clone();
    let id = widget_id.to_owned();
    let perms = permissions.clone();
    http.set(
        "cancel",
        lua.create_function(move |_, request_id: i64| {
            if !has_permission_set(&perms, "network.http") {
                return Ok(Value::Nil);
            }
            let callback = state.borrow().http_host.cancel.clone();
            Ok(Value::Boolean(
                callback
                    .map(|callback| callback(&id, request_id as i32))
                    .unwrap_or(false),
            ))
        })?,
    )?;
    globals.set("http", http)?;

    // ui.*
    let ui = lua.create_table()?;
    let store = shared.clone();
    let text = text_shared.clone();
    let id = widget_id.to_owned();
    ui.set(
        "textInput",
        lua.create_function(move |_, args: MultiValue| {
            Ok(host_input_control(&store, &text, &id, preview, args, false))
        })?,
    )?;
    let store = shared.clone();
    let text = text_shared.clone();
    let id = widget_id.to_owned();
    ui.set(
        "textArea",
        lua.create_function(move |_, args: MultiValue| {
            Ok(host_input_control(&store, &text, &id, preview, args, true))
        })?,
    )?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    ui.set(
        "focusInput",
        lua.create_function(move |_, control_id: String| {
            if control_id.is_empty() {
                return Ok(false);
            }
            let (focused, changed) = {
                let mut state = store.borrow_mut();
                state.focus_host_input_by_id(&id, &control_id)
            };
            if changed {
                let invalidate = store.borrow().desktop_host.invalidate.clone();
                if let Some(callback) = invalidate {
                    callback(&id);
                }
            }
            Ok(focused)
        })?,
    )?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    ui.set(
        "button",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let control_id = arg_text(&mut values);
            let label = arg_text(&mut values);
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 0.0) as f32;
            let height = arg_number(&mut values, 0.0) as f32;
            let enabled = arg_boolean(&mut values, true);
            push_host_rect(
                &store,
                x,
                y,
                width,
                height,
                if enabled { 0x3478D4 } else { 0x555B65 },
                6.0,
                if enabled { 0.95 } else { 0.55 },
            );
            push_host_text(
                &store, x, y, width, height, &label, 13.0, 0xFFFFFF, true, true,
            );
            if enabled {
                store.borrow_mut().register_host_control(
                    &id,
                    HostControl {
                        kind: HostControlKind::Button,
                        id: control_id,
                        rect: host_rect(x, y, width, height),
                        ..Default::default()
                    },
                );
            }
            Ok(())
        })?,
    )?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    ui.set(
        "toggle",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let control_id = arg_text(&mut values);
            let label = arg_text(&mut values);
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 0.0) as f32;
            let height = arg_number(&mut values, 0.0) as f32;
            let value = arg_boolean(&mut values, false);
            push_host_rect(&store, x, y, width, height, 0x29323B, 6.0, 0.95);
            push_host_text(
                &store,
                x + 6.0,
                y,
                width - height - 8.0,
                height,
                &label,
                12.0,
                0xFFFFFF,
                false,
                true,
            );
            push_host_rect(
                &store,
                x + width - height + 3.0,
                y + 3.0,
                height - 6.0,
                height - 6.0,
                if value { 0x39B980 } else { 0x69717A },
                (height - 6.0) / 2.0,
                1.0,
            );
            store.borrow_mut().register_host_control(
                &id,
                HostControl {
                    kind: HostControlKind::Toggle,
                    id: control_id,
                    value,
                    rect: host_rect(x, y, width, height),
                    ..Default::default()
                },
            );
            Ok(())
        })?,
    )?;
    let store = shared.clone();
    ui.set(
        "progress",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 0.0) as f32;
            let height = arg_number(&mut values, 0.0) as f32;
            let value = (arg_number(&mut values, 0.0) as f32).clamp(0.0, 1.0);
            let color = arg_integer(&mut values, 0x4EA1FF) as u32;
            push_host_rect(&store, x, y, width, height, 0x26313A, height / 2.0, 1.0);
            push_host_rect(
                &store,
                x,
                y,
                width * value,
                height,
                color,
                height / 2.0,
                1.0,
            );
            Ok(())
        })?,
    )?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    ui.set(
        "scrollArea",
        lua.create_function(move |_, args: MultiValue| {
            let mut values = args.into_iter();
            let control_id = arg_text(&mut values);
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 0.0) as f32;
            let height = arg_number(&mut values, 0.0) as f32;
            let content_height = arg_integer(&mut values, 0) as i32;
            let mut state = store.borrow_mut();
            state.register_host_control(
                &id,
                HostControl {
                    kind: HostControlKind::Scroll,
                    id: control_id.clone(),
                    content_height: content_height.max(height as i32),
                    viewport_height: height as i32,
                    rect: host_rect(x, y, width, height),
                    ..Default::default()
                },
            );
            let offset = state.scroll_offset(&id, &control_id);
            state.set_scroll_offset(&id, &control_id, offset);
            Ok(state.scroll_offset(&id, &control_id))
        })?,
    )?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    ui.set(
        "virtualList",
        lua.create_function(move |lua, args: MultiValue| {
            let mut values = args.into_iter();
            let control_id = arg_text(&mut values);
            let x = arg_number(&mut values, 0.0) as f32;
            let y = arg_number(&mut values, 0.0) as f32;
            let width = arg_number(&mut values, 0.0) as f32;
            let height = arg_number(&mut values, 0.0) as f32;
            let item_height = (arg_integer(&mut values, 0) as i32).max(1);
            let count = (arg_integer(&mut values, 0) as i32).max(0);
            let viewport_height = (height as i32).max(1);
            let (offset, first, last) = {
                let mut state = store.borrow_mut();
                state.register_host_control(
                    &id,
                    HostControl {
                        kind: HostControlKind::Scroll,
                        id: control_id.clone(),
                        content_height: count * item_height,
                        viewport_height,
                        rect: host_rect(x, y, width, height),
                        ..Default::default()
                    },
                );
                let offset = state.scroll_offset(&id, &control_id);
                state.set_scroll_offset(&id, &control_id, offset);
                let offset = state.scroll_offset(&id, &control_id);
                let first = if count == 0 {
                    0
                } else {
                    offset / item_height + 1
                };
                let last = if count == 0 {
                    0
                } else {
                    count.min((offset + viewport_height + item_height - 1) / item_height)
                };
                (offset, first, last)
            };
            let table = lua.create_table()?;
            table.set("first", first)?;
            table.set("last", last)?;
            table.set("offset", offset)?;
            Ok(table)
        })?,
    )?;
    let store = shared.clone();
    let id = widget_id.to_owned();
    ui.set(
        "setScrollOffset",
        lua.create_function(move |_, (control_id, offset): (String, i64)| {
            let offset = offset.max(0) as i32;
            store
                .borrow_mut()
                .set_scroll_offset(&id, &control_id, offset);
            Ok(())
        })?,
    )?;
    globals.set("ui", ui)?;

    // desktop.*
    let desktop = lua.create_table()?;
    for (name, selected_only) in [("items", false), ("selection", true)] {
        let state = shared.clone();
        let perms = permissions.clone();
        desktop.set(
            name,
            lua.create_function(move |lua, ()| {
                if !has_permission_set(&perms, "desktop.read") {
                    return Ok(Value::Nil);
                }
                let items = desktop_snapshot(&state, preview, selected_only);
                Ok(Value::Table(push_desktop_items(lua, &items)?))
            })?,
        )?;
    }
    let state = shared.clone();
    let perms = permissions.clone();
    desktop.set(
        "find",
        lua.create_function(move |lua, args: MultiValue| {
            if !has_permission_set(&perms, "desktop.read") {
                return Ok(Value::Nil);
            }
            let mut values = args.into_iter();
            let query = arg_text(&mut values);
            let requested_limit = arg_integer(&mut values, 0);
            let result_limit = if requested_limit <= 0 {
                usize::MAX
            } else {
                requested_limit.clamp(1, 1000) as usize
            };
            let items = desktop_snapshot(&state, preview, false);
            if query.is_empty() {
                let count = items.len().min(result_limit);
                return Ok(Value::Table(push_desktop_items(lua, &items[..count])?));
            }
            let mut buckets: Vec<Vec<LuaDesktopItemInfo>> =
                (0..crate::search_match::K_NAME_SEARCH_NO_MATCH_RANK.max(0) as usize)
                    .map(|_| Vec::new())
                    .collect();
            for item in items {
                let rank = crate::search_match::name_search_match_rank(&item.title, &query);
                if rank >= 0 && (rank as usize) < buckets.len() {
                    buckets[rank as usize].push(item);
                }
            }
            let mut result = Vec::new();
            for bucket in buckets {
                for item in bucket {
                    if result.len() >= result_limit {
                        return Ok(Value::Table(push_desktop_items(lua, &result)?));
                    }
                    result.push(item);
                }
            }
            Ok(Value::Table(push_desktop_items(lua, &result)?))
        })?,
    )?;
    let state = shared.clone();
    let perms = permissions.clone();
    desktop.set(
        "findApplications",
        lua.create_function(move |lua, args: MultiValue| {
            if !has_permission_set(&perms, "desktop.read") {
                return Ok(Value::Nil);
            }
            let mut values = args.into_iter();
            let query = arg_text(&mut values);
            let max_results = (arg_integer(&mut values, 40) as i32).clamp(1, 200);
            if preview && !query.is_empty() {
                let items = vec![LuaDesktopItemInfo {
                    id: "preview-app".to_owned(),
                    title: crate::l10n::tr("app.widget_preview.api.application"),
                    path: "C:\\Program Files\\Travel Journal\\TravelJournal.exe".to_owned(),
                    source: "startmenu".to_owned(),
                    r#type: "application".to_owned(),
                    selected: false,
                }];
                return Ok(Value::Table(push_desktop_items(lua, &items)?));
            }
            let provider = state
                .borrow()
                .desktop_host
                .application_search
                .clone();
            let items = provider
                .map(|provider| provider(&query, max_results))
                .unwrap_or_default();
            Ok(Value::Table(push_desktop_items(lua, &items)?))
        })?,
    )?;
    for (name, reveal) in [("open", false), ("reveal", true)] {
        let state = shared.clone();
        let perms = permissions.clone();
        desktop.set(
            name,
            lua.create_function(move |_, value: Value| {
                if !has_permission_set(&perms, "desktop.action") {
                    return Ok(Value::Nil);
                }
                let path = lua_path_arg(Some(value));
                if path.is_empty() {
                    return Ok(Value::Boolean(false));
                }
                let callback = {
                    let state = state.borrow();
                    if reveal {
                        state.desktop_host.reveal_path.clone()
                    } else {
                        state.desktop_host.open_path.clone()
                    }
                };
                Ok(Value::Boolean(
                    callback.map(|callback| callback(&path)).unwrap_or(false),
                ))
            })?,
        )?;
    }
    let state = shared.clone();
    let perms = permissions.clone();
    desktop.set(
        "refresh",
        lua.create_function(move |_, ()| {
            if !has_permission_set(&perms, "desktop.action") {
                return Ok(Value::Nil);
            }
            let callback = state.borrow().desktop_host.refresh.clone();
            if let Some(callback) = callback {
                callback();
            }
            Ok(Value::Nil)
        })?,
    )?;
    globals.set("desktop", desktop)?;

    // everything.*
    let everything = lua.create_table()?;
    let state = shared.clone();
    let perms = permissions.clone();
    everything.set(
        "search",
        lua.create_function(move |lua, args: MultiValue| {
            if !has_permission_set(&perms, "everything.search") {
                return Ok(Value::Nil);
            }
            let mut values = args.into_iter();
            let query = arg_text(&mut values);
            let max_results = (arg_integer(&mut values, 40) as i32).clamp(1, 200);
            if preview && !query.is_empty() {
                let title = crate::l10n::tr("app.widget_preview.api.search_result");
                let items = vec![LuaDesktopItemInfo {
                    id: "preview-search".to_owned(),
                    path: format!("C:\\Users\\Maya\\Documents\\{title}"),
                    title,
                    source: "everything".to_owned(),
                    r#type: "file".to_owned(),
                    selected: false,
                }];
                return Ok(Value::Table(push_desktop_items(lua, &items)?));
            }
            let provider = state.borrow().desktop_host.everything_search.clone();
            let items = provider
                .map(|provider| provider(&query, max_results))
                .unwrap_or_default();
            Ok(Value::Table(push_desktop_items(lua, &items)?))
        })?,
    )?;
    globals.set("everything", everything)?;

    // calendar.*
    let calendar = lua.create_table()?;
    let state = shared.clone();
    let perms = permissions.clone();
    calendar.set(
        "selectedDate",
        lua.create_function(move |lua, ()| {
            if !has_permission_set(&perms, "calendar.read") {
                return Ok(Value::Nil);
            }
            let date = if preview {
                "2026-08-02".to_owned()
            } else {
                let callback = state
                    .borrow()
                    .calendar_host
                    .as_ref()
                    .map(|host| host.selected_date.clone());
                callback.map(|callback| callback()).unwrap_or_default()
            };
            Ok(Value::String(lua.create_string(&date)?))
        })?,
    )?;
    let state = shared.clone();
    let perms = permissions.clone();
    calendar.set(
        "setSelectedDate",
        lua.create_function(move |_, date: String| {
            if !has_permission_set(&perms, "calendar.write") {
                return Ok(Value::Nil);
            }
            if preview {
                return Ok(Value::Boolean(
                    crate::calendar_service::CalendarService::get_date_info(&date).is_some(),
                ));
            }
            let callback = state
                .borrow()
                .calendar_host
                .as_ref()
                .map(|host| host.set_selected_date.clone());
            Ok(Value::Boolean(
                callback.map(|callback| callback(&date)).unwrap_or(false),
            ))
        })?,
    )?;
    let perms = permissions.clone();
    calendar.set(
        "dateInfo",
        lua.create_function(move |lua, date: String| {
            if !has_permission_set(&perms, "calendar.read") {
                return Ok(Value::Nil);
            }
            let Some(info) = crate::calendar_service::CalendarService::get_date_info(&date)
            else {
                return Ok(Value::Nil);
            };
            let table = lua.create_table()?;
            table.set("year", info.year)?;
            table.set("month", info.month)?;
            table.set("day", info.day)?;
            table.set("weekday", info.weekday)?;
            table.set("daysInMonth", info.days_in_month)?;
            Ok(Value::Table(table))
        })?,
    )?;
    let perms = permissions.clone();
    calendar.set(
        "addDays",
        lua.create_function(move |lua, (date, offset): (String, i64)| {
            if !has_permission_set(&perms, "calendar.read") {
                return Ok(Value::Nil);
            }
            match crate::calendar_service::CalendarService::add_days(&date, offset as i32) {
                Some(result) => Ok(Value::String(lua.create_string(&result)?)),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    let state = shared.clone();
    let perms = permissions.clone();
    calendar.set(
        "events",
        lua.create_function(move |lua, (from, to): (String, String)| {
            if !has_permission_set(&perms, "calendar.read") {
                return Ok(Value::Nil);
            }
            let events = if preview {
                let samples = [
                    crate::calendar_service::CalendarEvent {
                        id: "preview-1".to_owned(),
                        revision: 1,
                        title: crate::l10n::tr("app.widget_preview.api.calendar_review"),
                        date: "2026-08-02".to_owned(),
                        all_day: false,
                        start_minutes: 600,
                        end_minutes: 660,
                        notes: crate::l10n::tr(
                            "app.widget_preview.api.calendar_review_notes",
                        ),
                        reminder_minutes: 15,
                        ..Default::default()
                    },
                    crate::calendar_service::CalendarEvent {
                        id: "preview-2".to_owned(),
                        revision: 1,
                        title: crate::l10n::tr("app.widget_preview.api.calendar_publish"),
                        date: "2026-08-03".to_owned(),
                        all_day: true,
                        start_minutes: 0,
                        end_minutes: 0,
                        notes: String::new(),
                        reminder_minutes: -1,
                        ..Default::default()
                    },
                ];
                samples
                    .into_iter()
                    .filter(|event| event.date >= from && event.date <= to)
                    .collect()
            } else {
                let callback = state
                    .borrow()
                    .calendar_host
                    .as_ref()
                    .map(|host| host.events.clone());
                callback
                    .map(|callback| callback(&from, &to))
                    .unwrap_or_default()
            };
            let table = lua.create_table()?;
            for (index, event) in events.iter().enumerate() {
                table.set(index + 1, push_calendar_event(lua, event)?)?;
            }
            Ok(Value::Table(table))
        })?,
    )?;
    let state = shared.clone();
    let perms = permissions.clone();
    calendar.set(
        "create",
        lua.create_function(move |lua, table: Table| {
            if !has_permission_set(&perms, "calendar.write") {
                return Ok(Value::Nil);
            }
            let result = if preview {
                crate::calendar_service::MutationResult {
                    ok: false,
                    id: String::new(),
                    revision: 0,
                    error: crate::l10n::tr("app.widget_preview.api.read_only"),
                }
            } else {
                let event = read_calendar_event(&table);
                let callback = state
                    .borrow()
                    .calendar_host
                    .as_ref()
                    .map(|host| host.create.clone());
                callback
                    .map(|callback| callback(event))
                    .unwrap_or_else(|| crate::calendar_service::MutationResult {
                        ok: false,
                        id: String::new(),
                        revision: 0,
                        error: "unavailable".to_owned(),
                    })
            };
            Ok(Value::Table(push_calendar_mutation(lua, &result)?))
        })?,
    )?;
    let state = shared.clone();
    let perms = permissions.clone();
    calendar.set(
        "update",
        lua.create_function(move |lua, args: MultiValue| {
            if !has_permission_set(&perms, "calendar.write") {
                return Ok(Value::Nil);
            }
            let mut values = args.into_iter();
            let id = arg_text(&mut values);
            let revision = arg_integer(&mut values, 0) as i32;
            let table = match values.next() {
                Some(Value::Table(table)) => table,
                _ => lua.create_table()?,
            };
            let result = if preview {
                crate::calendar_service::MutationResult {
                    ok: false,
                    id,
                    revision: 0,
                    error: crate::l10n::tr("app.widget_preview.api.read_only"),
                }
            } else {
                let event = read_calendar_event(&table);
                let callback = state
                    .borrow()
                    .calendar_host
                    .as_ref()
                    .map(|host| host.update.clone());
                callback
                    .map(|callback| callback(&id, revision, event))
                    .unwrap_or_else(|| crate::calendar_service::MutationResult {
                        ok: false,
                        id,
                        revision: 0,
                        error: "unavailable".to_owned(),
                    })
            };
            Ok(Value::Table(push_calendar_mutation(lua, &result)?))
        })?,
    )?;
    let state = shared.clone();
    let perms = permissions.clone();
    calendar.set(
        "remove",
        lua.create_function(move |lua, id: String| {
            if !has_permission_set(&perms, "calendar.write") {
                return Ok(Value::Nil);
            }
            let result = if preview {
                crate::calendar_service::MutationResult {
                    ok: false,
                    id,
                    revision: 0,
                    error: crate::l10n::tr("app.widget_preview.api.read_only"),
                }
            } else {
                let callback = state
                    .borrow()
                    .calendar_host
                    .as_ref()
                    .map(|host| host.remove.clone());
                callback
                    .map(|callback| callback(&id))
                    .unwrap_or_else(|| crate::calendar_service::MutationResult {
                        ok: false,
                        id,
                        revision: 0,
                        error: "unavailable".to_owned(),
                    })
            };
            Ok(Value::Table(push_calendar_mutation(lua, &result)?))
        })?,
    )?;
    globals.set("calendar", calendar)?;

    // l10n.*
    let l10n = lua.create_table()?;
    let terms = catalog;
    l10n.set(
        "tr",
        lua.create_function(move |lua, args: MultiValue| {
            let mut values = args.into_iter();
            let key = match values.next() {
                Some(Value::String(text)) => text.to_string_lossy(),
                Some(value) => lua_tostring(lua, &value),
                None => String::new(),
            };
            let mut text = terms.get(&key).cloned().unwrap_or_else(|| key.clone());
            for (index, value) in values.enumerate() {
                text = text.replace(&format!("{{{index}}}"), &lua_tostring(lua, &value));
            }
            Ok(text)
        })?,
    )?;
    let effective = language;
    l10n.set(
        "language",
        lua.create_function(move |_, ()| Ok(effective.clone()))?,
    )?;
    globals.set("l10n", l10n)?;

    // imgui.* is only exposed to widgets granted `ui.input` and is used
    // while the settings editor replays `imguiRender`.
    let imgui = lua.create_table()?;
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "text",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let text = arg_text(&mut values);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(());
                };
                editor_push_control(run, "", LuaEditorControlKind::Text { text });
                Ok(())
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "textWrapped",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let text = arg_text(&mut values);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(());
                };
                editor_push_control(run, "", LuaEditorControlKind::TextWrapped { text });
                Ok(())
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "separator",
            lua.create_function(move |_, ()| {
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(());
                };
                editor_push_control(run, "", LuaEditorControlKind::Separator);
                Ok(())
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "sameLine",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let _offset = arg_number(&mut values, 0.0);
                let _spacing = arg_number(&mut values, -1.0);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(());
                };
                run.same_line = true;
                Ok(())
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "settingRow",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let label = arg_text(&mut values);
                let _width = arg_number(&mut values, 300.0);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(());
                };
                run.pending_label = Some(label);
                run.same_line = false;
                Ok(())
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "spacing",
            lua.create_function(move |_, ()| {
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(());
                };
                editor_push_control(run, "", LuaEditorControlKind::Spacing);
                Ok(())
            })?,
        )?;
    }
    for (name, tree) in [("collapsingHeader", false), ("treeNode", true)] {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            name,
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let label = arg_text(&mut values);
                let mut state = state.borrow_mut();
                let EngineShared {
                    editor_run,
                    editor_tree_open,
                    ..
                } = &mut *state;
                let Some(run) = editor_run.as_mut().filter(|run| run.widget_id == id) else {
                    return Ok(false);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                let key = format!("{}\u{1f}{}{}", id, if tree { "tree:" } else { "hdr:" }, label);
                let open_entry = editor_tree_open.entry(key).or_insert(false);
                if matches!(interaction, Some(LuaEditorInteractionKind::Clicked)) {
                    *open_entry = !*open_entry;
                }
                let open = *open_entry;
                let kind = if tree {
                    LuaEditorControlKind::TreeNode {
                        label: label.clone(),
                        open,
                    }
                } else {
                    LuaEditorControlKind::CollapsingHeader {
                        label: label.clone(),
                        open,
                    }
                };
                editor_push_control(run, &label, kind);
                Ok(open)
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "treePop",
            lua.create_function(move |_, ()| {
                let _ = (&state, &id);
                Ok(())
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "button",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let raw_label = arg_text(&mut values);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(false);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                let clicked = matches!(interaction, Some(LuaEditorInteractionKind::Clicked));
                editor_push_control(
                    run,
                    &raw_label,
                    LuaEditorControlKind::Button {
                        label: raw_label.clone(),
                    },
                );
                Ok(clicked)
            })?,
        )?;
    }
    for (name, multiline) in [("input", true), ("inputText", false)] {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            name,
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let raw_label = arg_text(&mut values);
                let original = arg_text(&mut values);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(original);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                let mut text = interaction
                    .as_ref()
                    .and_then(editor_text_from_interaction)
                    .unwrap_or_else(|| original.clone());
                text = editor_clamp_text(text);
                editor_push_control(
                    run,
                    &raw_label,
                    LuaEditorControlKind::Input {
                        label: raw_label.clone(),
                        text: text.clone(),
                        multiline,
                    },
                );
                Ok(text)
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "checkbox",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let raw_label = arg_text(&mut values);
                let original = arg_boolean(&mut values, false);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(original);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                let value = match interaction {
                    Some(LuaEditorInteractionKind::Bool(value)) => value,
                    _ => original,
                };
                editor_push_control(
                    run,
                    &raw_label,
                    LuaEditorControlKind::Checkbox {
                        label: raw_label.clone(),
                        value,
                    },
                );
                Ok(value)
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "colorEdit3",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let raw_label = arg_text(&mut values);
                let mut original = arg_integer(&mut values, 0) & 0xFF_FFFF;
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(original);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                if let Some(color) = interaction.as_ref().and_then(editor_color_from_interaction) {
                    original = color;
                }
                editor_push_control(
                    run,
                    &raw_label,
                    LuaEditorControlKind::Color {
                        label: raw_label.clone(),
                        color: original,
                    },
                );
                Ok(original)
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "sliderFloat",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let raw_label = arg_text(&mut values);
                let original = arg_number(&mut values, 0.0);
                let min = arg_number(&mut values, 0.0);
                let max = arg_number(&mut values, 1.0);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(original);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                let mut value = original;
                match interaction {
                    Some(LuaEditorInteractionKind::Number(next)) => value = next,
                    Some(LuaEditorInteractionKind::Integer(next)) => value = next as f64,
                    _ => {}
                }
                let low = min.min(max);
                let high = min.max(max);
                value = value.clamp(low, high);
                editor_push_control(
                    run,
                    &raw_label,
                    LuaEditorControlKind::SliderFloat {
                        label: raw_label.clone(),
                        value: value as f32,
                        min: low as f32,
                        max: high as f32,
                    },
                );
                Ok(value)
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "sliderInt",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let raw_label = arg_text(&mut values);
                let original = arg_integer(&mut values, 0);
                let min = arg_integer(&mut values, 0);
                let max = arg_integer(&mut values, 100);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(original);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                let mut value = original;
                match interaction {
                    Some(LuaEditorInteractionKind::Integer(next)) => value = next,
                    Some(LuaEditorInteractionKind::Number(next)) => value = next as i64,
                    _ => {}
                }
                let low = min.min(max);
                let high = min.max(max);
                value = value.clamp(low, high);
                editor_push_control(
                    run,
                    &raw_label,
                    LuaEditorControlKind::SliderInt {
                        label: raw_label.clone(),
                        value,
                        min: low,
                        max: high,
                    },
                );
                Ok(value)
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "combo",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let raw_label = arg_text(&mut values);
                let original = arg_integer(&mut values, 0);
                let mut items = Vec::new();
                if let Some(Value::Table(table)) = values.next() {
                    for index in 1..=table.raw_len() {
                        let Ok(value) = table.raw_get::<Value>(index) else {
                            break;
                        };
                        if value.is_nil() {
                            break;
                        }
                        items.push(match value {
                            Value::String(text) => text.to_string_lossy(),
                            other => lua_string_value(&other),
                        });
                    }
                }
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(original);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                let mut selected = original;
                match interaction {
                    Some(LuaEditorInteractionKind::Index(next)) => selected = next,
                    Some(LuaEditorInteractionKind::Integer(next)) => selected = next,
                    Some(LuaEditorInteractionKind::Number(next)) => selected = next as i64,
                    _ => {}
                }
                editor_push_control(
                    run,
                    &raw_label,
                    LuaEditorControlKind::Combo {
                        label: raw_label.clone(),
                        selected,
                        items,
                    },
                );
                Ok(selected)
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "selectable",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let raw_label = arg_text(&mut values);
                let selected = arg_boolean(&mut values, false);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(false);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                let clicked = matches!(interaction, Some(LuaEditorInteractionKind::Clicked));
                editor_push_control(
                    run,
                    &raw_label,
                    LuaEditorControlKind::Selectable {
                        label: raw_label.clone(),
                        selected,
                    },
                );
                Ok(clicked)
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "radio",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let raw_label = arg_text(&mut values);
                let active = arg_boolean(&mut values, false);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(false);
                };
                let index = run.next_index;
                let interaction = editor_take_interaction(run, index);
                let clicked = matches!(interaction, Some(LuaEditorInteractionKind::Clicked));
                editor_push_control(
                    run,
                    &raw_label,
                    LuaEditorControlKind::Radio {
                        label: raw_label.clone(),
                        active,
                    },
                );
                Ok(clicked)
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "beginDisabled",
            lua.create_function(move |_, args: MultiValue| {
                let mut values = args.into_iter();
                let disabled = arg_boolean(&mut values, true);
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(());
                };
                if disabled {
                    run.disabled_depth = run.disabled_depth.saturating_add(1);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let state = shared.clone();
        let id = widget_id.to_owned();
        imgui.set(
            "endDisabled",
            lua.create_function(move |_, ()| {
                let mut state = state.borrow_mut();
                let Some(run) = state
                    .editor_run
                    .as_mut()
                    .filter(|run| run.widget_id == id)
                else {
                    return Ok(());
                };
                run.disabled_depth = run.disabled_depth.saturating_sub(1);
                Ok(())
            })?,
        )?;
    }
    globals.set("imgui", imgui)?;

    Ok(())
}

pub(crate) fn is_removed_panel_effect_setting_key(key: &str) -> bool {
    let setting = key.rsplit('.').next().unwrap_or(key);
    matches!(
        setting,
        "shadowAlpha" | "shadowBlur" | "shadowOffsetY" | "highlightAlpha" | "noiseAlpha"
    )
}

fn storage_write_within_quota(
    storage: &HashMap<String, String>,
    widget_id: &str,
    key: &str,
    value: &str,
) -> bool {
    if key.is_empty() || key.len() > MAX_STORAGE_KEY_BYTES || value.len() > MAX_STORAGE_VALUE_BYTES
    {
        return false;
    }
    let full_key = format!("{widget_id}.{key}");
    let prefix = format!("{widget_id}.");
    let mut count = 0;
    let mut bytes = 0;
    for (stored_key, stored_value) in storage {
        if !stored_key.starts_with(&prefix) || stored_key == &full_key {
            continue;
        }
        count += 1;
        bytes += stored_key.len() + stored_value.len();
    }
    count < MAX_STORAGE_KEYS && bytes + full_key.len() + value.len() <= MAX_STORAGE_BYTES
}

/// Reads `data/NeatPane.storage.json` (legacy `LoadStorageFile`).
pub(crate) fn load_storage() -> HashMap<String, String> {
    let path = get_data_file_path("NeatPane.storage.json");
    let mut storage = HashMap::new();
    if path.is_file() && !read_storage_map(&path, &mut storage) {
        // SAFETY: GetLocalTime returns a value struct.
        let now = unsafe { GetLocalTime() };
        let mut quarantine_name = path
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .unwrap_or_default();
        quarantine_name.push(format!(
            ".corrupt-{:04}{:02}{:02}-{:02}{:02}{:02}.json",
            now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
        ));
        let _ = fs::rename(&path, path.with_file_name(quarantine_name));
    }
    let pending = super::pending_legacy_storage_path();
    if pending.is_file() {
        let mut pending_storage = HashMap::new();
        if read_storage_map(&pending, &mut pending_storage) {
            for (key, value) in pending_storage {
                storage.entry(key).or_insert(value);
            }
            if save_storage(&storage) {
                let _ = fs::remove_file(&pending);
            }
        }
    }
    storage
}

fn read_storage_map(path: &Path, output: &mut HashMap<String, String>) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    parse_storage_text(&text, output)
}

fn parse_storage_text(text: &str, output: &mut HashMap<String, String>) -> bool {
    if let Ok(serde_json::Value::Object(object)) = serde_json::from_str::<serde_json::Value>(text) {
        for (key, value) in object {
            if let serde_json::Value::String(value) = value {
                if !is_removed_panel_effect_setting_key(&key) {
                    output.insert(key, value);
                }
            }
        }
        return true;
    }
    parse_legacy_storage_text(text, output)
}

fn parse_legacy_storage_text(text: &str, output: &mut HashMap<String, String>) -> bool {
    let bytes = text.as_bytes();
    let mut position = 0;
    while position < bytes.len() {
        let Some(quote) = text[position..].find('"').map(|offset| position + offset) else {
            break;
        };
        let Some(key_end) = text[quote + 1..].find('"').map(|offset| quote + 1 + offset) else {
            break;
        };
        let key = &text[quote + 1..key_end];
        let Some(colon) = text[key_end + 1..]
            .find(':')
            .map(|offset| key_end + 1 + offset)
        else {
            break;
        };
        let Some(value_quote) = text[colon + 1..].find('"').map(|offset| colon + 1 + offset) else {
            break;
        };
        let Some(value_end) = text[value_quote + 1..]
            .find('"')
            .map(|offset| value_quote + 1 + offset)
        else {
            break;
        };
        if !key.is_empty() && !is_removed_panel_effect_setting_key(key) {
            output.insert(key.to_owned(), text[value_quote + 1..value_end].to_owned());
        }
        position = value_end + 1;
    }
    !output.is_empty()
}

/// Writes `data/NeatPane.storage.json` (legacy `SaveStorageFile`).
#[must_use]
pub(crate) fn save_storage(storage: &HashMap<String, String>) -> bool {
    let path = get_data_file_path("NeatPane.storage.json");
    let sorted: BTreeMap<&String, &String> = storage.iter().collect();
    let Ok(text) = serde_json::to_string_pretty(&sorted) else {
        return false;
    };
    let temporary = path.with_extension("json.tmp");
    if fs::write(&temporary, format!("{text}\n")).is_err() {
        return false;
    }
    fs::rename(&temporary, &path).is_ok()
}

fn color_f(color: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((color >> 16) & 0xFF) as f32 / 255.0,
        g: ((color >> 8) & 0xFF) as f32 / 255.0,
        b: (color & 0xFF) as f32 / 255.0,
        a: alpha.clamp(0.0, 1.0),
    }
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pcwstr(text: &[u16]) -> PCWSTR {
    PCWSTR(text.as_ptr())
}

pub(crate) fn text_format(
    text_shared: &Rc<RefCell<TextShared>>,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    wrapping: DWRITE_WORD_WRAPPING,
    centered: bool,
    vertical_centered: bool,
) -> Option<IDWriteTextFormat> {
    let size_key = (size * 100.0).round().clamp(1.0, 0x00FF_FFFF as f32) as u64;
    let key = size_key
        | ((weight.0 as u64) << 24)
        | ((wrapping.0 as u64) << 32)
        | ((u64::from(centered)) << 40)
        | ((u64::from(vertical_centered)) << 41);
    let mut text = text_shared.borrow_mut();
    if let Some(format) = text.formats.get(&key) {
        return Some(format.clone());
    }
    let factory = text.factory.clone()?;
    let family = wide_z("Segoe UI");
    let locale = wide_z("");
    let format = unsafe {
        factory.CreateTextFormat(
            pcwstr(&family),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            pcwstr(&locale),
        )
    }
    .ok()?;
    // SAFETY: `format` is a live COM interface.
    unsafe {
        let _ = format.SetTextAlignment(if centered {
            windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER
        } else {
            DWRITE_TEXT_ALIGNMENT_LEADING
        });
        let _ = format.SetParagraphAlignment(if centered || vertical_centered {
            windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT_CENTER
        } else {
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR
        });
        let _ = format.SetWordWrapping(wrapping);
    }
    if text.formats.len() >= 128 {
        text.formats.clear();
    }
    text.formats.insert(key, format.clone());
    Some(format)
}

fn measure_text(
    text_shared: &Rc<RefCell<TextShared>>,
    text: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    max_width: f32,
) -> (f64, f64) {
    let Some(format) = text_format(
        text_shared,
        size,
        weight,
        DWRITE_WORD_WRAPPING_WRAP,
        false,
        false,
    ) else {
        return (0.0, 0.0);
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    let layout_width = if max_width > 0.0 { max_width } else { 4096.0 };
    let Some(layout) = create_layout(text_shared, &wide, &format, layout_width, 4096.0) else {
        return (0.0, f64::from(size));
    };
    let mut metrics = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
    // SAFETY: live layout.
    if unsafe { layout.GetMetrics(&mut metrics) }.is_err() {
        return (0.0, f64::from(size));
    }
    (
        f64::from(metrics.widthIncludingTrailingWhitespace),
        f64::from(metrics.height),
    )
}

pub(crate) fn create_layout(
    text_shared: &Rc<RefCell<TextShared>>,
    text: &[u16],
    format: &IDWriteTextFormat,
    max_width: f32,
    max_height: f32,
) -> Option<IDWriteTextLayout> {
    let factory = text_shared.borrow().factory.clone()?;
    // SAFETY: live factory and buffers.
    unsafe { factory.CreateTextLayout(text, format, max_width, max_height) }.ok()
}

/// Legacy `DrawHostTextSelection`: merges contiguous hit-test pieces per line
/// and draws one flat highlight per line.
fn draw_host_text_selection(
    context: &ID2D1DeviceContext,
    layout: &IDWriteTextLayout,
    selection_start: usize,
    selection_end: usize,
    origin_x: f32,
    origin_y: f32,
    color: u32,
) {
    if selection_start >= selection_end {
        return;
    }
    let Ok(start) = u32::try_from(selection_start) else {
        return;
    };
    let bounded_length = (selection_end - selection_start).min((u32::MAX - start) as usize);
    if bounded_length == 0 {
        return;
    }
    let mut count = 0u32;
    // SAFETY: first pass only requests the metric count.
    let _ = unsafe {
        layout.HitTestTextRange(start, bounded_length as u32, 0.0, 0.0, None, &mut count)
    };
    if count == 0 {
        return;
    }
    let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
    // SAFETY: the buffer has room for `count` metrics.
    if unsafe {
        layout.HitTestTextRange(
            start,
            bounded_length as u32,
            0.0,
            0.0,
            Some(&mut metrics),
            &mut count,
        )
    }
    .is_err()
    {
        return;
    }
    let mut rects: Vec<D2D_RECT_F> = Vec::with_capacity(count as usize);
    for hit in metrics.iter().take(count as usize) {
        let rect = D2D_RECT_F {
            left: hit.left,
            top: hit.top,
            right: hit.left + hit.width.max(1.5),
            bottom: hit.top + hit.height.max(1.0),
        };
        if let Some(previous) = rects.last_mut() {
            let same_line =
                (previous.top - rect.top).abs() < 0.5 && (previous.bottom - rect.bottom).abs() < 0.5;
            let contiguous = rect.left <= previous.right + 0.5;
            if same_line && contiguous {
                previous.left = previous.left.min(rect.left);
                previous.right = previous.right.max(rect.right);
                previous.top = previous.top.min(rect.top);
                previous.bottom = previous.bottom.max(rect.bottom);
                continue;
            }
        }
        rects.push(rect);
    }
    let Some(brush) = solid_brush(context, color, 0.32) else {
        return;
    };
    for rect in rects {
        let draw = D2D_RECT_F {
            left: origin_x + rect.left,
            top: origin_y + rect.top,
            right: origin_x + rect.right,
            bottom: origin_y + rect.bottom,
        };
        // SAFETY: drawing on the frame context with a live brush.
        unsafe { context.FillRectangle(&draw, &brush) };
    }
}

/// Legacy `DrawHostCompositionUnderline`.
fn draw_host_composition_underline(
    context: &ID2D1DeviceContext,
    layout: &IDWriteTextLayout,
    composition_start: usize,
    composition_length: usize,
    origin_x: f32,
    origin_y: f32,
    color: u32,
) {
    if composition_length == 0 {
        return;
    }
    let Ok(start) = u32::try_from(composition_start) else {
        return;
    };
    let bounded_length = composition_length.min((u32::MAX - start) as usize);
    if bounded_length == 0 {
        return;
    }
    let mut count = 0u32;
    // SAFETY: first pass only requests the metric count.
    let _ = unsafe {
        layout.HitTestTextRange(start, bounded_length as u32, 0.0, 0.0, None, &mut count)
    };
    if count == 0 {
        return;
    }
    let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
    // SAFETY: the buffer has room for `count` metrics.
    if unsafe {
        layout.HitTestTextRange(
            start,
            bounded_length as u32,
            0.0,
            0.0,
            Some(&mut metrics),
            &mut count,
        )
    }
    .is_err()
    {
        return;
    }
    let Some(brush) = solid_brush(context, color, 0.92) else {
        return;
    };
    for hit in metrics.iter().take(count as usize) {
        let top = origin_y + hit.top + (hit.height - 1.5).max(1.0);
        let rect = D2D_RECT_F {
            left: origin_x + hit.left,
            top,
            right: origin_x + hit.left + hit.width.max(1.5),
            bottom: top + 1.5,
        };
        // SAFETY: drawing on the frame context with a live brush.
        unsafe { context.FillRectangle(&rect, &brush) };
    }
}

/// Replays recorded draw commands through Direct2D.
pub(crate) fn render_commands(
    context: &ID2D1DeviceContext,
    rect: RECT,
    commands: &[DrawCommand],
    text_shared: &Rc<RefCell<TextShared>>,
    item_weight: i32,
) {
    ensure_bitmap_caches_for_current_device(context, text_shared);
    drain_shell_icon_results(context, text_shared);
    let origin_x = rect.left as f32;
    let origin_y = rect.top as f32;
    let mut clip_depth = 0usize;
    for command in commands {
        match command {
            DrawCommand::Rect {
                x,
                y,
                width,
                height,
                color,
                radius,
                alpha,
            } => {
                let brush = solid_brush(context, *color, *alpha);
                let Some(brush) = brush else { continue };
                let rect = D2D_RECT_F {
                    left: origin_x + x,
                    top: origin_y + y,
                    right: origin_x + x + width,
                    bottom: origin_y + y + height,
                };
                // SAFETY: drawing on the frame context with a live brush.
                unsafe {
                    if *radius > 0.0 {
                        let rounded = D2D1_ROUNDED_RECT {
                            rect,
                            radiusX: *radius,
                            radiusY: *radius,
                        };
                        context.FillRoundedRectangle(&rounded, &brush);
                    } else {
                        context.FillRectangle(&rect, &brush);
                    }
                }
            }
            DrawCommand::StrokeRect {
                x,
                y,
                width,
                height,
                color,
                radius,
                thickness,
                alpha,
            } => {
                let brush = solid_brush(context, *color, *alpha);
                let Some(brush) = brush else { continue };
                let rect = D2D_RECT_F {
                    left: origin_x + x,
                    top: origin_y + y,
                    right: origin_x + x + width,
                    bottom: origin_y + y + height,
                };
                // SAFETY: drawing on the frame context with a live brush.
                unsafe {
                    if *radius > 0.0 {
                        let rounded = D2D1_ROUNDED_RECT {
                            rect,
                            radiusX: *radius,
                            radiusY: *radius,
                        };
                        context.DrawRoundedRectangle(&rounded, &brush, *thickness, None);
                    } else {
                        context.DrawRectangle(&rect, &brush, *thickness, None);
                    }
                }
            }
            DrawCommand::Circle {
                x,
                y,
                radius,
                color,
                alpha,
            } => {
                let brush = solid_brush(context, *color, *alpha);
                let Some(brush) = brush else { continue };
                let ellipse = D2D1_ELLIPSE {
                    point: Vector2 {
                        X: origin_x + x,
                        Y: origin_y + y,
                    },
                    radiusX: *radius,
                    radiusY: *radius,
                };
                // SAFETY: drawing on the frame context with a live brush.
                unsafe { context.FillEllipse(&ellipse, &brush) };
            }
            DrawCommand::Line {
                x1,
                y1,
                x2,
                y2,
                width,
                color,
                alpha,
            } => {
                let brush = solid_brush(context, *color, *alpha);
                let Some(brush) = brush else { continue };
                // SAFETY: drawing on the frame context with a live brush.
                unsafe {
                    context.DrawLine(
                        Vector2 {
                            X: origin_x + x1,
                            Y: origin_y + y1,
                        },
                        Vector2 {
                            X: origin_x + x2,
                            Y: origin_y + y2,
                        },
                        &brush,
                        *width,
                        None,
                    );
                }
            }
            DrawCommand::Text {
                x,
                y,
                text,
                size,
                color,
                max_width,
                bold,
                single_line,
                requested_height,
                alpha,
            } => {
                let brush = solid_brush(context, *color, *alpha);
                let Some(brush) = brush else { continue };
                let weight = if *bold {
                    DWRITE_FONT_WEIGHT_BOLD
                } else {
                    DWRITE_FONT_WEIGHT(item_weight)
                };
                let wrapping = if *max_width > 0.0 && *single_line {
                    DWRITE_WORD_WRAPPING_NO_WRAP
                } else {
                    DWRITE_WORD_WRAPPING_WRAP
                };
                let Some(format) = text_format(text_shared, *size, weight, wrapping, false, false)
                else {
                    continue;
                };
                let wide: Vec<u16> = text.encode_utf16().collect();
                if wide.is_empty() {
                    continue;
                }
                if *max_width > 0.0 {
                    let max_height = if *requested_height > 0.0 {
                        *requested_height
                    } else if *single_line {
                        (*size * 1.35).max(*size + 4.0)
                    } else {
                        5000.0
                    };
                    let Some(layout) =
                        create_layout(text_shared, &wide, &format, *max_width, max_height)
                    else {
                        continue;
                    };
                    if *single_line || *requested_height > 0.0 {
                        let factory = text_shared.borrow().factory.clone();
                        if let Some(factory) = factory {
                            // SAFETY: live factory and layout.
                            let sign = unsafe { factory.CreateEllipsisTrimmingSign(&format) };
                            if let Ok(sign) = sign {
                                let trimming = DWRITE_TRIMMING {
                                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                                    delimiter: 0,
                                    delimiterCount: 0,
                                };
                                // SAFETY: live layout.
                                let _ = unsafe { layout.SetTrimming(&trimming, &sign) };
                            }
                        }
                    }
                    // SAFETY: drawing on the frame context with a live layout.
                    unsafe {
                        context.DrawTextLayout(
                            Vector2 {
                                X: origin_x + x,
                                Y: origin_y + y,
                            },
                            &layout,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                    }
                } else {
                    let rect = D2D_RECT_F {
                        left: origin_x + x,
                        top: origin_y + y,
                        right: origin_x + x + 800.0,
                        bottom: origin_y + y + 200.0,
                    };
                    // SAFETY: drawing on the frame context with a live format.
                    unsafe {
                        context.DrawText(
                            &wide,
                            &format,
                            &rect,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }
            DrawCommand::HostText {
                x,
                y,
                width,
                height,
                text,
                size,
                color,
                center,
            } => {
                if text.is_empty() {
                    continue;
                }
                let brush = solid_brush(context, *color, 1.0);
                let Some(brush) = brush else { continue };
                let Some(format) = text_format(
                    text_shared,
                    *size,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                    *center,
                    true,
                ) else {
                    continue;
                };
                let wide: Vec<u16> = text.encode_utf16().collect();
                let Some(layout) =
                    create_layout(text_shared, &wide, &format, width.max(1.0), height.max(1.0))
                else {
                    continue;
                };
                // SAFETY: drawing on the frame context with a live layout.
                unsafe {
                    context.DrawTextLayout(
                        Vector2 {
                            X: origin_x + x,
                            Y: origin_y + y,
                        },
                        &layout,
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
            }
            DrawCommand::FontGlyph {
                x,
                y,
                size,
                color,
                text,
                fluent,
            } => {
                let factory = text_shared.borrow().factory.clone();
                let format = if *fluent {
                    crate::utils::create_fluent_text_format(factory.as_ref(), *size)
                } else {
                    crate::utils::create_fa_text_format(factory.as_ref(), *size)
                };
                let Some(format) = format else { continue };
                let Some(brush) = solid_brush(context, *color, 1.0) else {
                    continue;
                };
                let wide: Vec<u16> = text.encode_utf16().collect();
                if wide.is_empty() {
                    continue;
                }
                let bx = origin_x + x;
                let by = origin_y + y;
                // A layout box much larger than the font size gives
                // DirectWrite's centering room to work for 1em glyphs.
                let box_size = size * 4.0;
                let box_x = bx + size * 0.5 - box_size * 0.5;
                let box_y = by + size * 0.5 - box_size * 0.5;
                let Some(layout) =
                    create_layout(text_shared, &wide, &format, box_size, box_size)
                else {
                    let rect = D2D_RECT_F {
                        left: bx,
                        top: by,
                        right: bx + size,
                        bottom: by + size,
                    };
                    // SAFETY: drawing on the frame context with a live format.
                    unsafe {
                        context.DrawText(
                            &wide,
                            &format,
                            &rect,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    continue;
                };
                let mut draw_x = box_x;
                let mut draw_y = box_y;
                // SAFETY: live layout.
                if let Ok(overhang) = unsafe { layout.GetOverhangMetrics() } {
                    draw_x -= (overhang.right - overhang.left) * 0.5;
                    draw_y -= (overhang.bottom - overhang.top) * 0.5;
                }
                // SAFETY: drawing on the frame context with a live layout.
                unsafe {
                    context.DrawTextLayout(
                        Vector2 {
                            X: draw_x,
                            Y: draw_y,
                        },
                        &layout,
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
            }
            DrawCommand::Image {
                x,
                y,
                width,
                height,
                path,
                alpha,
            } => {
                let Some(bitmap) = load_image_bitmap(context, text_shared, path) else {
                    continue;
                };
                let destination = D2D_RECT_F {
                    left: origin_x + x,
                    top: origin_y + y,
                    right: origin_x + x + width,
                    bottom: origin_y + y + height,
                };
                // SAFETY: the bitmap is owned by the shared cache.
                unsafe {
                    context.DrawBitmap(
                        &bitmap,
                        Some(&destination),
                        *alpha,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                }
            }
            DrawCommand::ShellIcon {
                widget_id,
                path,
                x,
                y,
                size,
                alpha,
            } => {
                let cached = {
                    let text = text_shared.borrow();
                    if text.shell_icon_failures.contains(path) {
                        continue;
                    }
                    text.shell_icons.get(path).cloned()
                };
                let Some(bitmap) = cached else {
                    let loader = { text_shared.borrow_mut().ensure_shell_icon_loader() };
                    loader.request(path, widget_id);
                    continue;
                };
                let destination = D2D_RECT_F {
                    left: origin_x + x,
                    top: origin_y + y,
                    right: origin_x + x + size,
                    bottom: origin_y + y + size,
                };
                // SAFETY: the bitmap is owned by the shared cache.
                unsafe {
                    context.DrawBitmap(
                        &bitmap,
                        Some(&destination),
                        *alpha,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                }
            }
            DrawCommand::PreviewIcon {
                path,
                title,
                x,
                y,
                size,
                alpha,
            } => {
                if *size <= 0.0 {
                    continue;
                }
                draw_simulated_preview_icon(
                    context,
                    text_shared,
                    path,
                    title,
                    *x,
                    *y,
                    *size,
                    *alpha,
                    origin_x,
                    origin_y,
                );
            }
            DrawCommand::InputText {
                x,
                y,
                width,
                height,
                text,
                size,
                color,
                multiline,
                padding,
                scroll_offset,
                selection,
                selection_color,
                composition,
                caret,
                caret_color,
            } => {
                let scrollbar_reserve = if *multiline { 8.0 } else { 0.0 };
                let inner_width = (width - padding * 2.0 - scrollbar_reserve).max(1.0);
                let layout = if *multiline {
                    host_multiline_layout(text_shared, text, *size, inner_width)
                } else {
                    host_single_line_layout(text_shared, text, *size, inner_width, *height)
                };
                let Some(layout) = layout else { continue };
                let text_x = origin_x + x + padding;
                let text_y = if *multiline {
                    origin_y + y + padding - *scroll_offset as f32
                } else {
                    origin_y + y
                };
                let clip = if *multiline {
                    D2D_RECT_F {
                        left: text_x,
                        top: origin_y + y + padding,
                        right: text_x + width - padding * 2.0 - scrollbar_reserve,
                        bottom: origin_y + y + height - padding,
                    }
                } else {
                    D2D_RECT_F {
                        left: text_x,
                        top: origin_y + y,
                        right: text_x + width - padding * 2.0,
                        bottom: origin_y + y + height,
                    }
                };
                // SAFETY: paired with PopAxisAlignedClip below.
                unsafe {
                    context.PushAxisAlignedClip(
                        &clip,
                        windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    );
                }
                if let Some((start, end)) = selection {
                    draw_host_text_selection(
                        context,
                        &layout,
                        *start,
                        *end,
                        text_x,
                        text_y,
                        *selection_color,
                    );
                }
                if let Some(brush) = solid_brush(context, *color, 1.0) {
                    // SAFETY: drawing on the frame context with a live layout.
                    unsafe {
                        context.DrawTextLayout(
                            Vector2 {
                                X: text_x,
                                Y: text_y,
                            },
                            &layout,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    }
                }
                if let Some((start, length)) = composition {
                    draw_host_composition_underline(
                        context,
                        &layout,
                        *start,
                        *length,
                        text_x,
                        text_y,
                        *caret_color,
                    );
                }
                if let Some(cursor) = caret {
                    if let Some((caret_x, caret_y, caret_height)) =
                        host_input_caret_metrics(&layout, text, *cursor, *multiline, *size)
                    {
                        let caret_rect = D2D_RECT_F {
                            left: text_x + caret_x,
                            top: text_y + caret_y,
                            right: text_x + caret_x + 1.5,
                            bottom: text_y + caret_y + caret_height,
                        };
                        if let Some(brush) = solid_brush(context, *caret_color, 0.98) {
                            // SAFETY: drawing on the frame context with a live brush.
                            unsafe { context.FillRectangle(&caret_rect, &brush) };
                        }
                    }
                }
                // SAFETY: paired with PushAxisAlignedClip above.
                unsafe { context.PopAxisAlignedClip() };
            }
            DrawCommand::PushClip {
                x,
                y,
                width,
                height,
            } => {
                let clip = D2D_RECT_F {
                    left: origin_x + x,
                    top: origin_y + y,
                    right: origin_x + x + width,
                    bottom: origin_y + y + height,
                };
                // SAFETY: paired with PopAxisAlignedClip below.
                unsafe {
                    context.PushAxisAlignedClip(
                        &clip,
                        windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    );
                }
                clip_depth += 1;
            }
            DrawCommand::PopClip => {
                if clip_depth > 0 {
                    // SAFETY: paired with PushAxisAlignedClip above.
                    unsafe { context.PopAxisAlignedClip() };
                    clip_depth -= 1;
                }
            }
        }
    }
    for _ in 0..clip_depth {
        // SAFETY: balances the pushes left open by a failing script.
        unsafe { context.PopAxisAlignedClip() };
    }
}

fn solid_brush(
    context: &ID2D1DeviceContext,
    color: u32,
    alpha: f32,
) -> Option<windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush> {
    // SAFETY: creating a brush on the frame context.
    unsafe { context.CreateSolidColorBrush(&color_f(color, alpha), None) }.ok()
}

/// Legacy `EnsureBitmapCachesForCurrentDevice`: drops every cached bitmap
/// when the swap-chain device changed.
fn ensure_bitmap_caches_for_current_device(
    context: &ID2D1DeviceContext,
    text_shared: &Rc<RefCell<TextShared>>,
) {
    // SAFETY: plain COM getter on the frame context.
    let Ok(device) = (unsafe { context.GetDevice() }) else {
        return;
    };
    let mut text = text_shared.borrow_mut();
    let same = text.bitmap_device.as_ref().is_some_and(|stored| {
        windows::core::Interface::as_raw(stored) == windows::core::Interface::as_raw(&device)
    });
    if same {
        return;
    }
    text.bitmap_device = Some(device);
    text.images.clear();
    text.shell_icons.clear();
    text.shell_icon_failures.clear();
}

/// Legacy `BitmapFromHBitmap`: wraps the DIB pixels of a shell icon.
fn bitmap_from_hbitmap(
    context: &ID2D1DeviceContext,
    bitmap: HBITMAP,
) -> Option<ID2D1Bitmap1> {
    if bitmap.is_invalid() {
        return None;
    }
    let mut info = BITMAP::default();
    // SAFETY: `info` is a writable BITMAP buffer.
    let copied = unsafe {
        GetObjectW(
            HGDIOBJ(bitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut info as *mut BITMAP).cast()),
        )
    };
    if copied == 0 || info.bmBits.is_null() {
        return None;
    }
    let properties = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
        ..D2D1_BITMAP_PROPERTIES1::default()
    };
    // SAFETY: the DIB lives through the call; Direct2D copies the pixels.
    unsafe {
        context.CreateBitmap(
            D2D_SIZE_U {
                width: info.bmWidth as u32,
                height: info.bmHeight as u32,
            },
            Some(info.bmBits),
            info.bmWidthBytes as u32,
            &properties,
        )
    }
    .ok()
}

/// Legacy `DrainShellIconResults`.
fn drain_shell_icon_results(
    context: &ID2D1DeviceContext,
    text_shared: &Rc<RefCell<TextShared>>,
) {
    let loader = text_shared.borrow().shell_icon_loader.clone();
    let Some(loader) = loader else {
        return;
    };
    for result in loader.drain() {
        let bitmap = result.bitmap.and_then(|handle| {
            let bitmap = bitmap_from_hbitmap(context, handle);
            // SAFETY: the HBITMAP belongs to this loader and is consumed here.
            unsafe {
                let _ = DeleteObject(handle.into());
            }
            bitmap
        });
        let mut text = text_shared.borrow_mut();
        match bitmap {
            Some(bitmap) => {
                if text.shell_icons.len() >= 512 {
                    text.shell_icons.clear();
                }
                text.shell_icons.insert(result.path, bitmap);
            }
            None => {
                text.shell_icon_failures.insert(result.path);
            }
        }
    }
}

/// Legacy `LoadImageBitmap`: decodes one package image through WIC.
fn decode_wic_bitmap(context: &ID2D1DeviceContext, path: &str) -> Option<ID2D1Bitmap1> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: standard in-proc WIC factory activation.
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok()?;
    // SAFETY: COM calls on live WIC objects.
    unsafe {
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )
            .ok()?;
        context.CreateBitmapFromWicBitmap(&converter, None).ok()
    }
}

/// Cached WIC image lookup (legacy `LoadImageBitmap` cache, cap 128).
fn load_image_bitmap(
    context: &ID2D1DeviceContext,
    text_shared: &Rc<RefCell<TextShared>>,
    path: &str,
) -> Option<ID2D1Bitmap1> {
    if path.is_empty() {
        return None;
    }
    ensure_bitmap_caches_for_current_device(context, text_shared);
    if let Some(cached) = text_shared.borrow().images.get(path) {
        return Some(cached.clone());
    }
    let bitmap = decode_wic_bitmap(context, path)?;
    let mut text = text_shared.borrow_mut();
    if text.images.len() >= 128 {
        text.images.clear();
    }
    text.images.insert(path.to_owned(), bitmap.clone());
    Some(bitmap)
}

/// Legacy `DrawSimulatedPreviewIcon`: deterministic colored tile with the
/// first title letter, used by settings previews.
#[allow(clippy::too_many_arguments)]
fn draw_simulated_preview_icon(
    context: &ID2D1DeviceContext,
    text_shared: &Rc<RefCell<TextShared>>,
    identity: &str,
    title: &str,
    x: f32,
    y: f32,
    size: f32,
    alpha: f32,
    origin_x: f32,
    origin_y: f32,
) {
    const COLORS: [u32; 8] = [
        0x3B82F6, 0x8B5CF6, 0xEC4899, 0xF97316, 0x14B8A6, 0x22C55E, 0xEAB308, 0x6366F1,
    ];
    let mut hash = 2_166_136_261u32;
    for value in identity.encode_utf16() {
        hash ^= u32::from(value);
        hash = hash.wrapping_mul(16_777_619);
    }
    let background = COLORS[(hash as usize) % COLORS.len()];
    let alpha = alpha.clamp(0.0, 1.0);
    let rect = D2D_RECT_F {
        left: origin_x + x,
        top: origin_y + y,
        right: origin_x + x + size,
        bottom: origin_y + y + size,
    };
    let radius = (size * 0.22).max(3.0);
    let rounded = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    if let Some(brush) = solid_brush(context, background, alpha) {
        // SAFETY: drawing on the frame context with a live brush.
        unsafe { context.FillRoundedRectangle(&rounded, &brush) };
    }
    if let Some(brush) = solid_brush(context, 0xFFFFFF, (alpha * 0.42).clamp(0.0, 1.0)) {
        // SAFETY: drawing on the frame context with a live brush.
        unsafe {
            context.DrawRoundedRectangle(&rounded, &brush, (size / 24.0).max(1.0), None);
        }
    }
    let letter: String = title
        .chars()
        .find(|value| !matches!(value, ' ' | '\t' | '\r' | '\n'))
        .map(|value| value.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_owned());
    let Some(format) = text_format(
        text_shared,
        (size * 0.46).max(11.0),
        DWRITE_FONT_WEIGHT_BOLD,
        DWRITE_WORD_WRAPPING_NO_WRAP,
        true,
        true,
    ) else {
        return;
    };
    let Some(brush) = solid_brush(context, 0xFFFFFF, alpha) else {
        return;
    };
    let wide: Vec<u16> = letter.encode_utf16().collect();
    // SAFETY: drawing on the frame context with a live format and brush.
    unsafe {
        context.DrawText(
            &wide,
            &format,
            &rect,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

/// Draws the legacy red "WIDGET ERROR" placeholder.
pub(crate) fn draw_error_placeholder(
    context: &ID2D1DeviceContext,
    rect: RECT,
    message: &str,
    cell_width: i32,
    cell_height: i32,
    text_shared: &Rc<RefCell<TextShared>>,
) {
    let Some(brush) = solid_brush(context, 0xDB2626, 1.0) else {
        return;
    };
    let bounds = D2D_RECT_F {
        left: rect.left as f32,
        top: rect.top as f32,
        right: rect.right as f32,
        bottom: rect.bottom as f32,
    };
    // SAFETY: drawing on the frame context with a live brush.
    unsafe { context.FillRectangle(&bounds, &brush) };
    let size = (15.0 * calculate_widget_cell_scale(cell_width.max(4), cell_height.max(4))).max(9.0);
    let Some(format) = text_format(
        text_shared,
        size,
        DWRITE_FONT_WEIGHT_BOLD,
        DWRITE_WORD_WRAPPING_WRAP,
        false,
        false,
    ) else {
        return;
    };
    let mut text = String::from("WIDGET ERROR: ");
    if message.len() > 128 {
        text.push_str(&message[..128]);
        text.push_str("...");
    } else {
        text.push_str(message);
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let Some(text_brush) = solid_brush(context, 0xFFFFFF, 1.0) else {
        return;
    };
    let inner = D2D_RECT_F {
        left: rect.left as f32 + 8.0,
        top: rect.top as f32 + 8.0,
        right: rect.right as f32 - 8.0,
        bottom: rect.bottom as f32 - 8.0,
    };
    // SAFETY: drawing on the frame context with a live format.
    unsafe {
        context.DrawText(
            &wide,
            &format,
            &inner,
            &text_brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

/// Conversion helper for the renderer-facing theme.
pub(crate) fn engine_theme_from_renderer(theme: LuaWidgetTheme) -> EngineTheme {
    EngineTheme {
        bg: theme.bg as i32,
        border: theme.border as i32,
        alpha: theme.alpha,
        border_alpha: theme.border_alpha,
        gradient_end_a: theme.gradient_end_a,
        corner_radius: theme.corner_radius,
        content_theme: theme.content_theme,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_versions_orders_dotted_numbers() {
        assert_eq!(compare_versions("1.3.12.0", "1.3.12"), 0);
        assert_eq!(compare_versions("1.3.12.0", "1.4.0"), -1);
        assert_eq!(compare_versions("2.0", "1.9.9"), 1);
        assert_eq!(compare_versions("1.3.12.0", "1.3.10.5"), 1);
    }

    #[test]
    fn storage_parser_accepts_json_and_legacy_text() {
        let mut storage = HashMap::new();
        assert!(parse_storage_text(
            "{\"a\":\"1\",\"b\":\"x\"}",
            &mut storage
        ));
        assert_eq!(storage.get("a").map(String::as_str), Some("1"));
        assert_eq!(storage.get("b").map(String::as_str), Some("x"));

        let mut legacy = HashMap::new();
        assert!(parse_storage_text(
            "{\"k\":\"v\",\"k2\":\"v2\"}garbage",
            &mut legacy
        ));
        assert_eq!(legacy.get("k").map(String::as_str), Some("v"));
        assert_eq!(legacy.get("k2").map(String::as_str), Some("v2"));
    }

    #[test]
    fn storage_quota_enforces_limits() {
        let mut storage = HashMap::new();
        assert!(storage_write_within_quota(&storage, "w", "k", "v"));
        storage.insert("w.k".to_owned(), "v".to_owned());
        assert!(storage_write_within_quota(&storage, "w", "k2", "v2"));
        assert!(!storage_write_within_quota(
            &storage,
            "w",
            "k",
            &"x".repeat(MAX_STORAGE_VALUE_BYTES + 1)
        ));
        assert!(!storage_write_within_quota(&storage, "w", "", "v"));
    }

    #[test]
    fn editor_display_label_uses_setting_row_label() {
        let mut pending = Some("Search".to_owned());
        assert_eq!(editor_display_label(&mut pending, "##query"), "Search");
        assert!(pending.is_none());
        let mut pending = Some("Unused".to_owned());
        assert_eq!(editor_display_label(&mut pending, "Visible"), "Visible");
        assert!(pending.is_none());
    }

    #[test]
    fn imgui_api_collects_controls_and_replays_interactions() {
        let lua = Lua::new();
        let shared = Rc::new(RefCell::new(EngineShared::default()));
        let text = Rc::new(RefCell::new(TextShared::new()));
        let permissions = HashSet::from(["ui.input".to_owned()]);
        install_host_api(
            &lua,
            "w",
            false,
            &permissions,
            shared.clone(),
            text,
            HashMap::new(),
            "en-US".to_owned(),
        )
        .unwrap();
        lua.load(
            r###"
            function imguiRender()
                imgui.settingRow("Search")
                search = imgui.inputText("##q", search or "abc")
                imgui.separator()
                local clicked = imgui.button("Go")
                if clicked then clickedFlag = true end
                flag = imgui.checkbox("##flag", flag or false)
                color = imgui.colorEdit3("Color", color or 0x112233)
                value = imgui.sliderFloat("Amount", value or 0.5, 0.0, 1.0)
                count = imgui.sliderInt("Count", count or 2, 0, 10)
                choice = imgui.combo("Mode", choice or 1, {"A", "B"})
                picked = imgui.selectable("Row", true)
                imgui.beginDisabled(true)
                imgui.radio("Opt", false)
                imgui.endDisabled()
                imgui.collapsingHeader("Section")
            end
            "###,
        )
        .exec()
        .unwrap();
        let function: mlua::Function = lua.globals().get("imguiRender").unwrap();

        let run_once = |interaction: Option<LuaEditorInteraction>| {
            shared.borrow_mut().editor_run = Some(EditorUiRun {
                widget_id: "w".to_owned(),
                controls: Vec::new(),
                next_index: 0,
                pending: interaction,
                pending_used: false,
                pending_label: None,
                disabled_depth: 0,
                same_line: false,
            });
            function.call::<()>(()).unwrap();
            shared.borrow_mut().editor_run.take().unwrap()
        };

        let first = run_once(None);
        assert_eq!(first.controls.len(), 11);
        assert_eq!(first.controls[0].label, "Search");
        assert!(matches!(
            &first.controls[0].kind,
            LuaEditorControlKind::Input { text, .. } if text == "abc"
        ));
        assert!(matches!(first.controls[1].kind, LuaEditorControlKind::Separator));
        assert_eq!(first.controls[2].label, "Go");
        assert!(matches!(
            &first.controls[0].kind,
            LuaEditorControlKind::Input { .. }
        ));
        assert!(matches!(
            &first.controls[3].kind,
            LuaEditorControlKind::Checkbox { .. }
        ));
        assert!(matches!(
            &first.controls[4].kind,
            LuaEditorControlKind::Color { color: 0x11_2233, .. }
        ));
        assert!(matches!(
            &first.controls[8].kind,
            LuaEditorControlKind::Selectable { .. }
        ));
        assert!(first.controls[9].disabled);
        assert!(matches!(
            &first.controls[10].kind,
            LuaEditorControlKind::CollapsingHeader { open: false, .. }
        ));

        let second = run_once(Some(LuaEditorInteraction {
            index: 0,
            kind: LuaEditorInteractionKind::Text("xyz".to_owned()),
        }));
        assert!(matches!(
            &second.controls[0].kind,
            LuaEditorControlKind::Input { text, .. } if text == "xyz"
        ));

        let third = run_once(Some(LuaEditorInteraction {
            index: 2,
            kind: LuaEditorInteractionKind::Clicked,
        }));
        assert!(matches!(
            &third.controls[2].kind,
            LuaEditorControlKind::Button { .. }
        ));
        assert_eq!(lua.globals().get::<Value>("clickedFlag").unwrap(), Value::Boolean(true));

        let fourth = run_once(Some(LuaEditorInteraction {
            index: 10,
            kind: LuaEditorInteractionKind::Clicked,
        }));
        assert!(matches!(
            &fourth.controls[10].kind,
            LuaEditorControlKind::CollapsingHeader { open: true, .. }
        ));
    }

    #[test]
    fn removed_panel_effect_keys_are_rejected() {
        assert!(is_removed_panel_effect_setting_key("widget.shadowAlpha"));
        assert!(is_removed_panel_effect_setting_key("shadowBlur"));
        assert!(!is_removed_panel_effect_setting_key("alpha"));
    }
}
