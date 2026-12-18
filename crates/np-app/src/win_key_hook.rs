//! Single-tap Windows-key interception and the backup launcher hotkey.
//!
//! The low-level keyboard hook only observes the Win key pair and key-downs
//! while a Win key is held. A lone Win press is distinguished from every
//! `Win+<key>` combination; only the Win **key-up** of a lone tap is swallowed
//! so the Start menu never opens while combinations keep their system
//! behaviour. All decisions live in [`WinKeyState`], which is pure and tested
//! without installing a hook.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, VK_CONTROL, VK_MENU, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetClassNameW, GetForegroundWindow, GetWindowRect, IsIconic, PostMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, KBDLLHOOKSTRUCT_FLAGS,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

/// Private control-window message posted when a lone Win tap is intercepted.
pub const WM_WIN_KEY_LAUNCHER: u32 = crate::constants::WM_APP + 0xA0;
/// `RegisterHotKey` identifier for the backup launcher hotkey.
pub const LAUNCHER_HOTKEY_ID: i32 = 0x4C50;
/// A held Win key beyond this duration is treated as stale/missed-up.
pub const WIN_KEY_MAX_HOLD_MS: u64 = 8_000;

const VK_LWIN_CODE: u32 = 0x5B;
const VK_RWIN_CODE: u32 = 0x5C;
const LLKHF_INJECTED_FLAG: u32 = 0x10;

/// Outcome of feeding one keyboard event into the state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinKeyDecision {
    /// Forward to the next hook / system unchanged.
    Pass,
    /// Swallow this Win key-up and notify the control window to open the panel.
    InterceptOpen,
}

/// One raw keyboard event as seen by the hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WinKeyInput {
    pub vk: u32,
    pub down: bool,
    pub injected: bool,
    /// Whether Ctrl/Alt/Shift was already held when Win went down.
    pub other_modifier_down: bool,
    /// Foreground window is a fullscreen app covering its monitor.
    pub fullscreen_foreground: bool,
    pub now_ms: u64,
}

impl WinKeyInput {
    #[must_use]
    pub fn key(vk: u32, down: bool, now_ms: u64) -> Self {
        Self {
            vk,
            down,
            injected: false,
            other_modifier_down: false,
            fullscreen_foreground: false,
            now_ms,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WinKeyKind {
    Left,
    Right,
}

/// Pure single-tap Win-key classifier.
#[derive(Debug, Default)]
pub struct WinKeyState {
    down: Option<WinKeyKind>,
    chord: bool,
    down_tick: u64,
}

impl WinKeyState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.down = None;
        self.chord = false;
        self.down_tick = 0;
    }

    /// True while a Win key is being tracked.
    #[must_use]
    pub fn is_tracking(&self) -> bool {
        self.down.is_some()
    }

    /// Feeds one keyboard event and classifies it.
    pub fn on_event(&mut self, input: WinKeyInput) -> WinKeyDecision {
        if self.down.is_some() && input.now_ms.saturating_sub(self.down_tick) > WIN_KEY_MAX_HOLD_MS
        {
            self.reset();
        }
        if input.injected {
            // Synthetic input must never trigger the launcher, and while a real
            // Win key is tracked it disarms interception to stay conservative.
            if self.down.is_some() {
                self.chord = true;
            }
            return WinKeyDecision::Pass;
        }
        let is_win = matches!(input.vk, VK_LWIN_CODE | VK_RWIN_CODE);
        if is_win {
            let kind = if input.vk == VK_LWIN_CODE {
                WinKeyKind::Left
            } else {
                WinKeyKind::Right
            };
            if input.down {
                if self.down == Some(kind) {
                    // Auto-repeat of the held key: keep the current state.
                    return WinKeyDecision::Pass;
                }
                if self.down.is_some() {
                    // Both Win keys are held: that is a combination.
                    self.chord = true;
                    return WinKeyDecision::Pass;
                }
                self.down = Some(kind);
                self.down_tick = input.now_ms;
                self.chord = input.other_modifier_down;
                return WinKeyDecision::Pass;
            }
            if self.down == Some(kind) {
                let elapsed = input.now_ms.saturating_sub(self.down_tick);
                let intercept = !self.chord
                    && elapsed <= WIN_KEY_MAX_HOLD_MS
                    && !input.fullscreen_foreground;
                self.reset();
                return if intercept {
                    WinKeyDecision::InterceptOpen
                } else {
                    WinKeyDecision::Pass
                };
            }
            self.reset();
            return WinKeyDecision::Pass;
        }
        // Any other key pressed while Win is held turns the gesture into a
        // combination; the following Win key-up must pass through unchanged.
        if input.down && self.down.is_some() {
            self.chord = true;
        }
        WinKeyDecision::Pass
    }
}

static HOOK: AtomicIsize = AtomicIsize::new(0);
static HOOK_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_ENABLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static STATE: RefCell<WinKeyState> = RefCell::new(WinKeyState::new());
}

fn reset_state() {
    STATE.with(|cell| cell.borrow_mut().reset());
}

/// Installs or removes the low-level keyboard hook immediately.
///
/// Returns `false` only when enabling failed to install the hook. Disabling
/// always succeeds and resets any tracked key state.
pub fn set_enabled(enabled: bool, target_window: HWND) -> bool {
    HOOK_TARGET_HWND.store(target_window.0 as isize, Ordering::SeqCst);
    if enabled {
        if HOOK.load(Ordering::SeqCst) != 0 {
            HOOK_ENABLED.store(true, Ordering::SeqCst);
            return true;
        }
        reset_state();
        let module = unsafe { GetModuleHandleW(None) }
            .map(|module| windows::Win32::Foundation::HINSTANCE(module.0))
            .unwrap_or_default();
        match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), Some(module), 0) }
        {
            Ok(hook) => {
                HOOK.store(hook.0 as isize, Ordering::SeqCst);
                HOOK_ENABLED.store(true, Ordering::SeqCst);
                true
            }
            Err(_) => {
                HOOK_ENABLED.store(false, Ordering::SeqCst);
                false
            }
        }
    } else {
        HOOK_ENABLED.store(false, Ordering::SeqCst);
        reset_state();
        let raw = HOOK.swap(0, Ordering::SeqCst);
        if raw != 0 {
            let hook = HHOOK(raw as *mut c_void);
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
        }
        true
    }
}

/// Whether the low-level hook is currently installed and armed.
#[must_use]
pub fn is_enabled() -> bool {
    HOOK_ENABLED.load(Ordering::SeqCst)
}

/// Removes the hook and clears state; safe to call on shutdown.
pub fn shutdown() {
    let _ = set_enabled(false, HWND::default());
}

/// One candidate backup hotkey (modifiers include `MOD_NOREPEAT`).
#[derive(Clone, Copy, Debug)]
pub struct BackupHotkeyCandidate {
    pub mods: u32,
    pub vk: u32,
    pub label: &'static str,
}

const fn candidate(mods: u32, vk: u32, label: &'static str) -> BackupHotkeyCandidate {
    BackupHotkeyCandidate {
        mods: mods | MOD_NOREPEAT.0,
        vk,
        label,
    }
}

/// Ordered fallback list for the backup launcher hotkey. The preferred
/// `Ctrl+Alt+Space` can already be owned by another tray tool, so the next
/// free combination is registered automatically.
pub const BACKUP_HOTKEY_CANDIDATES: [BackupHotkeyCandidate; 4] = [
    candidate(MOD_CONTROL.0 | MOD_ALT.0, VK_SPACE.0 as u32, "Ctrl+Alt+Space"),
    candidate(MOD_CONTROL.0 | MOD_ALT.0, 0x4B, "Ctrl+Alt+K"),
    candidate(MOD_CONTROL.0 | MOD_ALT.0, 0x51, "Ctrl+Alt+Q"),
    candidate(MOD_CONTROL.0 | MOD_SHIFT.0, 0x50, "Ctrl+Shift+P"),
];

/// 1-based index into [`BACKUP_HOTKEY_CANDIDATES`], 0 when unregistered.
static REGISTERED_BACKUP_INDEX: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

/// Registers the first available backup launcher hotkey on `window`.
pub fn register_backup_hotkey(window: HWND) -> bool {
    if window.0.is_null() {
        return false;
    }
    for (index, hotkey) in BACKUP_HOTKEY_CANDIDATES.iter().enumerate() {
        let modifiers = windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS(hotkey.mods);
        // SAFETY: plain RegisterHotKey call owned by the control window.
        if unsafe {
            RegisterHotKey(Some(window), LAUNCHER_HOTKEY_ID, modifiers, hotkey.vk)
        }
        .is_ok()
        {
            REGISTERED_BACKUP_INDEX.store(index as u32 + 1, Ordering::SeqCst);
            return true;
        }
    }
    false
}

/// Labels the backup hotkey that is currently registered (falls back to the
/// preferred label when registration failed).
#[must_use]
pub fn registered_backup_hotkey_label() -> &'static str {
    let index = REGISTERED_BACKUP_INDEX.load(Ordering::SeqCst);
    if index == 0 {
        BACKUP_HOTKEY_CANDIDATES[0].label
    } else {
        BACKUP_HOTKEY_CANDIDATES
            .get(index as usize - 1)
            .map_or(BACKUP_HOTKEY_CANDIDATES[0].label, |hotkey| hotkey.label)
    }
}

/// Whether a fallback candidate (not the preferred Ctrl+Alt+Space) was used.
#[must_use]
pub fn backup_hotkey_used_fallback() -> bool {
    REGISTERED_BACKUP_INDEX.load(Ordering::SeqCst) > 1
}

/// Unregisters the backup launcher hotkey from `window`.
pub fn unregister_backup_hotkey(window: HWND) {
    REGISTERED_BACKUP_INDEX.store(0, Ordering::SeqCst);
    if !window.0.is_null() {
        // SAFETY: pairs with register_backup_hotkey.
        unsafe {
            let _ = UnregisterHotKey(Some(window), LAUNCHER_HOTKEY_ID);
        }
    }
}

fn other_modifier_down() -> bool {
    // SAFETY: plain async key-state queries.
    unsafe {
        [VK_CONTROL, VK_MENU, VK_SHIFT].iter().any(|vk| {
            (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0
        })
    }
}

fn foreground_is_fullscreen() -> bool {
    // SAFETY: read-only window/monitor queries with owned buffers.
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.0.is_null() || IsIconic(foreground).as_bool() {
            return false;
        }
        let mut class_buffer = [0u16; 64];
        let class_length = GetClassNameW(foreground, &mut class_buffer).max(0) as usize;
        let class_name = String::from_utf16_lossy(&class_buffer[..class_length.min(63)]);
        if matches!(
            class_name.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "MultitaskingViewFrame"
                | "ForegroundStaging"
                | "XamlExplorerHostIslandWindow"
                | "NeatPaneWindow"
                | "NeatPaneControl"
                | "NeatPane.LauncherPanel"
        ) {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(foreground, &mut rect).is_err() {
            return false;
        }
        let monitor = MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        let monitor_rect = info.rcMonitor;
        rect.left <= monitor_rect.left
            && rect.top <= monitor_rect.top
            && rect.right >= monitor_rect.right
            && rect.bottom >= monitor_rect.bottom
    }
}

unsafe extern "system" fn keyboard_hook_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code < 0 || !HOOK_ENABLED.load(Ordering::Relaxed) {
        // SAFETY: forwarding to the next hook unchanged.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let message = wparam.0 as u32;
    let down = match message {
        WM_KEYDOWN | WM_SYSKEYDOWN => true,
        WM_KEYUP | WM_SYSKEYUP => false,
        _ => return unsafe { CallNextHookEx(None, code, wparam, lparam) },
    };
    if lparam.0 == 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    // SAFETY: low-level keyboard hook lparam points to KBDLLHOOKSTRUCT.
    let keyboard = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let vk = keyboard.vkCode;
    let is_win = matches!(vk, VK_LWIN_CODE | VK_RWIN_CODE);
    if !is_win && (!down || !STATE.with(|cell| cell.borrow().is_tracking())) {
        // Fast path: unrelated input while no Win key is being tracked.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    let injected =
        (keyboard.flags & KBDLLHOOKSTRUCT_FLAGS(LLKHF_INJECTED_FLAG)) != KBDLLHOOKSTRUCT_FLAGS(0);
    let now_ms = u64::from(unsafe { GetTickCount() });
    let fullscreen = if is_win && !down && !injected {
        STATE.with(|cell| cell.borrow().is_tracking()) && foreground_is_fullscreen()
    } else {
        false
    };
    let input = WinKeyInput {
        vk,
        down,
        injected,
        other_modifier_down: if is_win && down && !injected {
            other_modifier_down()
        } else {
            false
        },
        fullscreen_foreground: fullscreen,
        now_ms,
    };
    let decision = STATE.with(|cell| cell.borrow_mut().on_event(input));
    if decision == WinKeyDecision::InterceptOpen {
        let target = HOOK_TARGET_HWND.load(Ordering::SeqCst);
        if target != 0 {
            // SAFETY: posts to the live control window; the message carries no
            // pointers and is handled on the main UI thread.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(target as *mut c_void)),
                    WM_WIN_KEY_LAUNCHER,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
        return LRESULT(1);
    }
    // SAFETY: forwarding to the next hook unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(vk: u32, down: bool, now_ms: u64) -> WinKeyInput {
        WinKeyInput::key(vk, down, now_ms)
    }

    #[test]
    fn lone_win_tap_intercepts_on_key_up() {
        let mut state = WinKeyState::new();
        assert_eq!(
            state.on_event(input(VK_LWIN_CODE, true, 100)),
            WinKeyDecision::Pass
        );
        assert_eq!(
            state.on_event(input(VK_LWIN_CODE, false, 180)),
            WinKeyDecision::InterceptOpen
        );
        assert!(!state.is_tracking());
    }

    #[test]
    fn right_win_tap_is_supported() {
        let mut state = WinKeyState::new();
        assert_eq!(state.on_event(input(VK_RWIN_CODE, true, 0)), WinKeyDecision::Pass);
        assert_eq!(
            state.on_event(input(VK_RWIN_CODE, false, 50)),
            WinKeyDecision::InterceptOpen
        );
    }

    #[test]
    fn win_combination_passes_through() {
        let mut state = WinKeyState::new();
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 0)), WinKeyDecision::Pass);
        assert_eq!(state.on_event(input(0x45, true, 40)), WinKeyDecision::Pass); // E
        assert_eq!(state.on_event(input(0x45, false, 80)), WinKeyDecision::Pass);
        assert_eq!(
            state.on_event(input(VK_LWIN_CODE, false, 120)),
            WinKeyDecision::Pass
        );
        assert!(!state.is_tracking());
    }

    #[test]
    fn modifier_held_before_win_disarms_interception() {
        let mut state = WinKeyState::new();
        let mut down = input(VK_LWIN_CODE, true, 0);
        down.other_modifier_down = true;
        assert_eq!(state.on_event(down), WinKeyDecision::Pass);
        assert_eq!(
            state.on_event(input(VK_LWIN_CODE, false, 60)),
            WinKeyDecision::Pass
        );
    }

    #[test]
    fn modifier_pressed_during_win_hold_disarms_interception() {
        let mut state = WinKeyState::new();
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 0)), WinKeyDecision::Pass);
        assert_eq!(state.on_event(input(VK_SHIFT.0 as u32, true, 20)), WinKeyDecision::Pass);
        assert_eq!(
            state.on_event(input(VK_LWIN_CODE, false, 70)),
            WinKeyDecision::Pass
        );
    }

    #[test]
    fn auto_repeat_does_not_break_single_tap() {
        let mut state = WinKeyState::new();
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 0)), WinKeyDecision::Pass);
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 30)), WinKeyDecision::Pass);
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 60)), WinKeyDecision::Pass);
        assert_eq!(
            state.on_event(input(VK_LWIN_CODE, false, 90)),
            WinKeyDecision::InterceptOpen
        );
    }

    #[test]
    fn both_win_keys_held_is_a_combination() {
        let mut state = WinKeyState::new();
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 0)), WinKeyDecision::Pass);
        assert_eq!(state.on_event(input(VK_RWIN_CODE, true, 20)), WinKeyDecision::Pass);
        assert_eq!(state.on_event(input(VK_RWIN_CODE, false, 40)), WinKeyDecision::Pass);
        assert_eq!(state.on_event(input(VK_LWIN_CODE, false, 60)), WinKeyDecision::Pass);
    }

    #[test]
    fn injected_tap_is_ignored() {
        let mut state = WinKeyState::new();
        let mut down = input(VK_LWIN_CODE, true, 0);
        down.injected = true;
        let mut up = input(VK_LWIN_CODE, false, 40);
        up.injected = true;
        assert_eq!(state.on_event(down), WinKeyDecision::Pass);
        assert_eq!(state.on_event(up), WinKeyDecision::Pass);
    }

    #[test]
    fn injected_key_while_tracking_disarms() {
        let mut state = WinKeyState::new();
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 0)), WinKeyDecision::Pass);
        let mut injected = input(0x41, true, 20);
        injected.injected = true;
        assert_eq!(state.on_event(injected), WinKeyDecision::Pass);
        assert_eq!(state.on_event(input(VK_LWIN_CODE, false, 40)), WinKeyDecision::Pass);
    }

    #[test]
    fn fullscreen_foreground_passes_the_win_tap_through() {
        let mut state = WinKeyState::new();
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 0)), WinKeyDecision::Pass);
        let mut up = input(VK_LWIN_CODE, false, 60);
        up.fullscreen_foreground = true;
        assert_eq!(state.on_event(up), WinKeyDecision::Pass);
        assert!(!state.is_tracking());
    }

    #[test]
    fn stale_hold_times_out_and_resets() {
        let mut state = WinKeyState::new();
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 0)), WinKeyDecision::Pass);
        assert_eq!(
            state.on_event(input(VK_LWIN_CODE, false, WIN_KEY_MAX_HOLD_MS + 1)),
            WinKeyDecision::Pass
        );
        assert!(!state.is_tracking());
    }

    #[test]
    fn reset_clears_tracked_state() {
        let mut state = WinKeyState::new();
        assert_eq!(state.on_event(input(VK_LWIN_CODE, true, 0)), WinKeyDecision::Pass);
        state.reset();
        assert!(!state.is_tracking());
        assert_eq!(
            state.on_event(input(VK_LWIN_CODE, false, 20)),
            WinKeyDecision::Pass
        );
    }

    #[test]
    fn unpaired_win_up_passes_through() {
        let mut state = WinKeyState::new();
        assert_eq!(
            state.on_event(input(VK_LWIN_CODE, false, 0)),
            WinKeyDecision::Pass
        );
    }
}
