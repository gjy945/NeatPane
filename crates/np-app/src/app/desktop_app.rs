//! Port of the legacy `src/app/app.h` declarations and the `DesktopApp`
//! composition root.
//!
//! The C++ class declares every subsystem inline. The Rust port keeps the same
//! member grouping and adds implementation files as their legacy translation
//! units are translated, so each `app_*.rs` file can be checked against the
//! matching `app_*.cpp`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1BitmapBrush1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionDesktopDevice, IDCompositionEffectGroup, IDCompositionScaleTransform,
    IDCompositionSurface, IDCompositionTarget, IDCompositionVisual2,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::Shell::IAppVisibility;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetCursorPos, GetWindowLongPtrW, PostQuitMessage, SetWindowLongPtrW,
    GWLP_USERDATA, HTCLIENT, WM_CREATE, WM_DESTROY, WM_NCCREATE, WM_PAINT, WM_SIZE, WM_TIMER,
};

use crate::app::tray_icon_controller::TrayIconController;
use crate::category_settings::CategorySettings;
use crate::dock_settings::DockSettings;
use crate::dock_window_rules::DockClickAction;
use crate::everything_search::{EverythingSearchClient, EverythingSearchResult};
use crate::general_settings::GeneralSettings;
use crate::settings_window::SettingsWindow;
use crate::types::{DesktopItem, DesktopWidget, GridPage, Pidl};
use crate::ui_animation_scheduler::UiAnimationScheduler;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};
use crate::widget_engine::WidgetEngine;

/// Decodes the signed client coordinates of a mouse message.
fn client_point_from_lparam(lparam: isize) -> POINT {
    let x = (lparam as u32 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam as u32 >> 16) & 0xFFFF) as u16 as i16 as i32;
    POINT { x, y }
}

/// Legacy `WidgetAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WidgetAction {
    /// No widget gesture.
    #[default]
    None,
    /// Mouse is down on a move handle; the gesture starts after the threshold.
    PendingMove,
    /// Mouse is down on a resize handle; the gesture starts after the threshold.
    PendingResize,
    /// Moving a widget.
    Move,
    /// Resizing a widget.
    Resize,
}

/// Legacy `IconLoadPhase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconLoadPhase {
    #[default]
    Phase1,
    Phase2,
}

/// Legacy `DockWindowVisualState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockWindowVisualState {
    #[default]
    Closed,
    Running,
    Foreground,
    Minimized,
}

/// Deferred action run once the floating Dock finished closing.
pub type FloatingDockPostCloseAction = Box<dyn FnMut(&mut DesktopApp)>;

/// Legacy `FloatingDockCloseFocusPolicy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FloatingDockCloseFocusPolicy {
    #[default]
    RestorePrevious,
    PreserveCurrent,
}

/// Legacy `DockAppIdentityKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockAppIdentityKind {
    #[default]
    None,
    Executable,
    Applications,
    Steam,
}

/// Legacy `DockAppIdentity`.
#[derive(Debug, Clone, Default)]
pub struct DockAppIdentity {
    pub kind: DockAppIdentityKind,
    pub source_parsing_name: String,
    pub executable_path: String,
    pub app_user_model_id: String,
    pub steam_app_id: String,
    pub steam_install_directory: String,
}

/// Legacy `DockWindowPreviewTarget`.
#[derive(Debug, Clone, Default)]
pub struct DockWindowPreviewTarget {
    pub identity: DockAppIdentity,
    pub identity_key: String,
    pub target_token: String,
    pub anchor_screen: RECT,
    pub floating_layer: bool,
}

/// Legacy `DockWindowInfo`.
#[derive(Debug, Clone, Copy, Default)]
pub struct DockWindowInfo {
    pub window: HWND,
    pub minimized: bool,
    pub running: bool,
    pub foreground: bool,
}

/// Legacy `DockRunningAppInfo`.
#[derive(Debug, Clone, Default)]
pub struct DockRunningAppInfo {
    pub identity_key: String,
    pub title: String,
    pub executable_path: String,
    pub app_user_model_id: String,
    pub window: HWND,
    pub icon_bitmap: Option<windows::Win32::Graphics::Gdi::HBITMAP>,
    pub icon_bitmap_size: SIZE,
    pub minimized: bool,
    pub foreground: bool,
    pub selected: bool,
}

/// Legacy `IconLoadResult`.
#[derive(Debug, Default)]
pub struct IconLoadResult {
    pub serial: u64,
    pub request_key: String,
    pub layout_key: String,
    pub widget_id: String,
    pub bitmap: Option<windows::Win32::Graphics::Gdi::HBITMAP>,
    pub bitmap_size: SIZE,
    pub shortcut_arrow: bool,
    pub is_shortcut: bool,
    pub is_application_shortcut: bool,
    pub phase: IconLoadPhase,
    pub is_desktop_item: bool,
    pub folder_path: String,
}

/// One asynchronous icon request (`DesktopApp::IconLoadTask`).
pub struct IconLoadTask {
    pub serial: u64,
    pub request_key: String,
    pub layout_key: String,
    pub widget_id: String,
    pub absolute_pidl: SendPidl,
    pub sys_icon_index: i32,
    pub parsing_name: String,
    pub is_desktop_item: bool,
    pub folder_path: String,
    pub phase: IconLoadPhase,
}

/// Owns a shell PIDL allocation shared with the icon-loader thread.
pub struct SendPidl(pub usize);

impl SendPidl {
    #[must_use]
    pub fn empty() -> Self {
        Self(0)
    }

    #[must_use]
    pub fn from_pidl(pidl: crate::types::PidlAbsolute) -> Self {
        Self(pidl as usize)
    }

    #[must_use]
    pub fn get(&self) -> crate::types::PidlAbsolute {
        self.0 as crate::types::PidlAbsolute
    }
}

impl Drop for SendPidl {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: the allocation is owned by this wrapper.
            unsafe {
                windows::Win32::UI::Shell::ILFree(Some(
                    self.0 as *const windows::Win32::UI::Shell::Common::ITEMIDLIST,
                ));
            }
        }
    }
}

/// Shared state of the asynchronous icon loader.
#[derive(Default)]
pub struct IconLoaderInner {
    pub running: bool,
    pub hwnd: usize,
    pub queue: VecDeque<IconLoadTask>,
    pub pending_keys: HashSet<String>,
}

/// Icon-loader queue and wake-up signal.
pub type IconLoaderShared = Arc<(Mutex<IconLoaderInner>, Condvar)>;

/// Legacy `UiCompositionAnimationOverlay`.
#[derive(Default)]
pub struct UiCompositionAnimationOverlay {
    pub visual: Option<IDCompositionVisual2>,
    pub effect: Option<IDCompositionEffectGroup>,
    pub scale_transform: Option<IDCompositionScaleTransform>,
    pub surface: Option<IDCompositionSurface>,
    pub bounds: RECT,
    pub active: bool,
}

/// Legacy `DockWindowActivationObservation`.
#[derive(Debug, Clone, Copy, Default)]
pub struct DockWindowActivationObservation {
    pub awaiting_restore: bool,
    pub activation_retry_deadline: u64,
}

/// Legacy `DesktopApp::DockWindowActivationOutcome`.
#[derive(Debug, Clone, Copy, Default)]
pub struct DockWindowActivationOutcome {
    pub restored: bool,
    pub synchronous_activation_safe: bool,
    pub foreground: bool,
}

/// Legacy `DockLaunchBounceState`.
#[derive(Debug, Clone, Copy, Default)]
pub struct DockLaunchBounceState {
    pub start_time_ms: f64,
    pub stop_requested: bool,
    pub observed_foreground: HWND,
}

/// Legacy `SystemTaskbarWindowObservation`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemTaskbarWindowObservation {
    pub monitor: isize,
    pub maximized: bool,
}

/// Legacy `SystemTaskbarMonitorWindowState`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemTaskbarMonitorWindowState {
    pub visible: bool,
    pub maximized: bool,
}

/// Legacy `DesktopApp::MenuIconEntry`.
#[derive(Debug, Clone, Default)]
pub struct MenuIconEntry {
    pub menu: isize,
    pub position: u32,
    pub glyph: String,
    pub font_awesome: bool,
    pub quick_action: bool,
    pub inline_action: bool,
    pub inline_group: u32,
    pub compact_inline_action: bool,
    pub horizontal_scroll_action: bool,
    pub text_input: bool,
    pub input_text: String,
    pub quick_icon: crate::menu_quick_icon::MenuQuickIcon,
}

/// The application composition root.
///
/// The struct is boxed before `run` so the shell model vectors keep stable
/// addresses for the raw pointers the core containers receive.
pub struct DesktopApp {
    pub(crate) instance: HINSTANCE,
    pub(crate) self_ptr: Cell<*mut DesktopApp>,
    pub(crate) scheduler: UiAnimationScheduler,
    pub(crate) island: crate::island::IslandHost,

    // ── Window ──────────────────────────────────────────────
    pub(crate) hwnd: HWND,
    pub(crate) control_hwnd: HWND,
    pub(crate) input_hwnd: HWND,
    pub(crate) hint_hwnd: HWND,
    pub(crate) hint_text_cache: String,
    pub(crate) virtual_left: i32,
    pub(crate) virtual_top: i32,
    pub(crate) virtual_width: i32,
    pub(crate) virtual_height: i32,
    pub(crate) desktop_windows: crate::types::DesktopWindows,
    pub(crate) desktop_host_explorer_process_id: u32,
    pub(crate) explorer_desktop_recreate_pending: bool,
    pub(crate) custom_desktop_visible: bool,
    pub(crate) startup_initialization_complete: bool,
    pub(crate) exit_requested: bool,
    pub(crate) show_settings_pending: bool,
    pub(crate) taskbar_restart_message: u32,
    pub(crate) system_taskbar_task_view_state_message: u32,

    // ── Graphics ────────────────────────────────────────────
    pub(crate) d3d_device: Option<ID3D11Device>,
    pub(crate) d3d_immediate_context: Option<ID3D11DeviceContext>,
    pub(crate) d2d_factory: Option<ID2D1Factory1>,
    pub(crate) d2d_device: Option<ID2D1Device>,
    pub(crate) d2d_context: Option<ID2D1DeviceContext>,
    pub(crate) brush_cache: RefCell<HashMap<u64, ID2D1SolidColorBrush>>,
    pub(crate) brush_cache_context: Cell<usize>,
    /// Cached uppercased desktop item lookup tables; invalidated on item reload.
    pub(crate) item_lookup_cache:
        RefCell<Option<crate::app::app_desktop_reload::DesktopItemLookupCache>>,
    /// Cached resolved personalization; invalidated when the settings host saves.
    pub(crate) resolved_personalization_cache:
        RefCell<Option<crate::personalization::PersonalizationSettings>>,
    /// Per-widget resolved personalization (global merged with `WidgetStyle`).
    pub(crate) widget_personalization_cache:
        RefCell<HashMap<String, crate::personalization::PersonalizationSettings>>,
    /// Widget id whose per-widget style is currently being rendered.
    pub(crate) active_style_widget: RefCell<Option<String>>,
    pub(crate) acrylic_noise_brush_cache: RefCell<HashMap<usize, ID2D1BitmapBrush1>>,
    pub(crate) rendering_floating_dock: bool,
    pub(crate) floating_dock_source_rect: RECT,
    pub(crate) dcomp_device: Option<IDCompositionDesktopDevice>,
    pub(crate) dcomp_target: Option<IDCompositionTarget>,
    pub(crate) dcomp_visual: Option<IDCompositionVisual2>,
    pub(crate) dcomp_surface: Option<IDCompositionSurface>,
    pub(crate) composition_commit_pending: bool,
    pub(crate) composition_width: u32,
    pub(crate) composition_height: u32,
    pub(crate) composition_render_recovery_pending: bool,
    pub(crate) floating_dock_composition_paint_in_progress: bool,
    pub(crate) composition_paint_in_progress: bool,
    pub(crate) dwrite_factory: Option<IDWriteFactory>,
    pub(crate) item_text_format: Option<IDWriteTextFormat>,
    pub(crate) list_item_text_format: Option<IDWriteTextFormat>,
    pub(crate) nav_tab_text_format: Option<IDWriteTextFormat>,
    pub(crate) file_category_tab_text_format: Option<IDWriteTextFormat>,
    pub(crate) fa_text_format: Option<IDWriteTextFormat>,
    pub(crate) fluent_icon_text_format: Option<IDWriteTextFormat>,
    pub(crate) fa_font_handle: HANDLE,
    pub(crate) fluent_icon_font_handle: HANDLE,
    pub(crate) item_font_size: f32,
    pub(crate) item_font_weight: i32,

    // ── Settings ────────────────────────────────────────────
    pub(crate) general_settings: GeneralSettings,
    pub(crate) dock_settings: DockSettings,
    pub(crate) dock_settings_layout_commit_pending: bool,
    pub(crate) category_settings: CategorySettings,
    pub(crate) system_taskbar_original_auto_hide: bool,
    pub(crate) system_taskbar_original_edge_top: bool,
    pub(crate) settings_window: Option<Box<SettingsWindow>>,
    pub(crate) widget_engine: Option<Box<WidgetEngine>>,

    // ── Shell / model ───────────────────────────────────────
    pub(crate) shell_file_operation_worker:
        crate::shell_file_operation_worker::ShellFileOperationWorker,
    pub(crate) shell_file_operation_in_flight: u32,
    pub(crate) shell_popup_menu_layer_depth: i32,
    pub(crate) menu_dpi: u32,
    pub(crate) menu_appearance_style: i32,
    pub(crate) menu_light_theme: bool,
    pub(crate) active_context_menu2: Option<windows::Win32::UI::Shell::IContextMenu2>,
    pub(crate) active_context_menu3: Option<windows::Win32::UI::Shell::IContextMenu3>,
    pub(crate) desktop_folder: Option<windows::Win32::UI::Shell::IShellFolder>,
    pub(crate) desktop_pidl: Pidl,
    pub(crate) recycle_bin_pidl: Pidl,
    pub(crate) shell_change_registration_id: u32,
    pub(crate) recycle_bin_poll_state:
        std::sync::Arc<crate::app::app_desktop_reload::RecycleBinPollState>,
    pub(crate) recycle_bin_poll_interval_ms: u32,
    pub(crate) recycle_bin_watcher_active: bool,
    pub(crate) recycle_bin_watcher_stop_event: HANDLE,
    pub(crate) recycle_bin_watcher_thread: Option<std::thread::JoinHandle<()>>,
    pub(crate) reloading: bool,
    pub(crate) shell_change_deferred: bool,
    pub(crate) items: Vec<DesktopItem>,
    pub(crate) grid_pages: Vec<GridPage>,
    pub(crate) widgets: Vec<DesktopWidget>,
    pub(crate) dock_entries: Vec<crate::types::DockEntry>,
    pub(crate) layout_records: HashMap<String, crate::types::LayoutRecord>,
    pub(crate) settings_icon_visibility: HashMap<String, bool>,
    pub(crate) saved_page_columns: HashMap<String, i32>,
    pub(crate) saved_page_rows: HashMap<String, i32>,
    pub(crate) saved_page_ids: Vec<String>,
    pub(crate) nav_tab_order: Vec<String>,
    pub(crate) layout_work_area: RECT,
    pub(crate) icon_spacing_scale: f32,
    pub(crate) component_spacing_scale: f32,
    pub(crate) shortcut_arrow_mode: i32,
    pub(crate) icon_beautify_enabled: bool,
    pub(crate) icon_beautify_mode: i32,
    pub(crate) icon_beautify_bg_opacity: f32,
    pub(crate) icon_beautify_gradient_enabled: bool,
    pub(crate) icon_beautify_gradient_direction: i32,
    pub(crate) icon_beautify_bg_start_r: f32,
    pub(crate) icon_beautify_bg_start_g: f32,
    pub(crate) icon_beautify_bg_start_b: f32,
    pub(crate) icon_beautify_bg_end_r: f32,
    pub(crate) icon_beautify_bg_end_g: f32,
    pub(crate) icon_beautify_bg_end_b: f32,
    pub(crate) first_page_monitor_id: String,
    pub(crate) last_page_monitor_id: String,
    pub(crate) legacy_widget_layout_migration_pending: bool,
    pub(crate) icon_loader: IconLoaderShared,
    pub(crate) icon_loader_thread: Option<std::thread::JoinHandle<()>>,
    pub(crate) icon_load_serial: u64,
    pub(crate) d2d_icon_cache:
        RefCell<HashMap<usize, windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>>,
    pub(crate) item_text_layout_cache:
        RefCell<HashMap<String, windows::Win32::Graphics::DirectWrite::IDWriteTextLayout>>,
    /// Temporary override for item title visibility while drawing surfaces
    /// that always show names, such as the expanded collection popup.
    pub(crate) item_titles_override: std::cell::Cell<Option<bool>>,
    pub(crate) placeholder_icon_cache:
        RefCell<HashMap<u64, windows::Win32::Graphics::Direct2D::ID2D1Bitmap>>,
    pub(crate) shortcut_arrow_bitmap:
        RefCell<Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap>>,
    pub(crate) privacy_folder_icon_bitmap:
        RefCell<Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>>,
    pub(crate) privacy_file_icon_bitmap:
        RefCell<Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>>,
    pub(crate) display_topology_signature: String,
    pub(crate) display_topology_window_sync_pending: bool,
    pub(crate) updating_display_topology: bool,
    pub(crate) mouse_down: bool,
    pub(crate) last_mouse_point: POINT,
    pub(crate) drag_session: crate::core::drag_session::DragSession,
    pub(crate) drag_drop_controller: crate::app::drag_drop_controller::DragDropController,
    pub(crate) widget_drop_feedback:
        RefCell<crate::widgets::widget_drop_feedback::WidgetDropFeedbackState>,
    pub(crate) pending_widget_drop_settle:
        Option<crate::widgets::widget_drop_feedback::WidgetDropSettleSeed>,
    pub(crate) widget_drop_feedback_frame_token: crate::ui_animation_scheduler::UiScheduleToken,
    pub(crate) ole_drop_target: Option<windows::Win32::System::Ole::IDropTarget>,
    pub(crate) drop_target_registered: bool,
    pub(crate) desktop_pointer_present_pending: bool,
    pub(crate) pointer_recovery_frame_token: crate::ui_animation_scheduler::UiScheduleToken,
    pub(crate) dock_bounce_animation_frame_token: crate::ui_animation_scheduler::UiScheduleToken,
    pub(crate) cached_drop_preview: RefCell<crate::app::app_drop_render::DropPreviewCache>,
    pub(crate) drag_render_cache: crate::app::drag_render_cache::DragRenderCache,
    pub(crate) pending_landing_cache: crate::core::drop_model::PendingLandingCache,
    pub(crate) external_drag_file_count: usize,
    pub(crate) drag_group_origin_x: i32,
    pub(crate) drag_group_origin_y: i32,
    pub(crate) collected_keys_cache: HashSet<String>,
    pub(crate) containers: Vec<Box<dyn crate::core::container::Container>>,
    pub(crate) items_oo: Vec<Box<dyn crate::core::item::Item>>,
    #[allow(clippy::vec_box)]
    pub(crate) widget_instances: Vec<Box<crate::widgets::widget_base::WidgetInstance>>,
    pub(crate) widget_container_ptrs: Vec<crate::core::container::ContainerPtr>,
    pub(crate) desktop_grid_ptr: crate::core::container::ContainerPtr,
    pub(crate) container_widget_data: HashMap<usize, *mut DesktopWidget>,
    pub(crate) dock_container_ptrs: Vec<crate::core::container::ContainerPtr>,
    pub(crate) dock_folder_target_cache:
        RefCell<HashMap<String, crate::item_location::FolderTarget>>,
    pub(crate) dock_usage_stats: HashMap<String, crate::types::DockUsageRecord>,
    pub(crate) dock_app_identity_cache: HashMap<String, DockAppIdentity>,
    pub(crate) dock_running_windows: HashMap<String, DockWindowInfo>,
    pub(crate) dock_unpinned_running_apps: Vec<DockRunningAppInfo>,
    pub(crate) dock_folder_icon_index_cache: RefCell<HashMap<String, i32>>,
    pub(crate) dock_pending_close_windows: HashMap<isize, u64>,
    pub(crate) dock_window_activation_observations: HashMap<isize, DockWindowActivationObservation>,
    pub(crate) dock_window_activation_observation_token:
        crate::ui_animation_scheduler::UiScheduleToken,
    pub(crate) dock_launch_bounces: HashMap<String, DockLaunchBounceState>,
    pub(crate) dock_window_preview: Option<crate::dock_window_preview::DockWindowPreview>,
    pub(crate) dock_window_preview_hover: crate::dock_window_preview::DockPreviewHoverController,
    pub(crate) dock_window_preview_key: String,
    pub(crate) dock_window_preview_anchor_screen: RECT,
    pub(crate) dock_window_transition:
        Option<Box<crate::dock_window_transition::DockWindowTransition>>,
    pub(crate) desktop_backdrop_compositor:
        RefCell<crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor>,
    pub(crate) native_glass_panel_ready_logged: bool,
    pub(crate) dock_foreground_event_hook: HWINEVENTHOOK,
    pub(crate) system_taskbar_window_event_hooks: Vec<HWINEVENTHOOK>,
    pub(crate) system_taskbar_backdrop_refresh_tick: u32,
    pub(crate) system_taskbar_window_scan_tick: u32,
    pub(crate) system_taskbar_backdrop_foreground_tick: u32,
    pub(crate) system_taskbar_window_state_observed_tick: u32,
    pub(crate) dock_running_windows_foreground_tick: u32,
    pub(crate) desktop_hover_foreground_observed_tick: u32,
    pub(crate) dock_running_windows_state_tick: u32,
    pub(crate) dock_running_windows_refresh_tick: u32,
    pub(crate) system_taskbar_monitor_window_states:
        HashMap<isize, crate::app::app_taskbar_integration::SystemTaskbarMonitorWindowState>,
    pub(crate) system_taskbar_windows: Vec<HWND>,
    pub(crate) taskbar_app_visibility: Option<IAppVisibility>,
    pub(crate) taskbar_app_visibility_attempted: bool,
    pub(crate) taskbar_search_visibility:
        Option<crate::taskbar_dynamic::search_visibility_detector::SearchVisibilityDetector>,
    pub(crate) system_taskbar_shell_ui_active: bool,
    pub(crate) system_taskbar_shell_ui_monitor: isize,
    pub(crate) system_taskbar_task_view_active: bool,
    pub(crate) floating_dock_visible: bool,
    pub(crate) floating_dock_hwnd: HWND,
    pub(crate) floating_dock_input_hwnd: HWND,
    pub(crate) floating_dock_keyboard_session_active: bool,
    pub(crate) floating_dock_logical_foreground_window: HWND,
    pub(crate) floating_dock_edge_swipe_hwnd: HWND,
    pub(crate) floating_dock_edge_swipe_detector: crate::floating_dock_rules::EdgeSwipeDetector,
    pub(crate) floating_dock_pointer_buttons_down: u32,
    pub(crate) floating_dock_close_pending: bool,
    pub(crate) floating_dock_close_desktop_rect: RECT,
    pub(crate) floating_dock_post_close_action: Option<FloatingDockPostCloseAction>,
    pub(crate) floating_dock_reveal_pending: bool,
    pub(crate) floating_dock_monitor: isize,
    pub(crate) floating_dock_rect: RECT,
    pub(crate) floating_dock_popup_rect: RECT,
    pub(crate) floating_dock_tooltip_rect: RECT,
    pub(crate) floating_dock_personalization: crate::personalization::PersonalizationSettings,
    pub(crate) floating_dock_last_pointer_present_tick: u64,
    pub(crate) floating_dock_frame_ready: bool,
    pub(crate) floating_dock_composition_render_recovery_pending: bool,
    pub(crate) floating_dock_dcomp_target: Option<IDCompositionTarget>,
    pub(crate) floating_dock_dcomp_visual: Option<IDCompositionVisual2>,
    pub(crate) floating_dock_dcomp_surface: Option<IDCompositionSurface>,
    pub(crate) floating_dock_dcomp_effect: Option<IDCompositionEffectGroup>,
    pub(crate) floating_dock_desktop_cache_visual: Option<IDCompositionVisual2>,
    pub(crate) floating_dock_desktop_cache_effect: Option<IDCompositionEffectGroup>,
    pub(crate) floating_dock_comp_width: u32,
    pub(crate) floating_dock_comp_height: u32,
    pub(crate) floating_dock_backdrop_compositor:
        crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor,
    pub(crate) floating_dock_backdrop_commit_token: u64,
    pub(crate) floating_dock_backdrop_cleanup_pending: bool,
    pub(crate) floating_dock_reveal_commit_pending: bool,
    pub(crate) floating_dock_desktop_commit_pending: bool,
    pub(crate) floating_dock_desktop_backdrop_handoff_rect: RECT,
    pub(crate) floating_dock_pointer_present_pending: bool,
    pub(crate) floating_dock_hover_handoff_pending: bool,
    pub(crate) floating_dock_hover_handoff_rect: RECT,
    pub(crate) floating_dock_hover_tail_token: crate::ui_animation_scheduler::UiScheduleToken,
    pub(crate) floating_dock_hover_target_owner: *mut core::ffi::c_void,
    pub(crate) floating_dock_hover_target_index: usize,
    pub(crate) floating_dock_hover_target_kind: i32,
    pub(crate) handling_floating_dock_input: bool,
    pub(crate) floating_dock_drop_target_registered: bool,
    pub(crate) dock_suppress_click_release_entry: usize,
    pub(crate) dock_pressed_container: *mut crate::core::dock::DockContainer,
    pub(crate) dock_pressed_entry: usize,
    pub(crate) dock_pressed_frequent_item: usize,
    pub(crate) dock_pressed_running_app_key: String,
    pub(crate) dock_pressed_window_action: DockClickAction,
    pub(crate) dock_pressed_target_window: HWND,
    pub(crate) dock_pending_double_click_entry: usize,
    pub(crate) dock_pending_double_click_frequent_item: usize,
    pub(crate) dock_pending_double_click_tick: u32,
    pub(crate) pending_guide_action: crate::widgets::widget_base::WidgetHit,
    pub(crate) pending_ctrl_toggle_widget_item: Option<*mut dyn crate::core::item::Item>,
    pub(crate) dock_folder_popup_marquee_initial_selection: Vec<bool>,
    pub(crate) floating_dock_container: *mut crate::core::dock::DockContainer,
    pub(crate) floating_dock_desktop_copy_suppressed: bool,
    pub(crate) widget_action: WidgetAction,
    pub(crate) mouse_down_widget_index: usize,
    pub(crate) popup_widget_index: usize,
    pub(crate) dock_folder_popup_open: bool,
    pub(crate) dock_folder_popup_available: bool,
    pub(crate) dock_folder_popup_source_id: String,
    pub(crate) dock_folder_popup_mapping_widget_id: String,
    #[allow(clippy::box_collection)]
    pub(crate) dock_folder_popup_widget: Box<crate::types::DesktopWidget>,
    #[allow(clippy::box_collection)]
    pub(crate) dock_folder_popup_container:
        Option<Box<crate::widgets::folder_mapping::FolderMapping>>,
    pub(crate) dock_folder_popup_container_ptr: crate::core::container::ContainerPtr,
    #[allow(clippy::box_collection)]
    #[allow(clippy::vec_box)]
    pub(crate) dock_folder_popup_drag_items: Vec<Box<crate::core::item::FolderEntryIcon>>,
    #[allow(clippy::box_collection)]
    pub(crate) dock_folder_popup_drag_source_widget: Box<crate::types::DesktopWidget>,
    #[allow(clippy::box_collection)]
    pub(crate) dock_folder_popup_drag_source_container:
        Option<Box<crate::widgets::folder_mapping::FolderMapping>>,
    #[allow(clippy::box_collection)]
    #[allow(clippy::vec_box)]
    pub(crate) dock_folder_popup_drag_source_items: Vec<Box<crate::core::item::FolderEntryIcon>>,
    pub(crate) popup_page_id: String,
    pub(crate) popup_category_id: String,
    pub(crate) popup_has_anchor: bool,
    pub(crate) popup_anchored_to_dock: bool,
    pub(crate) popup_dock_position: crate::dock_settings::DockPosition,
    pub(crate) popup_anchor_point: POINT,
    pub(crate) popup_scroll_offset: i32,
    pub(crate) popup_rect: RECT,
    pub(crate) popup_drag_target_slot: Option<Box<crate::core::slot::Slot>>,
    pub(crate) popup_animation: crate::popup_animation_rules::State,
    pub(crate) popup_animation_overlay: UiCompositionAnimationOverlay,
    pub(crate) popup_animation_compositor_driven: bool,
    pub(crate) popup_animation_completion_token: u64,
    pub(crate) popup_animation_render_cache: crate::app::drag_render_cache::DragRenderCache,
    pub(crate) popup_animation_cache_rect: RECT,
    pub(crate) popup_animation_frame_token: crate::ui_animation_scheduler::UiScheduleToken,
    pub(crate) lua_widget_panel_request: crate::widget_engine::LuaWidgetPanelRequest,
    pub(crate) lua_widget_panel_animation: crate::popup_animation_rules::State,
    pub(crate) lua_widget_panel_animation_render_cache:
        crate::app::drag_render_cache::DragRenderCache,
    pub(crate) lua_widget_panel_animation_cache_rect: RECT,
    pub(crate) lua_widget_panel_animation_overlay: UiCompositionAnimationOverlay,
    pub(crate) lua_widget_panel_animation_completion_token:
        crate::ui_animation_scheduler::UiScheduleToken,
    pub(crate) lua_widget_panel_animation_compositor_driven: bool,
    pub(crate) lua_widget_panel_animation_frame_token:
        crate::ui_animation_scheduler::UiScheduleToken,
    pub(crate) lua_widget_panel_rect: RECT,
    pub(crate) lua_widget_panel_anchor_point: POINT,
    pub(crate) lua_widget_panel_mouse_down: bool,
    /// Sticky 8-edge snap state for the floating Lua panel placement.
    pub(crate) lua_widget_panel_snap:
        std::cell::RefCell<crate::widgets::snap_geometry::SnapResolver>,
    pub(crate) popup_dwell_controller: crate::app::popup_dwell_controller::PopupDwellController,
    pub(crate) collection_group_tab_dwell_widget_index: usize,
    pub(crate) collection_group_tab_dwell_id: String,
    pub(crate) collection_group_tab_dwell_tick: u32,
    pub(crate) dock_handoff_dwell_index: usize,
    pub(crate) dock_handoff_dwell_start_tick: u32,
    pub(crate) dock_handoff_dwell_ready: bool,
    pub(crate) interaction_pinned_widget_id: String,
    pub(crate) rename_edit: HWND,
    pub(crate) rename_font: windows::Win32::Graphics::Gdi::HFONT,
    pub(crate) rename_commit_pending: bool,
    pub(crate) rename_controller: crate::app::rename_controller::RenameController,
    pub(crate) lua_inline_edit: HWND,
    pub(crate) lua_inline_edit_font: windows::Win32::Graphics::Gdi::HFONT,
    pub(crate) lua_inline_edit_widget_id: String,
    pub(crate) lua_inline_edit_storage_key: String,
    pub(crate) lua_inline_edit_original_text: String,
    pub(crate) lua_inline_edit_multiline: bool,
    pub(crate) lua_inline_edit_live_update: bool,
    pub(crate) lua_inline_edit_text_color: windows::Win32::Foundation::COLORREF,
    pub(crate) lua_inline_edit_background_color: windows::Win32::Foundation::COLORREF,
    pub(crate) lua_inline_edit_background_brush: windows::Win32::Graphics::Gdi::HBRUSH,
    pub(crate) cut_paths: HashSet<String>,
    pub(crate) marquee_active: bool,
    pub(crate) marquee_rect: RECT,
    pub(crate) marquee_anchor_point: POINT,
    pub(crate) marquee_initial_scroll_offset: i32,
    pub(crate) mouse_down_point: POINT,
    pub(crate) mouse_down_hit: Option<*mut dyn crate::core::item::Item>,
    pub(crate) mouse_down_hit_container: Option<crate::core::container::ContainerPtr>,
    /// Pressed collection-popup item wrapper (legacy `popupMouseDownItem_`).
    pub(crate) popup_mouse_down_item: Option<Box<dyn crate::core::item::Item>>,
    pub(crate) mouse_down_dock_entry_index: usize,
    pub(crate) pending_ctrl_toggle_desktop_index: usize,
    pub(crate) widget_drag_original_cell: crate::types::GridCell,
    pub(crate) widget_drag_original_span: crate::types::GridSpan,
    pub(crate) widget_preview_cell: crate::types::GridCell,
    pub(crate) widget_preview_span: crate::types::GridSpan,
    pub(crate) widget_collection_group_target_index: usize,
    pub(crate) widget_collection_group_insert_index: usize,
    pub(crate) widget_dock_target: bool,
    pub(crate) widget_dock_target_container: usize,
    pub(crate) widget_dock_insert_index: usize,
    pub(crate) nav_auto_flip_dir: i32,
    pub(crate) nav_auto_flip_tick: u32,
    pub(crate) middle_button_widget_move: bool,
    pub(crate) marquee_widget_index: usize,
    pub(crate) marquee_dock_folder_popup: bool,
    pub(crate) page_notify_text: String,
    pub(crate) page_notify_active: bool,
    pub(crate) page_notify_start_tick: u32,
    pub(crate) page_notify_text_layout: Option<IDWriteTextLayout>,
    pub(crate) page_notify_text_format: Option<IDWriteTextFormat>,
    pub(crate) page_notify_text_metrics: DWRITE_TEXT_METRICS,
    pub(crate) page_notify_animation_overlay: UiCompositionAnimationOverlay,
    pub(crate) page_notify_animation_render_cache: crate::app::drag_render_cache::DragRenderCache,
    pub(crate) page_notify_animation_cache_rect: RECT,
    pub(crate) page_notify_compositor_driven: bool,
    pub(crate) page_notify_fade_out_token: u64,
    pub(crate) page_notify_animation_frame_token: u64,
    pub(crate) last_context_menu_screen_point: POINT,
    pub(crate) nav_hover_side: i32,
    pub(crate) selection_controller: crate::app::selection_controller::SelectionController,
    pub(crate) keyboard_nav_inside_widget: bool,
    pub(crate) keyboard_nav_widget_index: usize,
    pub(crate) keyboard_nav_member_index: i32,
    pub(crate) keyboard_nav_collection_group_tabs: bool,
    pub(crate) keyboard_nav_file_group_category_tabs: bool,
    pub(crate) page_notify_use_animation: bool,
    pub(crate) primary_monitor_id: String,
    pub(crate) last_monitor_page_id: String,
    pub(crate) page_offset: i32,
    pub(crate) dock_areas: Vec<RECT>,
    pub(crate) dock_work_area_reservation_applied: bool,
    pub(crate) dock_work_area_reservation_position: crate::dock_settings::DockPosition,

    // ── Everything 应用搜索 ─────────────────────────────────
    pub(crate) everything_search: EverythingSearchClient,
    pub(crate) everything_search_cache_query: String,
    pub(crate) everything_search_cache_max_results: u32,
    pub(crate) everything_search_cache_tick: u32,
    pub(crate) everything_search_cache_results: Vec<EverythingSearchResult>,
    pub(crate) everything_search_available: bool,

    // ── Interaction / UI state used by the bootstrap ────────
    pub(crate) desktop_icons_hidden: bool,
    pub(crate) desktop_backdrop_full_collection_pending: bool,
    pub(crate) show_hidden_hint: bool,
    pub(crate) hidden_hint_start_tick: u32,
    pub(crate) show_widget_added_hint: bool,
    pub(crate) widget_added_hint_start_tick: u32,
    pub(crate) tray_icon_controller: TrayIconController,
}

impl Default for DesktopApp {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopApp {
    /// Legacy `WM_LBUTTONDBLCLK` Lua widget branch. Returns `true` when the
    /// message was consumed.
    unsafe fn handle_lua_widget_double_click(&mut self, point: POINT) -> bool {
        let Some(widget_index) = self.hit_test_standalone_widget_index(point) else {
            return false;
        };
        if self.widgets[widget_index].widget_type != crate::types::DesktopWidgetType::LuaScript {
            return false;
        }
        if self.hit_test_standalone_widget(widget_index, point)
            != crate::widgets::widget_base::WidgetHit::Content
        {
            return false;
        }
        let widget = self.widgets[widget_index].clone();
        let frame = self.get_standalone_widget_frame_rect(&widget);
        if let Some(engine) = self.widget_engine.as_mut() {
            engine.ensure_widget_loaded(&widget.id, &widget.package_id);
            engine.invoke_mouse_event(
                &widget.id,
                "onDoubleClick",
                point.x - frame.left,
                point.y - frame.top,
                1,
                0,
            );
        }
        true
    }

    /// Legacy `WM_LBUTTONDBLCLK` Dock branch. Returns `true` when the message
    /// was consumed.
    unsafe fn handle_dock_double_click(&mut self, point: POINT, wp: WPARAM, lp: LPARAM) -> bool {
        use crate::dock_window_rules::should_dispatch_dock_double_click_press;

        let Some(dock) = self.get_dock_container_at_point(point) else {
            return false;
        };
        // SAFETY: the dock container lives in the runtime tree.
        let dock_bounds = unsafe { (*dock).get_interactive_bounds() };
        // SAFETY: the dock container lives in the runtime tree.
        let dock_ref = unsafe { &mut *dock };
        if !dock_ref.contains_interactive_point(point) {
            return false;
        }
        // SAFETY: reads the system double-click interval.
        let double_click_time =
            unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
        // SAFETY: reads the system tick counter.
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        if let Some(dock_item) = dock_ref.entry_at_point(point) {
            // SAFETY: the hit item lives in the Dock container.
            let entry_index = unsafe { (*dock_item).entry_index() };
            let elapsed = now.wrapping_sub(self.dock_pending_double_click_tick);
            let mut special_double_click_handled = false;
            if entry_index < self.dock_entries.len()
                && self.is_folder_dock_entry(&self.dock_entries[entry_index])
                && self.dock_pending_double_click_entry == entry_index
                && elapsed <= double_click_time
            {
                let target = self.resolve_dock_folder_target(&self.dock_entries[entry_index]);
                self.dock_suppress_click_release_entry = entry_index;
                self.dock_pressed_container = dock;
                self.dock_pressed_entry = entry_index;
                self.mouse_down_point = point;
                self.mouse_down = true;
                self.dock_pending_double_click_entry = usize::MAX;
                self.dock_pending_double_click_frequent_item = usize::MAX;
                self.dock_pending_double_click_tick = 0;
                self.close_collection_popup(true);
                self.clear_selection();
                if target.available {
                    self.open_shell_path(&target.path);
                }
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the dock bounds.
                    let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&dock_bounds), false) };
                }
                special_double_click_handled = true;
            } else if entry_index < self.dock_entries.len()
                && self.dock_entries[entry_index].entry_type
                    == crate::types::DockEntryType::DesktopItem
                && self.dock_pending_double_click_entry == entry_index
                && elapsed <= double_click_time
            {
                self.dock_pending_double_click_entry = usize::MAX;
                self.dock_pending_double_click_frequent_item = usize::MAX;
                self.dock_pending_double_click_tick = 0;
                self.clear_selection();
                let reference = self.dock_entries[entry_index].reference.clone();
                if let Some(item_index) = self.find_item_index_by_key(&reference) {
                    if item_index < self.items.len() {
                        self.launch_desktop_item(item_index, true);
                    }
                }
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the dock bounds.
                    let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&dock_bounds), false) };
                }
                special_double_click_handled = true;
            }
            if should_dispatch_dock_double_click_press(special_double_click_handled) {
                unsafe { self.on_left_button_down(wp, lp) };
            }
            return true;
        }
        if dock_ref.running_item_at_point(point).is_some() {
            // WM_LBUTTONDBLCLK replaces the second button-down. Replay it so
            // the following button-up can reverse an animation.
            unsafe { self.on_left_button_down(wp, lp) };
            return true;
        }
        if let Some(frequent_item) = dock_ref.frequent_item_at_point(point) {
            // SAFETY: the hit item lives in the Dock container.
            let item_index = unsafe { (*frequent_item).item_index() };
            let elapsed = now.wrapping_sub(self.dock_pending_double_click_tick);
            let mut special_double_click_handled = false;
            if self.dock_pending_double_click_frequent_item == item_index
                && elapsed <= double_click_time
            {
                self.dock_pending_double_click_entry = usize::MAX;
                self.dock_pending_double_click_frequent_item = usize::MAX;
                self.dock_pending_double_click_tick = 0;
                self.clear_selection();
                if item_index < self.items.len() {
                    self.launch_desktop_item(item_index, true);
                }
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the dock bounds.
                    let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&dock_bounds), false) };
                }
                special_double_click_handled = true;
            }
            if should_dispatch_dock_double_click_press(special_double_click_handled) {
                unsafe { self.on_left_button_down(wp, lp) };
            }
            return true;
        }
        true
    }
}

impl DesktopApp {
    /// Creates the application with the legacy default member state.
    #[must_use]
    pub fn new() -> Self {
        Self {
            instance: HINSTANCE::default(),
            self_ptr: Cell::new(std::ptr::null_mut()),
            scheduler: UiAnimationScheduler::new(),
            island: crate::island::IslandHost::default(),
            hwnd: HWND::default(),
            control_hwnd: HWND::default(),
            input_hwnd: HWND::default(),
            hint_hwnd: HWND::default(),
            hint_text_cache: String::new(),
            virtual_left: 0,
            virtual_top: 0,
            virtual_width: 0,
            virtual_height: 0,
            desktop_windows: crate::types::DesktopWindows::default(),
            desktop_host_explorer_process_id: 0,
            explorer_desktop_recreate_pending: false,
            custom_desktop_visible: true,
            startup_initialization_complete: false,
            exit_requested: false,
            show_settings_pending: false,
            taskbar_restart_message: 0,
            system_taskbar_task_view_state_message: 0,
            d3d_device: None,
            d3d_immediate_context: None,
            d2d_factory: None,
            d2d_device: None,
            d2d_context: None,
            brush_cache: RefCell::new(HashMap::new()),
            brush_cache_context: Cell::new(0),
            item_lookup_cache: RefCell::new(None),
            resolved_personalization_cache: RefCell::new(None),
            widget_personalization_cache: RefCell::new(HashMap::new()),
            active_style_widget: RefCell::new(None),
            acrylic_noise_brush_cache: RefCell::new(HashMap::new()),
            rendering_floating_dock: false,
            floating_dock_source_rect: RECT::default(),
            dcomp_device: None,
            dcomp_target: None,
            dcomp_visual: None,
            dcomp_surface: None,
            composition_commit_pending: false,
            composition_width: 0,
            composition_height: 0,
            composition_render_recovery_pending: false,
            floating_dock_composition_paint_in_progress: false,
            composition_paint_in_progress: false,
            dwrite_factory: None,
            item_text_format: None,
            list_item_text_format: None,
            nav_tab_text_format: None,
            file_category_tab_text_format: None,
            fa_text_format: None,
            fluent_icon_text_format: None,
            fa_font_handle: HANDLE::default(),
            fluent_icon_font_handle: HANDLE::default(),
            item_font_size: crate::constants::ITEM_FONT_SIZE,
            item_font_weight: 600,
            general_settings: GeneralSettings::default(),
            dock_settings: DockSettings::default(),
            dock_settings_layout_commit_pending: false,
            category_settings: CategorySettings::defaults(),
            system_taskbar_original_auto_hide: false,
            system_taskbar_original_edge_top: false,
            settings_window: None,
            widget_engine: None,
            shell_file_operation_worker:
                crate::shell_file_operation_worker::ShellFileOperationWorker::new(),
            shell_file_operation_in_flight: 0,
            shell_popup_menu_layer_depth: 0,
            menu_dpi: 96,
            menu_appearance_style: 0,
            menu_light_theme: true,
            active_context_menu2: None,
            active_context_menu3: None,
            desktop_folder: None,
            desktop_pidl: Pidl::default(),
            recycle_bin_pidl: Pidl::default(),
            shell_change_registration_id: 0,
            recycle_bin_poll_state: std::sync::Arc::new(
                crate::app::app_desktop_reload::RecycleBinPollState::default(),
            ),
            recycle_bin_poll_interval_ms: crate::constants::RECYCLE_BIN_POLL_INTERVAL_MS,
            recycle_bin_watcher_active: false,
            recycle_bin_watcher_stop_event: HANDLE::default(),
            recycle_bin_watcher_thread: None,
            reloading: false,
            shell_change_deferred: false,
            items: Vec::new(),
            grid_pages: Vec::new(),
            widgets: Vec::new(),
            dock_entries: Vec::new(),
            layout_records: HashMap::new(),
            settings_icon_visibility: HashMap::new(),
            saved_page_columns: HashMap::new(),
            saved_page_rows: HashMap::new(),
            saved_page_ids: Vec::new(),
            nav_tab_order: Vec::new(),
            layout_work_area: RECT::default(),
            icon_spacing_scale: 1.0,
            component_spacing_scale: 1.0,
            shortcut_arrow_mode: 0,
            icon_beautify_enabled: false,
            icon_beautify_mode: 0,
            icon_beautify_bg_opacity: 0.65,
            icon_beautify_gradient_enabled: false,
            icon_beautify_gradient_direction: 0,
            icon_beautify_bg_start_r: 232.0 / 255.0,
            icon_beautify_bg_start_g: 236.0 / 255.0,
            icon_beautify_bg_start_b: 244.0 / 255.0,
            icon_beautify_bg_end_r: 222.0 / 255.0,
            icon_beautify_bg_end_g: 228.0 / 255.0,
            icon_beautify_bg_end_b: 240.0 / 255.0,
            first_page_monitor_id: String::new(),
            last_page_monitor_id: String::new(),
            legacy_widget_layout_migration_pending: false,
            icon_loader: Arc::new((Mutex::new(IconLoaderInner::default()), Condvar::new())),
            icon_loader_thread: None,
            icon_load_serial: 0,
            d2d_icon_cache: RefCell::new(HashMap::new()),
            item_text_layout_cache: RefCell::new(HashMap::new()),
            item_titles_override: std::cell::Cell::new(None),
            placeholder_icon_cache: RefCell::new(HashMap::new()),
            shortcut_arrow_bitmap: RefCell::new(None),
            privacy_folder_icon_bitmap: RefCell::new(None),
            privacy_file_icon_bitmap: RefCell::new(None),
            display_topology_signature: String::new(),
            display_topology_window_sync_pending: false,
            updating_display_topology: false,
            mouse_down: false,
            last_mouse_point: POINT {
                x: i32::MIN,
                y: i32::MIN,
            },
            drag_session: crate::core::drag_session::DragSession::new(),
            drag_drop_controller: crate::app::drag_drop_controller::DragDropController::new(),
            widget_drop_feedback: RefCell::new(
                crate::widgets::widget_drop_feedback::WidgetDropFeedbackState::default(),
            ),
            pending_widget_drop_settle: None,
            widget_drop_feedback_frame_token: 0,
            ole_drop_target: None,
            drop_target_registered: false,
            desktop_pointer_present_pending: false,
            pointer_recovery_frame_token: 0,
            dock_bounce_animation_frame_token: 0,
            cached_drop_preview: RefCell::new(
                crate::app::app_drop_render::DropPreviewCache::default(),
            ),
            drag_render_cache: crate::app::drag_render_cache::DragRenderCache::default(),
            pending_landing_cache: crate::core::drop_model::PendingLandingCache::default(),
            external_drag_file_count: 0,
            drag_group_origin_x: 0,
            drag_group_origin_y: 0,
            collected_keys_cache: HashSet::new(),
            containers: Vec::new(),
            items_oo: Vec::new(),
            widget_instances: Vec::new(),
            widget_container_ptrs: Vec::new(),
            desktop_grid_ptr: crate::app::app_host::null_container_ptr(),
            container_widget_data: HashMap::new(),
            dock_container_ptrs: Vec::new(),
            dock_folder_target_cache: RefCell::new(HashMap::new()),
            dock_usage_stats: HashMap::new(),
            dock_app_identity_cache: HashMap::new(),
            dock_running_windows: HashMap::new(),
            dock_unpinned_running_apps: Vec::new(),
            dock_folder_icon_index_cache: RefCell::new(HashMap::new()),
            dock_pending_close_windows: HashMap::new(),
            dock_window_activation_observations: HashMap::new(),
            dock_window_activation_observation_token: 0,
            dock_launch_bounces: HashMap::new(),
            dock_window_preview: None,
            dock_window_preview_hover:
                crate::dock_window_preview::DockPreviewHoverController::default(),
            dock_window_preview_key: String::new(),
            dock_window_preview_anchor_screen: RECT::default(),
            dock_window_transition: None,
            desktop_backdrop_compositor: RefCell::new(
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new(),
            ),
            native_glass_panel_ready_logged: false,
            dock_foreground_event_hook: HWINEVENTHOOK::default(),
            system_taskbar_window_event_hooks: Vec::new(),
            system_taskbar_backdrop_refresh_tick: 0,
            system_taskbar_window_scan_tick: 0,
            system_taskbar_backdrop_foreground_tick: 0,
            system_taskbar_window_state_observed_tick: 0,
            dock_running_windows_foreground_tick: 0,
            desktop_hover_foreground_observed_tick: 0,
            dock_running_windows_state_tick: 0,
            dock_running_windows_refresh_tick: 0,
            system_taskbar_monitor_window_states: HashMap::new(),
            system_taskbar_windows: Vec::new(),
            taskbar_app_visibility: None,
            taskbar_app_visibility_attempted: false,
            taskbar_search_visibility: None,
            system_taskbar_shell_ui_active: false,
            system_taskbar_shell_ui_monitor: 0,
            system_taskbar_task_view_active: false,
            floating_dock_visible: false,
            floating_dock_hwnd: HWND::default(),
            floating_dock_input_hwnd: HWND::default(),
            floating_dock_keyboard_session_active: false,
            floating_dock_logical_foreground_window: HWND::default(),
            floating_dock_edge_swipe_hwnd: HWND::default(),
            floating_dock_edge_swipe_detector:
                crate::floating_dock_rules::EdgeSwipeDetector::default(),
            floating_dock_pointer_buttons_down: 0,
            floating_dock_close_pending: false,
            floating_dock_close_desktop_rect: RECT::default(),
            floating_dock_post_close_action: None,
            floating_dock_reveal_pending: false,
            floating_dock_monitor: 0,
            floating_dock_rect: RECT::default(),
            floating_dock_popup_rect: RECT::default(),
            floating_dock_tooltip_rect: RECT::default(),
            floating_dock_personalization:
                crate::personalization::PersonalizationSettings::dark_preset(),
            floating_dock_last_pointer_present_tick: 0,
            floating_dock_frame_ready: false,
            floating_dock_composition_render_recovery_pending: false,
            floating_dock_dcomp_target: None,
            floating_dock_dcomp_visual: None,
            floating_dock_dcomp_surface: None,
            floating_dock_dcomp_effect: None,
            floating_dock_desktop_cache_visual: None,
            floating_dock_desktop_cache_effect: None,
            floating_dock_comp_width: 0,
            floating_dock_comp_height: 0,
            floating_dock_backdrop_compositor:
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new(),
            floating_dock_backdrop_commit_token: 0,
            floating_dock_backdrop_cleanup_pending: false,
            floating_dock_reveal_commit_pending: false,
            floating_dock_desktop_commit_pending: false,
            floating_dock_desktop_backdrop_handoff_rect: RECT::default(),
            floating_dock_pointer_present_pending: false,
            floating_dock_hover_handoff_pending: false,
            floating_dock_hover_handoff_rect: RECT::default(),
            floating_dock_hover_tail_token: 0,
            floating_dock_hover_target_owner: std::ptr::null_mut(),
            floating_dock_hover_target_index: 0,
            floating_dock_hover_target_kind: 0,
            handling_floating_dock_input: false,
            floating_dock_drop_target_registered: false,
            dock_suppress_click_release_entry: usize::MAX,
            dock_pressed_container: std::ptr::null_mut(),
            dock_pressed_entry: usize::MAX,
            dock_pressed_frequent_item: usize::MAX,
            dock_pressed_running_app_key: String::new(),
            dock_pressed_window_action: DockClickAction::None,
            dock_pressed_target_window: HWND::default(),
            dock_pending_double_click_entry: usize::MAX,
            dock_pending_double_click_frequent_item: usize::MAX,
            dock_pending_double_click_tick: 0,
            pending_guide_action: crate::widgets::widget_base::WidgetHit::None,
            pending_ctrl_toggle_widget_item: None,
            dock_folder_popup_marquee_initial_selection: Vec::new(),
            floating_dock_container: std::ptr::null_mut(),
            floating_dock_desktop_copy_suppressed: false,
            widget_action: WidgetAction::None,
            mouse_down_widget_index: usize::MAX,
            popup_widget_index: usize::MAX,
            dock_folder_popup_open: false,
            dock_folder_popup_available: false,
            dock_folder_popup_source_id: String::new(),
            dock_folder_popup_mapping_widget_id: String::new(),
            dock_folder_popup_widget: Box::new(crate::types::DesktopWidget::new()),
            dock_folder_popup_container: None,
            dock_folder_popup_container_ptr: crate::app::app_host::null_container_ptr(),
            dock_folder_popup_drag_items: Vec::new(),
            dock_folder_popup_drag_source_widget: Box::new(crate::types::DesktopWidget::new()),
            dock_folder_popup_drag_source_container: None,
            dock_folder_popup_drag_source_items: Vec::new(),
            popup_page_id: String::new(),
            popup_category_id: String::new(),
            popup_has_anchor: false,
            popup_anchored_to_dock: false,
            popup_dock_position: crate::dock_settings::DockPosition::Bottom,
            popup_anchor_point: POINT { x: 0, y: 0 },
            popup_scroll_offset: 0,
            popup_rect: RECT::default(),
            popup_drag_target_slot: None,
            popup_animation: crate::popup_animation_rules::State::default(),
            popup_animation_overlay: UiCompositionAnimationOverlay::default(),
            popup_animation_compositor_driven: false,
            popup_animation_completion_token: 0,
            popup_animation_render_cache: crate::app::drag_render_cache::DragRenderCache::default(),
            popup_animation_cache_rect: RECT::default(),
            popup_animation_frame_token: 0,
            lua_widget_panel_request: crate::widget_engine::LuaWidgetPanelRequest::default(),
            lua_widget_panel_animation: crate::popup_animation_rules::State::default(),
            lua_widget_panel_animation_render_cache:
                crate::app::drag_render_cache::DragRenderCache::default(),
            lua_widget_panel_animation_cache_rect: RECT::default(),
            lua_widget_panel_animation_overlay: UiCompositionAnimationOverlay::default(),
            lua_widget_panel_animation_completion_token: 0,
            lua_widget_panel_animation_compositor_driven: false,
            lua_widget_panel_animation_frame_token: 0,
            lua_widget_panel_rect: RECT::default(),
            lua_widget_panel_anchor_point: POINT { x: 0, y: 0 },
            lua_widget_panel_mouse_down: false,
            lua_widget_panel_snap: std::cell::RefCell::new(
                crate::widgets::snap_geometry::SnapResolver::new(),
            ),
            popup_dwell_controller: crate::app::popup_dwell_controller::PopupDwellController::new(),
            collection_group_tab_dwell_widget_index: usize::MAX,
            collection_group_tab_dwell_id: String::new(),
            collection_group_tab_dwell_tick: 0,
            dock_handoff_dwell_index: usize::MAX,
            dock_handoff_dwell_start_tick: 0,
            dock_handoff_dwell_ready: false,
            interaction_pinned_widget_id: String::new(),
            rename_edit: HWND::default(),
            rename_font: windows::Win32::Graphics::Gdi::HFONT::default(),
            rename_commit_pending: false,
            rename_controller: crate::app::rename_controller::RenameController::new(),
            lua_inline_edit: HWND::default(),
            lua_inline_edit_font: windows::Win32::Graphics::Gdi::HFONT::default(),
            lua_inline_edit_widget_id: String::new(),
            lua_inline_edit_storage_key: String::new(),
            lua_inline_edit_original_text: String::new(),
            lua_inline_edit_multiline: false,
            lua_inline_edit_live_update: false,
            lua_inline_edit_text_color: windows::Win32::Foundation::COLORREF(0),
            lua_inline_edit_background_color: windows::Win32::Foundation::COLORREF(0x00FF_FFFF),
            lua_inline_edit_background_brush: windows::Win32::Graphics::Gdi::HBRUSH::default(),
            cut_paths: HashSet::new(),
            marquee_active: false,
            marquee_rect: RECT::default(),
            marquee_anchor_point: POINT { x: 0, y: 0 },
            marquee_initial_scroll_offset: 0,
            mouse_down_point: POINT { x: 0, y: 0 },
            mouse_down_hit: None,
            mouse_down_hit_container: None,
            popup_mouse_down_item: None,
            mouse_down_dock_entry_index: usize::MAX,
            pending_ctrl_toggle_desktop_index: usize::MAX,
            widget_drag_original_cell: crate::types::GridCell::default(),
            widget_drag_original_span: crate::types::GridSpan::default(),
            widget_preview_cell: crate::types::GridCell::default(),
            widget_preview_span: crate::types::GridSpan::default(),
            widget_collection_group_target_index: usize::MAX,
            widget_collection_group_insert_index: usize::MAX,
            widget_dock_target: false,
            widget_dock_target_container: 0,
            widget_dock_insert_index: 0,
            nav_auto_flip_dir: 0,
            nav_auto_flip_tick: 0,
            middle_button_widget_move: false,
            marquee_widget_index: usize::MAX,
            marquee_dock_folder_popup: false,
            page_notify_text: String::new(),
            page_notify_active: false,
            page_notify_start_tick: 0,
            page_notify_text_layout: None,
            page_notify_text_format: None,
            page_notify_text_metrics: DWRITE_TEXT_METRICS::default(),
            page_notify_animation_overlay: UiCompositionAnimationOverlay::default(),
            page_notify_animation_render_cache:
                crate::app::drag_render_cache::DragRenderCache::default(),
            page_notify_animation_cache_rect: RECT::default(),
            page_notify_compositor_driven: false,
            page_notify_fade_out_token: 0,
            page_notify_animation_frame_token: 0,
            last_context_menu_screen_point: POINT { x: 0, y: 0 },
            nav_hover_side: 0,
            selection_controller: crate::app::selection_controller::SelectionController::new(),
            keyboard_nav_inside_widget: false,
            keyboard_nav_widget_index: usize::MAX,
            keyboard_nav_member_index: -1,
            keyboard_nav_collection_group_tabs: false,
            keyboard_nav_file_group_category_tabs: false,
            page_notify_use_animation: true,
            primary_monitor_id: String::new(),
            last_monitor_page_id: String::new(),
            page_offset: 0,
            dock_areas: Vec::new(),
            dock_work_area_reservation_applied: false,
            dock_work_area_reservation_position: crate::dock_settings::DockPosition::default(),
            everything_search: EverythingSearchClient::new(),
            everything_search_cache_query: String::new(),
            everything_search_cache_max_results: 0,
            everything_search_cache_tick: 0,
            everything_search_cache_results: Vec::new(),
            everything_search_available: true,
            desktop_icons_hidden: false,
            desktop_backdrop_full_collection_pending: false,
            show_hidden_hint: false,
            hidden_hint_start_tick: 0,
            show_widget_added_hint: false,
            widget_added_hint_start_tick: 0,
            tray_icon_controller: TrayIconController::new(),
        }
    }

    /// Stores the stable self pointer used by the host-trait callbacks.
    ///
    /// # Safety
    /// The caller must keep this `DesktopApp` boxed for the whole message loop.
    pub unsafe fn install_self_pointer(&mut self) {
        let pointer = self as *mut DesktopApp;
        self.self_ptr.set(pointer);
    }

    /// Legacy static `WndProc` adapter.
    pub(crate) unsafe extern "system" fn wnd_proc(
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
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize);
            }
            app
        } else {
            unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self }
        };

        if message == WM_NCCREATE
            || message == WM_CREATE
            || message == WM_SIZE
            || message == windows::Win32::UI::WindowsAndMessaging::WM_SHOWWINDOW
        {
            write_diagnostic_log_entry(
                &format!("WndProc msg=0x{message:04X} app={app:p}"),
                DiagnosticLogLevel::Info,
            );
        }

        if let Some(app) = unsafe { app.as_mut() } {
            let result = unsafe { app.handle_message(hwnd, message, wparam, lparam) };
            app.flush_native_menu_presentation();
            return result;
        }
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Static input-window adapter, mirroring `DesktopApp::InputWndProc`.
    pub(crate) unsafe extern "system" fn input_wnd_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_NCCREATE {
            let create = lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
            let app = if let Some(create) = create.as_ref() {
                create.lpCreateParams as *mut Self
            } else {
                std::ptr::null_mut()
            };
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize) };
        }
        let app = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self };
        if let Some(app) = unsafe { app.as_mut() } {
            return unsafe { app.handle_input_message(hwnd, message, wparam, lparam) };
        }
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Dispatches the main overlay window messages.
    ///
    /// `app_message_dispatch.rs` extends this switch as each subsystem is
    /// translated; the bootstrap messages below are already the final code.
    pub(crate) unsafe fn handle_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if let Some(result) = self.handle_shell_context_menu_message(message, wparam, lparam) {
            return result;
        }
        match message {
            WM_PAINT => {
                // Legacy `app_message_dispatch.cpp` pairs BeginPaint/EndPaint
                // before OnPaint. EndPaint validates the update region; without
                // it the region stays dirty forever and Windows synthesizes a
                // new WM_PAINT every time the queue drains, which kept an idle
                // desktop repainting at ~130 Hz.
                let mut paint = PAINTSTRUCT::default();
                let _ = unsafe { BeginPaint(self.hwnd, &mut paint) };
                let _ = unsafe { EndPaint(self.hwnd, &paint) };
                unsafe { self.on_paint(Some(&paint.rcPaint as *const _)) };
                LRESULT(0)
            }
            WM_SIZE => {
                let width = (lparam.0 as u32 & 0xFFFF) as u16 as i16 as i32;
                let height = ((lparam.0 as u32 >> 16) & 0xFFFF) as u16 as i16 as i32;
                if self.updating_display_topology {
                    self.virtual_width = width;
                    self.virtual_height = height;
                    return LRESULT(0);
                }
                let was_dragging = self.drag_session.is_active();
                self.virtual_width = width;
                self.virtual_height = height;
                self.dcomp_surface = None;
                self.update_layout_work_area(false);
                self.layout_items();
                if was_dragging && !self.drag_session.is_active() {
                    self.mouse_down_hit = None;
                    self.mouse_down = false;
                }
                if let Err(error) = unsafe { self.create_or_resize_composition_surface() } {
                    write_diagnostic_log_entry(
                        &format!("WM_SIZE CreateOrResizeCompositionSurface FAILED {error}"),
                        DiagnosticLogLevel::Error,
                    );
                }
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, true);
                }
                LRESULT(0)
            }
            0x0014 => {
                // WM_ERASEBKGND
                LRESULT(1)
            }
            0x0084 => {
                // WM_NCHITTEST: 覆盖层整块客户区都接收鼠标输入。
                // 必须返回 HTCLIENT(1)；返回 0 是 HTNOWHERE，系统会认为
                // 该窗口不参与命中测试，点击/移动消息都不会投递。
                LRESULT(HTCLIENT as isize)
            }
            0x0021 => {
                // WM_MOUSEACTIVATE
                let mut point = POINT::default();
                if unsafe { GetCursorPos(&mut point) }.is_ok() {
                    unsafe {
                        let _ =
                            windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut point);
                    }
                    if let Some(dock) = self.get_dock_container_at_point(point) {
                        if unsafe { (*dock).contains_interactive_point(point) } {
                            return LRESULT(3); // MA_NOACTIVATE
                        }
                    }
                }
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
            WM_TIMER => {
                unsafe { self.on_timer(wparam.0, hwnd) };
                LRESULT(0)
            }
            crate::constants::ICON_LOADED_MESSAGE => {
                self.on_icon_loaded(lparam);
                LRESULT(0)
            }
            crate::constants::TRAY_CALLBACK_MESSAGE => {
                // SAFETY: tray payload follows NOTIFYICON_VERSION_4.
                unsafe { self.on_tray_callback(lparam) };
                LRESULT(0)
            }
            0x0200 => {
                // WM_MOUSEMOVE
                let point = client_point_from_lparam(lparam.0);
                if self.desktop_icons_hidden
                    && !self.is_point_on_retained_element(point)
                    && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() }
                        != self.hwnd
                    && !self.mouse_down
                    && !self.middle_button_widget_move
                    && !self.drag_session.is_active()
                    && self.widget_action == WidgetAction::None
                    && !self.lua_widget_panel_mouse_down
                {
                    if self.is_point_on_retained_element(POINT {
                        x: self.last_mouse_point.x,
                        y: self.last_mouse_point.y,
                    }) {
                        unsafe { self.on_mouse_leave() };
                    }
                    return LRESULT(0);
                }
                unsafe { self.on_mouse_move(wparam, lparam) };
                LRESULT(0)
            }
            0x0201 => {
                // WM_LBUTTONDOWN
                let point = client_point_from_lparam(lparam.0);
                if self.desktop_icons_hidden && !self.is_point_on_retained_element(point) {
                    self.show_hidden_hint();
                    return LRESULT(0);
                }
                unsafe { self.on_left_button_down(wparam, lparam) };
                LRESULT(0)
            }
            0x0203 => {
                // WM_LBUTTONDBLCLK
                let point = client_point_from_lparam(lparam.0);
                if self.desktop_icons_hidden && !self.is_point_on_retained_element(point) {
                    self.toggle_desktop_icons_visibility();
                    return LRESULT(0);
                }
                if unsafe { self.handle_lua_widget_double_click(point) } {
                    return LRESULT(0);
                }
                if unsafe { self.handle_dock_double_click(point, wparam, lparam) } {
                    return LRESULT(0);
                }
                if self.handle_collection_popup_double_click(point, wparam, lparam) {
                    return LRESULT(0);
                }
                // Container member items: collection group labels, desktop
                // icons and folder entries launch on a native double-click.
                let mut launch_item_index: Option<usize> = None;
                let mut open_collection_index: Option<usize> = None;
                let mut open_folder_path = String::new();
                for instance_index in (0..self.widget_instances.len()).rev() {
                    let body_rect =
                        match self.widget_instances[instance_index].widget_container_ref() {
                            Some(container) => container.body_rect(),
                            None => continue,
                        };
                    if body_rect.right <= body_rect.left
                        || body_rect.bottom <= body_rect.top
                        || point.x < body_rect.left
                        || point.x >= body_rect.right
                        || point.y < body_rect.top
                        || point.y >= body_rect.bottom
                    {
                        continue;
                    }
                    let Some(ptr) = self.widget_instances[instance_index].container_ptr() else {
                        continue;
                    };
                    // SAFETY: the container lives in the app-owned runtime tree.
                    let slots = unsafe { (&mut *ptr).slots() };
                    for slot in slots {
                        let bounds = slot.bounds();
                        if point.x < bounds.left
                            || point.x >= bounds.right
                            || point.y < bounds.top
                            || point.y >= bounds.bottom
                        {
                            continue;
                        }
                        let Some(slot_item) = slot.item() else {
                            continue;
                        };
                        // SAFETY: slot items are owned by the desktop model.
                        let kind = unsafe { (*slot_item).kind() };
                        match kind {
                            crate::core::item::ItemKind::CollectionGroupEntry => {
                                // SAFETY: kind was checked above.
                                let entry = unsafe {
                                    &*(slot_item
                                        as *mut crate::widgets::collection_group::CollectionGroupEntryItem)
                                };
                                let collection_id = entry.collection_id();
                                if let Some(index) = self.find_widget_index_by_id(&collection_id) {
                                    open_collection_index = Some(index);
                                }
                            }
                            crate::core::item::ItemKind::DesktopIcon => {
                                // SAFETY: kind was checked above.
                                let item_ptr = unsafe {
                                    (*(slot_item as *mut crate::core::item::DesktopIcon))
                                        .desktop_item()
                                };
                                if !item_ptr.is_null() {
                                    // SAFETY: the desktop item belongs to the model.
                                    let key = unsafe { (*item_ptr).layout_key.clone() };
                                    if let Some(index) = self.find_item_index_by_key(&key) {
                                        launch_item_index = Some(index);
                                    } else if let Some(index) = self.items.iter().position(|item| {
                                        std::ptr::eq(item as *const _, item_ptr.cast_const())
                                    }) {
                                        launch_item_index = Some(index);
                                    } else {
                                        // SAFETY: the slot item is owned by the desktop model.
                                        let item = unsafe { &*item_ptr };
                                        let launched = crate::shell_launch::launch_shell_item(
                                            self.shell_dialog_owner_hwnd(),
                                            &item.parsing_name,
                                            &item.desktop_icon_clsid,
                                            item.absolute_pidl.get() as *const std::ffi::c_void,
                                        );
                                        write_diagnostic_log_entry(
                                            &format!(
                                                "Double-click widget item key not found: '{key}' (direct launch={launched})"
                                            ),
                                            DiagnosticLogLevel::Warning,
                                        );
                                        if launched {
                                            return LRESULT(0);
                                        }
                                    }
                                }
                            }
                            crate::core::item::ItemKind::FolderEntryIcon => {
                                // SAFETY: kind was checked above.
                                let entry = unsafe {
                                    (*(slot_item as *mut crate::core::item::FolderEntryIcon))
                                        .folder_entry()
                                };
                                if !entry.is_null() {
                                    // SAFETY: the folder entry outlives the slot.
                                    let path = unsafe { (*entry).full_path.clone() };
                                    if !path.is_empty() {
                                        open_folder_path = path;
                                    }
                                }
                            }
                            _ => {}
                        }
                        if launch_item_index.is_some()
                            || open_collection_index.is_some()
                            || !open_folder_path.is_empty()
                        {
                            break;
                        }
                    }
                    if launch_item_index.is_some()
                        || open_collection_index.is_some()
                        || !open_folder_path.is_empty()
                    {
                        break;
                    }
                }
                if let Some(item_index) = launch_item_index {
                    self.launch_desktop_item(item_index, false);
                    return LRESULT(0);
                }
                if let Some(widget_index) = open_collection_index {
                    self.open_collection_popup_at(widget_index, point);
                    return LRESULT(0);
                }
                if !open_folder_path.is_empty() {
                    self.open_shell_path(&open_folder_path);
                    return LRESULT(0);
                }

                let hit = self.hit_test_item(point);
                if hit >= 0 {
                    self.launch_desktop_item(hit as usize, false);
                    return LRESULT(0);
                }

                // Native double-click on empty desktop area (excluding widget
                // areas): toggle desktop icon visibility when enabled.
                let mut over_widget_area = self.hit_test_standalone_widget_index(point).is_some();
                if !over_widget_area {
                    for instance in &self.widget_instances {
                        let Some(container) = instance.widget_container_ref() else {
                            continue;
                        };
                        let body_rect = container.body_rect();
                        if body_rect.right > body_rect.left
                            && body_rect.bottom > body_rect.top
                            && point.x >= body_rect.left
                            && point.x < body_rect.right
                            && point.y >= body_rect.top
                            && point.y < body_rect.bottom
                        {
                            over_widget_area = true;
                            break;
                        }
                    }
                }
                if !over_widget_area {
                    over_widget_area = self.is_point_over_widget_chrome(point);
                }
                if !over_widget_area && self.general_settings.double_click_hide_desktop {
                    self.toggle_desktop_icons_visibility();
                }
                LRESULT(0)
            }
            0x0202 => {
                // WM_LBUTTONUP
                let point = client_point_from_lparam(lparam.0);
                if self.desktop_icons_hidden
                    && !self.is_point_on_retained_element(point)
                    && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() }
                        != self.hwnd
                    && !self.mouse_down
                    && !self.drag_session.is_active()
                    && self.widget_action == WidgetAction::None
                    && !self.lua_widget_panel_mouse_down
                {
                    return LRESULT(0);
                }
                unsafe { self.on_left_button_up(wparam, lparam) };
                self.invalidate_floating_dock_window(true);
                LRESULT(0)
            }
            0x0207 => {
                // WM_MBUTTONDOWN
                let point = client_point_from_lparam(lparam.0);
                if self.desktop_icons_hidden && !self.is_point_on_retained_element(point) {
                    return LRESULT(0);
                }
                unsafe { self.on_middle_button_down(wparam, lparam) };
                LRESULT(0)
            }
            0x0208 => {
                // WM_MBUTTONUP
                let point = client_point_from_lparam(lparam.0);
                if self.desktop_icons_hidden
                    && !self.is_point_on_retained_element(point)
                    && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() }
                        != self.hwnd
                    && !self.mouse_down
                    && !self.middle_button_widget_move
                    && self.widget_action == WidgetAction::None
                {
                    return LRESULT(0);
                }
                unsafe { self.on_middle_button_up(wparam, lparam) };
                LRESULT(0)
            }
            0x020A => {
                // WM_MOUSEWHEEL
                let mut point = client_point_from_lparam(lparam.0);
                if self.desktop_icons_hidden {
                    unsafe {
                        let _ =
                            windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut point);
                    }
                    if !self.is_point_on_retained_element(point) {
                        return LRESULT(0);
                    }
                }
                unsafe { self.on_mouse_wheel(wparam.0, lparam.0) };
                LRESULT(0)
            }
            0x0205 => {
                // WM_RBUTTONUP
                let point = client_point_from_lparam(lparam.0);
                if self.desktop_icons_hidden && !self.is_point_on_retained_element(point) {
                    self.show_hidden_hint();
                    return LRESULT(0);
                }
                self.on_right_button_up(lparam.0);
                LRESULT(0)
            }
            0x02A3 => {
                // WM_MOUSELEAVE
                unsafe { self.on_mouse_leave() };
                LRESULT(0)
            }
            0x0100 => {
                // WM_KEYDOWN
                if self
                    .widget_engine
                    .as_mut()
                    .is_some_and(|engine| engine.handle_host_input_key(wparam.0 as u32))
                {
                    // SAFETY: parks the IME at the host input position.
                    unsafe { self.update_host_input_ime_position() };
                    return LRESULT(0);
                }
                self.on_key_down(wparam.0);
                LRESULT(0)
            }
            0x0101 => {
                // WM_KEYUP
                self.refresh_drag_hint_from_keyboard();
                LRESULT(0)
            }
            0x0102 => {
                // WM_CHAR
                if let Ok(unit) = u16::try_from(wparam.0) {
                    if self
                        .widget_engine
                        .as_mut()
                        .is_some_and(|engine| engine.handle_host_input_char(unit))
                    {
                        // SAFETY: parks the IME at the host input position.
                        unsafe { self.update_host_input_ime_position() };
                        return LRESULT(0);
                    }
                }
                let character = u32::try_from(wparam.0)
                    .ok()
                    .and_then(|value| u16::try_from(value).ok())
                    .and_then(|value| char::from_u32(u32::from(value)));
                if let Some(character) = character {
                    if character >= '\u{20}' && character != '\u{7F}' {
                        self.handle_search_char(character);
                    }
                }
                LRESULT(0)
            }
            crate::constants::SHELL_FILE_OPERATION_COMPLETED_MESSAGE => {
                self.on_shell_file_operation_completed(lparam.0);
                LRESULT(0)
            }
            crate::constants::COMMIT_RENAME_MESSAGE => {
                self.rename_commit_pending = false;
                self.commit_rename(wparam.0 != 0);
                LRESULT(0)
            }
            crate::constants::ROTATION_APPLY_MESSAGE => {
                // Wallpaper rotation thread posts a heap path; the main
                // thread applies it and frees the box.
                let path = unsafe { Box::from_raw(wparam.0 as *mut String) };
                if let Some(window) = self.settings_window.as_mut() {
                    window.apply_rotated_wallpaper(&path);
                }
                LRESULT(0)
            }
            crate::constants::ISLAND_REFRESH_MESSAGE => {
                self.island_tick();
                LRESULT(0)
            }
            crate::constants::SHELL_CHANGE_MESSAGE => {
                if self.shell_file_operation_in_flight > 0 {
                    // Shell copy/move/delete progress dialogs are owned by the
                    // control window and can emit WM_TIMER ids of their own.
                    // Defer desktop refreshes until the operation finishes so
                    // the overlay UI thread stays responsive during the copy.
                    self.shell_change_deferred = true;
                } else {
                    // SAFETY: debounce timer owned by the overlay window.
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(
                            Some(hwnd),
                            crate::constants::SHELL_CHANGE_TIMER_ID,
                            crate::constants::SHELL_CHANGE_DEBOUNCE_MS,
                            None,
                        );
                    }
                }
                LRESULT(0)
            }
            0x007E => {
                // WM_DISPLAYCHANGE
                self.schedule_display_topology_refresh();
                LRESULT(0)
            }
            0x0219 => {
                // WM_DEVICECHANGE
                let event = wparam.0 as u32;
                if matches!(event, 0x0007 | 0x0018 | 0x8000 | 0x8004) {
                    self.schedule_display_topology_refresh();
                }
                LRESULT(1)
            }
            WM_DESTROY => {
                if self.input_hwnd == hwnd {
                    self.input_hwnd = HWND::default();
                }
                self.on_destroy();
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    /// Dispatches the independent input window messages.
    pub(crate) unsafe fn handle_input_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            0x0087 => {
                // WM_GETDLGCODE
                LRESULT(0x0004 | 0x0100) // DLGC_WANTALLKEYS | DLGC_WANTARROWS
            }
            0x0084 => {
                // WM_NCHITTEST
                LRESULT(-1) // HTTRANSPARENT
            }
            0x010D => {
                // WM_IME_STARTCOMPOSITION
                if unsafe { self.handle_ime_start_composition(hwnd) } {
                    return LRESULT(0);
                }
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
            0x010F => {
                // WM_IME_COMPOSITION
                if unsafe { self.handle_ime_composition(hwnd, lparam) } {
                    return LRESULT(0);
                }
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
            0x010E => {
                // WM_IME_ENDCOMPOSITION
                if unsafe { self.handle_ime_end_composition(hwnd) } {
                    return LRESULT(0);
                }
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
            0x0100 => {
                // WM_KEYDOWN
                if self
                    .widget_engine
                    .as_mut()
                    .is_some_and(|engine| engine.handle_host_input_key(wparam.0 as u32))
                {
                    unsafe { self.update_host_input_ime_position() };
                    return LRESULT(0);
                }
                self.on_key_down(wparam.0);
                unsafe { self.update_host_input_ime_position() };
                LRESULT(0)
            }
            0x0102 => {
                // WM_CHAR
                if let Ok(unit) = u16::try_from(wparam.0) {
                    if self
                        .widget_engine
                        .as_mut()
                        .is_some_and(|engine| engine.handle_host_input_char(unit))
                    {
                        unsafe { self.update_host_input_ime_position() };
                        return LRESULT(0);
                    }
                }
                let character = u32::try_from(wparam.0)
                    .ok()
                    .and_then(|value| u16::try_from(value).ok())
                    .and_then(|value| char::from_u32(u32::from(value)));
                if let Some(character) = character {
                    if character >= '\u{20}' && character != '\u{7F}' {
                        self.handle_search_char(character);
                        unsafe { self.update_host_input_ime_position() };
                    }
                }
                LRESULT(0)
            }
            0x0101 => {
                // WM_KEYUP
                self.refresh_drag_hint_from_keyboard();
                LRESULT(0)
            }
            0x0113 => {
                // WM_TIMER
                unsafe { self.on_timer(wparam.0, hwnd) };
                LRESULT(0)
            }
            0x0002 => {
                // WM_DESTROY
                if self.input_hwnd == hwnd {
                    self.input_hwnd = HWND::default();
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    /// Handles `WM_DESTROY`: persist the layout, drop the tray icon and quit.
    pub(crate) fn on_destroy(&mut self) {
        self.stop_shell_file_operation_worker();
        self.save_layout_slots();
        self.remove_tray_icon();
        unsafe { self.reset_desktop_window_resources() };
        if !self.control_hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.control_hwnd);
            }
        } else {
            unsafe { PostQuitMessage(0) };
        }
    }

    /// Requests a clean exit (`DesktopApp::RequestExit`).
    pub(crate) fn request_exit(&mut self) {
        if self.exit_requested {
            return;
        }
        self.exit_requested = true;
        self.stop_icon_loader();
        unsafe { self.restore_explorer_icons() };
        if !self.hwnd.0.is_null()
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
        {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.hwnd);
            }
            return;
        }
        self.save_layout_slots();
        self.remove_tray_icon();
        unsafe { self.reset_desktop_window_resources() };
        if !self.control_hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.control_hwnd);
            }
        } else {
            unsafe { PostQuitMessage(0) };
        }
    }
}

/// Converts a Rust string to a NUL-terminated UTF-16 buffer.
pub(crate) fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Borrows `text` as a Win32 wide string.
pub(crate) fn pcwstr(text: &[u16]) -> PCWSTR {
    PCWSTR(text.as_ptr())
}
