//! Independent top status bar (floating capsule, MVP-0).
//!
//! The bar is a separate no-activate tool window rendered through DirectComposition
//! and Direct2D. Telemetry comes from `crate::telemetry`; all window/message
//! integration lives in `app/app_top_bar.rs`.

pub mod appbar;
pub mod audio;
pub mod backdrop;
pub mod calendar;
pub mod geometry;
pub mod ime;
pub mod island;
pub mod launcher;
pub mod layout;
pub mod menu;
pub mod network;
pub mod pinned;
pub mod settings;
pub mod tasks;
pub mod taskbar;
pub mod theme;
pub mod tray;
pub mod volume;
pub mod wallpaper;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionSurface, IDCompositionTarget, IDCompositionVisual2,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::core::PCWSTR;

use crate::telemetry::hub::TelemetryHub;
use crate::top_bar::appbar::AppBarRegistration;
use crate::top_bar::settings::TopBarSettings;
use crate::top_bar::taskbar::TaskbarLease;
use crate::top_bar::theme::ThemeTokens;

/// Fixed text formats the top bar uses at one scale. Rebuilt only when the
/// monitor DPI changes.
pub struct TopBarTextFormats {
    pub brand: IDWriteTextFormat,
    /// 11 px weak telemetry labels (CPU / MEM / NET).
    pub label: IDWriteTextFormat,
    /// 12 px strong tabular telemetry values.
    pub value: IDWriteTextFormat,
    /// 12 px SemiBold clock time.
    pub time: IDWriteTextFormat,
    /// 11 px secondary date.
    pub date: IDWriteTextFormat,
    pub title: IDWriteTextFormat,
    /// 12.5 px SemiBold single-line center weekday/date/time.
    pub center: IDWriteTextFormat,
    /// 12 px Segoe MDL2 Assets glyphs for system status icons.
    pub glyph: IDWriteTextFormat,
    /// 10 px SemiBold IME badge label (`中` / `EN`).
    pub ime_badge: IDWriteTextFormat,
    /// 16 px Segoe MDL2 Assets chevron glyph for the overflow expand button.
    pub expand: IDWriteTextFormat,
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_format(
    factory: &IDWriteFactory,
    family: &[u16],
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Option<IDWriteTextFormat> {
    let locale = wide_z("");
    // SAFETY: both strings are NUL-terminated and live for the call.
    let format = unsafe {
        factory
            .CreateTextFormat(
                PCWSTR(family.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                PCWSTR(locale.as_ptr()),
            )
            .ok()
    }?;
    // SAFETY: plain setter on a live text format.
    let _ = unsafe { format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP) };
    Some(format)
}

/// Text formats for the clock calendar flyout.
pub struct TopBarCalendarFormats {
    pub title: IDWriteTextFormat,
    pub weekday: IDWriteTextFormat,
    pub day: IDWriteTextFormat,
    pub day_today: IDWriteTextFormat,
}

impl TopBarCalendarFormats {
    pub fn create(factory: &IDWriteFactory, dpi: u32) -> Option<Self> {
        let scale = dpi.max(96) as f32 / 96.0;
        let family = wide_z("Segoe UI");
        Some(Self {
            title: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 13.5 * scale)?,
            weekday: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 9.5 * scale)?,
            day: create_format(factory, &family, DWRITE_FONT_WEIGHT_NORMAL, 11.5 * scale)?,
            day_today: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 11.5 * scale)?,
        })
    }
}

impl TopBarTextFormats {
    pub fn create(factory: &IDWriteFactory, dpi: u32) -> Option<Self> {
        let scale = dpi.max(96) as f32 / 96.0;
        let family = wide_z("Segoe UI");
        let glyph_family = wide_z("Segoe MDL2 Assets");
        Some(Self {
            brand: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 12.0 * scale)?,
            label: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 11.0 * scale)?,
            value: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 12.0 * scale)?,
            time: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 12.0 * scale)?,
            date: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 11.0 * scale)?,
            title: create_format(factory, &family, DWRITE_FONT_WEIGHT_NORMAL, 11.0 * scale)?,
            center: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 12.5 * scale)?,
            glyph: create_format(factory, &glyph_family, DWRITE_FONT_WEIGHT_NORMAL, 14.0 * scale)?,
            ime_badge: create_format(factory, &family, DWRITE_FONT_WEIGHT(600), 10.0 * scale)?,
            expand: create_format(factory, &glyph_family, DWRITE_FONT_WEIGHT_NORMAL, 16.0 * scale)?,
        })
    }
}

/// Mutable runtime state of the Shell Bar owned by `DesktopApp`.
pub struct TopBar {
    pub settings: TopBarSettings,
    pub hub: Option<TelemetryHub>,
    pub hwnd: HWND,
    pub target: Option<IDCompositionTarget>,
    pub visual: Option<IDCompositionVisual2>,
    pub surface: Option<IDCompositionSurface>,
    pub surface_width: u32,
    pub surface_height: u32,
    /// Screen-space bar rect negotiated with the AppBar manager.
    pub window_rect: RECT,
    /// Bar rect in client pixels (0,0,width,height).
    pub bar_client_rect: RECT,
    pub dpi: u32,
    pub visible: bool,
    pub hover_cell: Option<usize>,
    pub hover_target: Option<usize>,
    pub hover_progress: f32,
    pub hover_frame_token: u64,
    pub hover_last_frame_ms: f64,
    /// Last rendered value signature; avoids repainting when nothing changed.
    pub last_signature: String,
    pub light_theme: bool,
    pub tokens: ThemeTokens,
    pub formats: Option<TopBarTextFormats>,
    pub formats_dpi: u32,
    pub monitor_check_counter: u32,
    pub render_error_logged: bool,
    pub appbar_warning_logged: bool,
    /// Interactive brand/launcher hit rect in client pixels.
    pub brand_rect: RECT,
    /// Client-pixel hit rects for the telemetry cells from the last layout.
    pub cell_rects: Vec<RECT>,
    /// AppBar registration and reserved work area.
    pub appbar: Option<AppBarRegistration>,
    /// Native taskbar auto-hide lease (takeover mode).
    pub taskbar_lease: TaskbarLease,
    /// True while hidden because a fullscreen app covers the bar monitor.
    pub fullscreen_hidden: bool,
    /// True while the emergency hotkey hid the bar and restored taskbar.
    pub emergency_hidden: bool,
    pub hotkey_registered: bool,
    /// Last fullscreen state signature to avoid redundant show/hide calls.
    pub last_fullscreen_check_ms: u64,
    /// Reentrancy guard for `SHAppBarMessage` callbacks arriving synchronously.
    pub reposition_in_progress: bool,
    /// Windows composition backdrop blur helper behind the bar surface.
    pub(crate) backdrop: crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor,
    pub backdrop_available: bool,
    /// Cached wallpaper top-strip brightness decision for `auto` theme mode.
    pub wallpaper_light: Option<bool>,
    pub wallpaper_luma: Option<f32>,
    /// 0..1 wallpaper busyness score driving the readability scrim.
    pub wallpaper_busy: f32,
    pub last_wallpaper_probe: Option<Instant>,
    /// Last light/dark polarity applied to DWM window attributes.
    pub last_material_light: Option<bool>,
    /// Last material polarity applied to popup/flyout windows.
    pub last_popup_material_light: Option<bool>,
    /// Last foreground window seen by the popup dismissal monitor.
    pub last_foreground_hwnd: HWND,
    /// Guards while a native popup menu is open from the launcher/tray panel.
    pub launcher_menu_open: bool,
    pub tray_menu_open: bool,
    /// Clock calendar flyout popup window and its composition resources.
    pub calendar_hwnd: HWND,
    pub calendar_visible: bool,
    pub calendar_rect: RECT,
    pub calendar_target: Option<IDCompositionTarget>,
    pub calendar_visual: Option<IDCompositionVisual2>,
    pub calendar_surface: Option<IDCompositionSurface>,
    pub calendar_surface_width: u32,
    pub calendar_surface_height: u32,
    pub calendar_dpi: u32,
    pub calendar_year: i32,
    pub calendar_month: u32,
    pub calendar_formats: Option<TopBarCalendarFormats>,
    pub(crate) calendar_backdrop: crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor,
    pub calendar_lbutton_was_down: bool,
    /// Pinned taskbar shortcuts with cached D2D icons.
    pub pinned_apps: Vec<crate::top_bar::pinned::PinnedApp>,
    /// Client-pixel hit rects for the app strip from the last layout.
    pub app_rects: Vec<RECT>,
    /// Running window groups (active group first) and cached icons by exe path.
    pub task_groups: Vec<crate::top_bar::tasks::TaskGroup>,
    pub task_icons: HashMap<String, Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap>>,
    pub last_task_signature: String,
    pub task_poll_counter: u32,
    /// Tray items (Win11 overflow island) and dropdown panel state.
    pub tray_items: Vec<crate::top_bar::tray::TrayItem>,
    pub tray_last_refresh_ms: u64,
    pub tray_hwnd: HWND,
    pub tray_visible: bool,
    pub tray_rect: RECT,
    pub tray_target: Option<IDCompositionTarget>,
    pub tray_visual: Option<IDCompositionVisual2>,
    pub tray_surface: Option<IDCompositionSurface>,
    pub tray_surface_width: u32,
    pub tray_surface_height: u32,
    pub tray_dpi: u32,
    pub tray_hover: Option<usize>,
    pub(crate) tray_backdrop: crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor,
    pub tray_lbutton_was_down: bool,
    /// Native tooltip window and last hovered tile.
    pub tray_tooltip_hwnd: HWND,
    pub tray_tooltip_registered: bool,
    pub tray_tooltip_tile: Option<usize>,
    /// Network (Wi-Fi) dropdown popup window and state.
    pub network_hwnd: HWND,
    pub network_visible: bool,
    pub network_rect: RECT,
    pub network_target: Option<IDCompositionTarget>,
    pub network_visual: Option<IDCompositionVisual2>,
    pub network_surface: Option<IDCompositionSurface>,
    pub network_surface_width: u32,
    pub network_surface_height: u32,
    pub network_dpi: u32,
    pub network_hover: Option<crate::top_bar::network::NetworkHover>,
    pub(crate) network_backdrop: crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor,
    pub network_lbutton_was_down: bool,
    pub network_snapshot: crate::top_bar::network::NetworkSnapshot,
    pub network_last_refresh_ms: u64,
    pub network_rescan_at_ms: u64,
    pub network_scanning: bool,
    pub network_password_mode: bool,
    pub network_password_ssid: String,
    pub network_password_auth: i32,
    pub network_password_cipher: i32,
    pub network_password_text: String,
    pub network_message: String,
    pub network_pending_ssid: String,
    pub network_connect_until_ms: u64,
    pub network_poll_counter: u32,
    /// Lightweight launcher & search popup.
    pub launcher_hwnd: HWND,
    pub launcher_visible: bool,
    pub launcher_rect: RECT,
    pub launcher_target: Option<IDCompositionTarget>,
    pub launcher_visual: Option<IDCompositionVisual2>,
    pub launcher_surface: Option<IDCompositionSurface>,
    pub launcher_surface_width: u32,
    pub launcher_surface_height: u32,
    pub launcher_dpi: u32,
    pub(crate) launcher_backdrop: crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor,
    pub launcher_lbutton_was_down: bool,
    pub launcher_query: String,
    pub launcher_entries: Vec<crate::top_bar::launcher::LauncherEntry>,
    pub launcher_results: Vec<usize>,
    pub launcher_selected: usize,
    pub launcher_scroll: usize,
    pub launcher_recent: Vec<String>,
    pub launcher_icons: HashMap<String, Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap>>,
    /// True once the user navigated with the keyboard (shows footer hints).
    pub launcher_keyboard_hint: bool,
    /// Persisted launch counts keyed by LauncherEntry::icon_key().
    pub launcher_usage: HashMap<String, u32>,
    /// Dynamic center island state (hidden by default).
    pub island: crate::top_bar::island::DynamicIslandState,
    /// Last observed media track key so track changes trigger the island once.
    pub last_media_key: String,
    /// Volume flyout popup window and its composition resources.
    pub volume_hwnd: HWND,
    pub volume_visible: bool,
    pub volume_rect: RECT,
    pub volume_target: Option<IDCompositionTarget>,
    pub volume_visual: Option<IDCompositionVisual2>,
    pub volume_surface: Option<IDCompositionSurface>,
    pub volume_surface_width: u32,
    pub volume_surface_height: u32,
    pub volume_dpi: u32,
    pub volume_dragging: bool,
    pub volume_display: crate::telemetry::providers::volume::VolumeSample,
    /// Active render endpoints shown in the volume flyout.
    pub volume_devices: Vec<crate::top_bar::audio::AudioOutputDevice>,
    pub volume_default_id: String,
    /// Tick count until which UI-driven volume changes override the polled snapshot.
    pub volume_ui_until_ms: u64,
    pub(crate) volume_backdrop: crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor,
    pub volume_lbutton_was_down: bool,
}

impl Default for TopBar {
    fn default() -> Self {
        Self {
            settings: TopBarSettings::default(),
            hub: None,
            hwnd: HWND::default(),
            target: None,
            visual: None,
            surface: None,
            surface_width: 0,
            surface_height: 0,
            window_rect: RECT::default(),
            bar_client_rect: RECT::default(),
            dpi: 96,
            visible: false,
            hover_cell: None,
            hover_target: None,
            hover_progress: 0.0,
            hover_frame_token: 0,
            hover_last_frame_ms: 0.0,
            last_signature: String::new(),
            light_theme: true,
            tokens: ThemeTokens::light(),
            formats: None,
            formats_dpi: 0,
            monitor_check_counter: 0,
            render_error_logged: false,
            appbar_warning_logged: false,
            brand_rect: RECT::default(),
            cell_rects: Vec::new(),
            appbar: None,
            taskbar_lease: TaskbarLease::default(),
            fullscreen_hidden: false,
            emergency_hidden: false,
            hotkey_registered: false,
            last_fullscreen_check_ms: 0,
            reposition_in_progress: false,
            backdrop: crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new(),
            backdrop_available: false,
            wallpaper_light: None,
            wallpaper_luma: None,
            wallpaper_busy: 0.0,
            last_wallpaper_probe: None,
            last_material_light: None,
            last_popup_material_light: None,
            last_foreground_hwnd: HWND::default(),
            launcher_menu_open: false,
            tray_menu_open: false,
            calendar_hwnd: HWND::default(),
            calendar_visible: false,
            calendar_rect: RECT::default(),
            calendar_target: None,
            calendar_visual: None,
            calendar_surface: None,
            calendar_surface_width: 0,
            calendar_surface_height: 0,
            calendar_dpi: 0,
            calendar_year: 2026,
            calendar_month: 1,
            calendar_formats: None,
            calendar_backdrop:
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new(),
            calendar_lbutton_was_down: false,
            pinned_apps: Vec::new(),
            app_rects: Vec::new(),
            task_groups: Vec::new(),
            task_icons: HashMap::new(),
            last_task_signature: String::new(),
            task_poll_counter: 0,
            tray_items: Vec::new(),
            tray_last_refresh_ms: 0,
            tray_hwnd: HWND::default(),
            tray_visible: false,
            tray_rect: RECT::default(),
            tray_target: None,
            tray_visual: None,
            tray_surface: None,
            tray_surface_width: 0,
            tray_surface_height: 0,
            tray_dpi: 0,
            tray_hover: None,
            tray_backdrop:
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new(),
            tray_lbutton_was_down: false,
            tray_tooltip_hwnd: HWND::default(),
            tray_tooltip_registered: false,
            tray_tooltip_tile: None,
            network_hwnd: HWND::default(),
            network_visible: false,
            network_rect: RECT::default(),
            network_target: None,
            network_visual: None,
            network_surface: None,
            network_surface_width: 0,
            network_surface_height: 0,
            network_dpi: 0,
            network_hover: None,
            network_backdrop:
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new(),
            network_lbutton_was_down: false,
            network_snapshot: Default::default(),
            network_last_refresh_ms: 0,
            network_rescan_at_ms: 0,
            network_scanning: false,
            network_password_mode: false,
            network_password_ssid: String::new(),
            network_password_auth: 0,
            network_password_cipher: 0,
            network_password_text: String::new(),
            network_message: String::new(),
            network_pending_ssid: String::new(),
            network_connect_until_ms: 0,
            network_poll_counter: 0,
            launcher_hwnd: HWND::default(),
            launcher_visible: false,
            launcher_rect: RECT::default(),
            launcher_target: None,
            launcher_visual: None,
            launcher_surface: None,
            launcher_surface_width: 0,
            launcher_surface_height: 0,
            launcher_dpi: 0,
            launcher_backdrop:
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new(),
            launcher_lbutton_was_down: false,
            launcher_query: String::new(),
            launcher_entries: Vec::new(),
            launcher_results: Vec::new(),
            launcher_selected: 0,
            launcher_scroll: 0,
            launcher_recent: Vec::new(),
            launcher_icons: HashMap::new(),
            launcher_keyboard_hint: false,
            launcher_usage: HashMap::new(),
            island: crate::top_bar::island::DynamicIslandState::default(),
            last_media_key: String::new(),
            volume_hwnd: HWND::default(),
            volume_visible: false,
            volume_rect: RECT::default(),
            volume_target: None,
            volume_visual: None,
            volume_surface: None,
            volume_surface_width: 0,
            volume_surface_height: 0,
            volume_dpi: 0,
            volume_dragging: false,
            volume_display: Default::default(),
            volume_devices: Vec::new(),
            volume_default_id: String::new(),
            volume_ui_until_ms: 0,
            volume_backdrop:
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new(),
            volume_lbutton_was_down: false,
        }
    }
}

impl TopBar {
    pub fn load() -> Self {
        let mut bar = Self {
            settings: TopBarSettings::load(),
            ..Self::default()
        };
        let state_path =
            crate::data_paths::get_data_file_path(crate::top_bar::launcher::LAUNCHER_STATE_FILE_NAME);
        let (usage, recent) =
            crate::top_bar::launcher::load_launcher_state(&state_path);
        bar.launcher_usage = usage;
        bar.launcher_recent = recent;
        bar
    }

    /// Material tokens for popup/flyout windows. Always uses the more opaque
    /// `popup_*` surface; when the user locks "Dark 磨砂" for popups it uses
    /// the full dark token set regardless of the bar theme.
    pub fn popup_tokens(&self) -> ThemeTokens {
        if self.settings.popup_dark_material {
            ThemeTokens::dark()
        } else {
            self.tokens
        }
    }
}

/// Creates the callback providers use to wake the UI thread. HWND is not
/// `Send`, so only its raw handle value is captured.
pub fn notify_callback(hwnd: HWND, message: u32) -> Arc<dyn Fn() + Send + Sync> {
    let raw = hwnd.0 as isize;
    Arc::new(move || {
        if raw == 0 {
            return;
        }
        let target = HWND(raw as *mut core::ffi::c_void);
        // SAFETY: best-effort coalesced wake-up posted to a live window owned
        // by the UI thread; failure is ignored.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(target),
                message,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
    })
}

/// Helper used by the renderer to build a D2D color from a token.
pub fn color(token: [f32; 4], alpha_scale: f32) -> windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
    windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
        r: token[0],
        g: token[1],
        b: token[2],
        a: (token[3] * alpha_scale).clamp(0.0, 1.0),
    }
}

// Keep the imported brush/context traits referenced for future renderer
// helpers without dead_code noise.
#[allow(dead_code)]
fn _type_anchors(
    _context: &ID2D1DeviceContext,
    _render_target: &ID2D1RenderTarget,
    _brush: &ID2D1SolidColorBrush,
) {
    let _ = DWRITE_FONT_WEIGHT_NORMAL;
}
