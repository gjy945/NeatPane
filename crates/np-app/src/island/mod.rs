//! Standalone floating Dynamic Island.
//!
//! Replaces the legacy replacement top bar entirely. The island is a
//! click-through, never-activating, topmost tool window anchored to the top
//! center of the active monitor. Windows' native taskbar is never hidden,
//! auto-hidden, or reserved. State machine / queue / spring physics live in
//! [`model`]; window integration lives in `app/app_island.rs`.

pub mod backdrop;
pub mod dock;
pub mod expression;
pub mod face;
pub mod frame_clock;
pub mod game_mode;
pub mod geometry;
pub mod material;
pub mod media;
pub mod model;
pub mod motion;
pub mod settings;
pub mod slots;
pub mod spectrum;
pub mod theme;
pub mod typography;
pub mod wallpaper;
pub mod weather;
pub mod widgets;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use self::frame_clock::FrameClock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionSurface, IDCompositionTarget, IDCompositionVisual2,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteRenderingParams, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::System::SystemInformation::GetTickCount64;

use crate::telemetry::hub::TelemetryHub;

use self::dock::DockEdge;
use self::geometry::MonitorRect;
use self::media::MediaGate;
use self::model::{BaseSession, CollapseReason, IslandModel};
use self::settings::IslandSettings;
use self::theme::ThemeTokens;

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

/// Text formats for the island at one monitor DPI. Numeric layouts apply the
/// OpenType `tnum` (tabular figures) feature explicitly so countdowns,
/// percentages and rates never jitter.
pub(crate) struct IslandTextFormats {
    pub title: IDWriteTextFormat,
    pub title_large: IDWriteTextFormat,
    pub detail: IDWriteTextFormat,
    pub glyph: IDWriteTextFormat,
    pub value: IDWriteTextFormat,
    pub action: IDWriteTextFormat,
    /// Symmetric grayscale rendering parameters (gamma 1.8, natural symmetric
    /// outlines) keep small white text crisp on translucent glass without
    /// ClearType color fringes.
    pub rendering_params: Option<IDWriteRenderingParams>,
}

impl IslandTextFormats {
    pub fn create(factory: &IDWriteFactory, dpi: u32) -> Option<Self> {
        use self::typography::{
            resolve_font_family, ACTION_SIZE_DIP, DETAIL_SIZE_DIP, DISPLAY_FONT_FAMILIES,
            GLYPH_FONT_FAMILIES, GLYPH_SIZE_DIP, TITLE_LARGE_SIZE_DIP, TITLE_SIZE_DIP,
            UI_FONT_FAMILIES, VALUE_SIZE_DIP,
        };
        let scale = dpi.max(96) as f32 / 96.0;
        let display_family = wide_z(resolve_font_family(factory, DISPLAY_FONT_FAMILIES));
        let ui_family = wide_z(resolve_font_family(factory, UI_FONT_FAMILIES));
        let glyph_family = wide_z(resolve_font_family(factory, GLYPH_FONT_FAMILIES));
        // SAFETY: COM call on a live factory; failure simply keeps defaults.
        let rendering_params = unsafe {
            factory
                .CreateCustomRenderingParams(
                    1.8,
                    0.0,
                    0.0,
                    DWRITE_PIXEL_GEOMETRY_FLAT,
                    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                )
                .ok()
        };
        Some(Self {
            title: create_format(
                factory,
                &display_family,
                DWRITE_FONT_WEIGHT(600),
                TITLE_SIZE_DIP * scale,
            )?,
            title_large: create_format(
                factory,
                &display_family,
                DWRITE_FONT_WEIGHT(600),
                TITLE_LARGE_SIZE_DIP * scale,
            )?,
            detail: create_format(
                factory,
                &ui_family,
                DWRITE_FONT_WEIGHT_NORMAL,
                DETAIL_SIZE_DIP * scale,
            )?,
            glyph: create_format(
                factory,
                &glyph_family,
                DWRITE_FONT_WEIGHT_NORMAL,
                GLYPH_SIZE_DIP * scale,
            )?,
            value: create_format(
                factory,
                &ui_family,
                DWRITE_FONT_WEIGHT(600),
                VALUE_SIZE_DIP * scale,
            )?,
            action: create_format(
                factory,
                &ui_family,
                DWRITE_FONT_WEIGHT(600),
                ACTION_SIZE_DIP * scale,
            )?,
            rendering_params,
        })
    }
}

/// Lightweight frame-timing diagnostics for the island. Always updated (a
/// handful of integer ops per frame); read by tests and debug log summaries.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct IslandFrameMetrics {
    /// CPU draw time of the D2D surface (BeginDraw..EndDraw).
    pub draw_ms: f32,
    /// Backdrop sync + DComp commit time.
    pub present_ms: f32,
    /// now_ms - last completed frame timestamp.
    pub frame_gap_ms: u64,
    /// Click/event expand request -> first completed expanded frame.
    pub expand_first_frame_ms: f32,
    /// Tick signature changes that forced a repaint.
    pub signature_rebuilds: u64,
    /// GDI `SetWindowRgn` calls on the island host window.
    pub region_rebuilds: u64,
    /// Backdrop helper `SetWindowPos` calls.
    pub backdrop_placement_syncs: u64,
    /// Backdrop panels updated without recreating the SpriteVisual.
    pub backdrop_panel_reuses: u64,
    pub frames: u64,
    pub last_present_ms: u64,
    pub last_timer_interval_ms: u32,
    pub max_frame_gap_ms: u64,
    pub max_draw_ms: f32,
    pub max_present_ms: f32,
    /// Measured hover debounce elapsed when the hover pose engaged (ms).
    pub hover_enter_delay_ms: u32,
    /// Effective eye-slot press compression scale (1.0 resting).
    pub press_scale: f32,
    /// Number of focus/lock/cancel pointer-clears.
    pub focus_clears: u64,
    /// Frames where every shell/eye spring was settled.
    pub spring_settled_frames: u64,
    /// Expression state transitions observed by the signature.
    pub expression_transitions: u64,
    /// Largest parametric delta across the latest expression switch.
    pub crossfade_max_delta: f32,
    /// True when the composition blur backdrop fell back to opaque glass.
    pub compositor_fallback_active: bool,
}

/// Interaction diagnostics (media chain + right-click / collapse arbitration),
/// readable by tests and debug log summaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct IslandInteractionDiag {
    pub media_poll_ticks: u64,
    pub media_smtc_valid: bool,
    pub media_smtc_playing: bool,
    pub media_last_decision: &'static str,
    pub media_last_block: &'static str,
    pub media_promotions: u64,
    pub media_re_promotions: u64,
    pub media_toggle_guard_blocks: u64,
    pub media_last_toggle_ms: u64,
    pub media_base_session: Option<BaseSession>,
    pub media_resident_until_ms: u64,
    pub right_click_action: &'static str,
    pub collapse_reason: Option<CollapseReason>,
    pub collapse_guard_until_ms: u64,
    pub collapse_landed_expanded: bool,
    pub collapse_landed_phase: &'static str,
}

impl IslandInteractionDiag {
    /// Lightweight single-line snapshot for logs and tests.
    pub(crate) fn summary(&self) -> String {
        format!(
            "media_polls={} smtc_valid={} smtc_playing={} media_decision={} media_block={} promotions={} re_promotions={} toggle_guard_blocks={} last_toggle_ms={} base_session={:?} resident_until_ms={} | right_click={} collapse_reason={:?} guard_until_ms={} landed_expanded={} landed_phase={}",
            self.media_poll_ticks,
            self.media_smtc_valid,
            self.media_smtc_playing,
            self.media_last_decision,
            self.media_last_block,
            self.media_promotions,
            self.media_re_promotions,
            self.media_toggle_guard_blocks,
            self.media_last_toggle_ms,
            self.media_base_session,
            self.media_resident_until_ms,
            self.right_click_action,
            self.collapse_reason,
            self.collapse_guard_until_ms,
            self.collapse_landed_expanded,
            self.collapse_landed_phase,
        )
    }
}

impl IslandHost {
    /// Marks the start of an expand/collapse request for first-frame timing.
    pub(crate) fn note_expand_request(&mut self) {
        if self.expand_requested_at.is_none() {
            self.expand_requested_at = Some(Instant::now());
        }
    }
}

/// Mutable runtime state of the standalone island owned by `DesktopApp`.
pub(crate) struct IslandHost {
    pub settings: IslandSettings,
    pub hub: Option<TelemetryHub>,
    pub hwnd: HWND,
    pub target: Option<IDCompositionTarget>,
    pub visual: Option<IDCompositionVisual2>,
    pub surface: Option<IDCompositionSurface>,
    pub surface_width: u32,
    pub surface_height: u32,
    pub monitor: Option<MonitorRect>,
    pub window_rect: RECT,
    pub dpi: u32,
    pub tokens: ThemeTokens,
    pub formats: Option<IslandTextFormats>,
    pub formats_dpi: u32,
    pub model: IslandModel,
    pub backdrop: crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor,
    pub backdrop_available: bool,
    pub visible: bool,
    pub fullscreen_hidden: bool,
    pub hovered: bool,
    pub hover_action: Option<usize>,
    /// Timestamp when the cursor first entered the Idle hover zone; hover
    /// greeting/set_idle_hover activates after EXPRESSION_HOVER_ENTER_MS.
    pub hover_enter_ms: u64,
    /// Last user interaction timestamp driving Idle standby downgrade
    /// (0..15 s Active -> 15..60 s Drift -> >=60 s Drowsy).
    pub last_interaction_ms: u64,
    /// Action button rects in client physical pixels, in button order.
    pub action_rects: Vec<RECT>,
    /// Currently interactive rects in client physical pixels (empty = full
    /// click-through).
    pub hit_rects: Vec<RECT>,
    pub last_foreground_hwnd: HWND,
    pub foreground_at_expand: HWND,
    pub last_peek_ms: u64,
    pub last_warning_ms: u64,
    /// Edge-drag state. `drag_pending` is a press that has not yet exceeded
    /// the 4-6 px threshold (so it still resolves as a normal click);
    /// `drag_active` means the capsule is sliding along a docked edge.
    pub drag_pending: bool,
    pub drag_active: bool,
    /// Last globally polled left-button state while game mode is active.
    /// Games can hold mouse capture or suppress legacy mouse messages for the
    /// overlay, so the island drives edge drags from cursor/key polling there.
    pub game_pointer_down: bool,
    /// True while the current press only woke a hidden strip; its release is
    /// consumed as the wake gesture instead of triggering an event click.
    pub hidden_wake_click: bool,
    /// Pointer is hovering the hidden strip (visual <= 0.5 DIP feedback only;
    /// may also wake when `hiddenHoverWake` is enabled).
    pub hidden_strip_hover: bool,
    pub drag_start_cursor: POINT,
    pub drag_start_window: RECT,
    /// Docked offset at the moment the drag began; movement is applied as a
    /// delta so a straight outward drag (to hide) never drifts horizontally
    /// and the capsule stays centered.
    pub drag_start_offset: f32,
    /// Dock edge at the moment the active drag began; outward-fold only stays
    /// armed while the drag has not crossed to another edge.
    pub drag_start_edge: DockEdge,
    /// Becomes true after the pointer has been seen outside the hidden strip;
    /// prevents an immediate hover-wake while releasing an outward drag.
    pub hidden_hover_armed: bool,
    /// Last time the pinned expanded card had the pointer outside it.
    pub expanded_away_since_ms: u64,
    pub spectrum: Option<crate::island::spectrum::SpectrumTap>,
    /// Pure media promotion/debounce/dismissal gate (playing, keys, guard).
    pub media: MediaGate,
    /// Interaction diagnostics (media chain / right-click / collapse).
    pub diag: IslandInteractionDiag,
    pub last_clipboard_seq: u32,
    pub last_clipboard_text: String,
    pub last_screenshot_mtime: Option<std::time::SystemTime>,
    pub screenshot_dir: Option<PathBuf>,
    pub screenshot_name: String,
    pub last_media_keys: [bool; 4],
    pub last_snip_hotkey: bool,
    pub lbutton_was_down: bool,
    pub last_tick_ms: u64,
    pub last_render_ms: u64,
    pub last_signature: String,
    pub render_error_logged: bool,
    pub wallpaper_light: Option<bool>,
    pub wallpaper_busy: f32,
    pub last_wallpaper_probe: Option<Instant>,
    pub last_light_theme_poll_ms: u64,
    pub last_secondary_poll_ms: u64,
    /// Latest Windows taskbar weather snapshot shown in the idle capsule.
    pub weather: Option<crate::island::weather::IslandWeather>,
    pub last_weather_poll_ms: u64,
    /// Smooth 0..1 blend from live-blur glass base to opaque fallback; avoids
    /// a brightness step when blur availability or low-power changes.
    pub shell_fallback_mix: f32,
    pub timer_interval_ms: u32,
    /// Last visible island body rectangles applied to the host window region.
    pub input_region_main: RECT,
    pub input_region_second: RECT,
    /// Last region rectangle / corner actually applied via SetWindowRgn.
    pub applied_region_rect: RECT,
    pub applied_region_corner: i32,
    /// Frame diagnostics (see `IslandFrameMetrics`).
    pub frame_metrics: IslandFrameMetrics,
    /// Instant of an expand request awaiting its first completed frame.
    pub expand_requested_at: Option<Instant>,
    /// Throttle for snapshotting telemetry media on every tick.
    pub last_media_poll_ms: u64,
    /// Per-monitor VBlank pacer for high-rate animation frames.
    pub frame_clock: FrameClock,
    /// Whether the island last requested high-rate VBlank frames.
    pub frame_clock_active: bool,
    /// Timestamp when the VBlank frame request was armed.
    pub frame_clock_armed_ms: u64,
    /// Timestamp of the last consumed VBlank frame message.
    pub last_frame_message_ms: u64,
    /// Last persisted notification-history revision.
    pub history_revision_saved: u64,
    /// Idle left/right compact widget views resolved for the current tick.
    pub compact_widgets: crate::island::widgets::CompactWidgets,
    pub last_compact_widget_poll_ms: u64,
    /// True while a foreground game is detected and game mode is enabled.
    pub game_mode_active: bool,
    /// Resolved CPU/GPU/memory/FPS HUD values shown in game mode.
    pub game_hud: crate::island::widgets::GameHudView,
    pub last_game_hud_poll_ms: u64,
    pub spring: IslandSpringsShim,
}

/// Keeps the spring snapshot accessible without duplicating fields.
#[derive(Default)]
pub struct IslandSpringsShim {
    pub last_main_rect: RECT,
    pub last_second_rect: RECT,
}

impl Default for IslandHost {
    fn default() -> Self {
        Self {
            settings: IslandSettings::default(),
            hub: None,
            hwnd: HWND::default(),
            target: None,
            visual: None,
            surface: None,
            surface_width: 0,
            surface_height: 0,
            monitor: None,
            window_rect: RECT::default(),
            dpi: 96,
            tokens: ThemeTokens::light(),
            formats: None,
            formats_dpi: 0,
            model: IslandModel::default(),
            backdrop: crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new(),
            backdrop_available: false,
            visible: false,
            fullscreen_hidden: false,
            hovered: false,
            hover_action: None,
            hover_enter_ms: 0,
            last_interaction_ms: 0,
            action_rects: Vec::new(),
            hit_rects: Vec::new(),
            last_foreground_hwnd: HWND::default(),
            foreground_at_expand: HWND::default(),
            last_peek_ms: 0,
            last_warning_ms: 0,
            drag_pending: false,
            drag_active: false,
            game_pointer_down: false,
            hidden_wake_click: false,
            hidden_strip_hover: false,
            drag_start_cursor: POINT::default(),
            drag_start_window: RECT::default(),
            drag_start_offset: 0.5,
            drag_start_edge: DockEdge::Top,
            hidden_hover_armed: false,
            expanded_away_since_ms: 0,
            spectrum: None,
            media: MediaGate::default(),
            diag: IslandInteractionDiag::default(),
            last_clipboard_seq: 0,
            last_clipboard_text: String::new(),
            last_screenshot_mtime: None,
            screenshot_dir: None,
            screenshot_name: String::new(),
            last_media_keys: [false; 4],
            last_snip_hotkey: false,
            lbutton_was_down: false,
            last_tick_ms: 0,
            last_render_ms: 0,
            last_signature: String::new(),
            render_error_logged: false,
            wallpaper_light: None,
            wallpaper_busy: 0.0,
            last_wallpaper_probe: None,
            last_light_theme_poll_ms: 0,
            last_secondary_poll_ms: 0,
            weather: None,
            last_weather_poll_ms: 0,
            shell_fallback_mix: 1.0,
            timer_interval_ms: 0,
            input_region_main: RECT::default(),
            input_region_second: RECT::default(),
            applied_region_rect: RECT::default(),
            applied_region_corner: 0,
            frame_metrics: IslandFrameMetrics::default(),
            expand_requested_at: None,
            last_media_poll_ms: 0,
            frame_clock: FrameClock::default(),
            frame_clock_active: false,
            frame_clock_armed_ms: 0,
            last_frame_message_ms: 0,
            history_revision_saved: 0,
            compact_widgets: crate::island::widgets::CompactWidgets::default(),
            last_compact_widget_poll_ms: 0,
            game_mode_active: false,
            game_hud: crate::island::widgets::resolve_game_hud(
                &crate::island::widgets::CompactWidgetInputs::default(),
            ),
            last_game_hud_poll_ms: 0,
            spring: IslandSpringsShim::default(),
        }
    }
}

impl IslandHost {
    pub fn now_ms() -> u64 {
        // QPC keeps animation timestamps free of the 15.6 ms `GetTickCount64`
        // tick quantisation; the shared helper falls back to tick count only
        // if the performance counter is unavailable.
        let milliseconds = crate::dock_launch_animation::monotonic_time_milliseconds();
        if milliseconds.is_finite() && milliseconds >= 0.0 {
            milliseconds.floor() as u64
        } else {
            // SAFETY: monotonic tick query with no pointer arguments.
            unsafe { GetTickCount64() }
        }
    }

    pub fn model_mut(&mut self) -> &mut IslandModel {
        &mut self.model
    }
}

/// One-time cleanup for the removed replacement top bar: if a previous
/// process crashed while holding the legacy "takeover" taskbar auto-hide
/// lease, restore the captured original auto-hide value. The new island never
/// creates such a lease and never touches the native taskbar.
pub(crate) fn restore_legacy_taskbar_lease_once() {
    let path = crate::data_paths::get_data_file_path("NeatPane.topbar-recovery.json");
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return;
    };
    let original = serde_json::from_str::<serde_json::Value>(&contents)
        .ok()
        .and_then(|value| {
            value
                .get("taskbarAutoHide")
                .and_then(serde_json::Value::as_bool)
        });
    let Some(original) = original else {
        return;
    };
    if crate::dock_settings::set_system_taskbar_auto_hide_enabled(original) {
        let _ = std::fs::remove_file(&path);
        crate::utils::write_diagnostic_log_entry(
            &format!("Legacy top bar taskbar lease restored: auto-hide={original}"),
            crate::utils::DiagnosticLogLevel::Info,
        );
    } else {
        crate::utils::write_diagnostic_log_entry(
            "Legacy top bar taskbar lease restore failed; marker kept",
            crate::utils::DiagnosticLogLevel::Warning,
        );
    }
}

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

/// Builds a D2D color from an RGBA token with an extra alpha scale.
pub fn color(token: [f32; 4], alpha_scale: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: token[0],
        g: token[1],
        b: token[2],
        a: (token[3] * alpha_scale).clamp(0.0, 1.0),
    }
}
