//! Slint 原生设置界面宿主。
//!
//! 设计目标（性能优先）：
//! - 设置窗口按需存在：打开时创建独立 UI 线程与 Slint 窗口，关闭即退出线程、
//!   释放全部界面内存；常驻进程只保留隐藏的宿主窗口（仅用于定时器与消息）。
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

use std::sync::atomic::{AtomicI32, Ordering};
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
    /// 显示并聚焦设置窗口；可同时切换到指定分组并定位 Dock 设置。
    Show {
        group: Option<i32>,
        focus_dock: bool,
    },
    /// 退出 UI 线程。
    Quit,
}

struct UiSlot {
    tx: Sender<UiEvent>,
}

static SLOT: Mutex<Option<UiSlot>> = Mutex::new(None);
static NEXT_REQUEST_ID: AtomicI32 = AtomicI32::new(1);

/// 打开（或聚焦）Slint 设置窗口；必要时创建 UI 线程。
pub(crate) fn open(host: HWND) -> bool {
    open_requested(host, None, false)
}

/// 打开设置窗口并直接定位到“通用 → Dock 栏”详细设置。
pub(crate) fn open_dock_settings(host: HWND) -> bool {
    open_requested(host, Some(1), true)
}

fn open_requested(host: HWND, group: Option<i32>, focus_dock: bool) -> bool {
    if host.0.is_null() {
        return false;
    }
    let mut slot = SLOT.lock().unwrap();
    if let Some(slot) = slot.as_ref() {
        let _ = slot.tx.send(UiEvent::Show { group, focus_dock });
        return true;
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
            let _ = tx.send(UiEvent::Show { group, focus_dock });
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

/// UI 线程结束时调用：清理槽位并通知宿主窗口。
fn ui_finished(host: HWND) {
    SLOT.lock().unwrap().take();
    unsafe {
        let _ = PostMessageW(Some(host), SLINT_CLOSED_MESSAGE, WPARAM(0), LPARAM(0));
    }
}

/// 向 UI 线程发送事件；窗口未打开时安全丢弃。
pub(crate) fn send(ev: UiEvent) -> bool {
    let guard = SLOT.lock().unwrap();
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
