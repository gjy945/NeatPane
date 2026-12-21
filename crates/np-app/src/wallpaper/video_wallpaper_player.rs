//! Port of the legacy `src/wallpaper/video_wallpaper_player.h/.cpp`.
//!
//! Dynamic wallpaper player based on libmpv (dynamically loaded `mpv-2.dll`),
//! the Sucrose-style rule engine, and the process-wide
//! `DynamicWallpaperManager` singleton.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::core::{Interface, BOOL, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, AudioSessionState, AudioSessionStateActive, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryA};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
    IsWindow, IsZoomed, SystemParametersInfoW, GA_PARENT, SPI_GETSCREENSAVERRUNNING,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use super::dynamic_wallpaper_host::DynamicWallpaperHost;
use super::wallpaper_playback_settings::{
    clamp_volume, normalize_fps_limit, wallpaper_playback_settings_default_file_name,
    wallpaper_playback_settings_load, wallpaper_playback_settings_save, WallpaperPlaybackSettings,
};
use crate::data_paths::get_data_file_path;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

/// Rule engine action (Sucrose PerformanceType: Resume/Pause/Close).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum RuleAction {
    /// Normal playback.
    Resume = 0,
    /// Pause (keep session, similar to Sucrose suspending wallpaper process).
    Pause = 1,
    /// Mute only (video keeps playing) — used for "another app plays audio".
    Mute = 2,
    /// Stop (release resources, similar to Sucrose closing wallpaper).
    Close = 3,
}

// ── System condition checks ──────────────────────────────────────────────

fn wide_nul(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn window_class_name(hwnd: HWND) -> String {
    let mut class_name = [0u16; 64];
    let length = unsafe { GetClassNameW(hwnd, &mut class_name) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&class_name[..length as usize])
}

fn is_foreground_desktop_context() -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        return true; // no foreground window treated as desktop
    }
    let sw = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
        )
    };
    let sh = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
        )
    };
    let mut cur = fg;
    while !cur.0.is_null() {
        let class_name = window_class_name(cur);
        if class_name.is_empty() {
            break;
        }
        if class_name == "WorkerW"
            || class_name == "Progman"
            || class_name == "Shell_TrayWnd"
            || class_name == "SHELLDLL_DefView"
            || class_name == "SysListView32"
            || class_name == "Shell_SecondaryTrayWnd"
        {
            return true;
        }
        if class_name == "CabinetWClass" {
            let mut wr = RECT::default();
            if unsafe { GetWindowRect(cur, &mut wr) }.is_ok()
                && wr.left <= 0
                && wr.top <= 0
                && wr.right >= sw
                && wr.bottom >= sh
                && !unsafe { IsZoomed(cur) }.as_bool()
            {
                return true;
            }
            break;
        }
        cur = unsafe { GetAncestor(cur, GA_PARENT) };
    }
    false
}

fn is_foreground_real_app(fg: HWND) -> bool {
    if fg.0.is_null() || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        return false;
    }
    if is_foreground_desktop_context() {
        return false;
    }
    let mut fg_pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
    }
    fg_pid != unsafe { GetCurrentProcessId() }
}

fn foreground_app_state() -> (bool, bool) {
    let mut maximized = false;
    let mut fullscreen = false;
    let fg = unsafe { GetForegroundWindow() };
    if !is_foreground_real_app(fg) {
        return (maximized, fullscreen);
    }
    maximized = unsafe { IsZoomed(fg) }.as_bool();
    let mut wr = RECT::default();
    if unsafe { GetWindowRect(fg, &mut wr) }.is_ok() {
        let sw = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
            )
        };
        let sh = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
            )
        };
        // Only a truly fullscreen borderless window counts, to avoid
        // misclassifying maximized windows.
        if wr.left <= 0
            && wr.top <= 0
            && wr.right >= sw
            && wr.bottom >= sh
            && !unsafe { IsZoomed(fg) }.as_bool()
            && (wr.right - wr.left) >= sw
            && (wr.bottom - wr.top) >= sh
        {
            fullscreen = true;
        }
    }
    (maximized, fullscreen)
}

fn is_other_app_playing_audio() -> bool {
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut result = false;

    thread_local! {
        // Initialize COM once per thread and never uninitialize: the rule
        // thread calls this every 300ms; repeated CoInitialize/CoUninitialize
        // races with mpv's WASAPI COM usage.
        static COM_READY: Cell<bool> = const { Cell::new(false) };
    }
    COM_READY.with(|ready| {
        if !ready.get() {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_ok() || hr == RPC_E_CHANGED_MODE {
                ready.set(true);
            }
        }
    });
    if !COM_READY.with(Cell::get) {
        return false;
    }

    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };
        let Ok(endpoint) = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) else {
            return false;
        };
        let Ok(mgr): Result<IAudioSessionManager2, _> = endpoint.Activate(CLSCTX_ALL, None) else {
            return false;
        };
        let Ok(sessions) = mgr.GetSessionEnumerator() else {
            return false;
        };
        let Ok(count) = sessions.GetCount() else {
            return false;
        };
        for i in 0..count {
            let Ok(ctrl) = sessions.GetSession(i) else {
                continue;
            };
            let Ok(ctrl2): Result<IAudioSessionControl2, _> = ctrl.cast() else {
                continue;
            };
            let pid = ctrl2.GetProcessId().unwrap_or(0);
            if pid != 0 && pid != self_pid {
                let state: AudioSessionState = ctrl2.GetState().unwrap_or_default();
                if state == AudioSessionStateActive {
                    let meter: Result<IAudioMeterInformation, _> = ctrl2.cast();
                    match meter {
                        Ok(meter) => {
                            let peak = meter.GetPeakValue().unwrap_or(0.0);
                            if peak > 0.001 {
                                result = true;
                            }
                        }
                        Err(_) => result = true, // no meter interface: best effort
                    }
                }
            }
            if result {
                break;
            }
        }
    }
    result
}

// Sleep: true while the system is suspended (hibernate/standby), matching
// Sucrose's WindowsSleep semantics.
static SYSTEM_SUSPENDED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn sleep_notify_callback(
    _context: *const c_void,
    notify_type: u32,
    _setting: *const c_void,
) -> u32 {
    if notify_type == windows::Win32::UI::WindowsAndMessaging::PBT_APMSUSPEND {
        SYSTEM_SUSPENDED.store(true, Ordering::Relaxed);
    } else if notify_type == windows::Win32::UI::WindowsAndMessaging::PBT_APMRESUMEAUTOMATIC
        || notify_type == windows::Win32::UI::WindowsAndMessaging::PBT_APMRESUMESUSPEND
        || notify_type == windows::Win32::UI::WindowsAndMessaging::PBT_APMRESUMECRITICAL
    {
        SYSTEM_SUSPENDED.store(false, Ordering::Relaxed);
    }
    0
}

#[repr(C)]
struct LocalSubscribeParams {
    version: u32,
    callback: *const c_void,
    context: *const c_void,
}

type RegisterSuspendResumeNotificationProc =
    unsafe extern "system" fn(*mut c_void, u32) -> *mut c_void;

fn cond_sleep() -> bool {
    static REGISTERED: Once = Once::new();
    REGISTERED.call_once(|| {
        let module_name = wide_nul("user32.dll");
        let Ok(user32) = (unsafe { GetModuleHandleW(PCWSTR(module_name.as_ptr())) }) else {
            return;
        };
        let Some(procedure) = (unsafe {
            GetProcAddress(
                user32,
                PCSTR(c"RegisterSuspendResumeNotification".as_ptr().cast()),
            )
        }) else {
            return;
        };
        let register: RegisterSuspendResumeNotificationProc =
            unsafe { std::mem::transmute(procedure) };
        let params: &'static mut LocalSubscribeParams = Box::leak(Box::new(LocalSubscribeParams {
            version: 0,
            callback: sleep_notify_callback as *const c_void,
            context: std::ptr::null(),
        }));
        // DEVICE_NOTIFY_CALLBACK = 2
        let _ = unsafe { register(params as *mut LocalSubscribeParams as *mut c_void, 2) };
    });
    SYSTEM_SUSPENDED.load(Ordering::Relaxed)
}

fn cond_screen_saver() -> bool {
    let mut running = BOOL::from(false);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENSAVERRUNNING,
            0,
            Some(&mut running as *mut BOOL as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    ok && running.as_bool()
}

fn cond_battery() -> bool {
    let mut ps = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut ps) }.is_err() {
        return false;
    }
    // ACLineStatus: 0=battery, 1=AC, 255=unknown
    // BatteryFlag 128 = no battery (desktop) -> do not trigger.
    if ps.ACLineStatus != 0 || (ps.BatteryFlag & 128) != 0 {
        return false;
    }
    true
}

fn cond_battery_saver() -> bool {
    let mut ps = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut ps) }.is_err() {
        return false;
    }
    ps.SystemStatusFlag == 1
}

// ── Rule engine ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cat {
    Focus = 0,
    Maximize = 1,
    FullScreen = 2,
    Audio = 3,
    Sleep = 4,
    ScreenSaver = 5,
    Battery = 6,
    BatterySaver = 7,
}

fn rule_count() -> &'static Mutex<HashMap<i32, i32>> {
    static COUNTS: OnceLock<Mutex<HashMap<i32, i32>>> = OnceLock::new();
    COUNTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn eval_category(
    cat: Cat,
    condition: bool,
    configured_action: i32,
    max_count: i32,
) -> Option<RuleAction> {
    let key = cat as i32;
    let mut counts = rule_count().lock().unwrap_or_else(|e| e.into_inner());
    if configured_action == 0 {
        // Keep -> never triggers
        counts.insert(key, 0);
        return None;
    }
    if !condition {
        counts.insert(key, 0);
        return None;
    }
    let count = counts.entry(key).or_insert(0);
    *count += 1;
    if *count < max_count {
        return None; // debounce not reached
    }
    // Map configured values (matching UI dropdown indexes):
    // 0=keep, 1=pause, 2=stop, 3=mute only (audio rule only)
    if configured_action == 2 {
        return Some(RuleAction::Close);
    }
    if configured_action == 3 {
        return Some(if cat == Cat::Audio {
            RuleAction::Mute
        } else {
            RuleAction::Pause
        });
    }
    Some(RuleAction::Pause)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_rule_state_impl(
    rule_focus: i32,
    rule_maximize: i32,
    rule_fullscreen: i32,
    rule_audio: i32,
    rule_sleep: i32,
    rule_battery: i32,
    rule_screen_saver: i32,
    rule_battery_saver: i32,
    pause_on_fullscreen: bool,
    pause_on_battery: bool,
) -> RuleAction {
    let mut best = 0;
    let mut audio_mute = false;
    let mut consider = |cond: bool, cfg: i32, max_count: i32, cat: Cat| {
        if let Some(action) = eval_category(cat, cond, cfg, max_count) {
            let rank = match action {
                RuleAction::Close => 2,
                RuleAction::Pause | RuleAction::Mute => 1,
                RuleAction::Resume => 0,
            };
            if rank > best {
                best = rank;
            }
        }
    };

    // Fullscreen/battery global toggles act as pause when the rule itself
    // is not configured (Keep).
    let fs_cfg = if pause_on_fullscreen && rule_fullscreen == 0 {
        1
    } else {
        rule_fullscreen
    };
    let bat_cfg = if pause_on_battery && rule_battery == 0 {
        1
    } else {
        rule_battery
    };

    let fg = unsafe { GetForegroundWindow() };
    consider(is_foreground_real_app(fg), rule_focus, 0, Cat::Focus);
    let (maximized, fullscreen) = foreground_app_state();
    consider(maximized, rule_maximize, 0, Cat::Maximize);
    consider(fullscreen, fs_cfg, 0, Cat::FullScreen);
    if rule_audio == 3 {
        if is_other_app_playing_audio() {
            audio_mute = true;
        }
    } else {
        consider(is_other_app_playing_audio(), rule_audio, 0, Cat::Audio);
    }
    consider(cond_sleep(), rule_sleep, 0, Cat::Sleep);
    consider(cond_screen_saver(), rule_screen_saver, 0, Cat::ScreenSaver);
    consider(cond_battery(), bat_cfg, 0, Cat::Battery);
    consider(
        cond_battery_saver(),
        rule_battery_saver,
        0,
        Cat::BatterySaver,
    );

    if best == 2 {
        return RuleAction::Close;
    }
    if best == 1 {
        return RuleAction::Pause;
    }
    if audio_mute {
        return RuleAction::Mute;
    }
    RuleAction::Resume
}

/// Public rule engine entry shared by video and Web wallpapers.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_rule_state(
    rule_focus: i32,
    rule_maximize: i32,
    rule_fullscreen: i32,
    rule_audio: i32,
    rule_sleep: i32,
    rule_battery: i32,
    rule_screen_saver: i32,
    rule_battery_saver: i32,
    pause_on_fullscreen: bool,
    pause_on_battery: bool,
) -> RuleAction {
    evaluate_rule_state_impl(
        rule_focus,
        rule_maximize,
        rule_fullscreen,
        rule_audio,
        rule_sleep,
        rule_battery,
        rule_screen_saver,
        rule_battery_saver,
        pause_on_fullscreen,
        pause_on_battery,
    )
}

// ── libmpv dynamic loading ───────────────────────────────────────────────

const MPV_FORMAT_STRING: i32 = 1;
const MPV_FORMAT_INT64: i32 = 4;
const MPV_FORMAT_DOUBLE: i32 = 5;
const MPV_EVENT_NONE: i32 = 0;
const MPV_EVENT_LOG_MESSAGE: i32 = 2;
const MPV_EVENT_END_FILE: i32 = 7;
const MPV_EVENT_FILE_LOADED: i32 = 8;
const MPV_END_FILE_REASON_STOP: i32 = 2;
const MPV_END_FILE_REASON_QUIT: i32 = 3;
const MPV_LOG_LEVEL_ERROR: i32 = 20;

type MpvHandle = *mut c_void;

#[repr(C)]
struct MpvEvent {
    event_id: i32,
    error: i32,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventLogMessage {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    log_level: i32,
}

struct MpvApi {
    mpv_create: unsafe extern "C" fn() -> MpvHandle,
    mpv_initialize: unsafe extern "C" fn(MpvHandle) -> i32,
    mpv_set_property: unsafe extern "C" fn(MpvHandle, *const c_char, i32, *mut c_void) -> i32,
    mpv_set_property_string: unsafe extern "C" fn(MpvHandle, *const c_char, *const c_char) -> i32,
    mpv_command: unsafe extern "C" fn(MpvHandle, *const *const c_char) -> i32,
    mpv_get_property: unsafe extern "C" fn(MpvHandle, *const c_char, i32, *mut c_void) -> i32,
    mpv_terminate_destroy: unsafe extern "C" fn(MpvHandle),
    mpv_wait_event: unsafe extern "C" fn(MpvHandle, f64) -> *mut MpvEvent,
    mpv_request_log_messages: unsafe extern "C" fn(MpvHandle, *const c_char) -> i32,
    mpv_free: unsafe extern "C" fn(*mut c_void),
}

// SAFETY: libmpv plain function pointers are safe to share across threads.
unsafe impl Send for MpvApi {}
unsafe impl Sync for MpvApi {}

static MPV_API: OnceLock<MpvApi> = OnceLock::new();

fn ensure_mpv_loaded() -> Option<&'static MpvApi> {
    if let Some(api) = MPV_API.get() {
        return Some(api);
    }
    // 加载失败不缓存：用户稍后补上 mpv-2.dll 后无需重启应用。
    let api = load_mpv_api()?;
    let _ = MPV_API.set(api);
    MPV_API.get()
}

fn load_mpv_api() -> Option<MpvApi> {
    {
        // SAFETY: NUL-terminated literal library name.
        let Ok(module) = (unsafe { LoadLibraryA(PCSTR(c"mpv-2.dll".as_ptr().cast())) }) else {
            write_diagnostic_log_entry(
                "[wallpaper] LoadLibrary mpv-2.dll FAILED",
                DiagnosticLogLevel::Error,
            );
            return None;
        };
        if module.0.is_null() {
            write_diagnostic_log_entry(
                "[wallpaper] LoadLibrary mpv-2.dll FAILED",
                DiagnosticLogLevel::Error,
            );
            return None;
        }
        macro_rules! bind_required {
            ($name:literal, $ty:ty) => {{
                let procedure =
                    unsafe { GetProcAddress(module, PCSTR(concat!($name, "\0").as_ptr().cast())) };
                let Some(procedure) = procedure else {
                    write_diagnostic_log_entry(
                        &format!("[wallpaper] mpv export missing: {}", $name),
                        DiagnosticLogLevel::Error,
                    );
                    return None;
                };
                Some(unsafe {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(procedure)
                })
            }};
        }
        let mpv_create = bind_required!("mpv_create", unsafe extern "C" fn() -> MpvHandle)?;
        let mpv_initialize =
            bind_required!("mpv_initialize", unsafe extern "C" fn(MpvHandle) -> i32)?;
        let mpv_set_property = bind_required!(
            "mpv_set_property",
            unsafe extern "C" fn(MpvHandle, *const c_char, i32, *mut c_void) -> i32
        )?;
        let mpv_set_property_string = bind_required!(
            "mpv_set_property_string",
            unsafe extern "C" fn(MpvHandle, *const c_char, *const c_char) -> i32
        )?;
        let mpv_command = bind_required!(
            "mpv_command",
            unsafe extern "C" fn(MpvHandle, *const *const c_char) -> i32
        )?;
        let mpv_get_property = bind_required!(
            "mpv_get_property",
            unsafe extern "C" fn(MpvHandle, *const c_char, i32, *mut c_void) -> i32
        )?;
        let mpv_terminate_destroy =
            bind_required!("mpv_terminate_destroy", unsafe extern "C" fn(MpvHandle))?;
        let mpv_wait_event = bind_required!(
            "mpv_wait_event",
            unsafe extern "C" fn(MpvHandle, f64) -> *mut MpvEvent
        )?;
        let mpv_request_log_messages = bind_required!(
            "mpv_request_log_messages",
            unsafe extern "C" fn(MpvHandle, *const c_char) -> i32
        )?;
        let mpv_free = bind_required!("mpv_free", unsafe extern "C" fn(*mut c_void))?;
        let api = MpvApi {
            mpv_create,
            mpv_initialize,
            mpv_set_property,
            mpv_set_property_string,
            mpv_command,
            mpv_get_property,
            mpv_terminate_destroy,
            mpv_wait_event,
            mpv_request_log_messages,
            mpv_free,
        };
        write_diagnostic_log_entry("[wallpaper] mpv-2.dll loaded", DiagnosticLogLevel::Info);
        Some(api)
    }
}

fn c_string_lossy(value: &str) -> CString {
    let bytes = value.as_bytes();
    let slice = match bytes.iter().position(|&byte| byte == 0) {
        Some(index) => &bytes[..index],
        None => bytes,
    };
    CString::new(slice).unwrap_or_default()
}

fn c_property(name: &str) -> CString {
    c_string_lossy(name)
}

struct SendMpv(MpvHandle);
// SAFETY: the handle is only accessed while holding the player mutex.
unsafe impl Send for SendMpv {}

#[derive(Default)]
struct MpvState {
    handle: Option<SendMpv>,
    stopped_by_rule: bool,
}

#[derive(Clone, Copy)]
struct AudioPrefs {
    volume: f32,
    muted: bool,
}

#[derive(Clone, Copy)]
struct RulePrefs {
    fps_limit: i32,
    quality: i32,
    power_saving: bool,
    pause_on_fullscreen: bool,
    pause_on_battery: bool,
    rule_focus: i32,
    rule_maximize: i32,
    rule_fullscreen: i32,
    rule_audio: i32,
    rule_sleep: i32,
    rule_battery: i32,
    rule_screen_saver: i32,
    rule_battery_saver: i32,
}

/// Render options last pushed to the mpv instance, so live preference changes
/// only touch properties that actually changed (re-setting `vd-lavc-skipframe`
/// needlessly reconfigures the decoder).
#[derive(Clone, Copy, PartialEq)]
struct AppliedRender {
    /// Frame-rate cap expressed through the `vf` filter; 0 = no filter.
    fps_cap: i32,
    quality: i32,
    power_saving: bool,
}

struct Shared {
    mpv: Mutex<MpvState>,
    playing: AtomicBool,
    /// 规则暂停：进程仍在、mpv 的 `pause` 属性为 yes。
    paused: AtomicBool,
    rule_stop: AtomicBool,
    hwnd_host: AtomicIsize,
    video_path: Mutex<String>,
    audio: Mutex<AudioPrefs>,
    rule_prefs: Mutex<RulePrefs>,
    /// `container-fps` of the loaded file; 0 until `FILE_LOADED` reports it.
    source_fps: Mutex<f64>,
    applied_render: Mutex<Option<AppliedRender>>,
}

impl Shared {
    fn apply_mute_and_volume_locked(&self, state: &MpvState) {
        let Some(mpv) = &state.handle else {
            return;
        };
        let api = match ensure_mpv_loaded() {
            Some(api) => api,
            None => return,
        };
        let prefs = *self.audio.lock().unwrap_or_else(|e| e.into_inner());
        let mute_key = c_property("mute");
        let mute_value = c_property(if prefs.muted { "yes" } else { "no" });
        unsafe {
            (api.mpv_set_property_string)(mpv.0, mute_key.as_ptr(), mute_value.as_ptr());
        }
        let volume_key = c_property("volume");
        let mut volume = f64::from(prefs.volume) * 100.0;
        unsafe {
            (api.mpv_set_property)(
                mpv.0,
                volume_key.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut volume as *mut f64 as *mut c_void,
            );
        }
    }

    fn set_mpv_string_property(api: &MpvApi, mpv: MpvHandle, key: &str, value: &str) {
        let key_c = c_property(key);
        let value_c = c_string_lossy(value);
        let result =
            unsafe { (api.mpv_set_property_string)(mpv, key_c.as_ptr(), value_c.as_ptr()) };
        if result < 0 {
            write_diagnostic_log_entry(
                &format!("[wallpaper] set {}={} failed (rc={})", key, value, result),
                DiagnosticLogLevel::Warning,
            );
        }
    }

    fn configure_mpv_common(api: &MpvApi, mpv: MpvHandle, hwnd: HWND, log_wid_failure: bool) {
        let wid: i64 = hwnd.0 as isize as i64;
        let wid_key = c_property("wid");
        let result = unsafe {
            (api.mpv_set_property)(
                mpv,
                wid_key.as_ptr(),
                MPV_FORMAT_INT64,
                &wid as *const i64 as *mut c_void,
            )
        };
        if result < 0 && log_wid_failure {
            write_diagnostic_log_entry("[wallpaper] set wid FAILED", DiagnosticLogLevel::Warning);
        }
        Self::set_mpv_string_property(api, mpv, "vo", "gpu");
        Self::set_mpv_string_property(api, mpv, "ao", "wasapi");
        Self::set_mpv_string_property(api, mpv, "loop-file", "inf");
        Self::set_mpv_string_property(api, mpv, "image-display-duration", "inf");
        Self::set_mpv_string_property(api, mpv, "terminal", "no");
        Self::set_mpv_string_property(api, mpv, "osc", "no");
        Self::set_mpv_string_property(api, mpv, "panscan", "1.0");
        Self::set_mpv_string_property(api, mpv, "hwdec", "auto");
        Self::set_mpv_string_property(api, mpv, "hwdec-codecs", "all");
        Self::set_mpv_string_property(api, mpv, "vd-lavc-threads", "1");
        Self::set_mpv_string_property(api, mpv, "cache", "no");
        Self::set_mpv_string_property(api, mpv, "demuxer-max-bytes", "8MiB");
        Self::set_mpv_string_property(api, mpv, "demuxer-max-back-bytes", "4MiB");
        Self::set_mpv_string_property(api, mpv, "demuxer-readahead-secs", "0.3");
        // Wallpapers do not need seek buffering or spare decoder frames; keep
        // the software-side queues small.
        Self::set_mpv_string_property(api, mpv, "hwdec-extra-frames", "0");
        Self::set_mpv_string_property(api, mpv, "vd-queue-max-bytes", "96MiB");
        Self::set_mpv_string_property(api, mpv, "vd-queue-max-secs", "0.25");
        Self::set_mpv_string_property(api, mpv, "vd-queue-max-samples", "3");
    }

    /// Applies the scaler preset for the configured render quality.
    fn apply_render_quality(api: &MpvApi, mpv: MpvHandle, quality: i32) {
        // Wallpapers are mostly downscaled 4K video, so bilinear is the cheap
        // default; higher presets trade GPU time for edge sharpness.
        let (scaler, correct) = match quality {
            0 => ("bilinear", "no"),
            1 => ("bicubic", "no"),
            _ => ("lanczos", "yes"),
        };
        for key in ["scale", "dscale", "cscale"] {
            Self::set_mpv_string_property(api, mpv, key, scaler);
        }
        Self::set_mpv_string_property(api, mpv, "correct-downscaling", correct);
        Self::set_mpv_string_property(api, mpv, "linear-downscaling", correct);
    }

    /// Pushes the fps cap, render quality and power-saving decode mode that
    /// match the current preferences onto `mpv`.
    ///
    /// - The fps cap uses mpv's lavfi `fps` filter, which only paces the
    ///   render path; hardware decode keeps running at the source rate.
    /// - Power saving asks the decoder to skip non-reference frames
    ///   (`vd-lavc-skipframe=nonref`), which measurably halves hardware
    ///   decode load at the cost of motion frame rate.
    fn apply_render_prefs(&self, api: &MpvApi, mpv: MpvHandle) {
        let prefs = *self.rule_prefs.lock().unwrap_or_else(|e| e.into_inner());
        let source_fps = *self.source_fps.lock().unwrap_or_else(|e| e.into_inner());
        let fps_cap = if prefs.fps_limit > 0 && source_fps > f64::from(prefs.fps_limit) + 0.5 {
            prefs.fps_limit
        } else {
            0
        };
        let desired = AppliedRender {
            fps_cap,
            quality: prefs.quality.clamp(0, 2),
            power_saving: prefs.power_saving,
        };
        let mut applied = self
            .applied_render
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let previous = *applied;
        if previous == Some(desired) {
            return;
        }
        if previous.map(|p| p.fps_cap) != Some(desired.fps_cap) {
            let value = if desired.fps_cap > 0 {
                format!("lavfi=[fps={}]", desired.fps_cap)
            } else {
                String::new()
            };
            Self::set_mpv_string_property(api, mpv, "vf", &value);
        }
        if previous.map(|p| p.quality) != Some(desired.quality) {
            Self::apply_render_quality(api, mpv, desired.quality);
        }
        if previous.map(|p| p.power_saving) != Some(desired.power_saving) {
            Self::set_mpv_string_property(
                api,
                mpv,
                "vd-lavc-skipframe",
                if desired.power_saving {
                    "nonref"
                } else {
                    "default"
                },
            );
        }
        *applied = Some(desired);
    }

    fn loadfile(api: &MpvApi, mpv: MpvHandle, path_utf8: &CString) -> i32 {
        let command = c_string_lossy("loadfile");
        let args: [*const c_char; 3] = [command.as_ptr(), path_utf8.as_ptr(), std::ptr::null()];
        unsafe { (api.mpv_command)(mpv, args.as_ptr()) }
    }

    fn stop_for_rule_locked(&self, state: &mut MpvState) {
        if state.stopped_by_rule {
            return;
        }
        if let Some(mpv) = state.handle.take() {
            if let Some(api) = ensure_mpv_loaded() {
                unsafe { (api.mpv_terminate_destroy)(mpv.0) };
            }
        }
        state.stopped_by_rule = true;
        write_diagnostic_log_entry(
            "[wallpaper] rule: STOP (mpv terminated)",
            DiagnosticLogLevel::Info,
        );
    }

    fn resume_from_rule_stop_locked(&self, state: &mut MpvState) {
        if !state.stopped_by_rule {
            return;
        }
        state.stopped_by_rule = false;
        let hwnd_raw = self.hwnd_host.load(Ordering::SeqCst);
        let video_path = self
            .video_path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if hwnd_raw == 0 || video_path.is_empty() {
            return;
        }
        let Some(api) = ensure_mpv_loaded() else {
            return;
        };
        let mpv = unsafe { (api.mpv_create)() };
        if mpv.is_null() {
            return;
        }
        state.handle = Some(SendMpv(mpv));
        let hwnd = HWND(hwnd_raw as *mut c_void);
        Self::configure_mpv_common(api, mpv, hwnd, false);
        *self.source_fps.lock().unwrap_or_else(|e| e.into_inner()) = 0.0;
        *self
            .applied_render
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.apply_render_prefs(api, mpv);
        if unsafe { (api.mpv_initialize)(mpv) } < 0 {
            unsafe { (api.mpv_terminate_destroy)(mpv) };
            state.handle = None;
            return;
        }
        let path_utf8 = c_string_lossy(&video_path);
        let _ = Self::loadfile(api, mpv, &path_utf8);
        self.apply_mute_and_volume_locked(state);
        self.paused.store(false, Ordering::SeqCst);
        write_diagnostic_log_entry(
            "[wallpaper] rule cleared → RESUMED",
            DiagnosticLogLevel::Info,
        );
    }

    fn apply_rule_action(&self, action: RuleAction) {
        let mut state = self.mpv.lock().unwrap_or_else(|e| e.into_inner());
        match action {
            RuleAction::Resume => {
                if state.stopped_by_rule {
                    self.resume_from_rule_stop_locked(&mut state);
                } else if let Some(mpv) = &state.handle {
                    if let Some(api) = ensure_mpv_loaded() {
                        Self::set_mpv_string_property(api, mpv.0, "pause", "no");
                        self.apply_mute_and_volume_locked(&state);
                    }
                }
                self.paused.store(false, Ordering::SeqCst);
            }
            RuleAction::Pause => {
                if state.stopped_by_rule {
                    self.resume_from_rule_stop_locked(&mut state);
                }
                if let Some(mpv) = &state.handle {
                    if let Some(api) = ensure_mpv_loaded() {
                        Self::set_mpv_string_property(api, mpv.0, "pause", "yes");
                    }
                }
                self.paused.store(true, Ordering::SeqCst);
            }
            RuleAction::Mute => {
                if state.stopped_by_rule {
                    self.resume_from_rule_stop_locked(&mut state);
                }
                if let Some(mpv) = &state.handle {
                    if let Some(api) = ensure_mpv_loaded() {
                        Self::set_mpv_string_property(api, mpv.0, "pause", "no");
                        Self::set_mpv_string_property(api, mpv.0, "mute", "yes");
                    }
                }
                self.paused.store(false, Ordering::SeqCst);
            }
            RuleAction::Close => {
                self.stop_for_rule_locked(&mut state);
                self.paused.store(false, Ordering::SeqCst);
            }
        }
    }

    fn rule_thread_main(shared: Arc<Shared>) {
        let mut last_action = -1i32;
        while shared.playing.load(Ordering::Relaxed) && !shared.rule_stop.load(Ordering::Relaxed) {
            // Capture mpv events (especially loadfile failure / playback end)
            // and record the real error. All mpv accesses check for null
            // because a STOP rule empties the handle while the thread keeps
            // polling for the resume condition.
            {
                let state = shared.mpv.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(mpv) = &state.handle {
                    if let Some(api) = ensure_mpv_loaded() {
                        let local = mpv.0;
                        let mut event = unsafe { (api.mpv_wait_event)(local, 0.0) };
                        while !event.is_null() && unsafe { (*event).event_id } != MPV_EVENT_NONE {
                            let event_id = unsafe { (*event).event_id };
                            if event_id == MPV_EVENT_END_FILE {
                                let data = unsafe { (*event).data };
                                if !data.is_null() {
                                    let reason = unsafe { *(data as *const i32) };
                                    if reason != MPV_END_FILE_REASON_STOP
                                        && reason != MPV_END_FILE_REASON_QUIT
                                    {
                                        let key = c_property("error");
                                        let mut err: *mut c_char = std::ptr::null_mut();
                                        let ok = unsafe {
                                            (api.mpv_get_property)(
                                                local,
                                                key.as_ptr(),
                                                MPV_FORMAT_STRING,
                                                &mut err as *mut *mut c_char as *mut c_void,
                                            )
                                        };
                                        let err_text = if ok >= 0 && !err.is_null() {
                                            let text = unsafe {
                                                CStr::from_ptr(err).to_string_lossy().to_string()
                                            };
                                            unsafe {
                                                (api.mpv_free)(err as *mut c_void);
                                            }
                                            text
                                        } else {
                                            "unknown".to_string()
                                        };
                                        let path = shared
                                            .video_path
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .clone();
                                        write_diagnostic_log_entry(
                                            &format!(
                                                "[wallpaper] mpv end-file error: {}  path={}",
                                                err_text, path
                                            ),
                                            DiagnosticLogLevel::Error,
                                        );
                                    }
                                }
                            } else if event_id == MPV_EVENT_FILE_LOADED {
                                // The fps cap can only be decided once the
                                // container reports its frame rate.
                                let key = c_property("container-fps");
                                let mut fps = 0f64;
                                let ok = unsafe {
                                    (api.mpv_get_property)(
                                        local,
                                        key.as_ptr(),
                                        MPV_FORMAT_DOUBLE,
                                        &mut fps as *mut f64 as *mut c_void,
                                    )
                                };
                                if ok >= 0 && fps.is_finite() && fps > 0.0 {
                                    *shared.source_fps.lock().unwrap_or_else(|e| e.into_inner()) =
                                        fps;
                                }
                                shared.apply_render_prefs(api, local);
                            } else if event_id == MPV_EVENT_LOG_MESSAGE {
                                let data = unsafe { (*event).data };
                                if !data.is_null() {
                                    let msg = unsafe { &*(data as *const MpvEventLogMessage) };
                                    if msg.log_level <= MPV_LOG_LEVEL_ERROR {
                                        let prefix = if msg.prefix.is_null() {
                                            String::new()
                                        } else {
                                            unsafe {
                                                CStr::from_ptr(msg.prefix)
                                                    .to_string_lossy()
                                                    .to_string()
                                            }
                                        };
                                        let text = if msg.text.is_null() {
                                            String::new()
                                        } else {
                                            unsafe {
                                                CStr::from_ptr(msg.text)
                                                    .to_string_lossy()
                                                    .to_string()
                                            }
                                        };
                                        write_diagnostic_log_entry(
                                            &format!("[wallpaper][mpv:{}] {}", prefix, text),
                                            DiagnosticLogLevel::Error,
                                        );
                                    }
                                }
                            }
                            event = unsafe { (api.mpv_wait_event)(local, 0.0) };
                        }
                    }
                }
            }

            let prefs = *shared.rule_prefs.lock().unwrap_or_else(|e| e.into_inner());
            let action = evaluate_rule_state_impl(
                prefs.rule_focus,
                prefs.rule_maximize,
                prefs.rule_fullscreen,
                prefs.rule_audio,
                prefs.rule_sleep,
                prefs.rule_battery,
                prefs.rule_screen_saver,
                prefs.rule_battery_saver,
                prefs.pause_on_fullscreen,
                prefs.pause_on_battery,
            );
            let key = action as i32;
            if key != last_action {
                last_action = key;
                shared.apply_rule_action(action);
            }
            thread::sleep(Duration::from_millis(300));
        }
    }
}

/// One dynamic wallpaper playback session rendered by libmpv into the host
/// window until Stop.
pub struct VideoWallpaperPlayer {
    shared: Arc<Shared>,
    rule_thread: Mutex<Option<JoinHandle<()>>>,
}

impl Default for VideoWallpaperPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoWallpaperPlayer {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                mpv: Mutex::new(MpvState::default()),
                playing: AtomicBool::new(false),
                paused: AtomicBool::new(false),
                rule_stop: AtomicBool::new(false),
                hwnd_host: AtomicIsize::new(0),
                video_path: Mutex::new(String::new()),
                audio: Mutex::new(AudioPrefs {
                    volume: 0.5,
                    muted: false,
                }),
                rule_prefs: Mutex::new(RulePrefs {
                    fps_limit: 30,
                    quality: 0,
                    power_saving: false,
                    pause_on_fullscreen: true,
                    pause_on_battery: true,
                    rule_focus: 0,
                    rule_maximize: 0,
                    rule_fullscreen: 2,
                    rule_audio: 1,
                    rule_sleep: 2,
                    rule_battery: 2,
                    rule_screen_saver: 2,
                    rule_battery_saver: 2,
                }),
                source_fps: Mutex::new(0.0),
                applied_render: Mutex::new(None),
            }),
            rule_thread: Mutex::new(None),
        }
    }

    /// Starts playback (blocking initialization; mpv then renders on its own
    /// threads).
    pub fn start(
        &self,
        hwnd_host: HWND,
        _d3d_device: Option<&ID3D11Device>,
        video_path: &str,
    ) -> bool {
        self.stop();
        if hwnd_host.0.is_null() || video_path.is_empty() {
            return false;
        }
        let Some(api) = ensure_mpv_loaded() else {
            return false;
        };
        self.shared
            .hwnd_host
            .store(hwnd_host.0 as isize, Ordering::SeqCst);
        *self
            .shared
            .video_path
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = video_path.to_string();

        let mpv = unsafe { (api.mpv_create)() };
        if mpv.is_null() {
            write_diagnostic_log_entry("[wallpaper] mpv_create FAILED", DiagnosticLogLevel::Error);
            return false;
        }
        {
            let mut state = self.shared.mpv.lock().unwrap_or_else(|e| e.into_inner());
            state.handle = Some(SendMpv(mpv));
            state.stopped_by_rule = false;
        }
        Shared::configure_mpv_common(api, mpv, hwnd_host, true);
        *self
            .shared
            .source_fps
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = 0.0;
        *self
            .shared
            .applied_render
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.shared.apply_render_prefs(api, mpv);
        let log_level = c_string_lossy("warn");
        let _ = unsafe { (api.mpv_request_log_messages)(mpv, log_level.as_ptr()) };

        if unsafe { (api.mpv_initialize)(mpv) } < 0 {
            write_diagnostic_log_entry(
                "[wallpaper] mpv_initialize FAILED",
                DiagnosticLogLevel::Error,
            );
            unsafe { (api.mpv_terminate_destroy)(mpv) };
            self.shared
                .mpv
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .handle = None;
            return false;
        }

        let path_utf8 = c_string_lossy(video_path);
        if Shared::loadfile(api, mpv, &path_utf8) < 0 {
            write_diagnostic_log_entry("[wallpaper] loadfile FAILED", DiagnosticLogLevel::Error);
            unsafe { (api.mpv_terminate_destroy)(mpv) };
            self.shared
                .mpv
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .handle = None;
            return false;
        }

        {
            let state = self.shared.mpv.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.apply_mute_and_volume_locked(&state);
        }
        self.shared.playing.store(true, Ordering::SeqCst);
        self.shared.paused.store(false, Ordering::SeqCst);
        {
            let get_string_property = |name: &str| -> String {
                let key = c_property(name);
                let mut value: *mut c_char = std::ptr::null_mut();
                let result = unsafe {
                    (api.mpv_get_property)(
                        mpv,
                        key.as_ptr(),
                        MPV_FORMAT_STRING,
                        &mut value as *mut *mut c_char as *mut c_void,
                    )
                };
                if result >= 0 && !value.is_null() {
                    let text = unsafe { CStr::from_ptr(value).to_string_lossy().to_string() };
                    unsafe { (api.mpv_free)(value as *mut c_void) };
                    text
                } else {
                    "?".to_string()
                }
            };
            let ao = get_string_property("ao");
            let device = get_string_property("audio-device");
            let audio = *self.shared.audio.lock().unwrap_or_else(|e| e.into_inner());
            write_diagnostic_log_entry(
                &format!(
                    "[wallpaper] audio init: ao={} device={} volume={}% muted={}",
                    ao,
                    device,
                    (audio.volume * 100.0) as i32,
                    if audio.muted { "yes" } else { "no" }
                ),
                DiagnosticLogLevel::Info,
            );
        }
        write_diagnostic_log_entry("[wallpaper] mpv playing", DiagnosticLogLevel::Info);

        // Rule observer thread replacing the old render-loop rule polling.
        self.shared.rule_stop.store(false, Ordering::Relaxed);
        let shared = self.shared.clone();
        let handle = thread::spawn(move || Shared::rule_thread_main(shared));
        *self.rule_thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        true
    }

    /// Stops playback and destroys the mpv instance.
    pub fn stop(&self) {
        self.shared.playing.store(false, Ordering::SeqCst);
        self.shared.paused.store(false, Ordering::SeqCst);
        let handle = self
            .rule_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle {
            self.shared.rule_stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
        let mut state = self.shared.mpv.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mpv) = state.handle.take() {
            if let Some(api) = ensure_mpv_loaded() {
                unsafe { (api.mpv_terminate_destroy)(mpv.0) };
            }
        }
        state.stopped_by_rule = false;
        self.shared.playing.store(false, Ordering::SeqCst);
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::SeqCst)
    }

    /// Sets volume. `muted = true` mutes (default).
    pub fn set_volume(&self, volume: f32, muted: bool) {
        *self.shared.audio.lock().unwrap_or_else(|e| e.into_inner()) = AudioPrefs { volume, muted };
        let state = self.shared.mpv.lock().unwrap_or_else(|e| e.into_inner());
        self.shared.apply_mute_and_volume_locked(&state);
    }

    /// Updates playback performance options and rules (Sucrose Performance
    /// priority state machine). Render options are pushed to the running mpv
    /// instance immediately.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_playback_prefs(
        &self,
        fps_limit: i32,
        quality: i32,
        power_saving: bool,
        pause_fullscreen: bool,
        pause_battery: bool,
        rule_focus: i32,
        rule_maximize: i32,
        rule_fullscreen: i32,
        rule_audio: i32,
        rule_sleep: i32,
        rule_battery: i32,
        rule_screen_saver: i32,
        rule_battery_saver: i32,
    ) {
        *self
            .shared
            .rule_prefs
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = RulePrefs {
            fps_limit,
            quality,
            power_saving,
            pause_on_fullscreen: pause_fullscreen,
            pause_on_battery: pause_battery,
            rule_focus,
            rule_maximize,
            rule_fullscreen,
            rule_audio,
            rule_sleep,
            rule_battery,
            rule_screen_saver,
            rule_battery_saver,
        };
        let state = self.shared.mpv.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mpv) = &state.handle {
            if let Some(api) = ensure_mpv_loaded() {
                self.shared.apply_render_prefs(api, mpv.0);
            }
        }
    }
}

impl Drop for VideoWallpaperPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

// ── DynamicWallpaperManager ──────────────────────────────────────────────

fn playback_settings_path() -> String {
    get_data_file_path(wallpaper_playback_settings_default_file_name())
        .to_string_lossy()
        .to_string()
}

fn player_slot() -> &'static Mutex<Option<VideoWallpaperPlayer>> {
    static PLAYER: OnceLock<Mutex<Option<VideoWallpaperPlayer>>> = OnceLock::new();
    PLAYER.get_or_init(|| Mutex::new(None))
}

fn apply_mutex() -> &'static Mutex<()> {
    static APPLY_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();
    APPLY_MUTEX.get_or_init(|| Mutex::new(()))
}

#[derive(Default)]
struct ApplyResult {
    ready: bool,
    ok: bool,
    error: String,
}

fn apply_result_mutex() -> &'static Mutex<ApplyResult> {
    static RESULT: OnceLock<Mutex<ApplyResult>> = OnceLock::new();
    RESULT.get_or_init(|| Mutex::new(ApplyResult::default()))
}

fn report_apply_result(ok: bool, error: String) {
    let mut result = apply_result_mutex()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    result.ready = true;
    result.ok = ok;
    result.error = error.clone();
    write_diagnostic_log_entry(
        &if ok {
            "[wallpaper] ApplyAsync result: OK".to_string()
        } else {
            format!("[wallpaper] ApplyAsync result: FAIL {}", error)
        },
        DiagnosticLogLevel::Info,
    );
    drop(result);
    // 让设置页立即反馈应用结果：动态壁纸在后台线程异步完成，
    // 失败时若没有任何提示，用户会以为“应用壁纸没有反应”。
    if !ok {
        let payload = format!("{{\"msg\":\"{}\"}}", crate::utils::json_escape_utf8(&error));
        crate::settings_slint::post_event_to_ui("wallpaper.applyFailed", &payload);
    }
}

fn stop_current_player() {
    let old = player_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(old) = old {
        old.stop();
    }
}

fn load_and_apply_prefs(player: &VideoWallpaperPlayer) {
    let mut ps = WallpaperPlaybackSettings::default();
    wallpaper_playback_settings_load(&playback_settings_path(), &mut ps);
    player.apply_playback_prefs(
        ps.fps_limit,
        ps.quality,
        ps.power_saving,
        ps.pause_on_fullscreen,
        ps.pause_on_battery,
        ps.rule_focus,
        ps.rule_maximize,
        ps.rule_fullscreen,
        ps.rule_audio,
        ps.rule_sleep,
        ps.rule_battery,
        ps.rule_screen_saver,
        ps.rule_battery_saver,
    );
}

fn persist_current_playback(video_path: &str, source_id: &str, volume: f32, muted: bool) {
    let mut persist = WallpaperPlaybackSettings::default();
    let path = playback_settings_path();
    wallpaper_playback_settings_load(&path, &mut persist);
    persist.active = true;
    persist.path = video_path.to_string();
    persist.source_id = source_id.to_string();
    persist.volume = clamp_volume(volume);
    persist.muted = muted;
    wallpaper_playback_settings_save(&path, &persist);
}

/// Process-wide dynamic wallpaper player manager (singleton semantics).
pub struct DynamicWallpaperManager;

impl DynamicWallpaperManager {
    pub fn apply(
        hinstance: Option<windows::Win32::Foundation::HINSTANCE>,
        device: Option<&ID3D11Device>,
        video_path: &str,
        source_id: &str,
        volume: f32,
        muted: bool,
        mut error_out: Option<&mut String>,
    ) -> bool {
        let mut fail = |message: &str| {
            if let Some(error_out) = error_out.as_deref_mut() {
                *error_out = message.to_string();
            }
            false
        };
        let mut host = DynamicWallpaperHost::acquire(hinstance);
        if host.0.is_null() {
            return fail("无法挂载桌面（WorkerW 未找到），请重启桌面，或以管理员身份运行。");
        }
        if player_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            stop_current_player();
            DynamicWallpaperHost::release();
            host = DynamicWallpaperHost::acquire(hinstance);
            if host.0.is_null() {
                return fail("无法重新挂载桌面窗口。");
            }
        }
        let player = VideoWallpaperPlayer::new();
        player.set_volume(volume, muted);
        load_and_apply_prefs(&player);
        if !player.start(host, device, video_path) {
            return fail("视频解码/渲染初始化失败，路径可能损坏、编码不受支持或缺少 libmpv。");
        }
        persist_current_playback(video_path, source_id, volume, muted);
        *player_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(player);
        true
    }

    pub fn apply_async(
        hinstance: Option<windows::Win32::Foundation::HINSTANCE>,
        device: Option<&ID3D11Device>,
        video_path: &str,
        source_id: &str,
        volume: f32,
        muted: bool,
    ) {
        // Device is unused by the mpv backend; capture only owned data.
        let _ = device;
        let mut host = DynamicWallpaperHost::acquire(hinstance);
        if host.0.is_null() {
            report_apply_result(
                false,
                "无法挂载桌面（WorkerW 未找到），请重启桌面，或以管理员身份运行。".to_string(),
            );
            return;
        }
        if player_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            stop_current_player();
            DynamicWallpaperHost::release();
            host = DynamicWallpaperHost::acquire(hinstance);
            if host.0.is_null() {
                report_apply_result(false, "无法重新挂载桌面窗口。".to_string());
                return;
            }
        }

        let video_path = video_path.to_string();
        let source_id = source_id.to_string();
        let host_raw = host.0 as isize;
        let _ = thread::spawn(move || {
            let _guard = apply_mutex().lock().unwrap_or_else(|e| e.into_inner());
            let player = VideoWallpaperPlayer::new();
            player.set_volume(volume, muted);
            load_and_apply_prefs(&player);
            let host = HWND(host_raw as *mut c_void);
            if !player.start(host, None, &video_path) {
                report_apply_result(
                    false,
                    "视频解码/渲染初始化失败，路径可能损坏、编码不受支持或缺少 libmpv。"
                        .to_string(),
                );
                return;
            }
            persist_current_playback(&video_path, &source_id, volume, muted);
            *player_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(player);
            report_apply_result(true, String::new());
        });
    }

    pub fn stop() {
        stop_current_player();
        DynamicWallpaperHost::release();
    }

    pub fn set_volume(volume: f32, muted: bool) {
        let player = player_slot().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(player) = player.as_ref() {
            player.set_volume(volume, muted);
        }
    }

    pub fn poll_apply_result(error_out: Option<&mut String>) -> bool {
        let mut result = apply_result_mutex()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !result.ready {
            return false;
        }
        result.ready = false;
        if let Some(error_out) = error_out {
            *error_out = std::mem::take(&mut result.error);
        }
        result.ok
    }

    pub fn restore_on_startup(
        hinstance: Option<windows::Win32::Foundation::HINSTANCE>,
        device: Option<&ID3D11Device>,
    ) -> bool {
        let mut ps = WallpaperPlaybackSettings::default();
        if !wallpaper_playback_settings_load(&playback_settings_path(), &mut ps)
            || !ps.active
            || ps.path.is_empty()
        {
            return false;
        }
        // Web (html) wallpaper restore: bypass mpv and hand it to the web
        // host.
        let ext = match ps.path.rfind('.') {
            Some(dot) => ps.path[dot + 1..].to_ascii_lowercase(),
            None => String::new(),
        };
        if ext == "html" || ext == "htm" {
            write_diagnostic_log_entry(
                &format!("[wallpaper] restore web wallpaper: {}", ps.path),
                DiagnosticLogLevel::Info,
            );
            return super::web_wallpaper_host::start_web_wallpaper(&ps.path);
        }
        // Do not inherit legacy 0-volume/muted defaults (they made every
        // restart silent); default 50% with sound unless explicitly saved.
        let had_valid_volume = ps.volume > 0.001;
        let volume = if had_valid_volume { ps.volume } else { 0.5 };
        let muted = had_valid_volume && ps.muted;
        Self::apply(
            hinstance,
            device,
            &ps.path,
            &ps.source_id,
            volume,
            muted,
            None,
        )
    }

    pub fn is_playing() -> bool {
        let player = player_slot().lock().unwrap_or_else(|e| e.into_inner());
        player
            .as_ref()
            .map(|player| player.is_playing())
            .unwrap_or(false)
    }

    /// 播放进程是否被播放规则暂停（mpv `pause` = yes）。
    pub fn is_paused() -> bool {
        let player = player_slot().lock().unwrap_or_else(|e| e.into_inner());
        player
            .as_ref()
            .map(|player| player.shared.paused.load(Ordering::SeqCst))
            .unwrap_or(false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_playback_prefs(
        fps_limit: i32,
        quality: i32,
        power_saving: bool,
        pause_fullscreen: bool,
        pause_battery: bool,
        rule_focus: i32,
        rule_maximize: i32,
        rule_fullscreen: i32,
        rule_audio: i32,
        rule_sleep: i32,
        rule_battery: i32,
        rule_screen_saver: i32,
        rule_battery_saver: i32,
    ) {
        let mut ps = WallpaperPlaybackSettings::default();
        let path = playback_settings_path();
        wallpaper_playback_settings_load(&path, &mut ps);
        ps.fps_limit = normalize_fps_limit(fps_limit);
        ps.quality = quality.clamp(0, 2);
        ps.power_saving = power_saving;
        ps.pause_on_fullscreen = pause_fullscreen;
        ps.pause_on_battery = pause_battery;
        ps.rule_focus = rule_focus;
        ps.rule_maximize = rule_maximize;
        ps.rule_fullscreen = rule_fullscreen;
        ps.rule_audio = rule_audio;
        ps.rule_sleep = rule_sleep;
        ps.rule_battery = rule_battery;
        ps.rule_screen_saver = rule_screen_saver;
        ps.rule_battery_saver = rule_battery_saver;
        wallpaper_playback_settings_save(&path, &ps);
        let player = player_slot().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(player) = player.as_ref() {
            player.apply_playback_prefs(
                ps.fps_limit,
                ps.quality,
                ps.power_saving,
                pause_fullscreen,
                pause_battery,
                rule_focus,
                rule_maximize,
                rule_fullscreen,
                rule_audio,
                rule_sleep,
                rule_battery,
                rule_screen_saver,
                rule_battery_saver,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_action_values_match_legacy() {
        assert_eq!(RuleAction::Resume as i32, 0);
        assert_eq!(RuleAction::Pause as i32, 1);
        assert_eq!(RuleAction::Mute as i32, 2);
        assert_eq!(RuleAction::Close as i32, 3);
    }

    #[test]
    fn all_keep_rules_resume() {
        let action = evaluate_rule_state(0, 0, 0, 0, 0, 0, 0, 0, false, false);
        assert_eq!(action, RuleAction::Resume);
    }

    #[test]
    fn eval_category_debounce_and_mapping() {
        // configured 0 (keep) never triggers.
        assert_eq!(eval_category(Cat::Sleep, true, 0, 0), None);
        // Debounce threshold: count 1 < 2 -> none, next triggers.
        assert_eq!(
            eval_category(Cat::Sleep, true, 1, 0),
            Some(RuleAction::Pause)
        );
        assert_eq!(eval_category(Cat::Sleep, false, 1, 0), None);
        for _ in 0..4 {
            assert_eq!(eval_category(Cat::Sleep, true, 2, 5), None);
        }
        assert_eq!(
            eval_category(Cat::Sleep, true, 2, 5),
            Some(RuleAction::Close)
        );
        // Mute only maps for the audio category.
        assert_eq!(
            eval_category(Cat::Audio, true, 3, 0),
            Some(RuleAction::Mute)
        );
        assert_eq!(
            eval_category(Cat::Focus, true, 3, 0),
            Some(RuleAction::Pause)
        );
    }
}
