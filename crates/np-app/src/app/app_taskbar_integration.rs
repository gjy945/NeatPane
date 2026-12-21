//! Port of the legacy `src/app/app_taskbar_integration.cpp`.
//!
//! Dock foreground monitoring and Windows taskbar appearance integration.

use std::collections::HashMap;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;

use windows::core::{w, BOOL};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    VK_LWIN,
};
use windows::Win32::UI::Shell::{
    AppVisibility, IVirtualDesktopManager, SHAppBarMessage, VirtualDesktopManager, ABE_BOTTOM,
    ABM_GETTASKBARPOS, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, PostMessageW, SetCursorPos, CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_UNCLOAKED,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, GA_ROOT,
    GWL_EXSTYLE, GW_OWNER, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

use crate::app::desktop_app::DesktopApp;
use crate::constants::FOREGROUND_INTERACTION_CHANGED_MESSAGE;
use crate::dock_settings::{
    apply_system_taskbar_backdrop, is_system_taskbar_auto_hide_enabled,
    make_transparent_taskbar_appearance, DockPosition, DockSettings, SystemTaskbarDynamicRule,
    SystemTaskbarTargetAppearance, SystemTaskbarThemeMode,
};
use crate::personalization::{
    get_personalization_path, load_personalization, make_appearance_preset,
    PersonalizationSettings, APPEARANCE_PRESET_ACRYLIC_DARK, APPEARANCE_PRESET_ACRYLIC_LIGHT,
    APPEARANCE_PRESET_DARK, APPEARANCE_PRESET_GLASS_DARK, APPEARANCE_PRESET_GLASS_LIGHT,
    APPEARANCE_PRESET_LIGHT,
};
use crate::taskbar_dynamic::search_visibility_detector::SearchVisibilityDetector;

/// Legacy `SystemTaskbarWindowObservation`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SystemTaskbarWindowObservation {
    pub monitor: isize,
    pub maximized: bool,
}

/// Legacy `SystemTaskbarMonitorWindowState`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SystemTaskbarMonitorWindowState {
    pub visible: bool,
    pub maximized: bool,
}

pub(crate) static DOCK_FOREGROUND_WINDOW: AtomicIsize = AtomicIsize::new(0);
pub(crate) static DOCK_PREVIOUS_FOREGROUND_WINDOW: AtomicIsize = AtomicIsize::new(0);
pub(crate) static DOCK_FOREGROUND_CHANGED_TICK: AtomicU32 = AtomicU32::new(0);
pub(crate) static DOCK_FOREGROUND_NOTIFICATION_WINDOW: AtomicIsize = AtomicIsize::new(0);
pub(crate) static SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK: AtomicU32 = AtomicU32::new(0);
pub(crate) static DOCK_WINDOW_LIST_CHANGED_TICK: AtomicU32 = AtomicU32::new(0);

static SYSTEM_TASKBAR_WINDOW_OBSERVATIONS: Mutex<
    Option<HashMap<isize, SystemTaskbarWindowObservation>>,
> = Mutex::new(None);

fn tick() -> u32 {
    // SAFETY: the tick counter has no preconditions.
    unsafe { GetTickCount() }
}

fn window_class_name(window: HWND) -> String {
    let mut class_name = [0u16; 96];
    // SAFETY: the buffer is 96 writable UTF-16 units.
    let length = unsafe { GetClassNameW(window, &mut class_name) };
    String::from_utf16_lossy(&class_name[..length.max(0) as usize])
}

/// Legacy `IsSystemTaskbarCandidateWindow`.
pub(crate) fn is_system_taskbar_candidate_window(
    window: HWND,
    virtual_desktop_manager: Option<&IVirtualDesktopManager>,
) -> bool {
    if window.0.is_null()
        // SAFETY: window handle queries only.
        || unsafe { GetAncestor(window, GA_ROOT) } != window
        || !unsafe { IsWindowVisible(window) }.as_bool()
        || unsafe { IsIconic(window) }.as_bool()
    {
        return false;
    }

    let mut process_id = 0u32;
    // SAFETY: the process id output is writable.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
    if process_id == 0 || process_id == unsafe { GetCurrentProcessId() } {
        return false;
    }

    let class_name = window_class_name(window);
    if [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
    ]
    .iter()
    .any(|name| class_name.eq_ignore_ascii_case(name))
    {
        return false;
    }

    // SAFETY: plain extended-style query.
    let extended_style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
    if (extended_style & WS_EX_TOOLWINDOW.0 as isize) != 0
        || (unsafe { GetWindow(window, GW_OWNER) }.is_ok()
            && (extended_style & WS_EX_APPWINDOW.0 as isize) == 0)
    {
        return false;
    }

    let mut cloaked = 0u32;
    // SAFETY: the attribute output matches `DWMWA_CLOAKED`.
    let cloaked_queried = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok();
    if cloaked_queried && cloaked != 0 {
        return false;
    }

    if let Some(manager) = virtual_desktop_manager {
        // SAFETY: the manager interface is live for the call.
        if let Ok(on_current_desktop) = unsafe { manager.IsWindowOnCurrentVirtualDesktop(window) } {
            if !on_current_desktop.as_bool() {
                return false;
            }
        }
    }
    true
}

/// Legacy `IsSystemTaskbarShellUiWindow`.
pub(crate) fn is_system_taskbar_shell_ui_window(window: HWND) -> bool {
    if window.0.is_null() {
        return false;
    }
    let class_name = window_class_name(window);
    if class_name.eq_ignore_ascii_case("ControlCenterWindow")
        || class_name.eq_ignore_ascii_case("WindowsDashboard")
    {
        return true;
    }

    let mut process_id = 0u32;
    // SAFETY: the process id output is writable.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
    if process_id == 0 {
        return false;
    }

    // SAFETY: the process handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) };
    let Ok(process) = process else {
        return false;
    };
    let mut path = [0u16; windows::Win32::Foundation::MAX_PATH as usize];
    let mut path_length = path.len() as u32;
    // SAFETY: the path buffer is writable and correctly sized.
    let queried = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path.as_mut_ptr()),
            &mut path_length,
        )
        .is_ok()
    };
    // SAFETY: the handle came from `OpenProcess`.
    unsafe {
        let _ = CloseHandle(process);
    }
    if !queried {
        return false;
    }

    let full_path = String::from_utf16_lossy(&path[..path_length as usize]);
    let file_name = full_path.rsplit('\\').next().unwrap_or(full_path.as_str());
    file_name.eq_ignore_ascii_case("SearchHost.exe")
        || file_name.eq_ignore_ascii_case("SearchApp.exe")
        || file_name.eq_ignore_ascii_case("WidgetBoard.exe")
        || (file_name.eq_ignore_ascii_case("ShellExperienceHost.exe")
            && class_name.eq_ignore_ascii_case("Windows.UI.Core.CoreWindow"))
}

fn append_system_taskbar_window(windows: &mut Vec<HWND>, window: HWND) {
    if window.0.is_null() || !unsafe { IsWindow(Some(window)) }.as_bool() {
        return;
    }
    let class_name = window_class_name(window);
    if !class_name.eq_ignore_ascii_case("Shell_TrayWnd")
        && !class_name.eq_ignore_ascii_case("Shell_SecondaryTrayWnd")
    {
        return;
    }
    if !windows.contains(&window) {
        windows.push(window);
    }
}

struct WindowStateEnumerationContext {
    virtual_desktop_manager: *const IVirtualDesktopManager,
    states: *mut HashMap<isize, SystemTaskbarMonitorWindowState>,
    observations: *mut HashMap<isize, SystemTaskbarWindowObservation>,
}

unsafe extern "system" fn enum_system_taskbar_state_windows(
    window: HWND,
    parameter: LPARAM,
) -> BOOL {
    // SAFETY: `parameter` points at the caller's context for this call.
    let context = unsafe { &mut *(parameter.0 as *mut WindowStateEnumerationContext) };
    // SAFETY: the pointer is either null or a live manager for this call.
    let virtual_desktop_manager = unsafe { context.virtual_desktop_manager.as_ref() };
    if !is_system_taskbar_candidate_window(window, virtual_desktop_manager) {
        return BOOL::from(true);
    }
    // SAFETY: plain monitor query.
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONULL) };
    if monitor.is_invalid() {
        return BOOL::from(true);
    }
    // SAFETY: both maps outlive the synchronous enumeration.
    unsafe {
        (*context.observations).insert(
            window.0 as isize,
            SystemTaskbarWindowObservation {
                monitor: monitor.0 as isize,
                maximized: IsZoomed(window).as_bool(),
            },
        );
        let state = (*context.states).entry(monitor.0 as isize).or_default();
        state.visible = true;
        if IsZoomed(window).as_bool() {
            state.maximized = true;
        }
    }
    BOOL::from(true)
}

struct SystemTaskbarEnumerationContext {
    windows: Vec<HWND>,
}

unsafe extern "system" fn enum_system_taskbar_windows(window: HWND, parameter: LPARAM) -> BOOL {
    let class_name = window_class_name(window);
    if class_name.eq_ignore_ascii_case("Shell_TrayWnd")
        || class_name.eq_ignore_ascii_case("Shell_SecondaryTrayWnd")
    {
        // SAFETY: `parameter` points at the caller's context for this call.
        let context = unsafe { &mut *(parameter.0 as *mut SystemTaskbarEnumerationContext) };
        if !context.windows.contains(&window) {
            context.windows.push(window);
        }
    }
    BOOL::from(true)
}

impl DesktopApp {
    /// Legacy `StartDockForegroundMonitor`.
    pub(crate) unsafe fn start_dock_foreground_monitor(&mut self) {
        let notification = if !self.control_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.control_hwnd)) }.as_bool()
        {
            self.control_hwnd
        } else {
            self.hwnd
        };
        DOCK_FOREGROUND_NOTIFICATION_WINDOW.store(notification.0 as isize, Ordering::Relaxed);
        if !self.dock_foreground_event_hook.0.is_null() {
            return;
        }
        // SAFETY: plain foreground query.
        let foreground = unsafe { GetForegroundWindow() };
        DOCK_FOREGROUND_WINDOW.store(foreground.0 as isize, Ordering::Relaxed);
        DOCK_PREVIOUS_FOREGROUND_WINDOW.store(0, Ordering::Relaxed);
        DOCK_FOREGROUND_CHANGED_TICK.store(tick(), Ordering::Relaxed);
        // SAFETY: installs the out-of-context hook for this thread's queue.
        self.dock_foreground_event_hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(Self::dock_foreground_win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };

        let mut add_hook = |first: u32, last: u32| {
            // SAFETY: installs an out-of-context hook for this thread's queue.
            let hook = unsafe {
                SetWinEventHook(
                    first,
                    last,
                    None,
                    Some(Self::dock_foreground_win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                )
            };
            if !hook.0.is_null() {
                self.system_taskbar_window_event_hooks.push(hook);
            }
        };
        add_hook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND);
        add_hook(EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE);
        add_hook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE);
        add_hook(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED);
        drop(add_hook);

        self.restart_system_taskbar_shell_visibility_detectors();
        SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK.fetch_add(1, Ordering::Relaxed);
        DOCK_WINDOW_LIST_CHANGED_TICK.fetch_add(1, Ordering::Relaxed);
    }

    /// Legacy `RestartSystemTaskbarShellVisibilityDetectors`.
    pub(crate) fn restart_system_taskbar_shell_visibility_detectors(&mut self) {
        self.taskbar_app_visibility = None;
        self.taskbar_app_visibility_attempted = false;
        self.taskbar_search_visibility =
            Some(SearchVisibilityDetector::new(Some(Box::new(|| {
                SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK.fetch_add(1, Ordering::Relaxed);
            }))));
    }

    /// Legacy `StopDockForegroundMonitor`.
    pub(crate) unsafe fn stop_dock_foreground_monitor(&mut self) {
        DOCK_FOREGROUND_NOTIFICATION_WINDOW.store(0, Ordering::Relaxed);
        if !self.dock_foreground_event_hook.0.is_null() {
            // SAFETY: unhooks the handle installed above.
            unsafe {
                let _ = UnhookWinEvent(self.dock_foreground_event_hook);
            }
            self.dock_foreground_event_hook = HWINEVENTHOOK::default();
        }
        for hook in self.system_taskbar_window_event_hooks.drain(..) {
            if !hook.0.is_null() {
                // SAFETY: unhooks the handle installed above.
                unsafe {
                    let _ = UnhookWinEvent(hook);
                }
            }
        }
        DOCK_FOREGROUND_WINDOW.store(0, Ordering::Relaxed);
        DOCK_PREVIOUS_FOREGROUND_WINDOW.store(0, Ordering::Relaxed);
        DOCK_FOREGROUND_CHANGED_TICK.store(0, Ordering::Relaxed);
        SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK.store(0, Ordering::Relaxed);
        DOCK_WINDOW_LIST_CHANGED_TICK.store(0, Ordering::Relaxed);
        self.system_taskbar_window_state_observed_tick = 0;
        self.system_taskbar_window_scan_tick = 0;
        {
            let mut guard = SYSTEM_TASKBAR_WINDOW_OBSERVATIONS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(observations) = guard.as_mut() {
                observations.clear();
            }
        }
        self.dock_running_windows_foreground_tick = 0;
        self.desktop_hover_foreground_observed_tick = 0;
        self.dock_running_windows_state_tick = 0;
        self.dock_running_windows_refresh_tick = 0;
        self.system_taskbar_monitor_window_states.clear();
        self.system_taskbar_windows.clear();
        self.taskbar_app_visibility = None;
        self.taskbar_app_visibility_attempted = false;
        self.taskbar_search_visibility = None;
    }

    /// Legacy `IsSystemTaskbarHookRequired`.
    #[must_use]
    pub(crate) fn is_system_taskbar_hook_required(&self, settings: &DockSettings) -> bool {
        fn rule_needs_hook(rule: &SystemTaskbarDynamicRule) -> bool {
            rule.enabled && rule.theme_mode != SystemTaskbarThemeMode::Native
        }
        settings.system_taskbar_backdrop_enabled
            || rule_needs_hook(&settings.system_taskbar_visible_window)
            || rule_needs_hook(&settings.system_taskbar_maximized_window)
            || rule_needs_hook(&settings.system_taskbar_shell_ui)
    }

    /// Legacy `ResolveSystemTaskbarAppearance`.
    #[must_use]
    pub(crate) fn resolve_system_taskbar_appearance(
        &self,
        settings: &DockSettings,
    ) -> PersonalizationSettings {
        let mut result = if settings.system_taskbar_follow_personalization {
            match self.settings_window.as_ref() {
                Some(window) => window.personalization_.clone(),
                None => settings.system_taskbar_appearance.clone(),
            }
        } else {
            settings.system_taskbar_appearance.clone()
        };
        if settings.system_taskbar_content_theme >= 0 {
            result.content_theme = settings.system_taskbar_content_theme;
        } else if !settings.system_taskbar_follow_personalization
            && settings.system_taskbar_appearance.background_preset
                != crate::personalization::APPEARANCE_PRESET_CUSTOM
        {
            result.content_theme =
                make_appearance_preset(settings.system_taskbar_appearance.background_preset)
                    .content_theme;
        }
        result
    }

    /// Legacy `ResolveSystemTaskbarDynamicAppearance`.
    #[must_use]
    pub(crate) fn resolve_system_taskbar_dynamic_appearance(
        &self,
        rule: &SystemTaskbarDynamicRule,
    ) -> PersonalizationSettings {
        let mut result = match rule.theme_mode {
            SystemTaskbarThemeMode::FollowGlobal => match self.settings_window.as_ref() {
                Some(window) => window.personalization_.clone(),
                None => {
                    let mut resolved = PersonalizationSettings::dark_preset();
                    load_personalization(&get_personalization_path(), &mut resolved, None);
                    resolved
                }
            },
            SystemTaskbarThemeMode::Dark => make_appearance_preset(APPEARANCE_PRESET_DARK),
            SystemTaskbarThemeMode::Light => make_appearance_preset(APPEARANCE_PRESET_LIGHT),
            SystemTaskbarThemeMode::GlassDark => {
                make_appearance_preset(APPEARANCE_PRESET_GLASS_DARK)
            }
            SystemTaskbarThemeMode::GlassLight => {
                make_appearance_preset(APPEARANCE_PRESET_GLASS_LIGHT)
            }
            SystemTaskbarThemeMode::AcrylicDark => {
                make_appearance_preset(APPEARANCE_PRESET_ACRYLIC_DARK)
            }
            SystemTaskbarThemeMode::AcrylicLight => {
                make_appearance_preset(APPEARANCE_PRESET_ACRYLIC_LIGHT)
            }
            SystemTaskbarThemeMode::Transparent => make_transparent_taskbar_appearance(),
            SystemTaskbarThemeMode::Custom => rule.appearance.clone(),
            SystemTaskbarThemeMode::Native => PersonalizationSettings::dark_preset(),
        };
        if rule.content_theme >= 0 {
            result.content_theme = rule.content_theme;
        }
        result
    }

    /// Legacy `RefreshSystemTaskbarWindowState`.
    pub(crate) fn refresh_system_taskbar_window_state(&mut self) -> bool {
        let previous_states = self.system_taskbar_monitor_window_states.clone();
        let previous_shell_ui_active = self.system_taskbar_shell_ui_active;
        let previous_shell_ui_monitor = self.system_taskbar_shell_ui_monitor;
        self.system_taskbar_monitor_window_states.clear();

        // SAFETY: COM is initialized for this UI thread by `run`.
        let virtual_desktop_manager: Option<IVirtualDesktopManager> =
            unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER).ok() };

        let mut observations: HashMap<isize, SystemTaskbarWindowObservation> = HashMap::new();
        let mut context = WindowStateEnumerationContext {
            virtual_desktop_manager: virtual_desktop_manager
                .as_ref()
                .map_or(std::ptr::null(), |manager| {
                    manager as *const IVirtualDesktopManager
                }),
            states: &mut self.system_taskbar_monitor_window_states,
            observations: &mut observations,
        };
        // SAFETY: the callback only touches the structures the context references.
        let _ = unsafe {
            EnumWindows(
                Some(enum_system_taskbar_state_windows),
                LPARAM(&mut context as *mut WindowStateEnumerationContext as isize),
            )
        };
        {
            let mut guard = SYSTEM_TASKBAR_WINDOW_OBSERVATIONS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = Some(observations);
        }

        let mut launcher_visible = false;
        if !self.taskbar_app_visibility_attempted {
            self.taskbar_app_visibility_attempted = true;
            // SAFETY: COM is initialized for this UI thread by `run`.
            self.taskbar_app_visibility =
                unsafe { CoCreateInstance(&AppVisibility, None, CLSCTX_INPROC_SERVER).ok() };
        }
        if let Some(visibility) = self.taskbar_app_visibility.as_ref() {
            // SAFETY: the interface is live for the call.
            if let Ok(visible) = unsafe { visibility.IsLauncherVisible() } {
                launcher_visible = visible.as_bool();
            }
        }

        // SAFETY: plain foreground query.
        let foreground = unsafe { GetForegroundWindow() };
        // ShellViewCoordinator is the preferred event source. On newer Windows
        // 11 builds it may keep reporting Hidden for Search and the system
        // sidebars, so retain their foreground identities as a narrow fallback.
        let shell_view_visible = self
            .taskbar_search_visibility
            .as_ref()
            .is_some_and(SearchVisibilityDetector::is_visible)
            || is_system_taskbar_shell_ui_window(foreground);
        self.system_taskbar_shell_ui_active = launcher_visible || shell_view_visible;
        self.system_taskbar_shell_ui_monitor = if self.system_taskbar_shell_ui_active {
            // SAFETY: plain monitor query.
            unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTOPRIMARY) }.0 as isize
        } else {
            0
        };
        self.system_taskbar_window_state_observed_tick =
            SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK.load(Ordering::Relaxed);

        let states_equal = previous_states.len() == self.system_taskbar_monitor_window_states.len()
            && previous_states.iter().all(|(monitor, state)| {
                self.system_taskbar_monitor_window_states
                    .get(monitor)
                    .is_some_and(|found| {
                        found.visible == state.visible && found.maximized == state.maximized
                    })
            });
        !states_equal
            || previous_shell_ui_active != self.system_taskbar_shell_ui_active
            || previous_shell_ui_monitor != self.system_taskbar_shell_ui_monitor
    }

    /// Legacy `RefreshSystemTaskbarAppearance`.
    pub(crate) fn refresh_system_taskbar_appearance(
        &mut self,
        force_window_scan: bool,
        skip_unchanged_window_state: bool,
    ) -> bool {
        let hook_required = self.is_system_taskbar_hook_required(&self.dock_settings);
        if !hook_required {
            let appearance = self.resolve_system_taskbar_appearance(&self.dock_settings);
            apply_system_taskbar_backdrop(false, false, &appearance, &[]);
            self.system_taskbar_backdrop_refresh_tick = tick();
            return true;
        }

        let changed_tick = SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK.load(Ordering::Relaxed);
        if force_window_scan || changed_tick != self.system_taskbar_window_state_observed_tick {
            let window_state_changed = self.refresh_system_taskbar_window_state();
            self.system_taskbar_window_scan_tick = tick();
            if skip_unchanged_window_state && !window_state_changed {
                return false;
            }
        }

        let mut windows: Vec<HWND> = Vec::new();
        // Keep valid handles discovered before a shell surface temporarily
        // reparents every taskbar (Task View does this on all monitors).
        for taskbar in &self.system_taskbar_windows {
            append_system_taskbar_window(&mut windows, *taskbar);
        }
        // Shell surfaces temporarily reparent the primary taskbar while Start,
        // Search or Task View is open. It then disappears from EnumWindows even
        // though Shell_TrayWnd remains valid and visible. Always seed it directly.
        // SAFETY: plain window lookup.
        let primary = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.unwrap_or_default();
        append_system_taskbar_window(&mut windows, primary);
        let mut context = SystemTaskbarEnumerationContext { windows };
        // SAFETY: the callback only touches the context vector for this call.
        let _ = unsafe {
            EnumWindows(
                Some(enum_system_taskbar_windows),
                LPARAM(&mut context as *mut SystemTaskbarEnumerationContext as isize),
            )
        };
        self.system_taskbar_windows = context.windows;

        let default_appearance = self.resolve_system_taskbar_appearance(&self.dock_settings);
        let mut targets = Vec::with_capacity(self.system_taskbar_windows.len());
        for taskbar in &self.system_taskbar_windows {
            // SAFETY: plain monitor query.
            let monitor = unsafe { MonitorFromWindow(*taskbar, MONITOR_DEFAULTTONULL) }.0 as isize;
            let state = self
                .system_taskbar_monitor_window_states
                .get(&monitor)
                .copied()
                .unwrap_or_default();

            let selected_rule = if self.dock_settings.system_taskbar_shell_ui.enabled
                && (self.system_taskbar_task_view_active
                    || (self.system_taskbar_shell_ui_active
                        && monitor == self.system_taskbar_shell_ui_monitor))
            {
                Some(&self.dock_settings.system_taskbar_shell_ui)
            } else if self.dock_settings.system_taskbar_maximized_window.enabled && state.maximized
            {
                Some(&self.dock_settings.system_taskbar_maximized_window)
            } else if self.dock_settings.system_taskbar_visible_window.enabled && state.visible {
                Some(&self.dock_settings.system_taskbar_visible_window)
            } else {
                None
            };

            let mut target = SystemTaskbarTargetAppearance {
                taskbar: *taskbar,
                ..Default::default()
            };
            if let Some(rule) = selected_rule {
                target.enabled = rule.theme_mode != SystemTaskbarThemeMode::Native;
                target.appearance = self.resolve_system_taskbar_dynamic_appearance(rule);
            } else {
                target.enabled = self.dock_settings.system_taskbar_backdrop_enabled;
                target.appearance = default_appearance.clone();
            }
            targets.push(target);
        }

        apply_system_taskbar_backdrop(
            true,
            self.dock_settings.system_taskbar_backdrop_enabled,
            &default_appearance,
            &targets,
        );
        self.system_taskbar_backdrop_refresh_tick = tick();
        true
    }

    /// Legacy `UpdateSystemTaskbarRevealGuard`.
    pub(crate) fn update_system_taskbar_reveal_guard(&mut self) {
        if !self.general_settings.dock_enabled
            || !self.dock_settings.system_taskbar_auto_hide
            || self.dock_settings.edge_attached
            || self.dock_settings.position != DockPosition::Bottom
        {
            return;
        }

        const REVEAL_GUARD_PIXELS: i32 = 6;
        let mut cursor = POINT::default();
        // SAFETY: the cursor output is writable.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            return;
        }
        // SAFETY: plain monitor query.
        let cursor_monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        let mut cursor_monitor_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the monitor info structure is writable and correctly sized.
        if cursor_monitor.is_invalid()
            || !unsafe { GetMonitorInfoW(cursor_monitor, &mut cursor_monitor_info) }.as_bool()
            || cursor.y < cursor_monitor_info.rcMonitor.bottom - REVEAL_GUARD_PIXELS
        {
            return;
        }

        if !is_system_taskbar_auto_hide_enabled() {
            return;
        }

        let mut taskbar_position = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        // SAFETY: the appbar structure is writable and correctly sized.
        if unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut taskbar_position) } == 0
            || taskbar_position.uEdge != ABE_BOTTOM
        {
            return;
        }

        if self.hwnd.0.is_null() {
            return;
        }

        let mut screen = RECT::default();
        let mut found_protected_dock = false;
        for container in &self.dock_container_ptrs {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock container pointers reference live `DockContainer`s.
            let dock = unsafe {
                &**container as *const dyn crate::core::container::Container
                    as *const crate::core::dock::DockContainer
            };
            // SAFETY: the dock lives in the runtime tree.
            let bounds = unsafe { (*dock).get_bounds() };
            let mut top_left = POINT {
                x: bounds.left,
                y: bounds.top,
            };
            let mut bottom_right = POINT {
                x: bounds.right,
                y: bounds.bottom,
            };
            // SAFETY: the overlay window is valid here.
            if !unsafe { ClientToScreen(self.hwnd, &mut top_left) }.as_bool()
                || !unsafe { ClientToScreen(self.hwnd, &mut bottom_right) }.as_bool()
            {
                continue;
            }
            let candidate = RECT {
                left: top_left.x,
                top: top_left.y,
                right: bottom_right.x,
                bottom: bottom_right.y,
            };
            let center = POINT {
                x: (candidate.left + candidate.right) / 2,
                y: (candidate.top + candidate.bottom) / 2,
            };
            let mut monitor_info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: plain monitor queries.
            let monitor = unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST) };
            if monitor.is_invalid()
                || monitor != cursor_monitor
                || !unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool()
            {
                continue;
            }
            if cursor.x < candidate.left
                || cursor.x >= candidate.right
                || cursor.y < candidate.top
                || cursor.y >= monitor_info.rcMonitor.bottom
            {
                continue;
            }
            screen = monitor_info.rcMonitor;
            found_protected_dock = true;
            break;
        }
        if !found_protected_dock {
            return;
        }

        let guarded_edge_top = screen.bottom - REVEAL_GUARD_PIXELS;
        if cursor.y >= guarded_edge_top {
            // SAFETY: moves the cursor away from the auto-hidden taskbar edge.
            unsafe {
                let _ = SetCursorPos(cursor.x, guarded_edge_top - 1);
            }
        }
    }

    /// Legacy `ToggleWindowsStartMenu`.
    pub(crate) fn toggle_windows_start_menu() {
        let press = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_LWIN,
                    wScan: 0,
                    dwFlags: KEYEVENTF_EXTENDEDKEY,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let release = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_LWIN,
                    wScan: 0,
                    dwFlags: KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let inputs = [press, release];
        // SAFETY: the input array is correctly sized and initialized.
        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }

    /// Legacy static `DockForegroundWinEventProc`.
    pub(crate) unsafe extern "system" fn dock_foreground_win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        window: HWND,
        object_id: i32,
        child_id: i32,
        _thread: u32,
        _time: u32,
    ) {
        if event == EVENT_SYSTEM_FOREGROUND && !window.0.is_null() {
            let previous = DOCK_FOREGROUND_WINDOW.swap(window.0 as isize, Ordering::Relaxed);
            if previous != window.0 as isize {
                DOCK_PREVIOUS_FOREGROUND_WINDOW.store(previous, Ordering::Relaxed);
                DOCK_FOREGROUND_CHANGED_TICK.store(tick(), Ordering::Relaxed);
                let target = DOCK_FOREGROUND_NOTIFICATION_WINDOW.load(Ordering::Relaxed);
                if target != 0 {
                    // SAFETY: posts a plain notification to the app window.
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(target as *mut core::ffi::c_void)),
                            FOREGROUND_INTERACTION_CHANGED_MESSAGE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
        }

        if event >= EVENT_OBJECT_CREATE
            && (object_id != OBJID_WINDOW.0 || child_id != CHILDID_SELF as i32)
        {
            return;
        }
        if event == EVENT_OBJECT_LOCATIONCHANGE {
            // SAFETY: window handle queries only.
            if window.0.is_null() || unsafe { GetAncestor(window, GA_ROOT) } != window {
                return;
            }
            let mut process_id = 0u32;
            // SAFETY: the process id output is writable.
            unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
            if process_id == 0 || process_id == unsafe { GetCurrentProcessId() } {
                return;
            }
            let class_name = window_class_name(window);
            if [
                "Progman",
                "WorkerW",
                "Shell_TrayWnd",
                "Shell_SecondaryTrayWnd",
            ]
            .iter()
            .any(|name| class_name.eq_ignore_ascii_case(name))
            {
                return;
            }
            // SAFETY: plain style/window queries.
            let extended_style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
            if (extended_style & WS_EX_TOOLWINDOW.0 as isize) != 0
                || (unsafe { GetWindow(window, GW_OWNER) }.is_ok()
                    && (extended_style & WS_EX_APPWINDOW.0 as isize) == 0)
            {
                return;
            }
            // SAFETY: window state queries.
            if !unsafe { IsWindowVisible(window) }.as_bool()
                || unsafe { IsIconic(window) }.as_bool()
            {
                return;
            }

            let observation = SystemTaskbarWindowObservation {
                // SAFETY: plain monitor query.
                monitor: unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONULL) }.0 as isize,
                // SAFETY: window state query.
                maximized: unsafe { IsZoomed(window) }.as_bool(),
            };
            let mut guard = SYSTEM_TASKBAR_WINDOW_OBSERVATIONS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let observations = guard.get_or_insert_with(HashMap::new);
            if observations.get(&(window.0 as isize)).is_some_and(|found| {
                found.monitor == observation.monitor && found.maximized == observation.maximized
            }) {
                return;
            }
            observations.insert(window.0 as isize, observation);
        }
        SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK.fetch_add(1, Ordering::Relaxed);
        let dock_window_list_changed = event == EVENT_SYSTEM_FOREGROUND
            || event == EVENT_SYSTEM_MINIMIZESTART
            || event == EVENT_SYSTEM_MINIMIZEEND
            || (EVENT_OBJECT_CREATE..=EVENT_OBJECT_HIDE).contains(&event)
            || event == EVENT_OBJECT_CLOAKED
            || event == EVENT_OBJECT_UNCLOAKED;
        if dock_window_list_changed {
            DOCK_WINDOW_LIST_CHANGED_TICK.fetch_add(1, Ordering::Relaxed);
        }
    }
}
