//! Port of legacy `src/settings/web_settings_bridge.h/.cpp`.
//!
//! WebView2 host and JSON message bridge for the settings window.

use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::Mutex;

use windows::core::{GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    E_NOINTERFACE, E_POINTER, HINSTANCE, HWND, LPARAM, LRESULT, RECT, S_OK, WPARAM,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, PostMessageW, RegisterClassExW,
    HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WNDCLASSEXW,
};

use crate::data_paths::get_data_directory_path;
use crate::json_value::{parse_json, JsonValue};
use crate::ui_theme::{current_theme_mode, ThemeMode};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};
use crate::wallpaper::thumbnail_cache_service::get_default_thumbnail_cache_directory;

const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_ENV_COMPLETED: GUID = GUID::from_u128(0x4e8a3389_c9d8_4bd2_b6b5_124fee6cc14d);
const IID_CTRL_COMPLETED: GUID = GUID::from_u128(0x6c4819f3_c9b7_4260_8127_c9f5bde7f68c);
const IID_NAV_COMPLETED: GUID = GUID::from_u128(0xd33a35bf_1c49_4f98_93ab_006e0533fe1c);
const IID_WEB_MESSAGE: GUID = GUID::from_u128(0x57213f19_00e6_49fa_8e07_898ea01ecbd2);
const IID_EXECUTE_SCRIPT: GUID = GUID::from_u128(0x49511172_cc67_4bca_9923_137112f4c4cc);
const IID_CONTROLLER2: GUID = GUID::from_u128(0xc979903e_d4ca_4228_92eb_47ee3fa96eab);
const IID_SETTINGS3: GUID = GUID::from_u128(0xfdb5ab74_af33_4854_84f0_0a631deb5eba);
const IID_CORE_WEBVIEW2_3: GUID = GUID::from_u128(0xa0d6df20_3b92_416d_aa0c_437a9c727857);

const WEB_EVENT_POSTED: u32 = WM_APP + 0x5D;

/// Handler turning a command argument object into a JSON `data` document.
pub type CommandHandler = Box<dyn Fn(&JsonValue) -> String>;

// ── Raw COM helpers ───────────────────────────────────────────────────────

unsafe fn vtbl_fn(ptr: *mut c_void, index: usize) -> *const c_void {
    let vtbl = unsafe { *(ptr as *const *const *const c_void) };
    unsafe { *vtbl.add(index) }
}

unsafe fn com_add_ref(ptr: *mut c_void) -> u32 {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { std::mem::transmute(vtbl_fn(ptr, 1)) };
    unsafe { f(ptr) }
}

unsafe fn com_release(ptr: *mut c_void) -> u32 {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { std::mem::transmute(vtbl_fn(ptr, 2)) };
    unsafe { f(ptr) }
}

unsafe fn query_interface(ptr: *mut c_void, iid: &GUID) -> Option<*mut c_void> {
    let mut out: *mut c_void = std::ptr::null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(ptr, 0)) };
    let hr = unsafe { f(ptr, iid as *const GUID, &mut out) };
    if hr.0 >= 0 && !out.is_null() {
        Some(out)
    } else {
        None
    }
}

struct ComPtr(*mut c_void);

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                com_release(self.0);
            }
        }
    }
}

fn wide_z(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn wide_from_ptr(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

unsafe fn environment_create_controller(
    env: *mut c_void,
    parent: HWND,
    handler: *mut c_void,
) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, HWND, *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(env, 3)) };
    unsafe { f(env, parent, handler) }
}

unsafe fn controller_put_visible(ctrl: *mut c_void, visible: bool) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(ctrl, 4)) };
    unsafe { f(ctrl, if visible { 1 } else { 0 }) }
}

unsafe fn controller_put_bounds(ctrl: *mut c_void, bounds: RECT) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, RECT) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(ctrl, 6)) };
    unsafe { f(ctrl, bounds) }
}

unsafe fn controller_close(ctrl: *mut c_void) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(ctrl, 24)) };
    unsafe { f(ctrl) }
}

unsafe fn controller_get_core(ctrl: *mut c_void) -> Option<*mut c_void> {
    let mut core: *mut c_void = std::ptr::null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(ctrl, 25)) };
    let hr = unsafe { f(ctrl, &mut core) };
    if hr.0 >= 0 && !core.is_null() {
        Some(core)
    } else {
        None
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CoreWebView2Color {
    a: u8,
    r: u8,
    g: u8,
    b: u8,
}

unsafe fn controller2_put_default_background_color(
    ctrl2: *mut c_void,
    color: CoreWebView2Color,
) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, CoreWebView2Color) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(ctrl2, 27)) };
    unsafe { f(ctrl2, color) }
}

unsafe fn core_get_settings(core: *mut c_void) -> Option<*mut c_void> {
    let mut settings: *mut c_void = std::ptr::null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(core, 3)) };
    let hr = unsafe { f(core, &mut settings) };
    if hr.0 >= 0 && !settings.is_null() {
        Some(settings)
    } else {
        None
    }
}

unsafe fn core_navigate(core: *mut c_void, url: &str) -> HRESULT {
    let wide = wide_z(url);
    let f: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(core, 5)) };
    unsafe { f(core, wide.as_ptr()) }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventRegistrationToken {
    value: i64,
}

unsafe fn core_add_navigation_completed(
    core: *mut c_void,
    handler: *mut c_void,
    token: *mut EventRegistrationToken,
) -> HRESULT {
    let f: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *mut EventRegistrationToken,
    ) -> HRESULT = unsafe { std::mem::transmute(vtbl_fn(core, 15)) };
    unsafe { f(core, handler, token) }
}

unsafe fn core_remove_navigation_completed(core: *mut c_void, token: EventRegistrationToken) {
    let f: unsafe extern "system" fn(*mut c_void, EventRegistrationToken) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(core, 16)) };
    unsafe {
        let _ = f(core, token);
    }
}

unsafe fn core_remove_source_changed(core: *mut c_void, token: EventRegistrationToken) {
    let f: unsafe extern "system" fn(*mut c_void, EventRegistrationToken) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(core, 12)) };
    unsafe {
        let _ = f(core, token);
    }
}

unsafe fn core_execute_script(core: *mut c_void, script: &str, handler: *mut c_void) -> HRESULT {
    let wide = wide_z(script);
    let f: unsafe extern "system" fn(*mut c_void, *const u16, *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(core, 29)) };
    unsafe { f(core, wide.as_ptr(), handler) }
}

unsafe fn core_post_web_message_json(core: *mut c_void, json: &str) -> HRESULT {
    let wide = wide_z(json);
    let f: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(core, 32)) };
    unsafe { f(core, wide.as_ptr()) }
}

unsafe fn core_add_web_message_received(
    core: *mut c_void,
    handler: *mut c_void,
    token: *mut EventRegistrationToken,
) -> HRESULT {
    let f: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *mut EventRegistrationToken,
    ) -> HRESULT = unsafe { std::mem::transmute(vtbl_fn(core, 34)) };
    unsafe { f(core, handler, token) }
}

unsafe fn core_remove_web_message_received(core: *mut c_void, token: EventRegistrationToken) {
    let f: unsafe extern "system" fn(*mut c_void, EventRegistrationToken) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(core, 35)) };
    unsafe {
        let _ = f(core, token);
    }
}

unsafe fn settings_put_dev_tools_enabled(settings: *mut c_void, value: bool) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(settings, 12)) };
    unsafe { f(settings, if value { 1 } else { 0 }) }
}

unsafe fn settings_put_context_menus_enabled(settings: *mut c_void, value: bool) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(settings, 14)) };
    unsafe { f(settings, if value { 1 } else { 0 }) }
}

unsafe fn settings3_put_accelerator_keys_enabled(settings: *mut c_void, value: bool) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(settings, 24)) };
    unsafe { f(settings, if value { 1 } else { 0 }) }
}

unsafe fn core3_set_virtual_host_mapping(
    core3: *mut c_void,
    host_name: &str,
    folder_path: &str,
) -> HRESULT {
    let host_name = wide_z(host_name);
    let folder_path = wide_z(folder_path);
    let f: unsafe extern "system" fn(*mut c_void, *const u16, *const u16, i32) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(core3, 71)) };
    unsafe { f(core3, host_name.as_ptr(), folder_path.as_ptr(), 1) }
}

unsafe fn navigation_args_is_success(args: *mut c_void, value: &mut i32) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(args, 3)) };
    unsafe { f(args, value as *mut i32) }
}

unsafe fn navigation_args_web_error_status(args: *mut c_void, value: &mut i32) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(args, 4)) };
    unsafe { f(args, value as *mut i32) }
}

unsafe fn web_message_args_get_json(args: *mut c_void) -> Option<*mut u16> {
    let mut raw: *mut u16 = std::ptr::null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT =
        unsafe { std::mem::transmute(vtbl_fn(args, 4)) };
    let hr = unsafe { f(args, &mut raw) };
    if hr.0 >= 0 && !raw.is_null() {
        Some(raw)
    } else {
        None
    }
}

// WebView2 loader entry point (library is linked by build.rs).
#[allow(non_snake_case)]
#[link(name = "WebView2LoaderStatic", kind = "static")]
extern "system" {
    fn CreateCoreWebView2EnvironmentWithOptions(
        browserExecutableFolder: *const u16,
        userDataFolder: *const u16,
        environmentOptions: *mut c_void,
        environmentCreatedHandler: *mut c_void,
    ) -> HRESULT;
}

// ── JSON framing helpers ──────────────────────────────────────────────────

fn json_escape(value: &str) -> String {
    let mut out = String::new();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in value.as_bytes() {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            _ if *byte < 0x20 => {
                out.push_str("\\u00");
                out.push(HEX[((byte >> 4) & 0x0f) as usize] as char);
                out.push(HEX[(byte & 0x0f) as usize] as char);
            }
            _ => out.push(*byte as char),
        }
    }
    out
}

fn parse_request_frame(json: &str, id: &mut i32, cmd: &mut String, args: &mut JsonValue) -> bool {
    *id = 0;
    cmd.clear();
    let Ok(value) = parse_json(json) else {
        return false;
    };
    if !value.is_object() {
        return false;
    }
    if let Some(id_value) = value.find("id") {
        if id_value.is_number() {
            *id = id_value.number as i32;
        }
    }
    let mut has_cmd = false;
    if let Some(cmd_value) = value.find("cmd") {
        if cmd_value.is_string() {
            *cmd = cmd_value.string.clone();
            has_cmd = true;
        }
    }
    if let Some(args_value) = value.find("args") {
        if args_value.is_object() {
            *args = args_value.clone();
        } else {
            *args = JsonValue::default();
        }
    } else {
        *args = JsonValue::default();
    }
    has_cmd
}

fn make_response_frame(id: i32, ok: bool, data_or_error: &str) -> String {
    let payload = if data_or_error.is_empty() {
        "{}"
    } else {
        data_or_error
    };
    format!(
        "{{\"id\":{},\"ok\":{},\"{}\":{}}}",
        id,
        if ok { "true" } else { "false" },
        if ok { "data" } else { "error" },
        payload
    )
}

fn make_event_frame(name: &str, data_json: &str) -> String {
    let payload = if data_json.is_empty() {
        "{}"
    } else {
        data_json
    };
    format!(
        "{{\"event\":\"{}\",\"data\":{}}}",
        json_escape(name),
        payload
    )
}

// ── Bridge implementation ─────────────────────────────────────────────────

struct Impl {
    parent: HWND,
    web_message_token: EventRegistrationToken,
    source_changed_token: EventRegistrationToken,
    nav_completed_token: EventRegistrationToken,
    environment: Option<ComPtr>,
    controller: Option<ComPtr>,
    core: Option<ComPtr>,
    core_atomic: AtomicPtr<c_void>,
    event_hwnd: HWND,
    ui_thread_id: u32,
    handlers: Mutex<HashMap<String, CommandHandler>>,
    shutting_down: AtomicBool,
    /// Headless 模式：不创建 WebView2，命令由 Slint 设置界面直接分发。
    headless: bool,
}

/// Runs one registered command and returns its response frame.
fn execute_command(impl_ref: &Impl, id: i32, cmd: &str, args: &JsonValue) -> String {
    let handlers = impl_ref.handlers.lock().unwrap();
    if let Some(handler_fn) = handlers.get(cmd) {
        write_diagnostic_log_entry(&format!("[webui] cmd: {cmd}"), DiagnosticLogLevel::Info);
        let data_json = match std::panic::catch_unwind(AssertUnwindSafe(|| handler_fn(args))) {
            Ok(data) => data,
            Err(_) => {
                write_diagnostic_log_entry(
                    &format!("[webui] cmd threw: {cmd}"),
                    DiagnosticLogLevel::Error,
                );
                "{}".to_owned()
            }
        };
        let reply = make_response_frame(id, true, &data_json);
        write_diagnostic_log_entry(
            &format!("[webui] reply len={}", reply.len()),
            DiagnosticLogLevel::Info,
        );
        reply
    } else {
        write_diagnostic_log_entry(
            &format!("[webui] unknown cmd: {cmd}"),
            DiagnosticLogLevel::Info,
        );
        let error = format!("\"{}\"", json_escape(&format!("unknown command: {cmd}")));
        make_response_frame(id, false, &error)
    }
}

struct WebEventPacket {
    message: String,
    bridge: *mut WebSettingsBridge,
}

unsafe fn bridge_impl<'a>(bridge: *mut WebSettingsBridge) -> Option<&'a mut Impl> {
    if bridge.is_null() {
        return None;
    }
    let bridge_ref = unsafe { &mut *bridge };
    if bridge_ref.impl_.is_null() {
        return None;
    }
    Some(unsafe { &mut *bridge_ref.impl_ })
}

unsafe extern "system" fn web_event_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WEB_EVENT_POSTED {
        if wparam.0 != 0 {
            let packet = unsafe { Box::from_raw(wparam.0 as *mut WebEventPacket) };
            if let Some(impl_) = unsafe { bridge_impl(packet.bridge) } {
                if !impl_.shutting_down.load(Ordering::SeqCst) {
                    if let Some(core) = impl_.core.as_ref() {
                        unsafe {
                            let _ = core_post_web_message_json(core.0, &packet.message);
                        }
                    }
                }
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

// ── COM handlers ──────────────────────────────────────────────────────────

#[repr(C)]
struct HandlerHeader {
    vtbl: *const c_void,
    refcount: AtomicU32,
}

unsafe fn handler_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
    handler_iid: GUID,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    if riid.is_null() {
        unsafe {
            *out = std::ptr::null_mut();
        }
        return E_NOINTERFACE;
    }
    let iid = unsafe { *riid };
    if iid == IID_UNKNOWN || iid == handler_iid {
        let header = unsafe { &*(this as *const HandlerHeader) };
        header.refcount.fetch_add(1, Ordering::SeqCst);
        unsafe {
            *out = this;
        }
        S_OK
    } else {
        unsafe {
            *out = std::ptr::null_mut();
        }
        E_NOINTERFACE
    }
}

macro_rules! handler_refcount {
    ($add:ident, $release:ident, $ty:ty) => {
        unsafe fn $add(this: *mut c_void) -> u32 {
            let header = unsafe { &*(this as *const HandlerHeader) };
            header.refcount.fetch_add(1, Ordering::SeqCst) + 1
        }
        unsafe extern "system" fn $release(this: *mut c_void) -> u32 {
            let header = unsafe { &*(this as *const HandlerHeader) };
            let previous = header.refcount.fetch_sub(1, Ordering::SeqCst);
            if previous == 1 {
                unsafe {
                    drop(Box::from_raw(this as *mut $ty));
                }
                0
            } else {
                previous - 1
            }
        }
    };
}

#[repr(C)]
struct EnvHandlerVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void, HRESULT, *mut c_void) -> HRESULT,
}

#[repr(C)]
struct EnvHandler {
    vtbl: *const EnvHandlerVtbl,
    refcount: AtomicU32,
    bridge: *mut WebSettingsBridge,
}

#[repr(C)]
struct CtrlHandlerVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void, HRESULT, *mut c_void) -> HRESULT,
}

#[repr(C)]
struct CtrlHandler {
    vtbl: *const CtrlHandlerVtbl,
    refcount: AtomicU32,
    bridge: *mut WebSettingsBridge,
}

#[repr(C)]
struct EventHandlerVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT,
}

#[repr(C)]
struct NavCompletedHandler {
    vtbl: *const EventHandlerVtbl,
    refcount: AtomicU32,
    bridge: *mut WebSettingsBridge,
}

#[repr(C)]
struct WebMessageVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT,
}

#[repr(C)]
struct WebMessageHandler {
    vtbl: *const WebMessageVtbl,
    refcount: AtomicU32,
    bridge: *mut WebSettingsBridge,
}

#[repr(C)]
struct ExecuteScriptHandlerVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void, HRESULT, *const u16) -> HRESULT,
}

#[repr(C)]
struct ExecuteScriptHandler {
    vtbl: *const ExecuteScriptHandlerVtbl,
    refcount: AtomicU32,
    bridge: *mut WebSettingsBridge,
}

handler_refcount!(env_handler_add_ref_impl, env_handler_release_fn, EnvHandler);
handler_refcount!(
    ctrl_handler_add_ref_impl,
    ctrl_handler_release_fn,
    CtrlHandler
);
handler_refcount!(
    nav_handler_add_ref_impl,
    nav_handler_release_fn,
    NavCompletedHandler
);
handler_refcount!(
    message_handler_add_ref_impl,
    message_handler_release_fn,
    WebMessageHandler
);
handler_refcount!(
    script_handler_add_ref_impl,
    script_handler_release_fn,
    ExecuteScriptHandler
);

unsafe extern "system" fn env_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { handler_query_interface(this, riid, out, IID_ENV_COMPLETED) }
}
unsafe extern "system" fn env_add_ref_fn(this: *mut c_void) -> u32 {
    unsafe { env_handler_add_ref_impl(this) }
}
unsafe extern "system" fn ctrl_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { handler_query_interface(this, riid, out, IID_CTRL_COMPLETED) }
}
unsafe extern "system" fn ctrl_add_ref_fn(this: *mut c_void) -> u32 {
    unsafe { ctrl_handler_add_ref_impl(this) }
}
unsafe extern "system" fn nav_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { handler_query_interface(this, riid, out, IID_NAV_COMPLETED) }
}
unsafe extern "system" fn nav_add_ref_fn(this: *mut c_void) -> u32 {
    unsafe { nav_handler_add_ref_impl(this) }
}
unsafe extern "system" fn message_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { handler_query_interface(this, riid, out, IID_WEB_MESSAGE) }
}
unsafe extern "system" fn message_add_ref_fn(this: *mut c_void) -> u32 {
    unsafe { message_handler_add_ref_impl(this) }
}
unsafe extern "system" fn script_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { handler_query_interface(this, riid, out, IID_EXECUTE_SCRIPT) }
}
unsafe extern "system" fn script_add_ref_fn(this: *mut c_void) -> u32 {
    unsafe { script_handler_add_ref_impl(this) }
}

unsafe extern "system" fn env_invoke(
    this: *mut c_void,
    result: HRESULT,
    created: *mut c_void,
) -> HRESULT {
    let handler = unsafe { &*(this as *const EnvHandler) };
    if result.0 < 0 || created.is_null() {
        return S_OK;
    }
    let bridge = handler.bridge;
    let Some(impl_) = (unsafe { bridge_impl(bridge) }) else {
        return S_OK;
    };
    if impl_.shutting_down.load(Ordering::SeqCst) {
        return S_OK;
    }
    unsafe {
        com_add_ref(created);
    }
    impl_.environment = Some(ComPtr(created));
    let ctrl_handler = Box::into_raw(Box::new(CtrlHandler {
        vtbl: &CTRL_VTABLE,
        refcount: AtomicU32::new(1),
        bridge,
    })) as *mut c_void;
    let c2 = unsafe { environment_create_controller(created, impl_.parent, ctrl_handler) };
    unsafe {
        com_release(ctrl_handler);
    }
    if c2.0 >= 0 {
        S_OK
    } else {
        c2
    }
}

unsafe extern "system" fn ctrl_invoke(
    this: *mut c_void,
    result: HRESULT,
    ctrl: *mut c_void,
) -> HRESULT {
    let handler = unsafe { &*(this as *const CtrlHandler) };
    if result.0 < 0 || ctrl.is_null() {
        return S_OK;
    }
    let bridge = handler.bridge;
    let Some(impl_) = (unsafe { bridge_impl(bridge) }) else {
        return S_OK;
    };
    if impl_.shutting_down.load(Ordering::SeqCst) {
        return S_OK;
    }
    unsafe {
        com_add_ref(ctrl);
    }
    impl_.controller = Some(ComPtr(ctrl));
    let Some(core) = (unsafe { controller_get_core(ctrl) }) else {
        return S_OK;
    };
    impl_.core = Some(ComPtr(core));
    impl_.core_atomic.store(core, Ordering::SeqCst);

    if let Some(ctrl2) = unsafe { query_interface(ctrl, &IID_CONTROLLER2) } {
        let ctrl2 = ComPtr(ctrl2);
        let dark = current_theme_mode() == ThemeMode::Dark;
        let color = if dark {
            CoreWebView2Color {
                a: 0x23,
                r: 0x20,
                g: 0x1F,
                b: 0xFF,
            }
        } else {
            CoreWebView2Color {
                a: 0xF3,
                r: 0xF3,
                g: 0xF3,
                b: 0xFF,
            }
        };
        unsafe {
            let _ = controller2_put_default_background_color(ctrl2.0, color);
        }
    }

    if let Some(settings) = unsafe { core_get_settings(core) } {
        let settings_guard = ComPtr(settings);
        unsafe {
            let _ = settings_put_context_menus_enabled(settings, false);
            let _ = settings_put_dev_tools_enabled(settings, false);
        }
        if let Some(settings3) = unsafe { query_interface(settings, &IID_SETTINGS3) } {
            let settings3_guard = ComPtr(settings3);
            unsafe {
                let _ = settings3_put_accelerator_keys_enabled(settings3_guard.0, false);
            }
        }
        drop(settings_guard);
    }

    let nav_handler = Box::into_raw(Box::new(NavCompletedHandler {
        vtbl: &EVENT_VTABLE,
        refcount: AtomicU32::new(1),
        bridge,
    })) as *mut c_void;
    let mut nav_token = EventRegistrationToken { value: 0 };
    if unsafe { core_add_navigation_completed(core, nav_handler, &mut nav_token) }.0 >= 0 {
        impl_.nav_completed_token = nav_token;
    }
    unsafe {
        com_release(nav_handler);
    }

    let message_handler = Box::into_raw(Box::new(WebMessageHandler {
        vtbl: &WEB_MESSAGE_VTABLE,
        refcount: AtomicU32::new(1),
        bridge,
    })) as *mut c_void;
    let mut message_token = EventRegistrationToken { value: 0 };
    if unsafe { core_add_web_message_received(core, message_handler, &mut message_token) }.0 >= 0 {
        impl_.web_message_token = message_token;
    }
    unsafe {
        com_release(message_handler);
    }

    if let Some(core3) = unsafe { query_interface(core, &IID_CORE_WEBVIEW2_3) } {
        let core3_guard = ComPtr(core3);
        let data_directory = get_data_directory_path().to_string_lossy().into_owned();
        let thumb_directory = get_default_thumbnail_cache_directory();
        unsafe {
            let _ = core3_set_virtual_host_mapping(core3_guard.0, "tidy.local", &data_directory);
            let _ = core3_set_virtual_host_mapping(core3_guard.0, "tidy.thumbs", &thumb_directory);
        }
    }

    let mut client = RECT::default();
    let mut width_now = 0i32;
    let mut height_now = 0i32;
    if unsafe { GetClientRect(impl_.parent, &mut client) }.is_ok() {
        width_now = client.right - client.left;
        height_now = client.bottom - client.top;
        if width_now > 0 && height_now > 0 {
            if let Some(ctrl_guard) = impl_.controller.as_ref() {
                unsafe {
                    let _ = controller_put_bounds(
                        ctrl_guard.0,
                        RECT {
                            left: 0,
                            top: 0,
                            right: width_now,
                            bottom: height_now,
                        },
                    );
                }
            }
        }
    }
    write_diagnostic_log_entry(
        &format!("[webui] controller ready, bounds={width_now}x{height_now}"),
        DiagnosticLogLevel::Info,
    );

    let url = "https://tidy.local/web-settings/index.html";
    write_diagnostic_log_entry(
        &format!("[webui] navigate: {url}"),
        DiagnosticLogLevel::Info,
    );
    unsafe {
        let _ = core_navigate(core, url);
    }

    let mut rc = RECT::default();
    if unsafe { GetClientRect(impl_.parent, &mut rc) }.is_ok() {
        if let Some(ctrl_guard) = impl_.controller.as_ref() {
            let width = rc.right - rc.left;
            let height = rc.bottom - rc.top;
            unsafe {
                let _ = controller_put_bounds(
                    ctrl_guard.0,
                    RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    },
                );
            }
        }
    }
    S_OK
}

unsafe extern "system" fn nav_invoke(
    this: *mut c_void,
    sender: *mut c_void,
    nav_args: *mut c_void,
) -> HRESULT {
    let handler = unsafe { &*(this as *const NavCompletedHandler) };
    let mut ok: i32 = 1;
    let mut status: i32 = 0;
    if !nav_args.is_null() {
        unsafe {
            let _ = navigation_args_is_success(nav_args, &mut ok);
            let _ = navigation_args_web_error_status(nav_args, &mut status);
        }
    }
    let level = if ok != 0 {
        DiagnosticLogLevel::Info
    } else {
        DiagnosticLogLevel::Error
    };
    write_diagnostic_log_entry(
        &format!(
            "[webui] navigation {} status={status}",
            if ok != 0 { "OK" } else { "FAIL" }
        ),
        level,
    );
    if ok != 0 && !sender.is_null() {
        let script_handler = Box::into_raw(Box::new(ExecuteScriptHandler {
            vtbl: &SCRIPT_VTABLE,
            refcount: AtomicU32::new(1),
            bridge: handler.bridge,
        })) as *mut c_void;
        let probe = "try{window.chrome.webview.postMessage({probe:'nav-ok'});}catch(e){}";
        unsafe {
            let _ = core_execute_script(sender, probe, script_handler);
            com_release(script_handler);
        }
    }
    S_OK
}

unsafe extern "system" fn script_invoke(
    _this: *mut c_void,
    _result: HRESULT,
    _json: *const u16,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn message_invoke(
    this: *mut c_void,
    _sender: *mut c_void,
    event_args: *mut c_void,
) -> HRESULT {
    let handler = unsafe { &*(this as *const WebMessageHandler) };
    let bridge = handler.bridge;
    let Some(impl_) = (unsafe { bridge_impl(bridge) }) else {
        return S_OK;
    };
    if impl_.shutting_down.load(Ordering::SeqCst) {
        return S_OK;
    }
    if event_args.is_null() {
        return S_OK;
    }
    let Some(raw) = (unsafe { web_message_args_get_json(event_args) }) else {
        return S_OK;
    };
    let json = wide_from_ptr(raw);
    unsafe {
        CoTaskMemFree(Some(raw as *const c_void));
    }

    let mut id = 0i32;
    let mut cmd = String::new();
    let mut args = JsonValue::default();
    if !parse_request_frame(&json, &mut id, &mut cmd, &mut args) {
        if let Ok(event_value) = parse_json(&json) {
            if event_value.is_object() {
                let mut handled = false;
                if let Some(name) = event_value.find("event") {
                    if name.is_string() && name.string == "js.error" {
                        let mut message = String::new();
                        if let Some(data) = event_value.find("data") {
                            if data.is_object() {
                                if let Some(msg) = data.find("msg") {
                                    if msg.is_string() {
                                        message = msg.string.clone();
                                    }
                                }
                            }
                        }
                        write_diagnostic_log_entry(
                            &format!("[webui] JS ERROR: {message}"),
                            DiagnosticLogLevel::Error,
                        );
                        handled = true;
                    }
                }
                if !handled && event_value.find("probe").is_some() {
                    write_diagnostic_log_entry(
                        &format!("[webui] probe arrived: {json}"),
                        DiagnosticLogLevel::Info,
                    );
                }
            }
        }
        return S_OK;
    }

    let reply = execute_command(impl_, id, &cmd, &args);
    let core = impl_.core_atomic.load(Ordering::SeqCst);
    if !core.is_null() {
        unsafe {
            let _ = core_post_web_message_json(core, &reply);
        }
    }
    S_OK
}

static ENV_VTABLE: EnvHandlerVtbl = EnvHandlerVtbl {
    query_interface: env_query_interface,
    add_ref: env_add_ref_fn,
    release: env_handler_release_fn,
    invoke: env_invoke,
};

static CTRL_VTABLE: CtrlHandlerVtbl = CtrlHandlerVtbl {
    query_interface: ctrl_query_interface,
    add_ref: ctrl_add_ref_fn,
    release: ctrl_handler_release_fn,
    invoke: ctrl_invoke,
};

static EVENT_VTABLE: EventHandlerVtbl = EventHandlerVtbl {
    query_interface: nav_query_interface,
    add_ref: nav_add_ref_fn,
    release: nav_handler_release_fn,
    invoke: nav_invoke,
};

// WebMessageHandler shares the event vtable layout but needs its own QI/release.
static WEB_MESSAGE_VTABLE: WebMessageVtbl = WebMessageVtbl {
    query_interface: message_query_interface,
    add_ref: message_add_ref_fn,
    release: message_handler_release_fn,
    invoke: message_invoke,
};

static SCRIPT_VTABLE: ExecuteScriptHandlerVtbl = ExecuteScriptHandlerVtbl {
    query_interface: script_query_interface,
    add_ref: script_add_ref_fn,
    release: script_handler_release_fn,
    invoke: script_invoke,
};

/// WebView2 settings UI host.
pub struct WebSettingsBridge {
    impl_: *mut Impl,
    visible: bool,
}

impl Default for WebSettingsBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl WebSettingsBridge {
    /// Injected host object script name.
    pub const K_BRIDGE_NAME: &'static str = "tidybridge";

    pub fn new() -> Self {
        Self {
            impl_: std::ptr::null_mut(),
            visible: false,
        }
    }

    pub fn create(&mut self, parent: HWND, user_data_dir: &str) -> bool {
        self.destroy();
        let bridge_ptr = self as *mut WebSettingsBridge;
        let impl_box = Box::new(Impl {
            parent,
            web_message_token: EventRegistrationToken { value: 0 },
            source_changed_token: EventRegistrationToken { value: 0 },
            nav_completed_token: EventRegistrationToken { value: 0 },
            environment: None,
            controller: None,
            core: None,
            core_atomic: AtomicPtr::new(std::ptr::null_mut()),
            event_hwnd: HWND::default(),
            ui_thread_id: 0,
            handlers: Mutex::new(HashMap::new()),
            shutting_down: AtomicBool::new(false),
            headless: false,
        });
        self.impl_ = Box::into_raw(impl_box);

        let class_wide = wide_z("NeatPaneWebEvent");
        let title_wide = wide_z("");
        let module = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        let hinstance = HINSTANCE(module.0);
        unsafe {
            let mut wc: WNDCLASSEXW = std::mem::zeroed();
            wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
            wc.lpfnWndProc = Some(web_event_wnd_proc);
            wc.hInstance = hinstance;
            wc.lpszClassName = PCWSTR(class_wide.as_ptr());
            let _ = RegisterClassExW(&wc);
            if let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_wide.as_ptr()),
                PCWSTR(title_wide.as_ptr()),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinstance),
                None,
            ) {
                (*self.impl_).event_hwnd = hwnd;
            }
        }
        unsafe {
            (*self.impl_).ui_thread_id = GetCurrentThreadId();
        }

        let env_handler = Box::into_raw(Box::new(EnvHandler {
            vtbl: &ENV_VTABLE,
            refcount: AtomicU32::new(1),
            bridge: bridge_ptr,
        })) as *mut c_void;
        let user_data_wide = wide_z(user_data_dir);
        let hr = unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                std::ptr::null(),
                user_data_wide.as_ptr(),
                std::ptr::null_mut(),
                env_handler,
            )
        };
        unsafe {
            com_release(env_handler);
        }
        hr.0 >= 0
    }

    /// Creates a headless bridge: the full command registry stays available,
    /// but no WebView2 objects are created. Commands are dispatched directly
    /// from the Slint settings UI, and events are forwarded to that UI.
    pub fn create_headless(&mut self) -> bool {
        self.destroy();
        let impl_box = Box::new(Impl {
            parent: HWND::default(),
            web_message_token: EventRegistrationToken { value: 0 },
            source_changed_token: EventRegistrationToken { value: 0 },
            nav_completed_token: EventRegistrationToken { value: 0 },
            environment: None,
            controller: None,
            core: None,
            core_atomic: AtomicPtr::new(std::ptr::null_mut()),
            event_hwnd: HWND::default(),
            ui_thread_id: unsafe { GetCurrentThreadId() },
            handlers: Mutex::new(HashMap::new()),
            shutting_down: AtomicBool::new(false),
            headless: true,
        });
        self.impl_ = Box::into_raw(impl_box);
        true
    }

    /// Executes one request frame synchronously and returns the response
    /// frame (used by the Slint settings UI).
    pub fn dispatch_request(&self, json: &str) -> Option<String> {
        if self.impl_.is_null() {
            return None;
        }
        let impl_ref = unsafe { &*self.impl_ };
        if impl_ref.shutting_down.load(Ordering::SeqCst) {
            return None;
        }
        let mut id = 0i32;
        let mut cmd = String::new();
        let mut args = JsonValue::default();
        if !parse_request_frame(json, &mut id, &mut cmd, &mut args) {
            return None;
        }
        Some(execute_command(impl_ref, id, &cmd, &args))
    }

    pub fn is_headless(&self) -> bool {
        if self.impl_.is_null() {
            return false;
        }
        unsafe { (*self.impl_).headless }
    }

    pub fn destroy(&mut self) {
        if self.impl_.is_null() {
            return;
        }
        let impl_ptr = self.impl_;
        unsafe {
            let impl_ref = &mut *impl_ptr;
            impl_ref.shutting_down.store(true, Ordering::SeqCst);
            if let Some(core) = impl_ref.core.as_ref() {
                if impl_ref.web_message_token.value != 0 {
                    core_remove_web_message_received(core.0, impl_ref.web_message_token);
                }
                if impl_ref.nav_completed_token.value != 0 {
                    core_remove_navigation_completed(core.0, impl_ref.nav_completed_token);
                }
                if impl_ref.source_changed_token.value != 0 {
                    core_remove_source_changed(core.0, impl_ref.source_changed_token);
                }
            }
            impl_ref
                .core_atomic
                .store(std::ptr::null_mut(), Ordering::SeqCst);
            if let Some(controller) = impl_ref.controller.take() {
                let _ = controller_close(controller.0);
                drop(controller);
            }
            impl_ref.core = None;
            impl_ref.environment = None;
            if !impl_ref.event_hwnd.0.is_null() {
                let _ = DestroyWindow(impl_ref.event_hwnd);
                impl_ref.event_hwnd = HWND::default();
            }
        }
        self.impl_ = std::ptr::null_mut();
        self.visible = false;
        unsafe {
            drop(Box::from_raw(impl_ptr));
        }
    }

    pub fn register_command(&self, cmd: &str, handler: CommandHandler) {
        if self.impl_.is_null() {
            return;
        }
        let impl_ref = unsafe { &*self.impl_ };
        let mut handlers = impl_ref.handlers.lock().unwrap();
        handlers.insert(cmd.to_owned(), handler);
    }

    pub fn post_event(&self, event_name: &str, data_json: &str) {
        if self.impl_.is_null() {
            return;
        }
        let impl_ref = unsafe { &*self.impl_ };
        if impl_ref.headless {
            crate::settings_slint::post_event_to_ui(event_name, data_json);
            return;
        }
        if !self.is_ready() {
            return;
        }
        let frame = make_event_frame(event_name, data_json);
        let current_thread = unsafe { GetCurrentThreadId() };
        if current_thread == impl_ref.ui_thread_id {
            if let Some(core) = impl_ref.core.as_ref() {
                unsafe {
                    let _ = core_post_web_message_json(core.0, &frame);
                }
            }
            return;
        }
        let packet = Box::into_raw(Box::new(WebEventPacket {
            message: frame,
            bridge: self as *const WebSettingsBridge as *mut WebSettingsBridge,
        }));
        if unsafe {
            PostMessageW(
                Some(impl_ref.event_hwnd),
                WEB_EVENT_POSTED,
                WPARAM(packet as usize),
                LPARAM(0),
            )
        }
        .is_err()
        {
            unsafe {
                drop(Box::from_raw(packet));
            }
        }
    }

    pub fn is_ready(&self) -> bool {
        if self.impl_.is_null() {
            return false;
        }
        let impl_ref = unsafe { &*self.impl_ };
        if impl_ref.headless {
            return !impl_ref.shutting_down.load(Ordering::SeqCst);
        }
        !impl_ref.core_atomic.load(Ordering::SeqCst).is_null()
            && !impl_ref.shutting_down.load(Ordering::SeqCst)
    }

    pub fn resize(&self, width: i32, height: i32) {
        if self.impl_.is_null() {
            return;
        }
        let impl_ref = unsafe { &*self.impl_ };
        if let Some(controller) = impl_ref.controller.as_ref() {
            unsafe {
                let _ = controller_put_bounds(
                    controller.0,
                    RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    },
                );
            }
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.impl_.is_null() {
            return;
        }
        let impl_ref = unsafe { &*self.impl_ };
        if let Some(controller) = impl_ref.controller.as_ref() {
            unsafe {
                let _ = controller_put_visible(controller.0, visible);
            }
            self.visible = visible;
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }
}

impl Drop for WebSettingsBridge {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_helpers_match_protocol() {
        assert_eq!(
            make_response_frame(7, true, "{\"ok\":1}"),
            "{\"id\":7,\"ok\":true,\"data\":{\"ok\":1}}"
        );
        assert_eq!(
            make_response_frame(8, true, ""),
            "{\"id\":8,\"ok\":true,\"data\":{}}"
        );
        assert_eq!(
            make_response_frame(9, false, "\"bad\""),
            "{\"id\":9,\"ok\":false,\"error\":\"bad\"}"
        );
        assert_eq!(
            make_event_frame("mem", "{\"v\":1}"),
            "{\"event\":\"mem\",\"data\":{\"v\":1}}"
        );
        assert_eq!(
            make_event_frame("a\"b", ""),
            "{\"event\":\"a\\\"b\",\"data\":{}}"
        );
    }

    #[test]
    fn request_frame_parses_id_cmd_and_args() {
        let mut id = 0;
        let mut cmd = String::new();
        let mut args = JsonValue::default();
        assert!(parse_request_frame(
            "{\"id\":12,\"cmd\":\"ping\",\"args\":{\"x\":3}}",
            &mut id,
            &mut cmd,
            &mut args
        ));
        assert_eq!(id, 12);
        assert_eq!(cmd, "ping");
        assert!(args.is_object());
        assert_eq!(args.find("x").unwrap().number, 3.0);
        assert!(!parse_request_frame(
            "{\"probe\":\"x\"}",
            &mut id,
            &mut cmd,
            &mut args
        ));
        assert_eq!(id, 0);
        assert!(cmd.is_empty());
    }

    #[test]
    fn uninitialized_bridge_is_safe_and_not_ready() {
        let mut bridge = WebSettingsBridge::new();
        assert!(!bridge.is_ready());
        assert!(!bridge.is_visible());
        bridge.resize(10, 10);
        bridge.post_event("x", "{}");
        bridge.set_visible(true);
        assert!(!bridge.is_visible());
        bridge.destroy();
        bridge.destroy();
    }
}
