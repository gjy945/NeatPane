//! Port of the legacy `src/app/app_run.cpp`.
//!
//! Application bootstrap and top-level message loop.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    LocalFree, HINSTANCE, HLOCAL, HWND, LPARAM, LRESULT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::UpdateWindow;
use windows::Win32::System::Environment::GetCommandLineW;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::Controls::{InitCommonControlsEx, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::CommandLineToArgvW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetDesktopWindow, GetForegroundWindow,
    GetSystemMetrics, GetWindowThreadProcessId, IsWindow, IsWindowVisible, LoadCursorW,
    MsgWaitForMultipleObjectsEx, PeekMessageW, RegisterClassExW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, TranslateMessage, CS_DBLCLKS, IDC_ARROW, MSG,
    MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    CONTROL_WINDOW_CLASS_NAME, DESKTOP_HOST_WATCH_INTERVAL_MS, DESKTOP_HOST_WATCH_TIMER_ID,
    FLOATING_DOCK_WINDOW_CLASS_NAME, HINT_WINDOW_CLASS_NAME, INPUT_WINDOW_CLASS_NAME,
    RECYCLE_BIN_POLL_INTERVAL_MS, RECYCLE_BIN_POLL_TIMER_ID,
    TASKBAR_REVEAL_GUARD_INTERVAL_MS, TASKBAR_REVEAL_GUARD_TIMER_ID, WIDGET_REFRESH_INTERVAL_MS,
    WIDGET_REFRESH_TIMER_ID,
};
use crate::data_paths::{get_executable_directory_path, migrate_legacy_data_paths};
use crate::utils::{find_desktop_windows, write_diagnostic_log_entry, DiagnosticLogLevel};
use crate::widget_engine::WidgetEngine;

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pcwstr(text: &[u16]) -> PCWSTR {
    PCWSTR(text.as_ptr())
}

unsafe extern "system" fn default_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

impl DesktopApp {
    /// Legacy `Run`.
    ///
    /// # Safety
    /// Must be called on the thread that owns the application window classes;
    /// the `DesktopApp` must stay boxed for the whole message loop because the
    /// window procedure and core containers hold raw pointers to it.
    pub unsafe fn run(&mut self, instance: HINSTANCE, _show_command: i32) -> i32 {
        migrate_legacy_data_paths();
        write_diagnostic_log_entry("Run start", DiagnosticLogLevel::Info);

        // `--open-settings` opens the settings window after startup.
        {
            let mut argc = 0;
            let arguments = unsafe { CommandLineToArgvW(PCWSTR(GetCommandLineW().0), &mut argc) };
            if !arguments.is_null() {
                for index in 1..argc {
                    let argument = unsafe { *arguments.add(index as usize) };
                    let text = unsafe { argument.to_string().unwrap_or_default() };
                    if text == "--open-settings" {
                        self.show_settings_pending = true;
                        write_diagnostic_log_entry(
                            "--open-settings: settings will open on startup",
                            DiagnosticLogLevel::Info,
                        );
                        break;
                    }
                }
                unsafe {
                    let _ = LocalFree(Some(HLOCAL(arguments as *mut std::ffi::c_void)));
                }
            }
        }

        {
            let language_directory = get_executable_directory_path().join("lang");
            crate::l10n::init(&language_directory.to_string_lossy());
        }

        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

        let controls = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_WIN95_CLASSES,
        };
        unsafe {
            let _ = InitCommonControlsEx(&controls);
        }

        let ole_initialized = unsafe { OleInitialize(None) }.is_ok();
        write_diagnostic_log_entry(
            if ole_initialized {
                "OleInit ok"
            } else {
                "OleInit FAILED"
            },
            DiagnosticLogLevel::Info,
        );

        // Remember who owned the foreground before our windows exist. A
        // settings host that is shown and hidden during startup can otherwise
        // keep the foreground while invisible, which makes the wallpaper rules
        // treat every real app as "not focused" and never pause playback.
        let startup_foreground = unsafe { GetForegroundWindow() };

        if !self.scheduler.initialize() {
            write_diagnostic_log_entry(
                "UiAnimationScheduler initialization failed",
                DiagnosticLogLevel::Error,
            );
            unsafe { OleUninitialize() };
            return line!() as i32;
        }

        self.instance = instance;

        // Resolve the persisted desktop mode before touching Explorer's icons.
        self.load_general_settings_and_apply();

        self.desktop_windows = find_desktop_windows();
        if !self.desktop_windows.host.0.is_null()
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.desktop_windows.host))
                    .as_bool()
            }
        {
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                    self.desktop_windows.host,
                    Some(&mut self.desktop_host_explorer_process_id),
                );
            }
        }
        write_diagnostic_log_entry(
            &format!(
                "Desktop: progman={:?} defView={:?} listView={:?} host={:?}",
                self.desktop_windows.progman,
                self.desktop_windows.def_view,
                self.desktop_windows.list_view,
                self.desktop_windows.host
            ),
            DiagnosticLogLevel::Info,
        );
        if self.custom_desktop_visible {
            unsafe { self.hide_explorer_icons() };
            if !self.desktop_windows.list_view.0.is_null()
                && self.desktop_windows.list_view_was_visible
            {
                write_diagnostic_log_entry("Explorer icon layer hidden", DiagnosticLogLevel::Info);
            } else {
                write_diagnostic_log_entry(
                    "Explorer icon layer not found or already hidden",
                    DiagnosticLogLevel::Info,
                );
            }
        } else {
            write_diagnostic_log_entry(
                "Native desktop selected by persisted setting",
                DiagnosticLogLevel::Info,
            );
        }

        self.virtual_left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        self.virtual_top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        self.virtual_width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        self.virtual_height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        self.begin_icon_load_generation();
        crate::top_bar::taskbar::recover_stale_lease_at_startup();
        unsafe { self.load_dock_settings_and_apply(true) };
        self.load_layout_slots();
        self.update_layout_work_area(true);

        let parent = if !self.desktop_windows.host.0.is_null() {
            self.desktop_windows.host
        } else {
            unsafe { GetDesktopWindow() }
        };
        let mut origin = windows::Win32::Foundation::POINT {
            x: self.virtual_left,
            y: self.virtual_top,
        };
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(parent, &mut origin);
        }

        self.register_window_classes();
        let main_class = wide_z("NeatPaneWindow");
        let main_title = wide_z("NeatPane");
        let created = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED,
                pcwstr(&main_class),
                pcwstr(&main_title),
                WS_POPUP,
                self.virtual_left,
                self.virtual_top,
                self.virtual_width,
                self.virtual_height,
                None,
                None,
                Some(instance),
                Some(self as *mut Self as *const std::ffi::c_void),
            )
        };
        let Ok(window) = created else {
            write_diagnostic_log_entry("CreateWindow FAILED", DiagnosticLogLevel::Error);
            return line!() as i32;
        };
        self.hwnd = window;
        unsafe { self.attach_window_to_desktop_host(parent) };
        {
            let app_ptr = self.self_ptr.get();
            let mut preview = crate::dock_window_preview::DockWindowPreview::default();
            let activate_ptr = app_ptr;
            let close_ptr = app_ptr;
            let initialized = preview.initialize(
                instance,
                Some(Box::new(move |window| {
                    // SAFETY: preview callbacks run on the UI thread and the
                    // app outlives the preview.
                    let app = unsafe { &mut *activate_ptr };
                    app.activate_dock_window_from_preview_animated(window);
                })),
                Some(Box::new(move |window| {
                    // SAFETY: same UI-thread lifetime as above.
                    let app = unsafe { &mut *close_ptr };
                    app.close_dock_window_from_preview(window);
                })),
            );
            if initialized {
                self.dock_window_preview = Some(preview);
            }
        }
        if !unsafe { self.create_desktop_input_window(parent) } {
            write_diagnostic_log_entry("CreateInputWindow FAILED", DiagnosticLogLevel::Error);
            return line!() as i32;
        }
        write_diagnostic_log_entry("Window created", DiagnosticLogLevel::Info);
        write_diagnostic_log_entry(
            &format!(
                "Parent={parent:?} origin=({},{}) size={}x{} exStyle=0x{:08X}",
                origin.x,
                origin.y,
                self.virtual_width,
                self.virtual_height,
                unsafe {
                    windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                        self.hwnd,
                        windows::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE,
                    )
                } as u32
            ),
            DiagnosticLogLevel::Info,
        );

        if !unsafe { self.init_graphics() } {
            write_diagnostic_log_entry("InitGraphics FAILED", DiagnosticLogLevel::Error);
            return line!() as i32;
        }
        write_diagnostic_log_entry("InitGraphics ok", DiagnosticLogLevel::Info);
        {
            let mut transition =
                Box::new(crate::dock_window_transition::DockWindowTransition::new());
            let scheduler_ptr = std::ptr::from_mut(&mut self.scheduler);
            let initialized = transition.initialize(
                instance,
                scheduler_ptr,
                self.d2d_device.as_ref(),
                self.dcomp_device.as_ref(),
            );
            if initialized {
                self.dock_window_transition = Some(transition);
            }
        }

        // Control window: owns the tray icon and the desktop-host watchdog.
        let control_class = wide_z(CONTROL_WINDOW_CLASS_NAME);
        let control_title = wide_z("NeatPaneControl");
        let control = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                pcwstr(&control_class),
                pcwstr(&control_title),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                Some(self as *mut Self as *const std::ffi::c_void),
            )
        };
        if let Ok(control) = control {
            self.control_hwnd = control;
        }
        let restart_message = wide_z("TaskbarCreated");
        self.taskbar_restart_message = unsafe { RegisterWindowMessageW(pcwstr(&restart_message)) };
        let task_view_message = wide_z("NeatPane.Taskbar.Dynamic.TaskView.v1");
        self.system_taskbar_task_view_state_message =
            unsafe { RegisterWindowMessageW(pcwstr(&task_view_message)) };

        // DComp target and initial surface.
        {
            let Some(device) = self.dcomp_device.as_ref() else {
                write_diagnostic_log_entry(
                    "CreateTargetForHwnd FAILED (no DComp device)",
                    DiagnosticLogLevel::Error,
                );
                return line!() as i32;
            };
            let target = unsafe { device.CreateTargetForHwnd(self.hwnd, false) };
            let visual = unsafe { device.CreateVisual() };
            let (Ok(target), Ok(visual)) = (target, visual) else {
                write_diagnostic_log_entry("CreateTargetForHwnd FAILED", DiagnosticLogLevel::Error);
                return line!() as i32;
            };
            if let Err(error) = unsafe { target.SetRoot(&visual) } {
                write_diagnostic_log_entry(
                    &format!("CreateTargetForHwnd SetRoot FAILED {error}"),
                    DiagnosticLogLevel::Error,
                );
                return line!() as i32;
            }
            self.dcomp_target = Some(target);
            self.dcomp_visual = Some(visual);
            if let Err(error) = unsafe { self.create_or_resize_composition_surface() } {
                write_diagnostic_log_entry(
                    &format!("CreateCompositionSurface FAILED {error}"),
                    DiagnosticLogLevel::Error,
                );
                return line!() as i32;
            }
        }
        write_diagnostic_log_entry("Composition target ready", DiagnosticLogLevel::Info);
        if self.custom_desktop_visible {
            let initialized = self
                .desktop_backdrop_compositor
                .borrow_mut()
                .initialize(self.hwnd);
            if initialized {
                self.native_glass_panel_ready_logged = false;
                write_diagnostic_log_entry(
                    "Native desktop CompositionBackdropBrush initialized",
                    DiagnosticLogLevel::Info,
                );
            } else {
                let message = format!(
                    "Native desktop CompositionBackdropBrush unavailable: {}",
                    self.desktop_backdrop_compositor.borrow().last_error()
                );
                write_diagnostic_log_entry(&message, DiagnosticLogLevel::Info);
            }
        }

        self.load_category_settings_and_apply();
        self.reload_items_with_layout(false);
        self.register_shell_change_notifications();
        self.start_icon_loader();
        write_diagnostic_log_entry("LoadDesktopItems ok", DiagnosticLogLevel::Info);
        write_diagnostic_log_entry("Layout done", DiagnosticLogLevel::Info);
        write_diagnostic_log_entry("RebuildContainersAndItems ok", DiagnosticLogLevel::Info);

        if let Some(icon) = crate::utils::load_app_icon() {
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    self.hwnd,
                    windows::Win32::UI::WindowsAndMessaging::WM_SETICON,
                    Some(WPARAM(
                        windows::Win32::UI::WindowsAndMessaging::ICON_BIG as usize,
                    )),
                    Some(LPARAM(icon.0 as isize)),
                );
                windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    self.hwnd,
                    windows::Win32::UI::WindowsAndMessaging::WM_SETICON,
                    Some(WPARAM(
                        windows::Win32::UI::WindowsAndMessaging::ICON_SMALL as usize,
                    )),
                    Some(LPARAM(icon.0 as isize)),
                );
            }
        }

        unsafe { self.apply_floating_dock_summon() };

        unsafe {
            SetTimer(
                Some(self.hwnd),
                RECYCLE_BIN_POLL_TIMER_ID,
                RECYCLE_BIN_POLL_INTERVAL_MS,
                None,
            );
            self.start_recycle_bin_watcher();
            SetTimer(
                Some(self.control_hwnd),
                DESKTOP_HOST_WATCH_TIMER_ID,
                DESKTOP_HOST_WATCH_INTERVAL_MS,
                None,
            );
            SetTimer(
                Some(self.hwnd),
                WIDGET_REFRESH_TIMER_ID,
                WIDGET_REFRESH_INTERVAL_MS,
                None,
            );
            SetTimer(
                Some(self.hwnd),
                TASKBAR_REVEAL_GUARD_TIMER_ID,
                TASKBAR_REVEAL_GUARD_INTERVAL_MS,
                None,
            );
            self.start_dock_foreground_monitor();
        }

        unsafe {
            self.create_settings_window(instance);
        }
        // Legacy `SettingsWindow::Init` restores the persisted dynamic
        // wallpaper on every launch; the port only did so from the tray menu.
        crate::wallpaper::video_wallpaper_player::DynamicWallpaperManager::restore_on_startup(
            Some(instance),
            self.d3d_device.as_ref(),
        );
        unsafe {
            let foreground = GetForegroundWindow();
            let mut foreground_pid = 0u32;
            if !foreground.0.is_null() {
                GetWindowThreadProcessId(foreground, Some(&mut foreground_pid));
            }
            let own_pid = windows::Win32::System::Threading::GetCurrentProcessId();
            if foreground_pid == own_pid
                && !IsWindowVisible(foreground).as_bool()
                && !startup_foreground.0.is_null()
                && IsWindow(Some(startup_foreground)).as_bool()
                && IsWindowVisible(startup_foreground).as_bool()
            {
                let mut startup_pid = 0u32;
                GetWindowThreadProcessId(startup_foreground, Some(&mut startup_pid));
                if startup_pid != own_pid {
                    let _ = SetForegroundWindow(startup_foreground);
                }
            }
        }
        self.widget_engine = Some(Box::new(WidgetEngine::new()));
        if let Some(engine) = self.widget_engine.as_mut() {
            let engine_ptr: *mut WidgetEngine = &mut **engine;
            if let Some(window) = self.settings_window.as_mut() {
                window.set_widget_engine(engine_ptr);
            }
            let app_ptr = self.self_ptr.get();
            if !app_ptr.is_null() {
                engine.set_timer_host_callbacks(
                    Box::new(move |widget_id, interval_ms| {
                        // SAFETY: `self_ptr` addresses the boxed app for the
                        // whole message loop.
                        let app = unsafe { &mut *app_ptr };
                        let widget_id = widget_id.to_owned();
                        app.scheduler.schedule_interval(
                            interval_ms,
                            Some(Box::new(move |token| {
                                // SAFETY: same stable app pointer.
                                let app = unsafe { &mut *app_ptr };
                                if let Some(engine) = app.widget_engine.as_mut() {
                                    engine.on_widget_timer(&widget_id, token);
                                }
                            })),
                        )
                    }),
                    Box::new(move |token| {
                        // SAFETY: same stable app pointer.
                        let app = unsafe { &mut *app_ptr };
                        app.scheduler.cancel(token);
                    }),
                );
                engine.set_desktop_host(crate::widget_engine::DesktopHost {
                    items: Some(std::rc::Rc::new(move || {
                        // SAFETY: same stable app pointer.
                        let app = unsafe { &*app_ptr };
                        app.build_lua_desktop_snapshot(false)
                    })),
                    selection: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move || {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &*app_ptr };
                            app.build_lua_desktop_snapshot(true)
                        }))
                    },
                    application_search: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move |query, max_results| {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &mut *app_ptr };
                            app.build_lua_application_search(query, max_results)
                        }))
                    },
                    everything_search: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move |query, max_results| {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &mut *app_ptr };
                            app.build_lua_everything_search(query, max_results)
                        }))
                    },
                    open_path: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move |path| {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &*app_ptr };
                            app.lua_open_path(path)
                        }))
                    },
                    reveal_path: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move |path| {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &*app_ptr };
                            app.lua_reveal_path(path)
                        }))
                    },
                    refresh: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move || {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &mut *app_ptr };
                            app.reload_items();
                        }))
                    },
                    set_title: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move |widget_id, title| {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &mut *app_ptr };
                            app.lua_set_widget_title(widget_id, title);
                        }))
                    },
                    open_settings: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move |widget_id| {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &mut *app_ptr };
                            app.open_lua_widget_settings(widget_id);
                        }))
                    },
                    notify: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move |title, message| {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &mut *app_ptr };
                            app.show_balloon_notification(title, message);
                        }))
                    },
                    invalidate: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move |widget_id| {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &mut *app_ptr };
                            app.invalidate_lua_widget_region(widget_id);
                        }))
                    },
                    edit_text: {
                        let app_ptr = self.self_ptr.get();
                        Some(std::rc::Rc::new(move |request| {
                            // SAFETY: same stable app pointer.
                            let app = unsafe { &mut *app_ptr };
                            app.begin_lua_inline_text_edit(request);
                        }))
                    },
                });
                engine.set_open_widget_panel_callback(std::rc::Rc::new(
                    move |widget_id, title, width, height| {
                        // SAFETY: same stable app pointer.
                        let app = unsafe { &mut *app_ptr };
                        app.open_lua_widget_panel(&crate::widget_engine::LuaWidgetPanelRequest {
                            widget_id: widget_id.to_owned(),
                            title: title.to_owned(),
                            width,
                            height,
                        });
                    },
                ));
                engine.set_close_widget_panel_callback(std::rc::Rc::new(move |widget_id| {
                    // SAFETY: same stable app pointer.
                    let app = unsafe { &mut *app_ptr };
                    app.close_lua_widget_panel(widget_id, "widget");
                }));
                engine.set_host_input_focus_callback(std::rc::Rc::new(move || {
                    // SAFETY: same stable app pointer.
                    let app = unsafe { &mut *app_ptr };
                    app.on_host_input_focus();
                }));
            }
        }

        self.startup_initialization_complete = true;
        self.add_tray_icon(false);
        self.top_bar_init();
        if self.show_settings_pending {
            if let Some(window) = self.settings_window.as_mut() {
                self.show_settings_pending = false;
                window.show();
            }
        }
        unsafe { self.set_software_desktop_enabled(self.custom_desktop_visible, false) };
        if self.custom_desktop_visible {
            unsafe {
                let _ = UpdateWindow(self.hwnd);
            }
            if let Err(error) = unsafe { self.commit_composition_frame() } {
                write_diagnostic_log_entry(
                    &format!("Startup commit FAILED {error}"),
                    DiagnosticLogLevel::Error,
                );
            }
        }
        write_diagnostic_log_entry(
            if self.custom_desktop_visible {
                "Window shown, entering loop"
            } else {
                "Native desktop active, entering loop"
            },
            DiagnosticLogLevel::Info,
        );

        let mut message = MSG::default();
        let mut running = true;
        while running {
            let animation_wait = self.scheduler.wait_handle();
            let wait_handles = if animation_wait.0.is_null() {
                None
            } else {
                Some([animation_wait])
            };
            let wait_result = unsafe {
                MsgWaitForMultipleObjectsEx(
                    wait_handles.as_ref().map(|handles| handles.as_slice()),
                    INFINITE,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if wait_result == WAIT_FAILED {
                break;
            }
            let animation_was_ready = wait_handles.is_some() && wait_result == WAIT_OBJECT_0;

            let mut processed_messages = 0;
            while processed_messages < 64
                && unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() }
            {
                if message.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                    running = false;
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                let _ = self.flush_pending_composition_commit();
                processed_messages += 1;
            }
            if animation_was_ready
                || (!animation_wait.0.is_null()
                    && unsafe {
                        windows::Win32::System::Threading::WaitForSingleObject(animation_wait, 0)
                    } == WAIT_OBJECT_0)
            {
                self.scheduler.dispatch_due();
                let _ = self.flush_pending_composition_commit();
            }
        }
        self.scheduler.shutdown();
        unsafe { OleUninitialize() };
        message.wParam.0 as i32
    }

    /// Registers the window classes used by the overlay and its helper
    /// surfaces.
    fn register_window_classes(&self) {
        let arrow = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let register = |class: &str,
                        style: windows::Win32::UI::WindowsAndMessaging::WNDCLASS_STYLES,
                        proc_: windows::Win32::UI::WindowsAndMessaging::WNDPROC,
                        instance: HINSTANCE| {
            let name = wide_z(class);
            let window_class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style,
                lpfnWndProc: proc_,
                hInstance: instance,
                hCursor: arrow,
                lpszClassName: pcwstr(&name),
                ..WNDCLASSEXW::default()
            };
            unsafe {
                RegisterClassExW(&window_class);
            }
        };

        register(
            "NeatPaneWindow",
            CS_DBLCLKS,
            Some(Self::wnd_proc),
            self.instance,
        );
        register(
            INPUT_WINDOW_CLASS_NAME,
            Default::default(),
            Some(Self::input_wnd_proc),
            self.instance,
        );
        register(
            HINT_WINDOW_CLASS_NAME,
            Default::default(),
            Some(default_wnd_proc),
            self.instance,
        );
        register(
            FLOATING_DOCK_WINDOW_CLASS_NAME,
            CS_DBLCLKS,
            Some(Self::floating_dock_wnd_proc),
            self.instance,
        );
        register(
            crate::constants::TOP_BAR_WINDOW_CLASS_NAME,
            Default::default(),
            Some(Self::top_bar_wnd_proc),
            self.instance,
        );
        register(
            crate::constants::TOP_BAR_CALENDAR_CLASS_NAME,
            Default::default(),
            Some(Self::top_bar_calendar_wnd_proc),
            self.instance,
        );
        register(
            crate::constants::TOP_BAR_VOLUME_CLASS_NAME,
            Default::default(),
            Some(Self::top_bar_volume_wnd_proc),
            self.instance,
        );
        register(
            crate::constants::TOP_BAR_TRAY_CLASS_NAME,
            Default::default(),
            Some(Self::top_bar_tray_wnd_proc),
            self.instance,
        );
        register(
            crate::constants::TOP_BAR_NETWORK_CLASS_NAME,
            Default::default(),
            Some(Self::top_bar_network_wnd_proc),
            self.instance,
        );
        register(
            crate::constants::TOP_BAR_LAUNCHER_CLASS_NAME,
            Default::default(),
            Some(Self::top_bar_launcher_wnd_proc),
            self.instance,
        );
        register(
            CONTROL_WINDOW_CLASS_NAME,
            Default::default(),
            Some(Self::control_wnd_proc),
            self.instance,
        );
    }
}
