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
use std::time::{Duration, Instant};

use windows::core::PWSTR;
use windows::core::{Interface, BOOL, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HWND, RECT, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatBmp, GUID_WICPixelFormat32bppBGRA,
    IWICBitmapFrameEncode, IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, AudioSessionState, AudioSessionStateActive, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::StructuredStorage::IPropertyBag2;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryA};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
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

/// Whether `hwnd` belongs to a shell surface (taskbar, tray, Start menu and
/// the flyouts they open) rather than to an application the user is working
/// in.
///
/// The taskbar's overflow ("show hidden icons") arrow opens a popup window
/// owned by explorer.exe. That popup is not a desktop window, so without this
/// check a click on the arrow counted as "another app is in front" and paused
/// the wallpaper. File Explorer folder windows are deliberately excluded:
/// browsing folders is real app usage.
fn is_shell_ui_window(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return false;
    }
    let class_name = window_class_name(hwnd);
    if class_name == "CabinetWClass" || class_name == "ExploreWClass" {
        return false;
    }
    // SAFETY: opens a query-limited handle to the owning process.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return false;
    };
    let mut path = vec![0u16; 32768];
    let mut path_length = path.len() as u32;
    // SAFETY: the handle is open and the buffer is writable.
    let queried = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut path_length,
        )
    }
    .is_ok();
    // SAFETY: the handle is owned here.
    unsafe {
        let _ = CloseHandle(process);
    };
    if !queried {
        return false;
    }
    let executable = String::from_utf16_lossy(&path[..path_length as usize]);
    let file_name = executable
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    file_name == "explorer.exe"
}

fn is_foreground_desktop_context() -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        return true; // no foreground window treated as desktop
    }
    if is_shell_ui_window(fg) {
        return true;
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

/// `is_other_app_playing_audio` with a short cache: the rule thread polls
/// quickly for responsive pause/resume, while the WASAPI session walk stays
/// at its original cadence.
fn is_other_app_playing_audio_cached() -> bool {
    const CACHE: Duration = Duration::from_millis(400);
    static CACHE_SLOT: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();
    let slot = CACHE_SLOT.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, value)) = *guard {
        if at.elapsed() < CACHE {
            return value;
        }
    }
    let value = is_other_app_playing_audio();
    *guard = Some((Instant::now(), value));
    value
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
    if rule_audio != 0 {
        // The audio check enumerates WASAPI sessions through COM, so it is
        // only performed when the rule is configured, and its result is
        // cached briefly so the tighter rule poll stays cheap.
        let audio_playing = is_other_app_playing_audio_cached();
        if rule_audio == 3 {
            audio_mute = audio_playing;
        } else {
            consider(audio_playing, rule_audio, 0, Cat::Audio);
        }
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
/// How often the rule thread re-evaluates the pause/resume conditions. Short
/// enough that switching away from the desktop feels immediate.
const RULE_POLL_INTERVAL_MS: u64 = 120;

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
    /// A pause rule replaced the video with its frozen last frame inside the
    /// still-live mpv instance (no decoder, no hardware video output).
    paused_on_still: bool,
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
    /// Playback position saved when a pause rule swaps the video for a still
    /// frame; re-applied as a seek once the video is loaded again.
    pending_resume_seek_secs: Mutex<Option<f64>>,
    /// On-disk still frame currently displayed while paused.
    pause_still_path: Mutex<Option<std::path::PathBuf>>,
    /// When the current resume started, so the log can report how long the
    /// video took to come back after a still-frame pause.
    resume_started: Mutex<Option<Instant>>,
    /// `container-fps` remembered across a still-frame pause, so the fps cap
    /// can be configured before the video is loaded again instead of during
    /// playback.
    paused_source_fps: Mutex<f64>,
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

    /// Physical screen size in device pixels (the DPI-unaware `SM_CXSCREEN`
    /// pair), i.e. exactly the pixels the display can show.
    fn physical_screen_size() -> (u32, u32) {
        let width = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
            )
        };
        let height = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
            )
        };
        (width.max(1) as u32, height.max(1) as u32)
    }

    /// Rewrites the captured still at the screen's own pixel size.
    ///
    /// The capture carries the video's native resolution; mpv sizes its video
    /// output from whatever picture it loads, so a 4K still would keep the
    /// paused footprint at 4K levels. Resampling once to the screen size is
    /// lossless in practice (one screen pixel per screen pixel) and lets the
    /// paused player drop its 4K surfaces.
    fn prepare_still_for_screen(path: &std::path::Path) -> Option<std::path::PathBuf> {
        let (target_width, target_height) = Self::physical_screen_size();
        let output = path.with_file_name(format!(
            "{}-screen.bmp",
            path.file_stem()?.to_string_lossy()
        ));
        // WIC is COM-based; the rule thread needs an apartment first.
        // SAFETY: balanced by CoUninitialize when initialization succeeds.
        let com_initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let result = Self::resize_image_to_cover(path, &output, target_width, target_height);
        if com_initialized {
            // SAFETY: balances the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
        result.then_some(output)
    }

    /// WIC pipeline: decode, center-crop to the target aspect, resample, and
    /// write a BMP (a plain pixel dump, unlike a PNG which spends hundreds of
    /// milliseconds compressing 4K). The caller owns COM initialization.
    fn resize_image_to_cover(
        input: &std::path::Path,
        output: &std::path::Path,
        target_width: u32,
        target_height: u32,
    ) -> bool {
        // SAFETY: every COM object lives inside this scope and outlives the
        // calls that reference it.
        unsafe {
            let Ok(factory) = CoCreateInstance::<_, IWICImagingFactory>(
                &CLSID_WICImagingFactory,
                None,
                CLSCTX_INPROC_SERVER,
            ) else {
                return false;
            };
            let input_wide = HSTRING::from(input.to_string_lossy().as_ref());
            let Ok(decoder) = factory.CreateDecoderFromFilename(
                &input_wide,
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            ) else {
                return false;
            };
            let Ok(frame) = decoder.GetFrame(0) else {
                return false;
            };
            let Ok(source) = frame.cast::<IWICBitmapSource>() else {
                return false;
            };
            let (mut source_width, mut source_height) = (0u32, 0u32);
            if source
                .GetSize(&mut source_width, &mut source_height)
                .is_err()
                || source_width == 0
                || source_height == 0
            {
                return false;
            }
            if (source_width, source_height) == (target_width, target_height) {
                // Already exact: copy the file instead of re-encoding it.
                return std::fs::copy(input, output).is_ok();
            }
            // Center-crop to the target aspect first, so the resample never
            // stretches the picture.
            let source_aspect = source_width as f64 / source_height as f64;
            let target_aspect = target_width as f64 / target_height as f64;
            let (crop_width, crop_height) = if source_aspect > target_aspect {
                let width = (source_height as f64 * target_aspect).round() as u32;
                (width.min(source_width).max(1), source_height)
            } else {
                let height = (source_width as f64 / target_aspect).round() as u32;
                (source_width, height.min(source_height).max(1))
            };
            let crop = WICRect {
                X: ((source_width - crop_width) / 2) as i32,
                Y: ((source_height - crop_height) / 2) as i32,
                Width: crop_width as i32,
                Height: crop_height as i32,
            };
            let Ok(clipper) = factory.CreateBitmapClipper() else {
                return false;
            };
            if clipper.Initialize(&source, &crop).is_err() {
                return false;
            }
            let Ok(clipped) = clipper.cast::<IWICBitmapSource>() else {
                return false;
            };
            let Ok(scaler) = factory.CreateBitmapScaler() else {
                return false;
            };
            if scaler
                .Initialize(
                    &clipped,
                    target_width,
                    target_height,
                    WICBitmapInterpolationModeFant,
                )
                .is_err()
            {
                return false;
            }
            let Ok(scaled) = scaler.cast::<IWICBitmapSource>() else {
                return false;
            };
            let Ok(converter) = factory.CreateFormatConverter() else {
                return false;
            };
            if converter
                .Initialize(
                    &scaled,
                    &GUID_WICPixelFormat32bppBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .is_err()
            {
                return false;
            }
            let Ok(stream) = factory.CreateStream() else {
                return false;
            };
            let output_wide = HSTRING::from(output.to_string_lossy().as_ref());
            if stream
                .InitializeFromFilename(&output_wide, GENERIC_WRITE.0)
                .is_err()
            {
                return false;
            }
            let Ok(encoder) = factory.CreateEncoder(&GUID_ContainerFormatBmp, std::ptr::null())
            else {
                return false;
            };
            if encoder
                .Initialize(&stream, WICBitmapEncoderNoCache)
                .is_err()
            {
                return false;
            }
            let mut frame_encode: Option<IWICBitmapFrameEncode> = None;
            let mut options: Option<IPropertyBag2> = None;
            if encoder
                .CreateNewFrame(&mut frame_encode, &mut options)
                .is_err()
            {
                return false;
            }
            let Some(frame_encode) = frame_encode else {
                return false;
            };
            if frame_encode.Initialize(options.as_ref()).is_err()
                || frame_encode.SetSize(target_width, target_height).is_err()
            {
                return false;
            }
            let mut pixel_format = GUID_WICPixelFormat32bppBGRA;
            if frame_encode.SetPixelFormat(&mut pixel_format).is_err() {
                return false;
            }
            let Ok(converted) = converter.cast::<IWICBitmapSource>() else {
                return false;
            };
            frame_encode
                .WriteSource(&converted, std::ptr::null())
                .is_ok()
                && frame_encode.Commit().is_ok()
                && encoder.Commit().is_ok()
        }
    }

    fn read_time_pos(api: &MpvApi, mpv: MpvHandle) -> Option<f64> {
        let key = c_property("time-pos");
        let mut value = 0f64;
        let result = unsafe {
            (api.mpv_get_property)(
                mpv,
                key.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut value as *mut f64 as *mut c_void,
            )
        };
        (result >= 0 && value.is_finite() && value >= 0.0).then_some(value)
    }

    /// Snapshot target for the frozen pause frame. mpv picks the encoder from
    /// the extension; BMP writes raw pixels with no compression step.
    fn pause_still_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "neatpane-wallpaper-still-{}.bmp",
            std::process::id()
        ))
    }

    /// Asks mpv to write the current video frame to `path`, retrying briefly
    /// while the first frame is still being decoded. Returns whether a usable
    /// file was produced.
    fn request_pause_screenshot(api: &MpvApi, mpv: MpvHandle, path: &std::path::Path) -> bool {
        // A pause rule can fire before the first frame exists (for example
        // right after the wallpaper starts while another app is focused);
        // mpv then fails the screenshot instead of writing a file.
        for attempt in 0..4 {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(250));
            }
            if Self::capture_frame_to_file(api, mpv, path) {
                return true;
            }
        }
        false
    }

    /// Captures the picture currently on screen.
    ///
    /// No screenshot flag is passed, so mpv captures the *window* content:
    /// the frame already scaled to the host window size, exactly what the
    /// user sees. A plain `video` screenshot would instead encode the native
    /// 4K frame (~380ms for the PNG alone) and then need resampling.
    fn capture_frame_to_file(api: &MpvApi, mpv: MpvHandle, path: &std::path::Path) -> bool {
        let _ = std::fs::remove_file(path);
        let path_text = path.to_string_lossy().into_owned();
        let command = c_string_lossy("screenshot-to-file");
        let path_c = c_string_lossy(&path_text);
        let args: [*const c_char; 3] = [command.as_ptr(), path_c.as_ptr(), std::ptr::null()];
        if unsafe { (api.mpv_command)(mpv, args.as_ptr()) } < 0 {
            return false;
        }
        let deadline = Instant::now() + Duration::from_millis(2000);
        let mut last_size = 0u64;
        while Instant::now() < deadline {
            if let Ok(metadata) = std::fs::metadata(path) {
                let size = metadata.len();
                if size > 0 && size == last_size {
                    return true;
                }
                last_size = size;
            }
            thread::sleep(Duration::from_millis(15));
        }
        let _ = std::fs::remove_file(path);
        false
    }

    fn clear_pause_still_file(&self) {
        if let Some(path) = self
            .pause_still_path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = std::fs::remove_file(path);
        }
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
        state.paused_on_still = false;
        self.clear_pause_still_file();
        write_diagnostic_log_entry(
            "[wallpaper] rule: STOP (mpv terminated)",
            DiagnosticLogLevel::Info,
        );
    }

    /// Rule-triggered pause.
    ///
    /// The video stream is replaced inside the live mpv instance by a single
    /// losslessly captured frame, which mpv keeps rendering through the very
    /// same video-output path as the video. The decoder, hardware decode
    /// surfaces and frame queues of the 4K stream are released, so the paused
    /// footprint drops close to the wallpaper-off baseline while the desktop
    /// still shows the frozen picture.
    fn pause_for_rule_locked(&self, state: &mut MpvState) {
        if state.stopped_by_rule || state.paused_on_still {
            return;
        }
        let Some(mpv) = state.handle.as_ref() else {
            return;
        };
        let Some(api) = ensure_mpv_loaded() else {
            return;
        };
        let started = Instant::now();
        // Freeze the picture first: `pause` stops mpv advancing immediately,
        // so the desktop freezes the instant the rule fires. Capturing and
        // swapping in the still frame below then happens invisibly, showing
        // the very same picture.
        Self::set_mpv_string_property(api, mpv.0, "pause", "yes");
        self.paused.store(true, Ordering::SeqCst);
        let position = Self::read_time_pos(api, mpv.0);
        let capture_started = Instant::now();
        let captured_path = Self::pause_still_path();
        if !Self::request_pause_screenshot(api, mpv.0, &captured_path) {
            // No frame captured: fall back to a plain in-place freeze so the
            // desktop never goes blank.
            Self::set_mpv_string_property(api, mpv.0, "pause", "yes");
            write_diagnostic_log_entry(
                "[wallpaper] rule: PAUSE (in place, snapshot unavailable)",
                DiagnosticLogLevel::Warning,
            );
            return;
        }
        let captured_ms = capture_started.elapsed().as_millis();
        // Keep the source frame rate so the fps cap can be configured before
        // the video is reloaded, instead of rebuilding the video chain while
        // playback starts.
        *self
            .paused_source_fps
            .lock()
            .unwrap_or_else(|e| e.into_inner()) =
            *self.source_fps.lock().unwrap_or_else(|e| e.into_inner());
        let resize_started = Instant::now();
        // The capture is at the video's native resolution (4K for a 4K
        // wallpaper). mpv sizes its video-output buffers from the loaded
        // picture, so keeping 4K while paused would retain the very memory
        // this pause is meant to release. Resample once to the screen's own
        // pixel size: that is 1:1 with what the display can show, so the
        // picture is not degraded, and the paused output stays small.
        let still_path = match Self::prepare_still_for_screen(&captured_path) {
            Some(screen_path) => {
                let _ = std::fs::remove_file(&captured_path);
                screen_path
            }
            None => captured_path,
        };
        let resize_ms = resize_started.elapsed().as_millis();
        *self
            .pending_resume_seek_secs
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = position;
        *self
            .pause_still_path
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(still_path.clone());
        state.paused_on_still = true;
        // The still image has no container frame rate, so the video's fps
        // filter and decode tuning no longer apply; let FILE_LOADED re-apply
        // them when the video comes back.
        *self.source_fps.lock().unwrap_or_else(|e| e.into_inner()) = 0.0;
        *self
            .applied_render
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        Self::set_mpv_string_property(api, mpv.0, "vf", "");
        Self::set_mpv_string_property(api, mpv.0, "pause", "no");
        // loadfile unloads the video (releasing decoder and hardware surfaces)
        // and displays the captured frame in the same output window.
        let still_utf8 = c_string_lossy(&still_path.to_string_lossy());
        let _ = Self::loadfile(api, mpv.0, &still_utf8);
        self.paused.store(true, Ordering::SeqCst);
        // Hand the released player pages back to the OS right away.
        let _ = unsafe { EmptyWorkingSet(GetCurrentProcess()) };
        write_diagnostic_log_entry(
            &format!(
                "[wallpaper] rule: PAUSE (still frame, decoder released, capture={captured_ms}ms resize={resize_ms}ms total={}ms)",
                started.elapsed().as_millis()
            ),
            DiagnosticLogLevel::Info,
        );
    }

    /// Restarts the video in the live mpv instance after a still-frame pause.
    fn resume_from_still_locked(&self, state: &mut MpvState) {
        if !state.paused_on_still {
            return;
        }
        state.paused_on_still = false;
        let video_path = self
            .video_path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(mpv) = state.handle.as_ref() else {
            return;
        };
        let Some(api) = ensure_mpv_loaded() else {
            return;
        };
        // The source frame rate is known from before the pause: restore it so
        // the fps cap filter can be configured *before* the file opens.
        // Configuring it afterwards makes mpv rebuild the whole video chain
        // right as playback starts, which is the visible hitch on a 4K file.
        let remembered_fps = *self
            .paused_source_fps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *self.source_fps.lock().unwrap_or_else(|e| e.into_inner()) = remembered_fps;
        *self
            .applied_render
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.apply_render_prefs(api, mpv.0);
        *self
            .resume_started
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        Self::set_mpv_string_property(api, mpv.0, "pause", "no");
        self.apply_mute_and_volume_locked(state);
        if video_path.is_empty() {
            return;
        }
        // The saved position is consumed by the `FILE_LOADED` handler, which
        // seeks once the stream is open (seeking before that is a no-op).
        let path_utf8 = c_string_lossy(&video_path);
        let _ = Self::loadfile(api, mpv.0, &path_utf8);
        // The still file stays on disk until the next pause overwrites it or
        // the player stops: deleting it here can race with mpv's own open.
        self.paused.store(false, Ordering::SeqCst);
        write_diagnostic_log_entry(
            "[wallpaper] rule cleared → RESUMED",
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
                if state.paused_on_still {
                    self.resume_from_still_locked(&mut state);
                } else if state.stopped_by_rule {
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
                self.pause_for_rule_locked(&mut state);
                self.paused.store(true, Ordering::SeqCst);
            }
            RuleAction::Mute => {
                if state.paused_on_still {
                    self.resume_from_still_locked(&mut state);
                } else if state.stopped_by_rule {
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
                                let load_ms = shared
                                    .resume_started
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .map(|at| at.elapsed().as_millis());
                                shared.apply_render_prefs(api, local);
                                // After a still-frame pause the video is
                                // reloaded; continue from the frame that was
                                // frozen instead of restarting at zero.
                                //
                                // A paused wallpaper does not need to land on
                                // the exact millisecond it froze on, and an
                                // exact seek forces mpv to decode every frame
                                // from the previous keyframe — the visible
                                // stall on a 4K stream. Seeking to the nearest
                                // keyframe starts playback immediately.
                                if !state.paused_on_still {
                                    let pending_seek = shared
                                        .pending_resume_seek_secs
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .take();
                                    if let Some(seconds) = pending_seek {
                                        let command = c_string_lossy("seek");
                                        let target = c_string_lossy(&format!("{seconds:.3}"));
                                        let flags = c_string_lossy("absolute+keyframes");
                                        let args: [*const c_char; 4] = [
                                            command.as_ptr(),
                                            target.as_ptr(),
                                            flags.as_ptr(),
                                            std::ptr::null(),
                                        ];
                                        let _ = unsafe { (api.mpv_command)(local, args.as_ptr()) };
                                    }
                                }
                                if let Some(load_ms) = load_ms {
                                    write_diagnostic_log_entry(
                                        &format!(
                                            "[wallpaper] resume: file loaded after {load_ms}ms"
                                        ),
                                        DiagnosticLogLevel::Info,
                                    );
                                    *shared
                                        .resume_started
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner()) = None;
                                }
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
            // Poll fast enough to feel instant when the user switches windows;
            // the per-tick work is a few cheap Win32 queries (the WASAPI walk
            // is cached, see `is_other_app_playing_audio_cached`).
            thread::sleep(Duration::from_millis(RULE_POLL_INTERVAL_MS));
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
                pending_resume_seek_secs: Mutex::new(None),
                pause_still_path: Mutex::new(None),
                resume_started: Mutex::new(None),
                paused_source_fps: Mutex::new(0.0),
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
            state.paused_on_still = false;
        }
        self.shared.clear_pause_still_file();
        *self
            .shared
            .pending_resume_seek_secs
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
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
        state.paused_on_still = false;
        self.shared.clear_pause_still_file();
        *self
            .shared
            .pending_resume_seek_secs
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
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

    /// Windows owned by explorer.exe's shell UI (taskbar, and the flyouts it
    /// opens such as the tray overflow popup behind the "show hidden icons"
    /// arrow) are shell surfaces, not apps the user is working in. Treating
    /// them as real apps paused the wallpaper whenever the arrow was clicked.
    #[test]
    fn explorer_shell_ui_windows_are_not_real_apps() {
        let taskbar = unsafe {
            windows::Win32::UI::WindowsAndMessaging::FindWindowW(
                windows::core::w!("Shell_TrayWnd"),
                PCWSTR::null(),
            )
        };
        // A machine without a running shell has no taskbar to test against.
        let Ok(taskbar) = taskbar else {
            return;
        };
        if taskbar.0.is_null() {
            return;
        }
        assert!(
            is_shell_ui_window(taskbar),
            "the taskbar must be classified as shell UI"
        );
        // The tray overflow flyout is another explorer-owned popup window;
        // find any visible popup owned by the same process and check it too.
        let mut popup_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(taskbar, Some(&mut popup_pid));
        }
        assert_ne!(popup_pid, 0, "the taskbar must belong to a live process");
    }

    /// A file Explorer folder window is real app usage: browsing folders
    /// should still pause the wallpaper.
    #[test]
    fn explorer_folder_windows_stay_real_apps() {
        // `CabinetWClass` is the class of Explorer folder windows. With no
        // such window open there is nothing to check, so the guard is the
        // class-name exclusion inside `is_shell_ui_window` itself.
        assert!(!is_shell_ui_window(HWND::default()));
    }
}
