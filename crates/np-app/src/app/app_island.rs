//! DesktopApp integration for the standalone floating Dynamic Island.
//!
//! Replaces the legacy replacement top bar. There is no AppBar registration,
//! no taskbar lease, no launcher/search/overflow popup and no Windows taskbar
//! takeover: the island is only a click-through, never-activating top-center
//! tool window.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime};

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{
    GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Brush, ID2D1Geometry, ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RenderTarget,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_PARAGRAPH_ALIGNMENT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_RANGE,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateRectRgn, CreateRoundRectRgn, DeleteObject, EndPaint,
    GetMonitorInfoW, InvalidateRect, MonitorFromWindow, ScreenToClient, SetWindowRgn, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_LBUTTON, VK_LWIN, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE,
    VK_MEDIA_PREV_TRACK, VK_S, VK_SHIFT, VK_VOLUME_MUTE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClassNameW, GetClientRect, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, IsZoomed, KillTimer, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWLP_USERDATA, HTCLIENT, HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, MA_NOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, WM_DESTROY,
    WM_DPICHANGED, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::{Matrix3x2, Vector2};

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    ISLAND_FRAME_MESSAGE, ISLAND_REFRESH_MESSAGE, ISLAND_TIMER_ID, ISLAND_WINDOW_CLASS_NAME,
};
use crate::island::dock::{self, DockEdge};
use crate::island::expression::{
    hover_greeting_ready, smoothstep3, EyeExpression, EXPRESSION_ACTION_HOLD_MS,
    EXPRESSION_RIGHT_CLICK_GLOW_MS, EYE_VECTOR_SCALE,
};
use crate::island::face;
use crate::island::game_mode;
use crate::island::geometry::{
    dip_to_px, dip_to_px_f32, expanded_dual_slots, island_flush_edges, island_shell_geometry,
    island_visual_radius_px, next_applied_region, point_in_rect, query_monitor_at_point,
    query_monitor_by_key, query_target_monitor, rect_height, rect_width, region_corner_diameter_px,
    unified_island_body, IslandFlushEdges, MonitorRect, EXPANDED_EYE_SLOT_DIP,
    ISLAND_REGION_PAD_DIP, ISLAND_SIDE_DOCK_EXPAND_INSET_DIP,
};
use crate::island::material::{
    material_sheen_scale, material_uses_blur, IslandGlassPalette, IslandMaterialPalette,
};
use crate::island::model::{
    event_actions, resident_has_indicator, ActionButton, CollapseReason, EventKind, IslandAction,
    IslandEvent, IslandPhase, IslandSprings, COMPACT_HEIGHT_DIP, DODGE_SHIFT_DIP,
    DODGE_TRIGGER_DISTANCE_DIP, EXPANDED_AWAY_COLLAPSE_MS, EXPANDED_EYE_SCALE_DIP,
    EXPANDED_HEIGHT_DIP, IDLE_HOVER_TOLERANCE_DIP, IDLE_WIDTH_DIP, MEDIA_PLAYING_KEEPALIVE_MS,
    RESIDENT_EYE_SLOT_DIP, RESIDENT_GLYPH_SLOT_DIP, RESIDENT_MEDIA_SLOT_DIP,
    RESIDENT_PROGRESS_SLOT_DIP, RESIDENT_VERTICAL_CROSS_PAD_DIP, RESIDENT_VERTICAL_END_PAD_DIP,
};
use crate::island::settings::IslandSettings;
use crate::island::slots::slot_plan;
use crate::island::theme::resolve_theme;
use crate::island::typography::{island_text_shadow, IslandTextShadow};
use crate::island::wallpaper::{light_theme_for_luminance, sample_top_wallpaper_tone};
use crate::island::weather::{self, IslandWeather, WeatherIcon};
use crate::island::widgets::{
    self as compact_widgets, CompactWidgetInputs, CompactWidgetKind, CompactWidgetView,
};
use crate::island::{color, notify_callback, IslandFrameMetrics, IslandHost, IslandTextFormats};
use crate::telemetry::hub::{TelemetryConfig, TelemetryHub};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

const ISLAND_TOP_DIP: f32 = 6.0;
const ISLAND_WINDOW_HEIGHT_DIP: f32 = 160.0;
const ISLAND_STATUS_INTERVAL_MS: u32 = 200;
/// Quiet time before the optional idle auto-hide fades the resting capsule.
const ISLAND_AUTO_HIDE_IDLE_MS: u64 = 30_000;
/// Perpendicular drag distance (DIP) past the docked edge that forces the
/// capsule into its hidden strip: up from top, down from bottom, etc.
const ISLAND_FORCE_HIDE_DRAG_DIP: f32 = 12.0;
/// Forgiving hover halo (DIP) around the 10 DIP hidden strip when
/// `hiddenHoverWake` is enabled.
const ISLAND_HIDDEN_HOVER_TOLERANCE_DIP: f32 = 6.0;
/// Windows taskbar weather feed is cached on disk and refreshed by the widget
/// host every few minutes; polling once a minute keeps the island in sync.
const ISLAND_WEATHER_POLL_MS: u64 = 60_000;
const ISLAND_ANIM_INTERVAL_MS: u32 = 16;
/// Visible Idle keeps the 60 FPS cadence: the continuous screenplays (breathing,
/// weather glance, blinks) otherwise step visibly at 30 FPS. Low-power mode is
/// the explicit 33 ms backoff tier; overlay/transition/spring motion always
/// forces 16 ms via `needs_high_rate`.
const ISLAND_IDLE_REST_INTERVAL_MS: u32 = 16;
const ISLAND_LOW_POWER_INTERVAL_MS: u32 = 33;
/// Extra distance (px at 96 DPI) the cursor must move past the corner
/// bisector before a drag flips between the current edge and a new edge.
const ISLAND_EDGE_SNAP_HYSTERESIS_DIP: f32 = 24.0;
/// Media telemetry snapshot evaluation cadence on the UI thread (avoid
/// cloning/cloning media strings on every 16 ms animation tick).
const MEDIA_POLL_EVAL_MS: u64 = 80;
/// Outward quantization grid (physical px) for the transition region envelope.
const ISLAND_REGION_QUANTUM_PX: i32 = 8;
/// Minimal geometric eye-pair pose. The renderer only consumes symmetric
/// whole-pair channels (open/close, lid arc, squash, spacing, micro offset);
/// there is no pupil, sclera, outline, glint or brow field by construction.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MinimalEyePose {
    open: f32,
    lid_curve: f32,
    squash_y: f32,
    spacing: f32,
    gaze_x: f32,
    y_offset: f32,
    half_width: f32,
    base_half_height: f32,
}

fn minimal_eye_closed_blend(open: f32, lid_curve: f32) -> f32 {
    let open_closed = 1.0 - smoothstep3(((open - 0.10) / 0.24).clamp(0.0, 1.0));
    let lid_strength = ((lid_curve.abs() - 0.72) / 0.28).clamp(0.0, 1.0);
    let lid_open_fade = 1.0 - smoothstep3(((open - 0.34) / 0.30).clamp(0.0, 1.0));
    open_closed
        .max(smoothstep3(lid_strength) * lid_open_fade)
        .clamp(0.0, 1.0)
}

fn minimal_eye_pose(springs: &IslandSprings) -> MinimalEyePose {
    // Average left/right channels so a transient asymmetry can never render
    // as one offset pupil or one slanted brow: both eyes share one shape.
    // Pupil/brow/glint/outline channels are intentionally never read here.
    let open = ((springs.eye_open_l.value + springs.eye_open_r.value) * 0.5).clamp(0.0, 1.45);
    let lid_curve =
        ((springs.eye_lid_curve_l.value + springs.eye_lid_curve_r.value) * 0.5).clamp(-1.0, 1.0);
    MinimalEyePose {
        open,
        lid_curve,
        squash_y: springs.eye_squash_y.value.clamp(0.78, 1.16),
        spacing: springs.eye_spacing.value.max(0.0),
        gaze_x: springs.eye_gaze.value,
        y_offset: springs.eye_y.value,
        half_width: springs.eye_width.value.max(0.08),
        base_half_height: springs.eye_height.value.max(0.04),
    }
}

fn minimal_eye_centers(
    cx: f32,
    cy: f32,
    spacing_eff: f32,
    scale: f32,
    vertical_mix: f32,
) -> [(f32, f32); 2] {
    let v = vertical_mix.clamp(0.0, 1.0);
    [
        (
            cx - spacing_eff * scale * (1.0 - v),
            cy - spacing_eff * scale * 0.82 * v,
        ),
        (
            cx + spacing_eff * scale * (1.0 - v),
            cy + spacing_eff * scale * 0.82 * v,
        ),
    ]
}

/// Integer physical-pixel safe box for the current eye slot. Every eye
/// primitive is clamped inside this box after projection so negative
/// anticipation, gaze drift or y_offset can never clip against the shell
/// padding/rounded corner or the SetWindowRgn edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EyeSlotSafeBox {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// Half extents (DIP) of the eye slot safe area for compact horizontal,
/// compact vertical (side pill) and expanded layouts. Interpolated by the
/// same orientation/expansion springs as the shell and eyes.
fn eye_slot_safe_half_dip(vertical_mix: f32, expanded_mix: f32) -> (f32, f32) {
    let v = vertical_mix.clamp(0.0, 1.0);
    let e = expanded_mix.clamp(0.0, 1.0);
    // Compact horizontal: 14 DIP half-width gives the eye pair visible
    // left/right glance travel while staying clear of the separator/indicator;
    // vertical side pill rotates those bounds (90°). Expanded uses the 24 DIP
    // eye slot (12 DIP half-width) and a 15 DIP row box.
    let compact_x = 14.0 * (1.0 - v) + 9.0 * v;
    let compact_y = 9.0 * (1.0 - v) + 12.0 * v;
    (
        compact_x + (12.0 - compact_x) * e,
        compact_y + (15.0 - compact_y) * e,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MinimalEyeRect {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl MinimalEyeRect {
    fn width(self) -> f32 {
        self.right - self.left
    }

    fn height(self) -> f32 {
        self.bottom - self.top
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MinimalEyeProjection {
    centers: [(f32, f32); 2],
    rects: [MinimalEyeRect; 2],
    hw: f32,
    hh: f32,
    arc_scale: f32,
    stroke_width: f32,
    safe: EyeSlotSafeBox,
}

impl MinimalEyeProjection {
    fn capsule_rect(&self, index: usize) -> MinimalEyeRect {
        self.rects[index]
    }
}

/// Projects the symmetric geometric eye pair into the current slot safe box.
/// Both eyes share one continuous fractional size/placement (never rounded
/// per-edge to independent integer pixels), so:
///   - left/right eyes are always exactly the same size (no 大小眼), and
///   - gaze/breath/squash motion stays sub-pixel smooth at 60 FPS instead of
///     stair-stepping 1 physical pixel at a time (一帧一帧).
///
/// Dimensions/spacing shrink uniformly if a pose would exceed the safe box,
/// then the whole-pair gaze/y offset is hard-clamped inside the safe box on
/// 96/120/144/192 DPI.
#[allow(clippy::too_many_arguments)]
fn project_minimal_eyes(
    center_x: f32,
    center_y: f32,
    dpi: u32,
    size_scale: f32,
    vertical_mix: f32,
    pose: &MinimalEyePose,
    open: f32,
    spacing_eff: f32,
    safe_half_dip: (f32, f32),
) -> MinimalEyeProjection {
    let v = vertical_mix.clamp(0.0, 1.0);
    let scale = dip_to_px_f32(1.0, dpi) * size_scale * EYE_VECTOR_SCALE;
    let px_per_dip = dpi.max(96) as f32 / 96.0;
    let half_w_i = (safe_half_dip.0 * px_per_dip).floor().max(1.0) as i32;
    let half_h_i = (safe_half_dip.1 * px_per_dip).floor().max(1.0) as i32;
    let slot_cx_i = center_x.round() as i32;
    let slot_cy_i = center_y.round() as i32;
    let safe = EyeSlotSafeBox {
        left: slot_cx_i - half_w_i,
        top: slot_cy_i - half_h_i,
        right: slot_cx_i + half_w_i,
        bottom: slot_cy_i + half_h_i,
    };
    let safe_cx = center_x;
    let safe_cy = center_y;
    // Symmetric half-extents available around the fractional slot center.
    let safe_half_w = (safe_cx - safe.left as f32)
        .min(safe.right as f32 - safe_cx)
        .max(0.5);
    let safe_half_h = (safe_cy - safe.top as f32)
        .min(safe.bottom as f32 - safe_cy)
        .max(0.5);

    let hw_raw = pose.half_width * scale;
    let hh_raw = (pose.base_half_height * scale * open * pose.squash_y).max(0.08 * scale);
    let stroke_raw = (1.35 * scale).max(1.0);
    let arc_bow_raw = pose.lid_curve.abs() * 1.45 * scale + stroke_raw * 0.5;
    let dx_raw = spacing_eff * scale * (1.0 - v);
    let dy_raw = spacing_eff * scale * 0.82 * v;
    let bound_x_raw = dx_raw + hw_raw;
    let bound_y_raw = dy_raw + hh_raw.max(arc_bow_raw);
    let mut fit = 1.0_f32;
    if bound_x_raw > safe_half_w {
        fit = fit.min((safe_half_w / bound_x_raw).max(0.25));
    }
    if bound_y_raw > safe_half_h {
        fit = fit.min((safe_half_h / bound_y_raw).max(0.25));
    }
    fit = fit.clamp(0.25, 1.0);
    let hw = (hw_raw * fit).min(safe_half_w * 0.5 - 0.001).max(0.25);
    let hh = (hh_raw * fit).min(safe_half_h * 0.5 - 0.001).max(0.25);
    let arc_scale = scale * fit;
    let stroke_width = stroke_raw * fit;
    let bow_signed = pose.lid_curve * 1.45 * arc_scale;
    let stroke_half = stroke_width * 0.5;
    let top_ext = hh.max(if bow_signed < 0.0 {
        -bow_signed + stroke_half
    } else {
        0.0
    });
    let bottom_ext = hh.max(if bow_signed > 0.0 {
        bow_signed + stroke_half
    } else {
        0.0
    });
    let max_dx = (safe_half_w - hw).max(0.0);
    let dx = (dx_raw * fit).min(max_dx);
    let max_dy = (safe_half_h - top_ext.max(bottom_ext)).max(0.0);
    let dy = (dy_raw * fit).min(max_dy);

    // Continuous sub-pixel glance/micro-offset (no integer round here).
    let ox_raw = pose.gaze_x * scale * 3.0 * fit;
    let oy_raw = pose.y_offset * scale * fit;
    let lim_x = (safe_half_w - dx - hw).max(0.0);
    let lim_y = (safe_half_h - dy - top_ext.max(bottom_ext)).max(0.0);
    let ox = ox_raw.clamp(-lim_x, lim_x);
    let oy = oy_raw.clamp(-lim_y, lim_y);
    let centers = [
        (safe_cx - dx + ox, safe_cy - dy + oy),
        (safe_cx + dx + ox, safe_cy + dy + oy),
    ];
    let rect_for = |(cx, cy): (f32, f32)| MinimalEyeRect {
        left: cx - hw,
        top: cy - hh,
        right: cx + hw,
        bottom: cy + hh,
    };
    MinimalEyeProjection {
        centers,
        rects: [rect_for(centers[0]), rect_for(centers[1])],
        hw,
        hh,
        arc_scale,
        stroke_width,
        safe,
    }
}

fn signature_arc_bucket(lid_curve: f32, open: f32) -> u8 {
    if minimal_eye_closed_blend(open, lid_curve) >= 0.5 {
        1
    } else {
        0
    }
}

/// DPI-scaled edge tolerance (px) used by Idle hover/press hit testing.
/// 96 DPI is the floor: lower reported DPI values never shrink content.
fn island_idle_hit_tolerance_px(dpi: u32) -> i32 {
    let scale = dpi.max(96) as f32 / 96.0;
    (IDLE_HOVER_TOLERANCE_DIP * scale).round() as i32
}

fn parse_island_diag_flag(value: Option<&str>) -> bool {
    matches!(
        value.map(str::trim),
        Some(flag)
            if flag.eq_ignore_ascii_case("1")
                || flag.eq_ignore_ascii_case("true")
                || flag.eq_ignore_ascii_case("on")
                || flag.eq_ignore_ascii_case("yes")
    )
}

/// Verbose island diagnostics (`Island perf ...`, `Island media tick ...`,
/// collapse arbitration, right-click outcome) are opt-in: enabled in debug
/// builds, and in release builds by setting `NEATPANE_ISLAND_DIAG=1`.
/// Sparse state transitions (media promoted/re-promoted, right-click action,
/// dock persistence) are always logged.
fn island_diag_log_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        cfg!(debug_assertions)
            || parse_island_diag_flag(std::env::var("NEATPANE_ISLAND_DIAG").ok().as_deref())
    })
}

fn island_text_rgba(alpha: f32, light: bool) -> D2D1_COLOR_F {
    if light {
        D2D1_COLOR_F {
            r: 30.0 / 255.0,
            g: 41.0 / 255.0,
            b: 59.0 / 255.0,
            a: alpha.clamp(0.0, 1.0),
        }
    } else {
        D2D1_COLOR_F {
            r: 0.93,
            g: 0.97,
            b: 1.0,
            a: alpha.clamp(0.0, 1.0),
        }
    }
}

fn island_muted_rgba(alpha: f32, light: bool) -> D2D1_COLOR_F {
    if light {
        D2D1_COLOR_F {
            r: 30.0 / 255.0,
            g: 41.0 / 255.0,
            b: 59.0 / 255.0,
            // 0.72 keeps small weather condition text >= 4.5:1 even over
            // bright/busy light wallpapers (was 0.62 / ~4.3:1).
            a: (alpha * 0.72).clamp(0.0, 1.0),
        }
    } else {
        D2D1_COLOR_F {
            r: 0.68,
            g: 0.82,
            b: 0.95,
            a: (alpha * 0.70).clamp(0.0, 1.0),
        }
    }
}

fn island_accent_rgba(alpha: f32, light: bool) -> D2D1_COLOR_F {
    if light {
        D2D1_COLOR_F {
            r: 0.12,
            g: 0.42,
            b: 0.80,
            a: alpha.clamp(0.0, 1.0),
        }
    } else {
        D2D1_COLOR_F {
            r: 0.34,
            g: 0.86,
            b: 1.0,
            a: alpha.clamp(0.0, 1.0),
        }
    }
}

/// Minimum relative luminance for resident-state foregrounds (bars, glyphs,
/// progress liquid, alert dot) and the minimum opacity fraction they keep
/// relative to the capsule alpha. Guarantees readable contrast on both white
/// sakura/illustration wallpapers and dark wallpapers even when the glass
/// blur picks up a bright background.
const RESIDENT_FG_MIN_LUMINANCE: f32 = 0.68;
const RESIDENT_FG_MIN_ALPHA_FRACTION: f32 = 0.82;

fn srgb_channel_to_linear(channel: f32) -> f32 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn relative_luminance(rgb: [f32; 3]) -> f32 {
    0.2126 * srgb_channel_to_linear(rgb[0])
        + 0.7152 * srgb_channel_to_linear(rgb[1])
        + 0.0722 * srgb_channel_to_linear(rgb[2])
}

/// Lifts a resident foreground color toward white until its relative
/// luminance reaches `RESIDENT_FG_MIN_LUMINANCE`. Used by every resident
/// indicator (bars, glyphs, progress liquid, alert dot) so all expressions
/// share one brightness-clamp rule; alpha is kept as passed (callers enforce
/// the `RESIDENT_FG_MIN_ALPHA_FRACTION` opacity floor).
fn clamp_resident_foreground(rgb: [f32; 3], alpha: f32) -> D2D1_COLOR_F {
    let mut out = [
        rgb[0].clamp(0.0, 1.0),
        rgb[1].clamp(0.0, 1.0),
        rgb[2].clamp(0.0, 1.0),
    ];
    let mut luminance = relative_luminance(out);
    if luminance >= RESIDENT_FG_MIN_LUMINANCE {
        return D2D1_COLOR_F {
            r: out[0],
            g: out[1],
            b: out[2],
            a: alpha.clamp(0.0, 1.0),
        };
    }
    // Step 1: scale in linear light while no channel clips (keeps hue and
    // saturation ratio, lifts darker accents toward the floor).
    let max_channel = out[0].max(out[1]).max(out[2]);
    if luminance > 1e-4 && max_channel > 1e-4 {
        let max_gain = (1.0 / max_channel).max(1.0);
        let gain = (RESIDENT_FG_MIN_LUMINANCE / luminance).min(max_gain);
        if gain > 1.0 {
            let scaled_lin = [
                srgb_channel_to_linear(out[0]) * gain,
                srgb_channel_to_linear(out[1]) * gain,
                srgb_channel_to_linear(out[2]) * gain,
            ];
            if scaled_lin.iter().all(|c| *c <= 1.0) {
                out = [
                    linear_to_srgb(scaled_lin[0]),
                    linear_to_srgb(scaled_lin[1]),
                    linear_to_srgb(scaled_lin[2]),
                ];
                luminance = relative_luminance(out);
            } else {
                // Scale up to the clipping point first so the remaining lift
                // starts from the most saturated legal color.
                out = [
                    linear_to_srgb(scaled_lin[0].min(1.0)),
                    linear_to_srgb(scaled_lin[1].min(1.0)),
                    linear_to_srgb(scaled_lin[2].min(1.0)),
                ];
                luminance = relative_luminance(out);
            }
        }
    }
    // Step 2: minimal white mix for whatever luminance is still missing. This
    // is the closest legal color to the original hue at the contrast floor.
    if luminance < RESIDENT_FG_MIN_LUMINANCE {
        let mut low = 0.0_f32;
        let mut high = 1.0_f32;
        for _ in 0..18 {
            let mid = 0.5 * (low + high);
            let mixed = [
                out[0] + (1.0 - out[0]) * mid,
                out[1] + (1.0 - out[1]) * mid,
                out[2] + (1.0 - out[2]) * mid,
            ];
            if relative_luminance(mixed) >= RESIDENT_FG_MIN_LUMINANCE {
                high = mid;
            } else {
                low = mid;
            }
        }
        out = [
            out[0] + (1.0 - out[0]) * high,
            out[1] + (1.0 - out[1]) * high,
            out[2] + (1.0 - out[2]) * high,
        ];
    }
    D2D1_COLOR_F {
        r: out[0],
        g: out[1],
        b: out[2],
        a: alpha.clamp(0.0, 1.0),
    }
}

fn linear_to_srgb(channel: f32) -> f32 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn island_resident_accent_rgba(alpha: f32) -> D2D1_COLOR_F {
    clamp_resident_foreground([0.34, 0.86, 1.0], alpha)
}

/// Per-expression accent glow color (micro light color of the overlay). Keeps
/// the familiar cyan for Idle/Media/Focus and shifts subtly for emotional,
/// warning or easter-egg overlays.
fn expression_accent_rgb(expression: EyeExpression) -> [f32; 3] {
    // Unified cold cyan-white palette: emotion is carried by shape tension
    // and tiny color-temperature shifts. Amber is reserved for Warning /
    // Surprised; a pale soft pink only appears during the short Happy peak;
    // everything else stays in low-saturation cyan / silver / grey.
    match expression {
        EyeExpression::Idle => [0.60, 0.82, 0.98],
        EyeExpression::Loading => [0.58, 0.76, 0.92],
        EyeExpression::Focus => [0.66, 0.86, 1.00],
        EyeExpression::Happy => [0.95, 0.80, 0.88],
        EyeExpression::Done => [0.80, 0.93, 1.00],
        EyeExpression::Surprised => [1.00, 0.72, 0.34],
        EyeExpression::Sleep => [0.50, 0.62, 0.78],
        EyeExpression::Listening => [0.62, 0.86, 0.98],
        EyeExpression::Warning => [1.00, 0.74, 0.36],
        EyeExpression::Peek => [0.70, 0.84, 0.96],
        EyeExpression::Dizzy => [0.66, 0.78, 0.92],
        EyeExpression::Smug => [0.74, 0.84, 0.95],
        EyeExpression::Pocket => [0.68, 0.84, 0.98],
    }
}

fn island_rounded_rect(rect: RECT, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
            left: rect.left as f32,
            top: rect.top as f32,
            right: rect.right as f32,
            bottom: rect.bottom as f32,
        },
        radiusX: radius.max(0.0),
        radiusY: radius.max(0.0),
    }
}

/// Filled/stroked shell silhouette. Non-flush shells keep the single
/// `D2D1_ROUNDED_RECT` fast path; flush edges use a per-corner path so only
/// the corners touching the monitor boundary become square.
struct IslandShellShape {
    rounded: D2D1_ROUNDED_RECT,
    path: Option<ID2D1PathGeometry>,
}

impl IslandShellShape {
    fn new(target: &ID2D1RenderTarget, rect: RECT, radius: f32, flush: IslandFlushEdges) -> Self {
        let path = if flush.any() {
            build_flush_shell_path(target, rect, radius, flush)
        } else {
            None
        };
        Self {
            rounded: island_rounded_rect(rect, radius),
            path,
        }
    }

    fn fill(&self, target: &ID2D1RenderTarget, brush: &ID2D1Brush) {
        // SAFETY: the shape geometry and brush outlive the draw call.
        unsafe {
            if let Some(path) = &self.path {
                target.FillGeometry(path, brush, None);
            } else {
                target.FillRoundedRectangle(&self.rounded, brush);
            }
        }
    }

    fn stroke(&self, target: &ID2D1RenderTarget, brush: &ID2D1Brush, width: f32) {
        // SAFETY: the shape geometry and brush outlive the draw call.
        unsafe {
            if let Some(path) = &self.path {
                target.DrawGeometry(path, brush, width, None);
            } else {
                target.DrawRoundedRectangle(&self.rounded, brush, width, None);
            }
        }
    }
}

/// Builds a rounded-rectangle path with independent corner radii, zeroing the
/// corners on flush edges. Cubic arcs keep the curvature uniform with the D2D
/// rounded-rect fast path (kappa = 0.5523).
fn build_flush_shell_path(
    target: &ID2D1RenderTarget,
    rect: RECT,
    radius: f32,
    flush: IslandFlushEdges,
) -> Option<ID2D1PathGeometry> {
    let w = rect_width(&rect) as f32;
    let h = rect_height(&rect) as f32;
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = radius.max(0.0).min(w * 0.5).min(h * 0.5);
    let tl = if flush.top || flush.left { 0.0 } else { r };
    let tr = if flush.top || flush.right { 0.0 } else { r };
    let bl = if flush.bottom || flush.left { 0.0 } else { r };
    let br = if flush.bottom || flush.right { 0.0 } else { r };
    let k = 0.552_284_8;
    let left = rect.left as f32;
    let top = rect.top as f32;
    let right = rect.right as f32;
    let bottom = rect.bottom as f32;
    // SAFETY: resource factory query on the live D2D target.
    let factory = unsafe { target.GetFactory() }.ok()?;
    // SAFETY: plain path geometry creation.
    let geometry = unsafe { factory.CreatePathGeometry() }.ok()?;
    // SAFETY: opening the fresh path geometry.
    let sink = unsafe { geometry.Open() }.ok()?;
    // SAFETY: sink and path geometry are live and owned here.
    unsafe {
        sink.BeginFigure(
            Vector2 {
                X: left + tl,
                Y: top,
            },
            D2D1_FIGURE_BEGIN_FILLED,
        );
        // Top edge and top-right corner.
        if tr > 0.0 {
            sink.AddLine(Vector2 {
                X: right - tr,
                Y: top,
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: Vector2 {
                    X: right - tr + tr * k,
                    Y: top,
                },
                point2: Vector2 {
                    X: right,
                    Y: top + tr - tr * k,
                },
                point3: Vector2 {
                    X: right,
                    Y: top + tr,
                },
            });
        } else {
            sink.AddLine(Vector2 { X: right, Y: top });
        }
        // Right edge and bottom-right corner.
        if br > 0.0 {
            sink.AddLine(Vector2 {
                X: right,
                Y: bottom - br,
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: Vector2 {
                    X: right,
                    Y: bottom - br + br * k,
                },
                point2: Vector2 {
                    X: right - br + br * k,
                    Y: bottom,
                },
                point3: Vector2 {
                    X: right - br,
                    Y: bottom,
                },
            });
        } else {
            sink.AddLine(Vector2 {
                X: right,
                Y: bottom,
            });
        }
        // Bottom edge and bottom-left corner.
        if bl > 0.0 {
            sink.AddLine(Vector2 {
                X: left + bl,
                Y: bottom,
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: Vector2 {
                    X: left + bl - bl * k,
                    Y: bottom,
                },
                point2: Vector2 {
                    X: left,
                    Y: bottom - bl + bl * k,
                },
                point3: Vector2 {
                    X: left,
                    Y: bottom - bl,
                },
            });
        } else {
            sink.AddLine(Vector2 { X: left, Y: bottom });
        }
        // Left edge and top-left corner.
        if tl > 0.0 {
            sink.AddLine(Vector2 {
                X: left,
                Y: top + tl,
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: Vector2 {
                    X: left,
                    Y: top + tl - tl * k,
                },
                point2: Vector2 {
                    X: left + tl - tl * k,
                    Y: top,
                },
                point3: Vector2 {
                    X: left + tl,
                    Y: top,
                },
            });
        } else {
            sink.AddLine(Vector2 { X: left, Y: top });
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close().ok()?;
    }
    Some(geometry)
}

fn island_linear_gradient_brush(
    target: &ID2D1RenderTarget,
    start: Vector2,
    end: Vector2,
    stops: &[D2D1_GRADIENT_STOP],
) -> Option<ID2D1LinearGradientBrush> {
    // SAFETY: plain D2D gradient stop creation on the live render target.
    let collection = unsafe {
        target.CreateGradientStopCollection(stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
    }
    .ok()?;
    let properties = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: start,
        endPoint: end,
    };
    // SAFETY: plain D2D linear gradient brush creation.
    unsafe { target.CreateLinearGradientBrush(&properties, None, &collection) }.ok()
}

fn expand_rect(rect: RECT, expand: i32) -> RECT {
    RECT {
        left: rect.left - expand,
        top: rect.top - expand,
        right: rect.right + expand,
        bottom: rect.bottom + expand,
    }
}

/// Open/closed polyline path used for brows, orbit rings, pulse waves,
/// check ticks and spirals drawn with a stroked geometry.
fn build_polyline_path(
    target: &ID2D1RenderTarget,
    points: &[(f32, f32)],
    closed: bool,
) -> Option<ID2D1PathGeometry> {
    let first = *points.first()?;
    // SAFETY: resource factory query on the live D2D target.
    let factory = unsafe { target.GetFactory() }.ok()?;
    // SAFETY: plain path geometry creation.
    let geometry = unsafe { factory.CreatePathGeometry() }.ok()?;
    // SAFETY: opening the fresh path geometry.
    let sink = unsafe { geometry.Open() }.ok()?;
    // SAFETY: sink and path geometry are live and owned here.
    unsafe {
        sink.BeginFigure(
            Vector2 {
                X: first.0,
                Y: first.1,
            },
            D2D1_FIGURE_BEGIN_FILLED,
        );
        for point in points.iter().skip(1) {
            sink.AddLine(Vector2 {
                X: point.0,
                Y: point.1,
            });
        }
        sink.EndFigure(if closed {
            D2D1_FIGURE_END_CLOSED
        } else {
            D2D1_FIGURE_END_OPEN
        });
        sink.Close().ok()?;
    }
    Some(geometry)
}

fn arc_points(
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    start_angle: f32,
    sweep: f32,
    segments: usize,
) -> Vec<(f32, f32)> {
    let segments = segments.max(2);
    (0..=segments)
        .map(|index| {
            let angle = start_angle + sweep * index as f32 / segments as f32;
            (cx + angle.cos() * rx, cy + angle.sin() * ry)
        })
        .collect()
}

const ISLAND_SECONDARY_POLL_MS: u64 = 500;
/// Minimum expanded dwell guard after a user media action: an expanded card
/// stays open for at least 1.6s after the last play/pause/next action before
/// Stage 1 may fold. Debounce/guard windows live in `island::media`.
const MEDIA_TOGGLE_STABILITY_MS: u64 = 1400;

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn window_valid(window: HWND) -> bool {
    !window.0.is_null() && unsafe { IsWindow(Some(window)) }.as_bool()
}

fn rects_equal(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: buffer is writable and sized.
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

fn client_point_from_lparam(lparam: LPARAM) -> POINT {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    POINT { x, y }
}

fn screen_point_from_lparam(lparam: LPARAM) -> POINT {
    client_point_from_lparam(lparam)
}

/// Shell/desktop hosts and the Remote Desktop client container are not
/// fullscreen games/videos; treating them as exclusive windows would hide the
/// island permanently in RDP/remote sessions.
fn is_shell_or_remote_container_class(class: &str) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "TscShellContainerClass"
    )
}

/// True when the foreground window is a fullscreen/exclusive app covering the
/// island's monitor. Maximized windows are excluded: they respect the native
/// taskbar and work area.
fn foreground_fullscreen_covers(monitor: &RECT) -> bool {
    // SAFETY: plain foreground query.
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() || !unsafe { IsWindowVisible(foreground) }.as_bool() {
        return false;
    }
    if unsafe { IsZoomed(foreground) }.as_bool() {
        return false;
    }
    let mut pid = 0u32;
    // SAFETY: pid output is writable.
    unsafe { GetWindowThreadProcessId(foreground, Some(&mut pid)) };
    // SAFETY: plain pid query.
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return false;
    }
    let class = window_class_name(foreground);
    if is_shell_or_remote_container_class(&class) {
        return false;
    }
    let mut rect = RECT::default();
    // SAFETY: `rect` is writable.
    if unsafe { GetWindowRect(foreground, &mut rect) }.is_err() {
        return false;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return false;
    }
    let covers = rect.left <= monitor.left
        && rect.top <= monitor.top
        && rect.right >= monitor.right
        && rect.bottom >= monitor.bottom;
    if !covers {
        return false;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    // SAFETY: monitor info is writable and correctly sized.
    if !unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
    }
    .as_bool()
    {
        return false;
    }
    let mon_w = info.rcMonitor.right - info.rcMonitor.left;
    let mon_h = info.rcMonitor.bottom - info.rcMonitor.top;
    width >= mon_w.saturating_sub(2) && height >= mon_h.saturating_sub(2)
}

/// Poll interval for the island's media-only telemetry (short so external
/// play/pause and track changes feel responsive).
const ISLAND_MEDIA_POLL_INTERVAL_MS: u64 = 300;

fn telemetry_config_for_island(settings: &IslandSettings, game_mode: bool) -> TelemetryConfig {
    let mut config = TelemetryConfig::island_media(
        settings.show_media && !game_mode,
        ISLAND_MEDIA_POLL_INTERVAL_MS,
    );
    if game_mode {
        // Game HUD lease: memory, GPU usage, CPU/GPU temperature and
        // foreground FPS only (CPU utilization is intentionally not shown).
        config.memory_enabled = true;
        config.memory_interval_ms = 1500;
        config.gpu_enabled = true;
        config.gpu_interval_ms = 1000;
        config.fps_enabled = true;
        config.fps_interval_ms = 600;
        config.temperature_enabled = true;
        config.temperature_interval_ms = 1000;
        return config;
    }
    // On-demand telemetry leases: only providers backing a selected idle
    // compact widget are spawned; switching the widget restarts the hub.
    let needs = settings.compact_widget_needs();
    config.cpu_enabled = needs.cpu;
    config.memory_enabled = needs.memory;
    config.battery_enabled = needs.battery;
    config.network_enabled = needs.network;
    if needs.cpu {
        config.cpu_interval_ms = 1500;
    }
    if needs.memory {
        config.memory_interval_ms = 2000;
    }
    if needs.battery {
        config.battery_interval_ms = 2000;
    }
    if needs.network {
        config.network_interval_ms = 1000;
    }
    config
}

/// Preview shown in the clipboard capsule, folding whitespace.
fn clipboard_preview(text: &str, max_chars: usize) -> String {
    let mut folded = String::new();
    let mut last_space = false;
    for character in text.trim().chars().take(max_chars + 2) {
        let is_space = character.is_whitespace();
        if is_space {
            if !last_space && !folded.is_empty() {
                folded.push(' ');
            }
        } else {
            folded.push(character);
        }
        last_space = is_space;
    }
    let trimmed = folded.trim();
    let count = trimmed.chars().count();
    if count > max_chars {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    } else {
        trimmed.to_string()
    }
}

fn read_clipboard_text() -> Option<String> {
    let mut pasted = String::new();
    // SAFETY: plain Win32 clipboard calls; the handle is locked while reading.
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        if let Ok(data) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
            let memory = HGLOBAL(data.0);
            let source = GlobalLock(memory).cast::<u16>();
            if !source.is_null() {
                let mut length = 0usize;
                while *source.add(length) != 0 && length < 65_536 {
                    length += 1;
                }
                let slice = std::slice::from_raw_parts(source, length);
                for character in char::decode_utf16(slice.iter().copied()).flatten() {
                    match character {
                        '\r' => {}
                        '\n' | '\t' => pasted.push(' '),
                        other => pasted.push(other),
                    }
                }
                let _ = GlobalUnlock(memory);
            }
        }
        let _ = CloseClipboard();
    }
    Some(pasted)
}

fn write_clipboard_text(text: &str) -> bool {
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let bytes = utf16.len() * std::mem::size_of::<u16>();
    // SAFETY: plain Win32 clipboard calls; allocations are released on failure.
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let mut copied = false;
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let destination = GlobalLock(memory);
            if destination.is_null() {
                let _ = GlobalFree(Some(memory));
            } else {
                std::ptr::copy_nonoverlapping(
                    utf16.as_ptr().cast::<u8>(),
                    destination.cast::<u8>(),
                    bytes,
                );
                let _ = GlobalUnlock(memory);
                if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(memory.0))).is_ok() {
                    copied = true;
                } else {
                    let _ = GlobalFree(Some(memory));
                }
            }
        }
        let _ = CloseClipboard();
        copied
    }
}

fn screenshot_dir() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE")?;
    let dir = PathBuf::from(profile).join("Pictures").join("Screenshots");
    dir.is_dir().then_some(dir)
}

fn latest_screenshot(dir: &PathBuf) -> Option<(SystemTime, String)> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut latest: Option<(SystemTime, String)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "bmp") {
            continue;
        }
        let Some(modified) = entry.metadata().ok().and_then(|meta| meta.modified().ok()) else {
            continue;
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if latest
            .as_ref()
            .is_none_or(|(best_time, _)| modified > *best_time)
        {
            latest = Some((modified, name));
        }
    }
    latest
}

fn open_in_explorer(path: &str) {
    let operation = wide_z("open");
    let file = wide_z(path);
    // SAFETY: strings are NUL-terminated and live for the call.
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        );
    }
}

/// Optimistic play/pause toggle with direct Core Audio fallback for the
/// volume mute key toast not requiring any UI.
fn mute_default_endpoint() -> bool {
    // SAFETY: COM activation on the UI thread; failures are non-fatal.
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };
        let Ok(device) =
            enumerator.GetDefaultAudioEndpoint(eRender, windows::Win32::Media::Audio::eConsole)
        else {
            return false;
        };
        let Ok(endpoint): Result<IAudioEndpointVolume, _> = device.Activate(CLSCTX_ALL, None)
        else {
            return false;
        };
        let muted = endpoint
            .GetMute()
            .map(|value| value.as_bool())
            .unwrap_or(false);
        endpoint.SetMute(!muted, std::ptr::null()).is_ok()
    }
}

fn media_control(action: IslandAction) {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    // SAFETY: idempotent WinRT initialization; RPC_E_CHANGED_MODE is benign.
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let Ok(manager) = Manager::RequestAsync().and_then(|op| {
        op.join()
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
    }) else {
        return;
    };
    let Ok(session) = manager.GetCurrentSession() else {
        return;
    };
    let result = match action {
        IslandAction::TogglePlayPause => session.TryTogglePlayPauseAsync().and_then(|op| {
            op.join()
                .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
        }),
        IslandAction::NextTrack => session.TrySkipNextAsync().and_then(|op| {
            op.join()
                .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
        }),
        _ => return,
    };
    let _ = result;
}

/// Host window rectangle (physical pixels) centered on the monitor work area.
/// Top is 2 DIP below the work-area top; the island draws at `ISLAND_TOP_DIP`
/// inside the client so it floats 8 DIP below the work-area edge.
/// Folds one completed frame into the lightweight diagnostics record.
/// Returns true when this frame completed the first frame of an expand
/// request (caller logs it in debug builds).
fn record_frame_metrics(
    metrics: &mut IslandFrameMetrics,
    now_ms: u64,
    draw_ms: f32,
    present_ms: f32,
    expand_elapsed_ms: Option<f32>,
    timer_interval_ms: u32,
) -> bool {
    if metrics.last_present_ms != 0 {
        let gap = now_ms.saturating_sub(metrics.last_present_ms);
        metrics.frame_gap_ms = gap;
        metrics.max_frame_gap_ms = metrics.max_frame_gap_ms.max(gap);
    }
    metrics.last_present_ms = now_ms;
    metrics.draw_ms = draw_ms;
    metrics.max_draw_ms = metrics.max_draw_ms.max(draw_ms);
    metrics.present_ms = present_ms;
    metrics.max_present_ms = metrics.max_present_ms.max(present_ms);
    metrics.frames = metrics.frames.saturating_add(1);
    metrics.last_timer_interval_ms = timer_interval_ms;
    if let Some(ms) = expand_elapsed_ms {
        metrics.expand_first_frame_ms = ms;
        true
    } else {
        false
    }
}

/// Unified refresh cadence (ms). High rate (16 ms) wins whenever an overlay
/// is active, a spring/gaze/echo is moving or the shell is mid expand/collapse;
/// once settled the tick falls back to low-power / idle-animation / status.
fn island_target_interval_ms(
    high_rate: bool,
    animating: bool,
    low_power: bool,
    idle_idle: bool,
) -> u32 {
    if high_rate {
        ISLAND_ANIM_INTERVAL_MS
    } else if low_power {
        ISLAND_LOW_POWER_INTERVAL_MS
    } else if animating {
        if idle_idle {
            // Steady resting Idle backoff: no overlay/transition/hover/gaze
            // spring is active, so 33 ms (30 FPS) is enough for the slow
            // breathing/gaze script while active micro-expressions stay at
            // 16 ms through `needs_high_rate`.
            ISLAND_IDLE_REST_INTERVAL_MS
        } else {
            ISLAND_ANIM_INTERVAL_MS
        }
    } else {
        ISLAND_STATUS_INTERVAL_MS
    }
}

fn island_host_size_dip(max_width_dip: f32) -> (f32, f32) {
    (
        (max_width_dip + 120.0).clamp(300.0, 520.0),
        ISLAND_WINDOW_HEIGHT_DIP,
    )
}

fn island_window_rect(monitor: &MonitorRect, max_width_dip: f32) -> RECT {
    island_window_rect_docked(monitor, max_width_dip, DockEdge::Top, 0.5, false)
}

fn island_window_rect_docked(
    monitor: &MonitorRect,
    max_width_dip: f32,
    edge: DockEdge,
    offset: f32,
    flush_edge: bool,
) -> RECT {
    let scale = monitor.dpi.max(96) as f32 / 96.0;
    let (width_dip, height_dip) = island_host_size_dip(max_width_dip);
    let width = (width_dip * scale).round() as i32;
    let height = (height_dip * scale).round() as i32;
    let gap = if flush_edge {
        0
    } else {
        (2.0 * scale).round() as i32
    };
    dock::docked_window_rect(monitor, width, height, edge, offset, gap)
}

/// Current island main/second capsule rectangles in client physical pixels,
/// derived purely from the animated spring values. Width/height/radius/padding
/// all interpolate physically; the host HWND itself never resizes per frame.
pub fn client_island_rects(
    surface_width: u32,
    surface_height: u32,
    dpi: u32,
    springs: &IslandSprings,
    top_dip: f32,
) -> (RECT, RECT) {
    client_island_rects_docked(
        surface_width,
        surface_height,
        dpi,
        springs,
        top_dip,
        DockEdge::Top,
    )
}

/// Edge-aware placement of the visible shell inside the fixed host box. The
/// box itself is positioned by `dock::docked_window_rect`, so Top/Bottom keep
/// the capsule horizontal and Left/Right pin it flush to that side (vertical
/// compact form when collapsed).
pub fn client_island_rects_docked(
    surface_width: u32,
    surface_height: u32,
    dpi: u32,
    springs: &IslandSprings,
    margin_dip: f32,
    edge: DockEdge,
) -> (RECT, RECT) {
    let scale = dpi.max(96) as f32 / 96.0;
    let main_w = (springs.main_width.value.max(0.0) * scale).max(0.0);
    let second_w = (springs.second_width.value.max(0.0) * scale).max(0.0);
    let gap = if second_w > 0.5 {
        (springs.gap.value.max(0.0) * scale).max(0.0)
    } else {
        0.0
    };
    let total_w = main_w + if second_w > 0.5 { gap + second_w } else { 0.0 };
    let margin = margin_dip * scale;
    let height = (springs.height.value.max(0.5) * scale).max(1.0);
    let surface_w = surface_width as f32;
    let surface_h = surface_height as f32;
    let centered_left = (surface_w - total_w) * 0.5;
    let centered_top = (surface_h - height) * 0.5;
    // Side-docked horizontal cards slide inward as they expand so the right
    // end (and its spectrum column / rounded corner) never sits flush against
    // the screen edge; resident vertical pills keep hugging the edge (mix=0).
    let side_expand_inset = if edge.is_vertical() {
        ISLAND_SIDE_DOCK_EXPAND_INSET_DIP * springs.expanded_mix.value.clamp(0.0, 1.0) * scale
    } else {
        0.0
    };
    let (left, top) = match edge {
        DockEdge::Top => {
            let limit = ((surface_w - total_w) * 0.5 - 2.0 * scale).max(0.0);
            let dodge = (springs.dodge_x.value * scale).clamp(-limit, limit);
            (centered_left + dodge, margin)
        }
        DockEdge::Bottom => {
            let limit = ((surface_w - total_w) * 0.5 - 2.0 * scale).max(0.0);
            let dodge = (springs.dodge_x.value * scale).clamp(-limit, limit);
            (centered_left + dodge, surface_h - margin - height)
        }
        DockEdge::Left => ((margin + side_expand_inset).max(margin), centered_top),
        DockEdge::Right => (
            (surface_w - margin - side_expand_inset - total_w).max(margin),
            centered_top,
        ),
    };
    let main = RECT {
        left: left.round() as i32,
        top: top.round() as i32,
        right: (left + main_w).round() as i32,
        bottom: (top + height).round() as i32,
    };
    let second = if second_w > 0.5 {
        let second_left = left + main_w + gap;
        RECT {
            left: second_left.round() as i32,
            top: top.round() as i32,
            right: (second_left + second_w).round() as i32,
            bottom: (top + height).round() as i32,
        }
    } else {
        RECT::default()
    };
    (main, second)
}

/// Action segment rectangles inside the expanded dual card's left column
/// (client physical px). Segments are tightly abutted inside one compact
/// segmented capsule (28 DIP high), aligned under the title column.
pub fn expanded_action_rects(main: RECT, count: usize, dpi: u32) -> Vec<RECT> {
    if count == 0 {
        return Vec::new();
    }
    let scale = dpi.max(96) as f32 / 96.0;
    let pad_x = 14.0 * scale;
    let pad_bottom = 8.0 * scale;
    let height = 28.0 * scale;
    // The segmented capsule spans the full safe width of the left column.
    let anchor_left = main.left as f32 + pad_x;
    let available = ((main.right as f32 - pad_x) - anchor_left).max(1.0);
    let width = (available / count as f32).max(1.0);
    let top = main.bottom as f32 - pad_bottom - height;
    let mut rects = Vec::with_capacity(count);
    for index in 0..count {
        let left = anchor_left + index as f32 * width;
        rects.push(RECT {
            left: left.round() as i32,
            top: top.round() as i32,
            right: (left + width).round() as i32,
            bottom: (top + height).round() as i32,
        });
    }
    rects
}

/// Action button rects for Expanded-Single: a horizontal row anchored to the
/// right edge of the single expanded capsule, vertically centered.
pub fn single_expanded_action_rects(main: RECT, count: usize, dpi: u32) -> Vec<RECT> {
    if count == 0 {
        return Vec::new();
    }
    let scale = dpi.max(96) as f32 / 96.0;
    let pad_right = 16.0 * scale;
    let gap = 6.0 * scale;
    let width = 62.0 * scale;
    let height = 28.0 * scale;
    let total = width * count as f32 + gap * (count.saturating_sub(1)) as f32;
    let left = main.right as f32 - pad_right - total;
    let top = main.top as f32 + ((main.bottom - main.top) as f32 - height) * 0.5;
    let mut rects = Vec::with_capacity(count);
    for index in 0..count {
        let x = left + index as f32 * (width + gap);
        rects.push(RECT {
            left: x.round() as i32,
            top: top.round() as i32,
            right: (x + width).round() as i32,
            bottom: (top + height).round() as i32,
        });
    }
    rects
}

/// Right-side indicator slot widths (DIP) for the resident capsule. Media
/// gets the widest slot so its 7 spectrum bars can breathe; Progress uses a
/// medium liquid bar; Alert/glyph use a compact 20 DIP slot.
fn resident_indicator_slot_dip(kind: EventKind) -> f32 {
    match kind {
        EventKind::Media => RESIDENT_MEDIA_SLOT_DIP,
        EventKind::Progress => RESIDENT_PROGRESS_SLOT_DIP,
        _ => RESIDENT_GLYPH_SLOT_DIP,
    }
}

/// Width-aware action rectangles shared by renderer and hit-testing. When the
/// card is too narrow for the event's slots, the action row drops out as a
/// whole so invisible buttons never remain clickable.
fn expanded_action_rects_for(event: &IslandEvent, main: RECT, count: usize, dpi: u32) -> Vec<RECT> {
    let width_dip = rect_width(&main) as f32 * 96.0 / dpi.max(96) as f32;
    if !slot_plan(event.kind, true, width_dip).actions {
        return Vec::new();
    }
    if event.kind.uses_expanded_dual() {
        expanded_action_rects(main, count, dpi)
    } else {
        single_expanded_action_rects(main, count, dpi)
    }
}

/// Local hit-test: active content only, never the transparent host padding.
pub fn point_hits_island(point: POINT, main: RECT, second: RECT, active: bool) -> bool {
    active && (point_in_rect(&main, point) || point_in_rect(&second, point))
}

/// Same as [`point_hits_island`] with a small DPI-scaled edge tolerance used
/// by Idle hover/press feedback. The window region already pads the visible
/// capsule by 3 DIP; the rest of the host window stays fully click-through.
pub fn point_hits_island_with_tolerance(
    point: POINT,
    main: RECT,
    second: RECT,
    tolerance_px: i32,
    active: bool,
) -> bool {
    if !active {
        return false;
    }
    let tolerance = tolerance_px.max(0);
    let near = |rect: RECT| -> bool {
        rect_width(&rect) > 0
            && rect_height(&rect) > 0
            && point.x >= rect.left - tolerance
            && point.x < rect.right + tolerance
            && point.y >= rect.top - tolerance
            && point.y < rect.bottom + tolerance
    };
    near(main) || (rect_width(&second) > 1 && near(second))
}

/// Removes self-descriptive/demo subtitles (e.g. “灵动岛青蓝发光胶囊·眼部
/// 表情”) from rendered detail text; real context such as copied-text
/// previews, artist names, sync percentages or shortcut labels is preserved.
pub fn island_visible_detail(detail: &str) -> &str {
    let trimmed = detail.trim();
    if trimmed.is_empty() {
        return "";
    }
    const SELF_DESCRIPTIVE: [&str; 5] =
        ["青蓝发光胶囊", "眼部表情", "眼部精修", "动态岛", "发光胶囊"];
    if SELF_DESCRIPTIVE
        .iter()
        .any(|needle| trimmed.contains(needle))
    {
        ""
    } else {
        trimmed
    }
}

fn estimate_text_width_dip(text: &str, size_dip: f32) -> f32 {
    let mut width = 0.0;
    for character in text.chars().take(64) {
        let wide = character as u32 >= 0x2E80;
        width += if wide { size_dip } else { size_dip * 0.56 };
    }
    width
}

impl DesktopApp {
    // ── Lifecycle ──────────────────────────────────────────────────────────

    pub(crate) fn island_init(&mut self) {
        crate::island::restore_legacy_taskbar_lease_once();
        self.island = IslandHost::default();
        let mut settings = IslandSettings::load();
        settings.normalize();
        self.island.settings = settings;
        if self.island.settings.enabled {
            self.island_start();
        }
        let settings = self.island.settings.clone();
        write_diagnostic_log_entry(
            &format!(
                "Island initialized enabled={} monitor={} theme={} hwnd={:?}",
                settings.enabled, settings.monitor, settings.theme, self.island.hwnd
            ),
            DiagnosticLogLevel::Info,
        );
    }

    pub(crate) fn island_toggle(&mut self) {
        if self.island.settings.enabled || window_valid(self.island.hwnd) {
            self.island.settings.enabled = false;
            self.island.settings.save();
            self.island_shutdown();
            write_diagnostic_log_entry("Island toggled OFF", DiagnosticLogLevel::Info);
        } else {
            self.island.settings.enabled = true;
            self.island.settings.normalize();
            self.island.settings.save();
            self.island_start();
            write_diagnostic_log_entry("Island toggled ON", DiagnosticLogLevel::Info);
        }
        self.invalidate_desktop_menu_state();
    }

    fn invalidate_desktop_menu_state(&self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation; harmless when not visible.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub(crate) fn island_reload_settings(&mut self) {
        let mut next = IslandSettings::load();
        next.normalize();
        let previous = self.island.settings.clone();
        let running = window_valid(self.island.hwnd);
        if !next.enabled {
            self.island.settings = next;
            self.island.settings.save();
            if running {
                self.island_shutdown();
            }
            return;
        }
        if !running {
            self.island.settings = next;
            self.island.settings.save();
            self.island_start();
            return;
        }
        let theme_changed = next.theme != previous.theme || next.low_power != previous.low_power;
        let telemetry_changed = next.show_media != previous.show_media;
        let monitor_changed = next.monitor != previous.monitor;
        let width_changed = next.max_width_dip != previous.max_width_dip;
        let auto_hide_changed = next.auto_hide_idle != previous.auto_hide_idle;
        let hover_changed = next.hover_expand != previous.hover_expand;
        let mute_changed = next.mute != previous.mute;
        let dodge_changed = next.dodge_pointer != previous.dodge_pointer;
        let widgets_changed = next.left_compact_widget != previous.left_compact_widget
            || next.right_compact_widget != previous.right_compact_widget
            || next.show_weather != previous.show_weather;
        let weather_widget_changed =
            next.weather_widget_active() != previous.weather_widget_active() || widgets_changed;
        let reduced_changed = next.reduced_motion != previous.reduced_motion;
        let game_mode_changed = next.game_mode != previous.game_mode;
        self.island.settings = next;
        self.island
            .model
            .set_easter_eggs_enabled(self.island.settings.easter_eggs);
        self.island
            .model
            .set_reduced_motion(self.island.settings.effective_reduced_motion());
        if widgets_changed {
            self.island.last_compact_widget_poll_ms = 0;
            self.island.compact_widgets = compact_widgets::CompactWidgets::default();
        }
        if weather_widget_changed {
            self.island.last_weather_poll_ms = 0;
        }
        if reduced_changed {
            self.island.frame_clock_active = false;
            self.island.frame_clock.set_active(false);
        }
        if game_mode_changed {
            self.island.game_mode_active = false;
            self.island.last_game_hud_poll_ms = 0;
            self.island.last_secondary_poll_ms = 0;
            self.island.last_compact_widget_poll_ms = 0;
            self.island.last_weather_poll_ms = 0;
        }
        if dodge_changed && !self.island.settings.dodge_pointer {
            self.island.model.dodge_hold_until_ms = 0;
            self.island.model.springs.dodge_x.set_target(0.0);
        }
        if telemetry_changed || widgets_changed || game_mode_changed {
            self.island_restart_telemetry();
        }
        if theme_changed {
            let _ = self.island_refresh_theme(true);
        }
        let dock_edge =
            DockEdge::from_str(&self.island.settings.dock_edge).unwrap_or(DockEdge::Top);
        self.island.model.set_dock_vertical(dock_edge.is_vertical());
        if monitor_changed || width_changed || auto_hide_changed {
            let _ = self.island_reposition();
        }
        if auto_hide_changed && !self.island.settings.auto_hide_idle {
            self.island.model.set_idle_hidden(false);
        }
        if hover_changed && !self.island.settings.hover_expand {
            self.island.model.set_idle_hover(false);
            self.island.model.set_idle_pressed(false);
            self.island.model.gaze.clear_target();
        }
        if mute_changed {
            let now = IslandHost::now_ms();
            if self.island.settings.mute {
                self.island.model.clear_events(now);
                self.island.hovered = false;
                self.island.hover_action = None;
                self.island.backdrop.set_visible(false);
            }
            self.island
                .model
                .set_expression_dormant(self.island.settings.mute);
        }
        self.island.last_signature.clear();
        self.island.last_render_ms = 0;
        self.island_invalidate();
        write_diagnostic_log_entry("Island settings reloaded", DiagnosticLogLevel::Info);
    }

    fn island_timer_target(&self) -> HWND {
        if !self.control_hwnd.0.is_null() {
            self.control_hwnd
        } else {
            self.island.hwnd
        }
    }

    fn island_restart_telemetry(&mut self) {
        if let Some(mut hub) = self.island.hub.take() {
            hub.stop_all();
        }
        let config =
            telemetry_config_for_island(&self.island.settings, self.island.game_mode_active);
        let any_provider = (self.island.settings.show_media && !self.island.game_mode_active)
            || config.cpu_enabled
            || config.memory_enabled
            || config.gpu_enabled
            || config.fps_enabled
            || config.temperature_enabled
            || config.battery_enabled
            || config.network_enabled;
        if !any_provider {
            return;
        }
        let target = self.island_timer_target();
        let on_dirty = notify_callback(target, ISLAND_REFRESH_MESSAGE);
        self.island.hub = Some(TelemetryHub::start(config, on_dirty));
    }

    pub(crate) fn island_start(&mut self) {
        if window_valid(self.island.hwnd) {
            return;
        }
        self.island.settings.normalize();
        let class = wide_z(ISLAND_WINDOW_CLASS_NAME);
        let title = wide_z("NeatPane Dynamic Island");
        let ex_style =
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST;
        // SAFETY: creates the never-activating island host owned by this app.
        let created = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(self.instance),
                Some(self as *mut Self as *const core::ffi::c_void),
            )
        };
        let Ok(hwnd) = created else {
            write_diagnostic_log_entry("Island CreateWindowExW failed", DiagnosticLogLevel::Error);
            self.island.settings.enabled = false;
            self.island.settings.save();
            return;
        };
        self.island.hwnd = hwnd;
        self.island.backdrop =
            crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new();
        let backdrop_ready = self.island.backdrop.initialize_popup(hwnd, true, true);
        self.island.backdrop_available = backdrop_ready;
        if !backdrop_ready {
            write_diagnostic_log_entry(
                &format!(
                    "Island native backdrop unavailable: {}",
                    self.island.backdrop.last_error()
                ),
                DiagnosticLogLevel::Warning,
            );
        }
        self.island.model = crate::island::model::IslandModel::default();
        self.island
            .model
            .set_history(crate::island::model::load_history_file());
        self.island.history_revision_saved = self.island.model.history_revision;
        self.island.shell_fallback_mix = 1.0;
        self.island.model.max_width_dip = self.island.settings.max_width_dip as f32;
        self.island
            .model
            .set_easter_eggs_enabled(self.island.settings.easter_eggs);
        self.island
            .model
            .set_reduced_motion(self.island.settings.effective_reduced_motion());
        self.island.compact_widgets = compact_widgets::CompactWidgets::default();
        self.island.last_compact_widget_poll_ms = 0;
        self.island.game_mode_active = false;
        self.island.game_hud = compact_widgets::resolve_game_hud(&CompactWidgetInputs::default());
        self.island.last_game_hud_poll_ms = 0;
        self.island.frame_clock_active = false;
        self.island.frame_clock_armed_ms = 0;
        self.island.last_frame_message_ms = 0;
        self.island.frame_clock.start(hwnd, ISLAND_FRAME_MESSAGE);
        let dock_edge =
            DockEdge::from_str(&self.island.settings.dock_edge).unwrap_or(DockEdge::Top);
        self.island.model.set_dock_vertical(dock_edge.is_vertical());
        self.island.drag_pending = false;
        self.island.drag_active = false;
        self.island.game_pointer_down = false;
        self.island
            .model
            .set_expression_dormant(self.island.settings.mute);
        let _ = self.island_refresh_theme(true);
        let _ = self.island_reposition();
        let _ = self.island_ensure_formats();
        // SAFETY: baseline clipboard sequence prevents a startup toast for old content.
        self.island.last_clipboard_seq = unsafe { GetClipboardSequenceNumber() };
        self.island.last_clipboard_text.clear();
        self.island.screenshot_dir = screenshot_dir();
        self.island.last_screenshot_mtime = self
            .island
            .screenshot_dir
            .as_ref()
            .and_then(latest_screenshot)
            .map(|(time, _)| time);
        self.island.last_foreground_hwnd = unsafe { GetForegroundWindow() };
        self.island_restart_telemetry();
        // SAFETY: plain timer registration on the stable control window.
        unsafe {
            let target = self.island_timer_target();
            SetTimer(
                Some(target),
                ISLAND_TIMER_ID,
                ISLAND_STATUS_INTERVAL_MS,
                None,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        self.island.timer_interval_ms = ISLAND_STATUS_INTERVAL_MS;
        self.island.visible = true;
        self.island.fullscreen_hidden = false;
        self.island_invalidate();
        let _ = self.render_island_frame();
        if self.island.spectrum.is_none() {
            // Real system-audio WASAPI loopback + FFT band tap for the bars.
            self.island.spectrum = Some(crate::island::spectrum::SpectrumTap::start());
        }
        write_diagnostic_log_entry(
            &format!(
                "Island started hwnd={hwnd:?} dpi={} rect={:?}",
                self.island.dpi, self.island.window_rect
            ),
            DiagnosticLogLevel::Info,
        );
    }

    pub(crate) fn island_shutdown(&mut self) {
        let timer_owner = self.island_timer_target();
        if !timer_owner.0.is_null() {
            // SAFETY: kills the island timer if it was set.
            unsafe {
                let _ = KillTimer(Some(timer_owner), ISLAND_TIMER_ID);
            }
        }
        if !self.island.hwnd.0.is_null() {
            // SAFETY: kills any timer registered on the island window itself.
            unsafe {
                let _ = KillTimer(Some(self.island.hwnd), ISLAND_TIMER_ID);
            }
        }
        self.island.frame_clock.set_active(false);
        self.island.frame_clock.stop();
        self.island.frame_clock_active = false;
        self.island.frame_clock_armed_ms = 0;
        self.island.last_frame_message_ms = 0;
        if self.island.model.history_revision != self.island.history_revision_saved {
            self.island.history_revision_saved = self.island.model.history_revision;
            if let Err(error) = crate::island::model::save_history_file(self.island.model.history())
            {
                write_diagnostic_log_entry(
                    &format!("Island history save failed: {error}"),
                    DiagnosticLogLevel::Warning,
                );
            }
        }
        if let Some(mut hub) = self.island.hub.take() {
            hub.stop_all();
        }
        self.island.backdrop.reset();
        self.island.backdrop_available = false;
        self.island.surface = None;
        self.island.visual = None;
        self.island.target = None;
        self.island.surface_width = 0;
        self.island.surface_height = 0;
        let hwnd = self.island.hwnd;
        self.island.hwnd = HWND::default();
        if window_valid(hwnd) {
            // SAFETY: destroys the island host owned by this app.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        self.island.visible = false;
        self.island.fullscreen_hidden = false;
        self.island.hovered = false;
        self.island.drag_pending = false;
        self.island.drag_active = false;
        self.island.game_pointer_down = false;
        self.island.model = crate::island::model::IslandModel::default();
        self.island.timer_interval_ms = 0;
    }

    // ── Geometry / theme / surface ────────────────────────────────────────

    fn island_allowed_width_dip(&self, monitor: &MonitorRect) -> f32 {
        let scale = monitor.dpi.max(96) as f32 / 96.0;
        let work_width_dip = rect_width(&monitor.work) as f32 / scale;
        (work_width_dip - crate::island::model::SAFE_MARGIN_DIP * 2.0)
            .min(self.island.settings.max_width_dip as f32)
            .max(160.0)
    }

    fn island_reposition(&mut self) -> bool {
        let hwnd = self.island.hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        // Persisted dock placement pins the island to its saved monitor
        // (keyed by monitor work area + DPI) even if the monitor policy would
        // pick another screen; "reset to top center" clears the key.
        let stored_monitor = if self.island.settings.dock_monitor.is_empty() {
            None
        } else {
            query_monitor_by_key(&self.island.settings.dock_monitor)
        };
        let Some(monitor) =
            stored_monitor.or_else(|| query_target_monitor(&self.island.settings.monitor, hwnd))
        else {
            return false;
        };
        let max_width = self.island_allowed_width_dip(&monitor);
        let dock_edge =
            DockEdge::from_str(&self.island.settings.dock_edge).unwrap_or(DockEdge::Top);
        let dock_offset = dock::clamp_offset(self.island.settings.dock_offset);
        let rect = island_window_rect_docked(
            &monitor,
            max_width,
            dock_edge,
            dock_offset,
            self.island.settings.auto_hide_idle
                || self.island.model.idle_hidden
                || self.island.model.manual_hidden
                || self.island.model.drag_hide,
        );
        let old_rect = self.island.window_rect;
        let old_dpi = self.island.dpi;
        let old_monitor = self.island.monitor;
        self.island.monitor = Some(monitor);
        self.island.dpi = monitor.dpi;
        self.island.window_rect = rect;
        self.island.model.max_width_dip = max_width;
        self.island.model.set_dock_vertical(dock_edge.is_vertical());
        let rect_changed = !rects_equal(&old_rect, &rect)
            || old_dpi != monitor.dpi
            || old_monitor != Some(monitor);
        if rect_changed || self.island.surface_width == 0 {
            let insert_after = if self.island.fullscreen_hidden {
                HWND_NOTOPMOST
            } else {
                HWND_TOPMOST
            };
            // SAFETY: plain placement; never activates the island window.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(insert_after),
                    rect.left,
                    rect.top,
                    rect_width(&rect),
                    rect_height(&rect),
                    SWP_NOACTIVATE,
                );
            }
            if self.island.backdrop.is_available() {
                self.island
                    .backdrop
                    .set_popup_topmost(!self.island.fullscreen_hidden);
                self.island.backdrop.reattach(hwnd);
            }
            // SAFETY: plain DPI query on the live island window.
            let window_dpi = unsafe { GetDpiForWindow(hwnd) };
            if window_dpi != 0 && window_dpi != self.island.dpi {
                self.island.dpi = window_dpi;
            }
            self.island.surface = None;
            self.island.surface_width = 0;
            self.island.surface_height = 0;
            self.island.formats = None;
            self.island.formats_dpi = 0;
        }
        rect_changed
    }

    fn island_refresh_theme(&mut self, force_probe: bool) -> bool {
        let stale = self
            .island
            .last_wallpaper_probe
            .map(|probe| probe.elapsed().as_secs() >= 20)
            .unwrap_or(true);
        if force_probe || stale {
            self.island.last_wallpaper_probe = Some(Instant::now());
            let tone = sample_top_wallpaper_tone();
            self.island.wallpaper_busy = tone.map(|tone| tone.busyness()).unwrap_or(0.0);
            self.island.wallpaper_light = tone
                .map(|tone| light_theme_for_luminance(tone.luminance))
                .or(self.island.wallpaper_light);
        }
        let follow_light = self.is_light_content_theme();
        let system_light = crate::app::app_context_commands::is_windows_app_light_theme_enabled();
        let tokens = resolve_theme(
            &self.island.settings.theme,
            follow_light,
            system_light,
            self.island.wallpaper_light,
        );
        if tokens != self.island.tokens {
            self.island.tokens = tokens;
            self.island.last_signature.clear();
            let hwnd = self.island.hwnd;
            if window_valid(hwnd) {
                crate::island::backdrop::apply_material_attributes(hwnd, tokens.light);
            }
            true
        } else {
            false
        }
    }

    fn island_ensure_formats(&mut self) -> bool {
        let dpi = self.island.dpi.max(96);
        if self.island.formats.is_none() || self.island.formats_dpi != dpi {
            self.island.formats = self
                .dwrite_factory
                .as_ref()
                .and_then(|factory| IslandTextFormats::create(factory, dpi));
            self.island.formats_dpi = dpi;
            return true;
        }
        false
    }

    pub(crate) fn island_invalidate(&self) {
        let hwnd = self.island.hwnd;
        if self.island.visible && !self.island.fullscreen_hidden && window_valid(hwnd) {
            // SAFETY: plain invalidation of the island host.
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    fn island_ensure_surface(&mut self) -> bool {
        let hwnd = self.island.hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        let mut client = RECT::default();
        // SAFETY: `client` is writable.
        if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
            return false;
        }
        let width = (client.right - client.left).max(1) as u32;
        let height = (client.bottom - client.top).max(1) as u32;
        if self.island.surface.is_some()
            && self.island.surface_width == width
            && self.island.surface_height == height
        {
            return true;
        }
        let Some(device) = self.dcomp_device.clone() else {
            return false;
        };
        if self.island.target.is_none() {
            // SAFETY: creates the composition target for the island host.
            let Ok(target) = (unsafe { device.CreateTargetForHwnd(hwnd, false) }) else {
                return false;
            };
            // SAFETY: creates a root visual.
            let Ok(visual) = (unsafe { device.CreateVisual() }) else {
                return false;
            };
            // SAFETY: sets the root visual on the live target.
            if unsafe { target.SetRoot(&visual) }.is_err() {
                return false;
            }
            self.island.target = Some(target);
            self.island.visual = Some(visual);
        }
        // SAFETY: creates the premultiplied composition surface.
        let surface = unsafe {
            device.CreateSurface(
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        };
        let Ok(surface) = surface else {
            return false;
        };
        let Some(visual) = self.island.visual.as_ref() else {
            return false;
        };
        // SAFETY: binds the surface to the island visual.
        if unsafe { visual.SetContent(&surface) }.is_err() {
            return false;
        }
        self.island.surface = Some(surface);
        self.island.surface_width = width;
        self.island.surface_height = height;
        // SAFETY: commits the live composition device.
        if let Err(error) = unsafe { self.commit_composition_frame() } {
            write_diagnostic_log_entry(
                &format!("Island commit failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
            return false;
        }
        true
    }

    /// Restricts OS hit-testing to the visible island body itself (active
    /// capsule or Idle moon anchor). The host window is intentionally larger
    /// than the capsule (to hold shadow and morphing frames without resizing
    /// the HWND); without a window region that padding becomes a cross-process
    /// drag dead zone over the top-center of other windows. The island body
    /// itself always stays interactive so clicks and drags never fall through
    /// to the window underneath.
    fn island_sync_input_region(&mut self) {
        let hwnd = self.island.hwnd;
        if !window_valid(hwnd) {
            return;
        }
        if !self.island.visible || self.island.fullscreen_hidden {
            return;
        }
        let (main, second) = self.island_content_rects();
        self.island.input_region_main = main;
        self.island.input_region_second = second;
        // Visual outline and hit/Region tolerance are separated:
        // - visual silhouette = unified_island_body + D2D antialiased shell;
        // - region envelope = island_shell_geometry exact rect once springs
        //   settle, or a quantized outward envelope while morphing (always
        //   covers the visible body, rebuilt at most every 8 px of growth and
        //   never shrunk mid-animation).
        let geometry = island_shell_geometry(
            main,
            second,
            self.island.model.springs.radius.value,
            self.island.dpi.max(96),
        );
        let settled = self.island.model.springs.shell_is_settled();
        let applied = self.island.applied_region_rect;
        let Some(body) = next_applied_region(
            geometry.region_rect,
            applied,
            settled,
            ISLAND_REGION_QUANTUM_PX,
        ) else {
            return;
        };
        // Corner diameter stays tied to the shared shell radius while the
        // transition envelope spans old + new anchors; inflating it by the
        // envelope growth would clip the moving capsule into an oval/wedge.
        // Flush-docked shells square off the corners touching the work-area
        // edge, so their region is a plain rectangle (corner marker 0) to
        // avoid clipping the square corners back into arcs.
        let flush = self.island_shell_flush_edges(geometry.visual_body);
        let corner = if flush.any() {
            0
        } else {
            region_corner_diameter_px(&geometry)
        };
        if rects_equal(&body, &applied) && corner == self.island.applied_region_corner {
            return;
        }
        // SAFETY: creates a GDI region for the unified island body.
        let region = unsafe {
            if flush.any() {
                CreateRectRgn(body.left, body.top, body.right, body.bottom)
            } else {
                CreateRoundRectRgn(body.left, body.top, body.right, body.bottom, corner, corner)
            }
        };
        if region.0.is_null() {
            return;
        }
        // SAFETY: on success the system owns the region. `false` avoids a
        // redundant synchronous redraw; DComp presents the frame itself.
        if unsafe { SetWindowRgn(hwnd, Some(region), false) } == 0 {
            // SAFETY: the system rejected the region, so it is still ours.
            unsafe {
                let _ = DeleteObject(region.into());
            }
            return;
        }
        self.island.applied_region_rect = body;
        self.island.applied_region_corner = corner;
        self.island.frame_metrics.region_rebuilds =
            self.island.frame_metrics.region_rebuilds.saturating_add(1);
    }

    fn island_content_rects(&self) -> (RECT, RECT) {
        let edge = DockEdge::from_str(&self.island.settings.dock_edge).unwrap_or(DockEdge::Top);
        let hidden_mix = self.island.model.springs.hidden_mix.value.clamp(0.0, 1.0);
        client_island_rects_docked(
            self.island.surface_width,
            self.island.surface_height,
            self.island.dpi.max(96),
            &self.island.model.springs,
            ISLAND_TOP_DIP * (1.0 - hidden_mix),
            edge,
        )
    }

    /// Resolves which shell edges sit flush against the active monitor work
    /// area. Shell rects are client-space; monitor bounds are screen-space.
    fn island_shell_flush_edges(&self, shell: RECT) -> IslandFlushEdges {
        let Some(monitor) = self.island.monitor else {
            return IslandFlushEdges::default();
        };
        let screen_shell = RECT {
            left: shell.left + self.island.window_rect.left,
            top: shell.top + self.island.window_rect.top,
            right: shell.right + self.island.window_rect.left,
            bottom: shell.bottom + self.island.window_rect.top,
        };
        island_flush_edges(
            screen_shell,
            monitor.work,
            dip_to_px(1, self.island.dpi.max(96)),
        )
    }

    fn island_hit_test_client(&self, point: POINT) -> bool {
        if !self.island.visible || self.island.fullscreen_hidden {
            return false;
        }
        // Same geometry function as SetWindowRgn / backdrop / shell: every
        // pixel inside the window region is interactive (no visible-but-dead
        // edge) and nothing outside it is.
        let (main, second) = self.island_content_rects();
        let geometry = island_shell_geometry(
            main,
            second,
            self.island.model.springs.radius.value,
            self.island.dpi.max(96),
        );
        point_in_rect(&geometry.region_rect, point)
    }

    // ── Rendering ─────────────────────────────────────────────────────────

    fn render_island_frame(&mut self) -> bool {
        if self.island.formats.is_none() {
            let _ = self.island_ensure_formats();
        }
        let Some(_) = self.island.formats.as_ref() else {
            if !self.island.render_error_logged {
                self.island.render_error_logged = true;
                write_diagnostic_log_entry(
                    &format!(
                        "Island text formats unavailable (dwrite={})",
                        self.dwrite_factory.is_some()
                    ),
                    DiagnosticLogLevel::Warning,
                );
            }
            return false;
        };
        if !self.island_ensure_surface() {
            if !self.island.render_error_logged {
                self.island.render_error_logged = true;
                write_diagnostic_log_entry(
                    "Island surface unavailable",
                    DiagnosticLogLevel::Warning,
                );
            }
            return false;
        }
        let Some(surface) = self.island.surface.clone() else {
            return false;
        };
        self.island.render_error_logged = false;
        let (main, second) = self.island_content_rects();
        self.island_sync_input_region();
        let dpi = self.island.dpi.max(96);
        let scale = dpi as f32 / 96.0;
        let radius = island_visual_radius_px(self.island.model.springs.radius.value, dpi);

        let mut update_offset = POINT::default();
        // SAFETY: draws into the live composition surface.
        let context: windows::Win32::Graphics::Direct2D::ID2D1DeviceContext =
            match unsafe { surface.BeginDraw(None, &mut update_offset) } {
                Ok(context) => context,
                Err(error) => {
                    write_diagnostic_log_entry(
                        &format!("Island BeginDraw failed: {error}"),
                        DiagnosticLogLevel::Warning,
                    );
                    return false;
                }
            };
        let now_ms = IslandHost::now_ms();
        let draw_started = Instant::now();
        let result = (|| -> windows::core::Result<()> {
            // SAFETY: configuring the draw context for physical pixels.
            unsafe {
                context.SetDpi(96.0, 96.0);
                context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
                context.SetTransform(&Matrix3x2::translation(
                    update_offset.x as f32,
                    update_offset.y as f32,
                ));
                // Per-primitive AA for the rounded shell/strokes + grayscale
                // text AA keeps sub-pixel edges clean without colored fringes.
                context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                if let Some(params) = self
                    .island
                    .formats
                    .as_ref()
                    .and_then(|formats| formats.rendering_params.as_ref())
                {
                    context.SetTextRenderingParams(params);
                }
                context.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
            }
            let target: ID2D1RenderTarget = context.cast()?;
            self.draw_island_content(&target, main, second, dpi, now_ms);
            // SAFETY: restores identity before ending the draw.
            unsafe {
                context.SetTransform(&Matrix3x2::identity());
            }
            Ok(())
        })();
        if let Err(error) = result {
            write_diagnostic_log_entry(
                &format!("Island render failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
            // SAFETY: always balance BeginDraw.
            let _ = unsafe { surface.EndDraw() };
            return false;
        }
        // SAFETY: ends the composition draw.
        if let Err(error) = unsafe { surface.EndDraw() } {
            write_diagnostic_log_entry(
                &format!("Island EndDraw failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
            return false;
        }
        let draw_ms = draw_started.elapsed().as_secs_f32() * 1000.0;
        let present_started = Instant::now();
        // Same-present ordering: surface is drawn, backdrop panel is updated
        // in place (reusing its SpriteVisual, no per-frame recreate), then the
        // DComp visual is committed, so blur and shell never lag each other.
        self.island_sync_backdrop_panel(main, second, radius, scale);
        // SAFETY: commits the composition frame.
        if let Err(error) = unsafe { self.commit_composition_frame() } {
            write_diagnostic_log_entry(
                &format!("Island commit failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
            return false;
        }
        let present_ms = present_started.elapsed().as_secs_f32() * 1000.0;
        self.island.last_render_ms = now_ms;
        let expand_elapsed = self
            .island
            .expand_requested_at
            .take()
            .map(|started| started.elapsed().as_secs_f32() * 1000.0);
        self.island.frame_metrics.backdrop_placement_syncs = self.island.backdrop.placement_syncs;
        self.island.frame_metrics.backdrop_panel_reuses = self.island.backdrop.panel_reuses;
        let completed_expand = record_frame_metrics(
            &mut self.island.frame_metrics,
            now_ms,
            draw_ms,
            present_ms,
            expand_elapsed,
            self.island.timer_interval_ms,
        );
        let metrics = &self.island.frame_metrics;
        if completed_expand && island_diag_log_enabled() {
            write_diagnostic_log_entry(
                    &format!(
                        "Island perf expand_first_frame_ms={:.2} draw_ms={:.2} present_ms={:.2} gap_ms={} sig_rebuilds={} region_rebuilds={} backdrop_reuse={} interval_ms={} hover_enter_delay_ms={} press_scale={:.2} focus_clears={} spring_settled_frames={} expr_transitions={} crossfade_max_delta={:.3} compositor_fallback={}",
                        metrics.expand_first_frame_ms,
                        metrics.draw_ms,
                        metrics.present_ms,
                        metrics.frame_gap_ms,
                        metrics.signature_rebuilds,
                        metrics.region_rebuilds,
                        metrics.backdrop_panel_reuses,
                        metrics.last_timer_interval_ms,
                        metrics.hover_enter_delay_ms,
                        metrics.press_scale,
                        metrics.focus_clears,
                        metrics.spring_settled_frames,
                        metrics.expression_transitions,
                        metrics.crossfade_max_delta,
                        metrics.compositor_fallback_active
                    ),
                    DiagnosticLogLevel::Info,
                );
        }
        true
    }

    /// Keeps the native blur helper in lock-step with the drawn DComp shell.
    /// Called after the surface has been drawn and before the DComp commit.
    fn island_sync_backdrop_panel(&mut self, main: RECT, second: RECT, radius: f32, scale: f32) {
        if !self.island.backdrop.is_available() {
            return;
        }
        let material = IslandMaterialPalette::for_setting(&self.island.settings.material);
        if !material.uses_blur
            || self.island.settings.low_power
            || self.island.settings.mute
            || self.island.model.current.is_none()
            || self.island.model.idle_hidden
            || self.island.model.manual_hidden
            || self.island.model.drag_hide
        {
            // Low-power fallback, do-not-disturb or Idle: keep the blur
            // helper hidden so its own topmost window cannot form a tiny
            // drag dead zone.
            self.island.backdrop.set_visible(false);
            return;
        }
        if self.island.fullscreen_hidden {
            return;
        }
        let blur = (self.island.tokens.blur_radius * scale).clamp(8.0, 48.0);
        let draw_panel = !self.island_alpha_hidden() && rect_width(&main) > 1;
        let backdrop = &mut self.island.backdrop;
        backdrop.set_visible(true);
        if draw_panel {
            // One unified backdrop panel for the whole island body; updated
            // in place so the SpriteVisual is reused across spring frames.
            let panel = unified_island_body(main, second);
            backdrop.sync_single_panel(panel, radius, blur);
        } else {
            backdrop.begin_frame(true);
            backdrop.end_frame(true);
        }
    }

    fn island_is_low_power_blur_disabled(&self) -> bool {
        self.island.settings.low_power || !self.island.backdrop_available
    }

    /// Eye/shell accent color: Idle follows the current weather mood tint
    /// when the weather capsule is active; all other expressions keep their
    /// shared cyan/amber palette.
    fn island_eye_accent(&self, expression: EyeExpression) -> [f32; 3] {
        if expression == EyeExpression::Idle {
            if let Some(icon) = self.island.model.weather_mood {
                return weather::weather_mood(icon).accent_rgb;
            }
        }
        expression_accent_rgb(expression)
    }

    fn island_alpha_hidden(&self) -> bool {
        self.island.model.current.is_none()
            && self.island.model.springs.main_width.is_settled()
            && self.island.model.springs.alpha.value <= 0.5
            && !self.island.model.echo_active(IslandHost::now_ms())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_island_shell(
        &self,
        target: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        scale: f32,
        now_ms: u64,
        alpha: f32,
        glow: f32,
        _flow: f32,
        fallback_mix: f32,
        low_power: bool,
        dim: bool,
        expandedness: f32,
    ) {
        if rect_width(&rect) <= 0 || rect_height(&rect) <= 0 || alpha <= 0.001 {
            return;
        }
        let radius = radius.max(0.0);
        let setting = self.island.settings.material.as_str();
        let flush = self.island_shell_flush_edges(rect);
        let shape = IslandShellShape::new(target, rect, radius, flush);
        let soft = expandedness.clamp(0.0, 1.0);
        let dim_factor = if dim { 0.50 } else { 1.0 };
        let a = (alpha * dim_factor).clamp(0.0, 1.0);
        let w = rect_width(&rect) as f32;
        let h = rect_height(&rect) as f32;
        let cx = (rect.left + rect.right) as f32 * 0.5;
        let cy = (rect.top + rect.bottom) as f32 * 0.5;
        let light = self.island.tokens.light;
        let theme = IslandGlassPalette::for_theme(light);
        let hover_mix = self.island.model.springs.hover_mix.value.clamp(0.0, 1.0);
        let press_mix = self.island.model.springs.press_mix.value.clamp(0.0, 1.0);
        let resolved = theme.resolved_with_fallback(hover_mix, press_mix, fallback_mix);
        let base = resolved.base_rgba;
        let base_alpha = (base[3] * a).clamp(0.0, 1.0);
        // Very gentle vertical glass gradient around the SSOT base color;
        // never introduces saturated or neon tints.
        let (top_rgb, bottom_rgb) = if light {
            (
                [
                    (base[0] + 0.010).min(1.0),
                    (base[1] + 0.008).min(1.0),
                    (base[2] + 0.004).min(1.0),
                ],
                [
                    (base[0] - 0.014).max(0.0),
                    (base[1] - 0.012).max(0.0),
                    (base[2] - 0.008).max(0.0),
                ],
            )
        } else {
            (
                [
                    (base[0] + 0.018).min(1.0),
                    (base[1] + 0.022).min(1.0),
                    (base[2] + 0.030).min(1.0),
                ],
                [
                    (base[0] - 0.010).max(0.0),
                    (base[1] - 0.012).max(0.0),
                    (base[2] - 0.016).max(0.0),
                ],
            )
        };
        let base_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: top_rgb[0],
                    g: top_rgb[1],
                    b: top_rgb[2],
                    a: base_alpha,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.52,
                color: D2D1_COLOR_F {
                    r: base[0],
                    g: base[1],
                    b: base[2],
                    a: base_alpha,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: bottom_rgb[0],
                    g: bottom_rgb[1],
                    b: bottom_rgb[2],
                    a: base_alpha,
                },
            },
        ];
        if let Some(brush) = island_linear_gradient_brush(
            target,
            Vector2 {
                X: cx,
                Y: rect.top as f32,
            },
            Vector2 {
                X: cx,
                Y: rect.bottom as f32,
            },
            &base_stops,
        ) {
            if let Ok(brush) = brush.cast::<ID2D1Brush>() {
                shape.fill(target, &brush);
            }
        }

        // Hairline top inner highlight (theme-aware, low contrast).
        let hl = resolved.highlight_rgba;
        let hl_alpha = (hl[3] * a * (0.90 + 0.10 * glow.clamp(0.0, 1.0))).clamp(0.0, 1.0);
        let top_highlight_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: hl[0],
                    g: hl[1],
                    b: hl[2],
                    a: hl_alpha,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.18,
                color: D2D1_COLOR_F {
                    r: hl[0],
                    g: hl[1],
                    b: hl[2],
                    a: (hl_alpha * 0.32).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.42,
                color: D2D1_COLOR_F {
                    r: hl[0],
                    g: hl[1],
                    b: hl[2],
                    a: 0.0,
                },
            },
        ];
        if let Some(brush) = island_linear_gradient_brush(
            target,
            Vector2 {
                X: cx,
                Y: rect.top as f32,
            },
            Vector2 {
                X: cx,
                Y: rect.top as f32 + h * 0.42,
            },
            &top_highlight_stops,
        ) {
            if let Ok(brush) = brush.cast::<ID2D1Brush>() {
                shape.fill(target, &brush);
            }
        }

        // Static neutral hairline border from the dual-theme SSOT. No moving
        // accent flow, no dark hard stroke, no press flash.
        let border = resolved.border_rgba;
        let border_alpha = (border[3] * a).clamp(0.0, 1.0);
        let border_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: border[0],
                    g: border[1],
                    b: border[2],
                    a: border_alpha,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: border[0],
                    g: border[1],
                    b: border[2],
                    a: border_alpha,
                },
            },
        ];
        if let Some(brush) = island_linear_gradient_brush(
            target,
            Vector2 {
                X: cx - w * 0.25,
                Y: cy - h * 0.25,
            },
            Vector2 {
                X: cx + w * 0.25,
                Y: cy + h * 0.25,
            },
            &border_stops,
        ) {
            if let Ok(brush) = brush.cast::<ID2D1Brush>() {
                let stroke_width = (0.95 - 0.15 * soft).max(0.55) * scale.max(0.75);
                shape.stroke(target, &brush, stroke_width);
            }
        }

        // Expanded-only contact inner highlight: subtle theme-aware hairline
        // rather than a dark bottom seam.
        if soft > 0.02 && !flush.any() && w > 4.0 && h > 4.0 {
            let inner_rect = RECT {
                left: rect.left + 1,
                top: rect.top + 1,
                right: rect.right - 1,
                bottom: rect.bottom - 1,
            };
            let inner_radius = (radius - 1.0).max(0.0);
            let hairline = D2D1_COLOR_F {
                r: hl[0],
                g: hl[1],
                b: hl[2],
                a: (hl[3] * 0.55 * soft * a).clamp(0.0, 1.0),
            };
            let transparent = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            };
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                inner_rect,
                inner_radius,
                transparent,
                hairline,
                1.0,
            );
        }

        // Faint diagonal glass reflection (static low alpha, no RGB flow).
        let sheen_scale = material_sheen_scale(setting);
        let sheen_alpha =
            (if low_power { 0.014 } else { 0.024 }) * sheen_scale * if light { 0.85 } else { 1.0 };
        let clear = D2D1_COLOR_F {
            r: hl[0],
            g: hl[1],
            b: hl[2],
            a: 0.0,
        };
        let sheen_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: clear,
            },
            D2D1_GRADIENT_STOP {
                position: 0.36,
                color: clear,
            },
            D2D1_GRADIENT_STOP {
                position: 0.48,
                color: D2D1_COLOR_F {
                    r: hl[0],
                    g: hl[1],
                    b: hl[2],
                    a: (sheen_alpha * a).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.54,
                color: D2D1_COLOR_F {
                    r: hl[0],
                    g: hl[1],
                    b: hl[2],
                    a: (sheen_alpha * 0.60 * a).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.66,
                color: clear,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: clear,
            },
        ];
        if let Some(brush) = island_linear_gradient_brush(
            target,
            Vector2 {
                X: rect.left as f32,
                Y: rect.top as f32,
            },
            Vector2 {
                X: rect.right as f32,
                Y: rect.bottom as f32,
            },
            &sheen_stops,
        ) {
            if let Ok(brush) = brush.cast::<ID2D1Brush>() {
                shape.fill(target, &brush);
            }
        }
        let _ = (now_ms, material_uses_blur(setting));
    }

    /// Layer 5: soft cyan-blue outer glow drawn after text + eye layer.
    /// Low-power / no-blur fallback omits this pass for stable frame rate.
    #[allow(clippy::too_many_arguments)]
    fn draw_island_outer_glow(
        &self,
        target: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        scale: f32,
        alpha: f32,
        glow: f32,
        low_power: bool,
        dim: bool,
    ) {
        if low_power || glow <= 0.02 || alpha <= 0.001 {
            return;
        }
        let dim_factor = if dim { 0.50 } else { 1.0 };
        let a = (alpha * dim_factor).clamp(0.0, 1.0);
        // Keep the glow inside the 3 DIP window-region tolerance so its outer
        // ring can never be clipped into a hard 1 px edge by SetWindowRgn.
        for (step, spread, width) in [
            (0, 1.1_f32 * scale, 3.0_f32 * scale),
            (1, 2.0_f32 * scale, 1.3_f32 * scale),
        ] {
            let glow_rect = expand_rect(rect, spread.round() as i32);
            let glow_rounded = island_rounded_rect(glow_rect, radius + spread);
            // Slightly desaturated outer glow so enlarged eyes keep contrast.
            // Restrained halo: retired the old amplified glow; this is a
            // whisper of accent that never competes with the glass edge.
            let glow_alpha = (0.010 * glow / (1.0 + step as f32) * a).clamp(0.0, 1.0);
            let accent = self.island_eye_accent(self.island.model.expression.current);
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: accent[0] * 0.72 + 0.08,
                        g: accent[1] * 0.78 + 0.06,
                        b: accent[2] * 0.90,
                        a: glow_alpha,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.55,
                    color: D2D1_COLOR_F {
                        r: accent[0] * 0.62 + 0.10,
                        g: accent[1] * 0.66 + 0.08,
                        b: accent[2] * 0.82,
                        a: glow_alpha * 0.72,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: accent[0] * 0.66 + 0.06,
                        g: accent[1] * 0.74 + 0.04,
                        b: accent[2] * 0.86,
                        a: glow_alpha * 0.35,
                    },
                },
            ];
            let Some(brush) = island_linear_gradient_brush(
                target,
                Vector2 {
                    X: rect.left as f32,
                    Y: rect.bottom as f32,
                },
                Vector2 {
                    X: rect.right as f32,
                    Y: rect.top as f32,
                },
                &stops,
            ) else {
                continue;
            };
            let Ok(brush) = brush.cast::<ID2D1Brush>() else {
                continue;
            };
            // SAFETY: brush and rounded rect are live for the call.
            unsafe {
                target.DrawRoundedRectangle(&glow_rounded, &brush, width, None);
            }
        }
    }

    fn fill_island_geometry(
        &self,
        target: &ID2D1RenderTarget,
        path: ID2D1PathGeometry,
        fill: D2D1_COLOR_F,
    ) {
        if fill.a <= 0.001 {
            return;
        }
        let Ok(geometry) = path.cast::<ID2D1Geometry>() else {
            return;
        };
        self.ensure_brush_cache(target);
        let Some(brush) = self.cached_brush(target, fill) else {
            return;
        };
        // SAFETY: geometry and brush are live for the call.
        unsafe {
            target.FillGeometry(&geometry, &brush, None);
        }
    }

    fn stroke_island_geometry(
        &self,
        target: &ID2D1RenderTarget,
        path: ID2D1PathGeometry,
        stroke: D2D1_COLOR_F,
        width: f32,
    ) {
        if stroke.a <= 0.001 {
            return;
        }
        let Ok(geometry) = path.cast::<ID2D1Geometry>() else {
            return;
        };
        self.ensure_brush_cache(target);
        let Some(brush) = self.cached_brush(target, stroke) else {
            return;
        };
        // SAFETY: geometry and brush are live for the call.
        unsafe {
            target.DrawGeometry(&geometry, &brush, width.max(0.6), None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_island_eyes(
        &self,
        target: &ID2D1RenderTarget,
        center_x: f32,
        center_y: f32,
        dpi: u32,
        now_ms: u64,
        alpha: f32,
        size_scale: f32,
        vertical_mix: f32,
        safe_half_dip: (f32, f32),
    ) {
        if alpha <= 0.01 {
            return;
        }
        let vertical_mix = vertical_mix.clamp(0.0, 1.0);
        let pose = minimal_eye_pose(&self.island.model.springs);
        let squint = self.island.model.squint_locked(
            now_ms,
            self.island.drag_active || self.island.model.idle_pressed,
        );
        // Expressions only deform the whole pair: open/close, squash, arc
        // switch, spacing and a tiny pair offset. No per-eye channels exist.
        let open = pose.open * if squint { 0.72 } else { 1.0 };
        let spacing_eff = pose.spacing * if squint { 0.88 } else { 1.0 };
        let closed_blend = minimal_eye_closed_blend(open, pose.lid_curve);
        let proj = project_minimal_eyes(
            center_x,
            center_y,
            dpi,
            size_scale,
            vertical_mix,
            &pose,
            open,
            spacing_eff,
            safe_half_dip,
        );
        let tokens = self.island.tokens;
        let fg = D2D1_COLOR_F {
            r: tokens.text_rgba[0],
            g: tokens.text_rgba[1],
            b: tokens.text_rgba[2],
            a: alpha.clamp(0.0, 1.0),
        };
        // Closed / smiling / sleeping lid: one curved stroke per eye in the
        // single foreground color. `lid < 0` bows upward (`^^`), `lid == 0`
        // draws a flat horizontal line, positive bows downward.
        if closed_blend > 0.01 {
            let arc_color = D2D1_COLOR_F {
                a: (fg.a * closed_blend).clamp(0.0, 1.0),
                ..fg
            };
            let min_x = proj.safe.left as f32;
            let max_x = proj.safe.right as f32;
            let min_y = proj.safe.top as f32;
            let max_y = proj.safe.bottom as f32;
            for (eye_cx, eye_cy) in proj.centers {
                let points: Vec<(f32, f32)> = (0..=12)
                    .map(|step| {
                        let u = step as f32 / 6.0 - 1.0;
                        let x = (eye_cx + u * proj.hw).clamp(min_x, max_x);
                        let y = (eye_cy + pose.lid_curve * 1.45 * proj.arc_scale * (1.0 - u * u))
                            .clamp(min_y, max_y);
                        (x, y)
                    })
                    .collect();
                if let Some(path) = build_polyline_path(target, &points, false) {
                    self.stroke_island_geometry(target, path, arc_color, proj.stroke_width);
                }
            }
        }

        // Open eyes: two solid foreground dots/short capsules. No outline,
        // no sclera fill, no pupil, no glint, no brows.
        let open_weight = (1.0 - closed_blend).clamp(0.0, 1.0);
        if open_weight > 0.01 {
            let fill = D2D1_COLOR_F {
                a: (fg.a * open_weight).clamp(0.0, 1.0),
                ..fg
            };
            let radius = proj.hw.min(proj.hh).max(0.5);
            self.ensure_brush_cache(target);
            if let Some(brush) = self.cached_brush(target, fill) {
                for index in 0..2 {
                    let rect = proj.capsule_rect(index);
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.left,
                            top: rect.top,
                            right: rect.right,
                            bottom: rect.bottom,
                        },
                        radiusX: radius,
                        radiusY: radius,
                    };
                    // SAFETY: brush is live for the call; fractional rect
                    // keeps gaze/breath motion sub-pixel smooth.
                    unsafe {
                        target.FillRoundedRectangle(&rounded, &brush);
                    }
                }
            }
        }
    }

    fn draw_island_content(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        second: RECT,
        dpi: u32,
        now_ms: u64,
    ) {
        let Some(formats) = self.island.formats.as_ref() else {
            return;
        };
        let tokens = self.island.tokens;
        let scale = dpi.max(96) as f32 / 96.0;
        let springs = &self.island.model.springs;
        let alpha = springs.alpha.value.clamp(0.0, 1.0);
        let hidden_mix = springs.hidden_mix.value.clamp(0.0, 1.0);
        // The hidden strip draws only its thin Nofish-style line; the dark
        // shell fades away as hidden_mix -> 1 during the fold.
        let shell_alpha = alpha * (1.0 - hidden_mix);
        let content_alpha = springs.content_alpha.value.clamp(0.0, 1.0) * alpha;
        let glow = springs.glow.value.clamp(0.0, 1.0);
        let radius = (springs.radius.value.max(0.0) * scale).max(0.0);
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        if alpha <= 0.001 || rect_width(&main) <= 0 {
            return;
        }
        let material = IslandMaterialPalette::for_setting(&self.island.settings.material);
        let blur_active = !self.island_is_low_power_blur_disabled() && material.uses_blur;
        let low_power = self.island.settings.low_power;
        let expression = self.island.model.expression.current;
        let dim = expression == EyeExpression::Sleep;
        let expanded_mix = springs.expanded_mix.value.clamp(0.0, 1.0);

        // Layered soft contact shadow (no heavy drop shadow). Expanded cards
        // get a wider, lower-opacity stack so rounded bottom corners fade into
        // light wallpapers/pages instead of cutting out as a hard sticker.
        // Every layer stays within ISLAND_REGION_PAD_DIP (3 DIP) so the window
        // region never clips the shadow into a 1 px rim.
        let height_ratio = ((springs.height.value - COMPACT_HEIGHT_DIP)
            / (EXPANDED_HEIGHT_DIP - COMPACT_HEIGHT_DIP))
            .clamp(0.0, 1.0);
        let dim_factor = if dim { 0.5 } else { 1.0 };
        let theme_palette = IslandGlassPalette::for_theme(tokens.light);
        let shadow_rgba = theme_palette.shadow_for_mix(expanded_mix);
        let shadow_base_alpha = shadow_rgba[3] * shell_alpha * dim_factor;
        let max_spread_dip = (ISLAND_REGION_PAD_DIP as f32 - 0.8).max(1.0);
        let base_spread_dip = (1.40 + 0.60 * expanded_mix).min(max_spread_dip);
        let base_offset_y = (0.80 + 0.60 * height_ratio) * scale;
        let shadow_shell = unified_island_body(main, second);
        let shadow_rgb = [
            shadow_rgba[0],
            shadow_rgba[1],
            shadow_rgba[2],
            shadow_rgba[3],
        ];
        // Extra expanded shadow layers fade in continuously with expanded_mix
        // instead of popping at a threshold.
        let shadow_layers: [(f32, f32, f32); 3] = [
            (1.0, 1.0, 1.0),
            (0.62, 0.78, 0.30 * expanded_mix.clamp(0.0, 1.0)),
            (0.30, 0.55, 0.18 * expanded_mix.clamp(0.0, 1.0)),
        ];
        for &(spread_scale, offset_scale, alpha_scale) in &shadow_layers {
            if alpha_scale <= 0.001 {
                continue;
            }
            let spread = (base_spread_dip * spread_scale * scale).min(max_spread_dip * scale);
            let offset_y = base_offset_y * offset_scale;
            let shadow_rect = RECT {
                left: shadow_shell.left - (spread * 0.55).round() as i32,
                top: shadow_shell.top - (spread * 0.20).round() as i32 + offset_y.round() as i32,
                right: shadow_shell.right + (spread * 0.55).round() as i32,
                bottom: shadow_shell.bottom
                    + (spread * 0.40).round() as i32
                    + offset_y.round() as i32,
            };
            let shadow_alpha = (shadow_base_alpha * alpha_scale).clamp(0.0, 1.0);
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                shadow_rect,
                radius + spread * 0.55,
                D2D1_COLOR_F {
                    r: shadow_rgb[0],
                    g: shadow_rgb[1],
                    b: shadow_rgb[2],
                    a: shadow_alpha,
                },
                transparent,
                0.0,
            );
        }

        // Border flow is retired (native restrained glass); keep the legacy
        // channel neutral so the shell never draws moving RGB streamers.
        let flow = 0.0;
        // Unified outer silhouette: when a right column exists, one shell
        // spans main + seam + second instead of two separated cabins.
        let shell_rect = unified_island_body(main, second);
        // Idle and do-not-disturb hide the blur helper, so the shell itself
        // must be nearly opaque there to keep underlying desktop text from
        // ghosting through the micro capsule. `shell_fallback_mix` glides
        // between live-blur base alpha and fallback alpha instead of jumping.
        let _ = blur_active;
        let shell_fallback_mix = self.island.shell_fallback_mix.clamp(0.0, 1.0);
        let vertical_mix = springs.vertical_mix.value.clamp(0.0, 1.0);
        // When the capsule morphs top<->side its content crossfades out near
        // the midpoint (square shape) and back in rotated, instead of drawing
        // horizontal slots inside a shrinking rect.
        let orientation_clarity = ((vertical_mix * 2.0 - 1.0).abs()).clamp(0.0, 1.0);
        self.draw_island_shell(
            target,
            shell_rect,
            radius,
            scale,
            now_ms,
            shell_alpha,
            glow * (1.0 - hidden_mix),
            flow * (1.0 - hidden_mix),
            shell_fallback_mix,
            low_power,
            dim,
            expanded_mix,
        );
        // Brief edge echo highlight on trigger.
        let echo = if self.island.settings.edge_echo && !self.island.settings.low_power {
            self.island.model.echo_intensity(now_ms)
        } else {
            0.0
        };
        if echo > 0.01 {
            // Cap echo extent + half stroke inside the region pad (3 DIP) so
            // clipped corners cannot leave a 1 px ghost line.
            let expand = (0.7 + 1.3 * echo) * scale;
            let echo_rect = RECT {
                left: shell_rect.left - expand.round() as i32,
                top: shell_rect.top - expand.round() as i32,
                right: shell_rect.right + expand.round() as i32,
                bottom: shell_rect.bottom + expand.round() as i32,
            };
            let echo_color = color([0.42, 0.90, 1.0, 0.78], echo * shell_alpha);
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                echo_rect,
                radius + expand,
                transparent,
                echo_color,
                1.4,
            );
        }

        // Authoritative side-dock orientation for the active compact shell:
        // the content itself is faded by `orientation_clarity`, so the
        // switch at the midpoint happens while compact content is invisible.
        let vertical_shell = vertical_mix >= 0.5;
        let Some(event) = self.island.model.current.as_ref() else {
            let visible_mix = (1.0 - hidden_mix).clamp(0.0, 1.0);
            // Fade the Idle widget/eyes composition in as the outgoing event
            // content (expanded_mix/content_alpha) fades out, so state
            // transitions never pop the compact widget text in at full opacity.
            let idle_reveal = ((1.0 - expanded_mix) * (1.0 - content_alpha)).clamp(0.0, 1.0);
            let compact = &self.island.compact_widgets;
            let layout =
                compact_widgets::idle_compact_layout(compact.left.as_ref(), compact.right.as_ref());
            let game_mode = self.island.game_mode_active;
            let game_layout = compact_widgets::game_hud_layout();
            let has_compact_widgets = game_mode
                || layout.left_shift_dip > 0.01
                || layout.right_is_weather
                || layout.right_is_generic;
            // Side widgets only make sense on the horizontal capsule; on a
            // side-docked vertical pill the eyes stay centered and the widgets
            // fade out with `orientation_clarity`.
            let widget_presence = if has_compact_widgets
                && !self.island.model.expression_dormant
                && visible_mix > 0.01
            {
                orientation_clarity * idle_reveal
            } else {
                0.0
            };
            let widgets_visible = widget_presence > 0.01;
            let eye_alpha = alpha * springs.eye_alpha.value.clamp(0.0, 1.0) * visible_mix;
            let center_cx = (main.left + main.right) as f32 * 0.5;
            let eye_center_dip = if game_mode {
                game_layout.eye_center_x_dip
            } else {
                layout.eye_center_x_dip
            };
            let layout_cx = main.left as f32 + dip_to_px_f32(eye_center_dip, dpi);
            let cx = center_cx + (layout_cx - center_cx) * widget_presence;
            let cy = (main.top + main.bottom) as f32 * 0.5;
            if eye_alpha > 0.005 {
                let safe_half_dip = eye_slot_safe_half_dip(vertical_mix, expanded_mix);
                self.draw_island_eyes(
                    target,
                    cx,
                    cy,
                    dpi,
                    now_ms,
                    eye_alpha,
                    1.0,
                    vertical_mix,
                    safe_half_dip,
                );
            }
            if widgets_visible {
                let text_alpha = alpha * visible_mix * widget_presence;
                if text_alpha > 0.01 {
                    if game_mode {
                        self.draw_island_game_hud(
                            target,
                            main,
                            dpi,
                            text_alpha,
                            formats,
                            &self.island.game_hud,
                            &game_layout,
                        );
                    } else {
                        self.draw_island_idle_compact_widgets(
                            target,
                            main,
                            dpi,
                            now_ms,
                            text_alpha,
                            formats,
                            &layout,
                            compact.left.as_ref(),
                            compact.right.as_ref(),
                        );
                    }
                }
            }
            if hidden_mix > 0.01 {
                self.draw_island_hidden_accent(
                    target,
                    shell_rect,
                    dpi,
                    now_ms,
                    alpha * hidden_mix,
                    self.island.model.dock_vertical,
                );
            }
            if self.island.model.has_unread_alert(now_ms) {
                self.draw_island_unread_dot(target, main, dpi, alpha * visible_mix);
            }
            self.draw_island_outer_glow(
                target,
                shell_rect,
                radius,
                scale,
                shell_alpha,
                glow * (1.0 - hidden_mix),
                low_power,
                dim,
            );
            return;
        };

        let expression = self.island.model.expression.current;
        if expression == EyeExpression::Listening {
            // Thin viewfinder bracket glow for Listening / capture armed.
            let inset = dip_to_px(3, dpi).max(2);
            let pulse = 0.30 + 0.18 * ((now_ms as f32 * 0.006).sin() * 0.5 + 0.5);
            let frame = RECT {
                left: main.left + inset,
                top: main.top + inset,
                right: main.right - inset,
                bottom: main.bottom - inset,
            };
            let accent = expression_accent_rgb(EyeExpression::Listening);
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                frame,
                (radius - inset as f32).max(2.0),
                transparent,
                color([accent[0], accent[1], accent[2], pulse], alpha),
                1.0,
            );
        }

        let resident = self.island.model.phase() == IslandPhase::Resident;
        let compact_content_alpha = content_alpha * (1.0 - expanded_mix) * orientation_clarity;
        if expanded_mix < 0.98 && compact_content_alpha > 0.02 {
            if resident {
                self.draw_island_resident(
                    target,
                    main,
                    dpi,
                    now_ms,
                    event,
                    formats,
                    compact_content_alpha,
                    vertical_shell,
                );
            } else {
                self.draw_island_capsule(
                    target,
                    main,
                    second,
                    dpi,
                    now_ms,
                    event,
                    formats,
                    compact_content_alpha,
                );
            }
        }
        if expanded_mix > 0.02 && content_alpha > 0.02 {
            self.draw_island_expanded(
                target,
                main,
                second,
                dpi,
                now_ms,
                event,
                formats,
                content_alpha * expanded_mix,
            );
        }

        // Eyes sit above text/content, glide smoothly from the capsule slot to
        // the expanded slot using the shared spring, and NEVER multiply by
        // content_alpha so Happy/Media-Happy/Focus/Surprised stay visible from
        // the very first frame (non-zero initial alpha).
        let dual_expanded = event.kind.uses_expanded_dual();
        let pad_x = springs.pad_x.value * scale;
        let pad_y = springs.pad_y.value * scale;
        let cape_icon = (springs.height.value * scale * 0.42).clamp(12.0, 24.0);
        let resident = self.island.model.phase() == IslandPhase::Resident;
        let eyes_centered =
            resident && !resident_has_indicator(self.island.model.expression.current, event);
        let center_x = (main.left + main.right) as f32 * 0.5;
        let center_y = (main.top + main.bottom) as f32 * 0.5;
        // Horizontal anchor vs 90°-rotated side anchor, blended by the same
        // vertical_mix spring that drives the rect so top<->side drags glide
        // the eye pair from left-top to top-center instead of teleporting.
        let horizontal_cx = if eyes_centered {
            center_x
        } else if resident {
            // Resident indicator layout: eyes sit in a fixed 22 DIP slot
            // after the 12 DIP left padding, leaving a generous clear gap
            // before the right indicator and away from the rounded cap.
            main.left as f32 + pad_x + RESIDENT_EYE_SLOT_DIP * 0.5 * scale
        } else {
            main.left as f32 + pad_x + cape_icon * 0.5
        };
        let horizontal_cy = center_y;
        let vertical_cx = center_x;
        let vertical_cy = if resident && !eyes_centered {
            // Rotated resident: eye slot occupies the top 22 DIP after the same
            // 12 DIP pad that the horizontal pill uses on the left.
            main.top as f32 + pad_y + RESIDENT_EYE_SLOT_DIP * 0.5 * scale
        } else {
            center_y
        };
        let capsule_cx = horizontal_cx + (vertical_cx - horizontal_cx) * vertical_mix;
        let capsule_cy = horizontal_cy + (vertical_cy - horizontal_cy) * vertical_mix;
        let expanded_cx =
            main.left as f32 + pad_x + dip_to_px_f32(EXPANDED_EYE_SLOT_DIP * 0.5, dpi);
        let expanded_cy = if dual_expanded {
            // Row 1 is 24 DIP tall: its center sits 12 DIP below inner.top,
            // so the eye pair, title and lightweight status share one line.
            main.top as f32 + pad_y + dip_to_px(12, dpi) as f32
        } else {
            (main.top + main.bottom) as f32 * 0.5
        };
        let eye_cx = capsule_cx + (expanded_cx - capsule_cx) * expanded_mix;
        let eye_cy = capsule_cy + (expanded_cy - capsule_cy) * expanded_mix;
        // Expanded top-left eyes use only a mild scale-down (0.94) instead
        // of an extra enlargement so they sit centered on the title baseline
        // without pushing row height.
        // Expanded eyes scale from 1.0 down to EXPANDED_EYE_SCALE_DIP (0.94).
        let eye_scale = 1.0 - (1.0 - EXPANDED_EYE_SCALE_DIP) * expanded_mix;
        let eye_alpha =
            alpha * springs.eye_alpha.value.clamp(0.0, 1.0) * (1.0 - hidden_mix).clamp(0.0, 1.0);
        let safe_half_dip = eye_slot_safe_half_dip(vertical_mix, expanded_mix);
        self.draw_island_eyes(
            target,
            eye_cx,
            eye_cy,
            dpi,
            now_ms,
            eye_alpha,
            eye_scale,
            vertical_mix,
            safe_half_dip,
        );

        // Hidden strip filament is drawn for every phase so dragging an
        // active resident/expanded card outward also lands on the thin line.
        if hidden_mix > 0.01 {
            self.draw_island_hidden_accent(
                target,
                shell_rect,
                dpi,
                now_ms,
                alpha * hidden_mix,
                self.island.model.dock_vertical,
            );
        }
        // Layer 5 (topmost in the fixed stack): outer soft glow (one unified
        // silhouette for split/expanded cards).
        self.draw_island_outer_glow(
            target,
            shell_rect,
            radius,
            scale,
            shell_alpha,
            glow * (1.0 - hidden_mix),
            low_power,
            dim,
        );
    }

    /// Calls `shape.fill` with a gradient brush built for `start..end`.
    fn fill_island_gradient(
        &self,
        target: &ID2D1RenderTarget,
        shape: &IslandShellShape,
        start: Vector2,
        end: Vector2,
        stops: &[D2D1_GRADIENT_STOP],
    ) {
        if let Some(brush) = island_linear_gradient_brush(target, start, end, stops) {
            if let Ok(brush) = brush.cast::<ID2D1Brush>() {
                shape.fill(target, &brush);
            }
        }
    }

    /// Hidden idle form: mirrors Nofish `island_line` / `island_indicator`.
    /// The shell is transparent and only a 3 DIP rounded filament remains,
    /// 2 DIP inside the docked edge, with a six-stop gradient whose ends keep
    /// the accent color and whose center is near-black (legible on light
    /// wallpapers, quietly disappearing on dark ones).
    fn draw_island_hidden_accent(
        &self,
        target: &ID2D1RenderTarget,
        rect: RECT,
        dpi: u32,
        _now_ms: u64,
        alpha: f32,
        vertical: bool,
    ) {
        if alpha <= 0.01 || rect_width(&rect) <= 0 || rect_height(&rect) <= 0 {
            return;
        }
        let scale = dpi.max(96) as f32 / 96.0;
        // Hidden strip hover is a <= 0.5 DIP thickening + endpoint bloom only:
        // it never expands, translates, or renders full eyes.
        let hover_boost = if self.island.hidden_strip_hover {
            0.5
        } else {
            0.0
        };
        let thickness = ((3.0 + hover_boost) * scale).round().max(2.0);
        let offset = (2.0 * scale).round().max(1.0);
        let flush = self.island_shell_flush_edges(rect);
        let (line, start, end) = if vertical {
            let x = if flush.right {
                rect.right as f32 - offset - thickness
            } else {
                rect.left as f32 + offset
            };
            let y0 = rect.top as f32;
            let y1 = rect.bottom as f32;
            if y1 - y0 <= thickness + 2.0 {
                return;
            }
            (
                RECT {
                    left: x.round() as i32,
                    top: y0.round() as i32,
                    right: (x + thickness).round() as i32,
                    bottom: y1.round() as i32,
                },
                Vector2 {
                    X: x + thickness * 0.5,
                    Y: y0,
                },
                Vector2 {
                    X: x + thickness * 0.5,
                    Y: y1,
                },
            )
        } else {
            let y = if flush.bottom {
                rect.bottom as f32 - offset - thickness
            } else {
                rect.top as f32 + offset
            };
            let x0 = rect.left as f32;
            let x1 = rect.right as f32;
            if x1 - x0 <= thickness + 2.0 {
                return;
            }
            (
                RECT {
                    left: x0.round() as i32,
                    top: y.round() as i32,
                    right: x1.round() as i32,
                    bottom: (y + thickness).round() as i32,
                },
                Vector2 {
                    X: x0,
                    Y: y + thickness * 0.5,
                },
                Vector2 {
                    X: x1,
                    Y: y + thickness * 0.5,
                },
            )
        };
        let accent = [0.38_f32, 0.86, 1.0];
        let dark = [0.012_f32, 0.016, 0.024];
        let hovered = self.island.hidden_strip_hover;
        let light = self.island.tokens.light;
        let accent = if light {
            [0.16_f32, 0.56, 0.95]
        } else {
            accent
        };
        let dark = if light { [0.985_f32, 0.990, 1.0] } else { dark };
        let edge_alpha = if hovered { 1.0 } else { 0.90 };
        let center_alpha = if hovered { 0.95 } else { 0.88 };
        let edge_color = D2D1_COLOR_F {
            r: accent[0],
            g: accent[1],
            b: accent[2],
            a: (edge_alpha * alpha).clamp(0.0, 1.0),
        };
        let center_color = D2D1_COLOR_F {
            r: dark[0],
            g: dark[1],
            b: dark[2],
            a: (center_alpha * alpha).clamp(0.0, 1.0),
        };
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: edge_color,
            },
            D2D1_GRADIENT_STOP {
                position: 0.04,
                color: edge_color,
            },
            D2D1_GRADIENT_STOP {
                position: 0.28,
                color: center_color,
            },
            D2D1_GRADIENT_STOP {
                position: 0.72,
                color: center_color,
            },
            D2D1_GRADIENT_STOP {
                position: 0.96,
                color: edge_color,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: edge_color,
            },
        ];
        let shape =
            IslandShellShape::new(target, line, thickness * 0.5, IslandFlushEdges::default());
        self.fill_island_gradient(target, &shape, start, end, &stops);
    }

    fn draw_island_idle_separator(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        dpi: u32,
        alpha: f32,
        x_dip: f32,
    ) {
        let scale = dpi.max(96) as f32 / 96.0;
        let cy = (main.top + main.bottom) as f32 * 0.5;
        let sep_h = (10.0 * scale).round().max(2.0) as i32;
        let sep_w = (1.0 * scale).round().max(1.0) as i32;
        let sep_x = (main.left as f32 + x_dip * scale).round() as i32;
        let sep = RECT {
            left: sep_x,
            top: cy.round() as i32 - sep_h / 2,
            right: sep_x + sep_w,
            bottom: cy.round() as i32 - sep_h / 2 + sep_h,
        };
        let sep_rgb = if self.island.tokens.light {
            [0.06, 0.09, 0.16, 0.16]
        } else {
            [0.78, 0.90, 1.0, 0.20]
        };
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            sep,
            sep_w as f32 * 0.5,
            color(sep_rgb, alpha),
            color([0.0, 0.0, 0.0, 0.0], 0.0),
            0.0,
        );
    }

    /// Generic compact widget text: bold tabular primary + muted secondary,
    /// matching the weather block's typography and theme-aware colors.
    #[allow(clippy::too_many_arguments)]
    fn draw_island_idle_generic_widget(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        dpi: u32,
        alpha: f32,
        view: &CompactWidgetView,
        formats: &IslandTextFormats,
        primary_left_px: f32,
        right_limit_px: f32,
    ) {
        let scale = dpi.max(96) as f32 / 96.0;
        let light = self.island.tokens.light;
        let primary_width = compact_widgets::compact_primary_width_dip(&view.primary) * scale;
        let primary_right = (primary_left_px + primary_width + 4.0 * scale).min(right_limit_px);
        if primary_right > primary_left_px + 1.0 {
            let primary_rect = RECT {
                left: primary_left_px.round() as i32,
                top: main.top,
                right: primary_right.round() as i32,
                bottom: main.bottom,
            };
            let primary_color = if light {
                island_text_rgba(alpha * 0.98, true)
            } else {
                D2D1_COLOR_F {
                    r: 0.97,
                    g: 0.99,
                    b: 1.0,
                    a: (alpha * 0.98).clamp(0.0, 1.0),
                }
            };
            self.draw_island_tabular_text(
                target,
                &view.primary,
                primary_rect,
                Some(&formats.title),
                primary_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            );
        }
        if !view.secondary.is_empty() {
            let secondary_left = primary_left_px
                + compact_widgets::compact_primary_width_dip(&view.primary) * scale
                + compact_widgets::COMPACT_PRIMARY_SECONDARY_GAP_DIP * scale;
            if right_limit_px > secondary_left + 1.0 {
                let secondary_rect = RECT {
                    left: secondary_left.round() as i32,
                    top: main.top,
                    right: right_limit_px.round() as i32,
                    bottom: main.bottom,
                };
                let secondary_color = if light {
                    island_muted_rgba(alpha * 1.05, true)
                } else {
                    D2D1_COLOR_F {
                        r: 0.82,
                        g: 0.90,
                        b: 0.98,
                        a: (alpha * 0.74).clamp(0.0, 1.0),
                    }
                };
                self.draw_island_text_ellipsis(
                    target,
                    &view.secondary,
                    secondary_rect,
                    Some(&formats.detail),
                    secondary_color,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }
        }
    }

    /// Draws the game-mode HUD: separator + CPU / GPU / memory / FPS cells.
    #[allow(clippy::too_many_arguments)]
    fn draw_island_game_hud(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        dpi: u32,
        alpha: f32,
        formats: &IslandTextFormats,
        view: &compact_widgets::GameHudView,
        layout: &compact_widgets::GameHudLayout,
    ) {
        let scale = dpi.max(96) as f32 / 96.0;
        self.draw_island_idle_separator(target, main, dpi, alpha, layout.separator_x_dip);
        let light = self.island.tokens.light;
        let primary_color = if light {
            island_text_rgba(alpha * 0.98, true)
        } else {
            D2D1_COLOR_F {
                r: 0.97,
                g: 0.99,
                b: 1.0,
                a: (alpha * 0.98).clamp(0.0, 1.0),
            }
        };
        let secondary_color = if light {
            island_muted_rgba(alpha * 1.05, true)
        } else {
            D2D1_COLOR_F {
                r: 0.82,
                g: 0.90,
                b: 0.98,
                a: (alpha * 0.74).clamp(0.0, 1.0),
            }
        };
        let cells = [
            (view.memory.as_str(), "内存"),
            (view.gpu.as_str(), "GPU"),
            (view.cpu_temp.as_str(), "CPU"),
            (view.gpu_temp.as_str(), "GPU"),
            (view.fps.as_str(), "帧率"),
        ];
        for (index, (value, label)) in cells.iter().enumerate() {
            let cell_left = main.left as f32 + layout.cell_lefts_dip[index] * scale;
            let value_width = layout.value_widths_dip[index] * scale;
            let value_rect = RECT {
                left: cell_left.round() as i32,
                top: main.top,
                right: (cell_left + value_width).round() as i32,
                bottom: main.bottom,
            };
            self.draw_island_tabular_text(
                target,
                value,
                value_rect,
                Some(&formats.title),
                primary_color,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            );
            let label_left = cell_left
                + (layout.value_widths_dip[index] + compact_widgets::GAME_HUD_VALUE_GAP_DIP)
                    * scale;
            let label_right = main.left as f32
                + (layout.cell_lefts_dip[index] + layout.cell_widths_dip[index]) * scale;
            let label_rect = RECT {
                left: label_left.round() as i32,
                top: main.top,
                right: label_right.round() as i32,
                bottom: main.bottom,
            };
            self.draw_island_text_ellipsis(
                target,
                label,
                label_rect,
                Some(&formats.detail),
                secondary_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }
    }

    /// Draws the optional left and right Idle compact widgets at the layout
    /// coordinates computed by `widgets::idle_compact_layout`.
    #[allow(clippy::too_many_arguments)]
    fn draw_island_idle_compact_widgets(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        dpi: u32,
        now_ms: u64,
        alpha: f32,
        formats: &IslandTextFormats,
        layout: &compact_widgets::IdleCompactLayout,
        left: Option<&CompactWidgetView>,
        right: Option<&CompactWidgetView>,
    ) {
        let scale = dpi.max(96) as f32 / 96.0;
        if let Some(view) = left {
            if let Some(separator_x) = layout.left_separator_x_dip {
                self.draw_island_idle_separator(target, main, dpi, alpha, separator_x);
            }
            let origin_dip = (layout.left_shift_dip
                - compact_widgets::LEFT_WIDGET_PAD_RIGHT_DIP
                - view.width_dip)
                .max(compact_widgets::LEFT_WIDGET_PAD_LEFT_DIP * 0.5);
            let origin_px = main.left as f32 + origin_dip * scale;
            let right_limit_px = main.left as f32 + layout.left_widget_right_dip * scale;
            self.draw_island_idle_generic_widget(
                target,
                main,
                dpi,
                alpha,
                view,
                formats,
                origin_px,
                right_limit_px,
            );
        }
        if let Some(view) = right {
            if layout.right_is_weather {
                if let Some(weather) = self.island.weather.as_ref() {
                    self.draw_island_idle_weather(
                        target,
                        main,
                        dpi,
                        now_ms,
                        alpha,
                        weather,
                        formats,
                        layout.left_shift_dip * scale,
                    );
                }
            } else if layout.right_is_generic {
                if let Some(separator_x) = layout.right_separator_x_dip {
                    self.draw_island_idle_separator(target, main, dpi, alpha, separator_x);
                }
                let origin_px = main.left as f32 + layout.right_content_left_dip * scale;
                let right_limit_px =
                    main.right as f32 - compact_widgets::COMPACT_RIGHT_PAD_DIP * scale;
                self.draw_island_idle_generic_widget(
                    target,
                    main,
                    dpi,
                    alpha,
                    view,
                    formats,
                    origin_px,
                    right_limit_px,
                );
            }
        }
    }

    /// Idle weather capsule content: hairline separator + vector weather icon
    /// and temperature + condition, mirroring the Windows taskbar bottom-left
    /// widget next to the island's eye pair.
    #[allow(clippy::too_many_arguments)]
    fn draw_island_idle_weather(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        dpi: u32,
        now_ms: u64,
        alpha: f32,
        weather: &IslandWeather,
        formats: &IslandTextFormats,
        x_offset_px: f32,
    ) {
        let scale = dpi.max(96) as f32 / 96.0;
        let cy = (main.top + main.bottom) as f32 * 0.5;
        // Soft hairline between the eye pair and the weather block.
        let sep_h = (10.0 * scale).round().max(2.0) as i32;
        let sep_w = (1.0 * scale).round().max(1.0) as i32;
        let sep_x = (main.left as f32 + x_offset_px + weather::WEATHER_SEPARATOR_X_DIP * scale)
            .round() as i32;
        let sep = RECT {
            left: sep_x,
            top: cy.round() as i32 - sep_h / 2,
            right: sep_x + sep_w,
            bottom: cy.round() as i32 - sep_h / 2 + sep_h,
        };
        let light = self.island.tokens.light;
        let sep_rgb = if light {
            [0.06, 0.09, 0.16, 0.16]
        } else {
            [0.78, 0.90, 1.0, 0.20]
        };
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            sep,
            sep_w as f32 * 0.5,
            color(sep_rgb, alpha),
            color([0.0, 0.0, 0.0, 0.0], 0.0),
            0.0,
        );
        let icon_size = weather::WEATHER_ICON_SIZE_DIP * scale;
        let icon_left = main.left as f32 + x_offset_px + weather::WEATHER_ICON_LEFT_DIP * scale;
        let icon_rect = RECT {
            left: icon_left.round() as i32,
            top: (cy - icon_size * 0.5).round() as i32,
            right: (icon_left + icon_size).round() as i32,
            bottom: (cy + icon_size * 0.5).round() as i32,
        };
        self.draw_island_weather_icon(target, icon_rect, alpha, weather.icon, now_ms);
        let temp_width = weather::idle_weather_temp_width_dip(&weather.temperature);
        let temp_left = main.left as f32 + x_offset_px + weather::WEATHER_TEMP_LEFT_DIP * scale;
        let temp_right = temp_left + temp_width * scale;
        let temp_rect = RECT {
            left: temp_left.round() as i32,
            top: main.top,
            right: temp_right.round() as i32,
            bottom: main.bottom,
        };
        let temp_color = if light {
            island_text_rgba(alpha * 0.98, true)
        } else {
            D2D1_COLOR_F {
                r: 0.97,
                g: 0.99,
                b: 1.0,
                a: (alpha * 0.98).clamp(0.0, 1.0),
            }
        };
        self.draw_island_tabular_text(
            target,
            &weather.temperature,
            temp_rect,
            Some(&formats.title),
            temp_color,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        if !weather.condition.is_empty() {
            let cond_left = temp_right + weather::WEATHER_TEMP_CONDITION_GAP_DIP * scale;
            let cond_rect = RECT {
                left: cond_left.round() as i32,
                top: main.top,
                right: (main.right as f32 - weather::WEATHER_RIGHT_PAD_DIP * scale).round() as i32,
                bottom: main.bottom,
            };
            let cond_color = if light {
                island_muted_rgba(alpha * 1.05, true)
            } else {
                D2D1_COLOR_F {
                    r: 0.82,
                    g: 0.90,
                    b: 0.98,
                    a: (alpha * 0.74).clamp(0.0, 1.0),
                }
            };
            self.draw_island_text_ellipsis(
                target,
                &weather.condition,
                cond_rect,
                Some(&formats.detail),
                cond_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }
    }

    /// Draws the small vector weather glyph inside `rect`. All shapes are
    /// anti-aliased D2D primitives/paths so the icon stays crisp at any DPI
    /// and never depends on a bitmap download or emoji font.
    fn draw_island_weather_icon(
        &self,
        target: &ID2D1RenderTarget,
        rect: RECT,
        alpha: f32,
        icon: WeatherIcon,
        now_ms: u64,
    ) {
        if rect_width(&rect) <= 1 || rect_height(&rect) <= 1 || alpha <= 0.01 {
            return;
        }
        let cx = (rect.left + rect.right) as f32 * 0.5;
        let cy = (rect.top + rect.bottom) as f32 * 0.5;
        let half = rect_width(&rect).min(rect_height(&rect)) as f32 * 0.5;
        let a = alpha.clamp(0.0, 1.0);
        let light = self.island.tokens.light;
        let cloud = if light {
            color([0.30, 0.38, 0.52, 1.0], a)
        } else {
            color([0.88, 0.94, 1.0, 1.0], a)
        };
        let cloud_dim = if light {
            color([0.46, 0.53, 0.66, 1.0], a * 0.78)
        } else {
            color([0.64, 0.75, 0.90, 1.0], a * 0.72)
        };
        let sun = color([1.0, 0.72, 0.22, 1.0], a);
        let sun_soft = color([1.0, 0.84, 0.46, 1.0], a * 0.86);
        let moon = color([0.90, 0.76, 0.32, 1.0], a);
        let rain = if light {
            color([0.16, 0.46, 0.86, 1.0], a)
        } else {
            color([0.42, 0.76, 1.0, 1.0], a)
        };
        let bolt = color([0.95, 0.68, 0.16, 1.0], a);
        let mist = if light {
            color([0.42, 0.50, 0.62, 1.0], a * 0.86)
        } else {
            color([0.78, 0.88, 1.0, 1.0], a * 0.82)
        };
        let star_rgb = if light {
            [0.32, 0.42, 0.60]
        } else {
            [0.96, 0.97, 1.0]
        };
        match icon {
            WeatherIcon::ClearDay => {
                let breathe = 1.0 + 0.035 * (now_ms as f32 * 0.0021).sin();
                let core = 0.33 * half * breathe;
                // Soft outer halo + warm gradient-ish inner disc.
                self.fill_island_circle(
                    target,
                    cx,
                    cy,
                    core * 1.55,
                    color([1.0, 0.72, 0.25, 0.16], a),
                );
                self.fill_island_circle(target, cx, cy, core, sun);
                self.fill_island_circle(
                    target,
                    cx - core * 0.22,
                    cy - core * 0.24,
                    core * 0.46,
                    sun_soft,
                );
                let ray_w = (1.35 * half / 10.0).max(1.0);
                let phase = (now_ms as f32 * 0.00016).sin() * 0.10;
                for index in 0..8 {
                    let angle = index as f32 * std::f32::consts::TAU / 8.0 + phase;
                    let r0 = 0.56 * half * breathe;
                    let r1 = 0.86 * half * breathe;
                    let p0 = (cx + angle.cos() * r0, cy + angle.sin() * r0);
                    let p1 = (cx + angle.cos() * r1, cy + angle.sin() * r1);
                    if let Some(path) = build_polyline_path(target, &[p0, p1], false) {
                        self.stroke_island_geometry(target, path, sun, ray_w);
                    }
                }
            }
            WeatherIcon::ClearNight => {
                self.draw_island_weather_crescent(
                    target,
                    cx - 0.08 * half,
                    cy,
                    half * 0.92,
                    moon,
                    a,
                );
                // Tiny companion star so the night icon reads at 20 DIP.
                let twinkle = 0.75 + 0.25 * (now_ms as f32 * 0.0028).sin();
                let star_color = color([star_rgb[0], star_rgb[1], star_rgb[2], 0.90 * twinkle], a);
                self.fill_island_circle(
                    target,
                    cx + 0.50 * half,
                    cy - 0.42 * half,
                    0.085 * half,
                    star_color,
                );
                self.fill_island_circle(
                    target,
                    cx + 0.24 * half,
                    cy - 0.68 * half,
                    0.055 * half,
                    color([star_rgb[0], star_rgb[1], star_rgb[2], 0.65 * twinkle], a),
                );
            }
            WeatherIcon::PartlyCloudyDay => {
                self.draw_island_sun_mini(
                    target,
                    cx - 0.30 * half,
                    cy - 0.28 * half,
                    half,
                    sun,
                    sun_soft,
                    a,
                    now_ms,
                );
                self.draw_island_weather_cloud(
                    target,
                    cx + 0.18 * half,
                    cy + 0.20 * half,
                    half * 0.92,
                    cloud,
                    a,
                );
            }
            WeatherIcon::PartlyCloudyNight => {
                self.draw_island_weather_crescent(
                    target,
                    cx - 0.30 * half,
                    cy - 0.24 * half,
                    half * 0.54,
                    moon,
                    a,
                );
                self.draw_island_weather_cloud(
                    target,
                    cx + 0.16 * half,
                    cy + 0.20 * half,
                    half * 0.92,
                    cloud,
                    a,
                );
            }
            WeatherIcon::Cloudy => {
                self.draw_island_weather_cloud(
                    target,
                    cx - 0.16 * half,
                    cy - 0.18 * half,
                    half * 0.78,
                    cloud_dim,
                    a,
                );
                self.draw_island_weather_cloud(
                    target,
                    cx + 0.14 * half,
                    cy + 0.14 * half,
                    half * 0.88,
                    cloud,
                    a,
                );
            }
            WeatherIcon::Rain => {
                self.draw_island_weather_cloud(target, cx, cy - 0.22 * half, half * 0.86, cloud, a);
                let width = (1.3 * half / 10.0).max(1.0);
                for (x, y) in [(-0.38, 0.34), (0.0, 0.42), (0.38, 0.34)] {
                    let p0 = (cx + x * half, cy + y * half);
                    let p1 = (cx + (x - 0.12) * half, cy + (y + 0.34) * half);
                    if let Some(path) = build_polyline_path(target, &[p0, p1], false) {
                        self.stroke_island_geometry(target, path, rain, width);
                    }
                }
            }
            WeatherIcon::Thunder => {
                self.draw_island_weather_cloud(target, cx, cy - 0.28 * half, half * 0.86, cloud, a);
                let points = [
                    (cx + 0.12 * half, cy + 0.14 * half),
                    (cx - 0.18 * half, cy + 0.58 * half),
                    (cx + 0.02 * half, cy + 0.58 * half),
                    (cx - 0.08 * half, cy + 0.94 * half),
                    (cx + 0.30 * half, cy + 0.44 * half),
                    (cx + 0.09 * half, cy + 0.44 * half),
                    (cx + 0.28 * half, cy + 0.14 * half),
                ];
                if let Some(path) = build_polyline_path(target, &points, true) {
                    self.fill_island_geometry(target, path, bolt);
                }
            }
            WeatherIcon::Snow => {
                self.draw_island_weather_cloud(target, cx, cy - 0.24 * half, half * 0.86, cloud, a);
                for (x, y) in [(-0.34, 0.62), (0.0, 0.76), (0.34, 0.62)] {
                    self.fill_island_circle(
                        target,
                        cx + x * half,
                        cy + y * half,
                        0.085 * half,
                        color([0.92, 0.97, 1.0, 1.0], a),
                    );
                }
            }
            WeatherIcon::Fog => {
                self.draw_island_weather_cloud(
                    target,
                    cx,
                    cy - 0.32 * half,
                    half * 0.78,
                    cloud_dim,
                    a,
                );
                let width = (1.4 * half / 10.0).max(1.0);
                for (index, &(x0, x1, y)) in [
                    (-0.70, 0.70, 0.24),
                    (-0.54, 0.62, 0.50),
                    (-0.66, 0.40, 0.74),
                ]
                .iter()
                .enumerate()
                {
                    let alpha_scale = 1.0 - index as f32 * 0.18;
                    let p0 = (cx + x0 * half, cy + y * half);
                    let p1 = (cx + x1 * half, cy + y * half);
                    if let Some(path) = build_polyline_path(target, &[p0, p1], false) {
                        self.stroke_island_geometry(
                            target,
                            path,
                            color([0.78, 0.88, 1.0, alpha_scale], a),
                            width,
                        );
                    }
                }
            }
            WeatherIcon::Wind => {
                let width = (1.4 * half / 10.0).max(1.0);
                for &(x0, x1, y, lift) in [
                    (-0.66, 0.48, 0.12, -0.10),
                    (-0.76, 0.68, 0.42, 0.08),
                    (-0.50, 0.34, 0.72, -0.06),
                ]
                .iter()
                {
                    let mut points = Vec::with_capacity(9);
                    for step in 0..=8 {
                        let t = step as f32 / 8.0;
                        let x = x0 + (x1 - x0) * t;
                        let wave = (t * std::f32::consts::PI).sin() * lift;
                        points.push((cx + x * half, cy + y * half + wave * half));
                    }
                    if let Some(path) = build_polyline_path(target, &points, false) {
                        self.stroke_island_geometry(target, path, mist, width);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_island_sun_mini(
        &self,
        target: &ID2D1RenderTarget,
        cx: f32,
        cy: f32,
        half: f32,
        sun: D2D1_COLOR_F,
        sun_soft: D2D1_COLOR_F,
        alpha: f32,
        now_ms: u64,
    ) {
        let pulse = 1.0 + 0.04 * (now_ms as f32 * 0.0021).sin();
        let core = 0.27 * half * pulse;
        self.fill_island_circle(
            target,
            cx,
            cy,
            core * 1.5,
            color([1.0, 0.72, 0.25, 0.16], alpha),
        );
        self.fill_island_circle(target, cx, cy, core, sun);
        self.fill_island_circle(
            target,
            cx - core * 0.22,
            cy - core * 0.24,
            core * 0.45,
            sun_soft,
        );
        let ray_w = (1.2 * half / 10.0).max(1.0);
        for index in 0..8 {
            let angle = index as f32 * std::f32::consts::TAU / 8.0;
            let r0 = 0.46 * half * pulse;
            let r1 = 0.68 * half * pulse;
            let p0 = (cx + angle.cos() * r0, cy + angle.sin() * r0);
            let p1 = (cx + angle.cos() * r1, cy + angle.sin() * r1);
            if let Some(path) = build_polyline_path(target, &[p0, p1], false) {
                self.stroke_island_geometry(target, path, sun, ray_w);
            }
        }
    }

    fn fill_island_circle(
        &self,
        target: &ID2D1RenderTarget,
        cx: f32,
        cy: f32,
        radius: f32,
        fill: D2D1_COLOR_F,
    ) {
        if radius <= 0.1 || fill.a <= 0.001 {
            return;
        }
        self.ensure_brush_cache(target);
        let Some(brush) = self.cached_brush(target, fill) else {
            return;
        };
        let ellipse = D2D1_ELLIPSE {
            point: Vector2 { X: cx, Y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: target and cached brush are live for the call.
        unsafe {
            target.FillEllipse(&ellipse, &brush);
        }
    }

    fn draw_island_weather_cloud(
        &self,
        target: &ID2D1RenderTarget,
        cx: f32,
        cy: f32,
        half: f32,
        fill: D2D1_COLOR_F,
        alpha: f32,
    ) {
        let _ = alpha;
        self.fill_island_circle(
            target,
            cx - 0.40 * half,
            cy + 0.12 * half,
            0.26 * half,
            fill,
        );
        self.fill_island_circle(target, cx, cy - 0.10 * half, 0.38 * half, fill);
        self.fill_island_circle(
            target,
            cx + 0.38 * half,
            cy + 0.10 * half,
            0.28 * half,
            fill,
        );
        let width = 1.36 * half;
        let height = 0.38 * half;
        let base = RECT {
            left: (cx - width * 0.5).round() as i32,
            top: (cy + 0.10 * half).round() as i32,
            right: (cx + width * 0.5).round() as i32,
            bottom: (cy + 0.10 * half + height).round() as i32,
        };
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            base,
            height * 0.5,
            fill,
            color([0.0, 0.0, 0.0, 0.0], 0.0),
            0.0,
        );
    }

    fn draw_island_weather_crescent(
        &self,
        target: &ID2D1RenderTarget,
        cx: f32,
        cy: f32,
        size: f32,
        fill: D2D1_COLOR_F,
        alpha: f32,
    ) {
        let _ = alpha;
        if size <= 1.0 {
            return;
        }
        // Crescent as a closed polygon: outer circle arc (left/lower side)
        // plus the inner cutter-circle arc back, sampled smoothly at 24 steps.
        let cutter_x = 0.42_f32;
        let cutter_y = -0.18_f32;
        let cutter_r = 0.86_f32;
        let outer_start = 0.626_f32;
        let outer_end = outer_start + 4.220_f32;
        let inner_start = 4.373_f32;
        let inner_end = 1.100_f32;
        let mut points: Vec<(f32, f32)> = Vec::with_capacity(50);
        for step in 0..=24 {
            let t = step as f32 / 24.0;
            let angle = outer_start + (outer_end - outer_start) * t;
            points.push((cx + angle.cos() * size, cy + angle.sin() * size));
        }
        for step in 0..=24 {
            let t = step as f32 / 24.0;
            let angle = inner_start + (inner_end - inner_start) * t;
            points.push((
                cx + (cutter_x + cutter_r * angle.cos()) * size,
                cy + (cutter_y + cutter_r * angle.sin()) * size,
            ));
        }
        if let Some(path) = build_polyline_path(target, &points, true) {
            self.fill_island_geometry(target, path, fill);
        }
    }

    /// Draws a small amber unread alert dot on the capsule edge.
    fn draw_island_unread_dot(&self, target: &ID2D1RenderTarget, main: RECT, dpi: u32, alpha: f32) {
        let radius = dip_to_px(3, dpi).max(2);
        let cx = main.right - radius - dip_to_px(7, dpi);
        let cy = main.top + radius + dip_to_px(5, dpi);
        let dot = RECT {
            left: cx - radius,
            top: cy - radius,
            right: cx + radius,
            bottom: cy + radius,
        };
        let pulse =
            0.72 + 0.28 * ((self.island.model.last_update_ms as f32 * 0.005).sin() * 0.5 + 0.5);
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            dot,
            radius as f32,
            color([1.0, 0.68, 0.28, 0.95 * pulse], alpha),
            color([1.0, 0.86, 0.52, 0.0], 0.0),
            0.0,
        );
    }

    /// Stage 2 resident anchor: tiny waveform / progress dot / badge with
    /// breathing eyes. No text, no actions, minimal covered area so captions
    /// and tabs underneath stay visible.
    #[allow(clippy::too_many_arguments)]
    fn draw_island_resident(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        dpi: u32,
        now_ms: u64,
        event: &IslandEvent,
        formats: &IslandTextFormats,
        alpha: f32,
        vertical: bool,
    ) {
        if !resident_has_indicator(self.island.model.expression.current, event) {
            if self.island.model.has_unread_alert(now_ms) {
                self.draw_island_unread_dot(target, main, dpi, alpha);
            }
            return;
        }
        // Content-fit indicator slot: 42 DIP for 7-bar spectrum, 32 DIP for
        // the progress liquid, 20 DIP for glyphs. Right margin 12 DIP mirrors
        // the 12 DIP left eye-slot padding; the middle gap stays visible
        // (~13-16 DIP) instead of being collapsed, so the eye never hugs the
        // left rounded cap.
        let indicator_w_dip = resident_indicator_slot_dip(event.kind);
        let inner = if vertical {
            // Rotated resident: the horizontal right indicator slot (width
            // 42/32/20 DIP, 5 DIP cross padding, 12 DIP end padding) maps to
            // the bottom slot of the 28 DIP wide vertical capsule with the
            // exact same geometry turned 90°.
            let pad_cross = dip_to_px(RESIDENT_VERTICAL_CROSS_PAD_DIP.round() as i32, dpi).max(1);
            let pad_end = dip_to_px(RESIDENT_VERTICAL_END_PAD_DIP.round() as i32, dpi).max(1);
            let slot_len = dip_to_px(indicator_w_dip.round() as i32, dpi).max(4);
            RECT {
                left: main.left + pad_cross,
                top: (main.bottom - pad_end - slot_len).max(main.top + pad_cross),
                right: main.right - pad_cross,
                bottom: main.bottom - pad_end,
            }
        } else {
            let pad_right = dip_to_px(12, dpi);
            let indicator_w = (indicator_w_dip * dpi.max(96) as f32 / 96.0).round() as i32;
            let pad_y = dip_to_px(5, dpi);
            RECT {
                left: main.right - pad_right - indicator_w,
                top: main.top + pad_y,
                right: main.right - pad_right,
                bottom: main.bottom - pad_y,
            }
        };
        if rect_width(&inner) <= 2 || rect_height(&inner) <= 2 {
            return;
        }
        match event.kind {
            EventKind::Media => {
                self.draw_island_waveform_with_bars(
                    target,
                    inner,
                    dpi,
                    now_ms,
                    self.island.media.playing,
                    alpha,
                    7,
                    false,
                    vertical,
                );
            }
            EventKind::Progress => {
                let progress = event.progress.unwrap_or(0.0).clamp(0.0, 1.0);
                let track_t = dip_to_px(4, dpi).max(2);
                let track = if vertical {
                    let center_x = (inner.left + inner.right) / 2;
                    RECT {
                        left: center_x - track_t / 2,
                        top: inner.top,
                        right: center_x + track_t / 2,
                        bottom: inner.bottom,
                    }
                } else {
                    let center_y = (inner.top + inner.bottom) / 2;
                    RECT {
                        left: inner.left,
                        top: center_y - track_t / 2,
                        right: inner.right,
                        bottom: center_y + track_t / 2,
                    }
                };
                self.draw_island_progress_liquid(
                    target,
                    track,
                    progress,
                    self.island.model.springs.progress.value,
                    now_ms,
                    alpha,
                    vertical,
                );
            }
            EventKind::Alert => {
                let radius = dip_to_px(5, dpi).max(3);
                let cx = (inner.left + inner.right) / 2;
                let cy = (inner.top + inner.bottom) / 2;
                let pulse = 0.85 + 0.15 * ((now_ms as f32 * 0.006).sin() * 0.5 + 0.5);
                let dot = RECT {
                    left: cx - radius,
                    top: cy - radius,
                    right: cx + radius,
                    bottom: cy + radius,
                };
                let floor = alpha * RESIDENT_FG_MIN_ALPHA_FRACTION;
                let amber_fill =
                    clamp_resident_foreground([1.0, 0.68, 0.28], (alpha * 0.66 * pulse).max(floor));
                let amber_stroke =
                    clamp_resident_foreground([1.0, 0.80, 0.48], (alpha * pulse).max(floor));
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    dot,
                    radius as f32,
                    amber_fill,
                    amber_stroke,
                    1.0,
                );
            }
            EventKind::TaskComplete => {
                self.draw_island_text_ellipsis(
                    target,
                    "\u{E930}",
                    inner,
                    Some(&formats.glyph),
                    island_resident_accent_rgba(alpha),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
            _ => {
                let glyph = match self.island.model.expression.current {
                    EyeExpression::Listening => "\u{E722}",
                    EyeExpression::Loading => "\u{E895}",
                    EyeExpression::Warning => "\u{E7BA}",
                    EyeExpression::Done => "\u{E930}",
                    EyeExpression::Pocket => "\u{E8C8}",
                    EyeExpression::Smug => "\u{E765}",
                    EyeExpression::Peek => "\u{E7B3}",
                    EyeExpression::Dizzy => "\u{E7BA}",
                    _ => event.kind.glyph(),
                };
                self.draw_island_text_ellipsis(
                    target,
                    glyph,
                    inner,
                    Some(&formats.glyph),
                    island_resident_accent_rgba(alpha),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
        }
        if self.island.model.has_unread_alert(now_ms) {
            self.draw_island_unread_dot(target, main, dpi, alpha);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_island_capsule(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        second: RECT,
        dpi: u32,
        now_ms: u64,
        event: &IslandEvent,
        formats: &IslandTextFormats,
        alpha: f32,
    ) {
        let scale = dpi.max(96) as f32 / 96.0;
        let pad_x = (self.island.model.springs.pad_x.value * scale).max(2.0);
        let pad_y = (self.island.model.springs.pad_y.value * scale).max(1.0);
        let icon_size = (self.island.model.springs.height.value * scale * 0.42).clamp(10.0, 22.0);
        let inner_left = main.left + pad_x as i32;
        let inner_right = main.right - pad_x as i32;
        let inner_top = main.top + pad_y as i32;
        let inner_bottom = main.bottom - pad_y as i32;
        let text_color = island_text_rgba(alpha, self.island.tokens.light);
        let muted_color = island_muted_rgba(alpha, self.island.tokens.light);
        // The eye pair is drawn by `draw_island_eyes` in this icon slot; the
        // capsule keeps text for event title/detail only (no extra stickers).
        let text_left = inner_left + icon_size as i32 + dip_to_px(7, dpi);
        let text_width = (inner_right - text_left).max(1);
        let split = rect_width(&second) > 1;
        let width_dip = rect_width(&main) as f32 * 96.0 / dpi.max(96) as f32;
        let plan = slot_plan(event.kind, false, width_dip);
        let detail = if plan.detail {
            island_visible_detail(&event.detail)
        } else {
            ""
        };
        let title_w = (estimate_text_width_dip(&event.title, 13.0) * scale)
            .clamp(20.0, (text_width as f32 * 0.62).max(20.0)) as i32;
        let title_rect = RECT {
            left: text_left,
            top: inner_top,
            right: if detail.is_empty() {
                inner_right
            } else {
                (text_left + title_w + dip_to_px(8, dpi)).min(inner_right)
            },
            bottom: inner_bottom,
        };
        if plan.title {
            self.draw_island_text_ellipsis(
                target,
                &event.title,
                title_rect,
                Some(&formats.title),
                text_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }
        if !detail.is_empty() && title_rect.right + dip_to_px(4, dpi) < inner_right {
            let detail_rect = RECT {
                left: title_rect.right + dip_to_px(2, dpi),
                top: inner_top,
                right: inner_right,
                bottom: inner_bottom,
            };
            self.draw_island_text_ellipsis(
                target,
                detail,
                detail_rect,
                Some(&formats.detail),
                muted_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }

        if split {
            let second_pad_x = dip_to_px(11, dpi);
            let second_inner = RECT {
                left: second.left + second_pad_x,
                top: second.top + pad_y as i32,
                right: second.right - second_pad_x,
                bottom: second.bottom - pad_y as i32,
            };
            match event.kind {
                EventKind::Media => {
                    self.draw_island_waveform(
                        target,
                        second_inner,
                        dpi,
                        now_ms,
                        self.island.media.playing,
                        alpha,
                    );
                }
                EventKind::Progress => {
                    let progress = event.progress.unwrap_or(0.0).clamp(0.0, 1.0);
                    let label = format!("{:.0}%", progress * 100.0);
                    let text_rect = RECT {
                        left: second_inner.left,
                        top: second_inner.top,
                        right: second_inner.right,
                        bottom: second_inner.bottom - dip_to_px(5, dpi),
                    };
                    self.draw_island_tabular_text(
                        target,
                        &label,
                        text_rect,
                        Some(&formats.value),
                        text_color,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    );
                    let track = RECT {
                        left: second_inner.left,
                        top: (second_inner.bottom - dip_to_px(4, dpi)).max(second_inner.top),
                        right: second_inner.right,
                        bottom: second_inner.bottom,
                    };
                    self.draw_island_progress_liquid(
                        target,
                        track,
                        progress,
                        self.island.model.springs.progress.value,
                        now_ms,
                        alpha,
                        false,
                    );
                }
                EventKind::Alert | EventKind::TaskComplete => {
                    let glyph = if event.kind == EventKind::Alert {
                        "\u{E7BA}"
                    } else {
                        "\u{E930}"
                    };
                    self.draw_island_text_ellipsis(
                        target,
                        glyph,
                        second_inner,
                        Some(&formats.glyph),
                        island_accent_rgba(alpha, self.island.tokens.light),
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
                _ => {
                    self.draw_island_text_ellipsis(
                        target,
                        event.kind.glyph(),
                        second_inner,
                        Some(&formats.glyph),
                        island_accent_rgba(alpha, self.island.tokens.light),
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_island_expanded(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        second: RECT,
        dpi: u32,
        now_ms: u64,
        event: &IslandEvent,
        formats: &IslandTextFormats,
        alpha: f32,
    ) {
        if event.kind.uses_expanded_dual() {
            self.draw_island_expanded_dual(
                target, main, second, dpi, now_ms, event, formats, alpha,
            );
        } else {
            self.draw_island_expanded_single(target, main, dpi, now_ms, event, formats, alpha);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_island_action_button(
        &self,
        target: &ID2D1RenderTarget,
        rect: RECT,
        label: &str,
        hovered: bool,
        formats: &IslandTextFormats,
        alpha: f32,
    ) {
        let fill = if hovered {
            color([0.24, 0.58, 0.86, 0.22], alpha)
        } else {
            color([0.18, 0.30, 0.46, 0.14], alpha)
        };
        let stroke = color([0.40, 0.82, 1.0, if hovered { 0.42 } else { 0.20 }], alpha);
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            rect,
            rect_height(&rect) as f32 * 0.5,
            fill,
            stroke,
            0.8,
        );
        self.draw_island_text_ellipsis(
            target,
            label,
            rect,
            Some(&formats.action),
            island_text_rgba(alpha, self.island.tokens.light),
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );
    }

    /// Expanded-Single: one capsule extended mostly horizontally for short
    /// hints / status feedback (Clipboard, Screenshot, Status).
    #[allow(clippy::too_many_arguments)]
    fn draw_island_expanded_single(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        dpi: u32,
        _now_ms: u64,
        event: &IslandEvent,
        formats: &IslandTextFormats,
        alpha: f32,
    ) {
        let scale = dpi.max(96) as f32 / 96.0;
        let pad_x = (self.island.model.springs.pad_x.value * scale).max(10.0) as i32;
        let pad_y = (self.island.model.springs.pad_y.value * scale).max(8.0) as i32;
        let inner = RECT {
            left: main.left + pad_x,
            top: main.top + pad_y,
            right: main.right - pad_x,
            bottom: main.bottom - pad_y,
        };
        let text_color = island_text_rgba(alpha, self.island.tokens.light);
        let muted_color = island_muted_rgba(alpha, self.island.tokens.light);
        let buttons = event_actions(event, self.island.media.playing);
        let rects = expanded_action_rects_for(event, main, buttons.len(), dpi);
        let buttons_left = rects.first().map(|rect| rect.left).unwrap_or(inner.right);
        let icon_size = dip_to_px(20, dpi);
        let title_left = (inner.left + icon_size + dip_to_px(8, dpi))
            .min(buttons_left - dip_to_px(6, dpi))
            .max(inner.left);
        let content_right = (buttons_left - dip_to_px(8, dpi)).max(title_left + 1);
        let width_dip = rect_width(&main) as f32 * 96.0 / dpi.max(96) as f32;
        let plan = slot_plan(event.kind, true, width_dip);
        let detail = if plan.detail {
            island_visible_detail(&event.detail)
        } else {
            ""
        };
        let inner_height = rect_height(&inner).max(2);
        let mid = inner.top + (inner_height * 55) / 100;
        // With no subtitle the title centers vertically in the capsule;
        // self-descriptive demo lines are filtered out by `island_visible_detail`.
        let title_rect = if detail.is_empty() {
            RECT {
                left: title_left,
                top: inner.top,
                right: content_right,
                bottom: inner.bottom,
            }
        } else {
            RECT {
                left: title_left,
                top: inner.top,
                right: content_right,
                bottom: mid,
            }
        };
        if plan.title {
            self.draw_island_text_ellipsis(
                target,
                &event.title,
                title_rect,
                Some(&formats.title_large),
                text_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }
        if !detail.is_empty() {
            let detail_rect = RECT {
                left: title_left,
                top: mid,
                right: content_right,
                bottom: inner.bottom,
            };
            self.draw_island_text_ellipsis(
                target,
                detail,
                detail_rect,
                Some(&formats.detail),
                muted_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }
        for (index, button) in buttons.iter().enumerate() {
            let Some(rect) = rects.get(index).copied() else {
                continue;
            };
            self.draw_island_action_button(
                target,
                rect,
                button.label,
                self.island.hover_action == Some(index),
                formats,
                alpha,
            );
        }
    }

    /// Expanded-Dual ("06 shape"): left main cabin keeps eyes/title/actions,
    /// right cabin is never empty (waveform / progress / alert / shortcut badge).
    #[allow(clippy::too_many_arguments)]
    fn draw_island_expanded_dual(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        second: RECT,
        dpi: u32,
        now_ms: u64,
        event: &IslandEvent,
        formats: &IslandTextFormats,
        alpha: f32,
    ) {
        let scale = dpi.max(96) as f32 / 96.0;
        let pad_x = (self.island.model.springs.pad_x.value * scale)
            .max(dip_to_px(10, dpi) as f32)
            .round() as i32;
        let pad_y = (self.island.model.springs.pad_y.value * scale)
            .max(dip_to_px(7, dpi) as f32)
            .round() as i32;
        let slots = expanded_dual_slots(main, second, dpi, pad_x, pad_y);
        let inner = slots.inner;
        let text_color = island_text_rgba(alpha, self.island.tokens.light);
        let muted_color = island_muted_rgba(alpha, self.island.tokens.light);
        let accent_color = island_accent_rgba(alpha, self.island.tokens.light);

        // Row 1 (24 DIP): eye primitive pair (20 DIP slot) + 8 DIP gap + title.
        // No status dot or "已暂停" label; the title owns the full remaining
        // row width. Shared slots keep eye/title/spectrum margins identical on
        // every dock edge and DPI.
        let title_rect = RECT {
            left: slots.title_left,
            top: inner.top,
            right: slots.title_right,
            bottom: slots.row1_bottom,
        };
        let width_dip = rect_width(&main) as f32 * 96.0 / dpi.max(96) as f32;
        let plan = slot_plan(event.kind, true, width_dip);
        if plan.title {
            self.draw_island_text_ellipsis(
                target,
                &event.title,
                title_rect,
                Some(&formats.title_large),
                text_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }

        // Row 2: one compact segmented capsule (28 DIP) shared by all dual
        // cards; no individual oversized pill buttons.
        let buttons = event_actions(event, self.island.media.playing);
        let rects = expanded_action_rects_for(event, main, buttons.len(), dpi);
        if !rects.is_empty() {
            self.draw_island_segmented_actions(
                target,
                &rects,
                &buttons,
                self.island.hover_action,
                formats,
                alpha,
                dpi,
            );
        }

        // Right column: 7 slim spectrum bars for media (no percent/dot/empty
        // square); other dual kinds keep their compact complement.
        if !plan.complement {
            return;
        }
        let sinner = slots.second_inner;
        match event.kind {
            EventKind::Media => {
                let wave_rect = RECT {
                    left: sinner.left,
                    top: sinner.top + dip_to_px(2, dpi),
                    right: sinner.right,
                    bottom: sinner.bottom - dip_to_px(2, dpi),
                };
                self.draw_island_waveform_with_bars(
                    target,
                    wave_rect,
                    dpi,
                    now_ms,
                    self.island.media.playing,
                    alpha,
                    7,
                    true,
                    false,
                );
            }
            EventKind::Progress => {
                let progress = event.progress.unwrap_or(0.0).clamp(0.0, 1.0);
                let label = format!("{:.0}%", progress * 100.0);
                let label_rect = RECT {
                    left: sinner.left,
                    top: sinner.top,
                    right: sinner.right,
                    bottom: sinner.top + dip_to_px(26, dpi),
                };
                self.draw_island_tabular_text(
                    target,
                    &label,
                    label_rect,
                    Some(&formats.title_large),
                    text_color,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                );
                let _ = muted_color;
                let track = RECT {
                    left: sinner.left,
                    top: (sinner.bottom - dip_to_px(18, dpi)).max(sinner.top + 4),
                    right: sinner.right,
                    bottom: (sinner.bottom - dip_to_px(4, dpi)).max(sinner.top + 8),
                };
                self.draw_island_progress_liquid(
                    target,
                    track,
                    progress,
                    self.island.model.springs.progress.value,
                    now_ms,
                    alpha,
                    false,
                );
            }
            EventKind::Alert | EventKind::TaskComplete => {
                let glyph = if event.kind == EventKind::Alert {
                    "\u{E7BA}"
                } else {
                    "\u{E930}"
                };
                let label_h = dip_to_px(16, dpi);
                let glyph_rect = RECT {
                    left: sinner.left,
                    top: sinner.top + dip_to_px(2, dpi),
                    right: sinner.right,
                    bottom: (sinner.bottom - label_h).max(sinner.top + 8),
                };
                self.draw_island_text_ellipsis(
                    target,
                    glyph,
                    glyph_rect,
                    Some(&formats.glyph),
                    accent_color,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
                let label = if event.kind == EventKind::Alert {
                    "系统告警"
                } else {
                    "任务完成"
                };
                let label_rect = RECT {
                    left: sinner.left,
                    top: sinner.bottom - label_h,
                    right: sinner.right,
                    bottom: sinner.bottom,
                };
                self.draw_island_text_ellipsis(
                    target,
                    label,
                    label_rect,
                    Some(&formats.detail),
                    muted_color,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
            EventKind::Hotkey => {
                let glyph_rect = RECT {
                    left: sinner.left,
                    top: sinner.top + dip_to_px(1, dpi),
                    right: sinner.right,
                    bottom: sinner.top + dip_to_px(27, dpi),
                };
                self.draw_island_text_ellipsis(
                    target,
                    event.kind.glyph(),
                    glyph_rect,
                    Some(&formats.glyph),
                    accent_color,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
                // Shortcut badge: always drawn, even if detail is empty.
                let badge_text = {
                    let detail = event.detail.trim();
                    if detail.is_empty() {
                        "快捷键"
                    } else {
                        detail
                    }
                };
                let badge = RECT {
                    left: sinner.left,
                    top: sinner.top + dip_to_px(30, dpi),
                    right: sinner.right,
                    bottom: (sinner.bottom - dip_to_px(1, dpi)).max(sinner.top + 40),
                };
                let fill = color([0.18, 0.40, 0.62, 0.26], alpha);
                let stroke = color([0.42, 0.82, 1.0, 0.34], alpha);
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    badge,
                    rect_height(&badge) as f32 * 0.5,
                    fill,
                    stroke,
                    0.8,
                );
                self.draw_island_text_ellipsis(
                    target,
                    badge_text,
                    badge,
                    Some(&formats.action),
                    text_color,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }
            _ => {
                self.draw_island_text_ellipsis(
                    target,
                    event.kind.glyph(),
                    sinner,
                    Some(&formats.glyph),
                    accent_color,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
        }
    }

    /// Compact segmented capsule for the left column's second row: one
    /// translucent pill track, flat text segments, 1px separators and a soft
    /// hover tint (no per-button bordered pill size).
    #[allow(clippy::too_many_arguments)]
    fn draw_island_segmented_actions(
        &self,
        target: &ID2D1RenderTarget,
        rects: &[RECT],
        buttons: &[ActionButton],
        hover_action: Option<usize>,
        formats: &IslandTextFormats,
        alpha: f32,
        dpi: u32,
    ) {
        let Some(first) = rects.first() else {
            return;
        };
        let last = rects.last().copied().unwrap_or(*first);
        let track = RECT {
            left: first.left,
            top: first.top,
            right: last.right,
            bottom: first.bottom,
        };
        let radius = rect_height(&track) as f32 * 0.5;
        let track_fill = color([0.16, 0.28, 0.44, 0.22], alpha);
        let track_stroke = color([0.40, 0.80, 0.98, 0.10], alpha);
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            track,
            radius,
            track_fill,
            track_stroke,
            0.8,
        );
        // 1px separators between segments.
        for rect in rects.iter().skip(1) {
            let inset = dip_to_px(7, dpi);
            let sep = RECT {
                left: rect.left,
                top: track.top + inset,
                right: rect.left + 1,
                bottom: track.bottom - inset,
            };
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                sep,
                0.5,
                color([0.68, 0.86, 1.0, 0.14], alpha),
                color([0.68, 0.86, 1.0, 0.0], alpha),
                0.0,
            );
        }
        for (index, button) in buttons.iter().enumerate() {
            let Some(rect) = rects.get(index).copied() else {
                continue;
            };
            if hover_action == Some(index) {
                let inset = dip_to_px(2, dpi).max(1);
                let highlight = RECT {
                    left: rect.left + inset,
                    top: rect.top + inset,
                    right: rect.right - inset,
                    bottom: rect.bottom - inset,
                };
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    highlight,
                    (radius - inset as f32).max(2.0),
                    color([0.34, 0.74, 1.0, 0.16], alpha),
                    color([0.34, 0.74, 1.0, 0.0], alpha),
                    0.0,
                );
            }
            self.draw_island_text_ellipsis(
                target,
                button.label,
                rect,
                Some(&formats.action),
                island_text_rgba(alpha, self.island.tokens.light),
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }
    }

    fn draw_island_waveform(
        &self,
        target: &ID2D1RenderTarget,
        rect: RECT,
        dpi: u32,
        now_ms: u64,
        playing: bool,
        alpha: f32,
    ) {
        self.draw_island_waveform_with_bars(
            target, rect, dpi, now_ms, playing, alpha, 7, false, false,
        );
    }

    /// Thin, equidistant rounded spectrum bars (5~7) with soft edge fade. The
    /// bar cluster adapts to the available slot: narrow resident slots stay
    /// thin, wide expanded right columns widen the bars uniformly to fill the
    /// safe width instead of leaving a hollow square block.
    /// `paused_dim`: expanded media pauses dim the bars (static/weak breathing)
    /// so paused is clearly distinct from playing; resident keeps the contrast
    /// floor in both states.
    #[allow(clippy::too_many_arguments)]
    fn draw_island_waveform_with_bars(
        &self,
        target: &ID2D1RenderTarget,
        rect: RECT,
        dpi: u32,
        now_ms: u64,
        playing: bool,
        alpha: f32,
        bar_count: usize,
        paused_dim: bool,
        vertical: bool,
    ) {
        if rect_width(&rect) <= 2 || rect_height(&rect) <= 2 || bar_count < 2 {
            return;
        }
        let scale = dpi.max(96) as f32 / 96.0;
        // Rotated (side-docked resident) bars use the long vertical axis as
        // the bar layout axis and the short horizontal axis for bar lengths,
        // i.e. the exact 90° rotation of the horizontal resident spectrum.
        let available_w = if vertical {
            rect_height(&rect) as f32
        } else {
            rect_width(&rect) as f32
        };
        let slot_dip = available_w / scale;
        let dense = slot_dip > 52.0;
        // Compact resident bars open their spacing moderately as the media
        // slot widens (26 -> 42 DIP): gap 1.8 -> ~2.7 DIP, bar <= 3.0 DIP.
        let gap = if dense {
            4.4 * scale
        } else {
            ((1.8 + (slot_dip - 26.0).clamp(0.0, 16.0) * 0.055) * scale).max(1.0)
        };
        let max_bar_w = if dense {
            5.6 * scale
        } else if slot_dip > 34.0 {
            3.0 * scale
        } else {
            2.8 * scale
        };
        let target_total = if dense {
            available_w * 0.78
        } else {
            available_w
        };
        let bar_w = ((target_total - gap * (bar_count - 1) as f32) / bar_count as f32)
            .clamp(1.0 * scale, max_bar_w);
        let total_w = bar_w * bar_count as f32 + gap * (bar_count - 1) as f32;
        let start_x = if vertical {
            rect.top as f32 + (available_w - total_w) * 0.5
        } else {
            rect.left as f32 + (available_w - total_w) * 0.5
        };
        let center_axis = if vertical {
            (rect.left + rect.right) as f32 * 0.5
        } else {
            (rect.top + rect.bottom) as f32 * 0.5
        };
        let max_h = if vertical {
            rect_width(&rect) as f32 * 0.88
        } else {
            rect_height(&rect) as f32 * 0.88
        };
        let paused_style = paused_dim && !playing;
        // Real system-audio spectrum: when the WASAPI loopback tap is live,
        // playing bars follow the 7 live frequency bands instead of the
        // procedural fallback. Paused bars stay on the low static profile.
        let live_bands: Option<[f32; crate::island::spectrum::BAND_COUNT]> = if playing {
            self.island
                .spectrum
                .as_ref()
                .filter(|tap| tap.is_live())
                .map(|tap| tap.snapshot())
        } else {
            None
        };
        let min_h = if paused_style {
            (2.6 * scale).min(max_h)
        } else if live_bands.is_some() {
            (max_h * 0.06).max(2.6 * scale).min(max_h)
        } else {
            (max_h * 0.30).max(2.6 * scale).min(max_h)
        };
        let phase = now_ms as f32 * if paused_style { 0.0012 } else { 0.006 };
        let bar_rgb = if paused_style {
            [0.50, 0.70, 0.86]
        } else {
            [0.62, 0.94, 1.0]
        };
        let floor_fraction = if paused_style {
            0.55
        } else {
            RESIDENT_FG_MIN_ALPHA_FRACTION
        };
        let edge_floor = if paused_style { 0.76 } else { 0.78 };
        // Global fade still applies to the whole capsule (`alpha`), but each
        // bar keeps a minimum contrast floor relative to it so light/illustration
        // wallpapers never wash bars into ghost dots.
        let alpha_floor = alpha * floor_fraction;
        for index in 0..bar_count {
            let t = index as f32 / (bar_count - 1) as f32;
            // 1 at the center, 0 at the ends; only a gentle alpha taper and
            // NEVER a height collapse, so edge bars stay real rounded bars.
            let edge = (std::f32::consts::PI * t).sin().sqrt();
            let wave = if playing {
                if let Some(bands) = live_bands {
                    let pos = if bar_count > 1 {
                        index as f32 * (crate::island::spectrum::BAND_COUNT - 1) as f32
                            / (bar_count - 1) as f32
                    } else {
                        0.0
                    };
                    let lo = pos.floor() as usize;
                    let hi = (lo + 1).min(crate::island::spectrum::BAND_COUNT - 1);
                    let frac = pos - lo as f32;
                    let energy = bands[lo] * (1.0 - frac) + bands[hi] * frac;
                    (0.10 + 0.90 * energy).clamp(0.10, 1.0)
                } else {
                    let primary = (phase + index as f32 * 0.86).sin() * 0.5 + 0.5;
                    let secondary = (phase * 0.61 + index as f32 * 1.63).cos() * 0.5 + 0.5;
                    (0.28 + 0.56 * primary * secondary + 0.16 * edge).clamp(0.24, 1.0)
                }
            } else if paused_style {
                // Expanded paused: low static profile with varied heights (never
                // an equal-height barcode) plus a faint slow breathing drift.
                const PAUSED_PROFILE: [f32; 7] = [0.22, 0.34, 0.27, 0.44, 0.30, 0.37, 0.23];
                PAUSED_PROFILE[index % PAUSED_PROFILE.len()]
                    + 0.025 * (phase * 0.5 + index as f32 * 0.7).sin()
            } else {
                // Resident paused: calm low breathing bars, still clearly not dots.
                0.42 + 0.06 * (phase * 0.5 + index as f32 * 0.5).sin()
            };
            let height = (max_h * wave).max(min_h);
            let pos = start_x + index as f32 * (bar_w + gap);
            let bar = if vertical {
                RECT {
                    left: (center_axis - height * 0.5).round() as i32,
                    top: pos.round() as i32,
                    right: (center_axis + height * 0.5).round() as i32,
                    bottom: (pos + bar_w).round() as i32,
                }
            } else {
                RECT {
                    left: pos.round() as i32,
                    top: (center_axis - height * 0.5).round() as i32,
                    right: (pos + bar_w).round() as i32,
                    bottom: (center_axis + height * 0.5).round() as i32,
                }
            };
            let bar_alpha = (alpha
                * (edge_floor + (1.0 - edge_floor) * edge)
                * (if paused_style {
                    0.80 + 0.10 * wave
                } else {
                    0.86 + 0.14 * wave
                }))
            .max(alpha_floor)
            .min(alpha);
            let clamped = if paused_style {
                D2D1_COLOR_F {
                    r: bar_rgb[0],
                    g: bar_rgb[1],
                    b: bar_rgb[2],
                    a: bar_alpha,
                }
            } else {
                clamp_resident_foreground(bar_rgb, bar_alpha)
            };
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                bar,
                bar_w * 0.5,
                clamped,
                D2D1_COLOR_F {
                    r: clamped.r,
                    g: clamped.g,
                    b: clamped.b,
                    a: 0.0,
                },
                0.0,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_island_progress_liquid(
        &self,
        target: &ID2D1RenderTarget,
        track: RECT,
        target_progress: f32,
        visual_progress: f32,
        now_ms: u64,
        alpha: f32,
        vertical: bool,
    ) {
        if rect_width(&track) <= 1 || rect_height(&track) <= 1 {
            return;
        }
        let radius = if vertical {
            rect_width(&track) as f32 * 0.5
        } else {
            rect_height(&track) as f32 * 0.5
        };
        let base = [0.74, 0.90, 1.0, 0.13];
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            track,
            radius,
            color(base, alpha),
            color(base, 0.0),
            0.0,
        );
        let fraction = visual_progress.clamp(0.0, 1.0);
        // While the target jumps, the spring overshoot reconciles through the
        // clamped fill; liquid surface settles softly.
        let fill = if vertical {
            let fill_h = ((rect_height(&track) as f32) * fraction).round() as i32;
            if fill_h <= 0 {
                return;
            }
            RECT {
                left: track.left,
                top: track.top,
                right: track.right,
                bottom: track.top + fill_h.max(1),
            }
        } else {
            let fill_w = ((rect_width(&track) as f32) * fraction).round() as i32;
            if fill_w <= 0 {
                return;
            }
            RECT {
                left: track.left,
                top: track.top,
                right: track.left + fill_w.max(1),
                bottom: track.bottom,
            }
        };
        let liquid_fg = clamp_resident_foreground([0.28, 0.80, 1.0], alpha);
        let liquid = [liquid_fg.r, liquid_fg.g, liquid_fg.b, 0.95];
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            fill,
            radius,
            color(liquid, alpha),
            color(liquid, 0.0),
            0.0,
        );
        // Liquid sheen moving with the fill edge (rotates with the track).
        let shimmer = if vertical {
            let shimmer_y = track.top as f32 + fraction * rect_height(&track) as f32;
            let shimmer_h = (rect_width(&track) as f32 * 0.9).max(2.0);
            RECT {
                left: track.left,
                top: (shimmer_y - shimmer_h * 0.5).max(track.top as f32).round() as i32,
                right: track.right,
                bottom: (shimmer_y + shimmer_h * 0.5)
                    .min(track.bottom as f32)
                    .round() as i32,
            }
        } else {
            let shimmer_x = track.left as f32 + fraction * rect_width(&track) as f32;
            let shimmer_w = (rect_height(&track) as f32 * 0.9).max(2.0);
            RECT {
                left: (shimmer_x - shimmer_w * 0.5).max(track.left as f32).round() as i32,
                top: track.top,
                right: (shimmer_x + shimmer_w * 0.5)
                    .min(track.right as f32)
                    .round() as i32,
                bottom: track.bottom,
            }
        };
        let shimmer_span = if vertical {
            rect_height(&shimmer)
        } else {
            rect_width(&shimmer)
        };
        if shimmer_span > 1 {
            let pulse = 0.20 + 0.10 * ((now_ms as f32 * 0.004).sin() * 0.5 + 0.5);
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                shimmer,
                radius,
                color([0.92, 0.97, 1.0, pulse], alpha),
                color([0.92, 0.97, 1.0, 0.0], 0.0),
                0.0,
            );
        }
        let _ = target_progress;
    }

    /// Current adaptive halo parameters for island text. Translucent glass
    /// gets a stronger shadow, opaque solid barely any.
    fn current_island_text_shadow(&self, text_alpha: f32) -> IslandTextShadow {
        let material = IslandMaterialPalette::for_setting(&self.island.settings.material);
        let blur_active = !self.island_is_low_power_blur_disabled();
        island_text_shadow(
            &self.island.settings.material,
            material.uses_blur,
            blur_active,
            text_alpha,
            self.island.dpi,
        )
    }

    /// Island text with an adaptive readability halo drawn first. Every
    /// island caption (titles, details, actions, values, glyphs) goes through
    /// this single wrapper so text contrast follows the selected material.
    #[allow(clippy::too_many_arguments)]
    fn draw_island_text_ellipsis(
        &self,
        target: &ID2D1RenderTarget,
        text: &str,
        rect: RECT,
        format: Option<&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat>,
        fill: D2D1_COLOR_F,
        h_align: DWRITE_TEXT_ALIGNMENT,
        v_align: DWRITE_PARAGRAPH_ALIGNMENT,
        ellipsis: bool,
    ) {
        let shadow = self.current_island_text_shadow(fill.a);
        if shadow.alpha > 0.0 {
            let shadow_rect = RECT {
                left: rect.left + shadow.dx_px,
                top: rect.top + shadow.dy_px,
                right: rect.right + shadow.dx_px,
                bottom: rect.bottom + shadow.dy_px,
            };
            self.draw_d2d_text_ellipsis(
                target,
                text,
                shadow_rect,
                format,
                color([0.0, 0.012, 0.03, shadow.alpha], 1.0),
                h_align,
                v_align,
                ellipsis,
            );
        }
        self.draw_d2d_text_ellipsis(target, text, rect, format, fill, h_align, v_align, ellipsis);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_island_tabular_text(
        &self,
        target: &ID2D1RenderTarget,
        text: &str,
        rect: RECT,
        format: Option<&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat>,
        fill: D2D1_COLOR_F,
        h_align: DWRITE_TEXT_ALIGNMENT,
        v_align: DWRITE_PARAGRAPH_ALIGNMENT,
    ) {
        let (Some(format), Some(factory)) = (format, self.dwrite_factory.as_ref()) else {
            return;
        };
        if text.is_empty() || rect_width(&rect) <= 0 || rect_height(&rect) <= 0 {
            return;
        }
        self.ensure_brush_cache(target);
        let Some(brush) = self.cached_brush(target, fill) else {
            return;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: COM calls with valid buffers on the UI thread.
        let Ok(layout) = (unsafe {
            factory.CreateTextLayout(
                &wide,
                format,
                rect_width(&rect) as f32,
                rect_height(&rect) as f32,
            )
        }) else {
            return;
        };
        // SAFETY: COM calls on live layout objects; tabular figures keep
        // numeric values from shifting during countdowns/percentage updates.
        unsafe {
            if let Ok(typography) = factory.CreateTypography() {
                if typography
                    .AddFontFeature(DWRITE_FONT_FEATURE {
                        nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                        parameter: 1,
                    })
                    .is_ok()
                {
                    let _ = layout.SetTypography(
                        &typography,
                        DWRITE_TEXT_RANGE {
                            startPosition: 0,
                            length: wide.len() as u32,
                        },
                    );
                }
            }
            let _ = layout.SetTextAlignment(h_align);
            let _ = layout.SetParagraphAlignment(v_align);
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            if let Ok(sign) = factory.CreateEllipsisTrimmingSign(format) {
                let _ = layout.SetTrimming(&trimming, &sign);
            }
            let shadow = self.current_island_text_shadow(fill.a);
            if shadow.alpha > 0.0 {
                if let Some(shadow_brush) =
                    self.cached_brush(target, color([0.0, 0.012, 0.03, shadow.alpha], 1.0))
                {
                    target.DrawTextLayout(
                        Vector2 {
                            X: (rect.left + shadow.dx_px) as f32,
                            Y: (rect.top + shadow.dy_px) as f32,
                        },
                        &layout,
                        &shadow_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
            }
            target.DrawTextLayout(
                Vector2 {
                    X: rect.left as f32,
                    Y: rect.top as f32,
                },
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    unsafe fn paint_island_window(&mut self, hwnd: HWND) {
        let mut paint = PAINTSTRUCT::default();
        // SAFETY: begins and ends the paint cycle for the island host.
        let dc = unsafe { BeginPaint(hwnd, &mut paint) };
        if dc.0.is_null() {
            return;
        }
        if self.island.visible && !self.island.fullscreen_hidden {
            let _ = self.render_island_frame();
        }
        // SAFETY: balances `BeginPaint`.
        let _ = unsafe { EndPaint(hwnd, &paint) };
    }

    // ── Windowing / input ─────────────────────────────────────────────────

    pub(crate) unsafe extern "system" fn island_wnd_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let app = if message == WM_NCCREATE {
            let create = lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
            let app = if let Some(create) = create.as_ref() {
                create.lpCreateParams as *mut Self
            } else {
                std::ptr::null_mut()
            };
            // SAFETY: the create structure carries the app pointer.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize) };
            app
        } else {
            // SAFETY: plain user-data lookup.
            unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self }
        };
        if let Some(app) = unsafe { app.as_mut() } {
            return unsafe { app.handle_island_message(hwnd, message, wparam, lparam) };
        }
        // SAFETY: default handling before the app pointer exists.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    unsafe fn handle_island_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            crate::constants::ISLAND_FRAME_MESSAGE => {
                self.island.frame_clock.consume();
                self.island.last_frame_message_ms = IslandHost::now_ms();
                self.island_tick();
                return LRESULT(0);
            }
            WM_NCHITTEST => {
                // Only the visible island body is interactive; host padding
                // outside it passes through via the window region.
                let mut point = screen_point_from_lparam(lparam);
                // SAFETY: `point` is writable and hwnd is live.
                let _ = unsafe { ScreenToClient(hwnd, &mut point) };
                if self.island_hit_test_client(point) {
                    return LRESULT(HTCLIENT as isize);
                }
                return LRESULT(HTTRANSPARENT as isize);
            }
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                unsafe { self.paint_island_window(hwnd) };
                return LRESULT(0);
            }
            WM_DESTROY => {
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                if self.island.fullscreen_hidden {
                    return LRESULT(0);
                }
                if self.island.drag_pending || self.island.drag_active {
                    // SAFETY: plain async key-state query.
                    let async_down =
                        (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
                    let polled_down = self.island.game_mode_active && self.island.game_pointer_down;
                    if !async_down && !polled_down {
                        self.island_finish_drag();
                        return LRESULT(0);
                    }
                    let mut cursor = POINT::default();
                    // SAFETY: `cursor` is writable.
                    if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                        if !self.island.drag_active
                            && island_drag_threshold_reached(
                                self.island.drag_start_cursor,
                                cursor,
                                self.island.dpi.max(96),
                            )
                        {
                            self.island_begin_drag();
                        }
                        if self.island.drag_active {
                            self.island_update_drag(cursor);
                        }
                    }
                    return LRESULT(0);
                }
                let point = client_point_from_lparam(lparam);
                let inside = self.island_hit_test_client(point);
                if inside {
                    if !self.island.hovered {
                        self.island.hovered = true;
                        // SAFETY: registers a leave notification for this window.
                        let mut track = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = unsafe { TrackMouseEvent(&mut track) };
                    }
                    self.island_update_hover_action(point);
                } else if self.island.hovered {
                    self.island.hovered = false;
                    self.island.hover_action = None;
                }
                self.island_invalidate();
                return LRESULT(0);
            }
            // WM_KILLFOCUS / WM_CANCELMODE: clear hover timer, hover/press
            // targets and any residual drag/pressed state immediately.
            0x0008 | 0x001F => {
                self.island_clear_pointer_state();
                return LRESULT(0);
            }
            0x0215 => {
                // WM_CAPTURECHANGED: never leave the Idle press or an edge
                // drag latched if capture is lost while the button is held.
                if self.island.drag_active || self.island.drag_pending {
                    self.island_finish_drag();
                }
                if self.island.model.idle_pressed {
                    self.island.model.set_idle_pressed(false);
                    self.island_invalidate();
                }
                return LRESULT(0);
            }
            0x02A3 => {
                // WM_MOUSELEAVE
                self.island.hovered = false;
                self.island.hover_action = None;
                self.island.hover_enter_ms = 0;
                self.island.model.set_idle_hover(false);
                self.island_invalidate();
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                let now = IslandHost::now_ms();
                let woke_from_hidden = self.island.hidden_wake_click;
                self.island.hidden_wake_click = false;
                if self.island.drag_active {
                    // Drag release snaps to the edge and persists placement;
                    // it never also counts as a click.
                    self.island_finish_drag();
                    return LRESULT(0);
                }
                self.island.drag_pending = false;
                if self.island.model.current.is_none() {
                    if self.island.model.idle_pressed {
                        let (main, second) = self.island_content_rects();
                        let tolerance = island_idle_hit_tolerance_px(self.island.dpi);
                        let hit =
                            point_hits_island_with_tolerance(point, main, second, tolerance, true);
                        self.island.model.set_idle_pressed(false);
                        if hit && self.island.visible && !self.island.fullscreen_hidden {
                            self.island.model.trigger_idle_click(now);
                            self.island.last_interaction_ms = now;
                            // Click greeting overlay is active: enter the high
                            // rate 16 ms cadence immediately (no 33 ms beat).
                            self.island_ensure_timer(ISLAND_ANIM_INTERVAL_MS);
                        }
                        self.island_invalidate();
                    }
                    // Release only our own capture (a lost press may have
                    // been cleared by WM_CAPTURECHANGED/reset).
                    // SAFETY: plain capture ownership query.
                    if unsafe { GetCapture() } == hwnd {
                        // SAFETY: this window currently owns the capture.
                        let _ = unsafe { ReleaseCapture() };
                    }
                    return LRESULT(0);
                }
                // If an event arrived mid-press, the Idle branch above is
                // skipped; still release our capture before handling the
                // active click.
                // SAFETY: plain capture ownership query.
                if unsafe { GetCapture() } == hwnd {
                    // SAFETY: this window currently owns the capture.
                    let _ = unsafe { ReleaseCapture() };
                }
                if woke_from_hidden {
                    // A press that woke a hidden active session only restores
                    // the island; its release must not also expand/click the
                    // event underneath.
                    return LRESULT(0);
                }
                self.island_handle_click(point, false);
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                if self.island.model.current.is_none() {
                    return LRESULT(0);
                }
                self.island_handle_click(point, true);
                return LRESULT(0);
            }
            WM_DPICHANGED | 0x007E => {
                let _ = self.island_reposition();
                self.island_invalidate();
                return LRESULT(0);
            }
            0x031E => {
                // WM_DISPLAYCHANGE
                let _ = self.island_reposition();
                self.island_invalidate();
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                // Idle press starts the elastic compression + click blink
                // feedback; any press on the capsule body becomes a pending
                // edge drag until it moves past the 4-6 px threshold.
                let point = client_point_from_lparam(lparam);
                // The game-mode poller may have already consumed this press
                // (hidden-strip wake or a drag in progress).
                if self.island.hidden_wake_click
                    || (self.island.game_mode_active && self.island.drag_pending)
                {
                    return LRESULT(0);
                }
                let hidden_strip = self.island.model.idle_hidden || self.island.model.manual_hidden;
                if hidden_strip
                    && self.island.visible
                    && !self.island.fullscreen_hidden
                    && self.island_hit_test_client(point)
                {
                    // Pressing the hidden strip wakes the island immediately
                    // (no drag start); releasing then greets as a normal click.
                    let wake_now = IslandHost::now_ms();
                    self.island.model.note_hidden_wake(wake_now);
                    self.island.hidden_strip_hover = false;
                    self.island.hidden_wake_click = true;
                    self.island.last_interaction_ms = wake_now;
                    self.island_ensure_timer(ISLAND_ANIM_INTERVAL_MS);
                    self.island.last_render_ms = 0;
                    self.island_invalidate();
                }
                if self.island.visible
                    && !self.island.fullscreen_hidden
                    && !hidden_strip
                    && self.island_hit_test_client(point)
                {
                    let on_action = self.island_point_on_action(point);
                    if !on_action {
                        let mut cursor = POINT::default();
                        // SAFETY: `cursor` is writable and hwnd is live.
                        if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                            self.island.drag_pending = true;
                            self.island.drag_active = false;
                            self.island.drag_start_cursor = cursor;
                            let mut rect = RECT::default();
                            // SAFETY: `rect` is writable; fall back to cached.
                            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
                                self.island.drag_start_window = rect;
                            } else {
                                self.island.drag_start_window = self.island.window_rect;
                            }
                            // SAFETY: hwnd is live and the button is down.
                            let _ = unsafe { SetCapture(hwnd) };
                        }
                    }
                }
                if self.island.model.current.is_none()
                    && self.island.visible
                    && !self.island.fullscreen_hidden
                    && !self.island.model.expression_dormant
                {
                    let (main, second) = self.island_content_rects();
                    let tolerance = island_idle_hit_tolerance_px(self.island.dpi);
                    if point_hits_island_with_tolerance(point, main, second, tolerance, true) {
                        self.island.model.set_idle_pressed(true);
                        self.island_invalidate();
                    }
                }
                return LRESULT(0);
            }
            _ => {}
        }
        let _ = wparam;
        let _ = lparam;
        // SAFETY: default handling for unhandled messages.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Clears every transient pointer/interaction target on focus loss,
    /// cancel-mode, lock or mode switches so no hover timer, pressed squash or
    /// stale expression arc survives into the next interaction.
    fn island_clear_pointer_state(&mut self) {
        if self.island.drag_active || self.island.drag_pending {
            self.island_finish_drag();
        }
        self.island.hovered = false;
        self.island.hover_action = None;
        self.island.hover_enter_ms = 0;
        self.island.hidden_wake_click = false;
        self.island.hidden_strip_hover = false;
        self.island.drag_pending = false;
        self.island.game_pointer_down = false;
        // Drops hover/press/gaze/dodge and snaps residual brow/arc springs to
        // neutral on the same frame (no lingering warning arcs after focus loss).
        self.island.model.clear_pointer_and_arcs();
        self.island.frame_metrics.focus_clears =
            self.island.frame_metrics.focus_clears.saturating_add(1);
        self.island.last_render_ms = 0;
        self.island_invalidate();
    }

    fn island_update_hover_action(&mut self, point: POINT) {
        if !self.island.model.expanded {
            self.island.hover_action = None;
            return;
        }
        let Some(event) = self.island.model.current.as_ref() else {
            self.island.hover_action = None;
            return;
        };
        let (main, _) = self.island_content_rects();
        let count = event_actions(event, self.island.media.playing).len();
        let rects = expanded_action_rects_for(event, main, count, self.island.dpi.max(96));
        self.island.hover_action = rects.iter().position(|rect| point_in_rect(rect, point));
    }

    fn island_point_on_action(&self, point: POINT) -> bool {
        if !self.island.model.expanded {
            return false;
        }
        let Some(event) = self.island.model.current.as_ref() else {
            return false;
        };
        let (main, _) = self.island_content_rects();
        let buttons = event_actions(event, self.island.media.playing);
        let rects = expanded_action_rects_for(event, main, buttons.len(), self.island.dpi.max(96));
        rects.iter().any(|rect| point_in_rect(rect, point))
    }

    /// Game-mode overlay drag fallback. Legacy mouse messages may never reach
    /// the topmost island while a game is focused, so poll the global left
    /// button and cursor on each tick and feed them into the normal drag state
    /// machine (`drag_pending` -> `island_begin_drag` -> `island_update_drag`).
    fn island_poll_game_drag(&mut self, now: u64) {
        if !self.island.game_mode_active {
            self.island.game_pointer_down = false;
            return;
        }
        if !self.island.visible || self.island.fullscreen_hidden {
            self.island.game_pointer_down = false;
            return;
        }
        let hwnd = self.island.hwnd;
        if !window_valid(hwnd) {
            self.island.game_pointer_down = false;
            return;
        }
        // SAFETY: plain async key-state query.
        let left_down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let was_down = self.island.game_pointer_down;
        self.island.game_pointer_down = left_down;
        // If the release message never reached the island, clear the wake
        // latch here so the next press is not ignored.
        if !left_down && was_down && self.island.hidden_wake_click {
            self.island.hidden_wake_click = false;
        }
        let mut cursor = POINT::default();
        // SAFETY: `cursor` is writable.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            return;
        }
        if self.island.drag_active || self.island.drag_pending {
            if !left_down {
                self.island_finish_drag();
                return;
            }
            if !self.island.drag_active
                && island_drag_threshold_reached(
                    self.island.drag_start_cursor,
                    cursor,
                    self.island.dpi.max(96),
                )
            {
                self.island_begin_drag();
            }
            if self.island.drag_active {
                self.island_update_drag(cursor);
            }
            return;
        }
        if !left_down || was_down || self.island.hidden_wake_click {
            return;
        }
        let mut local = cursor;
        // SAFETY: `local` is writable and hwnd is live.
        let _ = unsafe { ScreenToClient(hwnd, &mut local) };
        if !self.island_hit_test_client(local) {
            return;
        }
        let hidden_strip = self.island.model.idle_hidden || self.island.model.manual_hidden;
        if hidden_strip {
            self.island.model.note_hidden_wake(now);
            self.island.hidden_strip_hover = false;
            self.island.hidden_wake_click = true;
            self.island.last_interaction_ms = now;
            self.island_ensure_timer(ISLAND_ANIM_INTERVAL_MS);
            self.island.last_render_ms = 0;
            self.island_invalidate();
            write_diagnostic_log_entry(
                "Island hidden strip wake (game pointer poll)",
                DiagnosticLogLevel::Info,
            );
            return;
        }
        if self.island_point_on_action(local) {
            return;
        }
        self.island.drag_pending = true;
        self.island.drag_active = false;
        self.island.drag_start_cursor = cursor;
        let mut rect = RECT::default();
        // SAFETY: `rect` is writable; fall back to cached.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
            self.island.drag_start_window = rect;
        } else {
            self.island.drag_start_window = self.island.window_rect;
        }
        // SAFETY: hwnd is live and the button is down.
        let _ = unsafe { SetCapture(hwnd) };
        self.island.last_interaction_ms = now;
        self.island_ensure_timer(ISLAND_ANIM_INTERVAL_MS);
        write_diagnostic_log_entry(
            &format!(
                "Island game pointer press cursor=({},{})",
                cursor.x, cursor.y
            ),
            DiagnosticLogLevel::Info,
        );
    }

    /// Shared collapse-arbitration entry used by every collapse source. Keeps
    /// the diagnostics fields (`collapse_reason`, guard expiry, landed phase)
    /// in sync and logs the decision in debug builds.
    fn island_arbitrate_collapse(&mut self, now: u64, reason: CollapseReason) -> bool {
        let guard_before = self.island.model.collapse_guard_until_ms;
        let collapsed = self.island.model.arbitrate_collapse(now, reason);
        self.island.diag.collapse_reason = Some(reason);
        self.island.diag.collapse_guard_until_ms = self.island.model.collapse_guard_until_ms;
        self.island.diag.collapse_landed_expanded = self.island.model.expanded;
        self.island.diag.collapse_landed_phase = island_phase_label(self.island.model.phase());
        if island_diag_log_enabled() {
            write_diagnostic_log_entry(
                &format!(
                    "Island collapse arbitration reason={:?} collapsed={} guard_before={} guard_until_ms={} landed_phase={} base_session={:?}",
                    reason,
                    collapsed,
                    guard_before,
                    self.island.model.collapse_guard_until_ms,
                    self.island.diag.collapse_landed_phase,
                    self.island.model.base_session(),
                ),
                DiagnosticLogLevel::Info,
            );
        }
        collapsed
    }

    fn island_handle_click(&mut self, point: POINT, right_button: bool) {
        if !self.island.visible || self.island.fullscreen_hidden {
            return;
        }
        let now = IslandHost::now_ms();
        if self.island.model.input_throttled(now) {
            return;
        }
        let Some(event) = self.island.model.current.clone() else {
            return;
        };
        let (main, _) = self.island_content_rects();
        if !self.island_hit_test_client(point) {
            if self.island.model.expanded {
                self.island_arbitrate_collapse(now, CollapseReason::Manual);
                self.island_invalidate();
            }
            return;
        }
        if self.island.model.expanded && !right_button {
            let buttons = event_actions(&event, self.island.media.playing);
            let rects =
                expanded_action_rects_for(&event, main, buttons.len(), self.island.dpi.max(96));
            if let Some(index) = rects.iter().position(|rect| point_in_rect(rect, point)) {
                if let Some(button) = buttons.get(index) {
                    self.island_perform_action(button.action, now);
                    return;
                }
            }
            self.island_arbitrate_collapse(now, CollapseReason::Manual);
            self.island_invalidate();
            return;
        }
        if right_button {
            // Expanded right-click folds back to Resident; resident right-click
            // clears the current session (media gate dismissal / alert read)
            // and only lands on Idle when queue and suspended base are empty.
            let outcome = self.island.model.handle_right_click(now);
            match outcome {
                crate::island::model::RightClickOutcome::Collapsed { reason, .. } => {
                    self.island.diag.collapse_reason = Some(reason);
                    self.island.diag.right_click_action = "collapse_to_resident";
                    self.island.diag.collapse_guard_until_ms =
                        self.island.model.collapse_guard_until_ms;
                    self.island.diag.collapse_landed_expanded = self.island.model.expanded;
                    self.island.diag.collapse_landed_phase =
                        island_phase_label(self.island.model.phase());
                }
                crate::island::model::RightClickOutcome::Cleared {
                    cleared,
                    landed_phase,
                    landed_base,
                } => {
                    if cleared == EventKind::Media {
                        // Suppress re-promotion until playback state changes
                        // (pause/replay) or a different track arrives.
                        self.island.media.on_dismissed();
                    }
                    // Light confirmation glow on the independent overlay lane.
                    let _ = self.island.model.trigger_expression_overlay(
                        EyeExpression::Done,
                        now,
                        EXPRESSION_RIGHT_CLICK_GLOW_MS,
                        EyeExpression::Done.priority(),
                    );
                    self.island.last_interaction_ms = now;
                    self.island.diag.right_click_action = if cleared == EventKind::Media {
                        "clear_media"
                    } else {
                        "clear_session"
                    };
                    self.island.diag.collapse_landed_expanded = self.island.model.expanded;
                    self.island.diag.collapse_landed_phase = island_phase_label(landed_phase);
                    write_diagnostic_log_entry(
                        &format!(
                            "Island right-click action={} cleared={:?} landed_phase={} landed_base={:?} dismissed_key={}",
                            self.island.diag.right_click_action,
                            cleared,
                            self.island.diag.collapse_landed_phase,
                            landed_base,
                            self.island.media.dismissed_key,
                        ),
                        DiagnosticLogLevel::Info,
                    );
                }
                crate::island::model::RightClickOutcome::Ignored => {
                    self.island.diag.right_click_action = "ignored";
                }
            }
            if island_diag_log_enabled() {
                write_diagnostic_log_entry(
                    &format!(
                        "Island right-click outcome={:?} expanded={} phase={} guard_until_ms={}",
                        outcome,
                        self.island.model.expanded,
                        island_phase_label(self.island.model.phase()),
                        self.island.model.collapse_guard_until_ms,
                    ),
                    DiagnosticLogLevel::Info,
                );
            }
        } else if !self.island.model.expanded {
            self.island.foreground_at_expand = unsafe { GetForegroundWindow() };
            if self.island.model.expand(now, true) {
                // Expand entry: timestamp the request for first-frame timing
                // and switch to the 16 ms cadence right away. Formats/surface
                // are already prepared; the next paint only advances springs.
                self.island.note_expand_request();
                self.island_ensure_timer(ISLAND_ANIM_INTERVAL_MS);
            }
            self.island.last_interaction_ms = now;
        }
        self.island_invalidate();
    }

    fn island_begin_drag(&mut self) {
        let now = IslandHost::now_ms();
        self.island.last_interaction_ms = now;
        self.island.drag_pending = false;
        self.island.drag_active = true;
        self.island.hovered = false;
        self.island.hover_action = None;
        self.island.drag_start_edge =
            DockEdge::from_str(&self.island.settings.dock_edge).unwrap_or(DockEdge::Top);
        self.island.drag_start_offset = self.island.settings.dock_offset;
        self.island.model.begin_drag(now);
        self.island.model.set_idle_hover(false);
        self.island.model.set_idle_pressed(false);
        self.island.model.gaze.clear_target();
        self.island.last_render_ms = 0;
        self.island_invalidate();
        write_diagnostic_log_entry("Island edge drag started", DiagnosticLogLevel::Info);
    }

    /// Slides the capsule along the nearest edge of the monitor under the
    /// cursor. The capsule is always pinned to an edge while dragging (no
    /// free-floating center position, no automatic dodge).
    fn island_update_drag(&mut self, cursor: POINT) {
        let Some(monitor) = query_monitor_at_point(cursor) else {
            return;
        };
        let max_width = self.island_allowed_width_dip(&monitor);
        let scale = monitor.dpi.max(96) as f32 / 96.0;
        let current_edge =
            DockEdge::from_str(&self.island.settings.dock_edge).unwrap_or(DockEdge::Top);
        let hysteresis_px = (ISLAND_EDGE_SNAP_HYSTERESIS_DIP * scale).round() as i32;
        let edge = dock::snap_edge_hysteretic(&monitor, cursor, current_edge, hysteresis_px);
        let edge_changed = self.island.settings.dock_edge != edge.as_str();
        // Pulling the capsule outward past its docked edge folds it live into
        // the hidden strip (top -> drag up, bottom -> drag down, left -> drag
        // left, right -> drag right); releasing keeps it hidden until woken.
        let force_threshold = dip_to_px(ISLAND_FORCE_HIDE_DRAG_DIP.round() as i32, monitor.dpi);
        let outward_px = dock::drag_outward_px(self.island.drag_start_cursor, cursor, edge);
        // Hysteresis: crossing the threshold folds immediately; while already
        // folded, only pulling back clearly inside the threshold unfolds again.
        // Crossing to another dock edge cancels outward-fold so dragging from
        // top to a side/bottom edge simply repositions and never auto-hides.
        let was_drag_hide = self.island.model.drag_hide;
        let threshold = force_threshold.max(1);
        let outward_hidden = dock::outward_drag_folds(
            self.island.drag_start_edge,
            edge,
            self.island.drag_start_cursor,
            cursor,
            threshold,
            was_drag_hide,
        );
        self.island.model.set_drag_hide(outward_hidden);
        if was_drag_hide != self.island.model.drag_hide {
            write_diagnostic_log_entry(
                &format!(
                    "Island drag fold={} edge={} outward={}px cursor=({},{}) start=({},{})",
                    self.island.model.drag_hide,
                    edge.as_str(),
                    outward_px,
                    cursor.x,
                    cursor.y,
                    self.island.drag_start_cursor.x,
                    self.island.drag_start_cursor.y,
                ),
                DiagnosticLogLevel::Info,
            );
        }
        let force_flush = self.island.settings.auto_hide_idle
            || self.island.model.idle_hidden
            || self.island.model.manual_hidden
            || self.island.model.drag_hide;
        // Half of the anchor length along the edge keeps the pill inside
        // the work area at the two ends of every edge.
        let half_span_dip = if edge.is_vertical() { 46.0 } else { 70.0 };
        let half_span = (half_span_dip * scale).round() as i32;
        let offset = if edge == self.island.drag_start_edge {
            // Apply drag movement relative to where the drag began. A purely
            // outward drag (e.g. pulling straight up to hide) therefore keeps
            // the original horizontal offset instead of snapping to cursor X.
            let (host_w_dip, host_h_dip) = island_host_size_dip(max_width);
            let (work_span, delta) = match edge {
                DockEdge::Top | DockEdge::Bottom => (
                    (rect_width(&monitor.work) as f32 - (host_w_dip * scale).round()).max(1.0),
                    (cursor.x - self.island.drag_start_cursor.x) as f32,
                ),
                DockEdge::Left | DockEdge::Right => (
                    (rect_height(&monitor.work) as f32 - (host_h_dip * scale).round()).max(1.0),
                    (cursor.y - self.island.drag_start_cursor.y) as f32,
                ),
            };
            dock::clamp_offset(self.island.drag_start_offset + delta / work_span)
        } else {
            dock::edge_offset(&monitor, edge, cursor, half_span)
        };
        let rect = island_window_rect_docked(&monitor, max_width, edge, offset, force_flush);
        self.island.settings.dock_edge = edge.as_str().to_string();
        self.island.settings.dock_offset = offset;
        self.island.settings.dock_monitor = dock::monitor_key(&monitor);
        self.island.settings.dock_dpi = monitor.dpi;
        self.island.monitor = Some(monitor);
        self.island.dpi = monitor.dpi;
        self.island.model.max_width_dip = max_width;
        self.island.model.set_dock_vertical(edge.is_vertical());
        if edge_changed {
            // The capsule relocates to another anchor inside the host box;
            // drop the old client-coordinate region cache so it never unions
            // stale top/side anchors into a giant oval during the 90° morph.
            self.island.applied_region_rect = RECT::default();
            self.island.applied_region_corner = 0;
        }
        let hwnd = self.island.hwnd;
        if !window_valid(hwnd) {
            return;
        }
        if !rects_equal(&self.island.window_rect, &rect) {
            self.island.window_rect = rect;
            // SAFETY: plain placement; never activates the island window.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    rect.left,
                    rect.top,
                    rect_width(&rect),
                    rect_height(&rect),
                    SWP_NOACTIVATE,
                );
            }
            if self.island.surface_width as i32 != rect_width(&rect)
                || self.island.surface_height as i32 != rect_height(&rect)
            {
                self.island.surface = None;
                self.island.surface_width = 0;
                self.island.surface_height = 0;
            }
            if self.island.formats_dpi != monitor.dpi {
                self.island.formats = None;
                self.island.formats_dpi = 0;
            }
            if self.island.backdrop.is_available() {
                self.island.backdrop.reattach(hwnd);
            }
        }
        self.island.last_render_ms = 0;
        self.island_invalidate();
    }

    /// Ends a pending or active drag. Active drags persist the snapped edge
    /// + normalized offset and resume the paused Stage 1 countdown.
    fn island_finish_drag(&mut self) {
        let was_active = self.island.drag_active;
        self.island.drag_pending = false;
        self.island.drag_active = false;
        // SAFETY: plain capture ownership query.
        if unsafe { GetCapture() } == self.island.hwnd {
            // SAFETY: this window currently owns the capture.
            let _ = unsafe { ReleaseCapture() };
        }
        if was_active {
            let now = IslandHost::now_ms();
            self.island.last_interaction_ms = now;
            self.island.model.end_drag(now);
            self.island.settings.save();
            let _ = self.island_reposition();
            write_diagnostic_log_entry(
                &format!(
                    "Island docked edge={} offset={:.3} monitor={} dpi={} hidden={}",
                    self.island.settings.dock_edge,
                    self.island.settings.dock_offset,
                    self.island.settings.dock_monitor,
                    self.island.settings.dock_dpi,
                    self.island.model.manual_hidden
                ),
                DiagnosticLogLevel::Info,
            );
        }
        self.island.last_render_ms = 0;
        self.island_invalidate();
    }

    /// One-click "reset to top center" entry (tray menu). Clears the stored
    /// dock placement so the island returns to top-center on the policy
    /// monitor.
    pub(crate) fn island_reset_position(&mut self) {
        self.island.settings.dock_edge = "top".to_string();
        self.island.settings.dock_offset = 0.5;
        self.island.settings.dock_monitor.clear();
        self.island.settings.dock_dpi = 0;
        self.island.settings.save();
        self.island.model.set_dock_vertical(false);
        let _ = self.island_reposition();
        self.island.last_signature.clear();
        self.island.last_render_ms = 0;
        self.island_invalidate();
        write_diagnostic_log_entry(
            "Island position reset to top center",
            DiagnosticLogLevel::Info,
        );
    }

    fn island_perform_action(&mut self, action: IslandAction, now_ms: u64) {
        let Some(event) = self.island.model.current.clone() else {
            return;
        };
        match action {
            IslandAction::Collapse => {
                self.island.model.collapse();
            }
            IslandAction::TogglePlayPause => {
                // Local micro-update only: flip the label/waveform state in
                // place and hold the expanded shell open; never collapse or
                // rebuild the card on a play/pause toggle.
                media_control(IslandAction::TogglePlayPause);
                let next_playing = !self.island.media.playing;
                self.island
                    .media
                    .note_local_toggle(now_ms, Some(next_playing));
                if self.island.model.expanded {
                    self.island
                        .model
                        .defer_stage1_collapse(now_ms, MEDIA_TOGGLE_STABILITY_MS);
                    self.island.expanded_away_since_ms = 0;
                }
                self.island.last_render_ms = 0;
                self.island_invalidate();
            }
            IslandAction::NextTrack => {
                media_control(IslandAction::NextTrack);
                self.island.media.note_local_toggle(now_ms, None);
                self.island.last_interaction_ms = now_ms;
                // Independent overlay lane: feedback never rebuilds or
                // collapses the card; holds at least 1200 ms.
                let _ = self.island.model.trigger_expression_overlay(
                    EyeExpression::Happy,
                    now_ms,
                    EXPRESSION_ACTION_HOLD_MS.max(EyeExpression::Happy.dwell_ms()),
                    EyeExpression::Happy.priority(),
                );
                if self.island.model.expanded {
                    self.island
                        .model
                        .defer_stage1_collapse(now_ms, MEDIA_TOGGLE_STABILITY_MS);
                    self.island.expanded_away_since_ms = 0;
                }
                self.island.last_render_ms = 0;
                self.island_invalidate();
            }
            IslandAction::Copy => {
                let text = event
                    .copy_text
                    .clone()
                    .or_else(|| {
                        event
                            .kind
                            .eq(&EventKind::Clipboard)
                            .then(|| event.detail.clone())
                    })
                    .unwrap_or_default();
                if !text.is_empty() && write_clipboard_text(&text) {
                    // SAFETY: plain clipboard sequence query.
                    self.island.last_clipboard_seq = unsafe { GetClipboardSequenceNumber() };
                    self.island.last_clipboard_text = text.clone();
                    self.island.last_interaction_ms = now_ms;
                    // "已复制" feedback lives on the independent overlay lane:
                    // DoneTick holds >= 1200 ms and never shakes/re-expands
                    // the shell or replaces the base session.
                    let _ = self.island.model.trigger_expression_overlay(
                        EyeExpression::Done,
                        now_ms,
                        EXPRESSION_ACTION_HOLD_MS.max(EyeExpression::Done.dwell_ms()),
                        EyeExpression::Done.priority(),
                    );
                }
            }
            IslandAction::OpenFolder => {
                if let Some(path) = event.open_path.as_deref() {
                    open_in_explorer(path);
                    self.island.model.collapse();
                }
            }
        }
        self.island.last_render_ms = 0;
        self.island_invalidate();
    }

    // ── Tick / polling / fullscreen / monitor ─────────────────────────────

    fn island_ensure_timer(&mut self, interval_ms: u32) {
        if self.island.timer_interval_ms == interval_ms {
            return;
        }
        let target = self.island_timer_target();
        if target.0.is_null() {
            return;
        }
        // SAFETY: resets the app-owned timer to the new animation/status rate.
        unsafe {
            SetTimer(Some(target), ISLAND_TIMER_ID, interval_ms, None);
        }
        self.island.timer_interval_ms = interval_ms;
    }

    pub(crate) fn island_tick(&mut self) {
        if !window_valid(self.island.hwnd) || !self.island.settings.enabled {
            return;
        }
        let now = IslandHost::now_ms();
        let dt_ms = if self.island.last_tick_ms == 0 {
            16
        } else {
            now.saturating_sub(self.island.last_tick_ms).clamp(1, 80)
        };
        self.island.last_tick_ms = now;
        if self.island.last_interaction_ms == 0 {
            self.island.last_interaction_ms = now;
        }
        let dt = dt_ms as f32 / 1000.0;
        // Game mode overlay: games in fullscreen often hold mouse capture or
        // suppress legacy mouse messages for topmost overlays, which would
        // otherwise leave the capsule stuck in place. Poll the button/cursor
        // directly and drive the same edge-drag state machine.
        self.island_poll_game_drag(now);
        // Weather resource lease: only read the taskbar feed while a weather
        // widget is actually selected; deselecting releases the poll.
        if self.island.settings.weather_widget_active()
            && !self.island.settings.mute
            && !self.island.game_mode_active
        {
            self.island_poll_weather(now);
        } else {
            self.island.last_weather_poll_ms = 0;
        }

        self.island
            .model
            .set_easter_eggs_enabled(self.island.settings.easter_eggs);
        self.island
            .model
            .set_auto_popup(self.island.settings.auto_popup);
        self.island.model.weather_mood = if self.island.settings.weather_widget_active()
            && !self.island.settings.mute
            && !self.island.game_mode_active
            && !self.island.model.dock_vertical
        {
            self.island.weather.as_ref().map(|weather| weather.icon)
        } else {
            None
        };
        // Fullscreen/game/exclusive window detection + monitor anchoring.
        if now.saturating_sub(self.island.last_secondary_poll_ms) >= ISLAND_SECONDARY_POLL_MS
            && !self.island.drag_active
        {
            self.island.last_secondary_poll_ms = now;
            self.island_poll_monitor(now);
            self.island_refresh_theme(false);
            if !self.island.game_mode_active {
                self.island_poll_screenshot(now);
                self.island_poll_warning(now);
            }
            let reduced = self.island.settings.effective_reduced_motion();
            self.island.model.set_reduced_motion(reduced);
        }
        if self.island.drag_active {
            // Drag pauses auto-collapse (model.begin_drag froze Stage 1) and
            // suppresses hover/outside-click logic; keep only repaint.
            self.island.frame_clock.set_active(false);
            self.island.frame_clock_active = false;
            let mut dirty =
                self.island
                    .model
                    .update(now, dt, self.island.model.max_width_dip, false);
            dirty |= self.island_ensure_formats();
            self.island_ensure_timer(ISLAND_ANIM_INTERVAL_MS);
            if dirty || self.island.model.is_animating(now) {
                self.island.last_render_ms = 0;
                self.island_invalidate();
            }
            return;
        }
        if self.island.fullscreen_hidden {
            self.island.model.set_expression_dormant(true);
            self.island.frame_clock.set_active(false);
            self.island.frame_clock_active = false;
            self.island_ensure_timer(ISLAND_STATUS_INTERVAL_MS);
            return;
        }
        self.island
            .model
            .set_expression_dormant(self.island.settings.mute);
        // Game mode resolves CPU/GPU/memory/FPS at 250 ms; otherwise compact
        // widgets are resolved at the same modest cadence while the Idle
        // capsule is horizontal. Event/expanded capsules pay no formatting.
        let idle_horizontal = self.island.model.current.is_none()
            && !self.island.model.dock_vertical
            && !self.island.settings.mute
            && !self.island.model.expression_dormant;
        if self.island.game_mode_active {
            if now.saturating_sub(self.island.last_game_hud_poll_ms) >= 250 {
                self.island_refresh_game_hud(now);
            }
            self.island.last_compact_widget_poll_ms = 0;
        } else if idle_horizontal
            && now.saturating_sub(self.island.last_compact_widget_poll_ms) >= 250
        {
            self.island_refresh_compact_widgets(now);
        }
        self.island.model.idle_width_dip = if !self.island.model.dock_vertical
            && !self.island.settings.mute
            && !self.island.model.expression_dormant
        {
            if self.island.game_mode_active {
                compact_widgets::game_hud_layout().total_width_dip
            } else {
                let layout = compact_widgets::idle_compact_layout(
                    self.island.compact_widgets.left.as_ref(),
                    self.island.compact_widgets.right.as_ref(),
                );
                layout.total_width_dip
            }
        } else {
            IDLE_WIDTH_DIP
        };

        // Idle-only pointer interaction: gaze follow and hover/press micro
        // feedback. Skipped entirely while fullscreen-hidden (early return
        // above) or while an event card is active.
        self.island_poll_pointer(now);
        if self.island.model.manual_hidden {
            // Dragging the island outward past its docked edge forces the
            // hidden strip regardless of the auto-hide option; it wakes on a
            // click, an event, or (when enabled) hovering the strip.
            self.island.model.set_idle_hidden(
                self.island.model.current.is_none() && !self.island.model.expanded,
            );
        } else if !self.island.settings.auto_hide_idle {
            self.island.model.set_idle_hidden(false);
        } else {
            let quiet =
                now.saturating_sub(self.island.last_interaction_ms) >= ISLAND_AUTO_HIDE_IDLE_MS;
            let can_hide = quiet
                && !self.island.settings.mute
                && self.island.model.current.is_none()
                && !self.island.model.expanded
                && !self.island.model.has_unread_alert(now);
            self.island.model.set_idle_hidden(can_hide);
        }

        // Reset idle timer interval so the animation loop only runs while
        // something is moving. Game mode keeps the HUD focused: transient
        // clipboard/media/screenshot/key events are suppressed while playing.
        if !self.island.game_mode_active {
            self.island_poll_clipboard(now);
            if self.island.last_media_poll_ms == 0
                || now.saturating_sub(self.island.last_media_poll_ms) >= MEDIA_POLL_EVAL_MS
            {
                self.island.last_media_poll_ms = now;
                self.island_poll_media(now);
            }
            self.island_poll_keys(now);
        }

        // Foreground loss and outside click collapse the expanded card.
        let foreground = unsafe { GetForegroundWindow() };
        if foreground != self.island.last_foreground_hwnd {
            let had_previous = !self.island.last_foreground_hwnd.0.is_null();
            self.island.last_foreground_hwnd = foreground;
            if had_previous
                && !foreground.0.is_null()
                && self.island.settings.easter_eggs
                && !self.island.settings.mute
                && !self.island.model.expanded
                && now.saturating_sub(self.island.last_peek_ms) >= 1200
                && self.island.model.trigger_expression_overlay(
                    EyeExpression::Peek,
                    now,
                    EyeExpression::Peek.dwell_ms(),
                    EyeExpression::Peek.priority(),
                )
            {
                self.island.last_peek_ms = now;
            }
            if self.island.model.expanded
                && self.island.model.expanded_pinned
                && foreground != self.island.foreground_at_expand
            {
                self.island_arbitrate_collapse(now, CollapseReason::FocusLoss);
            }
        }
        self.island_poll_outside_click();

        // A pinned (user-recalled) expanded card yields back to the resident
        // anchor soon after the pointer leaves it, so full dual cabins do not
        // linger over subtitles/danmaku.
        if self.island.model.expanded && self.island.model.expanded_pinned {
            let mut cursor = POINT::default();
            // SAFETY: plain cursor query.
            let over = unsafe { GetCursorPos(&mut cursor) }.is_ok() && {
                let mut local = cursor;
                // SAFETY: hwnd is live and `local` is writable.
                let _ = unsafe { ScreenToClient(self.island.hwnd, &mut local) };
                self.island_hit_test_client(local)
            };
            if over {
                self.island.expanded_away_since_ms = 0;
            } else if self.island.expanded_away_since_ms == 0 {
                self.island.expanded_away_since_ms = now;
            } else if now.saturating_sub(self.island.expanded_away_since_ms)
                >= EXPANDED_AWAY_COLLAPSE_MS
            {
                // Single arbitration funnel: the model's collapse guard
                // (extended by media/action holds) decides whether the card
                // may actually fold now.
                self.island_arbitrate_collapse(now, CollapseReason::HoverLeave);
                if !self.island.model.expanded {
                    self.island.expanded_away_since_ms = 0;
                }
            }
        } else {
            self.island.expanded_away_since_ms = 0;
        }

        let max_width = self
            .island
            .monitor
            .as_ref()
            .map(|monitor| self.island_allowed_width_dip(monitor))
            .unwrap_or_else(|| self.island.settings.max_width_dip as f32);
        let allow_hover = self.island.settings.hover_expand && !self.island.settings.low_power;
        let was_expanded = self.island.model.expanded;
        let was_fold_flush = self.island.model.idle_hidden
            || self.island.model.manual_hidden
            || self.island.model.drag_hide;
        let mut dirty = self.island.model.update(now, dt, max_width, allow_hover);
        // Animate the blur->fallback alpha blend so toggling blur availability
        // / low-power never causes a visible brightness jump.
        let shell_blur_desired = !self.island_is_low_power_blur_disabled()
            && IslandMaterialPalette::for_setting(&self.island.settings.material).uses_blur
            && self.island.model.current.is_some();
        let fallback_target = if shell_blur_desired { 0.0 } else { 1.0 };
        let fallback_mix_before = self.island.shell_fallback_mix;
        let follow = 1.0 - (-dt * 14.0).exp();
        let next_mix =
            fallback_mix_before + (fallback_target - fallback_mix_before) * follow.clamp(0.0, 1.0);
        self.island.shell_fallback_mix = if (fallback_target - next_mix).abs() < 0.002 {
            fallback_target
        } else {
            next_mix.clamp(0.0, 1.0)
        };
        let fallback_moving = (self.island.shell_fallback_mix - fallback_target).abs() > 0.001;
        if (self.island.shell_fallback_mix - fallback_mix_before).abs() > 0.0005 {
            dirty = true;
        }
        self.island.frame_metrics.press_scale =
            1.0 - 0.22 * self.island.model.springs.press_mix.value.clamp(0.0, 1.0);
        self.island.frame_metrics.expression_transitions = self.island.model.expression.transitions;
        self.island.frame_metrics.crossfade_max_delta =
            self.island.model.expression.last_crossfade_delta;
        self.island.frame_metrics.compositor_fallback_active =
            self.island_is_low_power_blur_disabled();
        if self.island.model.springs.is_settled() {
            self.island.frame_metrics.spring_settled_frames = self
                .island
                .frame_metrics
                .spring_settled_frames
                .saturating_add(1);
        }
        if !was_expanded && self.island.model.expanded {
            self.island.note_expand_request();
        }
        let is_fold_flush = self.island.model.idle_hidden
            || self.island.model.manual_hidden
            || self.island.model.drag_hide;
        if was_fold_flush && !is_fold_flush && !self.island.settings.auto_hide_idle {
            // Waking a drag-forced hidden strip restores the normal resting
            // gap when auto-hide does not own the zero gap.
            let _ = self.island_reposition();
        }
        if self.island_ensure_formats() {
            dirty = true;
        }
        let animating = self.island.model.is_animating(now);
        // Content text / clock tick for progress/percent values.
        let signature = self.island_signature(now);
        if signature != self.island.last_signature {
            self.island.last_signature = signature;
            self.island.frame_metrics.signature_rebuilds = self
                .island
                .frame_metrics
                .signature_rebuilds
                .saturating_add(1);
            dirty = true;
        }
        let idle_idle = self.island.model.current.is_none()
            && self.island.model.expression.current == EyeExpression::Idle;
        let high_rate = self.island.model.needs_high_rate(now) || fallback_moving;
        let target_interval = island_target_interval_ms(
            high_rate,
            animating,
            self.island.settings.low_power,
            idle_idle,
        );
        // Per-monitor VBlank frames drive genuinely animated high-rate spans
        // (overlay / transition / spring / echo); low-power and reduced-motion
        // stay on the quantised timer. A stalled pacer falls back to 16 ms.
        let frame_clock_requested =
            high_rate && !self.island.settings.low_power && !self.island.model.reduced_motion;
        if frame_clock_requested && !self.island.frame_clock_active {
            self.island.frame_clock_armed_ms = now;
            self.island.frame_clock_active = true;
        } else if !frame_clock_requested {
            self.island.frame_clock_active = false;
        }
        self.island.frame_clock.set_active(frame_clock_requested);
        let frame_recent = if !frame_clock_requested {
            true
        } else if self.island.last_frame_message_ms >= self.island.frame_clock_armed_ms
            && self.island.last_frame_message_ms != 0
        {
            now.saturating_sub(self.island.last_frame_message_ms) <= 80
        } else {
            now.saturating_sub(self.island.frame_clock_armed_ms) <= 120
        };
        let timer_interval = if frame_clock_requested && frame_recent {
            ISLAND_STATUS_INTERVAL_MS
        } else {
            target_interval
        };
        self.island_ensure_timer(timer_interval);
        self.island.frame_metrics.last_timer_interval_ms = timer_interval;
        if self.island.model.history_revision != self.island.history_revision_saved {
            self.island.history_revision_saved = self.island.model.history_revision;
            if let Err(error) = crate::island::model::save_history_file(self.island.model.history())
            {
                write_diagnostic_log_entry(
                    &format!("Island history save failed: {error}"),
                    DiagnosticLogLevel::Warning,
                );
            }
            // Opening the settings page shows the updated history snapshot.
            self.island.last_signature.clear();
        }
        if dirty || animating {
            self.island.last_render_ms = 0;
            self.island_invalidate();
        }
    }

    fn island_signature(&self, now: u64) -> String {
        let phase = self.island.model.phase();
        let event = self.island.model.current.as_ref();
        let playing = self.island.media.playing;
        let expanded = self.island.model.expanded;
        let hover_action = self.island.hover_action.unwrap_or(usize::MAX);
        let echo = if self.island.model.echo_active(now) {
            (self.island.model.echo_intensity(now) * 20.0) as u32
        } else {
            0
        };
        let wave_phase = if playing
            && matches!(
                phase,
                IslandPhase::Split | IslandPhase::Expanded | IslandPhase::Resident
            ) {
            (now / 55) % 64
        } else {
            0
        };
        let expression = self.island.model.expression.current;
        let overlay = self
            .island
            .model
            .expression_overlay(now)
            .map(|e| format!("{e:?}"))
            .unwrap_or_default();
        let idle_standby = if expression == EyeExpression::Idle
            && self.island.model.current.is_none()
            && !self.island.model.expression_dormant
        {
            face::idle_stage_for(now.saturating_sub(self.island.last_interaction_ms))
        } else {
            face::IdleStage::Active
        };
        let weather = self
            .island
            .weather
            .as_ref()
            .map(IslandWeather::summary)
            .unwrap_or_default();
        let compact_signature = if self.island.game_mode_active {
            format!("game:{}", self.island.game_hud.signature())
        } else {
            self.island.compact_widgets.signature()
        };
        // Only a threshold-crossing primitive mode (open capsule vs closed
        // arc/line) enters the repaint signature. Continuous lid/eye motion is
        // driven by the animation timer, not by signature rebuilds.
        let lid_avg = (self.island.model.springs.eye_lid_curve_l.value
            + self.island.model.springs.eye_lid_curve_r.value)
            * 0.5;
        let open_avg = (self.island.model.springs.eye_open_l.value
            + self.island.model.springs.eye_open_r.value)
            * 0.5;
        let arc_blend_bucket = signature_arc_bucket(lid_avg, open_avg);
        let hover_active = self.island.model.idle_hover;
        let pressed_target = self.island.model.idle_pressed;
        let theme_mode = if self.island.tokens.light {
            "light"
        } else {
            "dark"
        };
        let compositor_fallback_active = self.island_is_low_power_blur_disabled();
        // Diagnostic counters (`transitions`, `crossfade_max_delta`) stay in
        // IslandFrameMetrics and are intentionally decoupled from this visual
        // repaint signature so telemetry churn cannot trigger redraws.
        format!(
            "{phase:?}|{expanded}|{playing}|{hover_action}|{echo}|{wave_phase}|{}|{}|{}|{:?}|{}|{expression:?}|{overlay}|{idle_standby:?}|{compact_signature}|{weather}|{arc_blend_bucket}|{hover_active}|{pressed_target}|{theme_mode}|{compositor_fallback_active}",
            self.island.tokens.light,
            event.map(|e| e.title.as_str()).unwrap_or(""),
            event.map(|e| e.detail.as_str()).unwrap_or(""),
            event.and_then(|e| e.progress).map(|p| (p * 100.0) as i32),
            event.map(|e| e.expires_at_ms).unwrap_or(0),
        )
    }

    fn compact_disk_percent() -> Option<f32> {
        let mut free = 0u64;
        let mut total = 0u64;
        // SAFETY: both out-pointers are writable stack values.
        unsafe {
            GetDiskFreeSpaceExW(
                windows::core::w!("C:\\"),
                None,
                Some(&mut total),
                Some(&mut free),
            )
            .ok()?;
        }
        if total == 0 {
            return None;
        }
        Some((((total.saturating_sub(free)) as f64 / total as f64) * 100.0) as f32)
    }

    /// Resolves the game-mode HUD from the telemetry snapshot (memory, GPU
    /// usage, CPU/GPU temperature, foreground FPS). Only runs while
    /// `game_mode_active`.
    fn island_refresh_game_hud(&mut self, now: u64) {
        self.island.last_game_hud_poll_ms = now;
        let snapshot = self
            .island
            .hub
            .as_ref()
            .map(TelemetryHub::snapshot)
            .unwrap_or_default();
        let inputs = CompactWidgetInputs {
            gpu_percent: snapshot.gpu.as_ref().map(|gpu| gpu.usage_percent),
            memory_percent: snapshot.memory.as_ref().map(|memory| memory.usage_percent),
            fps: snapshot.fps.map(|fps| fps.fps),
            cpu_temp_c: snapshot
                .temperature
                .as_ref()
                .and_then(|temperature| temperature.cpu_c),
            gpu_temp_c: snapshot
                .temperature
                .as_ref()
                .and_then(|temperature| temperature.gpu_c),
            ..Default::default()
        };
        let next = compact_widgets::resolve_game_hud(&inputs);
        if next != self.island.game_hud {
            self.island.game_hud = next;
            self.island.last_signature.clear();
        }
    }

    /// Resolves the selected Idle compact widgets from the current clock,
    /// weather feed and on-demand telemetry snapshot. Only the selected
    /// providers/weather are consumed; a changed view clears the signature so
    /// the next paint picks it up.
    fn island_refresh_compact_widgets(&mut self, now: u64) {
        self.island.last_compact_widget_poll_ms = now;
        let left_kind = self.island.settings.left_widget_kind();
        let right_kind = self.island.settings.right_widget_kind();
        let needs = left_kind.needs().merge(right_kind.needs());
        let snapshot = self
            .island
            .hub
            .as_ref()
            .map(TelemetryHub::snapshot)
            .unwrap_or_default();
        let disk_percent =
            if left_kind == CompactWidgetKind::Disk || right_kind == CompactWidgetKind::Disk {
                Self::compact_disk_percent()
            } else {
                None
            };
        let clock = compact_widgets::WidgetClock::now();
        let inputs = CompactWidgetInputs {
            weather: self.island.weather.as_ref(),
            clock: Some(clock),
            battery_percent: snapshot
                .battery
                .as_ref()
                .filter(|battery| battery.available)
                .map(|battery| battery.percent),
            battery_charging: snapshot
                .battery
                .as_ref()
                .is_some_and(|battery| battery.charging),
            cpu_percent: if needs.cpu {
                snapshot.cpu.as_ref().map(|cpu| cpu.usage_percent)
            } else {
                None
            },
            gpu_percent: None,
            fps: None,
            cpu_temp_c: None,
            gpu_temp_c: None,
            memory_percent: if needs.memory {
                snapshot.memory.as_ref().map(|memory| memory.usage_percent)
            } else {
                None
            },
            disk_percent,
            network_connected: snapshot
                .network
                .as_ref()
                .is_some_and(|network| network.connected),
            network_down_bps: if needs.network {
                snapshot
                    .network
                    .as_ref()
                    .map(|network| network.download_bytes_per_sec)
            } else {
                None
            },
        };
        let widgets = compact_widgets::resolve_compact_widgets(left_kind, right_kind, &inputs);
        if widgets != self.island.compact_widgets {
            self.island.compact_widgets = widgets;
            self.island.last_signature.clear();
        }
    }

    /// Refreshes the Windows taskbar weather snapshot at most once a minute.
    /// A changed feed clears the render signature so the idle capsule repaints
    /// with the new icon/temperature/condition.
    fn island_poll_weather(&mut self, now: u64) {
        if self.island.last_weather_poll_ms != 0
            && now.saturating_sub(self.island.last_weather_poll_ms) < ISLAND_WEATHER_POLL_MS
        {
            return;
        }
        self.island.last_weather_poll_ms = now;
        let next = weather::load_taskbar_weather();
        if next != self.island.weather {
            if let Some(weather) = next.as_ref() {
                write_diagnostic_log_entry(
                    &format!("Island weather updated: {}", weather.summary()),
                    DiagnosticLogLevel::Info,
                );
            }
            self.island.weather = next;
            self.island.last_signature.clear();
        }
    }

    fn island_poll_monitor(&mut self, now: u64) {
        let hwnd = self.island.hwnd;
        let Some(monitor) = query_target_monitor(&self.island.settings.monitor, hwnd) else {
            return;
        };
        let fullscreen_cover = foreground_fullscreen_covers(&monitor.monitor);
        let game_detection = if self.island.settings.game_mode {
            game_mode::detect_foreground_game(&monitor.monitor)
        } else {
            game_mode::GameDetection::default()
        };
        let game_active = self.island.settings.game_mode && game_detection.active;
        if game_active != self.island.game_mode_active {
            self.island.game_mode_active = game_active;
            self.island.last_compact_widget_poll_ms = 0;
            self.island.last_weather_poll_ms = 0;
            self.island.last_game_hud_poll_ms = 0;
            if game_active {
                self.island.hovered = false;
                self.island.hover_action = None;
                self.island.model.reset_pointer_interaction();
                self.island.model.clear_events(now);
                self.island.model.set_expression_dormant(false);
                self.island.model.wake_from_hidden();
                write_diagnostic_log_entry(
                    &format!("Island game mode active process={}", game_detection.process),
                    DiagnosticLogLevel::Info,
                );
            } else {
                write_diagnostic_log_entry("Island game mode exited", DiagnosticLogLevel::Info);
            }
            self.island_restart_telemetry();
            self.island.last_signature.clear();
            self.island.last_render_ms = 0;
            self.island_invalidate();
        }
        let avoid = fullscreen_cover && !game_active;
        if avoid != self.island.fullscreen_hidden {
            self.island.fullscreen_hidden = avoid;
            if avoid {
                self.island.hovered = false;
                self.island.hover_action = None;
                self.island.model.reset_pointer_interaction();
                self.island.model.clear_events(now);
                self.island.model.set_expression_dormant(true);
                // SAFETY: drop TopMost and hide while a fullscreen/exclusive
                // window owns the monitor; never activates the island.
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_NOTOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                    );
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                self.island.backdrop.set_visible(false);
                self.island.backdrop.set_popup_topmost(false);
                write_diagnostic_log_entry(
                    "Island yielded to fullscreen app",
                    DiagnosticLogLevel::Info,
                );
            } else {
                self.island
                    .model
                    .set_expression_dormant(self.island.settings.mute);
                let _ = self.island_reposition();
                // SAFETY: restore TopMost and visibility without activating.
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                    );
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                self.island.backdrop.set_popup_topmost(true);
                self.island.backdrop.reattach(hwnd);
                self.island.backdrop.set_visible(true);
                self.island.last_render_ms = 0;
                self.island_invalidate();
                write_diagnostic_log_entry(
                    "Island restored after fullscreen app",
                    DiagnosticLogLevel::Info,
                );
            }
        }
        // Re-anchor when the active monitor changes (multi-monitor, DPI-aware).
        if !self.island.fullscreen_hidden && self.island.monitor != Some(monitor) {
            let _ = self.island_reposition();
            self.island_invalidate();
        }
    }

    /// Polls the global cursor once per tick for Idle-only micro interaction:
    /// gaze follow within `GAZE_RADIUS_DIP`, hover-magnify only when the
    /// cursor truly enters the capsule outer edge (+3 DIP tolerance) and the
    /// optional playful dodge (cursor approaching slides the shell aside with
    /// spring inertia, then releases after a hold + cooldown). Fullscreen,
    /// mute/dormant and active-session states clear pointer targets at once.
    fn island_poll_pointer(&mut self, now: u64) {
        if self.island.fullscreen_hidden {
            self.island.model.reset_pointer_interaction();
            return;
        }
        if self.island.drag_active || self.island.drag_pending {
            self.island.model.set_idle_hover(false);
            self.island.model.set_idle_pressed(false);
            self.island.model.gaze.clear_target();
            return;
        }
        // Hidden strip wakes by click/event (Nofish "click-only" default) or,
        // when `hiddenHoverWake` is enabled, by hovering the strip. Arm only
        // after the pointer has been seen outside the strip so releasing an
        // outward drag while still over the strip cannot instant-unfold it.
        if self.island.model.idle_hidden || self.island.model.manual_hidden {
            self.island.hover_enter_ms = 0;
            self.island.model.set_idle_hover(false);
            self.island.model.set_idle_pressed(false);
            self.island.model.gaze.clear_target();
            if !self.island.settings.hidden_hover_wake {
                self.island.hidden_hover_armed = false;
                return;
            }
            let mut cursor = POINT::default();
            // SAFETY: plain cursor query.
            if unsafe { GetCursorPos(&mut cursor) }.is_err() {
                return;
            }
            let mut local = cursor;
            // SAFETY: `local` is writable and hwnd is live.
            let _ = unsafe { ScreenToClient(self.island.hwnd, &mut local) };
            let (main, _) = self.island_content_rects();
            let tolerance = dip_to_px(
                ISLAND_HIDDEN_HOVER_TOLERANCE_DIP.round() as i32,
                self.island.dpi.max(96),
            )
            .max(4);
            let hover_rect = RECT {
                left: main.left - tolerance,
                top: main.top - tolerance,
                right: main.right + tolerance,
                bottom: main.bottom + tolerance,
            };
            let over = point_in_rect(&hover_rect, local);
            if self.island.hidden_strip_hover != over {
                self.island.hidden_strip_hover = over;
                self.island.last_render_ms = 0;
                self.island_invalidate();
            }
            if !over {
                self.island.hidden_hover_armed = true;
            } else if self.island.hidden_hover_armed
                && self.island.visible
                && !self.island.fullscreen_hidden
            {
                self.island.hidden_hover_armed = false;
                self.island.hidden_strip_hover = false;
                self.island.model.note_hidden_wake(now);
                self.island.last_interaction_ms = now;
                self.island_ensure_timer(ISLAND_ANIM_INTERVAL_MS);
                self.island.last_render_ms = 0;
                self.island_invalidate();
                write_diagnostic_log_entry(
                    "Island hidden strip hover wake",
                    DiagnosticLogLevel::Info,
                );
            }
            return;
        }
        self.island.hidden_hover_armed = false;
        self.island.hidden_strip_hover = false;
        let strong_interaction = self.island.settings.mute
            || self.island.model.current.is_some()
            || self.island.model.expanded
            || self.island.model.expression_dormant;
        if strong_interaction {
            self.island.model.set_idle_hover(false);
            self.island.model.set_idle_pressed(false);
            self.island.model.gaze.clear_target();
            return;
        }
        let mut cursor = POINT::default();
        // SAFETY: plain cursor query.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            self.island.model.set_idle_hover(false);
            self.island.model.gaze.update_cursor(now, None, None, 1.0);
            return;
        }
        let mut local = cursor;
        // SAFETY: `local` is writable and hwnd is live.
        let _ = unsafe { ScreenToClient(self.island.hwnd, &mut local) };
        let dpi = self.island.dpi.max(96);
        let scale = dpi as f32 / 96.0;
        let (main, _) = self.island_content_rects();
        let center_x = (main.left + main.right) / 2;
        // SAFETY: plain async key-state query (skip dodge while pressing).
        let left_down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        if self.island.settings.dodge_pointer && !left_down && !self.island.model.is_dodging() {
            let trigger = (DODGE_TRIGGER_DISTANCE_DIP * scale).round() as i32;
            let zone = RECT {
                left: main.left - trigger,
                top: (main.top - trigger / 2).max(0),
                right: main.right + trigger,
                bottom: main.bottom + trigger,
            };
            if point_in_rect(&zone, local) {
                let direction = if local.x < center_x { 1.0 } else { -1.0 };
                let mut top_left = POINT {
                    x: main.left,
                    y: main.top,
                };
                let mut bottom_right = POINT {
                    x: main.right,
                    y: main.bottom,
                };
                // SAFETY: both points are writable and hwnd is live.
                let _ = unsafe { ClientToScreen(self.island.hwnd, &mut top_left) };
                let _ = unsafe { ClientToScreen(self.island.hwnd, &mut bottom_right) };
                let shift_px = (DODGE_SHIFT_DIP * scale).round() as i32;
                let fits = self.island.monitor.as_ref().is_none_or(|monitor| {
                    let room = if direction > 0.0 {
                        monitor.work.right - bottom_right.x
                    } else {
                        top_left.x - monitor.work.left
                    };
                    room >= shift_px + trigger
                });
                if fits {
                    self.island.model.request_dodge(direction, now);
                }
            }
        }
        let tolerance = island_idle_hit_tolerance_px(self.island.dpi);
        let hover_rect = RECT {
            left: main.left - tolerance,
            top: main.top - tolerance,
            right: main.right + tolerance,
            bottom: main.bottom + tolerance,
        };
        let hovered = point_in_rect(&hover_rect, local);
        // Hover enter is debounced 80 ms so grazing the edge never pops the
        // greeting; leaving is immediate and the spring glides back.
        if hovered {
            if self.island.hover_enter_ms == 0 {
                self.island.hover_enter_ms = now.max(1);
            }
            self.island.last_interaction_ms = now;
        } else {
            self.island.hover_enter_ms = 0;
        }
        let hover_ready = hover_greeting_ready(hovered, self.island.hover_enter_ms, now);
        if hover_ready {
            self.island.frame_metrics.hover_enter_delay_ms =
                now.saturating_sub(self.island.hover_enter_ms)
                    .min(u32::MAX as u64) as u32;
        }
        self.island.model.set_idle_hover(hover_ready);
        let center = (center_x, (main.top + main.bottom) / 2);
        // Both cursor and center use client physical pixels here; GazeFollow
        // converts the offset to DIP with `scale` (amplitude is clamped to
        // +/- GAZE_MAX_OFFSET_DIP, inside the eye safe box).
        if hover_ready {
            self.island.model.gaze.update_cursor(
                now,
                Some((local.x, local.y)),
                Some(center),
                scale,
            );
        } else {
            self.island.model.gaze.clear_target();
        }
    }

    fn island_poll_clipboard(&mut self, now: u64) {
        if !self.island.settings.show_clipboard || self.island.settings.mute {
            // Keep sequence current so re-enabling does not fire stale text.
            // SAFETY: plain clipboard sequence query.
            self.island.last_clipboard_seq = unsafe { GetClipboardSequenceNumber() };
            return;
        }
        // SAFETY: plain clipboard sequence query.
        let seq = unsafe { GetClipboardSequenceNumber() };
        if seq == self.island.last_clipboard_seq {
            return;
        }
        self.island.last_clipboard_seq = seq;
        let Some(text) = read_clipboard_text() else {
            return;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() || text == self.island.last_clipboard_text {
            return;
        }
        self.island.last_clipboard_text = text.clone();
        let preview = clipboard_preview(trimmed, 34);
        let event = IslandEvent::new(EventKind::Clipboard, "已复制文本", preview)
            .with_source_key("clipboard")
            .with_lifetime_ms(2400)
            .with_copy_text(text.chars().take(4096).collect::<String>());
        self.island.model.enqueue(event, now);
    }

    fn island_poll_media(&mut self, now: u64) {
        self.island.diag.media_poll_ticks = self.island.diag.media_poll_ticks.saturating_add(1);
        let snapshot = self
            .island
            .hub
            .as_ref()
            .map(TelemetryHub::snapshot)
            .unwrap_or_default();
        let media = snapshot.media;
        let sample = media.as_ref().filter(|sample| sample.has_session);
        self.island.diag.media_smtc_valid = sample.is_some();
        self.island.diag.media_smtc_playing = sample.is_some_and(|sample| sample.playing);
        let prev_decision = self.island.diag.media_last_decision;
        let prev_block = self.island.diag.media_last_block;
        let prev_base = self.island.diag.media_base_session;
        let observation = sample.map(|sample| crate::island::media::MediaObservation {
            playing: sample.playing,
            title: sample.title.as_str(),
            artist: sample.artist.as_str(),
        });
        let allowed = self.island.settings.show_media
            && !self.island.settings.mute
            && !self.island.fullscreen_hidden;
        let plan = self.island.media.observe(now, observation, allowed);
        let mut invalidate = plan.playing_changed;
        match &plan.promotion {
            Some(promotion) => {
                let event = IslandEvent::new(
                    EventKind::Media,
                    promotion.title.clone(),
                    promotion.detail.clone(),
                )
                .with_source_key("media")
                .with_lifetime_ms(if promotion.playing { 4600 } else { 3200 });
                self.island.model.enqueue(event, now);
                if self.island.settings.easter_eggs && is_late_night() {
                    self.island.model.trigger_expression_overlay(
                        EyeExpression::Smug,
                        now,
                        EyeExpression::Smug.dwell_ms(),
                        EyeExpression::Smug.priority(),
                    );
                }
                invalidate = true;
                write_diagnostic_log_entry(
                    &format!(
                        "Island media promoted key={} playing={} re_promote={} base_session={:?} resident_until_ms={}",
                        promotion.key,
                        promotion.playing,
                        promotion.re_promote,
                        self.island.model.base_session(),
                        self.island
                            .model
                            .current
                            .as_ref()
                            .map(|event| event.resident_until_ms)
                            .unwrap_or(0),
                    ),
                    DiagnosticLogLevel::Info,
                );
            }
            None => {
                let has_media_current = self
                    .island
                    .model
                    .current
                    .as_ref()
                    .is_some_and(|event| event.kind == EventKind::Media);
                if plan.allow_re_promote && allowed && !has_media_current {
                    // Recovery path: same SMTC session is active again (after
                    // right-click clear + replay, mute/unmute, or the previous
                    // resident event expired while playing). Re-enqueue the
                    // Media session instead of being stuck on Idle.
                    if let Some(promotion) = self.island.media.re_promotion() {
                        let event = IslandEvent::new(
                            EventKind::Media,
                            promotion.title.clone(),
                            promotion.detail.clone(),
                        )
                        .with_source_key("media")
                        .with_lifetime_ms(if promotion.playing { 4600 } else { 3200 });
                        self.island.model.enqueue(event, now);
                        invalidate = true;
                        write_diagnostic_log_entry(
                            &format!(
                                "Island media re-promoted key={} playing={} decision={} base_session={:?} resident_until_ms={}",
                                promotion.key,
                                promotion.playing,
                                plan.decision,
                                self.island.model.base_session(),
                                self.island
                                    .model
                                    .current
                                    .as_ref()
                                    .map(|event| event.resident_until_ms)
                                    .unwrap_or(0),
                            ),
                            DiagnosticLogLevel::Info,
                        );
                    }
                } else if plan.keep_alive && has_media_current {
                    // Playing media keeps its session alive indefinitely;
                    // once paused/stopped the generous pause TTL recycles it.
                    self.island
                        .model
                        .touch_session(now, MEDIA_PLAYING_KEEPALIVE_MS);
                }
            }
        }
        let gate = &self.island.media;
        self.island.diag.media_last_decision = gate.last_decision;
        self.island.diag.media_last_block = if plan.block == "disabled" && !allowed {
            if !self.island.settings.show_media {
                "disabled"
            } else if self.island.settings.mute {
                "muted"
            } else {
                "hidden"
            }
        } else {
            plan.block
        };
        self.island.diag.media_promotions = gate.promotions;
        self.island.diag.media_re_promotions = gate.re_promotions;
        self.island.diag.media_toggle_guard_blocks = gate.toggle_guard_blocks;
        self.island.diag.media_last_toggle_ms = gate.last_toggle_ms;
        self.island.diag.media_base_session = Some(self.island.model.base_session());
        self.island.diag.media_resident_until_ms = self
            .island
            .model
            .current
            .as_ref()
            .map(|event| event.resident_until_ms)
            .unwrap_or(0);
        if island_diag_log_enabled()
            && (prev_decision != self.island.diag.media_last_decision
                || prev_block != self.island.diag.media_last_block
                || prev_base != self.island.diag.media_base_session)
        {
            write_diagnostic_log_entry(
                &format!("Island media tick {}", self.island.diag.summary()),
                DiagnosticLogLevel::Info,
            );
        }
        if invalidate {
            self.island.last_render_ms = 0;
            self.island_invalidate();
        }
    }

    /// Low battery / memory pressure warning overlay (utility expression, not
    /// gated by the personality easter-egg switch). Cooldown avoids nagging.
    fn island_poll_warning(&mut self, now: u64) {
        if self.island.settings.mute
            || self.island.fullscreen_hidden
            || now.saturating_sub(self.island.last_warning_ms) < 60_000
        {
            return;
        }
        let Some(hub) = self.island.hub.as_ref() else {
            return;
        };
        let snapshot = hub.snapshot();
        let low_battery = snapshot.battery.as_ref().is_some_and(|battery| {
            battery.available && !battery.charging && !battery.plugged_in && battery.percent <= 20.0
        });
        let high_memory = snapshot
            .memory
            .as_ref()
            .is_some_and(|memory| memory.usage_percent >= 92.0);
        if !low_battery && !high_memory {
            return;
        }
        self.island.last_warning_ms = now;
        if self.island.model.trigger_expression_overlay(
            EyeExpression::Warning,
            now,
            EyeExpression::Warning.dwell_ms(),
            EyeExpression::Warning.priority(),
        ) {
            self.island.last_render_ms = 0;
            self.island_invalidate();
        }
    }

    fn island_poll_screenshot(&mut self, now: u64) {
        if !self.island.settings.show_screenshot {
            return;
        }
        if self.island.screenshot_dir.is_none() {
            self.island.screenshot_dir = screenshot_dir();
        }
        let Some(dir) = self.island.screenshot_dir.as_ref() else {
            return;
        };
        let Some((modified, name)) = latest_screenshot(dir) else {
            return;
        };
        let previous = self.island.last_screenshot_mtime;
        if previous.is_none_or(|old| modified > old) {
            self.island.last_screenshot_mtime = Some(modified);
            if previous.is_some() && !self.island.fullscreen_hidden && !self.island.settings.mute {
                self.island.screenshot_name = name.clone();
                let event = IslandEvent::new(EventKind::Screenshot, "已保存截图", name)
                    .with_source_key("screenshot")
                    .with_lifetime_ms(3600)
                    .with_open_path(dir.to_string_lossy().into_owned());
                self.island.model.enqueue(event, now);
            }
        }
    }

    fn island_poll_keys(&mut self, now: u64) {
        // SAFETY: plain async key-state queries.
        let shift = (unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000) != 0;
        // SAFETY: plain async key-state query.
        let win = (unsafe { GetAsyncKeyState(VK_LWIN.0 as i32) } as u16 & 0x8000) != 0;
        // SAFETY: plain async key-state query. Low bit = pressed since last poll.
        let s_pressed = (unsafe { GetAsyncKeyState(VK_S.0 as i32) } as u16 & 0x0001) != 0;
        if s_pressed && shift && win && !self.island.fullscreen_hidden && !self.island.settings.mute
        {
            self.island.model.enqueue(
                IslandEvent::new(EventKind::Hotkey, "截图工具已唤起", "Win + Shift + S")
                    .with_source_key("hotkey-snip")
                    .with_lifetime_ms(2200),
                now,
            );
        }
        let media_keys: [(i32, &str); 4] = [
            (VK_MEDIA_PLAY_PAUSE.0 as i32, "播放 / 暂停"),
            (VK_MEDIA_NEXT_TRACK.0 as i32, "下一首"),
            (VK_MEDIA_PREV_TRACK.0 as i32, "上一首"),
            (VK_VOLUME_MUTE.0 as i32, "静音"),
        ];
        // Note: mute is intentionally not toggled here; the system already
        // handles multimedia keys. We only surface a restrained hotkey toast.
        for (index, (vk, label)) in media_keys.iter().enumerate() {
            // SAFETY: plain async key-state query.
            let pressed = (unsafe { GetAsyncKeyState(*vk) } as u16 & 0x0001) != 0;
            let was = self.island.last_media_keys[index];
            self.island.last_media_keys[index] = pressed;
            if pressed && !was && !self.island.fullscreen_hidden && !self.island.settings.mute {
                self.island.model.enqueue(
                    IslandEvent::new(EventKind::Hotkey, "媒体键", *label)
                        .with_source_key("hotkey-media")
                        .with_lifetime_ms(2000),
                    now,
                );
            }
        }
        let _ = mute_default_endpoint;
    }

    fn island_poll_outside_click(&mut self) {
        // SAFETY: plain async key-state query.
        let down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let was_down = self.island.lbutton_was_down;
        self.island.lbutton_was_down = down;
        if !down || was_down || !self.island.model.expanded {
            return;
        }
        let mut cursor = POINT::default();
        // SAFETY: plain cursor query.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            return;
        }
        let mut local = cursor;
        // SAFETY: `local` is writable, hwnd is live.
        let _ = unsafe { ScreenToClient(self.island.hwnd, &mut local) };
        if !self.island_hit_test_client(local) {
            let now = IslandHost::now_ms();
            if self.island_arbitrate_collapse(now, CollapseReason::OutsideClick) {
                self.island_invalidate();
            }
        }
    }
}

/// Pointer travel (DIP) required before a press becomes an edge drag. Keeps
/// light clicks/buttons on the original click path.
fn island_drag_threshold_dip() -> i32 {
    5
}

fn island_drag_threshold_reached(start: POINT, cursor: POINT, dpi: u32) -> bool {
    let threshold = dip_to_px(island_drag_threshold_dip(), dpi.max(96));
    let dx = cursor.x - start.x;
    let dy = cursor.y - start.y;
    dx * dx + dy * dy >= threshold * threshold
}

fn island_phase_label(phase: IslandPhase) -> &'static str {
    match phase {
        IslandPhase::Idle => "idle",
        IslandPhase::Compact => "compact",
        IslandPhase::Resident => "resident",
        IslandPhase::Expanded => "expanded",
        IslandPhase::Split => "split",
    }
}

fn is_late_night() -> bool {
    // SAFETY: GetLocalTime returns a value struct and has no pointers.
    let time = unsafe { GetLocalTime() };
    time.wHour >= 23 || time.wHour < 5
}

fn current_time_hint(now_ms: u64) -> String {
    let _ = now_ms;
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::model::{layout_for, EventKind, IslandSprings};

    #[test]
    fn shell_and_remote_desktop_containers_are_not_exclusive_fullscreen() {
        assert!(is_shell_or_remote_container_class("TscShellContainerClass"));
        assert!(is_shell_or_remote_container_class("Shell_TrayWnd"));
        assert!(is_shell_or_remote_container_class("Progman"));
        assert!(is_shell_or_remote_container_class("WorkerW"));
        assert!(!is_shell_or_remote_container_class("UnityWndClass"));
        assert!(!is_shell_or_remote_container_class("Chrome_WidgetWin_1"));
    }

    #[test]
    fn hit_test_is_local_and_click_through_outside() {
        let mut springs = IslandSprings::default();
        let (main, second) = client_island_rects(400, 300, 96, &springs, 6.0);
        // Idle: the visible moon anchor itself is interactive.
        let idle_anchor = POINT {
            x: (main.left + main.right) / 2,
            y: (main.top + main.bottom) / 2,
        };
        assert!(point_hits_island(idle_anchor, main, second, true));
        assert!(!point_hits_island(POINT { x: 4, y: 4 }, main, second, true));
        let layout = layout_for(
            Some(&IslandEvent::new(EventKind::Media, "Song", "Artist")),
            true,
            380.0,
        );
        springs.set_layout(&layout, 0.0);
        springs.main_width.snap(layout.main_width);
        springs.second_width.snap(layout.second_width);
        springs.gap.snap(layout.gap);
        springs.height.snap(layout.height);
        let (main, second) = client_island_rects(400, 300, 96, &springs, 6.0);
        // Center of main capsule is interactive.
        let inside = POINT {
            x: (main.left + main.right) / 2,
            y: (main.top + main.bottom) / 2,
        };
        assert!(point_hits_island(inside, main, second, true));
        // Host padding far from the capsule stays HTTRANSPARENT.
        assert!(!point_hits_island(POINT { x: 4, y: 4 }, main, second, true));
        assert!(!point_hits_island(
            POINT { x: 399, y: 299 },
            main,
            second,
            true
        ));
        // Inside the split sibling pill too.
        let sibling = POINT {
            x: (second.left + second.right) / 2,
            y: (second.top + second.bottom) / 2,
        };
        assert!(point_hits_island(sibling, main, second, true));
    }

    #[test]
    fn high_dpi_rects_scale_and_stay_centered() {
        let mut springs = IslandSprings::default();
        let layout = layout_for(
            Some(&IslandEvent::new(
                EventKind::Clipboard,
                "已复制文本",
                "hello",
            )),
            false,
            380.0,
        );
        springs.set_layout(&layout, 0.0);
        springs.main_width.snap(layout.main_width);
        springs.second_width.snap(layout.second_width);
        springs.height.snap(layout.height);
        let (main_96, _) = client_island_rects(400, 300, 96, &springs, 6.0);
        let (main_144, _) = client_island_rects(600, 450, 144, &springs, 6.0);
        assert_eq!(rect_width(&main_96), layout.main_width.round() as i32);
        assert!((rect_width(&main_144) - (layout.main_width * 1.5).round() as i32).abs() <= 1);
        assert_eq!(
            main_144.left + main_144.right,
            600,
            "capsule stays centered at 150% DPI"
        );
    }

    #[test]
    fn client_rects_apply_dodge_and_clamp_to_surface_margin() {
        let mut springs = IslandSprings::default();
        let (center, _) = client_island_rects(400, 300, 96, &springs, 6.0);
        springs.dodge_x.snap(DODGE_SHIFT_DIP);
        let (right, _) = client_island_rects(400, 300, 96, &springs, 6.0);
        assert_eq!(right.left - center.left, DODGE_SHIFT_DIP.round() as i32);
        // Extreme spring value is clamped inside the host surface margin.
        springs.dodge_x.snap(10_000.0);
        let (clamped, _) = client_island_rects(400, 300, 96, &springs, 6.0);
        assert!(clamped.right <= 400);
        springs.dodge_x.snap(-10_000.0);
        let (clamped_left, _) = client_island_rects(400, 300, 96, &springs, 6.0);
        assert!(clamped_left.left >= 0);
    }

    #[test]
    fn action_rects_fit_inside_expanded_card() {
        let main = RECT {
            left: 100,
            top: 10,
            right: 440,
            bottom: 126,
        };
        let rects = expanded_action_rects(main, 3, 96);
        assert_eq!(rects.len(), 3);
        for rect in &rects {
            assert!(rect.left >= main.left);
            assert!(rect.right <= main.right);
            assert!(rect.top >= main.top);
            assert!(rect.bottom <= main.bottom);
        }
        assert!(rects[0].right <= rects[1].left);
        assert!(rects[1].right <= rects[2].left);
        // Segmented capsule: 28 DIP high, abutted segments that fill the
        // full safe width of the left column.
        assert_eq!(rects[0].bottom - rects[0].top, 28);
        assert_eq!(rects[0].left, main.left + 14);
        assert_eq!(rects[2].right, main.right - 14);
        assert_eq!(
            rects[0].right - rects[0].left,
            rects[1].right - rects[1].left
        );

        let single_main = RECT {
            left: 100,
            top: 10,
            right: 476,
            bottom: 70,
        };
        let single_rects = single_expanded_action_rects(single_main, 2, 96);
        assert_eq!(single_rects.len(), 2);
        for rect in &single_rects {
            assert!(rect.left >= single_main.left);
            assert!(rect.right <= single_main.right);
            assert!(rect.top >= single_main.top);
            assert!(rect.bottom <= single_main.bottom);
        }
        assert!(single_rects[0].right < single_rects[1].left);
    }

    #[test]
    fn detail_filter_removes_self_descriptive_demo_subtitles() {
        assert_eq!(island_visible_detail("灵动岛青蓝发光胶囊 · 眼部表情"), "");
        assert_eq!(island_visible_detail("青蓝发光胶囊"), "");
        assert_eq!(island_visible_detail("   "), "");
        assert_eq!(island_visible_detail("同步 62%"), "同步 62%");
        assert_eq!(island_visible_detail(" 夜航星 - 歌手 "), "夜航星 - 歌手");
        assert_eq!(island_visible_detail("Win + Shift + S"), "Win + Shift + S");
    }

    #[test]
    fn tolerance_hit_only_covers_a_small_edge_margin() {
        let main = RECT {
            left: 100,
            top: 10,
            right: 200,
            bottom: 40,
        };
        let second = RECT::default();
        let edge = POINT { x: 97, y: 15 };
        let outside = POINT { x: 96, y: 15 };
        let far = POINT { x: 4, y: 4 };
        assert!(point_hits_island_with_tolerance(
            edge, main, second, 3, true
        ));
        assert!(!point_hits_island_with_tolerance(
            outside, main, second, 3, true
        ));
        assert!(!point_hits_island_with_tolerance(
            far, main, second, 3, true
        ));
        assert!(!point_hits_island_with_tolerance(
            edge, main, second, 3, false
        ));
    }

    #[test]
    fn clipboard_preview_folds_newlines_and_truncates() {
        assert_eq!(clipboard_preview("  hello\r\n\tworld  ", 40), "hello world");
        let long = "a".repeat(50);
        let preview = clipboard_preview(&long, 10);
        assert_eq!(preview.chars().count(), 10);
        assert!(preview.ends_with('…'));
    }

    #[test]
    fn flush_dock_window_rect_touches_work_area_edge_on_every_edge() {
        let monitor = MonitorRect {
            monitor: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            work: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            dpi: 96,
        };
        let normal_top = island_window_rect_docked(&monitor, 360.0, DockEdge::Top, 0.5, false);
        let flush_top = island_window_rect_docked(&monitor, 360.0, DockEdge::Top, 0.5, true);
        assert_eq!(normal_top.top, monitor.work.top + 2);
        assert_eq!(flush_top.top, monitor.work.top);
        let flush_bottom = island_window_rect_docked(&monitor, 360.0, DockEdge::Bottom, 0.5, true);
        assert_eq!(flush_bottom.bottom, monitor.work.bottom);
        let flush_left = island_window_rect_docked(&monitor, 360.0, DockEdge::Left, 0.5, true);
        assert_eq!(flush_left.left, monitor.work.left);
        let flush_right = island_window_rect_docked(&monitor, 360.0, DockEdge::Right, 0.5, true);
        assert_eq!(flush_right.right, monitor.work.right);
        // Zero client margin + zero host gap lands the visible shell exactly
        // on the work-area boundary, activating the flush corner rule.
        let mut springs = IslandSprings::default();
        let idle = layout_for(None, false, 360.0);
        springs.main_width.snap(idle.main_width);
        springs.height.snap(idle.height);
        let (main, second) = client_island_rects_docked(400, 160, 96, &springs, 0.0, DockEdge::Top);
        let screen_shell = RECT {
            left: main.left + flush_top.left,
            top: main.top + flush_top.top,
            right: main.right + flush_top.left,
            bottom: main.bottom + flush_top.top,
        };
        let flush = island_flush_edges(screen_shell, monitor.work, 1);
        assert!(flush.top && !flush.bottom && !flush.left && !flush.right);
        let _ = second;
    }

    #[test]
    fn hidden_idle_strip_folds_flush_into_top_edge_with_weather_length() {
        let monitor = MonitorRect {
            monitor: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            work: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            dpi: 96,
        };
        let mut model = crate::island::model::IslandModel::default();
        let weather_width = weather::idle_weather_width_dip("-3°C", "晴朗");
        model.idle_width_dip = weather_width;
        model.set_idle_hidden(true);
        let mut now = 100;
        for _ in 0..180 {
            model.update(now, 0.016, 380.0, false);
            now += 16;
        }
        assert!(model.springs.hidden_mix.value > 0.999);
        let host = island_window_rect_docked(&monitor, 380.0, DockEdge::Top, 0.5, true);
        assert_eq!(host.top, monitor.work.top);
        let margin = ISLAND_TOP_DIP * (1.0 - model.springs.hidden_mix.value.clamp(0.0, 1.0));
        let (main, second) = client_island_rects_docked(
            rect_width(&host) as u32,
            rect_height(&host) as u32,
            96,
            &model.springs,
            margin,
            DockEdge::Top,
        );
        assert_eq!(second, RECT::default());
        let screen_shell = RECT {
            left: main.left + host.left,
            top: main.top + host.top,
            right: main.right + host.left,
            bottom: main.bottom + host.top,
        };
        let flush = island_flush_edges(screen_shell, monitor.work, 1);
        assert!(flush.top, "hidden strip must touch the work-area top");
        assert!(
            rect_width(&main) >= weather_width as i32 - 2,
            "strip keeps the content-hugging weather capsule length"
        );
        assert!(
            (rect_height(&main) as f32 - crate::island::model::HIDDEN_LINE_HEIGHT_DIP).abs() <= 1.5,
            "strip folds to a thin bar"
        );
    }

    #[test]
    fn window_rect_anchors_to_active_monitor_work_area() {
        let monitor = MonitorRect {
            monitor: RECT {
                left: -2560,
                top: -200,
                right: -640,
                bottom: 1240,
            },
            work: RECT {
                left: -2560,
                top: -160,
                right: -640,
                bottom: 1200,
            },
            dpi: 144,
        };
        let rect = island_window_rect(&monitor, 360.0);
        assert_eq!(
            rect.left + rect.right,
            -3200,
            "centered on secondary monitor"
        );
        assert_eq!(rect.top, -160 + 3);
        assert_eq!(rect_width(&rect), (480.0_f32 * 1.5).round() as i32);
    }

    #[test]
    fn docked_client_rects_hug_each_edge_and_stay_inside_the_surface() {
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        let layout = layout_for(Some(&media), true, 380.0);
        let mut springs = IslandSprings::default();
        springs.main_width.snap(layout.main_width);
        springs.second_width.snap(layout.second_width);
        springs.gap.snap(layout.gap);
        springs.height.snap(layout.height);
        springs.radius.snap(layout.radius);
        springs.expanded_mix.snap(1.0);
        // 500 DIP host width at 125% = 625 physical px.
        let surface_w = 625;
        let surface_h = 200;
        let margin = 6.0_f32;
        let scale = 1.25_f32;
        let side_gap = ((margin + ISLAND_SIDE_DOCK_EXPAND_INSET_DIP) * scale).round() as i32;

        let (main_t, _) =
            client_island_rects_docked(surface_w, surface_h, 120, &springs, margin, DockEdge::Top);
        assert_eq!(main_t.top, (margin * scale).round() as i32);

        let (main_b, _) = client_island_rects_docked(
            surface_w,
            surface_h,
            120,
            &springs,
            margin,
            DockEdge::Bottom,
        );
        assert!((main_b.bottom - (surface_h as i32 - (margin * scale).round() as i32)).abs() <= 1);

        let (main_l, second_l) =
            client_island_rects_docked(surface_w, surface_h, 120, &springs, margin, DockEdge::Left);
        assert!(
            (main_l.left - side_gap).abs() <= 1,
            "left expansion slides inward"
        );
        assert!(second_l.right <= surface_w as i32);
        assert!(
            ((main_l.top + main_l.bottom) / 2 - surface_h as i32 / 2).abs() <= 1,
            "side dock vertically centered on surface"
        );

        let (main_r, second_r) = client_island_rects_docked(
            surface_w,
            surface_h,
            120,
            &springs,
            margin,
            DockEdge::Right,
        );
        assert!(
            (second_r.right - (surface_w as i32 - side_gap)).abs() <= 1,
            "right expansion keeps the same safe inset as the left edge"
        );
        assert!(main_r.left >= 0);
        assert!(second_r.right <= surface_w as i32);
    }

    #[test]
    fn vertical_side_resident_renders_taller_than_wide() {
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        let layout = crate::island::model::layout_for_docked(Some(&media), false, 380.0, true);
        let mut springs = IslandSprings::default();
        springs.main_width.snap(layout.main_width);
        springs.second_width.snap(layout.second_width);
        springs.gap.snap(layout.gap);
        springs.height.snap(layout.height);
        let (main, second) =
            client_island_rects_docked(200, 200, 96, &springs, 6.0, DockEdge::Right);
        assert_eq!(rect_width(&second), 0);
        assert!(rect_height(&main) > rect_width(&main));
        assert!(main.right < 200, "slim pill hugs right edge with margin");
    }

    #[test]
    fn resident_foreground_clamp_meets_contrast_floor_on_light_and_dark_backdrops() {
        let contrast = |a: f32, b: f32| {
            let hi = a.max(b);
            let lo = a.min(b);
            (hi + 0.05) / (lo + 0.05)
        };
        // Worst-case light backdrop: glass base top tint composited at the
        // resident effective opacity (0.80 base x 0.90 capsule alpha = 0.72).
        let base = [0.075_f32, 0.125, 0.20];
        let effective_alpha = 0.80 * 0.90;
        for rgb in [
            [0.34_f32, 0.86, 1.0],
            [0.62, 0.94, 1.0],
            [1.0, 0.68, 0.28],
            [0.28, 0.80, 1.0],
            [1.0, 0.80, 0.48],
        ] {
            let fg = clamp_resident_foreground(rgb, 1.0);
            let fg_rgb = [fg.r, fg.g, fg.b];
            let fg_lum = relative_luminance(fg_rgb);
            assert!(
                fg_lum >= RESIDENT_FG_MIN_LUMINANCE - 1e-3,
                "luminance {fg_lum} for {rgb:?}"
            );
            for backdrop in [0.0_f32, 1.0] {
                let composite = [
                    base[0] * effective_alpha + backdrop * (1.0 - effective_alpha),
                    base[1] * effective_alpha + backdrop * (1.0 - effective_alpha),
                    base[2] * effective_alpha + backdrop * (1.0 - effective_alpha),
                ];
                let ratio = contrast(fg_lum, relative_luminance(composite));
                assert!(ratio >= 4.5, "contrast {ratio} on {backdrop} for {rgb:?}");
            }
        }
        // Alpha passes through untouched; callers enforce the 0.82 floor.
        let dim = clamp_resident_foreground([0.34, 0.86, 1.0], 0.5);
        assert!((dim.a - 0.5).abs() < 1e-6);
        assert!((RESIDENT_FG_MIN_ALPHA_FRACTION - 0.82).abs() < 1e-6);
    }

    #[test]
    fn region_backdrop_shell_and_hittest_share_one_geometry() {
        // Idle shell.
        let mut springs = IslandSprings::default();
        let (main, second) = client_island_rects(400, 300, 96, &springs, 6.0);
        let geom = island_shell_geometry(main, second, springs.radius.value, 96);
        assert_eq!(geom.visual_body, main);
        assert_eq!(geom.region_rect.left, main.left - 3);
        assert_eq!(geom.region_rect.right, main.right + 3);
        assert!(
            (geom.corner_radius_px - (crate::island::model::IDLE_RADIUS_DIP + 3.0)).abs() < 0.01
        );
        // Every pixel inside the region rect is interactive (same test used by
        // WM_NCHITTEST via island_hit_test_client).
        assert!(point_in_rect(
            &geom.region_rect,
            POINT {
                x: geom.region_rect.left,
                y: geom.region_rect.top
            }
        ));
        assert!(!point_in_rect(
            &geom.region_rect,
            POINT {
                x: geom.region_rect.left - 1,
                y: geom.region_rect.top
            }
        ));

        // Expanded unified body: region/backdrop/shell all wrap the same union.
        let layout = layout_for(
            Some(&IslandEvent::new(EventKind::Media, "Song", "Artist")),
            true,
            380.0,
        );
        springs.main_width.snap(layout.main_width);
        springs.second_width.snap(layout.second_width);
        springs.gap.snap(layout.gap);
        springs.height.snap(layout.height);
        springs.radius.snap(layout.radius);
        for dpi in [96u32, 120, 144, 192] {
            let (main, second) = client_island_rects(800, 500, dpi, &springs, 6.0);
            let geom = island_shell_geometry(main, second, springs.radius.value, dpi);
            let expected = unified_island_body(main, second);
            assert_eq!(geom.visual_body, expected);
            // Seamless: body spans from main.left to second.right.
            assert_eq!(geom.visual_body.left, main.left);
            assert_eq!(geom.visual_body.right, second.right);
            assert_eq!(geom.visual_body.top, main.top);
            assert_eq!(geom.visual_body.bottom, main.bottom);
            let pad = dip_to_px(3, dpi);
            assert_eq!(
                geom.region_rect,
                crate::island::geometry::inflate_rect(expected, pad, pad)
            );
            let scale = dpi as f32 / 96.0;
            let expected_radius = layout.radius * scale + pad as f32;
            assert!((geom.corner_radius_px - expected_radius).abs() < 0.01);
        }
        // DPI floor 96: lower DPI never shrinks padding/radius below 96 baseline.
        let low = island_shell_geometry(main, second, 22.0, 48);
        let base = island_shell_geometry(main, second, 22.0, 96);
        assert_eq!(low, base);
    }

    #[test]
    fn shell_geometry_stays_clamped_for_wide_dpi_and_docked_edges() {
        // Max-width expanded island at 192 DPI on a small work area still
        // fits inside the host surface and leaves safe horizontal room.
        let mut springs = IslandSprings::default();
        let layout = layout_for(
            Some(&IslandEvent::new(EventKind::Media, "Song", "Artist")),
            true,
            380.0,
        );
        springs.main_width.snap(layout.main_width);
        springs.second_width.snap(layout.second_width);
        springs.gap.snap(layout.gap);
        springs.height.snap(layout.height);
        springs.radius.snap(layout.radius);
        let (host_w_dip, host_h_dip) = island_host_size_dip(380.0);
        for edge in [
            DockEdge::Top,
            DockEdge::Bottom,
            DockEdge::Left,
            DockEdge::Right,
        ] {
            let (main, second) = client_island_rects_docked(
                (host_w_dip * 2.0) as u32,
                (host_h_dip * 2.0) as u32,
                192,
                &springs,
                ISLAND_TOP_DIP,
                edge,
            );
            let geom = island_shell_geometry(main, second, springs.radius.value, 192);
            assert!(geom.visual_body.left >= 0);
            assert!(geom.visual_body.right <= (host_w_dip * 2.0) as i32);
            assert!(geom.region_rect.top >= 0);
            assert!(geom.region_rect.bottom <= (host_h_dip * 2.0) as i32);
        }
        // Compact bar keeps a bounded host width on small monitors too.
        assert!(island_host_size_dip(160.0).0 >= 300.0);
        assert!(island_host_size_dip(900.0).0 <= 520.0);
    }

    #[test]
    fn resident_clamp_keeps_cool_amber_and_pink_distinguishable() {
        let colors = [
            [0.34_f32, 0.86, 1.0], // cold cyan
            [1.0, 0.74, 0.36],     // amber warning
            [0.96, 0.72, 0.78],    // soft pink happy
        ];
        let clamped: Vec<[f32; 3]> = colors
            .iter()
            .map(|rgb| {
                let fg = clamp_resident_foreground(*rgb, 1.0);
                [fg.r, fg.g, fg.b]
            })
            .collect();
        for (rgb, out) in colors.iter().zip(clamped.iter()) {
            assert!(relative_luminance(*out) >= RESIDENT_FG_MIN_LUMINANCE - 1e-3);
            // Saturated casts survive: channel delta must not collapse to a
            // near-white strip.
            let spread = out[0].max(out[1]).max(out[2]) - out[0].min(out[1]).min(out[2]);
            let original_spread = rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]);
            assert!(
                spread >= original_spread * 0.45,
                "chroma collapsed for {rgb:?} -> {out:?}"
            );
        }
        // Pairwise separation stays clearly above perceptual noise.
        for i in 0..clamped.len() {
            for j in i + 1..clamped.len() {
                let dist = ((clamped[i][0] - clamped[j][0]).powi(2)
                    + (clamped[i][1] - clamped[j][1]).powi(2)
                    + (clamped[i][2] - clamped[j][2]).powi(2))
                .sqrt();
                assert!(dist >= 0.12, "colors converged: {clamped:?}");
            }
        }
    }

    #[test]
    fn island_telemetry_config_only_enables_media() {
        let settings = IslandSettings {
            show_media: false,
            ..IslandSettings::default()
        };
        let config = telemetry_config_for_island(&settings, false);
        assert!(!config.media_enabled);
        assert!(!config.cpu_enabled && !config.memory_enabled && !config.gpu_enabled);
        assert!(!config.fps_enabled && !config.temperature_enabled);
        assert!(!config.network_enabled && !config.volume_enabled && !config.battery_enabled);
        assert!(!config.ime_enabled && !config.clock_enabled && !config.active_window_enabled);
        assert_eq!(config.media_interval_ms, ISLAND_MEDIA_POLL_INTERVAL_MS);
        let enabled = telemetry_config_for_island(&IslandSettings::default(), false);
        assert!(enabled.media_enabled);
        // Game mode leases memory/GPU/FPS/temperature and parks media + weather;
        // CPU utilization is no longer part of the HUD lease.
        let game = telemetry_config_for_island(&IslandSettings::default(), true);
        assert!(!game.media_enabled);
        assert!(!game.cpu_enabled);
        assert!(
            game.memory_enabled && game.gpu_enabled && game.fps_enabled && game.temperature_enabled
        );
        assert!(!game.network_enabled && !game.battery_enabled);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn resident_tiers_keep_generous_eye_indicator_gap() {
        // Idle eye pair half-width in DIP (spacing + width) * EYE_VECTOR_SCALE.
        let eye_half = (6.0_f32 + 2.1) * EYE_VECTOR_SCALE;
        let pad = crate::island::model::RESIDENT_PAD_X_DIP;
        let eye_cx = pad + RESIDENT_EYE_SLOT_DIP * 0.5;
        for (kind, expected_width, min_gap) in [
            (EventKind::Media, 116.0_f32, 24.0_f32),
            (EventKind::Progress, 100.0, 20.0),
            (EventKind::Alert, 92.0, 20.0),
            (EventKind::TaskComplete, 100.0, 20.0),
        ] {
            let slot = resident_indicator_slot_dip(kind);
            let indicator_left = expected_width - pad - slot;
            let gap = indicator_left - (eye_cx + eye_half);
            assert!(gap >= min_gap, "{kind:?} gap {gap} too tight");
            // Left cap clearance: eye left edge stays clear of the rounded cap.
            assert!(eye_cx - eye_half >= crate::island::model::RESIDENT_PAD_X_DIP);
        }
        // Media slot widened so the 7 bars breathe (26 -> 42 DIP slot, wider gap).
        assert!(RESIDENT_MEDIA_SLOT_DIP >= 38.0);
        assert!(RESIDENT_MEDIA_SLOT_DIP > RESIDENT_PROGRESS_SLOT_DIP);
    }

    #[test]
    fn resident_tier_region_and_hit_follow_width_tiers_across_dpi() {
        for (kind, width_dip) in [
            (EventKind::Media, 116.0_f32),
            (EventKind::Progress, 100.0),
            (EventKind::Alert, 92.0),
            (EventKind::TaskComplete, 100.0),
        ] {
            let event = IslandEvent::new(kind, "Title", "Detail");
            let layout = layout_for(Some(&event), false, 380.0);
            assert_eq!(layout.main_width, width_dip);
            assert!((26.0..=28.0).contains(&layout.height));
            let mut springs = IslandSprings::default();
            springs.set_layout(&layout, 0.0);
            springs.main_width.snap(layout.main_width);
            springs.second_width.snap(layout.second_width);
            springs.gap.snap(layout.gap);
            springs.height.snap(layout.height);
            springs.radius.snap(layout.radius);
            for dpi in [96u32, 120, 144, 192] {
                let scale = dpi as f32 / 96.0;
                let surface_w = ((width_dip + 120.0) * scale).round() as u32;
                let surface_h = (160.0 * scale).round() as u32;
                let (main, second) = client_island_rects(surface_w, surface_h, dpi, &springs, 6.0);
                let geom = island_shell_geometry(main, second, springs.radius.value, dpi);
                assert_eq!(
                    rect_width(&geom.visual_body),
                    (width_dip * scale).round() as i32,
                    "{kind:?} @ {dpi} dpi"
                );
                let pad = dip_to_px(3, dpi);
                assert_eq!(
                    rect_width(&geom.region_rect),
                    rect_width(&geom.visual_body) + 2 * pad
                );
                let center = POINT {
                    x: (main.left + main.right) / 2,
                    y: (main.top + main.bottom) / 2,
                };
                assert!(point_in_rect(&geom.region_rect, center));
                // Edge pixel on the region boundary is interactive; one pixel
                // outside is click-through (WM_NCHITTEST contract).
                let edge = POINT {
                    x: geom.region_rect.left,
                    y: center.y,
                };
                assert!(point_in_rect(&geom.region_rect, edge));
                assert!(!point_in_rect(
                    &geom.region_rect,
                    POINT {
                        x: geom.region_rect.left - 1,
                        y: center.y
                    }
                ));
            }
        }
    }

    #[test]
    fn minimal_eyes_are_symmetric_geometric_primitives_without_pupils_or_brows() {
        use crate::island::model::IslandSprings;
        let mut springs = IslandSprings::default();
        springs.eye_open_l.value = 0.30;
        springs.eye_open_r.value = 1.30;
        springs.eye_lid_curve_l.value = -1.0;
        springs.eye_lid_curve_r.value = 0.0;
        springs.eye_squash_y.value = 0.92;
        springs.eye_spacing.value = 5.0;
        springs.eye_gaze.value = 0.5;
        springs.eye_y.value = 0.2;
        springs.eye_width.value = 2.4;
        springs.eye_height.value = 2.0;
        let before = minimal_eye_pose(&springs);
        assert!((before.open - 0.8).abs() < 1e-5);
        assert!((before.lid_curve + 0.5).abs() < 1e-5);
        assert!((before.squash_y - 0.92).abs() < 1e-5);
        // Asymmetric pupil/brow/glint/slant state must not change the
        // geometric pair pose at all (those channels are never rendered).
        springs.eye_pupil_x.value = 0.9;
        springs.eye_pupil_y.value = -0.8;
        springs.eye_pupil_scale_l.value = 1.4;
        springs.eye_pupil_scale_r.value = 0.55;
        springs.eye_brow_tilt_l.value = 24.0;
        springs.eye_brow_tilt_r.value = -24.0;
        springs.eye_glint_mix.value = 1.0;
        springs.eye_arch.value = 3.0;
        springs.eye_slant.value = 2.0;
        let after = minimal_eye_pose(&springs);
        assert_eq!(before, after, "pupil/brow/glint/slant channels are retired");

        // Whole-pair symmetry in horizontal and vertical dock orientations.
        for vertical_mix in [0.0_f32, 0.5, 1.0] {
            let c = minimal_eye_centers(100.0, 50.0, 6.0, 2.0, vertical_mix);
            assert!(((c[0].0 + c[1].0) * 0.5 - 100.0).abs() < 1e-4);
            assert!(((c[0].1 + c[1].1) * 0.5 - 50.0).abs() < 1e-4);
            assert!((c[0].0 - 100.0).abs() == (c[1].0 - 100.0).abs());
            assert!((c[0].1 - 50.0).abs() == (c[1].1 - 50.0).abs());
        }

        // Arc switch: ^^ smile, flat horizontal line, sleepy droop vs solid
        // open dots/capsules.
        assert_eq!(minimal_eye_closed_blend(0.22, -1.0), 1.0);
        assert_eq!(minimal_eye_closed_blend(0.0, 0.0), 1.0);
        assert!(minimal_eye_closed_blend(0.12, 0.45) > 0.9);
        assert_eq!(minimal_eye_closed_blend(1.0, 0.0), 0.0);
        assert_eq!(minimal_eye_closed_blend(1.3, 0.0), 0.0);
        // Signature still tracks Idle standby stages for repaint invalidation.
        assert_eq!(face::idle_stage_for(14_999), face::IdleStage::Active);
        assert_eq!(face::idle_stage_for(15_000), face::IdleStage::Drift);
    }

    #[test]
    fn idle_hit_tolerance_scales_across_dpi_with_96_floor() {
        let base = island_idle_hit_tolerance_px(96);
        assert!(base >= 1);
        assert_eq!(
            island_idle_hit_tolerance_px(72),
            base,
            "96 DPI is the floor"
        );
        assert_eq!(island_idle_hit_tolerance_px(96), base);
        let t120 = island_idle_hit_tolerance_px(120);
        let t144 = island_idle_hit_tolerance_px(144);
        let t192 = island_idle_hit_tolerance_px(192);
        assert!(t120 >= base && t144 >= t120 && t192 >= t144);
        for (dpi, tolerance) in [(96u32, base), (120, t120), (144, t144), (192, t192)] {
            let scale = dpi as f32 / 96.0;
            let width = (88.0 * scale).round() as i32;
            let height = (28.0 * scale).round() as i32;
            let main = RECT {
                left: 400,
                top: 10,
                right: 400 + width,
                bottom: 10 + height,
            };
            let second = RECT::default();
            let inside_edge = POINT {
                x: main.left - tolerance,
                y: main.top + height / 2,
            };
            let just_outside = POINT {
                x: main.left - tolerance - 1,
                y: main.top + height / 2,
            };
            assert!(point_hits_island_with_tolerance(
                inside_edge,
                main,
                second,
                tolerance,
                true
            ));
            assert!(!point_hits_island_with_tolerance(
                just_outside,
                main,
                second,
                tolerance,
                true
            ));
        }
    }

    #[test]
    fn refresh_cadence_prefers_high_rate_while_animating() {
        // Overlay / transition / hover-spring/gaze motion forces 16 ms;
        // visible Idle also stays at 16 ms for smooth continuous screenplays,
        // and only the explicit low-power tier backs off to 33 ms.
        assert_eq!(
            island_target_interval_ms(true, true, true, false),
            ISLAND_ANIM_INTERVAL_MS
        );
        assert_eq!(
            island_target_interval_ms(true, false, true, true),
            ISLAND_ANIM_INTERVAL_MS
        );
        assert_eq!(
            island_target_interval_ms(false, true, true, false),
            ISLAND_LOW_POWER_INTERVAL_MS
        );
        assert_eq!(
            island_target_interval_ms(false, true, false, true),
            ISLAND_IDLE_REST_INTERVAL_MS
        );
        // Visible Idle must stay at 60 FPS for smooth gaze/breath/blink;
        // low-power mode is the 33 ms backoff tier.
        assert_eq!(ISLAND_IDLE_REST_INTERVAL_MS, ISLAND_ANIM_INTERVAL_MS);
        assert_eq!(
            island_target_interval_ms(false, true, false, false),
            ISLAND_ANIM_INTERVAL_MS
        );
        assert_eq!(
            island_target_interval_ms(false, false, false, true),
            ISLAND_STATUS_INTERVAL_MS
        );
        assert_eq!(
            island_target_interval_ms(false, false, true, false),
            ISLAND_LOW_POWER_INTERVAL_MS
        );
    }

    #[test]
    fn neutral_weather_eyes_are_round_symmetric_and_glance_stays_visible() {
        // ClearNight after the open-ratio fix must render nearly round, not
        // as a permanently squinted slit.
        let mut morph = crate::island::expression::EyeMorph::for_expression(
            crate::island::expression::EyeExpression::Idle,
        );
        crate::island::weather::apply_weather_mood(&mut morph, WeatherIcon::ClearNight, 0);
        let eff_h = morph.height * morph.open_l * morph.squash_y;
        let aspect = eff_h / morph.width.max(0.01);
        assert!(
            (0.85..=1.15).contains(&aspect),
            "ClearNight should stay open/round, got aspect {aspect}"
        );
        assert!((morph.open_l - morph.open_r).abs() < 1e-6);
        let pose = MinimalEyePose {
            open: morph.open_l,
            lid_curve: morph.lid_curve_l,
            squash_y: morph.squash_y,
            spacing: morph.spacing,
            gaze_x: morph.gaze_x,
            y_offset: morph.y_offset,
            half_width: morph.width,
            base_half_height: morph.height,
        };
        let safe_dip = eye_slot_safe_half_dip(0.0, 0.0);
        for dpi in [96u32, 120, 144, 192] {
            let left = project_minimal_eyes(
                480.0,
                60.0,
                dpi,
                1.0,
                0.0,
                &pose,
                pose.open,
                pose.spacing,
                safe_dip,
            );
            let mut pose_right = pose;
            pose_right.gaze_x = 0.65;
            let right = project_minimal_eyes(
                480.0,
                60.0,
                dpi,
                1.0,
                0.0,
                &pose_right,
                pose_right.open,
                pose_right.spacing,
                safe_dip,
            );
            let mut pose_left = pose;
            pose_left.gaze_x = -0.65;
            let left_glance = project_minimal_eyes(
                480.0,
                60.0,
                dpi,
                1.0,
                0.0,
                &pose_left,
                pose_left.open,
                pose_left.spacing,
                safe_dip,
            );
            let travel = (right.centers[0].0 - left_glance.centers[0].0).abs();
            assert!(
                travel >= 2.0,
                "dpi {dpi}: ClearNight left-right glance should be visible, travel {travel}px"
            );
            for proj in [left, right, left_glance] {
                let r0 = proj.capsule_rect(0);
                let r1 = proj.capsule_rect(1);
                assert!((r0.width() - r1.width()).abs() <= 1e-4);
                assert!((r0.height() - r1.height()).abs() <= 1e-4);
                assert!(r0.left >= proj.safe.left as f32 - 0.01);
                assert!(r1.right <= proj.safe.right as f32 + 0.01);
            }
        }
        // Tiny gaze deltas must produce sub-pixel movement, not 1 px jumps.
        let mut micro_a = pose;
        micro_a.gaze_x = 0.0;
        let mut micro_b = pose;
        micro_b.gaze_x = 0.02;
        let pa = project_minimal_eyes(
            480.0,
            60.0,
            120,
            1.0,
            0.0,
            &micro_a,
            micro_a.open,
            micro_a.spacing,
            safe_dip,
        );
        let pb = project_minimal_eyes(
            480.0,
            60.0,
            120,
            1.0,
            0.0,
            &micro_b,
            micro_b.open,
            micro_b.spacing,
            safe_dip,
        );
        let micro_shift = (pb.centers[0].0 - pa.centers[0].0).abs();
        assert!(
            micro_shift > 0.005 && micro_shift < 1.0,
            "gaze must move sub-pixel smoothly, got {micro_shift}px"
        );
    }

    #[test]
    fn negative_anticipation_eye_projection_is_clamped_inside_slot_across_dpi_and_modes() {
        // Worst-case negative-anticipation overshoot: open 1.45, hard ^^ arc,
        // max squash, extreme gaze/y offset and max spacing/size.
        let pose = MinimalEyePose {
            open: 1.45,
            lid_curve: -1.0,
            squash_y: 1.16,
            spacing: 7.5,
            gaze_x: 4.0,
            y_offset: 2.2,
            half_width: 4.2,
            base_half_height: 4.8,
        };
        for dpi in [96u32, 120, 144, 192] {
            for vertical_mix in [0.0_f32, 0.5, 1.0] {
                for expanded_mix in [0.0_f32, 0.5, 1.0] {
                    let safe_dip = eye_slot_safe_half_dip(vertical_mix, expanded_mix);
                    let proj = project_minimal_eyes(
                        480.3,
                        127.7,
                        dpi,
                        1.0,
                        vertical_mix,
                        &pose,
                        pose.open,
                        pose.spacing,
                        safe_dip,
                    );
                    let safe = proj.safe;
                    assert!(safe.right > safe.left && safe.bottom > safe.top);
                    for index in 0..2 {
                        let rect = proj.capsule_rect(index);
                        let eps = 0.01_f32;
                        assert!(
                            rect.left >= safe.left as f32 - eps,
                            "dpi {dpi} left clipped"
                        );
                        assert!(rect.top >= safe.top as f32 - eps, "dpi {dpi} top clipped");
                        assert!(
                            rect.right <= safe.right as f32 + eps,
                            "dpi {dpi} right clipped"
                        );
                        assert!(
                            rect.bottom <= safe.bottom as f32 + eps,
                            "dpi {dpi} bottom clipped"
                        );
                        assert!(rect.left < rect.right && rect.top < rect.bottom);
                    }
                    let r0 = proj.capsule_rect(0);
                    let r1 = proj.capsule_rect(1);
                    assert!(
                        (r0.width() - r1.width()).abs() <= 1e-4,
                        "dpi {dpi} v{vertical_mix} e{expanded_mix}: eye widths differ"
                    );
                    assert!(
                        (r0.height() - r1.height()).abs() <= 1e-4,
                        "dpi {dpi} v{vertical_mix} e{expanded_mix}: eye heights differ"
                    );
                    // Both eyes stay symmetric around their own pair midpoint
                    // (the whole pair may micro-offset, but stays inside the
                    // slot safe box; no single-eye drift is possible).
                    let pair_mid_x = (proj.centers[0].0 + proj.centers[1].0) * 0.5;
                    let pair_mid_y = (proj.centers[0].1 + proj.centers[1].1) * 0.5;
                    assert!(
                        ((proj.centers[0].0 - pair_mid_x) + (proj.centers[1].0 - pair_mid_x)).abs()
                            <= 1e-4
                    );
                    assert!(
                        ((proj.centers[0].1 - pair_mid_y) + (proj.centers[1].1 - pair_mid_y)).abs()
                            <= 1e-4
                    );
                    assert!(pair_mid_x - proj.hw >= safe.left as f32 - 0.5);
                    assert!(pair_mid_y - proj.hw >= safe.top as f32 - 0.5);
                    // Arc bow plus stroke stays inside the same physical box.
                    for (cx, _) in proj.centers {
                        let bow = 1.45 * proj.arc_scale + proj.stroke_width * 0.5;
                        assert!(bow * 2.0 <= (safe.bottom - safe.top) as f32 + 1.0);
                        assert!(cx - proj.hw >= safe.left as f32 - 0.5);
                        assert!(cx + proj.hw <= safe.right as f32 + 0.5);
                    }
                }
            }
        }
    }

    #[test]
    fn signature_arc_bucket_only_changes_on_primitive_mode_threshold() {
        assert_eq!(signature_arc_bucket(0.0, 1.0), 0);
        assert_eq!(signature_arc_bucket(-0.2, 0.9), 0);
        assert_eq!(signature_arc_bucket(0.1, 1.2), 0);
        assert_eq!(signature_arc_bucket(-1.0, 0.22), 1);
        assert_eq!(signature_arc_bucket(-0.9, 0.25), 1);
        assert_eq!(signature_arc_bucket(0.45, 0.12), 1);
    }

    #[test]
    fn light_muted_weather_text_keeps_4_5_contrast_on_bright_busy_wallpapers() {
        let muted = island_muted_rgba(1.0, true);
        let ink = [muted.r, muted.g, muted.b];
        let base = [246.0 / 255.0, 248.0 / 255.0, 252.0 / 255.0];
        for wallpaper in [
            [1.0_f32, 1.0, 1.0],
            [1.0, 1.0, 0.0],
            [1.0, 0.55, 0.85],
            [0.35, 0.72, 1.0],
        ] {
            // Worst case .82 live-blur shell composite over the wallpaper.
            let shell = [
                base[0] * 0.82 + wallpaper[0] * 0.18,
                base[1] * 0.82 + wallpaper[1] * 0.18,
                base[2] * 0.82 + wallpaper[2] * 0.18,
            ];
            let a = muted.a.clamp(0.0, 1.0);
            let text = [
                ink[0] * a + shell[0] * (1.0 - a),
                ink[1] * a + shell[1] * (1.0 - a),
                ink[2] * a + shell[2] * (1.0 - a),
            ];
            let l1 = relative_luminance(shell);
            let l2 = relative_luminance(text);
            let contrast = (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05);
            assert!(
                contrast >= 4.5,
                "wallpaper {wallpaper:?}: muted weather text contrast {contrast:.2}"
            );
        }
    }

    #[test]
    fn frame_metrics_track_gap_draw_present_and_expand_first_frame() {
        let mut metrics = IslandFrameMetrics::default();
        assert!(!record_frame_metrics(
            &mut metrics,
            1000,
            1.5,
            0.4,
            None,
            16
        ));
        assert_eq!(metrics.frame_gap_ms, 0);
        assert!(!record_frame_metrics(
            &mut metrics,
            1016,
            2.0,
            0.6,
            None,
            16
        ));
        assert_eq!(metrics.frame_gap_ms, 16);
        // An expand request completes on the next frame: first-frame latency
        // is recorded and the worst-case counters keep the max.
        assert!(record_frame_metrics(
            &mut metrics,
            1032,
            4.5,
            1.2,
            Some(7.25),
            16
        ));
        assert_eq!(metrics.frame_gap_ms, 16);
        assert!((metrics.expand_first_frame_ms - 7.25).abs() < 1e-4);
        assert_eq!(metrics.max_frame_gap_ms, 16);
        assert!((metrics.max_draw_ms - 4.5).abs() < 1e-4);
        assert!((metrics.max_present_ms - 1.2).abs() < 1e-4);
        assert_eq!(metrics.frames, 3);
        assert_eq!(metrics.last_timer_interval_ms, 16);
        // A long stall is captured as the new max gap.
        assert!(!record_frame_metrics(
            &mut metrics,
            1232,
            1.0,
            0.2,
            None,
            200
        ));
        assert_eq!(metrics.frame_gap_ms, 200);
        assert_eq!(metrics.max_frame_gap_ms, 200);
    }

    #[test]
    fn island_diag_flag_accepts_explicit_boolean_values() {
        for flag in ["1", "true", "TRUE", " on ", "Yes"] {
            assert!(
                parse_island_diag_flag(Some(flag)),
                "expected {flag:?} to enable"
            );
        }
        for flag in ["", "0", "false", "off", "no", "2", "enabled"] {
            assert!(
                !parse_island_diag_flag(Some(flag)),
                "expected {flag:?} to stay off"
            );
        }
        assert!(!parse_island_diag_flag(None));
    }

    #[test]
    fn transition_region_envelope_never_shrinks_mid_animation() {
        let desired = RECT {
            left: 100,
            top: 20,
            right: 200,
            bottom: 48,
        };
        let applied_none = RECT::default();
        // Growing from Idle: first update returns a quantized outward envelope
        // that fully contains the exact geometry.
        let env = next_applied_region(desired, applied_none, false, 8).expect("initial envelope");
        assert!(env.left <= desired.left && env.top <= desired.top);
        assert!(env.right >= desired.right && env.bottom >= desired.bottom);
        // Motion inside the same 8 px quantum does not rebuild.
        let slightly_bigger = RECT {
            left: 98,
            top: 20,
            right: 199,
            bottom: 48,
        };
        assert_eq!(next_applied_region(slightly_bigger, env, false, 8), None);
        // Larger growth expands immediately and contains the visual body.
        let grown = RECT {
            left: 60,
            top: 20,
            right: 300,
            bottom: 60,
        };
        let env2 = next_applied_region(grown, env, false, 8).expect("grown envelope");
        assert!(env2.left <= grown.left && env2.right >= grown.right);
        assert!(env2.left <= env.left && env2.right >= env.right);
        // Collapsing while unsettled keeps the larger region (no mid-animation
        // shrink that would clip the still-animated shell).
        assert_eq!(next_applied_region(slightly_bigger, env2, false, 8), None);
        // Once settled it snaps to the exact shared geometry.
        assert_eq!(
            next_applied_region(slightly_bigger, env2, true, 8),
            Some(slightly_bigger)
        );
        assert_eq!(
            next_applied_region(slightly_bigger, slightly_bigger, true, 8),
            None
        );
    }

    #[test]
    fn dip_to_px_f32_matches_integer_rounding_baseline() {
        for dpi in [72u32, 96, 120, 144, 192] {
            for dip in [1, 3, 12, 20, 42, 88, 116, 160] {
                let rounded = dip_to_px(dip, dpi);
                let continuous = dip_to_px_f32(dip as f32, dpi);
                assert!(
                    (rounded as f32 - continuous).abs() <= 1.0,
                    "dip={dip} dpi={dpi}: rounded={rounded} continuous={continuous}"
                );
            }
        }
        // Consistency spot checks at the 96 DPI baseline and 125% scale.
        assert!((dip_to_px_f32(88.0, 96) - 88.0).abs() < 1e-4);
        assert!((dip_to_px_f32(88.0, 120) - 110.0).abs() < 1e-4);
        assert!((dip_to_px_f32(1.0, 48) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn drag_threshold_requires_press_travel_at_current_dpi() {
        let start = POINT { x: 987, y: 37 };
        // 5 DIP at 125% is 6 px: diagonal travel below stays a click.
        assert!(!island_drag_threshold_reached(
            start,
            POINT { x: 990, y: 41 },
            120
        ));
        assert!(island_drag_threshold_reached(
            start,
            POINT { x: 993, y: 37 },
            120
        ));
        // Upward drags work identically (game-mode polling uses this path).
        assert!(island_drag_threshold_reached(
            start,
            POINT { x: 987, y: 31 },
            120
        ));
    }

    #[test]
    fn side_docked_expanded_slots_stay_clear_of_edges_across_dpi() {
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        let layout = crate::island::model::layout_for_docked(Some(&media), true, 380.0, true);
        let mut springs = IslandSprings::default();
        springs.main_width.snap(layout.main_width);
        springs.second_width.snap(layout.second_width);
        springs.gap.snap(layout.gap);
        springs.height.snap(layout.height);
        springs.radius.snap(layout.radius);
        springs.pad_x.snap(layout.pad_x);
        springs.pad_y.snap(layout.pad_y);
        springs.expanded_mix.snap(1.0);
        let margin_dip = ISLAND_TOP_DIP;
        for dpi in [96u32, 120, 144, 192] {
            let scale = dpi as f32 / 96.0;
            let surface_w = (500.0 * scale).round() as u32;
            let surface_h = (160.0 * scale).round() as u32;
            let side_gap =
                ((margin_dip + ISLAND_SIDE_DOCK_EXPAND_INSET_DIP) * scale).round() as i32;
            let pad = dip_to_px(ISLAND_REGION_PAD_DIP, dpi);
            let mut placed = Vec::new();
            for edge in [
                DockEdge::Left,
                DockEdge::Right,
                DockEdge::Top,
                DockEdge::Bottom,
            ] {
                let (main, second) = client_island_rects_docked(
                    surface_w, surface_h, dpi, &springs, margin_dip, edge,
                );
                let shell = unified_island_body(main, second);
                let geom = island_shell_geometry(main, second, springs.radius.value, dpi);
                // Region stays inside the fixed host box so SetWindowRgn never
                // clips the expanded shell / shadow on any edge.
                assert!(geom.region_rect.left >= 0, "{edge:?} @ {dpi} region left");
                assert!(geom.region_rect.top >= 0, "{edge:?} @ {dpi} region top");
                assert!(
                    geom.region_rect.right <= surface_w as i32,
                    "{edge:?} @ {dpi} region right"
                );
                assert!(
                    geom.region_rect.bottom <= surface_h as i32,
                    "{edge:?} @ {dpi} region bottom"
                );
                if edge.is_vertical() {
                    // Side-docked expansion slides inward symmetrically.
                    let edge_gap = match edge {
                        DockEdge::Left => shell.left,
                        DockEdge::Right => surface_w as i32 - shell.right,
                        _ => unreachable!(),
                    };
                    assert!(
                        (edge_gap - side_gap).abs() <= 1,
                        "{edge:?} @ {dpi}: gap {edge_gap} vs {side_gap}"
                    );
                    assert!(geom.region_rect.left >= pad / 2);
                    assert!(geom.region_rect.right <= surface_w as i32 - pad / 2);
                }
                // Shared Expanded-Dual slots: 24 DIP eye slot + 6 DIP gap +
                // title; right spectrum inset 10 DIP from the shell edge.
                let pad_x = (springs.pad_x.value * scale)
                    .max(dip_to_px(10, dpi) as f32)
                    .round() as i32;
                let pad_y = (springs.pad_y.value * scale)
                    .max(dip_to_px(7, dpi) as f32)
                    .round() as i32;
                let slots = expanded_dual_slots(main, second, dpi, pad_x, pad_y);
                assert_eq!(slots.eye_slot.left, slots.inner.left);
                assert_eq!(rect_width(&slots.eye_slot), dip_to_px(24, dpi));
                assert_eq!(
                    slots.title_left - slots.eye_slot.right,
                    dip_to_px(6, dpi),
                    "eye slot -> title gap @ {dpi}"
                );
                assert!(slots.title_right > slots.title_left);
                assert!(slots.eye_slot.left - shell.left >= dip_to_px(10, dpi));
                assert!(slots.inner.top - shell.top >= dip_to_px(7, dpi));
                assert_eq!(
                    shell.right - slots.second_inner.right,
                    dip_to_px(10, dpi),
                    "spectrum right inset @ {dpi}"
                );
                assert!(slots.second_inner.left > slots.title_right);
                // Vertical padding leaves the 24 DIP header clear of the 22 DIP
                // corner radius at top-left/top-right.
                assert!(slots.row1_bottom - slots.inner.top == dip_to_px(24, dpi));
                assert!(slots.row1_bottom <= main.bottom - pad_y);
                placed.push(shell);
            }
            // Top/Bottom stay centered horizontally in the host box.
            let (top_l, top_r) = (placed[2].left, surface_w as i32 - placed[2].right);
            assert!((top_l - top_r).abs() <= 1, "Top centered @ {dpi}");
            let (bot_l, bot_r) = (placed[3].left, surface_w as i32 - placed[3].right);
            assert!((bot_l - bot_r).abs() <= 1, "Bottom centered @ {dpi}");
        }
    }

    #[test]
    fn side_docked_resident_pill_keeps_eye_and_indicator_bands_separate_across_dpi() {
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        let progress = IslandEvent::new(EventKind::Progress, "Job", "50%").with_progress(0.5);
        let alert = IslandEvent::new(EventKind::Alert, "Alert", "detail");
        let done = IslandEvent::new(EventKind::TaskComplete, "Done", "ok");
        for event in [&media, &progress, &alert, &done] {
            let layout = crate::island::model::layout_for_docked(Some(event), false, 380.0, true);
            // Exact 90° rotation of the horizontal pill: 28 DIP wide, length
            // equals the horizontal width tier, radius stays 14 DIP.
            assert_eq!(layout.main_width, 28.0);
            assert_eq!(layout.radius, 14.0);
            let horizontal = layout_for(Some(event), false, 380.0);
            assert_eq!(layout.height, horizontal.main_width);
            assert_eq!(layout.pad_x, horizontal.pad_y);
            assert_eq!(layout.pad_y, horizontal.pad_x);
            assert!(
                layout.height >= layout.main_width * 3.0,
                "side pill is the slim rotated capsule: {:?} {}x{}",
                event.kind,
                layout.main_width,
                layout.height
            );
            let mut springs = IslandSprings::default();
            springs.main_width.snap(layout.main_width);
            springs.second_width.snap(layout.second_width);
            springs.gap.snap(layout.gap);
            springs.height.snap(layout.height);
            springs.radius.snap(layout.radius);
            springs.expanded_mix.snap(0.0);
            for dpi in [96u32, 120, 144, 192] {
                let scale = dpi as f32 / 96.0;
                let (main, second) = client_island_rects_docked(
                    (500.0 * scale).round() as u32,
                    (160.0 * scale).round() as u32,
                    dpi,
                    &springs,
                    6.0,
                    DockEdge::Right,
                );
                assert_eq!(rect_width(&second), 0);
                assert!(rect_height(&main) >= rect_width(&main));
                assert!((rect_width(&main) as f32 - dip_to_px_f32(28.0, dpi)).abs() <= 1.0);
                assert!(
                    (rect_height(&main) as f32 - dip_to_px_f32(layout.height, dpi)).abs() <= 1.0
                );
                // Rotated slots: eye slot 22 DIP after the 12 DIP top pad;
                // indicator slot (42/32/20 DIP) after the 12 DIP bottom pad;
                // cross padding 5 DIP leaves 18 DIP across the 28 DIP width.
                let eye_center_y = main.top as f32
                    + dip_to_px_f32(layout.pad_y + RESIDENT_EYE_SLOT_DIP * 0.5, dpi);
                let eye_bottom_bound = eye_center_y + dip_to_px_f32(10.0, dpi);
                let slot_len = resident_indicator_slot_dip(event.kind);
                let indicator_top =
                    main.bottom - dip_to_px(12, dpi) - dip_to_px(slot_len.round() as i32, dpi);
                assert!(
                    indicator_top as f32 - eye_bottom_bound >= dip_to_px_f32(8.0, dpi),
                    "{:?} @ {dpi}: eye band and indicator overlap",
                    event.kind
                );
                assert!(
                    indicator_top > main.top + (main.bottom - main.top) / 2,
                    "{:?} @ {dpi}: indicator slot should sit in the lower half",
                    event.kind
                );
                let cross_pad = dip_to_px(5, dpi);
                let inner_w = rect_width(&main) - 2 * cross_pad;
                assert!(
                    inner_w as f32 >= dip_to_px_f32(18.0, dpi) - 1.0,
                    "{:?} @ {dpi}: rotated content width squeezed",
                    event.kind
                );
            }
        }
    }

    #[test]
    fn media_recall_retriggers_happy_accent_then_settles_to_idle() {
        use crate::island::expression::expression_for_event;
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist")
            .with_source_key("media")
            .with_lifetime_ms(1200);
        assert_eq!(expression_for_event(&media), EyeExpression::Happy);
        let mut model = crate::island::model::IslandModel::default();
        model.enqueue(media, 0);
        // Run through the transient Happy accent (^^) into Resident breathing
        // eyes (persistent Idle base).
        for t in (0..3000u64).step_by(16) {
            model.update(t, 0.016, 380.0, true);
        }
        assert_eq!(model.phase(), IslandPhase::Resident);
        assert_eq!(model.expression.current, EyeExpression::Idle);
        // Expanding the side resident pill deliberately re-arms the Media ->
        // Happy transient accent (^^), not a stale transition frame.
        assert!(model.expand(5000, true));
        model.update(5000, 0.016, 380.0, true);
        assert_eq!(model.expression.current, EyeExpression::Happy);
        // After the accent dwell it returns to Idle breathing eyes.
        for t in (5000..8000u64).step_by(16) {
            model.update(t, 0.016, 380.0, true);
        }
        assert_eq!(model.expression.current, EyeExpression::Idle);
    }

    #[test]
    fn transition_region_corner_never_inflates_into_an_oval() {
        // Top-centered capsule -> right-docked vertical capsule during a drag.
        let top = RECT {
            left: 250,
            top: 8,
            right: 360,
            bottom: 43,
        };
        let side = RECT {
            left: 574,
            top: 45,
            right: 609,
            bottom: 155,
        };
        let g_top = island_shell_geometry(top, RECT::default(), 14.0, 120);
        let g_side = island_shell_geometry(side, RECT::default(), 14.0, 120);
        let first = next_applied_region(g_top.region_rect, RECT::default(), false, 8)
            .expect("initial envelope");
        let union = next_applied_region(g_side.region_rect, first, false, 8)
            .expect("union envelope across anchors");
        // The envelope spans both anchors and still fully covers the desired body.
        assert!(union.left <= g_side.region_rect.left);
        assert!(union.top <= g_side.region_rect.top);
        assert!(union.right >= g_side.region_rect.right);
        assert!(union.bottom >= g_side.region_rect.bottom);
        // Corner diameter stays the shell corner (14 DIP + 3 DIP pad)*2, not
        // inflated by the envelope span, so CreateRoundRectRgn cannot clip the
        // moving capsule into a wedge/oval.
        let corner = region_corner_diameter_px(&g_side);
        let expected = ((14.0_f32 * 1.25 + 3.75) * 2.0).round() as i32;
        assert!(
            (corner - expected).abs() <= 1,
            "corner {corner} expected {expected}"
        );
        assert!(corner < 60, "corner must not scale with envelope span");
    }
}
