//! Slint 设置界面线程实现。
//!
//! `run_ui` 在独立线程创建 Slint 窗口并运行事件循环；窗口关闭后线程退出。
//! 所有业务数据都在 `model` 模块中组装，交互回调统一转发到 `model::handle_*`。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use slint::{ComponentHandle, Timer, TimerMode};
use windows::Win32::Foundation::HWND;

use super::{model, UiEvent};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

slint::include_modules!();

/// UI 线程共享上下文（不含 MainWindow 本体，避免回调形成引用环）。
pub(super) struct UiContext {
    pub host: HWND,
    #[allow(dead_code)]
    pub tx: Sender<UiEvent>,
    pub state: RefCell<model::UiState>,
}

/// Slint 设置界面线程：在同一线程上创建一次窗口并运行一次事件循环，直到宿主
/// 请求退出。窗口“关闭”不销毁 Slint 窗口，而是由原生 `ShowWindow(SW_HIDE)`
/// 隐藏（见 `on_close_requested`），再次打开时直接重新显示并刷新数据。
///
/// 不再销毁/重建窗口或重复调用 `run_event_loop`：Slint 的 winit 后端在事件
/// 循环返回后复用同一个 winit `EventLoop` 实例，任何一次异常退出都会让后续
/// `run_event_loop` 立刻失败；同时 `Window::hide()` 会释放 keepalive 并退出
/// 事件循环。常驻单会话彻底避开了这两条脆弱路径，也让重新打开设置窗口没有
/// 窗口重建与全量加载延迟。
pub(super) fn run_ui(host: HWND, rx: Receiver<UiEvent>, tx: Sender<UiEvent>) {
    // 软件渲染：设置窗口不占用 GPU / 显存，空闲时不重绘。
    static BACKEND_INIT: std::sync::Once = std::sync::Once::new();
    BACKEND_INIT.call_once(|| {
        std::env::set_var("SLINT_BACKEND", "winit-software");
    });
    let rx = Rc::new(rx);
    run_window_session(host, rx, tx);
    super::ui_finished(host);
}

fn run_window_session(host: HWND, rx: Rc<Receiver<UiEvent>>, tx: Sender<UiEvent>) {
    let ui = match MainWindow::new() {
        Ok(ui) => ui,
        Err(error) => {
            write_diagnostic_log_entry(
                &format!("[settings] slint window create failed: {error}"),
                DiagnosticLogLevel::Error,
            );
            return;
        }
    };
    super::session_started();

    let ctx = Rc::new(UiContext {
        host,
        tx,
        state: RefCell::new(model::UiState::default()),
    });

    wire_callbacks(&ui, &ctx);
    install_close_handler(&ui, &ctx);
    model::boot(&ui, &ctx);

    let host_quit = Rc::new(Cell::new(false));
    let quit_timer = host_quit.clone();
    let timer = Timer::default();
    let weak_timer = ui.as_weak();
    let ctx_timer = ctx.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        loop {
            match rx.try_recv() {
                Ok(UiEvent::Response { id, frame }) => {
                    model::resolve_response(id, &frame);
                }
                Ok(UiEvent::Event { name, data }) => {
                    if let Some(ui) = weak_timer.upgrade() {
                        model::on_event(&ui, &ctx_timer, &name, &data);
                    }
                }
                Ok(UiEvent::ImageReady { key, path }) => {
                    if let Some(ui) = weak_timer.upgrade() {
                        model::on_image_ready(&ui, &ctx_timer, &key, &path);
                    }
                }
                Ok(UiEvent::Show {
                    group,
                    focus_dock,
                    style_scope,
                }) => {
                    if let Some(ui) = weak_timer.upgrade() {
                        if let Some(group) = group {
                            ui.set_page(1);
                            ui.set_settings_group(group);
                        }
                        let mut scope_changed = false;
                        {
                            let mut state = ctx_timer.state.borrow_mut();
                            match &style_scope {
                                Some(scope) => {
                                    if state.style_scope != *scope {
                                        state.style_scope = scope.clone();
                                        scope_changed = true;
                                    }
                                }
                                None => {
                                    scope_changed = !state.style_scope.is_empty();
                                    state.style_scope.clear();
                                }
                            }
                        }
                        let (cards_ready, was_hidden, first_show) = {
                            let mut state = ctx_timer.state.borrow_mut();
                            let was_hidden = std::mem::replace(&mut state.window_hidden, false);
                            let first_show = !state.window_shown_once;
                            state.window_shown_once = true;
                            (state.cards.is_some(), was_hidden, first_show)
                        };
                        ctx_timer.state.borrow_mut().focus_dock_pending =
                            focus_dock && !cards_ready;
                        if focus_dock {
                            // 先应用一次；卡片重排后 rebuild_settings 会再次定位。
                            ui.set_general_scroll_y(-320.0);
                            if cards_ready {
                                let weak_scroll = ui.as_weak();
                                Timer::single_shot(Duration::from_millis(40), move || {
                                    if let Some(ui) = weak_scroll.upgrade() {
                                        ui.set_general_scroll_y(-320.0);
                                    }
                                });
                            }
                        }
                        let _ = ui.show();
                        if first_show || was_hidden {
                            center_window(&ui);
                        }
                        activate(&ui);
                        #[cfg(windows)]
                        apply_native_window_icon();
                        #[cfg(windows)]
                        install_activation_hook(&ui);
                        if was_hidden {
                            model::refresh_on_show(&ui, &ctx_timer);
                        } else if scope_changed {
                            model::refresh_settings(&ui, &ctx_timer);
                        }
                        model::ensure_content_loaded(&ui, &ctx_timer);
                    }
                }
                Ok(UiEvent::Quit) => {
                    quit_timer.set(true);
                    if let Some(ui) = weak_timer.upgrade() {
                        let _ = ui.hide();
                    }
                    let _ = slint::quit_event_loop();
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    quit_timer.set(true);
                    let _ = slint::quit_event_loop();
                    return;
                }
            }
        }
        // 合并同一帧内的滑块输入，减少命令往返。
        if let Some(ui) = weak_timer.upgrade() {
            model::flush_pending_slider(&ui, &ctx_timer);
        }
    });

    let _ = ui.show();
    center_window(&ui);
    activate(&ui);
    #[cfg(windows)]
    {
        apply_native_window_icon();
        // winit may create the HWND just after show(); retry once the first
        // frame of the event loop has run.
        Timer::single_shot(Duration::from_millis(100), apply_native_window_icon);
        install_activation_hook(&ui);
    }
    // The first frame may resize the window (DPI / layout), so re-center once
    // the final size is known; otherwise the footer can fall off-screen.
    let weak_center = ui.as_weak();
    Timer::single_shot(Duration::from_millis(220), move || {
        if let Some(ui) = weak_center.upgrade() {
            center_window(&ui);
        }
    });
    let loop_result = slint::run_event_loop();
    if let Err(error) = &loop_result {
        write_diagnostic_log_entry(
            &format!("[settings] slint event loop failed: {error}"),
            DiagnosticLogLevel::Error,
        );
    } else if !host_quit.get() {
        write_diagnostic_log_entry(
            "[settings] slint event loop exited unexpectedly",
            DiagnosticLogLevel::Error,
        );
    }
    // 事件循环已退出：先释放定时器与界面状态，再丢弃窗口本身。
    drop(timer);
    model::unboot();
}

/// 拦截 Slint 窗口关闭：保留 Slint 窗口与事件循环，只把原生窗口隐藏并向宿主
/// 通知落盘。Slint 默认关闭路径会调用 `Window::hide()`，它会释放窗口 keepalive
/// 并让 `run_event_loop` 退出。
#[cfg(windows)]
fn install_close_handler(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let weak = ui.as_weak();
    let ctx = ctx.clone();
    ui.window().on_close_requested(move || {
        if let Some(ui) = weak.upgrade() {
            if let Some(hwnd) = slint_hwnd(&ui) {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        hwnd,
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
            }
        }
        ctx.state.borrow_mut().window_hidden = true;
        crate::settings_slint::notify_closed(ctx.host);
        slint::CloseRequestResponse::KeepWindowShown
    });
}

#[cfg(not(windows))]
fn install_close_handler(ui: &MainWindow, ctx: &Rc<UiContext>) {
    let ctx = ctx.clone();
    ui.window().on_close_requested(move || {
        ctx.state.borrow_mut().window_hidden = true;
        crate::settings_slint::notify_closed(ctx.host);
        slint::CloseRequestResponse::KeepWindowShown
    });
}

#[cfg(windows)]
fn slint_hwnd(ui: &MainWindow) -> Option<HWND> {
    use raw_window_handle::HasWindowHandle;
    let handle = ui.window().window_handle();
    let Ok(handle) = handle.window_handle() else {
        return None;
    };
    match handle.as_raw() {
        raw_window_handle::RawWindowHandle::Win32(win32) => {
            Some(HWND(win32.hwnd.get() as *mut std::ffi::c_void))
        }
        _ => None,
    }
}

/// The Slint winit backend creates a plain "Window Class" window without an
/// icon, so the settings title bar and the dock entry fell back to the generic
/// Windows icon even after the exe/app icons were replaced. Apply the embedded
/// NeatPane icons to every window owned by this UI thread.
#[cfg(windows)]
fn apply_native_window_icon() {
    use std::sync::Mutex;
    use windows::core::BOOL;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, SendMessageW, SetClassLongPtrW, GCLP_HICON, GCLP_HICONSM, ICON_BIG,
        ICON_SMALL, WM_SETICON,
    };

    static ICONS: Mutex<Option<(isize, isize)>> = Mutex::new(None);

    unsafe extern "system" fn apply_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let (big, small) = unsafe { *(lparam.0 as *const (isize, isize)) };
        unsafe {
            if big != 0 {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(big)),
                );
                let _ = SetClassLongPtrW(hwnd, GCLP_HICON, big);
            }
            if small != 0 {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(small)),
                );
                let _ = SetClassLongPtrW(hwnd, GCLP_HICONSM, small);
            }
        }
        BOOL(1)
    }

    let mut icons = ICONS.lock().unwrap_or_else(|error| error.into_inner());
    if icons.is_none() {
        let big = crate::utils::load_app_icon().map_or(0, |icon| icon.0 as isize);
        let small = crate::utils::load_app_icon_small().map_or(0, |icon| icon.0 as isize);
        if big == 0 && small == 0 {
            return;
        }
        *icons = Some((big, small));
    }
    let Some(handles) = *icons else {
        return;
    };
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(apply_proc),
            LPARAM(&handles as *const (isize, isize) as isize),
        );
    }
}

fn center_window(ui: &MainWindow) {
    use raw_window_handle::HasWindowHandle;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, SetWindowPos, SystemParametersInfoW, SPI_GETWORKAREA, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER,
    };

    let handle = ui.window().window_handle();
    let Ok(handle) = handle.window_handle() else {
        return;
    };
    let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
    let mut window_rect = RECT::default();
    let mut work_area = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut window_rect).is_err() {
            return;
        }
        if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work_area as *mut RECT as *mut std::ffi::c_void),
            Default::default(),
        )
        .is_err()
        {
            return;
        }
        let width = window_rect.right - window_rect.left;
        let height = window_rect.bottom - window_rect.top;
        let work_width = work_area.right - work_area.left;
        let work_height = work_area.bottom - work_area.top;
        let x = work_area.left + ((work_width - width) / 2).max(0);
        let y = work_area.top + ((work_height - height) / 2).max(0);
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn activate(ui: &MainWindow) {
    use raw_window_handle::HasWindowHandle;
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_TOP,
        SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW,
    };
    let handle = ui.window().window_handle();
    if let Ok(handle) = handle.window_handle() {
        if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
            let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
            unsafe {
                // ui.show() 只切可见性；窗口被最小化或被其它窗口遮挡时
                // 必须显式恢复、置顶到 z-order 顶端并抢回前台。
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
}

/// Watch the Slint window for activation so the local wallpaper library can
/// reflect files added or removed outside the app (for example in Explorer).
#[cfg(windows)]
fn install_activation_hook(ui: &MainWindow) {
    use raw_window_handle::HasWindowHandle;
    use std::cell::Cell;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::SetWindowSubclass;
    use windows::Win32::UI::WindowsAndMessaging::WM_ACTIVATE;

    thread_local! {
        static HOOKED: Cell<isize> = const { Cell::new(0) };
    }

    unsafe extern "system" fn activation_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _subclass_id: usize,
        _ref_data: usize,
    ) -> LRESULT {
        if message == WM_ACTIVATE && (wparam.0 & 0xFFFF) != 0 {
            crate::settings_slint::post_event_to_ui("settings.activated", "{}");
        }
        unsafe { windows::Win32::UI::Shell::DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    let window_handle = ui.window().window_handle();
    let Ok(handle) = window_handle.window_handle() else {
        return;
    };
    let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
    let hwnd_value = hwnd.0 as isize;
    if HOOKED.with(|hooked| {
        if hooked.get() == hwnd_value {
            true
        } else {
            hooked.set(hwnd_value);
            false
        }
    }) {
        return;
    }
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(activation_proc), 0x4E50, 0);
    }
}

fn wire_callbacks(ui: &MainWindow, ctx: &Rc<UiContext>) {
    macro_rules! wire0 {
        ($setter:ident, $handler:path) => {{
            let weak = ui.as_weak();
            let ctx = ctx.clone();
            ui.$setter(move || {
                if let Some(ui) = weak.upgrade() {
                    $handler(&ui, &ctx);
                }
            });
        }};
    }
    macro_rules! wire1 {
        ($setter:ident, $ty:ty, $handler:path) => {{
            let weak = ui.as_weak();
            let ctx = ctx.clone();
            ui.$setter(move |a: $ty| {
                if let Some(ui) = weak.upgrade() {
                    $handler(&ui, &ctx, a);
                }
            });
        }};
    }

    wire1!(on_wp_source_changed, i32, model::handle_wp_source);
    wire1!(on_theme_mode_changed, i32, model::handle_theme_mode_changed);
    wire1!(
        on_wp_search_changed,
        slint::SharedString,
        model::handle_wp_search
    );
    wire1!(on_wp_category_changed, i32, model::handle_wp_category);
    wire1!(on_wp_provider_changed, i32, model::handle_wp_provider);
    wire1!(on_wp_sort_changed, i32, model::handle_wp_sort);
    wire1!(on_wp_page_changed, i32, model::handle_wp_page);
    wire1!(
        on_wp_page_jump,
        slint::SharedString,
        model::handle_wp_page_jump
    );
    wire0!(on_wp_add_folder, model::handle_wp_add_folder);
    wire0!(on_wp_add_file, model::handle_wp_add_file);
    wire1!(on_wp_remove_file, i32, model::handle_wp_remove_file);
    wire0!(on_wp_change_folder, model::handle_wp_change_folder);
    wire0!(on_ctx_menu_dismiss, model::handle_wp_context_dismiss);
    wire1!(on_ctx_menu_picked, i32, model::handle_wp_context_action);
    wire1!(on_delete_confirmed, bool, model::handle_delete_confirmed);
    wire0!(on_wp_refresh_store, model::handle_wp_refresh_store);
    wire0!(on_wp_launch_we, model::handle_wp_launch_we);
    wire1!(on_wp_open_location, i32, model::handle_wp_open_location);
    wire1!(on_wp_delete, i32, model::handle_wp_delete);
    wire1!(on_wp_remove_folder, i32, model::handle_wp_remove_folder);
    wire0!(on_category_apply, model::handle_category_apply);
    wire0!(on_category_reset, model::handle_category_reset);
    wire1!(on_category_delete, i32, model::handle_category_delete);
    wire1!(on_widget_filter_changed, i32, model::handle_widget_filter);
    wire0!(on_widget_migrate_all, model::handle_widget_migrate_all);
    wire1!(
        on_backup_create,
        slint::SharedString,
        model::handle_backup_create
    );
    wire1!(on_backup_confirmed, bool, model::handle_backup_confirmed);
    wire0!(on_open_data_folder, model::handle_open_data_folder);
    wire0!(on_restart_explorer, model::handle_restart_explorer);
    wire0!(on_check_update, model::handle_check_update);
    wire0!(on_unlock_debug, model::handle_unlock_debug);
    wire1!(on_exit_confirmed, bool, model::handle_exit_confirmed);
    wire1!(on_install_confirmed, bool, model::handle_install_confirmed);
    wire1!(on_wp_cols_changed, i32, model::handle_cols_changed);
    wire0!(on_widget_editor_back, model::handle_widget_editor_back);
    wire0!(
        on_widget_editor_reset_defaults,
        model::handle_widget_editor_reset_defaults
    );

    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_widget_editor_row_action(move |key, index, action, value, text| {
            if let Some(ui) = weak.upgrade() {
                model::handle_widget_editor_row_action(
                    &ui, &ctx, &key, index, &action, value, &text,
                );
            }
        });
    }

    // 双参数 / 三参数回调
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_wp_card_action(move |idx, kind| {
            crate::utils::write_diagnostic_log_entry(
                &format!("[settings] wp-card-action callback idx={idx} kind={kind}"),
                crate::utils::DiagnosticLogLevel::Info,
            );
            if let Some(ui) = weak.upgrade() {
                model::handle_wp_card_action(&ui, &ctx, idx, kind);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_wp_context_menu(move |idx, x, y| {
            if let Some(ui) = weak.upgrade() {
                model::handle_wp_context_menu(&ui, &ctx, idx, x, y);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_item_action(move |id, value, text| {
            if let Some(ui) = weak.upgrade() {
                model::handle_item_action(&ui, &ctx, &id, value, &text);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_item_released(move |id, value| {
            if let Some(ui) = weak.upgrade() {
                model::handle_item_release(&ui, &ctx, &id, value);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_item_click(move |id| {
            if let Some(ui) = weak.upgrade() {
                model::handle_item_click(&ui, &ctx, &id);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_color_drag(move |hue, sat, val, commit| {
            if let Some(ui) = weak.upgrade() {
                model::handle_color_drag(&ui, &ctx, hue, sat, val, commit);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_color_apply(move |r, g, b, commit| {
            if let Some(ui) = weak.upgrade() {
                model::handle_color_apply(&ui, &ctx, r, g, b, commit);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_color_hex(move |text| {
            if let Some(ui) = weak.upgrade() {
                model::handle_color_hex(&ui, &ctx, &text);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_color_close(move || {
            if let Some(ui) = weak.upgrade() {
                model::handle_color_close(&ui, &ctx);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_category_edit(move |index, label, extensions| {
            if let Some(ui) = weak.upgrade() {
                model::handle_category_edit(&ui, &ctx, index, &label, &extensions);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_widget_action(move |action, id, version| {
            if let Some(ui) = weak.upgrade() {
                model::handle_widget_action(&ui, &ctx, action, id, version);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_category_add(move |label, extensions| {
            if let Some(ui) = weak.upgrade() {
                model::handle_category_add(&ui, &ctx, &label, &extensions);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let ctx = ctx.clone();
        ui.on_backup_action(move |kind, id, action| {
            if let Some(ui) = weak.upgrade() {
                model::handle_backup_action(&ui, &ctx, kind, &id, &action);
            }
        });
    }
}
