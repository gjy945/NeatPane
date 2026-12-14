//! Live system signals for the eight wallpaper rules.
//!
//! [`SystemStateProbe`] samples the foreground window, audio sessions, screen
//! saver and power state. [`RuleMonitor`] turns that snapshot into a
//! [`td_core::PlaybackDecision`] and applies it to the media worker only when
//! the decision changes.

use td_core::{PlaybackDecision, SystemState, WallpaperAction, WallpaperRule, WallpaperRules};

use crate::{MediaEngine, MediaError};

/// Polls the live system state used by the wallpaper rules.
///
/// Suspension is event-driven, so the probe always reports `suspended: false`;
/// [`RuleMonitor::set_suspended`] supplies it from power broadcasts.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemStateProbe;

impl RuleMonitor {
    /// Creates a monitor with the default rule policies.
    #[must_use]
    pub fn new(rules: WallpaperRules) -> Self {
        Self {
            rules,
            suspended: false,
            last: None,
        }
    }

    /// Returns the configured policies.
    #[must_use]
    pub fn rules(&self) -> &WallpaperRules {
        &self.rules
    }

    /// Replaces the policies; the next apply always reaches the worker.
    pub fn set_rules(&mut self, rules: WallpaperRules) {
        self.rules = rules;
        self.last = None;
    }

    /// Records a suspend/resume transition from the application.
    pub fn set_suspended(&mut self, suspended: bool) {
        if self.suspended != suspended {
            self.suspended = suspended;
            self.last = None;
        }
    }

    /// Samples the live system into a rule snapshot.
    #[must_use]
    pub fn snapshot(&self) -> SystemState {
        let mut state = SystemStateProbe::new().sample();
        state.suspended = self.suspended;
        state
    }

    /// Arbitrates the current snapshot.
    #[must_use]
    pub fn decision(&self) -> PlaybackDecision {
        self.rules.arbitrate(&self.snapshot())
    }

    /// Applies the current decision to the engine when it changed.
    ///
    /// Returns the decision that was applied, or `None` when the worker
    /// already reflects it. `Keep` resumes playback and unmutes, which is how a
    /// rule that has cleared restores the wallpaper.
    pub fn apply(&mut self, engine: &MediaEngine) -> Result<Option<PlaybackDecision>, MediaError> {
        let decision = self.decision();
        if self.apply_decision(&decision, engine)? {
            Ok(Some(decision))
        } else {
            Ok(None)
        }
    }

    /// Applies an explicit decision, used by tests and the settings preview.
    fn apply_decision(
        &mut self,
        decision: &PlaybackDecision,
        engine: &MediaEngine,
    ) -> Result<bool, MediaError> {
        let signature = (decision.action, decision.triggered.clone());
        if self.last.as_ref() == Some(&signature) {
            return Ok(false);
        }

        match decision.action {
            WallpaperAction::Keep => {
                engine.pause(false)?;
                engine.set_muted(false)?;
            }
            WallpaperAction::MuteOnly => {
                engine.pause(false)?;
                engine.set_muted(true)?;
            }
            WallpaperAction::Pause => {
                engine.set_muted(false)?;
                engine.pause(true)?;
            }
            WallpaperAction::Stop => {
                engine.stop()?;
            }
        }
        self.last = Some(signature);
        Ok(true)
    }
}

/// Live wallpaper rule monitor.
#[derive(Debug)]
pub struct RuleMonitor {
    rules: WallpaperRules,
    suspended: bool,
    last: Option<(WallpaperAction, Vec<WallpaperRule>)>,
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;

    use td_core::SystemState;
    use windows::core::{IUnknown, Interface, GUID};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::Media::Audio::{
        eConsole, eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2,
        IMMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
        IsWindowVisible, IsZoomed, SystemParametersInfoW, SPI_GETSCREENSAVERRUNNING,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    use super::SystemStateProbe;

    const MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);

    impl SystemStateProbe {
        /// Creates a probe.
        #[must_use]
        pub fn new() -> Self {
            Self
        }

        /// Samples all polled signals.
        #[must_use]
        pub fn sample(&self) -> SystemState {
            let foreground = {
                // SAFETY: returns the current foreground window or null.
                unsafe { GetForegroundWindow() }
            };
            let foreground_owned = foreground_is_external(foreground);
            let (on_battery, battery_saver) = power_state();

            SystemState {
                foreground_window: foreground_owned,
                // SAFETY: `foreground` is a window handle or null; `IsZoomed`
                // accepts null and reports zero.
                maximized: foreground_owned && unsafe { IsZoomed(foreground) }.as_bool(),
                // SAFETY: the handle may be null; the helper checks visibility.
                fullscreen: foreground_owned && is_fullscreen(foreground),
                other_audio: another_app_playing_audio(),
                suspended: false,
                screen_saver: screen_saver_running(),
                on_battery,
                battery_saver,
            }
        }
    }

    /// Returns whether the foreground window belongs to another application and
    /// is not the desktop or taskbar.
    fn foreground_is_external(hwnd: HWND) -> bool {
        if hwnd.0.is_null() {
            return false;
        }
        let mut process = 0u32;
        // SAFETY: `process` is a valid out-pointer for the call.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
        if process == std::process::id() {
            return false;
        }

        let mut class = [0u16; 256];
        // SAFETY: the buffer is valid for its length.
        let length = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        !matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        )
    }

    fn is_fullscreen(hwnd: HWND) -> bool {
        // SAFETY: the handle may be null; `IsWindowVisible` accepts null.
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return false;
        }
        let mut rect = RECT::default();
        // SAFETY: `rect` is a valid out-pointer.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return false;
        }
        // SAFETY: the handle is live; the nearest monitor is always returned.
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT::default(),
            rcWork: RECT::default(),
            dwFlags: 0,
        };
        // SAFETY: `info` has the correct size and the monitor is live.
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return false;
        }
        rect.left <= info.rcMonitor.left
            && rect.top <= info.rcMonitor.top
            && rect.right >= info.rcMonitor.right
            && rect.bottom >= info.rcMonitor.bottom
    }

    fn screen_saver_running() -> bool {
        let mut running = 0i32;
        // SAFETY: the out-pointer is a BOOL-sized integer for this action.
        let result = unsafe {
            SystemParametersInfoW(
                SPI_GETSCREENSAVERRUNNING,
                0,
                Some((&mut running as *mut i32).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        result.is_ok() && running != 0
    }

    fn power_state() -> (bool, bool) {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: `status` is a valid out-structure.
        if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
            return (false, false);
        }
        (status.ACLineStatus == 0, status.SystemStatusFlag & 1 != 0)
    }

    /// Returns whether an audio session other than this process is active.
    ///
    /// Session enumeration needs COM; when the caller has not initialized it,
    /// the probe reports no audio rather than failing.
    fn another_app_playing_audio() -> bool {
        // SAFETY: COM object construction is confined to this function; every
        // failure path falls back to `false`.
        unsafe {
            let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(
                &MM_DEVICE_ENUMERATOR,
                None::<&IUnknown>,
                CLSCTX_ALL,
            ) else {
                return false;
            };
            let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
                return false;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                return false;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                return false;
            };
            let Ok(count) = sessions.GetCount() else {
                return false;
            };

            let own = std::process::id();
            for index in 0..count {
                let Ok(control) = sessions.GetSession(index) else {
                    continue;
                };
                if control.GetState().ok() != Some(AudioSessionStateActive) {
                    continue;
                }
                let Ok(details) = control.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                match details.GetProcessId() {
                    Ok(process) if process != own && process != 0 && process != 4 => return true,
                    _ => {}
                }
            }
            false
        }
    }
}

#[cfg(not(windows))]
impl SystemStateProbe {
    /// Creates a probe.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// No platform signals are available.
    #[must_use]
    pub fn sample(&self) -> SystemState {
        SystemState::default()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    use td_core::{PlaybackDecision, WallpaperAction, WallpaperRule, WallpaperRules};

    use super::RuleMonitor;
    use crate::{MediaBackend, MediaEngine, MediaError};

    struct RecordingBackend {
        log: mpsc::Sender<String>,
    }

    impl MediaBackend for RecordingBackend {
        fn load(&mut self, _path: &Path) -> Result<(), MediaError> {
            Ok(())
        }

        fn pause(&mut self, paused: bool) {
            let _ = self.log.send(format!("pause:{paused}"));
        }

        fn stop(&mut self) -> Result<(), MediaError> {
            let _ = self.log.send("stop".into());
            Ok(())
        }

        fn set_volume(&mut self, _volume: f32) {}

        fn set_muted(&mut self, muted: bool) {
            let _ = self.log.send(format!("muted:{muted}"));
        }
    }

    fn engine() -> (MediaEngine, mpsc::Receiver<String>) {
        let (log, received) = mpsc::channel();
        let engine = MediaEngine::spawn_with(RecordingBackend { log }).expect("worker");
        (engine, received)
    }

    fn decision(action: WallpaperAction) -> PlaybackDecision {
        PlaybackDecision {
            action,
            triggered: vec![WallpaperRule::Fullscreen],
        }
    }

    #[test]
    fn decisions_reach_the_worker_once() {
        let (engine, events) = engine();
        let mut monitor = RuleMonitor::new(WallpaperRules::default());

        assert!(monitor
            .apply_decision(&decision(WallpaperAction::Pause), &engine)
            .expect("pause"));
        assert_eq!(
            events.recv_timeout(Duration::from_secs(1)).ok().as_deref(),
            Some("muted:false")
        );
        assert_eq!(
            events.recv_timeout(Duration::from_secs(1)).ok().as_deref(),
            Some("pause:true")
        );

        assert!(!monitor
            .apply_decision(&decision(WallpaperAction::Pause), &engine)
            .expect("repeat"));

        assert!(monitor
            .apply_decision(&decision(WallpaperAction::Stop), &engine)
            .expect("stop"));
        assert_eq!(
            events.recv_timeout(Duration::from_secs(1)).ok().as_deref(),
            Some("stop")
        );
    }

    #[test]
    fn keep_restores_playback_and_unmutes() {
        let (engine, events) = engine();
        let mut monitor = RuleMonitor::new(WallpaperRules::default());

        assert!(monitor
            .apply_decision(&decision(WallpaperAction::Keep), &engine)
            .expect("keep"));
        assert_eq!(
            events.recv_timeout(Duration::from_secs(1)).ok().as_deref(),
            Some("pause:false")
        );
        assert_eq!(
            events.recv_timeout(Duration::from_secs(1)).ok().as_deref(),
            Some("muted:false")
        );
    }
}
