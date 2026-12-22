//! Slint 原生设置界面宿主。
//!
//! 设计目标（性能优先）：
//! - 设置窗口按需显示：首次打开时创建 Slint 窗口；用户关闭时只把原生窗口隐藏，
//!   再次打开直接重新显示并刷新数据，避免窗口重建与全量加载延迟。
//! - UI 线程在进程生命周期内常驻（单一窗口、单一事件循环）：Slint 的
//!   winit-software 平台是进程级单例且绑定首次创建窗口的线程；同时
//!   `Window::hide()` 会释放 keepalive 并退出事件循环，因此关闭操作由
//!   `on_close_requested` 拦截并直接原生隐藏，保证事件循环始终存活。
//! - 不创建 WebView2 / 浏览器进程，软件渲染，不占用 GPU。
//! - 命令层完全复用 `WebSettingsBridge` 的注册表（headless 模式），
//!   UI 线程通过请求帧调用，主线程在宿主窗口 WndProc 中执行并回帧。
//!
//! 线程与消息：
//! - UI → 主线程：`SLINT_REQUEST_MESSAGE`，wparam 为 `Box<String>` 请求帧。
//! - 主线程 → UI：`mpsc` 通道（响应帧 / 事件 / 缩略图就绪 / 显示与退出）。
//! - UI 窗口关闭：UI 线程向宿主发送 `SLINT_CLOSED_MESSAGE`，主线程执行
//!   `SettingsWindow::request_close`。

pub(crate) mod images;
mod model;
mod ui;
mod widget_editor_commands;

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::json_value::JsonValue;
use crate::settings::web_settings_bridge::WebSettingsBridge;
use crate::settings_window::SettingsWindow;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

pub(crate) use ui::{
    BackupEntry, CategoryRule, FolderEntry, LocalFileEntry, SettingCard, SettingItem,
    WallpaperItem, WidgetEditorRow, WidgetEntry, WidgetTab,
};

/// 宿主窗口消息：UI 线程发起命令请求（wparam = `Box<String>`）。
pub(crate) const SLINT_REQUEST_MESSAGE: u32 = WM_APP + 0x61;
/// 宿主窗口消息：Slint 设置窗口已关闭。
pub(crate) const SLINT_CLOSED_MESSAGE: u32 = WM_APP + 0x62;

/// UI 线程接收的事件。
pub(crate) enum UiEvent {
    /// 主线程返回的命令响应帧。
    Response { id: i32, frame: String },
    /// 主线程推送的事件（名称 + data JSON）。
    Event { name: String, data: String },
    /// 后台线程下载完成的远程缩略图。
    ImageReady { key: String, path: String },
    /// 显示并聚焦设置窗口；可同时切换到指定分组、定位 Dock 设置，
    /// 或直接进入某个组件的独立样式编辑范围。
    Show {
        group: Option<i32>,
        focus_dock: bool,
        style_scope: Option<String>,
    },
    /// 退出 UI 线程。
    Quit,
}

struct UiSlot {
    tx: Sender<UiEvent>,
}

static SLOT: Mutex<Option<UiSlot>> = Mutex::new(None);
static NEXT_REQUEST_ID: AtomicI32 = AtomicI32::new(1);
/// 当前是否有一个 Slint UI 会话存活（窗口已创建且事件循环运行中）。
/// 窗口被用户关闭时只是原生隐藏，会话仍存活，响应与事件继续正常分发。
static WINDOW_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 打开（或聚焦）Slint 设置窗口；必要时创建 UI 线程。
pub(crate) fn open(host: HWND) -> bool {
    open_requested(host, None, false, None)
}

/// 打开设置窗口并直接定位到“通用 → Dock 栏”详细设置。
pub(crate) fn open_dock_settings(host: HWND) -> bool {
    open_requested(host, Some(1), true, None)
}

/// 打开设置窗口的「个性化」页，并把作用范围切到指定组件。
pub(crate) fn open_widget_style(host: HWND, widget_id: &str) -> bool {
    open_requested(host, Some(2), false, Some(widget_id.to_owned()))
}

fn open_requested(
    host: HWND,
    group: Option<i32>,
    focus_dock: bool,
    style_scope: Option<String>,
) -> bool {
    if host.0.is_null() {
        return false;
    }
    let mut slot = SLOT.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(existing) = slot.as_ref() {
        let show = UiEvent::Show {
            group,
            focus_dock,
            style_scope: style_scope.clone(),
        };
        if existing.tx.send(show).is_ok() {
            return true;
        }
        // UI 线程已退出（接收端断开）：清理槽位后重新拉起，避免永久打不开。
        *slot = None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let worker_tx = tx.clone();
    let host_addr = host.0 as isize;
    let spawned = std::thread::Builder::new()
        .name("neatpane-settings-ui".to_owned())
        .spawn(move || {
            ui::run_ui(HWND(host_addr as *mut _), rx, worker_tx);
        });
    match spawned {
        Ok(_) => {
            let _ = tx.send(UiEvent::Show {
                group,
                focus_dock,
                style_scope,
            });
            *slot = Some(UiSlot { tx });
            true
        }
        Err(error) => {
            write_diagnostic_log_entry(
                &format!("[settings] slint UI thread spawn failed: {error}"),
                DiagnosticLogLevel::Error,
            );
            false
        }
    }
}

/// 请求 UI 线程退出（窗口随之销毁，内存释放）。
pub(crate) fn close() {
    if let Some(slot) = SLOT.lock().unwrap().take() {
        let _ = slot.tx.send(UiEvent::Quit);
    }
}

pub(crate) fn is_running() -> bool {
    SLOT.lock().unwrap().is_some()
}

/// 设置窗口被用户关闭：通知宿主窗口落盘与收起。UI 线程与会话继续常驻，
/// 窗口只是被原生隐藏，下一次 `Show` 直接重新显示并刷新数据。
fn notify_closed(host: HWND) {
    unsafe {
        let _ = PostMessageW(Some(host), SLINT_CLOSED_MESSAGE, WPARAM(0), LPARAM(0));
    }
}

/// UI 线程真正退出时调用：清理槽位并通知宿主窗口。
fn ui_finished(host: HWND) {
    WINDOW_ACTIVE.store(false, Ordering::SeqCst);
    SLOT.lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    unsafe {
        let _ = PostMessageW(Some(host), SLINT_CLOSED_MESSAGE, WPARAM(0), LPARAM(0));
    }
}

/// 标记进入 UI 会话（窗口已创建）。
fn session_started() {
    WINDOW_ACTIVE.store(true, Ordering::SeqCst);
    #[cfg(test)]
    SESSIONS_STARTED.fetch_add(1, Ordering::SeqCst);
}

#[cfg(test)]
static SESSIONS_STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 向 UI 线程发送事件；窗口未打开时安全丢弃。
pub(crate) fn send(ev: UiEvent) -> bool {
    if !WINDOW_ACTIVE.load(Ordering::SeqCst) {
        return false;
    }
    let guard = SLOT.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(slot) = guard.as_ref() {
        slot.tx.send(ev).is_ok()
    } else {
        false
    }
}

/// bridge 事件转投 Slint UI。
pub(crate) fn post_event_to_ui(name: &str, data_json: &str) {
    let _ = send(UiEvent::Event {
        name: name.to_owned(),
        data: data_json.to_owned(),
    });
}

pub(crate) fn notify_image_ready(key: String, path: String) {
    let _ = send(UiEvent::ImageReady { key, path });
}

/// 颜色选择对话框（`ui.pickColor`）：主线程执行 Win32 通用对话框。
fn pick_color_dialog(owner: HWND, args: &JsonValue) -> String {
    static CUSTOM_COLORS: Mutex<[u32; 16]> = Mutex::new([0x00ff_ffff; 16]);
    let clamp = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    let r = clamp(args.find("r").map(|v| v.number).unwrap_or(0.0));
    let g = clamp(args.find("g").map(|v| v.number).unwrap_or(0.0));
    let b = clamp(args.find("b").map(|v| v.number).unwrap_or(0.0));
    let mut custom = *CUSTOM_COLORS.lock().unwrap();
    let mut dialog = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: COLORREF(r | (g << 8) | (b << 16)),
        lpCustColors: custom.as_mut_ptr() as *mut COLORREF,
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..Default::default()
    };
    let picked = unsafe { ChooseColorW(&mut dialog) }.as_bool();
    *CUSTOM_COLORS.lock().unwrap() = custom;
    if !picked {
        return "{\"cancelled\":true}".to_owned();
    }
    let value = dialog.rgbResult.0;
    let r = f64::from(value & 0xff) / 255.0;
    let g = f64::from((value >> 8) & 0xff) / 255.0;
    let b = f64::from((value >> 16) & 0xff) / 255.0;
    format!("{{\"r\":{r},\"g\":{g},\"b\":{b}}}")
}

impl SettingsWindow {
    /// 注册 Slint 设置界面专用的宿主命令。
    pub(crate) fn register_slint_commands(&mut self) {
        let this = self as *mut SettingsWindow;
        let Some(ui) = (unsafe { &*this }).web_ui_.as_ref() else {
            return;
        };
        ui.register_command(
            "ui.pickColor",
            Box::new(move |args| {
                let settings = unsafe { &*this };
                pick_color_dialog(settings.hwnd_, args)
            }),
        );
        let editor_this = this;
        ui.register_command(
            "widgets.editor",
            Box::new(move |args| {
                let settings = unsafe { &mut *editor_this };
                widget_editor_commands::handle_editor_command(settings, args)
            }),
        );
        let action_this = this;
        ui.register_command(
            "widgets.editorAction",
            Box::new(move |args| {
                let settings = unsafe { &mut *action_this };
                widget_editor_commands::handle_editor_action(settings, args)
            }),
        );
    }
}

pub(crate) fn next_request_id() -> i32 {
    NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed)
}

/// UI 线程 → 主线程：投递请求帧。
pub(crate) fn post_request_to_main(host: HWND, frame: String) {
    let packet = Box::into_raw(Box::new(frame));
    let posted = unsafe {
        PostMessageW(
            Some(host),
            SLINT_REQUEST_MESSAGE,
            WPARAM(packet as usize),
            LPARAM(0),
        )
    };
    if posted.is_err() {
        unsafe {
            drop(Box::from_raw(packet));
        }
    }
}

fn frame_request_id(frame: &str) -> i32 {
    if let Ok(value) = crate::json_value::parse_json(frame) {
        if let Some(id) = value.find("id") {
            if id.is_number() {
                return id.number as i32;
            }
        }
    }
    0
}

/// 主线程：执行一条来自 Slint UI 的命令并回帧。
pub(crate) fn dispatch_request(web_ui: &WebSettingsBridge, frame: &str) {
    let id = frame_request_id(frame);
    if let Some(reply) = web_ui.dispatch_request(frame) {
        let _ = send(UiEvent::Response { id, frame: reply });
    }
}

#[cfg(all(test, windows))]
mod reopen_tests {
    //! 回归：设置窗口关闭后再次打开必须仍能创建窗口。
    //! 旧实现每次打开都新建 UI 线程，而 Slint 的 winit-software 平台绑定在
    //! 首次创建窗口的线程上，导致重开时报
    //! "The Slint platform was initialized in another thread"。
    use super::*;
    use std::time::{Duration, Instant};

    use windows::core::{w, BOOL};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, EnumWindows, GetClassNameW, GetWindowThreadProcessId,
        IsWindowVisible, WM_CLOSE,
    };

    fn visible_slint_windows() -> Vec<HWND> {
        unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
            // SAFETY: lparam 指向调用方栈上的 Vec，EnumWindows 期间保持有效。
            let list = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
            let mut class = [0u16; 64];
            let length = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
            if String::from_utf16_lossy(&class[..length]) == "Window Class" {
                let mut pid = 0u32;
                unsafe {
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                }
                if pid == unsafe { GetCurrentProcessId() }
                    && unsafe { IsWindowVisible(hwnd) }.as_bool()
                {
                    list.push(hwnd);
                }
            }
            BOOL(1)
        }
        let mut list: Vec<HWND> = Vec::new();
        let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut list as *mut Vec<HWND> as isize)) };
        list
    }

    fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn settings_window_reopens_after_close() {
        let Ok(host) = (unsafe {
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }) else {
            return;
        };
        SESSIONS_STARTED.store(0, Ordering::SeqCst);
        let opened = open(host);
        let first = wait_until(Duration::from_secs(10), || {
            !visible_slint_windows().is_empty()
        })
        .then(|| visible_slint_windows().into_iter().next())
        .flatten();
        let Some(first) = first else {
            // 无交互桌面（例如 CI 服务会话）时跳过，避免误报。
            eprintln!("settings window could not be created in this environment; skipping");
            close();
            let _ = wait_until(Duration::from_secs(5), || !is_running());
            let _ = unsafe { DestroyWindow(host) };
            return;
        };
        assert!(opened);

        let mut current = first;
        for cycle in 0..3 {
            // 模拟用户点击窗口关闭按钮。
            let _ = unsafe { PostMessageW(Some(current), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            assert!(
                wait_until(Duration::from_secs(10), || !visible_slint_windows()
                    .contains(&current)),
                "settings window did not close"
            );

            // 再次打开：修复前这里会因 Slint 平台线程绑定而弹不出窗口。
            assert!(open(host), "open() rejected on cycle {cycle}");
            let reopened = wait_until(Duration::from_secs(10), || {
                !visible_slint_windows().is_empty()
            });
            assert!(
                reopened,
                "settings window failed to reopen on cycle {cycle}"
            );
            // 关闭只是隐藏原生窗口，Slint 窗口与事件循环必须始终是同一个会话；
            // 旧实现在事件循环异常退出时会在后台反复重建窗口并狂刷命令。
            assert_eq!(
                SESSIONS_STARTED.load(Ordering::SeqCst),
                1,
                "settings window session was recreated on cycle {cycle}"
            );
            current = visible_slint_windows()[0];
        }
        // 隐藏后不点击打开也不应有任何新会话。
        let _ = unsafe { PostMessageW(Some(current), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        assert!(
            wait_until(Duration::from_secs(10), || !visible_slint_windows()
                .contains(&current)),
            "settings window did not close"
        );
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(
            SESSIONS_STARTED.load(Ordering::SeqCst),
            1,
            "settings UI spawned extra sessions while hidden"
        );

        close();
        let _ = wait_until(Duration::from_secs(5), || !is_running());
        let _ = unsafe { DestroyWindow(host) };
    }
}
