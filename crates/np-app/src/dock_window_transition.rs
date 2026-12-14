//! Port of the legacy `src/dock_window_transition.cpp` / `.h`.
//!
//! Plays a static-window-snapshot transition between an application window
//! and its Dock icon. Normal desktop docks capture one frame before minimizing
//! and reuse the cached frame on restore; the floating dock can request a live
//! DWM thumbnail instead. The overlay never activates and is click-through.

use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::OnceLock;

use windows::core::BOOL;
use windows::Win32::Foundation::{GetLastError, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Device, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_PROPERTIES1, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionAnimation, IDCompositionDesktopDevice, IDCompositionEffectGroup,
    IDCompositionRectangleClip, IDCompositionScaleTransform, IDCompositionSurface,
    IDCompositionTarget, IDCompositionVisual2,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreateDIBSection, CreateRectRgn, CreateRoundRectRgn, DeleteDC,
    DeleteObject, EndPaint, GdiFlush, GetDC, GetMonitorInfoW, MonitorFromWindow, ReleaseDC,
    SelectObject, SetBrushOrgEx, SetStretchBltMode, SetWindowRgn, StretchBlt, BITMAPINFO, BI_RGB,
    CAPTUREBLT, DIB_RGB_COLORS, HALFTONE, HGDIOBJ, HRGN, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    PAINTSTRUCT, ROP_CODE, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetAncestor, GetWindowLongPtrW, GetWindowRect,
    GetWindowPlacement, GetWindowThreadProcessId, IsIconic, IsWindow, LoadCursorW, RegisterClassExW,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, UnregisterClassW,
    ANIMATIONINFO, CREATESTRUCTW, GA_ROOT, GWLP_USERDATA, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW,
    MA_NOACTIVATE, SPI_GETANIMATION, SPI_GETCLIENTAREAANIMATION, SWP_NOACTIVATE, SWP_NOCOPYBITS,
    SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, WM_DESTROY,
    WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WINDOWPLACEMENT,
    WS_CLIPCHILDREN, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_numerics::Matrix3x2;

use crate::dock_window_rules::should_restore_dock_window_maximized;
use crate::ui_animation_scheduler::{UiAnimationScheduler, UiAnimationSurface, UiScheduleToken};

const DOCK_WINDOW_TRANSITION_CLASS: &str = "NeatPaneDockWindowTransition";
const ANIMATION_DURATION_MS: u64 = 240;
const MINIMUM_REVERSE_DURATION_MS: u64 = 80;
const PRIMED_SNAPSHOT_LIFETIME_MS: u64 = 500;
const RESTORE_CLEANUP_TIMEOUT_MS: u64 = 240;
const RESTORE_PRESENTATION_DELAY_MS: u64 = 16;
const RESTORE_SNAPSHOT_FADE_DURATION_MS: u64 = 56;
const MAXIMUM_CACHED_SNAPSHOTS: usize = 3;
const MAXIMUM_CACHED_SNAPSHOT_BYTES: u64 = 96 * 1024 * 1024;

/// Maximum captured snapshot width.
pub const DOCK_WINDOW_SNAPSHOT_MAX_WIDTH: i32 = 4096;
/// Maximum captured snapshot height.
pub const DOCK_WINDOW_SNAPSHOT_MAX_HEIGHT: i32 = 4096;
/// Snapshot render DPI.
pub const DOCK_WINDOW_SNAPSHOT_RENDER_DPI: f32 = 96.0;
/// Whether snapshots are composed through DirectComposition.
pub const DOCK_WINDOW_SNAPSHOT_USES_COMPOSITION: bool = true;
/// Overlay extended window style.
pub const DOCK_WINDOW_TRANSITION_EX_STYLE: u32 = WS_EX_TOOLWINDOW.0
    | WS_EX_TOPMOST.0
    | WS_EX_NOACTIVATE.0
    | WS_EX_TRANSPARENT.0
    | WS_EX_LAYERED.0
    | WS_EX_NOREDIRECTIONBITMAP.0;
/// Overlay window style.
pub const DOCK_WINDOW_TRANSITION_STYLE: u32 = WS_POPUP.0 | WS_CLIPCHILDREN.0;

const DWMWA_NCRENDERING_POLICY: u32 = 2;
const DWMWA_TRANSITIONS_FORCEDISABLED: u32 = 3;
const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWCP_DONOTROUND: i32 = 1;
const DWMNCRP_DISABLED: i32 = 1;
const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

const DWM_TNP_RECTDESTINATION: u32 = 0x1;
const DWM_TNP_VISIBLE: u32 = 0x4;
const DWM_TNP_OPACITY: u32 = 0x8;
const DWM_TNP_SOURCECLIENTAREAONLY: u32 = 0x10;

/// Direction of one Dock window transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockWindowTransitionDirection {
    /// Window to Dock icon.
    #[default]
    Minimize,
    /// Dock icon to window.
    Restore,
}

/// Phase reported to the restore callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockWindowRestoreTransitionPhase {
    /// Ask the app to restore the window.
    RequestRestore,
    /// Activate the already restored window.
    ActivateRestored,
    /// Restore without the custom animation.
    FallbackWithoutAnimation,
}

/// How an already active transition reacts to a new request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockWindowTransitionStartAction {
    /// Start a fresh transition.
    StartNew,
    /// Continue the active transition.
    ContinueActive,
    /// Reverse the active transition.
    ReverseActive,
    /// Drop the finishing restore handoff and start a minimize.
    InterruptRestoreHandoff,
}

/// Which surface renders the travelling image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockWindowTransitionSurface {
    /// No surface.
    #[default]
    None,
    /// Static GPU-scaled snapshot.
    Snapshot,
    /// Live DWM thumbnail.
    LiveThumbnail,
}

/// Preferred capture strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockWindowTransitionCapturePolicy {
    /// Snapshot first, thumbnail fallback.
    #[default]
    SnapshotPreferred,
    /// Only the live thumbnail may be used.
    LiveThumbnailOnly,
}

/// Legacy `ResolveDockWindowTransitionStartAction`.
#[must_use]
pub const fn resolve_dock_window_transition_start_action(
    active: bool,
    same_window: bool,
    same_direction: bool,
    awaiting_restore_visibility: bool,
) -> DockWindowTransitionStartAction {
    if !active || !same_window {
        return DockWindowTransitionStartAction::StartNew;
    }
    if same_direction {
        return DockWindowTransitionStartAction::ContinueActive;
    }
    if awaiting_restore_visibility {
        DockWindowTransitionStartAction::InterruptRestoreHandoff
    } else {
        DockWindowTransitionStartAction::ReverseActive
    }
}

/// Legacy `RequiresDockWindowTransitionCompositionBarrier`.
#[must_use]
pub const fn requires_dock_window_transition_composition_barrier(
    direction: DockWindowTransitionDirection,
) -> bool {
    matches!(direction, DockWindowTransitionDirection::Minimize)
}

/// Legacy `ResolveDockWindowTransitionSurface`.
#[must_use]
pub const fn resolve_dock_window_transition_surface(
    snapshot_available: bool,
    live_thumbnail_available: bool,
    capture_policy: DockWindowTransitionCapturePolicy,
) -> DockWindowTransitionSurface {
    if matches!(
        capture_policy,
        DockWindowTransitionCapturePolicy::LiveThumbnailOnly
    ) {
        return if live_thumbnail_available {
            DockWindowTransitionSurface::LiveThumbnail
        } else {
            DockWindowTransitionSurface::None
        };
    }
    if snapshot_available {
        DockWindowTransitionSurface::Snapshot
    } else if live_thumbnail_available {
        DockWindowTransitionSurface::LiveThumbnail
    } else {
        DockWindowTransitionSurface::None
    }
}

fn is_usable_rect(rect: &RECT) -> bool {
    rect.right - rect.left > 1 && rect.bottom - rect.top > 1
}

fn system_window_animations_enabled() -> bool {
    let functions = dwm_fns();
    let Some(composition_enabled) = functions.is_composition_enabled else {
        return false;
    };
    // SAFETY: plain DWM query.
    let composed = unsafe {
        let mut enabled = BOOL::default();
        composition_enabled(&mut enabled) >= 0 && enabled.as_bool()
    };
    if !composed {
        return false;
    }
    // SAFETY: plain system parameter queries with correctly sized buffers.
    unsafe {
        let mut animation_info = ANIMATIONINFO {
            cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
            iMinAnimate: 0,
        };
        if SystemParametersInfoW(
            SPI_GETANIMATION,
            std::mem::size_of::<ANIMATIONINFO>() as u32,
            Some((&mut animation_info as *mut ANIMATIONINFO).cast()),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && animation_info.iMinAnimate == 0
        {
            return false;
        }
        let mut client_area_animation = BOOL::from(true);
        if SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut client_area_animation as *mut BOOL).cast()),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && !client_area_animation.as_bool()
        {
            return false;
        }
    }
    true
}

fn monotonic_time_milliseconds() -> f64 {
    static TICKS_PER_MILLISECOND: OnceLock<f64> = OnceLock::new();
    let ticks_per_millisecond = *TICKS_PER_MILLISECOND.get_or_init(|| {
        // SAFETY: plain performance counter query.
        unsafe {
            let mut frequency = 0i64;
            if QueryPerformanceFrequency(&mut frequency).is_err() || frequency <= 0 {
                return 0.0;
            }
            frequency as f64 / 1000.0
        }
    });
    // SAFETY: plain performance counter query.
    unsafe {
        let mut counter = 0i64;
        if QueryPerformanceCounter(&mut counter).is_err() || ticks_per_millisecond <= 0.0 {
            return GetTickCount64() as f64;
        }
        counter as f64 / ticks_per_millisecond
    }
}

fn create_dock_window_transition_region(bounds: &RECT, corner_radius: i32) -> HRGN {
    // SAFETY: plain region creation.
    unsafe {
        if corner_radius <= 0 {
            return CreateRectRgn(bounds.left, bounds.top, bounds.right, bounds.bottom);
        }
        let diameter = corner_radius * 2;
        CreateRoundRectRgn(
            bounds.left,
            bounds.top,
            bounds.right,
            bounds.bottom,
            diameter,
            diameter,
        )
    }
}

/// Legacy `EaseDockWindowTransition`.
#[must_use]
pub fn ease_dock_window_transition(progress: f64) -> f64 {
    let progress = progress.clamp(0.0, 1.0);
    progress * progress * (3.0 - 2.0 * progress)
}

/// Legacy `ResolveDockWindowTransitionOpacity`.
#[must_use]
pub fn resolve_dock_window_transition_opacity(
    direction: DockWindowTransitionDirection,
    progress: f64,
) -> u8 {
    let eased = ease_dock_window_transition(progress);
    let opacity = match direction {
        DockWindowTransitionDirection::Minimize => 255.0 * (1.0 - eased),
        DockWindowTransitionDirection::Restore => 255.0 * eased,
    };
    (opacity.round() as i32).clamp(0, 255) as u8
}

/// Legacy `ResolveDockWindowTransitionCornerRadius`.
#[must_use]
pub fn resolve_dock_window_transition_corner_radius(frame: &RECT, dock_rect: &RECT) -> i32 {
    let frame_short_side = (frame.right - frame.left)
        .max(0)
        .min((frame.bottom - frame.top).max(0));
    let dock_short_side = (dock_rect.right - dock_rect.left)
        .max(0)
        .min((dock_rect.bottom - dock_rect.top).max(0));
    if frame_short_side <= 1 || dock_short_side <= 1 {
        return 0;
    }
    // Deriving the radius from the Dock target makes the mask naturally follow
    // the monitor DPI because Dock geometry is already expressed in physical
    // pixels. Keep tiny targets useful and guard against malformed giant ones.
    let desired_radius = ((dock_short_side as f64 * 0.18).round() as i32).clamp(4, 48);
    desired_radius.min(frame_short_side / 2)
}

/// Legacy `InterpolateDockWindowTransitionRect`.
#[must_use]
pub fn interpolate_dock_window_transition_rect(from: &RECT, to: &RECT, progress: f64) -> RECT {
    let eased = ease_dock_window_transition(progress);
    let interpolate =
        |start: i32, end: i32| (f64::from(start) + f64::from(end - start) * eased).round() as i32;
    let mut result = RECT {
        left: interpolate(from.left, to.left),
        top: interpolate(from.top, to.top),
        right: interpolate(from.right, to.right),
        bottom: interpolate(from.bottom, to.bottom),
    };
    if result.right <= result.left {
        result.right = result.left + 1;
    }
    if result.bottom <= result.top {
        result.bottom = result.top + 1;
    }
    result
}

/// Legacy `ResolveDockWindowSnapshotHostRect`.
#[must_use]
pub fn resolve_dock_window_snapshot_host_rect(from: &RECT, to: &RECT) -> RECT {
    RECT {
        left: from.left.min(to.left),
        top: from.top.min(to.top),
        right: from.right.max(to.right),
        bottom: from.bottom.max(to.bottom),
    }
}

/// Legacy `ConstrainDockWindowSnapshotSize`.
#[must_use]
pub fn constrain_dock_window_snapshot_size(
    source: SIZE,
    maximum_width: i32,
    maximum_height: i32,
) -> SIZE {
    if source.cx <= 0 || source.cy <= 0 || maximum_width <= 0 || maximum_height <= 0 {
        return SIZE::default();
    }
    let scale = 1.0f64
        .min(f64::from(maximum_width) / f64::from(source.cx))
        .min(f64::from(maximum_height) / f64::from(source.cy));
    SIZE {
        cx: ((f64::from(source.cx) * scale).round() as i32).max(1),
        cy: ((f64::from(source.cy) * scale).round() as i32).max(1),
    }
}

#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
struct DwmThumbnailProperties {
    dw_flags: u32,
    rc_destination: RECT,
    rc_source: RECT,
    opacity: u8,
    visible: BOOL,
    source_client_area_only: BOOL,
}

type DwmIsCompositionEnabledFn = unsafe extern "system" fn(*mut BOOL) -> i32;
type DwmSetWindowAttributeFn = unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;
type DwmGetWindowAttributeFn = unsafe extern "system" fn(HWND, u32, *mut c_void, u32) -> i32;
type DwmRegisterThumbnailFn = unsafe extern "system" fn(HWND, HWND, *mut isize) -> i32;
type DwmUnregisterThumbnailFn = unsafe extern "system" fn(isize) -> i32;
type DwmUpdateThumbnailPropertiesFn =
    unsafe extern "system" fn(isize, *const DwmThumbnailProperties) -> i32;
type DwmFlushFn = unsafe extern "system" fn() -> i32;

struct DwmFns {
    is_composition_enabled: Option<DwmIsCompositionEnabledFn>,
    set_window_attribute: Option<DwmSetWindowAttributeFn>,
    get_window_attribute: Option<DwmGetWindowAttributeFn>,
    register_thumbnail: Option<DwmRegisterThumbnailFn>,
    unregister_thumbnail: Option<DwmUnregisterThumbnailFn>,
    update_thumbnail_properties: Option<DwmUpdateThumbnailPropertiesFn>,
    flush: Option<DwmFlushFn>,
}

fn load_function<T: Copy>(module: windows::Win32::Foundation::HMODULE, name: &str) -> Option<T> {
    let Ok(name) = CString::new(name) else {
        return None;
    };
    // SAFETY: the module stays loaded for the process lifetime and each name
    // carries a verified signature.
    unsafe {
        let address = GetProcAddress(module, windows::core::PCSTR(name.as_ptr().cast()))?;
        Some(std::mem::transmute_copy::<
            unsafe extern "system" fn() -> isize,
            T,
        >(&address))
    }
}

fn dwm_fns() -> &'static DwmFns {
    static FNS: OnceLock<DwmFns> = OnceLock::new();
    FNS.get_or_init(|| {
        // SAFETY: plain module lookup; failures leave every pointer empty.
        unsafe {
            let module = LoadLibraryW(windows::core::w!("dwmapi.dll")).ok();
            let Some(module) = module else {
                return DwmFns {
                    is_composition_enabled: None,
                    set_window_attribute: None,
                    get_window_attribute: None,
                    register_thumbnail: None,
                    unregister_thumbnail: None,
                    update_thumbnail_properties: None,
                    flush: None,
                };
            };
            DwmFns {
                is_composition_enabled: load_function(module, "DwmIsCompositionEnabled"),
                set_window_attribute: load_function(module, "DwmSetWindowAttribute"),
                get_window_attribute: load_function(module, "DwmGetWindowAttribute"),
                register_thumbnail: load_function(module, "DwmRegisterThumbnail"),
                unregister_thumbnail: load_function(module, "DwmUnregisterThumbnail"),
                update_thumbnail_properties: load_function(module, "DwmUpdateThumbnailProperties"),
                flush: load_function(module, "DwmFlush"),
            }
        }
    })
}

fn dwm_succeeded(result: i32) -> bool {
    result >= 0
}

fn dwm_set_window_attribute(hwnd: HWND, attribute: u32, data: *const c_void, size: u32) -> bool {
    match dwm_fns().set_window_attribute {
        // SAFETY: the caller provides a valid attribute buffer.
        Some(function) => dwm_succeeded(unsafe { function(hwnd, attribute, data, size) }),
        None => false,
    }
}

fn dwm_get_window_attribute(hwnd: HWND, attribute: u32, data: *mut c_void, size: u32) -> bool {
    match dwm_fns().get_window_attribute {
        // SAFETY: the caller provides a valid attribute buffer.
        Some(function) => dwm_succeeded(unsafe { function(hwnd, attribute, data, size) }),
        None => false,
    }
}

fn dwm_register_thumbnail(destination: HWND, source: HWND, thumbnail: &mut isize) -> bool {
    match dwm_fns().register_thumbnail {
        // SAFETY: valid window handles and out pointer.
        Some(function) => dwm_succeeded(unsafe { function(destination, source, thumbnail) }),
        None => false,
    }
}

fn dwm_unregister_thumbnail(thumbnail: isize) -> bool {
    match dwm_fns().unregister_thumbnail {
        // SAFETY: plain thumbnail handle release.
        Some(function) => dwm_succeeded(unsafe { function(thumbnail) }),
        None => false,
    }
}

fn dwm_update_thumbnail_properties(thumbnail: isize, properties: &DwmThumbnailProperties) -> bool {
    match dwm_fns().update_thumbnail_properties {
        // SAFETY: valid thumbnail handle and properties buffer.
        Some(function) => dwm_succeeded(unsafe { function(thumbnail, properties) }),
        None => false,
    }
}

fn dwm_flush() -> bool {
    match dwm_fns().flush {
        // SAFETY: plain DWM call.
        Some(function) => dwm_succeeded(unsafe { function() }),
        None => false,
    }
}

fn get_current_process_id() -> u32 {
    // SAFETY: plain process query.
    unsafe { GetCurrentProcessId() }
}
#[derive(Default)]
struct CachedSnapshot {
    process_id: u32,
    pixel_size: SIZE,
    source_rect: RECT,
    captured_tick: u64,
    last_used_tick: u64,
    pixels: Vec<u32>,
}

#[derive(Default)]
struct CompositionState {
    d2d_device: Option<ID2D1Device>,
    device: Option<IDCompositionDesktopDevice>,
    target: Option<IDCompositionTarget>,
    visual: Option<IDCompositionVisual2>,
    scale_transform: Option<IDCompositionScaleTransform>,
    effect: Option<IDCompositionEffectGroup>,
    clip: Option<IDCompositionRectangleClip>,
    surface: Option<IDCompositionSurface>,
    snapshot_size: SIZE,
    snapshot_active: bool,
    timeline_active: bool,
}

type RestoreCallback = Box<dyn FnMut(HWND, DockWindowRestoreTransitionPhase)>;

/// Static-snapshot transition between an application window and its Dock icon.
///
/// The value registers callbacks that capture a pointer to itself, so it must
/// live at a stable address (for example inside a [`Box`]) before
/// [`DockWindowTransition::initialize`] is called.
pub struct DockWindowTransition {
    instance: HINSTANCE,
    animation_scheduler: *mut UiAnimationScheduler,
    animation_token: UiScheduleToken,
    hwnd: HWND,
    source_window: HWND,
    thumbnail: isize,
    surface: DockWindowTransitionSurface,
    composition: CompositionState,
    direction: DockWindowTransitionDirection,
    from_rect: RECT,
    to_rect: RECT,
    window_rect: RECT,
    dock_rect: RECT,
    snapshot_host_rect: RECT,
    last_frame_rect: RECT,
    last_frame_opacity: u8,
    has_last_frame: bool,
    animation_start_time_ms: f64,
    animation_duration_ms: f64,
    restore_cleanup_deadline_ms: f64,
    restore_visible_time_ms: f64,
    restore_fade_start_time_ms: f64,
    animation_from_opacity: u8,
    animation_to_opacity: u8,
    awaiting_restore_visibility: bool,
    native_transitions_disabled: bool,
    restore_callback: Option<RestoreCallback>,
    last_visible_rects: HashMap<isize, RECT>,
    snapshot_cache: HashMap<isize, CachedSnapshot>,
}

impl Default for DockWindowTransition {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DockWindowTransition {
    fn drop(&mut self) {
        self.cancel();
        if let Some(target) = &self.composition.target {
            // SAFETY: releasing the composition root before dropping interfaces.
            unsafe {
                let _ = target.SetRoot(None);
            }
        }
        self.composition = CompositionState::default();
        if !self.hwnd.is_invalid() {
            // SAFETY: destroying our own overlay window.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
        if !self.instance.is_invalid() {
            // SAFETY: unregistering the class registered by this instance.
            unsafe {
                let _ = UnregisterClassW(windows::core::w!("NeatPaneDockWindowTransition"), Some(self.instance));
            }
        }
    }
}

impl DockWindowTransition {
    /// Creates an uninitialized transition.
    #[must_use]
    pub fn new() -> Self {
        Self {
            instance: HINSTANCE::default(),
            animation_scheduler: std::ptr::null_mut(),
            animation_token: 0,
            hwnd: HWND::default(),
            source_window: HWND::default(),
            thumbnail: 0,
            surface: DockWindowTransitionSurface::None,
            composition: CompositionState::default(),
            direction: DockWindowTransitionDirection::Minimize,
            from_rect: RECT::default(),
            to_rect: RECT::default(),
            window_rect: RECT::default(),
            dock_rect: RECT::default(),
            snapshot_host_rect: RECT::default(),
            last_frame_rect: RECT::default(),
            last_frame_opacity: 0,
            has_last_frame: false,
            animation_start_time_ms: 0.0,
            animation_duration_ms: ANIMATION_DURATION_MS as f64,
            restore_cleanup_deadline_ms: 0.0,
            restore_visible_time_ms: 0.0,
            restore_fade_start_time_ms: 0.0,
            animation_from_opacity: 255,
            animation_to_opacity: 0,
            awaiting_restore_visibility: false,
            native_transitions_disabled: false,
            restore_callback: None,
            last_visible_rects: HashMap::new(),
            snapshot_cache: HashMap::new(),
        }
    }

    /// Legacy `Initialize`.
    pub fn initialize(
        &mut self,
        instance: HINSTANCE,
        animation_scheduler: *mut UiAnimationScheduler,
        d2d_device: Option<&ID2D1Device>,
        composition_device: Option<&IDCompositionDesktopDevice>,
    ) -> bool {
        self.instance = instance;
        self.animation_scheduler = animation_scheduler;
        self.composition.d2d_device = d2d_device.cloned();
        self.composition.device = composition_device.cloned();
        let window_class = windows::Win32::UI::WindowsAndMessaging::WNDCLASSEXW {
            cbSize: std::mem::size_of::<windows::Win32::UI::WindowsAndMessaging::WNDCLASSEXW>()
                as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: windows::core::w!("NeatPaneDockWindowTransition"),
            ..Default::default()
        };
        // SAFETY: standard window class registration.
        let registered = unsafe { RegisterClassExW(&window_class) } != 0
            || unsafe { GetLastError() } == ERROR_CLASS_ALREADY_EXISTS;
        if registered {
            self.ensure_window();
        }
        registered
    }

    /// Legacy `EnsureWindow`.
    pub fn ensure_window(&mut self) -> bool {
        // SAFETY: plain window validity query.
        if !self.hwnd.is_invalid() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            return true;
        }
        if self.instance.is_invalid() {
            return false;
        }

        let self_ptr = std::ptr::from_mut(self).cast::<c_void>();
        // SAFETY: the class was registered in Initialize and the transition
        // outlives the overlay window.
        let created = unsafe {
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(
                    DOCK_WINDOW_TRANSITION_EX_STYLE,
                ),
                windows::core::w!("NeatPaneDockWindowTransition"),
                windows::core::w!("Dock Window Transition"),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(DOCK_WINDOW_TRANSITION_STYLE),
                0,
                0,
                1,
                1,
                None,
                None,
                Some(self.instance),
                Some(self_ptr),
            )
        };
        let Ok(hwnd) = created else {
            return false;
        };
        self.hwnd = hwnd;

        let corner: i32 = DWMWCP_DONOTROUND;
        let _ = dwm_set_window_attribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let nc_rendering: i32 = DWMNCRP_DISABLED;
        let _ = dwm_set_window_attribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY,
            (&nc_rendering as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let border_color: u32 = DWMWA_COLOR_NONE;
        let _ = dwm_set_window_attribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&border_color as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let disable_transitions = BOOL::from(true);
        let _ = dwm_set_window_attribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&disable_transitions as *const BOOL).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
        true
    }

    /// Legacy `StartMinimize`.
    pub fn start_minimize(
        &mut self,
        source_window: HWND,
        dock_rect: RECT,
        capture_policy: DockWindowTransitionCapturePolicy,
        keep_below_window: Option<HWND>,
    ) -> bool {
        self.start(
            source_window,
            dock_rect,
            DockWindowTransitionDirection::Minimize,
            None,
            capture_policy,
            keep_below_window,
        )
    }

    /// Legacy `PrimeMinimizeSnapshot`.
    pub fn prime_minimize_snapshot(&mut self, source_window: HWND) -> bool {
        // SAFETY: plain window queries.
        if self.is_active()
            || !system_window_animations_enabled()
            || source_window.is_invalid()
            || !unsafe { IsWindow(Some(source_window)) }.as_bool()
        {
            return false;
        }

        // SAFETY: plain window query.
        let root = unsafe { GetAncestor(source_window, GA_ROOT) };
        let source_window = if root.is_invalid() { source_window } else { root };
        let mut window_rect = RECT::default();
        if !self.resolve_visible_window_rect(source_window, &mut window_rect) {
            return false;
        }
        self.last_visible_rects
            .insert(source_window.0 as isize, window_rect);
        self.prepare_snapshot(
            source_window,
            &window_rect,
            DockWindowTransitionDirection::Minimize,
            false,
        )
    }

    /// Legacy `StartRestore`.
    pub fn start_restore(
        &mut self,
        source_window: HWND,
        dock_rect: RECT,
        restore_callback: Option<RestoreCallback>,
        keep_below_window: Option<HWND>,
    ) -> bool {
        if restore_callback.is_none() {
            return false;
        }
        self.start(
            source_window,
            dock_rect,
            DockWindowTransitionDirection::Restore,
            restore_callback,
            DockWindowTransitionCapturePolicy::SnapshotPreferred,
            keep_below_window,
        )
    }

    /// Legacy `Start`.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        source_window: HWND,
        dock_rect: RECT,
        direction: DockWindowTransitionDirection,
        restore_callback: Option<RestoreCallback>,
        capture_policy: DockWindowTransitionCapturePolicy,
        keep_below_window: Option<HWND>,
    ) -> bool {
        // SAFETY: plain window queries.
        if !system_window_animations_enabled()
            || source_window.is_invalid()
            || !unsafe { IsWindow(Some(source_window)) }.as_bool()
            || !is_usable_rect(&dock_rect)
        {
            return false;
        }

        // SAFETY: plain window query.
        let root = unsafe { GetAncestor(source_window, GA_ROOT) };
        let source_window = if root.is_invalid() { source_window } else { root };
        let start_action = resolve_dock_window_transition_start_action(
            self.is_active(),
            self.source_window == source_window,
            self.direction == direction,
            self.awaiting_restore_visibility,
        );
        match start_action {
            DockWindowTransitionStartAction::ContinueActive => {
                if direction == DockWindowTransitionDirection::Restore
                    && restore_callback.is_some()
                {
                    self.restore_callback = restore_callback;
                }
                return true;
            }
            DockWindowTransitionStartAction::ReverseActive => {
                return self.reverse(direction, restore_callback);
            }
            DockWindowTransitionStartAction::InterruptRestoreHandoff => {
                // The restore image has already reached its destination and the
                // real window is only waiting for the asynchronous SW_RESTORE to
                // settle. A new minimize request must remove that old image
                // immediately; otherwise it can mask the new native request for
                // the entire cleanup timeout. Start a fresh custom transition
                // only when the real window is already available to capture.
                self.finish();
                if direction == DockWindowTransitionDirection::Minimize
                    && unsafe { IsIconic(source_window) }.as_bool()
                {
                    return false;
                }
            }
            DockWindowTransitionStartAction::StartNew => {}
        }

        self.cancel();
        self.source_window = source_window;
        self.direction = direction;
        self.restore_callback = restore_callback;

        let mut window_rect = RECT::default();
        if self.direction == DockWindowTransitionDirection::Minimize {
            if !self.resolve_visible_window_rect(self.source_window, &mut window_rect) {
                self.cancel();
                return false;
            }
            self.last_visible_rects
                .insert(self.source_window.0 as isize, window_rect);
        } else {
            // Failure check: a restore animation should only play when the
            // window really is minimized. A minimize command can be dropped by
            // an unresponsive process (the window never becomes IsIconic); the
            // animation would then wait at a phantom position for a restore
            // that never happens and look stuck.
            if !self.resolve_restore_window_rect(self.source_window, &mut window_rect)
                || !unsafe { IsIconic(self.source_window) }.as_bool()
            {
                self.cancel();
                return false;
            }
        }
        self.window_rect = window_rect;
        self.dock_rect = dock_rect;
        self.from_rect = if self.direction == DockWindowTransitionDirection::Minimize {
            self.window_rect
        } else {
            self.dock_rect
        };
        self.to_rect = if self.direction == DockWindowTransitionDirection::Minimize {
            self.dock_rect
        } else {
            self.window_rect
        };
        self.animation_from_opacity = resolve_dock_window_transition_opacity(self.direction, 0.0);
        self.animation_to_opacity = resolve_dock_window_transition_opacity(self.direction, 1.0);
        self.animation_duration_ms = ANIMATION_DURATION_MS as f64;

        let mut snapshot_prepared = false;
        if capture_policy != DockWindowTransitionCapturePolicy::LiveThumbnailOnly {
            snapshot_prepared = self.prepare_snapshot(
                self.source_window,
                &window_rect,
                self.direction,
                true,
            );
        }
        if !self.ensure_window() {
            self.cancel();
            return false;
        }

        let source_key = self.source_window.0 as isize;
        let snapshot_available = if snapshot_prepared {
            match self.snapshot_cache.get(&source_key) {
                Some(snapshot) => {
                    create_composition_snapshot(&mut self.composition, self.hwnd, snapshot)
                }
                None => false,
            }
        } else {
            false
        };

        let mut thumbnail_available = false;
        if !snapshot_available {
            let mut thumbnail = 0isize;
            thumbnail_available =
                dwm_register_thumbnail(self.hwnd, self.source_window, &mut thumbnail)
                    && thumbnail != 0;
            self.thumbnail = thumbnail;
        }
        self.surface = resolve_dock_window_transition_surface(
            snapshot_available,
            thumbnail_available,
            capture_policy,
        );
        if self.surface == DockWindowTransitionSurface::None {
            self.cancel();
            return false;
        }

        self.snapshot_host_rect = if self.surface == DockWindowTransitionSurface::Snapshot {
            resolve_dock_window_snapshot_host_rect(&self.from_rect, &self.to_rect)
        } else {
            self.from_rect
        };
        let host_width = (self.snapshot_host_rect.right - self.snapshot_host_rect.left).max(1);
        let host_height = (self.snapshot_host_rect.bottom - self.snapshot_host_rect.top).max(1);
        let insert_after = match keep_below_window {
            Some(hwnd)
                if !hwnd.is_invalid() && unsafe { IsWindow(Some(hwnd)) }.as_bool() =>
            {
                hwnd
            }
            _ => HWND_TOPMOST,
        };
        // A topmost HWND used as hWndInsertAfter keeps the transition in the
        // topmost band but directly behind that window. This lets the floating
        // Dock and its owned preview remain readable while the application image
        // travels to or from the Dock icon.
        // SAFETY: plain window placement.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(insert_after),
                self.snapshot_host_rect.left,
                self.snapshot_host_rect.top,
                host_width,
                host_height,
                SWP_NOACTIVATE,
            );
        }

        if !self.apply_frame(0.0) {
            self.cancel();
            return false;
        }

        let disable_transitions = BOOL::from(true);
        if !dwm_set_window_attribute(
            self.source_window,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&disable_transitions as *const BOOL).cast(),
            std::mem::size_of::<BOOL>() as u32,
        ) {
            self.cancel();
            return false;
        }
        self.native_transitions_disabled = true;
        // SAFETY: showing the prepared overlay without activation.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        if requires_dock_window_transition_composition_barrier(self.direction) {
            let composition_ready = self.composition.snapshot_active
                && match &self.composition.device {
                    Some(device) => {
                        // SAFETY: plain composition synchronization.
                        unsafe { device.WaitForCommitCompletion() }.is_ok()
                    }
                    None => false,
                };
            let presented = if composition_ready {
                true
            } else {
                dwm_flush()
            };
            if !presented {
                self.cancel();
                return false;
            }
        }

        self.animation_start_time_ms = monotonic_time_milliseconds();
        self.awaiting_restore_visibility = false;
        self.restore_cleanup_deadline_ms = 0.0;
        self.restore_visible_time_ms = 0.0;
        self.restore_fade_start_time_ms = 0.0;
        if !self.schedule_animation_wake() {
            self.cancel();
            return false;
        }
        true
    }

    /// Legacy `Reverse`.
    pub fn reverse(
        &mut self,
        direction: DockWindowTransitionDirection,
        restore_callback: Option<RestoreCallback>,
    ) -> bool {
        if !self.is_active() || !self.has_last_frame || self.awaiting_restore_visibility {
            return false;
        }

        if self.surface == DockWindowTransitionSurface::Snapshot
            && self.composition.timeline_active
        {
            let progress = ((monotonic_time_milliseconds() - self.animation_start_time_ms)
                / self.animation_duration_ms.max(1.0))
            .clamp(0.0, 1.0);
            if !self.apply_frame(progress) {
                return false;
            }
            self.composition.timeline_active = false;
        }

        let current_frame = self.last_frame_rect;
        let target_frame = if direction == DockWindowTransitionDirection::Minimize {
            self.dock_rect
        } else {
            self.window_rect
        };
        let maximum_edge_distance = |first: &RECT, second: &RECT| {
            f64::from((first.left - second.left).abs())
                .max(f64::from((first.top - second.top).abs()))
                .max(f64::from((first.right - second.right).abs()))
                .max(f64::from((first.bottom - second.bottom).abs()))
        };
        let full_distance = maximum_edge_distance(&self.window_rect, &self.dock_rect).max(1.0);
        let remaining_ratio =
            (maximum_edge_distance(&current_frame, &target_frame) / full_distance).clamp(0.0, 1.0);

        self.direction = direction;
        self.from_rect = current_frame;
        self.to_rect = target_frame;
        self.animation_from_opacity = self.last_frame_opacity;
        self.animation_to_opacity = resolve_dock_window_transition_opacity(self.direction, 1.0);
        self.animation_duration_ms = ((ANIMATION_DURATION_MS as f64) * remaining_ratio).clamp(
            MINIMUM_REVERSE_DURATION_MS as f64,
            ANIMATION_DURATION_MS as f64,
        );
        self.restore_callback = restore_callback;
        self.animation_start_time_ms = monotonic_time_milliseconds();
        self.restore_cleanup_deadline_ms = 0.0;
        self.restore_visible_time_ms = 0.0;
        self.restore_fade_start_time_ms = 0.0;
        self.awaiting_restore_visibility = false;
        if !self.schedule_animation_wake() {
            self.complete_restore_after_render_failure();
            self.finish();
            return false;
        }
        true
    }

    /// Legacy `ResolveVisibleWindowRect`.
    fn resolve_visible_window_rect(&self, window: HWND, rect: &mut RECT) -> bool {
        if dwm_get_window_attribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (rect as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        ) && is_usable_rect(rect)
        {
            return true;
        }
        // SAFETY: plain window query.
        unsafe { GetWindowRect(window, rect) }.is_ok() && is_usable_rect(rect)
    }

    /// Legacy `ResolveRestoreWindowRect`.
    fn resolve_restore_window_rect(&self, window: HWND, rect: &mut RECT) -> bool {
        if let Some(cached) = self.last_visible_rects.get(&(window.0 as isize)) {
            if is_usable_rect(cached) {
                *rect = *cached;
                return true;
            }
        }

        let mut placement = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: plain window query with a correctly sized structure.
        if unsafe { GetWindowPlacement(window, &mut placement) }.is_err() {
            return false;
        }

        if should_restore_dock_window_maximized(placement.flags.0, placement.showCmd as i32) {
            let mut monitor_info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: plain monitor query.
            unsafe {
                let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
                if GetMonitorInfoW(monitor, &mut monitor_info).as_bool() {
                    *rect = monitor_info.rcWork;
                    return is_usable_rect(rect);
                }
            }
        }

        *rect = placement.rcNormalPosition;
        is_usable_rect(rect)
    }

    /// Legacy `CaptureSnapshot`.
    fn capture_snapshot(
        &self,
        window: HWND,
        source_rect: &RECT,
        snapshot: &mut CachedSnapshot,
    ) -> bool {
        // SAFETY: plain window queries.
        if window.is_invalid()
            || !unsafe { IsWindow(Some(window)) }.as_bool()
            || !is_usable_rect(source_rect)
        {
            return false;
        }

        let source_size = SIZE {
            cx: source_rect.right - source_rect.left,
            cy: source_rect.bottom - source_rect.top,
        };
        let pixel_size = constrain_dock_window_snapshot_size(
            source_size,
            DOCK_WINDOW_SNAPSHOT_MAX_WIDTH,
            DOCK_WINDOW_SNAPSHOT_MAX_HEIGHT,
        );
        if pixel_size.cx <= 0 || pixel_size.cy <= 0 {
            return false;
        }

        // SAFETY: GDI capture with explicit cleanup on every path.
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.0.is_null() {
                return false;
            }
            let snapshot_dc = CreateCompatibleDC(Some(screen_dc));
            if snapshot_dc.0.is_null() {
                let _ = ReleaseDC(None, screen_dc);
                return false;
            }

            let mut bitmap_info = BITMAPINFO::default();
            bitmap_info.bmiHeader.biSize = std::mem::size_of::<
                windows::Win32::Graphics::Gdi::BITMAPINFOHEADER,
            >() as u32;
            bitmap_info.bmiHeader.biWidth = pixel_size.cx;
            bitmap_info.bmiHeader.biHeight = -pixel_size.cy;
            bitmap_info.bmiHeader.biPlanes = 1;
            bitmap_info.bmiHeader.biBitCount = 32;
            bitmap_info.bmiHeader.biCompression = BI_RGB.0;
            let mut bitmap_bits: *mut c_void = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(
                Some(screen_dc),
                &bitmap_info,
                DIB_RGB_COLORS,
                &mut bitmap_bits,
                None,
                0,
            ) {
                Ok(bitmap) => bitmap,
                Err(_) => {
                    let _ = DeleteDC(snapshot_dc);
                    let _ = ReleaseDC(None, screen_dc);
                    return false;
                }
            };
            if bitmap.0.is_null() || bitmap_bits.is_null() {
                if !bitmap.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(bitmap.0));
                }
                let _ = DeleteDC(snapshot_dc);
                let _ = ReleaseDC(None, screen_dc);
                return false;
            }

            let previous_bitmap = SelectObject(snapshot_dc, HGDIOBJ(bitmap.0));
            SetStretchBltMode(snapshot_dc, HALFTONE);
            let _ = SetBrushOrgEx(snapshot_dc, 0, 0, None);
            let captured = StretchBlt(
                snapshot_dc,
                0,
                0,
                pixel_size.cx,
                pixel_size.cy,
                Some(screen_dc),
                source_rect.left,
                source_rect.top,
                source_size.cx,
                source_size.cy,
                ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
            )
            .as_bool();
            let _ = GdiFlush();

            if !previous_bitmap.0.is_null() {
                SelectObject(snapshot_dc, previous_bitmap);
            }
            if captured {
                let mut process_id = 0u32;
                GetWindowThreadProcessId(window, Some(&mut process_id));
                snapshot.process_id = process_id;
                snapshot.pixel_size = pixel_size;
                snapshot.source_rect = *source_rect;
                snapshot.captured_tick = GetTickCount64();
                snapshot.last_used_tick = snapshot.captured_tick;
                let pixel_count = pixel_size.cx as usize * pixel_size.cy as usize;
                let pixels = std::slice::from_raw_parts(bitmap_bits.cast::<u32>(), pixel_count);
                snapshot.pixels.clear();
                snapshot.pixels.extend_from_slice(pixels);
            }

            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(snapshot_dc);
            let _ = ReleaseDC(None, screen_dc);
            captured && !snapshot.pixels.is_empty()
        }
    }

    /// Legacy `PurgeSnapshotCache`.
    fn purge_snapshot_cache(&mut self) {
        let windows: Vec<isize> = self.snapshot_cache.keys().copied().collect();
        for key in windows {
            let window = HWND(key as *mut c_void);
            // SAFETY: plain window queries.
            let mut process_id = 0u32;
            let valid = unsafe { IsWindow(Some(window)) }.as_bool();
            if valid {
                unsafe {
                    GetWindowThreadProcessId(window, Some(&mut process_id));
                }
            }
            let entry_process_id = self
                .snapshot_cache
                .get(&key)
                .map_or(0, |entry| entry.process_id);
            if !valid || process_id == 0 || process_id != entry_process_id {
                self.last_visible_rects.remove(&key);
                self.snapshot_cache.remove(&key);
            }
        }
    }

    /// Legacy `PrepareSnapshot`.
    fn prepare_snapshot(
        &mut self,
        window: HWND,
        source_rect: &RECT,
        direction: DockWindowTransitionDirection,
        allow_fresh_minimize_snapshot: bool,
    ) -> bool {
        self.purge_snapshot_cache();
        let key = window.0 as isize;
        if direction == DockWindowTransitionDirection::Minimize {
            // SAFETY: plain tick counter query.
            let now = unsafe { GetTickCount64() };
            if allow_fresh_minimize_snapshot {
                if let Some(primed) = self.snapshot_cache.get_mut(&key) {
                    if !primed.pixels.is_empty()
                        && primed.source_rect == *source_rect
                        && now >= primed.captured_tick
                        && now - primed.captured_tick <= PRIMED_SNAPSHOT_LIFETIME_MS
                    {
                        primed.last_used_tick = now;
                        return true;
                    }
                }
            }

            let mut captured = CachedSnapshot::default();
            if !self.capture_snapshot(window, source_rect, &mut captured) {
                return false;
            }

            let captured_bytes = captured.pixels.len() as u64 * 4;
            let mut cached_bytes: u64 = self
                .snapshot_cache
                .iter()
                .filter(|(cached_window, _)| **cached_window != key)
                .map(|(_, entry)| entry.pixels.len() as u64 * 4)
                .sum();
            while !self.snapshot_cache.is_empty()
                && ((!self.snapshot_cache.contains_key(&key)
                    && self.snapshot_cache.len() >= MAXIMUM_CACHED_SNAPSHOTS)
                    || cached_bytes + captured_bytes > MAXIMUM_CACHED_SNAPSHOT_BYTES)
            {
                let oldest = self
                    .snapshot_cache
                    .iter()
                    .filter(|(cached_window, _)| **cached_window != key)
                    .min_by_key(|(_, entry)| entry.last_used_tick)
                    .map(|(cached_window, _)| *cached_window);
                let Some(oldest) = oldest else {
                    break;
                };
                if let Some(entry) = self.snapshot_cache.get(&oldest) {
                    cached_bytes = cached_bytes.saturating_sub(entry.pixels.len() as u64 * 4);
                }
                self.last_visible_rects.remove(&oldest);
                self.snapshot_cache.remove(&oldest);
            }
            self.snapshot_cache.insert(key, captured);
            return true;
        }

        match self.snapshot_cache.get_mut(&key) {
            Some(cached) if !cached.pixels.is_empty() => {
                // SAFETY: plain tick counter query.
                cached.last_used_tick = unsafe { GetTickCount64() };
                true
            }
            _ => false,
        }
    }
}

fn create_smooth_step_animation(
    device: &IDCompositionDesktopDevice,
    from: f32,
    to: f32,
    duration_milliseconds: f64,
) -> windows::core::Result<IDCompositionAnimation> {
    if duration_milliseconds <= 0.0 {
        return Err(windows::core::Error::from_hresult(
            windows::Win32::Foundation::E_INVALIDARG,
        ));
    }
    // SAFETY: plain composition animation construction.
    unsafe {
        let animation = device.CreateAnimation()?;
        let duration = duration_milliseconds / 1000.0;
        let delta = f64::from(to - from);
        animation.AddCubic(
            0.0,
            from,
            0.0,
            (3.0 * delta / (duration * duration)) as f32,
            (-2.0 * delta / (duration * duration * duration)) as f32,
        )?;
        animation.End(duration, to)?;
        Ok(animation)
    }
}

fn create_composition_snapshot(
    composition: &mut CompositionState,
    hwnd: HWND,
    snapshot: &CachedSnapshot,
) -> bool {
    composition.snapshot_active = false;
    composition.surface = None;
    composition.snapshot_size = SIZE::default();
    let Some(device) = composition.device.clone() else {
        return false;
    };
    if composition.d2d_device.is_none()
        || hwnd.is_invalid()
        || !unsafe { IsWindow(Some(hwnd)) }.as_bool()
        || snapshot.pixel_size.cx <= 0
        || snapshot.pixel_size.cy <= 0
        || snapshot.pixels.is_empty()
    {
        return false;
    }

    // SAFETY: DirectComposition visual setup. Any failure leaves the state
    // resettable and the caller falls back to a live DWM thumbnail.
    unsafe {
        if composition.target.is_none() {
            let Ok(target) = device.CreateTargetForHwnd(hwnd, true) else {
                return false;
            };
            let Ok(visual) = device.CreateVisual() else {
                return false;
            };
            let Ok(effect) = device.CreateEffectGroup() else {
                return false;
            };
            let Ok(scale_transform) = device.CreateScaleTransform() else {
                return false;
            };
            let Ok(clip) = device.CreateRectangleClip() else {
                return false;
            };
            let setup = (|| -> windows::core::Result<()> {
                visual.SetEffect(&effect)?;
                visual.SetClip(&clip)?;
                visual.SetTransform(&scale_transform)?;
                target.SetRoot(&visual)?;
                Ok(())
            })();
            if setup.is_err() {
                return false;
            }
            composition.target = Some(target);
            composition.visual = Some(visual);
            composition.effect = Some(effect);
            composition.scale_transform = Some(scale_transform);
            composition.clip = Some(clip);
        }
    }

    let width = snapshot.pixel_size.cx as u32;
    let height = snapshot.pixel_size.cy as u32;
    // SAFETY: surface creation and upload for the captured BGRA pixels.
    let surface = unsafe {
        let Ok(surface) = device.CreateSurface(
            width,
            height,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_ALPHA_MODE_PREMULTIPLIED,
        ) else {
            return false;
        };
        let mut update_offset = POINT::default();
        let Ok(context) = surface.BeginDraw::<ID2D1DeviceContext>(None, &mut update_offset) else {
            return false;
        };
        context.SetDpi(DOCK_WINDOW_SNAPSHOT_RENDER_DPI, DOCK_WINDOW_SNAPSHOT_RENDER_DPI);
        let draw_result = (|| -> windows::core::Result<()> {
            context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
            let transform = Matrix3x2::translation(
                update_offset.x as f32,
                update_offset.y as f32,
            );
            context.SetTransform(&transform);
            let clear_color = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            };
            context.Clear(Some(&clear_color));
            let properties = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: DOCK_WINDOW_SNAPSHOT_RENDER_DPI,
                dpiY: DOCK_WINDOW_SNAPSHOT_RENDER_DPI,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let bitmap = context.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(snapshot.pixels.as_ptr().cast()),
                width * 4,
                &properties,
            )?;
            let destination = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: width as f32,
                bottom: height as f32,
            };
            context.DrawBitmap(
                &bitmap,
                Some(&destination),
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
            Ok(())
        })();
        drop(context);
        if draw_result.is_err() || surface.EndDraw().is_err() {
            return false;
        }
        surface
    };

    let (Some(visual), Some(effect), Some(clip)) = (
        composition.visual.as_ref(),
        composition.effect.as_ref(),
        composition.clip.as_ref(),
    ) else {
        return false;
    };
    // SAFETY: wiring the uploaded surface into the composed visual.
    let configured = unsafe {
        (|| -> windows::core::Result<()> {
            visual.SetContent(&surface)?;
            effect.SetOpacity2(0.0)?;
            clip.SetLeft2(0.0)?;
            clip.SetTop2(0.0)?;
            clip.SetRight2(width as f32)?;
            clip.SetBottom2(height as f32)?;
            Ok(())
        })()
    };
    if configured.is_err() {
        return false;
    }
    composition.surface = Some(surface);
    composition.snapshot_size = snapshot.pixel_size;
    composition.snapshot_active = true;
    true
}
use windows::core::IUnknown;

impl DockWindowTransition {
    /// Legacy `StartCompositionTimeline`.
    fn start_composition_timeline(&mut self) -> bool {
        if !self.composition.snapshot_active
            || self.composition.device.is_none()
            || self.composition.visual.is_none()
            || self.composition.scale_transform.is_none()
            || self.composition.effect.is_none()
            || self.composition.clip.is_none()
            || self.composition.snapshot_size.cx <= 0
            || self.composition.snapshot_size.cy <= 0
            || self.animation_duration_ms <= 0.0
        {
            return false;
        }

        let width = |rect: &RECT| (rect.right - rect.left).max(1);
        let height = |rect: &RECT| (rect.bottom - rect.top).max(1);
        let snapshot_width = self.composition.snapshot_size.cx as f32;
        let snapshot_height = self.composition.snapshot_size.cy as f32;
        let from_scale_x = width(&self.from_rect) as f32 / snapshot_width;
        let from_scale_y = height(&self.from_rect) as f32 / snapshot_height;
        let to_scale_x = width(&self.to_rect) as f32 / snapshot_width;
        let to_scale_y = height(&self.to_rect) as f32 / snapshot_height;
        let from_radius_x = resolve_dock_window_transition_corner_radius(
            &self.from_rect,
            &self.dock_rect,
        ) as f32
            / from_scale_x;
        let from_radius_y = resolve_dock_window_transition_corner_radius(
            &self.from_rect,
            &self.dock_rect,
        ) as f32
            / from_scale_y;
        let to_radius_x =
            resolve_dock_window_transition_corner_radius(&self.to_rect, &self.dock_rect) as f32
                / to_scale_x;
        let to_radius_y =
            resolve_dock_window_transition_corner_radius(&self.to_rect, &self.dock_rect) as f32
                / to_scale_y;

        let (Some(device), Some(visual), Some(scale_transform), Some(effect), Some(clip)) = (
            self.composition.device.as_ref(),
            self.composition.visual.as_ref(),
            self.composition.scale_transform.as_ref(),
            self.composition.effect.as_ref(),
            self.composition.clip.as_ref(),
        ) else {
            return false;
        };
        // SAFETY: the required composition objects were validated above.
        let result = unsafe {
            (|| -> windows::core::Result<()> {
                let offset_x = create_smooth_step_animation(
                    device,
                    (self.from_rect.left - self.snapshot_host_rect.left) as f32,
                    (self.to_rect.left - self.snapshot_host_rect.left) as f32,
                    self.animation_duration_ms,
                )?;
                let offset_y = create_smooth_step_animation(
                    device,
                    (self.from_rect.top - self.snapshot_host_rect.top) as f32,
                    (self.to_rect.top - self.snapshot_host_rect.top) as f32,
                    self.animation_duration_ms,
                )?;
                let scale_x = create_smooth_step_animation(
                    device,
                    from_scale_x,
                    to_scale_x,
                    self.animation_duration_ms,
                )?;
                let scale_y = create_smooth_step_animation(
                    device,
                    from_scale_y,
                    to_scale_y,
                    self.animation_duration_ms,
                )?;
                let opacity = create_smooth_step_animation(
                    device,
                    f32::from(self.animation_from_opacity) / 255.0,
                    f32::from(self.animation_to_opacity) / 255.0,
                    self.animation_duration_ms,
                )?;
                let radius_x = create_smooth_step_animation(
                    device,
                    from_radius_x,
                    to_radius_x,
                    self.animation_duration_ms,
                )?;
                let radius_y = create_smooth_step_animation(
                    device,
                    from_radius_y,
                    to_radius_y,
                    self.animation_duration_ms,
                )?;
                visual.SetOffsetX(&offset_x)?;
                visual.SetOffsetY(&offset_y)?;
                scale_transform.SetScaleX(&scale_x)?;
                scale_transform.SetScaleY(&scale_y)?;
                effect.SetOpacity(&opacity)?;
                clip.SetTopLeftRadiusX(&radius_x)?;
                clip.SetTopLeftRadiusY(&radius_y)?;
                clip.SetTopRightRadiusX(&radius_x)?;
                clip.SetTopRightRadiusY(&radius_y)?;
                clip.SetBottomLeftRadiusX(&radius_x)?;
                clip.SetBottomLeftRadiusY(&radius_y)?;
                clip.SetBottomRightRadiusX(&radius_x)?;
                clip.SetBottomRightRadiusY(&radius_y)?;
                device.Commit()?;
                Ok(())
            })()
        };
        self.composition.timeline_active = result.is_ok();
        self.composition.timeline_active
    }

    /// Legacy `ScheduleAnimationWake`.
    fn schedule_animation_wake(&mut self) -> bool {
        if self.animation_scheduler.is_null() {
            return false;
        }
        let self_ptr = std::ptr::from_mut(self);
        // SAFETY: the scheduler lives on the same UI thread and outlives this
        // transition; callbacks dispatch through the stable transition address.
        unsafe {
            if self.animation_token != 0 {
                (*self.animation_scheduler).cancel(self.animation_token);
            }
            self.animation_token = 0;

            if self.surface == DockWindowTransitionSurface::Snapshot {
                if !self.start_composition_timeline() {
                    return false;
                }
                let delay = (self.animation_duration_ms.ceil() as u32).saturating_add(2);
                self.animation_token = (*self.animation_scheduler).schedule_once(
                    delay,
                    Some(Box::new(move |token| {
                        let transition = &mut *self_ptr;
                        if transition.animation_token != token {
                            return;
                        }
                        transition.animation_token = 0;
                        transition.composition.timeline_active = false;
                        let keep = transition.on_animation_frame(monotonic_time_milliseconds());
                        if keep
                            && transition.awaiting_restore_visibility
                            && !transition.animation_scheduler.is_null()
                        {
                            transition.animation_token = (*transition.animation_scheduler)
                                .start_animation(
                                    UiAnimationSurface::WindowTransition,
                                    Some(Box::new(move |now| {
                                        (&mut *self_ptr).on_animation_frame(now)
                                    })),
                                );
                        }
                    })),
                );
            } else {
                self.animation_token = (*self.animation_scheduler).start_animation(
                    UiAnimationSurface::WindowTransition,
                    Some(Box::new(move |now| {
                        (&mut *self_ptr).on_animation_frame(now)
                    })),
                );
            }
            self.animation_token != 0
        }
    }

    /// Legacy `ApplyFrame`.
    fn apply_frame(&mut self, progress: f64) -> bool {
        if self.hwnd.is_invalid() || self.surface == DockWindowTransitionSurface::None {
            return false;
        }

        let frame = interpolate_dock_window_transition_rect(&self.from_rect, &self.to_rect, progress);
        let width = (frame.right - frame.left).max(1);
        let height = (frame.bottom - frame.top).max(1);
        let eased = ease_dock_window_transition(progress);
        let frame_opacity = (f64::from(self.animation_from_opacity)
            + (f64::from(self.animation_to_opacity) - f64::from(self.animation_from_opacity))
                * eased)
            .round() as i32;
        let frame_opacity = frame_opacity.clamp(0, 255) as u8;
        let corner_radius =
            resolve_dock_window_transition_corner_radius(&frame, &self.dock_rect);
        let geometry_changed = !self.has_last_frame || frame != self.last_frame_rect;
        let opacity_changed = !self.has_last_frame || frame_opacity != self.last_frame_opacity;
        if !geometry_changed && !opacity_changed {
            return true;
        }

        if self.surface == DockWindowTransitionSurface::Snapshot {
            let (Some(device), Some(visual), Some(scale_transform), Some(effect), Some(clip)) = (
                self.composition.device.as_ref(),
                self.composition.visual.as_ref(),
                self.composition.scale_transform.as_ref(),
                self.composition.effect.as_ref(),
                self.composition.clip.as_ref(),
            ) else {
                return false;
            };
            if !self.composition.snapshot_active
                || self.composition.snapshot_size.cx <= 0
                || self.composition.snapshot_size.cy <= 0
            {
                return false;
            }

            let scale_x = width as f32 / self.composition.snapshot_size.cx as f32;
            let scale_y = height as f32 / self.composition.snapshot_size.cy as f32;
            // SAFETY: the composition visual chain is fully initialized.
            let result = unsafe {
                (|| -> windows::core::Result<()> {
                    if geometry_changed {
                        visual.SetOffsetX2(
                            (frame.left - self.snapshot_host_rect.left) as f32,
                        )?;
                        visual.SetOffsetY2(
                            (frame.top - self.snapshot_host_rect.top) as f32,
                        )?;
                        scale_transform.SetScaleX2(scale_x)?;
                        scale_transform.SetScaleY2(scale_y)?;
                        let radius_x = if scale_x > 0.0 {
                            corner_radius as f32 / scale_x
                        } else {
                            0.0
                        };
                        let radius_y = if scale_y > 0.0 {
                            corner_radius as f32 / scale_y
                        } else {
                            0.0
                        };
                        clip.SetTopLeftRadiusX2(radius_x)?;
                        clip.SetTopLeftRadiusY2(radius_y)?;
                        clip.SetTopRightRadiusX2(radius_x)?;
                        clip.SetTopRightRadiusY2(radius_y)?;
                        clip.SetBottomLeftRadiusX2(radius_x)?;
                        clip.SetBottomLeftRadiusY2(radius_y)?;
                        clip.SetBottomRightRadiusX2(radius_x)?;
                        clip.SetBottomRightRadiusY2(radius_y)?;
                    }
                    if opacity_changed {
                        effect.SetOpacity2(f32::from(frame_opacity) / 255.0)?;
                    }
                    device.Commit()?;
                    Ok(())
                })()
            };
            if result.is_err() {
                return false;
            }
        } else {
            if self.thumbnail == 0 {
                return false;
            }
            if geometry_changed {
                // SAFETY: plain window placement and region update.
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        frame.left,
                        frame.top,
                        width,
                        height,
                        SWP_NOACTIVATE
                            | SWP_NOOWNERZORDER
                            | SWP_NOZORDER
                            | SWP_NOSENDCHANGING
                            | SWP_NOCOPYBITS,
                    );
                    let local_frame = RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    };
                    let visible_region =
                        create_dock_window_transition_region(&local_frame, corner_radius);
                    if visible_region.0.is_null() {
                        return false;
                    }
                    if SetWindowRgn(self.hwnd, Some(visible_region), false) == 0 {
                        let _ = DeleteObject(HGDIOBJ(visible_region.0));
                        return false;
                    }
                }
            }
            let properties = DwmThumbnailProperties {
                dw_flags: DWM_TNP_RECTDESTINATION
                    | DWM_TNP_VISIBLE
                    | DWM_TNP_OPACITY
                    | DWM_TNP_SOURCECLIENTAREAONLY,
                rc_destination: RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                },
                rc_source: RECT::default(),
                opacity: frame_opacity,
                visible: BOOL::from(true),
                source_client_area_only: BOOL::from(false),
            };
            if !dwm_update_thumbnail_properties(self.thumbnail, &properties) {
                return false;
            }
        }

        self.last_frame_rect = frame;
        self.last_frame_opacity = frame_opacity;
        self.has_last_frame = true;
        true
    }

    /// Legacy `OnAnimationFrame`.
    fn on_animation_frame(&mut self, now_milliseconds: f64) -> bool {
        // SAFETY: plain window query.
        if self.source_window.is_invalid()
            || !unsafe { IsWindow(Some(self.source_window)) }.as_bool()
        {
            self.finish();
            return false;
        }

        let now = now_milliseconds;
        if self.awaiting_restore_visibility {
            if self.restore_fade_start_time_ms > 0.0 {
                let fade_progress = ((now - self.restore_fade_start_time_ms)
                    / RESTORE_SNAPSHOT_FADE_DURATION_MS as f64)
                    .min(1.0);
                if !self.apply_frame(fade_progress) {
                    // The real window is already restored and activated. If the
                    // retiring overlay fails to render, remove it immediately
                    // instead of invoking another restore command.
                    self.activate_restored_window_for_handoff();
                    self.finish();
                    return false;
                }
                if fade_progress < 1.0 {
                    return true;
                }

                // Ensure the transparent last frame reaches DWM before destroying
                // the topmost handoff surface. This prevents a one-frame exposure
                // of the previously maximized application underneath it.
                let composition_ready = self.composition.snapshot_active
                    && match &self.composition.device {
                        Some(device) => {
                            // SAFETY: plain composition synchronization.
                            unsafe { device.WaitForCommitCompletion() }.is_ok()
                        }
                        None => false,
                    };
                if !composition_ready {
                    dwm_flush();
                }
                self.activate_restored_window_for_handoff();
                self.finish();
                return false;
            }

            if self.restore_visible_time_ms > 0.0 {
                if now - self.restore_visible_time_ms < RESTORE_PRESENTATION_DELAY_MS as f64 {
                    return true;
                }

                // IsIconic clearing precedes the first composed frame of some
                // applications. Hold the opaque snapshot for one presentation,
                // then retire it without changing its final full-window geometry.
                self.activate_restored_window_for_handoff();
                dwm_flush();
                self.from_rect = self.window_rect;
                self.to_rect = self.window_rect;
                self.animation_from_opacity = self.last_frame_opacity;
                self.animation_to_opacity = 0;
                self.animation_start_time_ms = now;
                self.animation_duration_ms = RESTORE_SNAPSHOT_FADE_DURATION_MS as f64;
                self.restore_fade_start_time_ms = now;
                self.composition.timeline_active = false;
                return true;
            }

            // Failure check: the restore callback has run, but the window must
            // really leave the minimized state within the cleanup timeout. When
            // the target process hangs (for example it cannot handle SW_RESTORE)
            // IsIconic stays true; abort instead of waiting forever, otherwise
            // the overlay would remain at the window position and look stuck.
            // SAFETY: plain window query.
            if !unsafe { IsIconic(self.source_window) }.as_bool() {
                self.activate_restored_window_for_handoff();
                self.restore_visible_time_ms = now;
                return true;
            }
            if now >= self.restore_cleanup_deadline_ms {
                self.finish();
                return false;
            }
            return true;
        }

        let progress =
            ((now - self.animation_start_time_ms) / self.animation_duration_ms.max(1.0)).min(1.0);
        if !self.apply_frame(progress) {
            self.complete_restore_after_render_failure();
            self.finish();
            return false;
        }
        if progress < 1.0 {
            return true;
        }

        if self.direction == DockWindowTransitionDirection::Restore
            && self.restore_callback.is_some()
        {
            let source_window = self.source_window;
            if let Some(callback) = self.restore_callback.as_mut() {
                callback(
                    source_window,
                    DockWindowRestoreTransitionPhase::RequestRestore,
                );
            }
            self.awaiting_restore_visibility = true;
            self.restore_cleanup_deadline_ms = now + RESTORE_CLEANUP_TIMEOUT_MS as f64;
            return true;
        }
        self.finish();
        false
    }

    /// Legacy `CompleteRestoreAfterRenderFailure`.
    fn complete_restore_after_render_failure(&mut self) {
        if self.direction != DockWindowTransitionDirection::Restore
            || self.restore_callback.is_none()
            || self.source_window.is_invalid()
            || !unsafe { IsWindow(Some(self.source_window)) }.as_bool()
        {
            return;
        }
        let source_window = self.source_window;
        if let Some(mut callback) = self.restore_callback.take() {
            callback(
                source_window,
                DockWindowRestoreTransitionPhase::FallbackWithoutAnimation,
            );
        }
    }

    /// Legacy `ActivateRestoredWindowForHandoff`.
    fn activate_restored_window_for_handoff(&mut self) {
        // SAFETY: plain window queries.
        if self.restore_callback.is_none()
            || self.source_window.is_invalid()
            || !unsafe { IsWindow(Some(self.source_window)) }.as_bool()
            || unsafe { IsIconic(self.source_window) }.as_bool()
        {
            return;
        }
        let source_window = self.source_window;
        if let Some(callback) = self.restore_callback.as_mut() {
            callback(
                source_window,
                DockWindowRestoreTransitionPhase::ActivateRestored,
            );
        }
    }

    /// Legacy `SetNativeTransitionsDisabled`.
    fn set_native_transitions_disabled(&mut self, disabled: bool) {
        // SAFETY: plain window query.
        if self.source_window.is_invalid()
            || !unsafe { IsWindow(Some(self.source_window)) }.as_bool()
        {
            self.native_transitions_disabled = false;
            return;
        }
        let value = BOOL::from(disabled);
        let _ = dwm_set_window_attribute(
            self.source_window,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&value as *const BOOL).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
        self.native_transitions_disabled = disabled;
    }

    /// Legacy `UnregisterThumbnail`.
    fn unregister_thumbnail(&mut self) {
        if self.thumbnail != 0 {
            dwm_unregister_thumbnail(self.thumbnail);
        }
        self.thumbnail = 0;
    }

    /// Legacy `Finish`.
    fn finish(&mut self) {
        if !self.animation_scheduler.is_null() && self.animation_token != 0 {
            // SAFETY: the scheduler lives on the same UI thread.
            unsafe {
                (*self.animation_scheduler).cancel(self.animation_token);
            }
        }
        self.animation_token = 0;
        let transition_window = self.hwnd;
        if !transition_window.is_invalid() {
            // SAFETY: hiding our own overlay and clearing its region.
            unsafe {
                let _ = ShowWindow(transition_window, SW_HIDE);
                let _ = SetWindowRgn(transition_window, None, false);
            }
        }
        self.unregister_thumbnail();
        let had_composition_snapshot = self.composition.snapshot_active;
        if let Some(effect) = &self.composition.effect {
            // SAFETY: plain composition property update.
            unsafe {
                let _ = effect.SetOpacity2(0.0);
            }
        }
        if let Some(scale_transform) = &self.composition.scale_transform {
            // SAFETY: plain composition property update.
            unsafe {
                let _ = scale_transform.SetScaleX2(1.0);
                let _ = scale_transform.SetScaleY2(1.0);
            }
        }
        if let Some(visual) = &self.composition.visual {
            // SAFETY: clearing the composed content.
            unsafe {
                let no_content: Option<&IUnknown> = None;
                let _ = visual.SetContent(no_content);
            }
        }
        self.composition.surface = None;
        self.composition.snapshot_size = SIZE::default();
        if had_composition_snapshot {
            if let Some(device) = &self.composition.device {
                // SAFETY: plain composition synchronization.
                unsafe {
                    if device.WaitForCommitCompletion().is_err() {
                        dwm_flush();
                    }
                }
            }
        }
        self.composition.snapshot_active = false;
        self.composition.timeline_active = false;
        if self.native_transitions_disabled {
            // Keep native transitions disabled until DWM has committed the real
            // minimized/restored state. Re-enabling too early lets the system
            // animation trail the snapshot as a dark second window.
            if had_composition_snapshot {
                if let Some(device) = &self.composition.device {
                    // SAFETY: plain composition synchronization.
                    unsafe {
                        if device.WaitForCommitCompletion().is_err() {
                            dwm_flush();
                        }
                    }
                }
            }
            self.set_native_transitions_disabled(false);
        }
        self.source_window = HWND::default();
        self.surface = DockWindowTransitionSurface::None;
        self.from_rect = RECT::default();
        self.to_rect = RECT::default();
        self.window_rect = RECT::default();
        self.dock_rect = RECT::default();
        self.snapshot_host_rect = RECT::default();
        self.last_frame_rect = RECT::default();
        self.last_frame_opacity = 0;
        self.has_last_frame = false;
        self.animation_start_time_ms = 0.0;
        self.animation_duration_ms = ANIMATION_DURATION_MS as f64;
        self.restore_cleanup_deadline_ms = 0.0;
        self.restore_visible_time_ms = 0.0;
        self.restore_fade_start_time_ms = 0.0;
        self.animation_from_opacity = 255;
        self.animation_to_opacity = 0;
        self.awaiting_restore_visibility = false;
        self.restore_callback = None;
    }

    /// Legacy `Cancel`.
    pub fn cancel(&mut self) {
        self.finish();
    }

    /// Legacy `IsActive`.
    #[must_use]
    pub fn is_active(&self) -> bool {
        !self.source_window.is_invalid() && self.surface != DockWindowTransitionSurface::None
    }

    /// Legacy `IsActiveFor`.
    #[must_use]
    pub fn is_active_for(&self, window: HWND) -> bool {
        // SAFETY: plain window queries.
        if !self.is_active()
            || window.is_invalid()
            || !unsafe { IsWindow(Some(window)) }.as_bool()
        {
            return false;
        }
        // SAFETY: plain window query.
        let root = unsafe { GetAncestor(window, GA_ROOT) };
        let root = if root.is_invalid() { window } else { root };
        self.source_window == root
    }

    /// Legacy `GetDirection`.
    #[must_use]
    pub fn direction(&self) -> DockWindowTransitionDirection {
        self.direction
    }

    /// Current transition surface, for tests and diagnostics.
    #[must_use]
    pub fn surface(&self) -> DockWindowTransitionSurface {
        self.surface
    }

    /// Overlay window handle, for tests and diagnostics.
    #[must_use]
    pub fn window(&self) -> HWND {
        self.hwnd
    }
}
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the window stores the owning transition in GWLP_USERDATA.
    let mut self_ptr =
        GetWindowLongPtrW(window, GWLP_USERDATA) as *mut DockWindowTransition;
    if message == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            self_ptr = (*create).lpCreateParams.cast::<DockWindowTransition>();
            SetWindowLongPtrW(window, GWLP_USERDATA, self_ptr as isize);
        }
    }

    match message {
        WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            // SAFETY: standard paint acknowledgement.
            unsafe {
                let mut paint = PAINTSTRUCT::default();
                let _ = BeginPaint(window, &mut paint);
                let _ = EndPaint(window, &paint);
            }
            return LRESULT(0);
        }
        WM_DESTROY if !self_ptr.is_null() => {
            // SAFETY: the transition outlives the overlay window.
            unsafe {
                (*self_ptr).hwnd = HWND::default();
            }
        }
        _ => {}
    }
    // SAFETY: standard message dispatch.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_is_smoothstep_and_clamped() {
        assert_eq!(ease_dock_window_transition(0.0), 0.0);
        assert_eq!(ease_dock_window_transition(0.5), 0.5);
        assert_eq!(ease_dock_window_transition(1.0), 1.0);
        assert_eq!(ease_dock_window_transition(-1.0), 0.0);
        assert_eq!(ease_dock_window_transition(2.0), 1.0);
    }

    #[test]
    fn opacity_polarity_matches_direction() {
        assert_eq!(
            resolve_dock_window_transition_opacity(DockWindowTransitionDirection::Minimize, 0.0),
            255
        );
        assert_eq!(
            resolve_dock_window_transition_opacity(DockWindowTransitionDirection::Minimize, 1.0),
            0
        );
        assert_eq!(
            resolve_dock_window_transition_opacity(DockWindowTransitionDirection::Restore, 0.0),
            0
        );
        assert_eq!(
            resolve_dock_window_transition_opacity(DockWindowTransitionDirection::Restore, 1.0),
            255
        );
    }

    #[test]
    fn corner_radius_follows_dock_short_side() {
        let frame = RECT {
            left: 0,
            top: 0,
            right: 800,
            bottom: 600,
        };
        let dock = RECT {
            left: 0,
            top: 0,
            right: 48,
            bottom: 48,
        };
        assert_eq!(resolve_dock_window_transition_corner_radius(&frame, &dock), 9);
        let tiny = RECT {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        };
        assert_eq!(resolve_dock_window_transition_corner_radius(&frame, &tiny), 0);
        let other_frame = RECT {
            left: 0,
            top: 0,
            right: 10,
            bottom: 10,
        };
        assert_eq!(
            resolve_dock_window_transition_corner_radius(&other_frame, &dock),
            5
        );
    }

    #[test]
    fn interpolated_rect_moves_between_endpoints() {
        let from = RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let to = RECT {
            left: 100,
            top: 100,
            right: 200,
            bottom: 200,
        };
        assert_eq!(interpolate_dock_window_transition_rect(&from, &to, 0.0), from);
        assert_eq!(interpolate_dock_window_transition_rect(&from, &to, 1.0), to);
        assert_eq!(
            interpolate_dock_window_transition_rect(&from, &to, 0.5),
            RECT {
                left: 50,
                top: 50,
                right: 150,
                bottom: 150,
            }
        );

        let degenerate = interpolate_dock_window_transition_rect(&from, &from, 0.5);
        assert!(degenerate.right > degenerate.left);
        assert!(degenerate.bottom > degenerate.top);
    }

    #[test]
    fn snapshot_host_rect_covers_both_ends() {
        let from = RECT {
            left: 10,
            top: 20,
            right: 110,
            bottom: 80,
        };
        let to = RECT {
            left: 4,
            top: 40,
            right: 60,
            bottom: 120,
        };
        assert_eq!(
            resolve_dock_window_snapshot_host_rect(&from, &to),
            RECT {
                left: 4,
                top: 20,
                right: 110,
                bottom: 120,
            }
        );
    }

    #[test]
    fn snapshot_size_is_bounded_by_maximum() {
        assert_eq!(
            constrain_dock_window_snapshot_size(
                SIZE { cx: 800, cy: 600 },
                DOCK_WINDOW_SNAPSHOT_MAX_WIDTH,
                DOCK_WINDOW_SNAPSHOT_MAX_HEIGHT,
            ),
            SIZE { cx: 800, cy: 600 }
        );
        assert_eq!(
            constrain_dock_window_snapshot_size(
                SIZE { cx: 8192, cy: 4096 },
                DOCK_WINDOW_SNAPSHOT_MAX_WIDTH,
                DOCK_WINDOW_SNAPSHOT_MAX_HEIGHT,
            ),
            SIZE { cx: 4096, cy: 2048 }
        );
        assert_eq!(
            constrain_dock_window_snapshot_size(
                SIZE { cx: 0, cy: 100 },
                DOCK_WINDOW_SNAPSHOT_MAX_WIDTH,
                DOCK_WINDOW_SNAPSHOT_MAX_HEIGHT,
            ),
            SIZE { cx: 0, cy: 0 }
        );
    }

    #[test]
    fn start_action_prefers_continue_and_reverse() {
        use DockWindowTransitionStartAction as Action;
        assert_eq!(
            resolve_dock_window_transition_start_action(false, true, true, false),
            Action::StartNew
        );
        assert_eq!(
            resolve_dock_window_transition_start_action(true, false, true, false),
            Action::StartNew
        );
        assert_eq!(
            resolve_dock_window_transition_start_action(true, true, true, false),
            Action::ContinueActive
        );
        assert_eq!(
            resolve_dock_window_transition_start_action(true, true, false, false),
            Action::ReverseActive
        );
        assert_eq!(
            resolve_dock_window_transition_start_action(true, true, false, true),
            Action::InterruptRestoreHandoff
        );
    }

    #[test]
    fn only_minimize_needs_a_composition_barrier() {
        assert!(requires_dock_window_transition_composition_barrier(
            DockWindowTransitionDirection::Minimize
        ));
        assert!(!requires_dock_window_transition_composition_barrier(
            DockWindowTransitionDirection::Restore
        ));
    }

    #[test]
    fn surface_prefers_snapshot_except_in_live_only_mode() {
        use DockWindowTransitionCapturePolicy as Policy;
        use DockWindowTransitionSurface as Surface;
        assert_eq!(
            resolve_dock_window_transition_surface(true, true, Policy::SnapshotPreferred),
            Surface::Snapshot
        );
        assert_eq!(
            resolve_dock_window_transition_surface(false, true, Policy::SnapshotPreferred),
            Surface::LiveThumbnail
        );
        assert_eq!(
            resolve_dock_window_transition_surface(false, false, Policy::SnapshotPreferred),
            Surface::None
        );
        assert_eq!(
            resolve_dock_window_transition_surface(true, true, Policy::LiveThumbnailOnly),
            Surface::LiveThumbnail
        );
        assert_eq!(
            resolve_dock_window_transition_surface(true, false, Policy::LiveThumbnailOnly),
            Surface::None
        );
    }

    #[test]
    fn fresh_transition_is_inactive() {
        let transition = DockWindowTransition::new();
        assert!(!transition.is_active());
        assert!(!transition.is_active_for(HWND::default()));
        assert_eq!(
            transition.direction(),
            DockWindowTransitionDirection::Minimize
        );
        assert_eq!(transition.surface(), DockWindowTransitionSurface::None);
        assert!(transition.window().is_invalid());
    }

    #[test]
    fn snapshot_constants_match_legacy() {
        assert_eq!(DOCK_WINDOW_SNAPSHOT_MAX_WIDTH, 4096);
        assert_eq!(DOCK_WINDOW_SNAPSHOT_MAX_HEIGHT, 4096);
        assert_eq!(DOCK_WINDOW_SNAPSHOT_RENDER_DPI, 96.0);
        const { assert!(DOCK_WINDOW_SNAPSHOT_USES_COMPOSITION) };
    }
}
