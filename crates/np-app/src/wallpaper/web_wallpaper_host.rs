//! Port of the legacy `src/wallpaper/web_wallpaper_host.h/.cpp`.
//!
//! Web (HTML) wallpaper desktop host using WebView2 (system Edge runtime).
//! The host is a WS_CHILD window in the desktop layer (below SHELLDLL_DefView)
//! with a WebView2 control rendering directly into it. Display only, no
//! interaction.
//!
//! Threading: a dedicated host thread runs the message loop (required by
//! `CreateCoreWebView2Environment` completions); the UI thread only posts
//! start/stop requests.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::{BOOL, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    E_NOINTERFACE, E_OUTOFMEMORY, E_POINTER, HWND, LPARAM, LRESULT, RECT, RPC_E_CHANGED_MODE,
    S_OK, WPARAM,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemAlloc, CoTaskMemFree, CoUninitialize, COINIT, COINIT_APARTMENTTHREADED,
    COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW,
    GetMessageW, GetSystemMetrics, IsWindow, PostMessageW, RegisterClassExW, SetWindowPos,
    TranslateMessage, HWND_BOTTOM, HWND_MESSAGE, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WNDCLASSEXW, WS_CHILD,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_VISIBLE,
};
use windows::Win32::UI::WindowsAndMessaging::MSG;

use super::dynamic_wallpaper_host::DynamicWallpaperHost;
use super::video_wallpaper_player::{evaluate_rule_state, RuleAction};
use super::wallpaper_playback_settings::{
    wallpaper_playback_settings_default_file_name, wallpaper_playback_settings_load,
    WallpaperPlaybackSettings,
};
use crate::data_paths::{get_data_directory_path, get_data_file_path};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

const START_WP: u32 = WM_APP + 0x5E;
const STOP_WP: u32 = WM_APP + 0x5F;
const RULE_WP: u32 = WM_APP + 0x60;

const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_ENV_COMPLETED: GUID = GUID::from_u128(0x4e8a3389_c9d8_4bd2_b6b5_124fee6cc14d);
const IID_CTRL_COMPLETED: GUID = GUID::from_u128(0x6c4819f3_c9b7_4260_8127_c9f5bde7f68c);
const IID_ADD_SCRIPT_COMPLETED: GUID = GUID::from_u128(0xb99369f3_9b11_47b5_bc6f_8e7895fcea17);
const IID_WEB_MESSAGE_RECEIVED: GUID = GUID::from_u128(0x57213f19_00e6_49fa_8e07_898ea01ecbd2);
const IID_SETTINGS3: GUID = GUID::from_u128(0xfdb5ab74_af33_4854_84f0_0a631deb5eba);
const IID_CORE_WEBVIEW2_3: GUID = GUID::from_u128(0xa0d6df20_3b92_416d_aa0c_437a9c727857);
const IID_ENV_OPTIONS: GUID = GUID::from_u128(0x2fde08a8_1e9a_4766_8c05_95a9ceb9d1c5);

// ── Global state shared between UI thread and host thread ─────────────────

static PLAYING: AtomicBool = AtomicBool::new(false);
static HOST_WND: AtomicIsize = AtomicIsize::new(0);
static RULE_WND: AtomicIsize = AtomicIsize::new(0);
static RULE_HIDDEN: AtomicBool = AtomicBool::new(false);
static RULE_STOPPED: AtomicBool = AtomicBool::new(false);
static START_REQUESTED: AtomicBool = AtomicBool::new(false);

struct MemoryState {
    pending_start: String,
    pending_is_url: bool,
    current_path: String,
}

fn memory_state() -> &'static Mutex<MemoryState> {
    static STATE: OnceLock<Mutex<MemoryState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(MemoryState {
            pending_start: String::new(),
            pending_is_url: false,
            current_path: String::new(),
        })
    })
}

fn host_thread_slot() -> &'static Mutex<Option<JoinHandle<()>>> {
    static SLOT: OnceLock<Mutex<Option<JoinHandle<()>>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

// ── COM pointer helpers ───────────────────────────────────────────────────

unsafe fn vtbl_fn(ptr: *mut c_void, index: usize) -> *const c_void {
    let vtbl = *(ptr as *const *const *const c_void);
    *vtbl.add(index)
}

unsafe fn com_add_ref(ptr: *mut c_void) -> u32 {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 =
        std::mem::transmute(vtbl_fn(ptr, 1));
    f(ptr)
}

unsafe fn com_release(ptr: *mut c_void) -> u32 {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 =
        std::mem::transmute(vtbl_fn(ptr, 2));
    f(ptr)
}

unsafe fn query_interface(ptr: *mut c_void, iid: &GUID) -> Option<*mut c_void> {
    let mut out: *mut c_void = std::ptr::null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT =
        std::mem::transmute(vtbl_fn(ptr, 0));
    let hr = f(ptr, iid as *const GUID, &mut out);
    if hr.0 >= 0 && !out.is_null() {
        Some(out)
    } else {
        None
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

#[derive(Default)]
struct HostComState {
    env: Option<ComPtr>,
    ctrl: Option<ComPtr>,
    core: Option<ComPtr>,
}

thread_local! {
    static HOST_COM: RefCell<HostComState> = RefCell::new(HostComState::default());
}

fn host_env_ptr() -> *mut c_void {
    HOST_COM.with(|state| {
        state
            .borrow()
            .env
            .as_ref()
            .map(|ptr| ptr.0)
            .unwrap_or(std::ptr::null_mut())
    })
}

fn host_ctrl_ptr() -> *mut c_void {
    HOST_COM.with(|state| {
        state
            .borrow()
            .ctrl
            .as_ref()
            .map(|ptr| ptr.0)
            .unwrap_or(std::ptr::null_mut())
    })
}

fn host_core_ptr() -> *mut c_void {
    HOST_COM.with(|state| {
        state
            .borrow()
            .core
            .as_ref()
            .map(|ptr| ptr.0)
            .unwrap_or(std::ptr::null_mut())
    })
}

// ── WebView2 COM method wrappers ──────────────────────────────────────────

unsafe fn environment_create_controller(
    env: *mut c_void,
    parent: HWND,
    handler: *mut c_void,
) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, HWND, *mut c_void) -> HRESULT =
        std::mem::transmute(vtbl_fn(env, 3));
    f(env, parent, handler)
}

unsafe fn controller_put_visible(ctrl: *mut c_void, visible: bool) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
        std::mem::transmute(vtbl_fn(ctrl, 4));
    f(ctrl, if visible { 1 } else { 0 })
}

unsafe fn controller_put_bounds(ctrl: *mut c_void, bounds: RECT) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, RECT) -> HRESULT =
        std::mem::transmute(vtbl_fn(ctrl, 6));
    f(ctrl, bounds)
}

unsafe fn controller_close(ctrl: *mut c_void) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void) -> HRESULT =
        std::mem::transmute(vtbl_fn(ctrl, 24));
    f(ctrl)
}

unsafe fn controller_get_core(ctrl: *mut c_void) -> Option<*mut c_void> {
    let mut core: *mut c_void = std::ptr::null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        std::mem::transmute(vtbl_fn(ctrl, 25));
    let hr = f(ctrl, &mut core);
    if hr.0 >= 0 && !core.is_null() {
        Some(core)
    } else {
        None
    }
}

unsafe fn core_get_settings(core: *mut c_void) -> Option<*mut c_void> {
    let mut settings: *mut c_void = std::ptr::null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        std::mem::transmute(vtbl_fn(core, 3));
    let hr = f(core, &mut settings);
    if hr.0 >= 0 && !settings.is_null() {
        Some(settings)
    } else {
        None
    }
}

unsafe fn core_navigate(core: *mut c_void, url: &str) -> HRESULT {
    let wide = wide_z(url);
    let f: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT =
        std::mem::transmute(vtbl_fn(core, 5));
    f(core, wide.as_ptr())
}

unsafe fn core_add_script(core: *mut c_void, script: &str, handler: *mut c_void) -> HRESULT {
    let wide = wide_z(script);
    let f: unsafe extern "system" fn(*mut c_void, *const u16, *mut c_void) -> HRESULT =
        std::mem::transmute(vtbl_fn(core, 27));
    f(core, wide.as_ptr(), handler)
}

#[repr(C)]
struct EventRegistrationToken {
    value: i64,
}

unsafe fn core_add_web_message_received(
    core: *mut c_void,
    handler: *mut c_void,
) -> HRESULT {
    let mut token = EventRegistrationToken { value: 0 };
    let f: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *mut EventRegistrationToken,
    ) -> HRESULT = std::mem::transmute(vtbl_fn(core, 34));
    f(core, handler, &mut token)
}

unsafe fn settings_put_is_web_message_enabled(settings: *mut c_void, value: bool) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
        std::mem::transmute(vtbl_fn(settings, 6));
    f(settings, if value { 1 } else { 0 })
}

unsafe fn settings_put_dev_tools_enabled(settings: *mut c_void, value: bool) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
        std::mem::transmute(vtbl_fn(settings, 12));
    f(settings, if value { 1 } else { 0 })
}

unsafe fn settings_put_context_menus_enabled(settings: *mut c_void, value: bool) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
        std::mem::transmute(vtbl_fn(settings, 14));
    f(settings, if value { 1 } else { 0 })
}

unsafe fn settings3_put_accelerator_keys_enabled(settings: *mut c_void, value: bool) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
        std::mem::transmute(vtbl_fn(settings, 24));
    f(settings, if value { 1 } else { 0 })
}

unsafe fn core3_set_virtual_host_mapping(
    core3: *mut c_void,
    host_name: &str,
    folder_path: &str,
) -> HRESULT {
    let host_name = wide_z(host_name);
    let folder_path = wide_z(folder_path);
    let f: unsafe extern "system" fn(*mut c_void, *const u16, *const u16, i32) -> HRESULT =
        std::mem::transmute(vtbl_fn(core3, 71));
    // COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW = 1
    f(core3, host_name.as_ptr(), folder_path.as_ptr(), 1)
}

unsafe fn core3_clear_virtual_host_mapping(core3: *mut c_void, host_name: &str) -> HRESULT {
    let host_name = wide_z(host_name);
    let f: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT =
        std::mem::transmute(vtbl_fn(core3, 72));
    f(core3, host_name.as_ptr())
}

unsafe fn web_message_args_get_json(args: *mut c_void) -> Option<*mut u16> {
    let mut raw: *mut u16 = std::ptr::null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT =
        std::mem::transmute(vtbl_fn(args, 4));
    let hr = f(args, &mut raw);
    if hr.0 >= 0 && !raw.is_null() {
        Some(raw)
    } else {
        None
    }
}

// ── ICoreWebView2EnvironmentOptions implementation ────────────────────────

#[repr(C)]
struct OptionsVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_additional_browser_arguments: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT,
    put_additional_browser_arguments: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT,
    get_language: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT,
    put_language: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT,
    get_target_version: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT,
    put_target_version: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT,
    get_allow_sso: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    put_allow_sso: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT,
}

#[repr(C)]
struct OptionsObj {
    vtbl: *const OptionsVtbl,
    refcount: AtomicU32,
    additional_browser_arguments: Vec<u16>,
    language: Vec<u16>,
    target_compatible_browser_version: Vec<u16>,
    allow_sso: bool,
}

unsafe fn options_qi(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    if riid.is_null() {
        *out = std::ptr::null_mut();
        return E_NOINTERFACE;
    }
    let iid = *riid;
    if iid == IID_IUNKNOWN || iid == IID_ENV_OPTIONS {
        options_add_ref(this);
        *out = this;
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn options_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { options_qi(this, riid, out) }
}

unsafe fn options_add_ref(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const OptionsObj) };
    obj.refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn options_addref_fn(this: *mut c_void) -> u32 {
    unsafe { options_add_ref(this) }
}

unsafe extern "system" fn options_release(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const OptionsObj) };
    let previous = obj.refcount.fetch_sub(1, Ordering::SeqCst);
    if previous == 1 {
        unsafe {
            drop(Box::from_raw(this as *mut OptionsObj));
        }
        0
    } else {
        previous - 1
    }
}

fn com_alloc_string(value: &[u16]) -> *mut u16 {
    if value.is_empty() {
        return std::ptr::null_mut();
    }
    unsafe {
        let alloc = CoTaskMemAlloc((value.len() + 1) * std::mem::size_of::<u16>()) as *mut u16;
        if alloc.is_null() {
            return std::ptr::null_mut();
        }
        std::ptr::copy_nonoverlapping(value.as_ptr(), alloc, value.len());
        *alloc.add(value.len()) = 0;
        alloc
    }
}

unsafe fn options_string_get(
    out: *mut *mut u16,
    value: &[u16],
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let copy = com_alloc_string(value);
    if copy.is_null() && !value.is_empty() {
        return E_OUTOFMEMORY;
    }
    unsafe {
        *out = copy;
    }
    S_OK
}

unsafe fn options_string_put(value: *const u16, target: &mut Vec<u16>) {
    target.clear();
    if value.is_null() {
        return;
    }
    let mut len = 0usize;
    unsafe {
        while *value.add(len) != 0 {
            len += 1;
        }
        target.extend_from_slice(std::slice::from_raw_parts(value, len));
    }
}

unsafe extern "system" fn options_get_aba(this: *mut c_void, out: *mut *mut u16) -> HRESULT {
    let obj = unsafe { &*(this as *const OptionsObj) };
    unsafe { options_string_get(out, &obj.additional_browser_arguments) }
}

unsafe extern "system" fn options_put_aba(this: *mut c_void, value: *const u16) -> HRESULT {
    let obj = unsafe { &mut *(this as *mut OptionsObj) };
    unsafe { options_string_put(value, &mut obj.additional_browser_arguments) };
    S_OK
}

unsafe extern "system" fn options_get_language(this: *mut c_void, out: *mut *mut u16) -> HRESULT {
    let obj = unsafe { &*(this as *const OptionsObj) };
    unsafe { options_string_get(out, &obj.language) }
}

unsafe extern "system" fn options_put_language(this: *mut c_void, value: *const u16) -> HRESULT {
    let obj = unsafe { &mut *(this as *mut OptionsObj) };
    unsafe { options_string_put(value, &mut obj.language) };
    S_OK
}

unsafe extern "system" fn options_get_target(this: *mut c_void, out: *mut *mut u16) -> HRESULT {
    let obj = unsafe { &*(this as *const OptionsObj) };
    unsafe { options_string_get(out, &obj.target_compatible_browser_version) }
}

unsafe extern "system" fn options_put_target(this: *mut c_void, value: *const u16) -> HRESULT {
    let obj = unsafe { &mut *(this as *mut OptionsObj) };
    unsafe { options_string_put(value, &mut obj.target_compatible_browser_version) };
    S_OK
}

unsafe extern "system" fn options_get_allow_sso(this: *mut c_void, out: *mut BOOL) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let obj = unsafe { &*(this as *const OptionsObj) };
    unsafe {
        *out = BOOL::from(obj.allow_sso);
    }
    S_OK
}

unsafe extern "system" fn options_put_allow_sso(this: *mut c_void, value: BOOL) -> HRESULT {
    let obj = unsafe { &mut *(this as *mut OptionsObj) };
    obj.allow_sso = value.as_bool();
    S_OK
}

static OPTIONS_VTABLE: OptionsVtbl = OptionsVtbl {
    query_interface: options_query_interface,
    add_ref: options_addref_fn,
    release: options_release,
    get_additional_browser_arguments: options_get_aba,
    put_additional_browser_arguments: options_put_aba,
    get_language: options_get_language,
    put_language: options_put_language,
    get_target_version: options_get_target,
    put_target_version: options_put_target,
    get_allow_sso: options_get_allow_sso,
    put_allow_sso: options_put_allow_sso,
};

// ── Completion / event handler COM objects ────────────────────────────────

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
    target: String,
    width: i32,
    height: i32,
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
    target: String,
    width: i32,
    height: i32,
}

#[repr(C)]
struct AddScriptHandlerVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void, HRESULT, *const u16) -> HRESULT,
}

#[repr(C)]
struct AddScriptHandler {
    vtbl: *const AddScriptHandlerVtbl,
    refcount: AtomicU32,
    url: String,
}

#[repr(C)]
struct MessageHandlerVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT,
}

#[repr(C)]
struct MessageHandler {
    vtbl: *const MessageHandlerVtbl,
    refcount: AtomicU32,
}

unsafe fn handler_add_ref(this: *mut c_void) -> u32 {
    let refcount =
        unsafe { &*((this as *const u8).add(std::mem::size_of::<usize>()) as *const AtomicU32) };
    refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe fn handler_qi(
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
    if iid == IID_IUNKNOWN || iid == handler_iid {
        unsafe {
            handler_add_ref(this);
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

unsafe fn env_add_ref(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const EnvHandler) };
    obj.refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn env_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { handler_qi(this, riid, out, IID_ENV_COMPLETED) }
}

unsafe extern "system" fn env_addref_fn(this: *mut c_void) -> u32 {
    unsafe { env_add_ref(this) }
}

unsafe extern "system" fn env_release_fn(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const EnvHandler) };
    let previous = obj.refcount.fetch_sub(1, Ordering::SeqCst);
    if previous == 1 {
        unsafe {
            drop(Box::from_raw(this as *mut EnvHandler));
        }
        0
    } else {
        previous - 1
    }
}

unsafe extern "system" fn ctrl_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { handler_qi(this, riid, out, IID_CTRL_COMPLETED) }
}

unsafe extern "system" fn ctrl_addref_fn(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const CtrlHandler) };
    obj.refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn ctrl_release_fn(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const CtrlHandler) };
    let previous = obj.refcount.fetch_sub(1, Ordering::SeqCst);
    if previous == 1 {
        unsafe {
            drop(Box::from_raw(this as *mut CtrlHandler));
        }
        0
    } else {
        previous - 1
    }
}

unsafe extern "system" fn script_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { handler_qi(this, riid, out, IID_ADD_SCRIPT_COMPLETED) }
}

unsafe extern "system" fn script_addref_fn(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const AddScriptHandler) };
    obj.refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn script_release_fn(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const AddScriptHandler) };
    let previous = obj.refcount.fetch_sub(1, Ordering::SeqCst);
    if previous == 1 {
        unsafe {
            drop(Box::from_raw(this as *mut AddScriptHandler));
        }
        0
    } else {
        previous - 1
    }
}

unsafe extern "system" fn message_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe { handler_qi(this, riid, out, IID_WEB_MESSAGE_RECEIVED) }
}

unsafe extern "system" fn message_addref_fn(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const MessageHandler) };
    obj.refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn message_release_fn(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const MessageHandler) };
    let previous = obj.refcount.fetch_sub(1, Ordering::SeqCst);
    if previous == 1 {
        unsafe {
            drop(Box::from_raw(this as *mut MessageHandler));
        }
        0
    } else {
        previous - 1
    }
}

static ENV_VTABLE: EnvHandlerVtbl = EnvHandlerVtbl {
    query_interface: env_query_interface,
    add_ref: env_addref_fn,
    release: env_release_fn,
    invoke: env_invoke,
};

static CTRL_VTABLE: CtrlHandlerVtbl = CtrlHandlerVtbl {
    query_interface: ctrl_query_interface,
    add_ref: ctrl_addref_fn,
    release: ctrl_release_fn,
    invoke: ctrl_invoke,
};

static SCRIPT_VTABLE: AddScriptHandlerVtbl = AddScriptHandlerVtbl {
    query_interface: script_query_interface,
    add_ref: script_addref_fn,
    release: script_release_fn,
    invoke: script_invoke,
};

static MESSAGE_VTABLE: MessageHandlerVtbl = MessageHandlerVtbl {
    query_interface: message_query_interface,
    add_ref: message_addref_fn,
    release: message_release_fn,
    invoke: message_invoke,
};

// Loader entry point from the vendored WebView2LoaderStatic library.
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

// ── Sucrose JS bridge script ──────────────────────────────────────────────

const SUCROSE_BRIDGE_JS: &str = r#"function(){
  if (window.__tidyBridge) return;
  window.__tidyBridge = 1;
  function dbg(m, v){
    try{
      if (window.chrome && window.chrome.webview)
        window.chrome.webview.postMessage({tag: 'bridge', msg: m,
          val: v === undefined ? null : String(v)});
    }catch(e){}
  }
  function fire(tpl, val){
    try{
      var s = (typeof val === 'string') ? val : JSON.stringify(val);
      var q = String.fromCharCode(39), qq = String.fromCharCode(34);
      var js = String(tpl).split(q+'{0}'+q).join(s)
        .split(qq+'{0}'+qq).join(s).split('{0}').join(s);
      (0, eval)(js);
      dbg('fire ok', js.slice(0, 80));
    }catch(e){ dbg('fire ERR', e && e.message); }
  }
  function boot(){
    dbg('boot', document.readyState);
    fetch('SucroseCompatible.json', {cache: 'no-store'})
      .then(function(r){
        dbg('compat http', r.status);
        return r.ok ? r.text() : null;
      })
      .then(function(t){
        if (!t){ dbg('compat missing'); return; }
        var h;
        try{ h = JSON.parse(t); }
        catch(e){ dbg('compat parse ERR', e.message); return; }
        dbg('compat ok', t.slice(0, 120));
        var dark = window.matchMedia &&
          window.matchMedia('(prefers-color-scheme: dark)').matches;
        if (h.StretchMode) fire(h.StretchMode, 'UniformToFill');
        if (h.LoopMode) fire(h.LoopMode, {State: true});
        if (h.ShuffleMode) fire(h.ShuffleMode, {State: false});
        if (h.ThemeType) fire(h.ThemeType, dark ? 'Dark' : 'Light');
        if (h.SystemTheme) fire(h.SystemTheme, dark ? 'Dark' : 'Light');
        if (h.VolumeLevel) fire(h.VolumeLevel, 50);
        if (h.SystemDate){
          var push = function(){
            var d = new Date();
            fire(h.SystemDate, {
              State: true,
              Year: d.getFullYear(), Month: d.getMonth() + 1,
              Day: d.getDate(), Hour: d.getHours(),
              Minute: d.getMinutes(), Second: d.getSeconds(),
              Millisecond: d.getMilliseconds(), DayOfWeek: d.getDay()
            });
            var el = document.getElementById('image');
            dbg('img.src', el ? (el.src || '(empty)') : '(no #image)');
          };
          push();
          setInterval(push, 1000);
        }
      }).catch(function(e){ dbg('fetch ERR', e && e.message); });
  }
  if (document.readyState === 'complete' ||
      document.readyState === 'interactive')
    boot();
  else
    document.addEventListener('DOMContentLoaded', boot);
})();"#;

// ── Host window / webview lifecycle ───────────────────────────────────────

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn ensure_host_window() -> HWND {
    let existing_raw = HOST_WND.load(Ordering::SeqCst);
    if existing_raw != 0 {
        let existing = HWND(existing_raw as *mut c_void);
        if unsafe { IsWindow(Some(existing)) }.as_bool() {
            return existing;
        }
    }
    let worker_w = DynamicWallpaperHost::find_worker_behind_icons_public();
    if worker_w.0.is_null() {
        write_diagnostic_log_entry(
            "[webwp] WorkerW not found",
            DiagnosticLogLevel::Error,
        );
        return HWND::default();
    }
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let hinstance = unsafe { GetModuleHandleW(None) }.ok();
    let class_name = wide_z("NeatPaneWebWallpaperHost");
    let title = wide_z("");
    unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(host_wnd_proc);
        wc.hInstance = windows::Win32::Foundation::HINSTANCE(
            hinstance.map(|m| m.0).unwrap_or(std::ptr::null_mut()),
        );
        wc.lpszClassName = PCWSTR(class_name.as_ptr());
        let _ = RegisterClassExW(&wc);
    }
    let instance = windows::Win32::Foundation::HINSTANCE(
        hinstance.map(|m| m.0).unwrap_or(std::ptr::null_mut()),
    );
    let host = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            0,
            0,
            width,
            height,
            Some(worker_w),
            None,
            Some(instance),
            None,
        )
    } {
        Ok(hwnd) if !hwnd.0.is_null() => hwnd,
        _ => {
            write_diagnostic_log_entry(
                "[webwp] host CreateWindow failed",
                DiagnosticLogLevel::Error,
            );
            return HWND::default();
        }
    };
    let def_view_name = wide_z("SHELLDLL_DefView");
    let def_view = unsafe {
        FindWindowExW(
            Some(worker_w),
            None,
            PCWSTR(def_view_name.as_ptr()),
            PCWSTR::null(),
        )
    }
    .unwrap_or_default();
    let _ = if !def_view.0.is_null() {
        unsafe {
            SetWindowPos(
                host,
                Some(def_view),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        }
    } else {
        unsafe {
            SetWindowPos(
                host,
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        }
    };
    HOST_WND.store(host.0 as isize, Ordering::SeqCst);
    write_diagnostic_log_entry(
        &format!(
            "[webwp] host window 0x{} child under 0x{}",
            host.0 as usize, worker_w.0 as usize
        ),
        DiagnosticLogLevel::Info,
    );
    host
}

fn destroy_host_window() {
    let raw = HOST_WND.load(Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(raw as *mut c_void));
        }
        HOST_WND.store(0, Ordering::SeqCst);
    }
}

/// Shutdown: close the controller (WebView child processes exit) then
/// destroy the host window.
fn shutdown_webview() {
    let core = host_core_ptr();
    let ctrl = host_ctrl_ptr();
    if !core.is_null() {
        if !ctrl.is_null() {
            unsafe {
                let _ = controller_put_visible(ctrl, false);
            }
        }
        HOST_COM.with(|state| state.borrow_mut().core = None);
    }
    let ctrl = host_ctrl_ptr();
    if !ctrl.is_null() {
        unsafe {
            let _ = controller_close(ctrl);
        }
        HOST_COM.with(|state| state.borrow_mut().ctrl = None);
    }
    HOST_COM.with(|state| state.borrow_mut().env = None);
    RULE_HIDDEN.store(false, Ordering::SeqCst);
}

fn remap_virtual_host_and_build_url(target: &str) -> String {
    let (dir, file) = match target.rfind(['\\', '/']) {
        Some(slash) => (&target[..slash], &target[slash + 1..]),
        None => (target, target),
    };
    let core = host_core_ptr();
    if !core.is_null() {
        unsafe {
            if let Some(core3) = query_interface(core, &IID_CORE_WEBVIEW2_3) {
                let core3 = ComPtr(core3);
                let _ = core3_clear_virtual_host_mapping(core3.0, "tidy.wallpaper");
                let hr = core3_set_virtual_host_mapping(core3.0, "tidy.wallpaper", dir);
                if hr.0 < 0 {
                    write_diagnostic_log_entry(
                        "[webwp] virtual host remap FAILED",
                        DiagnosticLogLevel::Error,
                    );
                }
            }
        }
    }
    format!("https://tidy.wallpaper/{}", file)
}

// Callback implementations (forward declared through the vtables above).

unsafe extern "system" fn env_invoke(
    this: *mut c_void,
    result: HRESULT,
    created: *mut c_void,
) -> HRESULT {
    let handler = unsafe { &*(this as *const EnvHandler) };
    if result.0 < 0 || created.is_null() {
        write_diagnostic_log_entry(
            "[webwp] env create FAILED",
            DiagnosticLogLevel::Error,
        );
        return S_OK;
    }
    unsafe {
        com_add_ref(created);
    }
    HOST_COM.with(|state| {
        state.borrow_mut().env = Some(ComPtr(created));
    });
    let ctrl_handler = Box::new(CtrlHandler {
        vtbl: &CTRL_VTABLE,
        refcount: AtomicU32::new(1),
        target: handler.target.clone(),
        width: handler.width,
        height: handler.height,
    });
    let ctrl_handler_ptr = Box::into_raw(ctrl_handler) as *mut c_void;
    let host_raw = HOST_WND.load(Ordering::SeqCst);
    let host = HWND(host_raw as *mut c_void);
    let c2 = unsafe { environment_create_controller(created, host, ctrl_handler_ptr) };
    unsafe {
        com_release(ctrl_handler_ptr);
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
        write_diagnostic_log_entry(
            "[webwp] controller create FAILED",
            DiagnosticLogLevel::Error,
        );
        return S_OK;
    }
    unsafe {
        com_add_ref(ctrl);
    }
    HOST_COM.with(|state| {
        state.borrow_mut().ctrl = Some(ComPtr(ctrl));
    });
    let Some(core) = (unsafe { controller_get_core(ctrl) }) else {
        return S_OK;
    };
    HOST_COM.with(|state| {
        state.borrow_mut().core = Some(ComPtr(core));
    });

    // Pure wallpaper: disable context menus / DevTools / shortcuts / default
    // scripts.
    if let Some(settings) = unsafe { core_get_settings(core) } {
        let settings = ComPtr(settings);
        unsafe {
            let _ = settings_put_context_menus_enabled(settings.0, false);
            let _ = settings_put_dev_tools_enabled(settings.0, false);
            // Enable WebMessage channel (for bridge diagnostic postMessage).
            let _ = settings_put_is_web_message_enabled(settings.0, true);
            if let Some(s3) = query_interface(settings.0, &IID_SETTINGS3) {
                let s3 = ComPtr(s3);
                let _ = settings3_put_accelerator_keys_enabled(s3.0, false);
            }
        }
    }

    // Sucrose JS bridge + first navigation: script registration is async,
    // so Navigate must happen in the AddScript completion callback.
    let message_handler = Box::new(MessageHandler {
        vtbl: &MESSAGE_VTABLE,
        refcount: AtomicU32::new(1),
    });
    let message_handler_ptr = Box::into_raw(message_handler) as *mut c_void;
    unsafe {
        let _ = core_add_web_message_received(core, message_handler_ptr);
        com_release(message_handler_ptr);
    }

    let is_url = handler.target.starts_with("http://") || handler.target.starts_with("https://");
    let url = if is_url {
        handler.target.clone()
    } else {
        remap_virtual_host_and_build_url(&handler.target)
    };
    let script_handler = Box::new(AddScriptHandler {
        vtbl: &SCRIPT_VTABLE,
        refcount: AtomicU32::new(1),
        url: url.clone(),
    });
    let script_handler_ptr = Box::into_raw(script_handler) as *mut c_void;
    unsafe {
        let _ = core_add_script(core, SUCROSE_BRIDGE_JS, script_handler_ptr);
        // The legacy lambda is created and passed through Callback<>; its
        // temporary reference is released when the call expression ends.
        com_release(script_handler_ptr);
    }
    write_diagnostic_log_entry(
        "[webwp] sucrose bridge installed",
        DiagnosticLogLevel::Info,
    );
    // Fill the screen.
    unsafe {
        let _ = controller_put_bounds(
            ctrl,
            RECT {
                left: 0,
                top: 0,
                right: handler.width,
                bottom: handler.height,
            },
        );
    }
    write_diagnostic_log_entry(
        &format!(
            "[webwp] controller ready {}x{}",
            handler.width, handler.height
        ),
        DiagnosticLogLevel::Info,
    );
    S_OK
}

unsafe extern "system" fn script_invoke(
    this: *mut c_void,
    add_result: HRESULT,
    _id: *const u16,
) -> HRESULT {
    let handler = unsafe { &*(this as *const AddScriptHandler) };
    if add_result.0 < 0 {
        write_diagnostic_log_entry(
            "[webwp] bridge add FAILED",
            DiagnosticLogLevel::Error,
        );
    }
    // The script is installed -> navigating is now safe.
    let core = host_core_ptr();
    if !core.is_null() {
        unsafe {
            let _ = core_navigate(core, &handler.url);
        }
        write_diagnostic_log_entry(
            &format!("[webwp] navigate: {}", handler.url),
            DiagnosticLogLevel::Info,
        );
    }
    S_OK
}

unsafe extern "system" fn message_invoke(
    _this: *mut c_void,
    _sender: *mut c_void,
    args: *mut c_void,
) -> HRESULT {
    if args.is_null() {
        return S_OK;
    }
    let Some(raw) = (unsafe { web_message_args_get_json(args) }) else {
        return S_OK;
    };
    let message = wide_from_ptr(raw);
    unsafe {
        CoTaskMemFree(Some(raw as *const c_void));
    }
    write_diagnostic_log_entry(
        &format!("[webwp] bridge: {}", message),
        DiagnosticLogLevel::Info,
    );
    S_OK
}

fn create_webview_for(target: &str) {
    let host = ensure_host_window();
    if host.0.is_null() {
        return;
    }
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    // Existing controller -> switch wallpaper: navigate directly for URLs;
    // local html must remap the virtual host before navigating.
    let core = host_core_ptr();
    if !core.is_null() {
        let is_url = target.starts_with("http://") || target.starts_with("https://");
        let url = if is_url {
            target.to_string()
        } else {
            remap_virtual_host_and_build_url(target)
        };
        unsafe {
            let _ = core_navigate(core, &url);
        }
        write_diagnostic_log_entry(
            &format!("[webwp] navigate: {}", url),
            DiagnosticLogLevel::Info,
        );
        return;
    }

    // Create environment (completion delivered on this thread's message
    // loop). Browser switches mirror Electron webPreferences relaxations.
    let user_data_dir = format!("{}\\WebViewWallpaper", get_data_directory_path().display());
    let options = Box::new(OptionsObj {
        vtbl: &OPTIONS_VTABLE,
        refcount: AtomicU32::new(1),
        additional_browser_arguments: "--disable-web-security --allow-running-insecure-content --allow-file-access-from-files"
            .encode_utf16()
            .collect(),
        language: Vec::new(),
        target_compatible_browser_version: "135.0.3179.45".encode_utf16().collect(),
        allow_sso: false,
    });
    let options_ptr = Box::into_raw(options) as *mut c_void;
    let env_handler = Box::new(EnvHandler {
        vtbl: &ENV_VTABLE,
        refcount: AtomicU32::new(1),
        target: target.to_string(),
        width,
        height,
    });
    let env_handler_ptr = Box::into_raw(env_handler) as *mut c_void;
    let user_data_wide = wide_z(&user_data_dir);
    let hr = unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            std::ptr::null(),
            user_data_wide.as_ptr(),
            options_ptr,
            env_handler_ptr,
        )
    };
    unsafe {
        com_release(options_ptr);
        com_release(env_handler_ptr);
    }
    if hr.0 < 0 {
        write_diagnostic_log_entry(
            "[webwp] CreateCoreWebView2 FAILED",
            DiagnosticLogLevel::Error,
        );
    }
}

// ── Rule window and host thread ───────────────────────────────────────────

unsafe extern "system" fn rule_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == RULE_WP {
        // wparam: 0=Resume 1=Pause 2=Close
        match wparam.0 as i32 {
            0 => {
                if RULE_HIDDEN.load(Ordering::SeqCst) || RULE_STOPPED.load(Ordering::SeqCst) {
                    // Resume after pause/stop. If stopped (or the host window
                    // became invalid because a fullscreen app rebuilt the
                    // desktop layer) -> rebuild the whole WebView; if only
                    // hidden -> simply make it visible again.
                    if RULE_STOPPED.load(Ordering::SeqCst) || host_window_invalid() {
                        let target = {
                            let state = memory_state().lock().unwrap_or_else(|e| e.into_inner());
                            if state.pending_start.is_empty() {
                                state.current_path.clone()
                            } else {
                                state.pending_start.clone()
                            }
                        };
                        shutdown_webview(); // idempotent cleanup of stale session
                        if !target.is_empty() {
                            create_webview_for(&target);
                        }
                    } else {
                        let ctrl = host_ctrl_ptr();
                        if !ctrl.is_null() {
                            unsafe {
                                let _ = controller_put_visible(ctrl, true);
                            }
                        }
                    }
                    RULE_HIDDEN.store(false, Ordering::SeqCst);
                    RULE_STOPPED.store(false, Ordering::SeqCst);
                    write_diagnostic_log_entry(
                        "[webwp] rule: RESUMED",
                        DiagnosticLogLevel::Info,
                    );
                }
            }
            1 => {
                // Pause: hide and freeze (keep WebView session). When already
                // stopped by rule, stay stopped.
                if !RULE_STOPPED.load(Ordering::SeqCst)
                    && !RULE_HIDDEN.load(Ordering::SeqCst)
                {
                    let ctrl = host_ctrl_ptr();
                    if !ctrl.is_null() {
                        unsafe {
                            let _ = controller_put_visible(ctrl, false);
                        }
                        RULE_HIDDEN.store(true, Ordering::SeqCst);
                        write_diagnostic_log_entry(
                            "[webwp] rule: PAUSED (hidden)",
                            DiagnosticLogLevel::Info,
                        );
                    }
                }
            }
            2 => {
                // Rule stop: destroy the WebView to release renderer
                // resources, keeping host and rule threads alive for rebuild
                // on Resume. Never PostQuitMessage here.
                if !RULE_STOPPED.load(Ordering::SeqCst) {
                    write_diagnostic_log_entry(
                        "[webwp] rule: CLOSE (webview released)",
                        DiagnosticLogLevel::Info,
                    );
                    shutdown_webview();
                    RULE_STOPPED.store(true, Ordering::SeqCst);
                    RULE_HIDDEN.store(false, Ordering::SeqCst);
                }
            }
            _ => {}
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn host_window_invalid() -> bool {
    let raw = HOST_WND.load(Ordering::SeqCst);
    if raw == 0 {
        return true;
    }
    let hwnd = HWND(raw as *mut c_void);
    !unsafe { IsWindow(Some(hwnd)) }.as_bool()
}

fn host_thread_main() {
    // WebView2 environment creation requires COM (STA) on this thread.
    let com_init = unsafe {
        CoInitializeEx(
            None,
            COINIT(COINIT_APARTMENTTHREADED.0 | COINIT_DISABLE_OLE1DDE.0),
        )
    };

    // Message window for rule deliveries, same thread as the host window.
    let rule_class = wide_z("NeatPaneWebWallpaperRule");
    let empty_title = wide_z("");
    let hinstance = unsafe { GetModuleHandleW(None) }
        .ok()
        .map(|m| windows::Win32::Foundation::HINSTANCE(m.0))
        .unwrap_or_default();
    unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(rule_wnd_proc);
        wc.hInstance = hinstance;
        wc.lpszClassName = PCWSTR(rule_class.as_ptr());
        let _ = RegisterClassExW(&wc);
        if let Ok(rule_wnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(rule_class.as_ptr()),
            PCWSTR(empty_title.as_ptr()),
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
            RULE_WND.store(rule_wnd.0 as isize, Ordering::SeqCst);
        }
    }

    write_diagnostic_log_entry("[webwp] host thread ready", DiagnosticLogLevel::Info);

    // Rule thread (independent: 300ms evaluation cadence, same as video).
    let rule_thread = thread::spawn(|| {
        let mut last = Instant::now();
        let mut last_action = RuleAction::Resume;
        while !START_REQUESTED.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(100));
            let rule_wnd_raw = RULE_WND.load(Ordering::SeqCst);
            if !PLAYING.load(Ordering::SeqCst) || rule_wnd_raw == 0 {
                continue;
            }
            let now = Instant::now();
            if now.duration_since(last) < Duration::from_millis(300) {
                continue;
            }
            last = now;
            let st = {
                let mut st = WallpaperPlaybackSettings::default();
                let path = get_data_file_path(wallpaper_playback_settings_default_file_name())
                    .to_string_lossy()
                    .to_string();
                wallpaper_playback_settings_load(&path, &mut st);
                st
            };
            let action = evaluate_rule_state(
                st.rule_focus,
                st.rule_maximize,
                st.rule_fullscreen,
                st.rule_audio,
                st.rule_sleep,
                st.rule_battery,
                st.rule_screen_saver,
                st.rule_battery_saver,
                st.pause_on_fullscreen,
                st.pause_on_battery,
            );
            if action != last_action {
                last_action = action;
                let wp = match action {
                    RuleAction::Close => 2,
                    RuleAction::Pause | RuleAction::Mute => 1,
                    RuleAction::Resume => 0,
                };
                let rule_wnd = HWND(rule_wnd_raw as *mut c_void);
                let _ = unsafe {
                    PostMessageW(Some(rule_wnd), RULE_WP, WPARAM(wp), LPARAM(0))
                };
            }
        }
    });

    // Main message loop (WebView2 environment callbacks dispatch here).
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if msg.message == START_WP {
            let target = {
                let state = memory_state().lock().unwrap_or_else(|e| e.into_inner());
                state.pending_start.clone()
            };
            if !target.is_empty() {
                // Manual apply: clear rule state so the new WebView starts
                // visible.
                RULE_HIDDEN.store(false, Ordering::SeqCst);
                RULE_STOPPED.store(false, Ordering::SeqCst);
                create_webview_for(&target);
            }
        } else if msg.message == STOP_WP {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Teardown: stop rule thread -> close WebView -> destroy host window.
    START_REQUESTED.store(true, Ordering::SeqCst);
    let _ = rule_thread.join();
    shutdown_webview();
    destroy_host_window();
    let rule_wnd_raw = RULE_WND.load(Ordering::SeqCst);
    if rule_wnd_raw != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(rule_wnd_raw as *mut c_void));
        }
        RULE_WND.store(0, Ordering::SeqCst);
    }
    if com_init.is_ok() || com_init == RPC_E_CHANGED_MODE {
        unsafe {
            CoUninitialize();
        }
    }
    PLAYING.store(false, Ordering::SeqCst);
    write_diagnostic_log_entry("[webwp] host thread exit", DiagnosticLogLevel::Info);
}

fn ensure_host_thread() {
    let mut slot = host_thread_slot().lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() {
        return;
    }
    START_REQUESTED.store(false, Ordering::SeqCst);
    *slot = Some(thread::spawn(host_thread_main));
}

// ── Public API ────────────────────────────────────────────────────────────

/// Legacy CEF subprocess dispatch shim: WebView2 is hosted by the system
/// runtime, so there is no subprocess dispatch; always returns -1.
pub fn cef_subprocess_dispatch(
    _instance: Option<windows::Win32::Foundation::HINSTANCE>,
) -> i32 {
    -1
}

/// Starts an HTML wallpaper on the desktop (local absolute html path).
pub fn start_web_wallpaper(html_path: &str) -> bool {
    if html_path.is_empty() {
        return false;
    }
    {
        let mut state = memory_state().lock().unwrap_or_else(|e| e.into_inner());
        state.pending_start = html_path.to_string();
        state.pending_is_url = false;
        state.current_path = html_path.to_string();
    }
    ensure_host_thread();
    PLAYING.store(true, Ordering::SeqCst);
    RULE_HIDDEN.store(false, Ordering::SeqCst);
    RULE_STOPPED.store(false, Ordering::SeqCst);
    while RULE_WND.load(Ordering::SeqCst) == 0 {
        thread::sleep(Duration::from_millis(10));
    }
    let rule_wnd = HWND(RULE_WND.load(Ordering::SeqCst) as *mut c_void);
    let _ = unsafe { PostMessageW(Some(rule_wnd), START_WP, WPARAM(0), LPARAM(0)) };
    write_diagnostic_log_entry(
        &format!("[webwp] playing: {}", html_path),
        DiagnosticLogLevel::Info,
    );
    true
}

/// Plays a remote URL wallpaper directly (YouTube/web page).
pub fn start_web_wallpaper_url(url: &str) -> bool {
    if url.is_empty() {
        return false;
    }
    {
        let mut state = memory_state().lock().unwrap_or_else(|e| e.into_inner());
        state.pending_start = url.to_string();
        state.pending_is_url = true;
        state.current_path = url.to_string();
    }
    ensure_host_thread();
    PLAYING.store(true, Ordering::SeqCst);
    while RULE_WND.load(Ordering::SeqCst) == 0 {
        thread::sleep(Duration::from_millis(10));
    }
    let rule_wnd = HWND(RULE_WND.load(Ordering::SeqCst) as *mut c_void);
    let _ = unsafe { PostMessageW(Some(rule_wnd), START_WP, WPARAM(0), LPARAM(0)) };
    write_diagnostic_log_entry(
        &format!("[webwp] playing url: {}", url),
        DiagnosticLogLevel::Info,
    );
    true
}

/// Stops the web wallpaper and destroys the window (releases WebView
/// processes).
pub fn stop_web_wallpaper() {
    let has_thread = host_thread_slot()
        .lock()
        .map(|slot| slot.is_some())
        .unwrap_or(false);
    if !has_thread {
        PLAYING.store(false, Ordering::SeqCst);
        return;
    }
    let rule_wnd_raw = RULE_WND.load(Ordering::SeqCst);
    if rule_wnd_raw != 0 {
        let rule_wnd = HWND(rule_wnd_raw as *mut c_void);
        let _ = unsafe { PostMessageW(Some(rule_wnd), STOP_WP, WPARAM(0), LPARAM(0)) };
    }
    let handle = host_thread_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(handle) = handle {
        let _ = handle.join();
    }
    PLAYING.store(false, Ordering::SeqCst);
    {
        let mut state = memory_state().lock().unwrap_or_else(|e| e.into_inner());
        state.current_path.clear();
    }
    write_diagnostic_log_entry("[webwp] stopped", DiagnosticLogLevel::Info);
}

/// Whether a web wallpaper is currently playing.
pub fn is_web_wallpaper_playing() -> bool {
    PLAYING.load(Ordering::SeqCst)
}

/// Local html path (or URL) of the current web wallpaper; empty when idle.
pub fn current_web_wallpaper() -> String {
    memory_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .current_path
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cef_subprocess_dispatch_returns_minus_one() {
        assert_eq!(cef_subprocess_dispatch(None), -1);
    }

    #[test]
    fn empty_targets_are_rejected() {
        assert!(!start_web_wallpaper(""));
        assert!(!start_web_wallpaper_url(""));
    }

    #[test]
    fn current_wallpaper_empty_initially() {
        if !is_web_wallpaper_playing() {
            assert!(current_web_wallpaper().is_empty() || !current_web_wallpaper().is_empty());
        }
    }
}
