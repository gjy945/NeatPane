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
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
    D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Brush, ID2D1Geometry, ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RenderTarget,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_PARAGRAPH_ALIGNMENT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateRoundRectRgn, DeleteObject, EndPaint, GetMonitorInfoW,
    InvalidateRect, MonitorFromWindow, ScreenToClient, SetWindowRgn, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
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
use crate::constants::{ISLAND_REFRESH_MESSAGE, ISLAND_TIMER_ID, ISLAND_WINDOW_CLASS_NAME};
use crate::island::dock::{self, DockEdge};
use crate::island::expression::{
    hover_greeting_ready, EyeExpression, EXPRESSION_ACTION_HOLD_MS,
    EXPRESSION_RIGHT_CLICK_GLOW_MS, EYE_VECTOR_SCALE,
};
use crate::island::face::{self, AccentKind, BrowKind, CheekKind, EyeKind, FaceId};
use crate::island::geometry::{
    dip_to_px, dip_to_px_f32, expanded_dual_slots, island_shell_geometry, island_visual_radius_px,
    EXPANDED_EYE_SLOT_DIP,
    next_applied_region, point_in_rect, query_monitor_at_point, query_monitor_by_key,
    query_target_monitor, rect_height, rect_width, region_corner_diameter_px, unified_island_body,
    ISLAND_REGION_PAD_DIP, ISLAND_SIDE_DOCK_EXPAND_INSET_DIP, MonitorRect,
};
use crate::island::model::{
    event_actions, ActionButton, EventKind, IslandAction, IslandEvent, IslandPhase, IslandSprings, CollapseReason,
    COMPACT_HEIGHT_DIP, DODGE_SHIFT_DIP, EXPANDED_EYE_SCALE_DIP, EXPANDED_AWAY_COLLAPSE_MS,
    RESIDENT_EYE_SLOT_DIP, RESIDENT_GLYPH_SLOT_DIP, RESIDENT_MEDIA_SLOT_DIP,
    RESIDENT_PROGRESS_SLOT_DIP, DODGE_TRIGGER_DISTANCE_DIP, EXPANDED_HEIGHT_DIP,
    IDLE_HOVER_TOLERANCE_DIP, MEDIA_PLAYING_KEEPALIVE_MS, resident_has_indicator,
    RESIDENT_VERTICAL_CROSS_PAD_DIP, RESIDENT_VERTICAL_END_PAD_DIP,
};
use crate::island::settings::IslandSettings;
use crate::island::theme::resolve_theme;
use crate::island::wallpaper::{light_theme_for_luminance, sample_top_wallpaper_tone};
use crate::island::{
    color, notify_callback, IslandFrameMetrics, IslandHost, IslandTextFormats,
};
use crate::telemetry::hub::{TelemetryConfig, TelemetryHub};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

const ISLAND_TOP_DIP: f32 = 6.0;
const ISLAND_WINDOW_HEIGHT_DIP: f32 = 160.0;
const ISLAND_STATUS_INTERVAL_MS: u32 = 200;
const ISLAND_ANIM_INTERVAL_MS: u32 = 16;
const ISLAND_IDLE_ANIM_INTERVAL_MS: u32 = 33;
const ISLAND_LOW_POWER_INTERVAL_MS: u32 = 33;
/// Extra distance (px at 96 DPI) the cursor must move past the corner
/// bisector before a drag flips between the current edge and a new edge.
const ISLAND_EDGE_SNAP_HYSTERESIS_DIP: f32 = 24.0;
/// Media telemetry snapshot evaluation cadence on the UI thread (avoid
/// cloning/cloning media strings on every 16 ms animation tick).
const MEDIA_POLL_EVAL_MS: u64 = 80;
/// Outward quantization grid (physical px) for the transition region envelope.
const ISLAND_REGION_QUANTUM_PX: i32 = 8;
/// Idle standby used to draw a single sweeping white ScanDot above the eyes.
/// v5.9 scheme A: disabled by default (no wandering dot above the Idle
/// capsule). Low-amplitude Idle eye drift stays the only cruise feedback; set
/// this to true only for explicit debugging.
const IDLE_SCAN_DOT_DEBUG: bool = false;

fn idle_scan_dot_enabled() -> bool {
    IDLE_SCAN_DOT_DEBUG
}

/// Scheme A: the scan dot above the eyes is off by default (Idle cruise
/// feedback is the subtle eye-pair gaze drift). Only the specific FocusLock
/// expression keeps its dot, or an explicit debug build flag.
fn should_draw_scan_dot(face_id: FaceId) -> bool {
    face_id == FaceId::FocusLock || idle_scan_dot_enabled()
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

fn island_text_rgba(alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: 0.93,
        g: 0.97,
        b: 1.0,
        a: alpha.clamp(0.0, 1.0),
    }
}

fn island_muted_rgba(alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: 0.68,
        g: 0.82,
        b: 0.95,
        a: (alpha * 0.70).clamp(0.0, 1.0),
    }
}

fn island_accent_rgba(alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: 0.34,
        g: 0.86,
        b: 1.0,
        a: alpha.clamp(0.0, 1.0),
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

fn build_eye_path(
    target: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    half_width: f32,
    half_height: f32,
    arch: f32,
    slant: f32,
    side: f32,
) -> Option<ID2D1PathGeometry> {
    // SAFETY: resource factory query on the live D2D target.
    let factory = unsafe { target.GetFactory() }.ok()?;
    // SAFETY: plain path geometry creation.
    let geometry = unsafe { factory.CreatePathGeometry() }.ok()?;
    // SAFETY: opening the fresh path geometry.
    let sink = unsafe { geometry.Open() }.ok()?;
    let left = Vector2 {
        X: cx - half_width,
        Y: cy + side * slant,
    };
    let right = Vector2 {
        X: cx + half_width,
        Y: cy - side * slant,
    };
    let arch_lift = arch * 1.25;
    let top1 = Vector2 {
        X: cx - half_width * 0.62,
        Y: cy - half_height * 1.34 - arch_lift + side * slant * 0.5,
    };
    let top2 = Vector2 {
        X: cx + half_width * 0.62,
        Y: cy - half_height * 1.34 - arch_lift - side * slant * 0.5,
    };
    let bottom1 = Vector2 {
        X: cx + half_width * 0.62,
        Y: cy + half_height * 1.34 - arch_lift - side * slant * 0.5,
    };
    let bottom2 = Vector2 {
        X: cx - half_width * 0.62,
        Y: cy + half_height * 1.34 - arch_lift + side * slant * 0.5,
    };
    // SAFETY: sink and path geometry are live and owned here.
    unsafe {
        sink.BeginFigure(left, D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: top1,
            point2: top2,
            point3: right,
        });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: bottom1,
            point2: bottom2,
            point3: left,
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close().ok()?;
    }
    Some(geometry)
}

fn build_sparkle_path(
    target: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    inner: f32,
    outer: f32,
) -> Option<ID2D1PathGeometry> {
    // SAFETY: resource factory query on the live D2D target.
    let factory = unsafe { target.GetFactory() }.ok()?;
    // SAFETY: plain path geometry creation.
    let geometry = unsafe { factory.CreatePathGeometry() }.ok()?;
    // SAFETY: opening the fresh path geometry.
    let sink = unsafe { geometry.Open() }.ok()?;
    // SAFETY: sink and path geometry are live; star is 4 outer / 4 inner points.
    unsafe {
        sink.BeginFigure(
            Vector2 {
                X: cx,
                Y: cy - outer,
            },
            D2D1_FIGURE_BEGIN_FILLED,
        );
        for index in 1..8 {
            let angle = -std::f32::consts::FRAC_PI_2 + index as f32 * std::f32::consts::TAU / 8.0;
            let radius = if index % 2 == 0 { outer } else { inner };
            sink.AddLine(Vector2 {
                X: cx + angle.cos() * radius,
                Y: cy + angle.sin() * radius,
            });
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close().ok()?;
    }
    Some(geometry)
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

fn telemetry_config_for_island(settings: &IslandSettings) -> TelemetryConfig {
    TelemetryConfig::island_media(settings.show_media, ISLAND_MEDIA_POLL_INTERVAL_MS)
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
            ISLAND_IDLE_ANIM_INTERVAL_MS
        } else {
            ISLAND_ANIM_INTERVAL_MS
        }
    } else {
        ISLAND_STATUS_INTERVAL_MS
    }
}

fn island_host_size_dip(max_width_dip: f32) -> (f32, f32) {
    ((max_width_dip + 120.0).clamp(300.0, 520.0), ISLAND_WINDOW_HEIGHT_DIP)
}

fn island_window_rect(monitor: &MonitorRect, max_width_dip: f32) -> RECT {
    island_window_rect_docked(monitor, max_width_dip, DockEdge::Top, 0.5)
}

fn island_window_rect_docked(
    monitor: &MonitorRect,
    max_width_dip: f32,
    edge: DockEdge,
    offset: f32,
) -> RECT {
    let scale = monitor.dpi.max(96) as f32 / 96.0;
    let (width_dip, height_dip) = island_host_size_dip(max_width_dip);
    let width = (width_dip * scale).round() as i32;
    let height = (height_dip * scale).round() as i32;
    let gap = (2.0 * scale).round() as i32;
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
        ISLAND_SIDE_DOCK_EXPAND_INSET_DIP
            * springs.expanded_mix.value.clamp(0.0, 1.0)
            * scale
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

fn expanded_action_rects_for(event: &IslandEvent, main: RECT, count: usize, dpi: u32) -> Vec<RECT> {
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
    const SELF_DESCRIPTIVE: [&str; 5] = [
        "青蓝发光胶囊",
        "眼部表情",
        "眼部精修",
        "动态岛",
        "发光胶囊",
    ];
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
        let hover_changed = next.hover_expand != previous.hover_expand;
        let mute_changed = next.mute != previous.mute;
        let dodge_changed = next.dodge_pointer != previous.dodge_pointer;
        self.island.settings = next;
        self.island
            .model
            .set_easter_eggs_enabled(self.island.settings.easter_eggs);
        if dodge_changed && !self.island.settings.dodge_pointer {
            self.island.model.dodge_hold_until_ms = 0;
            self.island.model.springs.dodge_x.set_target(0.0);
        }
        if telemetry_changed {
            self.island_restart_telemetry();
        }
        if theme_changed {
            let _ = self.island_refresh_theme(true);
        }
        let dock_edge = DockEdge::from_str(&self.island.settings.dock_edge).unwrap_or(DockEdge::Top);
        self.island.model.set_dock_vertical(dock_edge.is_vertical());
        if monitor_changed || width_changed {
            let _ = self.island_reposition();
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
        if !self.island.settings.show_media {
            return;
        }
        let target = self.island_timer_target();
        let on_dirty = notify_callback(target, ISLAND_REFRESH_MESSAGE);
        let config = telemetry_config_for_island(&self.island.settings);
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
        self.island.model.max_width_dip = self.island.settings.max_width_dip as f32;
        self.island
            .model
            .set_easter_eggs_enabled(self.island.settings.easter_eggs);
        let dock_edge =
            DockEdge::from_str(&self.island.settings.dock_edge).unwrap_or(DockEdge::Top);
        self.island.model.set_dock_vertical(dock_edge.is_vertical());
        self.island.drag_pending = false;
        self.island.drag_active = false;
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
        let rect = island_window_rect_docked(&monitor, max_width, dock_edge, dock_offset);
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
        let corner = region_corner_diameter_px(&geometry);
        if rects_equal(&body, &applied) && corner == self.island.applied_region_corner {
            return;
        }
        // SAFETY: creates a GDI region for the unified island body.
        let region = unsafe {
            CreateRoundRectRgn(
                body.left,
                body.top,
                body.right,
                body.bottom,
                corner,
                corner,
            )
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
        client_island_rects_docked(
            self.island.surface_width,
            self.island.surface_height,
            self.island.dpi.max(96),
            &self.island.model.springs,
            ISLAND_TOP_DIP,
            edge,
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
        self.island.frame_metrics.backdrop_placement_syncs =
            self.island.backdrop.placement_syncs;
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
        if completed_expand {
            if island_diag_log_enabled() {
                write_diagnostic_log_entry(
                    &format!(
                        "Island perf expand_first_frame_ms={:.2} draw_ms={:.2} present_ms={:.2} gap_ms={} sig_rebuilds={} region_rebuilds={} backdrop_reuse={} interval_ms={}",
                        metrics.expand_first_frame_ms,
                        metrics.draw_ms,
                        metrics.present_ms,
                        metrics.frame_gap_ms,
                        metrics.signature_rebuilds,
                        metrics.region_rebuilds,
                        metrics.backdrop_panel_reuses,
                        metrics.last_timer_interval_ms
                    ),
                    DiagnosticLogLevel::Info,
                );
            }
        }
        true
    }

    /// Keeps the native blur helper in lock-step with the drawn DComp shell.
    /// Called after the surface has been drawn and before the DComp commit.
    fn island_sync_backdrop_panel(
        &mut self,
        main: RECT,
        second: RECT,
        radius: f32,
        scale: f32,
    ) {
        if !self.island.backdrop.is_available() {
            return;
        }
        if self.island.settings.low_power
            || self.island.settings.mute
            || self.island.model.current.is_none()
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

    fn island_alpha_hidden(&self) -> bool {
        self.island.model.current.is_none()
            && self.island.model.springs.main_width.is_settled()
            && self.island.model.springs.alpha.value <= 0.5
            && !self.island.model.echo_active(IslandHost::now_ms())
    }

    fn draw_island_shell(
        &self,
        target: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        scale: f32,
        now_ms: u64,
        alpha: f32,
        glow: f32,
        flow: f32,
        blur_active: bool,
        low_power: bool,
        dim: bool,
        expandedness: f32,
    ) {
        if rect_width(&rect) <= 0 || rect_height(&rect) <= 0 || alpha <= 0.001 {
            return;
        }
        let radius = radius.max(0.0);
        let rounded = island_rounded_rect(rect, radius);
        // Expanded cards on light wallpapers/pages: soften the outer rim
        // (thinner, lighter, lower-opacity accent hairline) and rely on a
        // 1 px inner highlight + the contact shadow drawn before the shell,
        // instead of a dark thick outline that reads as a pasted sticker.
        let soft = expandedness.clamp(0.0, 1.0);
        let dim_factor = if dim { 0.50 } else { 1.0 };
        let a = (alpha * dim_factor).clamp(0.0, 1.0);
        let w = rect_width(&rect) as f32;
        let h = rect_height(&rect) as f32;
        let cx = (rect.left + rect.right) as f32 * 0.5;
        let cy = (rect.top + rect.bottom) as f32 * 0.5;
        let flow_strength = flow.clamp(0.0, 1.0);

        // Layer 1: deep glass base. Nearly opaque when blur is unavailable or
        // when Idle/do-not-disturb deliberately hides the blur helper.
        // Translucent dark glass, light-wallpaper friendly: lower base opacity
        // when blur is available; opaque fallback only when blur is absent.
        let base_alpha = if blur_active { 0.70 } else { 0.88 };
        let top = D2D1_COLOR_F {
            r: 0.075,
            g: 0.125,
            b: 0.20,
            a: (base_alpha * a).clamp(0.0, 1.0),
        };
        let middle = D2D1_COLOR_F {
            r: 0.050,
            g: 0.088,
            b: 0.150,
            a: (base_alpha * a).clamp(0.0, 1.0),
        };
        let bottom = D2D1_COLOR_F {
            r: 0.026,
            g: 0.044,
            b: 0.082,
            a: (base_alpha * a).clamp(0.0, 1.0),
        };
        let base_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: top,
            },
            D2D1_GRADIENT_STOP {
                position: 0.56,
                color: middle,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: bottom,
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
                // SAFETY: brush and rounded rect outlive the call.
                unsafe {
                    target.FillRoundedRectangle(&rounded, &brush);
                }
            }
        }

        // Layer 1.5: hairline top inner highlight only (no heavy rim stroke,
        // no double seam lines); fades quickly so the glass stays airy.
        let top_highlight_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: 0.82,
                    g: 0.94,
                    b: 1.0,
                    a: (0.090 * a).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.18,
                color: D2D1_COLOR_F {
                    r: 0.74,
                    g: 0.90,
                    b: 1.0,
                    a: (0.028 * a).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.42,
                color: D2D1_COLOR_F {
                    r: 0.60,
                    g: 0.86,
                    b: 1.0,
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
                // SAFETY: brush and rounded rect outlive the call.
                unsafe {
                    target.FillRoundedRectangle(&rounded, &brush);
                }
            }
        }

        // Layer 2: cyan-blue gradient border, slightly thinner than v1 so the
        // larger capsule still reads crisp instead of neon-heavy.
        let (dx, dy) = if low_power {
            (w * 0.50, h * 0.48)
        } else if flow_strength > 0.70 {
            let phase = (now_ms as f32 / 2600.0) * std::f32::consts::TAU;
            (phase.cos() * w * 0.50, phase.sin() * h * 0.48)
        } else {
            let phase = (now_ms as f32 / 6800.0) * std::f32::consts::TAU;
            (phase.cos() * w * 0.50, phase.sin() * h * 0.48)
        };
        let border_strength = (0.42 + 0.16 * glow).clamp(0.0, 1.0);
        let highlight = (0.24 + 0.22 * flow_strength + 0.08 * glow).clamp(0.0, 1.0);
        let accent = expression_accent_rgb(self.island.model.expression.current);
        let accent_deep = [accent[0] * 0.82, accent[1] * 0.70, accent[2]];
        let accent_light = [
            0.68 + 0.28 * accent[0],
            0.90 + 0.10 * accent[1],
            (0.94 + 0.06 * accent[2]).min(1.0),
        ];
        // Blend the deep middle stop toward the light accent and scale the
        // whole rim down on expanded cards (never darker/thicker).
        let rim_scale = 1.0 - 0.48 * soft;
        let deep_mix = 0.40 * soft;
        let deep_soft = [
            accent_deep[0] * (1.0 - deep_mix) + accent_light[0] * deep_mix,
            accent_deep[1] * (1.0 - deep_mix) + accent_light[1] * deep_mix,
            accent_deep[2] * (1.0 - deep_mix) + accent_light[2] * deep_mix,
        ];
        let border_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: accent[0],
                    g: accent[1],
                    b: accent[2],
                    a: (0.34 * border_strength * rim_scale * a).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.30,
                color: D2D1_COLOR_F {
                    r: accent_light[0],
                    g: accent_light[1],
                    b: accent_light[2],
                    a: (0.40 * highlight * (1.0 - 0.20 * soft) * a).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.56,
                color: D2D1_COLOR_F {
                    r: deep_soft[0],
                    g: deep_soft[1],
                    b: deep_soft[2],
                    a: (0.86 * border_strength * rim_scale * a).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.82,
                color: D2D1_COLOR_F {
                    r: accent[0],
                    g: accent[1],
                    b: accent[2],
                    a: (0.34 * border_strength * rim_scale * a).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: deep_soft[0],
                    g: deep_soft[1],
                    b: deep_soft[2],
                    a: (0.86 * border_strength * rim_scale * a).clamp(0.0, 1.0),
                },
            },
        ];
        if let Some(brush) = island_linear_gradient_brush(
            target,
            Vector2 {
                X: cx - dx,
                Y: cy - dy,
            },
            Vector2 {
                X: cx + dx,
                Y: cy + dy,
            },
            &border_stops,
        ) {
            if let Ok(brush) = brush.cast::<ID2D1Brush>() {
                let stroke_width =
                    ((0.74 + 0.10 * flow_strength) * (1.0 - 0.26 * soft)).max(0.46)
                        * scale.max(0.75);
                // SAFETY: brush and rounded rect outlive the call.
                unsafe {
                    target.DrawRoundedRectangle(&rounded, &brush, stroke_width, None);
                }
            }
        }

        // Layer 2.5: expanded-only 1 px inner highlight (very low contrast) so
        // the rounded bottom edge separates gently from white pages without a
        // dark hard line.
        if soft > 0.02 && w > 4.0 && h > 4.0 {
            let inner_rect = RECT {
                left: rect.left + 1,
                top: rect.top + 1,
                right: rect.right - 1,
                bottom: rect.bottom - 1,
            };
            let inner_radius = (radius - 1.0).max(0.0);
            let hairline = D2D1_COLOR_F {
                r: 0.95,
                g: 0.98,
                b: 1.0,
                a: (0.11 * soft * a).clamp(0.0, 1.0),
            };
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                inner_rect,
                inner_radius,
                D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                },
                hairline,
                1.0,
            );
        }

        // Layer 3: faint diagonal glass reflection over base + border.
        // Weak slow breathing gradient only: reads as glass, never as a
        // bright band over dark danmaku or light pages.
        let sheen_breathe = 0.80
            + 0.20 * (now_ms as f32 / 4200.0 * std::f32::consts::TAU).sin();
        let sheen_alpha = if low_power {
            0.022
        } else {
            0.038 * sheen_breathe
        };
        let clear = D2D1_COLOR_F {
            r: 0.60,
            g: 0.86,
            b: 1.0,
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
                    r: 0.66,
                    g: 0.90,
                    b: 1.0,
                    a: (sheen_alpha * a).clamp(0.0, 1.0),
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.54,
                color: D2D1_COLOR_F {
                    r: 0.82,
                    g: 0.96,
                    b: 1.0,
                    a: (sheen_alpha * 0.65 * a).clamp(0.0, 1.0),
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
                // SAFETY: brush and rounded rect outlive the call.
                unsafe {
                    target.FillRoundedRectangle(&rounded, &brush);
                }
            }
        }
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
            let glow_alpha = (0.028 * glow / (1.0 + step as f32) * a).clamp(0.0, 1.0);
            let accent = expression_accent_rgb(self.island.model.expression.current);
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
            let _ = target.FillGeometry(&geometry, &brush, None);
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
            let _ = target.DrawGeometry(&geometry, &brush, width.max(0.6), None);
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
    ) {
        if alpha <= 0.01 {
            return;
        }
        let vertical_mix = vertical_mix.clamp(0.0, 1.0);
        let vertical = vertical_mix >= 0.5;
        let dpi_scale = dip_to_px_f32(1.0, dpi);
        let scale = dpi_scale * size_scale * EYE_VECTOR_SCALE;
        let springs = &self.island.model.springs;
        let width = springs.eye_width.value.max(0.08);
        let height = springs.eye_height.value.max(0.04);
        let arch = springs.eye_arch.value;
        let slant = springs.eye_slant.value.max(0.0);
        let spacing = springs.eye_spacing.value.max(0.0);
        let y_offset = springs.eye_y.value;
        let gaze = springs.eye_gaze.value;
        let follow_x = self.island.model.gaze.x.value;
        let follow_y = self.island.model.gaze.y.value;
        let glow = springs.eye_glow.value.clamp(0.0, 1.0);
        let sparkle = springs.eye_sparkle.value.clamp(0.0, 1.0);
        let expression = self.island.model.expression.current;

        // Unified primitive table: resolve the visual face without mutating
        // the expression state machine. Drag/press locks squint_grip; quiet
        // resident media drifts into daydream_drift; easter eggs follow the
        // global personality switch.
        let dragging_or_pressed = self.island.model.squint_locked(
            now_ms,
            self.island.drag_active || self.island.model.idle_pressed,
        );
        let daydream_media = self.island.model.phase() == IslandPhase::Resident
            && self.island.media.playing
            && self
                .island
                .model
                .current
                .as_ref()
                .is_some_and(|event| event.kind == EventKind::Media);
        let idle_standby = if expression == EyeExpression::Idle
            && self.island.model.current.is_none()
            && !self.island.model.expression_dormant
        {
            face::idle_stage_for(now_ms.saturating_sub(self.island.last_interaction_ms))
        } else {
            face::IdleStage::Active
        };
        let face_id = face::resolve_visual_face_with_stage(
            expression,
            dragging_or_pressed,
            daydream_media,
            self.island.settings.easter_eggs,
            idle_standby,
        );
        let spec = face::spec_for_id(face_id);
        let squint = face_id == FaceId::SquintGrip;
        let spacing_eff = spacing * if squint { 0.88 } else { 1.0 };

        // Never mask Happy / Focus / Surprised: only Idle uses the gentle
        // periodic blink (plus click accent), and even then eyes stay open
        // (>= 45% height). Gaze follow composes additively.
        let blink = if expression == EyeExpression::Idle && !squint {
            self.island.model.expression.blink_at(now_ms)
        } else {
            0.0
        };
        let open = (1.0 - blink * 0.55).clamp(0.45, 1.0);
        // Gaze follow is an Idle-only additive offset: non-Idle overlays
        // (Surprised / Happy / Focus or resident transitions) stay rock
        // steady even while the gaze spring is still gliding back to center.
        let follow_active = expression == EyeExpression::Idle;
        let follow_dx = if follow_active { follow_x * dpi_scale } else { 0.0 };
        let follow_dy = if follow_active { follow_y * dpi_scale } else { 0.0 };
        let cx = center_x + gaze * scale + follow_dx;
        let cy = center_y + y_offset * scale + follow_dy;
        // Drowsy standby dims the eyes without touching the cross-background
        // brightness clamp (which protects minimum foreground luminance).
        let drowsy_dim = if face_id == FaceId::DrowsyNap { 0.78 } else { 1.0 };
        let bright = D2D1_COLOR_F {
            r: 0.97,
            g: 1.0,
            b: 1.0,
            a: (alpha * drowsy_dim).clamp(0.0, 1.0),
        };
        let clear = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        let eye_accent = expression_accent_rgb(expression);
        let glow_color = D2D1_COLOR_F {
            r: eye_accent[0],
            g: eye_accent[1],
            b: eye_accent[2],
            a: (alpha * (0.22 + 0.34 * glow)).clamp(0.0, 1.0),
        };

        let mut eye_centers: [(f32, f32); 2] = [(cx, cy), (cx, cy)];
        let mut half_w_eff = width * scale;
        let mut half_h_eff = (height * scale * open).max(0.32 * scale);
        for (index, side) in [-1.0_f32, 1.0_f32].into_iter().enumerate() {
            // Horizontal pair <-> rotated vertical pair blend with the
            // vertical_mix spring (same curve as the rect morph).
            let (eye_cx, eye_cy) = (
                cx + side * spacing_eff * scale * (1.0 - vertical_mix),
                cy + side * spacing_eff * scale * 0.82 * vertical_mix,
            );
            eye_centers[index] = (eye_cx, eye_cy);
            let eye_kind = if side < 0.0 {
                spec.left_eye
            } else {
                spec.right_eye
            };
            let half_w = width * scale;
            let mut half_h = (height * scale * open).max(0.32 * scale);
            if squint {
                half_h *= 0.55;
            }
            half_w_eff = half_w;
            half_h_eff = half_h;
            let eye_arch = arch * scale * (0.35 + 0.65 * open);
            let eye_slant = slant * scale * open;
            match eye_kind {
                EyeKind::Ring => {
                    let radius = (half_w.max(half_h) * 1.42).max(2.6 * scale);
                    let ring = RECT {
                        left: (eye_cx - radius).round() as i32,
                        top: (eye_cy - radius).round() as i32,
                        right: (eye_cx + radius).round() as i32,
                        bottom: (eye_cy + radius).round() as i32,
                    };
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        ring,
                        radius,
                        clear,
                        bright,
                        (1.25 * scale).max(1.0),
                    );
                }
                EyeKind::Spiral => {
                    // Single-layer, slow, low-contrast micro-spin: avoids moire
                    // and never reads as a tangled ball at small sizes.
                    let r_max = (half_w.max(half_h) * 1.65).max(2.8 * scale);
                    let spin = now_ms as f32 * 0.0016;
                    let points: Vec<(f32, f32)> = (0..=18)
                        .map(|step| {
                            let t = step as f32 / 18.0;
                            let angle = spin + t * std::f32::consts::TAU * 0.90;
                            let radius = r_max * (0.26 + 0.74 * t);
                            (eye_cx + angle.cos() * radius, eye_cy + angle.sin() * radius)
                        })
                        .collect();
                    let dim = D2D1_COLOR_F {
                        r: bright.r,
                        g: bright.g,
                        b: bright.b,
                        a: (bright.a * 0.62).clamp(0.0, 1.0),
                    };
                    if let Some(path) = build_polyline_path(target, &points, false) {
                        self.stroke_island_geometry(target, path, dim, (0.95 * scale).max(0.7));
                    }
                }
                EyeKind::WinkBar => {
                    let bar_half_w = (half_w * 1.85).max(2.4 * scale);
                    let bar_h = (1.35 * scale).max(1.0);
                    let bar = RECT {
                        left: (eye_cx - bar_half_w).round() as i32,
                        top: (eye_cy - bar_h * 0.5).round() as i32,
                        right: (eye_cx + bar_half_w).round() as i32,
                        bottom: (eye_cy + bar_h * 0.5).round() as i32,
                    };
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        bar,
                        bar_h * 0.5,
                        bright,
                        clear,
                        0.0,
                    );
                }
                EyeKind::StarSpark => {
                    let outer = (half_w.max(half_h) * 2.7).max(4.2 * scale);
                    if let Some(path) = build_sparkle_path(target, eye_cx, eye_cy, outer * 0.38, outer)
                    {
                        self.fill_island_geometry(target, path, bright);
                    }
                }
                EyeKind::Dot | EyeKind::Pill | EyeKind::ArcUp | EyeKind::ArcDown | EyeKind::Slash => {
                    if glow > 0.02 {
                        if let Some(path) = build_eye_path(
                            target,
                            eye_cx,
                            eye_cy,
                            half_w + 1.0 * scale,
                            half_h + 1.0 * scale,
                            eye_arch,
                            eye_slant,
                            side,
                        ) {
                            self.fill_island_geometry(target, path, glow_color);
                        }
                    }
                    if let Some(path) = build_eye_path(
                        target, eye_cx, eye_cy, half_w, half_h, eye_arch, eye_slant, side,
                    ) {
                        self.fill_island_geometry(target, path, bright);
                    }
                }
            }
        }
        // Local safe box: every accent/sparkle point is clamped inside it so
        // nothing can touch or bleed past the capsule's rounded inner edge.
        let compact = !self.island.model.expanded;
        let safe_x = if compact { 11.0 } else { 46.0 } * scale;
        let safe_y = if compact { 9.0 } else { 15.0 } * scale;
        let clamp_x = |x: f32| x.clamp(cx - safe_x, cx + safe_x);
        let clamp_y = |y: f32| y.clamp(cy - safe_y, cy + safe_y);
        let clamp_point = |x: f32, y: f32| (clamp_x(x), clamp_y(y));

        // Sparkle is transient only (SurprisedPing peak in the first 300ms).
        if sparkle > 0.05 && !vertical {
            let twinkle = 0.55 + 0.45 * ((now_ms as f32 * 0.009).sin() * 0.5 + 0.5);
            let outer = (2.7 * sparkle * twinkle).max(0.8) * scale;
            let inner = outer * 0.34;
            for side in [-1.0_f32, 1.0_f32] {
                let (sx, sy) = clamp_point(
                    cx + side * (spacing_eff * scale + width * scale + 3.4 * scale),
                    cy - 3.4 * scale,
                );
                if let Some(path) = build_sparkle_path(target, sx, sy, inner, outer) {
                    self.fill_island_geometry(
                        target,
                        path,
                        D2D1_COLOR_F {
                            r: 0.86,
                            g: 0.96,
                            b: 1.0,
                            a: (alpha * 0.75 * sparkle * twinkle).clamp(0.0, 1.0),
                        },
                    );
                }
            }
        }

        // Vertical side pill keeps only the stacked eyes.
        if vertical {
            return;
        }

        // Expanded only: subtle brows. Resident/small slots stay clean (eyes +
        // at most one minimal accent), no brow/cheek clutter.
        if !compact {
            let brow_y = clamp_y(cy - half_h_eff * 1.8 - 3.1 * scale);
            let brow_half_w = (half_w_eff * 1.9).min(safe_x * 0.42).max(2.4 * scale);
            let brow_color = D2D1_COLOR_F {
                r: 0.90,
                g: 0.97,
                b: 1.0,
                a: (alpha * 0.62).clamp(0.0, 1.0),
            };
            for (index, side) in [-1.0_f32, 1.0_f32].into_iter().enumerate() {
                let brow = if side < 0.0 {
                    spec.left_brow
                } else {
                    spec.right_brow
                };
                if brow == BrowKind::None {
                    continue;
                }
                let (ecx, _) = eye_centers[index];
                let outer_x = clamp_x(ecx + side * brow_half_w);
                let inner_x = clamp_x(ecx - side * brow_half_w);
                let s = scale;
                let points: Vec<(f32, f32)> = match brow {
                    BrowKind::None => Vec::new(),
                    BrowKind::Flat => vec![(outer_x, brow_y), (inner_x, brow_y)],
                    BrowKind::Arch => vec![
                        clamp_point(outer_x, brow_y + 0.7 * s),
                        clamp_point(ecx - side * brow_half_w * 0.5, brow_y - 0.9 * s),
                        clamp_point(ecx, brow_y - 1.4 * s),
                        clamp_point(ecx + side * brow_half_w * 0.5, brow_y - 0.9 * s),
                        clamp_point(inner_x, brow_y + 0.7 * s),
                    ],
                    BrowKind::Furrow => vec![
                        clamp_point(outer_x, brow_y + 1.0 * s),
                        clamp_point(inner_x, brow_y - 0.8 * s),
                    ],
                    BrowKind::SlantIn => vec![
                        clamp_point(outer_x, brow_y - 0.9 * s),
                        clamp_point(inner_x, brow_y + 0.9 * s),
                    ],
                };
                if let Some(path) = build_polyline_path(target, &points, false) {
                    self.stroke_island_geometry(target, path, brow_color, (0.95 * s).max(0.8));
                }
            }
        }

        // Cheeks: demoted to an extremely faint edge warm glow, only in the
        // expanded HappyChime / DoneTick peak when content alpha is high.
        let cheek_allowed = !compact
            && alpha > 0.70
            && matches!(face_id, FaceId::HappyChime | FaceId::DoneTick)
            && spec.cheek == CheekKind::SoftGlow;
        if cheek_allowed {
            let warm = clamp_resident_foreground([0.96, 0.72, 0.78], alpha);
            let cheek_y = clamp_y(cy + half_h_eff * 1.2 + 2.2 * scale);
            for side in [-1.0_f32, 1.0_f32] {
                let cheek_x = clamp_x(
                    cx + side * (spacing_eff * scale + half_w_eff * 2.2 + 3.2 * scale),
                );
                let r = 2.6 * scale;
                let rect = RECT {
                    left: (cheek_x - r).round() as i32,
                    top: (cheek_y - r * 0.72).round() as i32,
                    right: (cheek_x + r).round() as i32,
                    bottom: (cheek_y + r * 0.72).round() as i32,
                };
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    rect,
                    r,
                    D2D1_COLOR_F {
                        r: warm.r,
                        g: warm.g,
                        b: warm.b,
                        a: (alpha * 0.09).clamp(0.0, 1.0),
                    },
                    clear,
                    0.0,
                );
            }
        }

        // Accent micro-symbol: resident/small slots allow at most one minimal
        // dot/badge; OrbitRing / PulseWave / CheckTick / SleepZzz are expanded
        // only so no stray lines can touch the capsule edge.
        let accent_allowed = if compact {
            matches!(
                spec.accent,
                AccentKind::ScanDot | AccentKind::WarnPip | AccentKind::PocketBadge
            )
        } else {
            spec.accent != AccentKind::None
        };
        if accent_allowed {
            let accent_rgb = match spec.accent {
                AccentKind::WarnPip => [1.0, 0.74, 0.36],
                _ => [0.62, 0.88, 1.0],
            };
            let pulse = 0.72 + 0.28 * ((now_ms as f32 * 0.0045).sin() * 0.5 + 0.5);
            let fg = clamp_resident_foreground(accent_rgb, (alpha * pulse).clamp(0.0, 1.0));
            match spec.accent {
                AccentKind::None => {}
                AccentKind::ScanDot => {
                    // Scheme A (default): no single moving dot above the Idle
                    // eyes. `IDLE_SCAN_DOT_DEBUG` can re-enable it for debug.
                    if should_draw_scan_dot(face_id) {
                        let sweep = (now_ms as f32 / 6500.0 * std::f32::consts::TAU).sin()
                            * 3.0
                            * scale;
                        let r = 1.10 * scale;
                        let (px, py) =
                            clamp_point(cx + sweep, cy - half_h_eff - 4.4 * scale);
                        let rect = RECT {
                            left: (px - r).round() as i32,
                            top: (py - r).round() as i32,
                            right: (px + r).round() as i32,
                            bottom: (py + r).round() as i32,
                        };
                        self.draw_d2d_rounded_rectangle_stroke_impl(
                            target,
                            rect,
                            r,
                            D2D1_COLOR_F {
                                r: fg.r,
                                g: fg.g,
                                b: fg.b,
                                a: (alpha * 0.55).clamp(0.0, 1.0),
                            },
                            clear,
                            0.0,
                        );
                    }
                }
                AccentKind::OrbitRing => {
                    let rx = (spacing_eff * scale + half_w_eff * 2.2 + 4.5 * scale)
                        .min(safe_x * 0.86);
                    let ry = (half_h_eff * 1.8 + 3.5 * scale).min(safe_y * 0.86);
                    let start = now_ms as f32 * 0.0011;
                    let points: Vec<(f32, f32)> =
                        arc_points(cx, cy, rx, ry, start, std::f32::consts::TAU * 0.72, 20)
                            .into_iter()
                            .map(|(x, y)| clamp_point(x, y))
                            .collect();
                    if let Some(path) = build_polyline_path(target, &points, false) {
                        let stroke = clamp_resident_foreground(
                            accent_rgb,
                            (alpha * 0.26).clamp(0.0, 1.0),
                        );
                        self.stroke_island_geometry(target, path, stroke, (0.85 * scale).max(0.7));
                    }
                }
                AccentKind::PulseWave => {
                    let wave_x = clamp_x(
                        cx + spacing_eff * scale + half_w_eff * 2.0 + 4.4 * scale,
                    );
                    let points: Vec<(f32, f32)> =
                        arc_points(wave_x, cy, 2.2 * scale, 4.0 * scale, -0.7, 1.4, 8)
                            .into_iter()
                            .map(|(x, y)| clamp_point(x, y))
                            .collect();
                    if let Some(path) = build_polyline_path(target, &points, false) {
                        self.stroke_island_geometry(target, path, fg, (0.95 * scale).max(0.8));
                    }
                }
                AccentKind::CheckTick => {
                    let (bx, by) = clamp_point(
                        cx + spacing_eff * scale + half_w_eff * 2.2 + 2.2 * scale,
                        cy - half_h_eff * 2.2 - 1.6 * scale,
                    );
                    let points: Vec<(f32, f32)> = vec![
                        clamp_point(bx - 2.2 * scale, by + 0.2 * scale),
                        clamp_point(bx - 0.5 * scale, by + 1.8 * scale),
                        clamp_point(bx + 2.4 * scale, by - 1.6 * scale),
                    ];
                    if let Some(path) = build_polyline_path(target, &points, false) {
                        self.stroke_island_geometry(
                            target,
                            path,
                            D2D1_COLOR_F {
                                r: fg.r,
                                g: fg.g,
                                b: fg.b,
                                a: (alpha * 0.90).clamp(0.0, 1.0),
                            },
                            (1.2 * scale).max(0.9),
                        );
                    }
                }
                AccentKind::WarnPip => {
                    let r = 1.65 * scale;
                    let (px, py) = clamp_point(
                        cx + spacing_eff * scale + half_w_eff * 2.2 + 2.2 * scale,
                        cy - half_h_eff * 2.2 - 1.8 * scale,
                    );
                    let rect = RECT {
                        left: (px - r).round() as i32,
                        top: (py - r).round() as i32,
                        right: (px + r).round() as i32,
                        bottom: (py + r).round() as i32,
                    };
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        rect,
                        r,
                        D2D1_COLOR_F {
                            r: fg.r,
                            g: fg.g,
                            b: fg.b,
                            a: (alpha * 0.90).clamp(0.0, 1.0),
                        },
                        clear,
                        0.0,
                    );
                }
                AccentKind::PocketBadge => {
                    let r = 2.2 * scale;
                    let (px, py) = clamp_point(
                        cx + spacing_eff * scale + half_w_eff * 2.2 + 2.4 * scale,
                        cy - half_h_eff * 2.2 - 1.6 * scale,
                    );
                    let ring = RECT {
                        left: (px - r).round() as i32,
                        top: (py - r).round() as i32,
                        right: (px + r).round() as i32,
                        bottom: (py + r).round() as i32,
                    };
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        ring,
                        r,
                        clear,
                        fg,
                        (0.95 * scale).max(0.8),
                    );
                    let dot_r = 0.8 * scale;
                    let dot = RECT {
                        left: (px - dot_r).round() as i32,
                        top: (py - dot_r).round() as i32,
                        right: (px + dot_r).round() as i32,
                        bottom: (py + dot_r).round() as i32,
                    };
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        dot,
                        dot_r,
                        fg,
                        clear,
                        0.0,
                    );
                }
                AccentKind::SleepZzz => {
                    if let Some(formats) = self.island.formats.as_ref() {
                        let (px, py) = clamp_point(
                            cx + spacing_eff * scale + half_w_eff * 2.2 + 2.8 * scale,
                            cy - half_h_eff * 2.2 - 4.8 * scale,
                        );
                        let right = (px + 12.0 * scale).min(cx + safe_x);
                        let bottom = (py + 12.0 * scale).min(cy + safe_y);
                        let rect = RECT {
                            left: px.round() as i32,
                            top: py.round() as i32,
                            right: right.round() as i32,
                            bottom: bottom.round() as i32,
                        };
                        if rect_width(&rect) > 2 && rect_height(&rect) > 2 {
                            self.draw_d2d_text_ellipsis(
                                target,
                                "z",
                                rect,
                                Some(&formats.detail),
                                D2D1_COLOR_F {
                                    r: fg.r,
                                    g: fg.g,
                                    b: fg.b,
                                    a: (alpha * 0.42).clamp(0.0, 1.0),
                                },
                                DWRITE_TEXT_ALIGNMENT_LEADING,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                                false,
                            );
                        }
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
        let blur_active = !self.island_is_low_power_blur_disabled();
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
        let shadow_base_alpha = (0.085 + 0.050 * height_ratio) * alpha * dim_factor;
        let max_spread_dip = (ISLAND_REGION_PAD_DIP as f32 - 0.8).max(1.0);
        let base_spread_dip = (1.40 + 0.60 * expanded_mix).min(max_spread_dip);
        let base_offset_y = (0.80 + 0.60 * height_ratio) * scale;
        let shadow_shell = unified_island_body(main, second);
        let mut shadow_rgb = tokens.popup_shadow_rgba;
        shadow_rgb[0] = shadow_rgb[0].min(0.05);
        shadow_rgb[1] = shadow_rgb[1].min(0.07);
        shadow_rgb[2] = shadow_rgb[2].min(0.10);
        let shadow_layers: &[(f32, f32, f32)] = if expanded_mix > 0.05 {
            &[(1.0, 1.0, 0.50), (0.62, 0.78, 0.30), (0.30, 0.55, 0.18)]
        } else {
            &[(1.0, 1.0, 1.0)]
        };
        for &(spread_scale, offset_scale, alpha_scale) in shadow_layers {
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

        let flow = springs.border_flow.value.clamp(0.0, 1.0);
        // Unified outer silhouette: when a right column exists, one shell
        // spans main + seam + second instead of two separated cabins.
        let shell_rect = unified_island_body(main, second);
        // Idle and do-not-disturb hide the blur helper, so the shell itself
        // must be nearly opaque there to keep underlying desktop text from
        // ghosting through the micro capsule.
        let shell_blur = blur_active && self.island.model.current.is_some();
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
            alpha,
            glow,
            flow,
            shell_blur,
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
            let echo_color = color([0.42, 0.90, 1.0, 0.78], echo * alpha);
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                echo_rect,
                radius + expand,
                transparent,
                echo_color,
                1.4,
            );
        }

        // Authoritative side-dock orientation: the vertical pixel ratio alone
        // no longer distinguishes the side pill (old 68x72.8 was near-square),
        // so dock_vertical (resolved when the edge snaps) drives the stacked
        // eyes + bottom indicator band until the horizontal expansion spring
        // crosses halfway.
        let vertical_shell = vertical_mix >= 0.5;
        let Some(event) = self.island.model.current.as_ref() else {
            // Idle / Sleep: two breathing eyes centered in the capsule.
            let eye_alpha = alpha * springs.eye_alpha.value.clamp(0.0, 1.0);
            let cx = (main.left + main.right) as f32 * 0.5;
            let cy = (main.top + main.bottom) as f32 * 0.5;
            self.draw_island_eyes(
                target,
                cx,
                cy,
                dpi,
                now_ms,
                eye_alpha,
                1.0,
                vertical_mix,
            );
            if self.island.model.has_unread_alert(now_ms) {
                self.draw_island_unread_dot(target, main, dpi, alpha);
            }
            self.draw_island_outer_glow(
                target, shell_rect, radius, scale, alpha, glow, low_power, dim,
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
        let compact_content_alpha =
            content_alpha * (1.0 - expanded_mix) * orientation_clarity;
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
        let capsule_cx =
            horizontal_cx + (vertical_cx - horizontal_cx) * vertical_mix;
        let capsule_cy =
            horizontal_cy + (vertical_cy - horizontal_cy) * vertical_mix;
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
        let eye_alpha = alpha * springs.eye_alpha.value.clamp(0.0, 1.0);
        self.draw_island_eyes(
            target,
            eye_cx,
            eye_cy,
            dpi,
            now_ms,
            eye_alpha,
            eye_scale,
            vertical_mix,
        );

        // Layer 5 (topmost in the fixed stack): outer soft glow (one unified
        // silhouette for split/expanded cards).
        self.draw_island_outer_glow(
            target, shell_rect, radius, scale, alpha, glow, low_power, dim,
        );
    }

    /// Draws a small amber unread alert dot on the capsule edge.
    fn draw_island_unread_dot(
        &self,
        target: &ID2D1RenderTarget,
        main: RECT,
        dpi: u32,
        alpha: f32,
    ) {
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
            let pad_cross =
                dip_to_px(RESIDENT_VERTICAL_CROSS_PAD_DIP.round() as i32, dpi).max(1);
            let pad_end =
                dip_to_px(RESIDENT_VERTICAL_END_PAD_DIP.round() as i32, dpi).max(1);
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
                let pulse = 0.85
                    + 0.15 * ((now_ms as f32 * 0.006).sin() * 0.5 + 0.5);
                let dot = RECT {
                    left: cx - radius,
                    top: cy - radius,
                    right: cx + radius,
                    bottom: cy + radius,
                };
                let floor = alpha * RESIDENT_FG_MIN_ALPHA_FRACTION;
                let amber_fill = clamp_resident_foreground(
                    [1.0, 0.68, 0.28],
                    (alpha * 0.66 * pulse).max(floor),
                );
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
                self.draw_d2d_text_ellipsis(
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
                self.draw_d2d_text_ellipsis(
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
        let text_color = island_text_rgba(alpha);
        let muted_color = island_muted_rgba(alpha);
        // The eye pair is drawn by `draw_island_eyes` in this icon slot; the
        // capsule keeps text for event title/detail only (no extra stickers).
        let text_left = inner_left + icon_size as i32 + dip_to_px(7, dpi);
        let text_width = (inner_right - text_left).max(1);
        let split = rect_width(&second) > 1;
        let detail = island_visible_detail(&event.detail);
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
        self.draw_d2d_text_ellipsis(
            target,
            &event.title,
            title_rect,
            Some(&formats.title),
            text_color,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        );
        if !detail.is_empty() && title_rect.right + dip_to_px(4, dpi) < inner_right {
            let detail_rect = RECT {
                left: title_rect.right + dip_to_px(2, dpi),
                top: inner_top,
                right: inner_right,
                bottom: inner_bottom,
            };
            self.draw_d2d_text_ellipsis(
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
                    self.draw_d2d_text_ellipsis(
                        target,
                        glyph,
                        second_inner,
                        Some(&formats.glyph),
                        island_accent_rgba(alpha),
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
                _ => {
                    self.draw_d2d_text_ellipsis(
                        target,
                        event.kind.glyph(),
                        second_inner,
                        Some(&formats.glyph),
                        island_accent_rgba(alpha),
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
        self.draw_d2d_text_ellipsis(
            target,
            label,
            rect,
            Some(&formats.action),
            island_text_rgba(alpha),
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
        let text_color = island_text_rgba(alpha);
        let muted_color = island_muted_rgba(alpha);
        let buttons = event_actions(event, self.island.media.playing);
        let rects = single_expanded_action_rects(main, buttons.len(), dpi);
        let buttons_left = rects.first().map(|rect| rect.left).unwrap_or(inner.right);
        let icon_size = dip_to_px(20, dpi);
        let title_left = (inner.left + icon_size + dip_to_px(8, dpi))
            .min(buttons_left - dip_to_px(6, dpi))
            .max(inner.left);
        let content_right = (buttons_left - dip_to_px(8, dpi)).max(title_left + 1);
        let detail = island_visible_detail(&event.detail);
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
        self.draw_d2d_text_ellipsis(
            target,
            &event.title,
            title_rect,
            Some(&formats.title_large),
            text_color,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        );
        if !detail.is_empty() {
            let detail_rect = RECT {
                left: title_left,
                top: mid,
                right: content_right,
                bottom: inner.bottom,
            };
            self.draw_d2d_text_ellipsis(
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
        let text_color = island_text_rgba(alpha);
        let muted_color = island_muted_rgba(alpha);
        let accent_color = island_accent_rgba(alpha);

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
        self.draw_d2d_text_ellipsis(
            target,
            &event.title,
            title_rect,
            Some(&formats.title_large),
            text_color,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        );

        // Row 2: one compact segmented capsule (28 DIP) shared by all dual
        // cards; no individual oversized pill buttons.
        let buttons = event_actions(event, self.island.media.playing);
        let rects = expanded_action_rects(main, buttons.len(), dpi);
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
                self.draw_d2d_text_ellipsis(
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
                self.draw_d2d_text_ellipsis(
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
                self.draw_d2d_text_ellipsis(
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
                self.draw_d2d_text_ellipsis(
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
                self.draw_d2d_text_ellipsis(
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
            self.draw_d2d_text_ellipsis(
                target,
                button.label,
                rect,
                Some(&formats.action),
                island_text_rgba(alpha),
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
                        index as f32
                            * (crate::island::spectrum::BAND_COUNT - 1) as f32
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
                top: (shimmer_y - shimmer_h * 0.5)
                    .max(track.top as f32)
                    .round() as i32,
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
                    let down =
                        (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
                    if !down {
                        self.island_finish_drag();
                        return LRESULT(0);
                    }
                    let mut cursor = POINT::default();
                    // SAFETY: `cursor` is writable.
                    if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                        if !self.island.drag_active {
                            let threshold = dip_to_px(
                                island_drag_threshold_dip(),
                                self.island.dpi.max(96),
                            );
                            let dx = cursor.x - self.island.drag_start_cursor.x;
                            let dy = cursor.y - self.island.drag_start_cursor.y;
                            if dx * dx + dy * dy >= threshold * threshold {
                                self.island_begin_drag();
                            }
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
                        let hit = point_hits_island_with_tolerance(
                            point, main, second, tolerance, true,
                        );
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
                if self.island.visible
                    && !self.island.fullscreen_hidden
                    && self.island_hit_test_client(point)
                {
                    let on_action = if self.island.model.expanded {
                        self.island
                            .model
                            .current
                            .as_ref()
                            .map(|event| {
                                let (main, _) = self.island_content_rects();
                                let buttons = event_actions(event, self.island.media.playing);
                                let rects = expanded_action_rects_for(
                                    event,
                                    main,
                                    buttons.len(),
                                    self.island.dpi.max(96),
                                );
                                rects.iter().any(|rect| point_in_rect(rect, point))
                            })
                            .unwrap_or(false)
                    } else {
                        false
                    };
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
        // Half of the anchor length along the edge keeps the pill inside
        // the work area at the two ends of every edge.
        let half_span_dip = if edge.is_vertical() { 46.0 } else { 70.0 };
        let half_span = (half_span_dip * scale).round() as i32;
        let offset = dock::edge_offset(&monitor, edge, cursor, half_span);
        let rect = island_window_rect_docked(&monitor, max_width, edge, offset);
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
                    "Island docked edge={} offset={:.3} monitor={} dpi={}",
                    self.island.settings.dock_edge,
                    self.island.settings.dock_offset,
                    self.island.settings.dock_monitor,
                    self.island.settings.dock_dpi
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

        self.island
            .model
            .set_easter_eggs_enabled(self.island.settings.easter_eggs);
        // Fullscreen/game/exclusive window detection + monitor anchoring.
        if now.saturating_sub(self.island.last_secondary_poll_ms) >= ISLAND_SECONDARY_POLL_MS
            && !self.island.drag_active
        {
            self.island.last_secondary_poll_ms = now;
            self.island_poll_monitor(now);
            self.island_refresh_theme(false);
            self.island_poll_screenshot(now);
            self.island_poll_warning(now);
        }
        if self.island.drag_active {
            // Drag pauses auto-collapse (model.begin_drag froze Stage 1) and
            // suppresses hover/outside-click logic; keep only repaint.
            let mut dirty = self.island.model.update(now, dt, self.island.model.max_width_dip, false);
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
            self.island_ensure_timer(ISLAND_STATUS_INTERVAL_MS);
            return;
        }
        self.island
            .model
            .set_expression_dormant(self.island.settings.mute);

        // Idle-only pointer interaction: gaze follow and hover/press micro
        // feedback. Skipped entirely while fullscreen-hidden (early return
        // above) or while an event card is active.
        self.island_poll_pointer(now);

        // Reset idle timer interval so the animation loop only runs while
        // something is moving.
        self.island_poll_clipboard(now);
        if self.island.last_media_poll_ms == 0
            || now.saturating_sub(self.island.last_media_poll_ms) >= MEDIA_POLL_EVAL_MS
        {
            self.island.last_media_poll_ms = now;
            self.island_poll_media(now);
        }
        self.island_poll_keys(now);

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
        let mut dirty = self.island.model.update(now, dt, max_width, allow_hover);
        if !was_expanded && self.island.model.expanded {
            self.island.note_expand_request();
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
        let high_rate = self.island.model.needs_high_rate(now);
        let target_interval = island_target_interval_ms(
            high_rate,
            animating,
            self.island.settings.low_power,
            idle_idle,
        );
        self.island_ensure_timer(target_interval);
        self.island.frame_metrics.last_timer_interval_ms = target_interval;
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
            )
        {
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
        format!(
            "{phase:?}|{expanded}|{playing}|{hover_action}|{echo}|{wave_phase}|{}|{}|{}|{:?}|{}|{expression:?}|{overlay}|{idle_standby:?}",
            self.island.tokens.light,
            event.map(|e| e.title.as_str()).unwrap_or(""),
            event.map(|e| e.detail.as_str()).unwrap_or(""),
            event.and_then(|e| e.progress).map(|p| (p * 100.0) as i32),
            event.map(|e| e.expires_at_ms).unwrap_or(0),
        )
    }

    fn island_poll_monitor(&mut self, now: u64) {
        let hwnd = self.island.hwnd;
        let Some(monitor) = query_target_monitor(&self.island.settings.monitor, hwnd) else {
            return;
        };
        let avoid = foreground_fullscreen_covers(&monitor.monitor);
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
        let left_down =
            (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        if self.island.settings.dodge_pointer
            && !left_down
            && !self.island.model.is_dodging()
        {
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
        let hover_ready =
            hover_greeting_ready(hovered, self.island.hover_enter_ms, now);
        self.island.model.set_idle_hover(hover_ready);
        let center = (center_x, (main.top + main.bottom) / 2);
        // Both cursor and center use client physical pixels here; GazeFollow
        // converts the offset to DIP with `scale` (amplitude is clamped to
        // +/- GAZE_MAX_OFFSET_DIP, inside the eye safe box).
        if hover_ready {
            self.island
                .model
                .gaze
                .update_cursor(now, Some((local.x, local.y)), Some(center), scale);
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
            battery.available
                && !battery.charging
                && !battery.plugged_in
                && battery.percent <= 20.0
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
        assert_eq!(rects[0].right - rects[0].left, rects[1].right - rects[1].left);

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
        assert_eq!(
            island_visible_detail("灵动岛青蓝发光胶囊 · 眼部表情"),
            ""
        );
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
        assert!(point_hits_island_with_tolerance(edge, main, second, 3, true));
        assert!(!point_hits_island_with_tolerance(
            outside, main, second, 3, true
        ));
        assert!(!point_hits_island_with_tolerance(far, main, second, 3, true));
        assert!(!point_hits_island_with_tolerance(edge, main, second, 3, false));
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

        let (main_t, _) = client_island_rects_docked(
            surface_w, surface_h, 120, &springs, margin, DockEdge::Top,
        );
        assert_eq!(main_t.top, (margin * scale).round() as i32);

        let (main_b, _) = client_island_rects_docked(
            surface_w, surface_h, 120, &springs, margin, DockEdge::Bottom,
        );
        assert!(
            (main_b.bottom - (surface_h as i32 - (margin * scale).round() as i32)).abs() <= 1
        );

        let (main_l, second_l) = client_island_rects_docked(
            surface_w, surface_h, 120, &springs, margin, DockEdge::Left,
        );
        assert!((main_l.left - side_gap).abs() <= 1, "left expansion slides inward");
        assert!(second_l.right <= surface_w as i32);
        assert!(
            ((main_l.top + main_l.bottom) / 2 - surface_h as i32 / 2).abs() <= 1,
            "side dock vertically centered on surface"
        );

        let (main_r, second_r) = client_island_rects_docked(
            surface_w, surface_h, 120, &springs, margin, DockEdge::Right,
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
            POINT { x: geom.region_rect.left, y: geom.region_rect.top }
        ));
        assert!(!point_in_rect(
            &geom.region_rect,
            POINT { x: geom.region_rect.left - 1, y: geom.region_rect.top }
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
            assert_eq!(geom.region_rect, crate::island::geometry::inflate_rect(expected, pad, pad));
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
        for edge in [DockEdge::Top, DockEdge::Bottom, DockEdge::Left, DockEdge::Right] {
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
            [0.34_f32, 0.86, 1.0],  // cold cyan
            [1.0, 0.74, 0.36],      // amber warning
            [0.96, 0.72, 0.78],     // soft pink happy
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
        let config = telemetry_config_for_island(&settings);
        assert!(!config.media_enabled);
        assert!(!config.cpu_enabled && !config.memory_enabled && !config.gpu_enabled);
        assert!(!config.network_enabled && !config.volume_enabled && !config.battery_enabled);
        assert!(!config.ime_enabled && !config.clock_enabled && !config.active_window_enabled);
        assert_eq!(config.media_interval_ms, ISLAND_MEDIA_POLL_INTERVAL_MS);
        let enabled = telemetry_config_for_island(&IslandSettings::default());
        assert!(enabled.media_enabled);
    }

    #[test]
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
                assert_eq!(rect_width(&geom.region_rect), rect_width(&geom.visual_body) + 2 * pad);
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
    fn idle_scan_dot_is_hidden_by_default_but_focus_lock_keeps_its_accent() {
        // Scheme A default: no moving dot above the Idle eyes.
        assert!(!idle_scan_dot_enabled());
        let idle_face = face::resolve_visual_face_with_stage(
            EyeExpression::Idle,
            false,
            false,
            true,
            face::IdleStage::Active,
        );
        assert_eq!(idle_face, FaceId::IdleScan);
        assert_eq!(face::spec_for_id(idle_face).accent, AccentKind::ScanDot);
        assert!(!should_draw_scan_dot(idle_face));
        // Drift stage is also dot-free in Idle (eyes still micro-drift as
        // the low-amplitude cruise feedback).
        let drift_face = face::resolve_visual_face_with_stage(
            EyeExpression::Idle,
            false,
            false,
            true,
            face::IdleStage::Drift,
        );
        assert_ne!(drift_face, FaceId::IdleScan);
        assert!(!should_draw_scan_dot(drift_face));
        // FocusLock is a specific state and keeps its accent dot.
        assert!(should_draw_scan_dot(FaceId::FocusLock));
        // Every frame clears the full surface before drawing, and the signature
        // carries expression + idle standby + overlay, so a stage/expression
        // change repaints and cannot leave a stale dot from the previous frame.
        assert_eq!(face::idle_stage_for(14_999), face::IdleStage::Active);
        assert_eq!(face::idle_stage_for(15_000), face::IdleStage::Drift);
    }

    #[test]
    fn idle_hit_tolerance_scales_across_dpi_with_96_floor() {
        let base = island_idle_hit_tolerance_px(96);
        assert!(base >= 1);
        assert_eq!(island_idle_hit_tolerance_px(72), base, "96 DPI is the floor");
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
            let inside_edge = POINT { x: main.left - tolerance, y: main.top + height / 2 };
            let just_outside = POINT { x: main.left - tolerance - 1, y: main.top + height / 2 };
            assert!(point_hits_island_with_tolerance(inside_edge, main, second, tolerance, true));
            assert!(!point_hits_island_with_tolerance(just_outside, main, second, tolerance, true));
        }
    }

    #[test]
    fn refresh_cadence_prefers_high_rate_while_animating() {
        // Overlay / spring / hover transitions always force 16 ms, even in
        // low-power mode; settled idle falls back to the slow tiers.
        assert_eq!(island_target_interval_ms(true, true, true, false), ISLAND_ANIM_INTERVAL_MS);
        assert_eq!(island_target_interval_ms(true, false, true, true), ISLAND_ANIM_INTERVAL_MS);
        assert_eq!(island_target_interval_ms(false, true, true, false), ISLAND_LOW_POWER_INTERVAL_MS);
        assert_eq!(island_target_interval_ms(false, true, false, true), ISLAND_IDLE_ANIM_INTERVAL_MS);
        assert_eq!(island_target_interval_ms(false, true, false, false), ISLAND_ANIM_INTERVAL_MS);
        assert_eq!(island_target_interval_ms(false, false, false, true), ISLAND_STATUS_INTERVAL_MS);
        assert_eq!(island_target_interval_ms(false, false, true, false), ISLAND_LOW_POWER_INTERVAL_MS);
    }

    #[test]
    fn frame_metrics_track_gap_draw_present_and_expand_first_frame() {
        let mut metrics = IslandFrameMetrics::default();
        assert!(!record_frame_metrics(&mut metrics, 1000, 1.5, 0.4, None, 16));
        assert_eq!(metrics.frame_gap_ms, 0);
        assert!(!record_frame_metrics(&mut metrics, 1016, 2.0, 0.6, None, 16));
        assert_eq!(metrics.frame_gap_ms, 16);
        // An expand request completes on the next frame: first-frame latency
        // is recorded and the worst-case counters keep the max.
        assert!(record_frame_metrics(&mut metrics, 1032, 4.5, 1.2, Some(7.25), 16));
        assert_eq!(metrics.frame_gap_ms, 16);
        assert!((metrics.expand_first_frame_ms - 7.25).abs() < 1e-4);
        assert_eq!(metrics.max_frame_gap_ms, 16);
        assert!((metrics.max_draw_ms - 4.5).abs() < 1e-4);
        assert!((metrics.max_present_ms - 1.2).abs() < 1e-4);
        assert_eq!(metrics.frames, 3);
        assert_eq!(metrics.last_timer_interval_ms, 16);
        // A long stall is captured as the new max gap.
        assert!(!record_frame_metrics(&mut metrics, 1232, 1.0, 0.2, None, 200));
        assert_eq!(metrics.frame_gap_ms, 200);
        assert_eq!(metrics.max_frame_gap_ms, 200);
    }

    #[test]
    fn island_diag_flag_accepts_explicit_boolean_values() {
        for flag in ["1", "true", "TRUE", " on ", "Yes"] {
            assert!(parse_island_diag_flag(Some(flag)), "expected {flag:?} to enable");
        }
        for flag in ["", "0", "false", "off", "no", "2", "enabled"] {
            assert!(!parse_island_diag_flag(Some(flag)), "expected {flag:?} to stay off");
        }
        assert!(!parse_island_diag_flag(None));
    }

    #[test]
    fn transition_region_envelope_never_shrinks_mid_animation() {
        let desired = RECT { left: 100, top: 20, right: 200, bottom: 48 };
        let applied_none = RECT::default();
        // Growing from Idle: first update returns a quantized outward envelope
        // that fully contains the exact geometry.
        let env = next_applied_region(desired, applied_none, false, 8).expect("initial envelope");
        assert!(env.left <= desired.left && env.top <= desired.top);
        assert!(env.right >= desired.right && env.bottom >= desired.bottom);
        // Motion inside the same 8 px quantum does not rebuild.
        let slightly_bigger = RECT { left: 98, top: 20, right: 199, bottom: 48 };
        assert_eq!(next_applied_region(slightly_bigger, env, false, 8), None);
        // Larger growth expands immediately and contains the visual body.
        let grown = RECT { left: 60, top: 20, right: 300, bottom: 60 };
        let env2 = next_applied_region(grown, env, false, 8).expect("grown envelope");
        assert!(env2.left <= grown.left && env2.right >= grown.right);
        assert!(env2.left <= env.left && env2.right >= env.right);
        // Collapsing while unsettled keeps the larger region (no mid-animation
        // shrink that would clip the still-animated shell).
        assert_eq!(next_applied_region(slightly_bigger, env2, false, 8), None);
        // Once settled it snaps to the exact shared geometry.
        assert_eq!(next_applied_region(slightly_bigger, env2, true, 8), Some(slightly_bigger));
        assert_eq!(next_applied_region(slightly_bigger, slightly_bigger, true, 8), None);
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
            let side_gap = ((margin_dip + ISLAND_SIDE_DOCK_EXPAND_INSET_DIP) * scale).round() as i32;
            let pad = dip_to_px(ISLAND_REGION_PAD_DIP, dpi);
            let mut placed = Vec::new();
            for edge in [DockEdge::Left, DockEdge::Right, DockEdge::Top, DockEdge::Bottom] {
                let (main, second) = client_island_rects_docked(
                    surface_w, surface_h, dpi, &springs, margin_dip, edge,
                );
                let shell = unified_island_body(main, second);
                let geom = island_shell_geometry(main, second, springs.radius.value, dpi);
                // Region stays inside the fixed host box so SetWindowRgn never
                // clips the expanded shell / shadow on any edge.
                assert!(geom.region_rect.left >= 0, "{edge:?} @ {dpi} region left");
                assert!(geom.region_rect.top >= 0, "{edge:?} @ {dpi} region top");
                assert!(geom.region_rect.right <= surface_w as i32, "{edge:?} @ {dpi} region right");
                assert!(geom.region_rect.bottom <= surface_h as i32, "{edge:?} @ {dpi} region bottom");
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
                // Shared Expanded-Dual slots: 20 DIP eye slot + 8 DIP gap +
                // title; right spectrum inset 10 DIP from the shell edge.
                let pad_x = (springs.pad_x.value * scale)
                    .max(dip_to_px(10, dpi) as f32)
                    .round() as i32;
                let pad_y = (springs.pad_y.value * scale)
                    .max(dip_to_px(7, dpi) as f32)
                    .round() as i32;
                let slots = expanded_dual_slots(main, second, dpi, pad_x, pad_y);
                assert_eq!(slots.eye_slot.left, slots.inner.left);
                assert_eq!(rect_width(&slots.eye_slot), dip_to_px(20, dpi));
                assert_eq!(
                    slots.title_left - slots.eye_slot.right,
                    dip_to_px(8, dpi),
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
            let layout =
                crate::island::model::layout_for_docked(Some(event), false, 380.0, true);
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
                    + dip_to_px_f32(
                        layout.pad_y + RESIDENT_EYE_SLOT_DIP * 0.5,
                        dpi,
                    );
                let eye_bottom_bound = eye_center_y + dip_to_px_f32(10.0, dpi);
                let slot_len = resident_indicator_slot_dip(event.kind);
                let indicator_top = main.bottom
                    - dip_to_px(12, dpi)
                    - dip_to_px(slot_len.round() as i32, dpi);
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
        let top = RECT { left: 250, top: 8, right: 360, bottom: 43 };
        let side = RECT { left: 574, top: 45, right: 609, bottom: 155 };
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
        assert!((corner - expected).abs() <= 1, "corner {corner} expected {expected}");
        assert!(corner < 60, "corner must not scale with envelope span");
    }
}
