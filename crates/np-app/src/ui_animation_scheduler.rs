//! Port of the legacy `src/ui_animation_scheduler.h/.cpp`.
//!
//! Unified UI-thread frame and timer deadline scheduler. Callbacks always run
//! on the UI thread; the waitable timer only wakes the message loop.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, EnumDisplaySettingsExW, GetMonitorInfoW, DEVMODEW,
    ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS, HDC, HMONITOR, MONITORINFO,
    MONITORINFOEXW,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    CancelWaitableTimer, CreateWaitableTimerExW, CreateWaitableTimerW, SetWaitableTimer,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};

use crate::ui_animation_scheduler_rules::{
    advance_repeating_deadline, clamp_target_refresh, missed_frame_count, next_frame_deadline,
    recovery_window_satisfied, reduce_adaptive_divisor, MINIMUM_REFRESH_HZ,
};

/// Opaque scheduler token.
pub type UiScheduleToken = u64;

/// Surface an animation frame belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAnimationSurface {
    Desktop,
    FloatingDock,
    QuickNavigation,
    Popup,
    WindowTransition,
    Count,
}

/// Snapshot of scheduler diagnostics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiAnimationMetricsSnapshot {
    pub enabled: bool,
    pub target_refresh_hz: f64,
    pub effective_refresh_hz: f64,
    pub requested_frames: u64,
    pub delivered_frames: u64,
    pub skipped_frames: u64,
    pub active_animations: usize,
    pub active_timers: usize,
    pub frame_interval_p50_ms: f64,
    pub frame_interval_p95_ms: f64,
    pub frame_interval_p99_ms: f64,
    pub ui_work_p50_ms: f64,
    pub ui_work_p95_ms: f64,
    pub ui_work_p99_ms: f64,
    pub commit_p50_ms: f64,
    pub commit_p95_ms: f64,
    pub commit_p99_ms: f64,
}

type FrameCallback = Box<dyn FnMut(f64) -> bool>;
type TimerCallback = Box<dyn FnMut(UiScheduleToken)>;

struct FrameEntry {
    surface: UiAnimationSurface,
    callback: Rc<RefCell<FrameCallback>>,
}

struct TimerEntry {
    due_milliseconds: f64,
    interval_milliseconds: f64,
    repeating: bool,
    callback: Rc<RefCell<TimerCallback>>,
}

const METRIC_SAMPLE_CAPACITY: usize = 240;

/// UI-thread animation frame and component deadline scheduler.
pub struct UiAnimationScheduler {
    timer: Option<HANDLE>,
    next_token: UiScheduleToken,
    frame_entries: HashMap<UiScheduleToken, FrameEntry>,
    timer_entries: HashMap<UiScheduleToken, TimerEntry>,
    next_frame_milliseconds: f64,
    last_delivered_frame_milliseconds: f64,
    target_refresh_hz: f64,
    adaptive_divisor: u32,
    consecutive_over_budget_frames: u32,
    recovery_start_milliseconds: f64,
    last_presentation_milliseconds: f64,
    software_rendering: bool,
    diagnostics_enabled: bool,
    requested_frames: u64,
    delivered_frames: u64,
    skipped_frames: u64,
    frame_interval_samples: Vec<f64>,
    ui_work_samples: Vec<f64>,
    commit_samples: Vec<f64>,
}

impl Default for UiAnimationScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for UiAnimationScheduler {
    fn drop(&mut self) {
        self.shutdown();
    }
}

unsafe extern "system" fn accumulate_monitor_refresh_rate(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    parameter: LPARAM,
) -> windows::core::BOOL {
    let maximum = parameter.0 as *mut f64;
    let mut monitor_info = MONITORINFOEXW::default();
    monitor_info.monitorInfo.cbSize = core::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: MONITORINFOEXW starts with the MONITORINFO layout.
    if !unsafe {
        GetMonitorInfoW(
            monitor,
            &mut monitor_info as *mut MONITORINFOEXW as *mut MONITORINFO,
        )
    }
    .as_bool()
    {
        return windows::core::BOOL(1);
    }

    let mut mode = DEVMODEW {
        dmSize: core::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: device name is NUL-terminated inside the fixed-size buffer.
    let enumerated = unsafe {
        EnumDisplaySettingsExW(
            PCWSTR(monitor_info.szDevice.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut mode as *mut DEVMODEW,
            ENUM_DISPLAY_SETTINGS_FLAGS(0),
        )
    }
    .as_bool();
    if enumerated && mode.dmDisplayFrequency >= 30 && mode.dmDisplayFrequency <= 1000 {
        // SAFETY: `parameter` is the `&mut f64` passed by refresh_display_rate.
        let maximum = unsafe { &mut *maximum };
        *maximum = maximum.max(f64::from(mode.dmDisplayFrequency));
    }
    windows::core::BOOL(1)
}

impl UiAnimationScheduler {
    /// Creates an uninitialized scheduler.
    pub fn new() -> Self {
        Self {
            timer: None,
            next_token: 1,
            frame_entries: HashMap::new(),
            timer_entries: HashMap::new(),
            next_frame_milliseconds: 0.0,
            last_delivered_frame_milliseconds: 0.0,
            target_refresh_hz: 60.0,
            adaptive_divisor: 1,
            consecutive_over_budget_frames: 0,
            recovery_start_milliseconds: 0.0,
            last_presentation_milliseconds: 0.0,
            software_rendering: false,
            diagnostics_enabled: false,
            requested_frames: 0,
            delivered_frames: 0,
            skipped_frames: 0,
            frame_interval_samples: Vec::new(),
            ui_work_samples: Vec::new(),
            commit_samples: Vec::new(),
        }
    }

    /// Creates the waitable timer and initializes the display rate.
    pub fn initialize(&mut self) -> bool {
        if self.timer.is_some() {
            return true;
        }
        // SAFETY: unnamed waitable timer creation.
        let high_resolution = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        };
        let timer = match high_resolution {
            Ok(handle) if !handle.is_invalid() => Some(handle),
            _ => {
                // SAFETY: fallback unnamed auto-reset waitable timer.
                match unsafe { CreateWaitableTimerW(None, false, PCWSTR::null()) } {
                    Ok(handle) if !handle.is_invalid() => Some(handle),
                    _ => None,
                }
            }
        };
        let Some(timer) = timer else {
            return false;
        };
        self.timer = Some(timer);
        self.refresh_display_rate();
        true
    }

    /// Releases the waitable timer and cancels all scheduled work.
    pub fn shutdown(&mut self) {
        self.cancel_all();
        if let Some(timer) = self.timer.take() {
            // SAFETY: timer handle is owned by this scheduler.
            let _ = unsafe { CloseHandle(timer) };
        }
    }

    /// Waitable timer handle for the UI message loop.
    pub fn wait_handle(&self) -> HANDLE {
        self.timer.unwrap_or_default()
    }

    /// Whether any animation frames or timers are scheduled.
    pub fn has_scheduled_work(&self) -> bool {
        !self.frame_entries.is_empty() || !self.timer_entries.is_empty()
    }

    fn next_token(&mut self) -> UiScheduleToken {
        while self.next_token == 0
            || self.frame_entries.contains_key(&self.next_token)
            || self.timer_entries.contains_key(&self.next_token)
        {
            self.next_token = self.next_token.wrapping_add(1);
        }
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1);
        token
    }

    /// Registers a per-frame animation callback.
    pub fn start_animation(
        &mut self,
        surface: UiAnimationSurface,
        callback: Option<FrameCallback>,
    ) -> UiScheduleToken {
        let Some(callback) = callback else {
            return 0;
        };
        if self.timer.is_none() && !self.initialize() {
            return 0;
        }

        let token = self.next_token();
        self.frame_entries.insert(
            token,
            FrameEntry {
                surface,
                callback: Rc::new(RefCell::new(callback)),
            },
        );
        if self.frame_entries.len() == 1 {
            let now = Self::monotonic_milliseconds();
            self.next_frame_milliseconds = next_frame_deadline(
                now,
                self.last_presentation_milliseconds,
                self.effective_frame_interval_ms(),
            );
        }
        self.arm_next_wakeup();
        token
    }

    /// Schedules a repeating interval timer.
    pub fn schedule_interval(
        &mut self,
        interval_milliseconds: u32,
        callback: Option<TimerCallback>,
    ) -> UiScheduleToken {
        let Some(callback) = callback else {
            return 0;
        };
        if self.timer.is_none() && !self.initialize() {
            return 0;
        }

        let interval = f64::from(interval_milliseconds.max(1));
        let token = self.next_token();
        self.timer_entries.insert(
            token,
            TimerEntry {
                due_milliseconds: Self::monotonic_milliseconds() + interval,
                interval_milliseconds: interval,
                repeating: true,
                callback: Rc::new(RefCell::new(callback)),
            },
        );
        self.arm_next_wakeup();
        token
    }

    /// Schedules a one-shot timer.
    pub fn schedule_once(
        &mut self,
        delay_milliseconds: u32,
        callback: Option<TimerCallback>,
    ) -> UiScheduleToken {
        let Some(callback) = callback else {
            return 0;
        };
        if self.timer.is_none() && !self.initialize() {
            return 0;
        }

        let token = self.next_token();
        self.timer_entries.insert(
            token,
            TimerEntry {
                due_milliseconds: Self::monotonic_milliseconds()
                    + f64::from(delay_milliseconds),
                interval_milliseconds: 0.0,
                repeating: false,
                callback: Rc::new(RefCell::new(callback)),
            },
        );
        self.arm_next_wakeup();
        token
    }

    /// Cancels one frame or timer by token.
    pub fn cancel(&mut self, token: UiScheduleToken) {
        if token == 0 {
            return;
        }
        self.frame_entries.remove(&token);
        self.timer_entries.remove(&token);
        if self.frame_entries.is_empty() {
            self.next_frame_milliseconds = 0.0;
            self.last_delivered_frame_milliseconds = 0.0;
            self.consecutive_over_budget_frames = 0;
            self.recovery_start_milliseconds = 0.0;
            self.adaptive_divisor = 1;
        }
        self.arm_next_wakeup();
    }

    /// Cancels every scheduled frame and timer.
    pub fn cancel_all(&mut self) {
        self.frame_entries.clear();
        self.timer_entries.clear();
        self.next_frame_milliseconds = 0.0;
        self.last_delivered_frame_milliseconds = 0.0;
        self.last_presentation_milliseconds = 0.0;
        self.consecutive_over_budget_frames = 0;
        self.recovery_start_milliseconds = 0.0;
        self.adaptive_divisor = 1;
        if let Some(timer) = self.timer {
            // SAFETY: timer handle is valid while stored.
            let _ = unsafe { CancelWaitableTimer(timer) };
        }
    }

    /// Runs all due timers and, when due, one animation frame.
    pub fn dispatch_due(&mut self) {
        if self.timer.is_none() {
            return;
        }

        let now = Self::monotonic_milliseconds();
        let mut due_timers = Vec::with_capacity(self.timer_entries.len());
        for (&token, entry) in &self.timer_entries {
            if entry.due_milliseconds <= now + 0.05 {
                due_timers.push(token);
            }
        }

        for token in due_timers {
            let Some(entry) = self.timer_entries.get_mut(&token) else {
                continue;
            };
            let callback = Rc::clone(&entry.callback);
            if entry.repeating {
                let interval = entry.interval_milliseconds.max(1.0);
                entry.due_milliseconds =
                    advance_repeating_deadline(entry.due_milliseconds, interval, now);
            } else {
                self.timer_entries.remove(&token);
            }

            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (callback.borrow_mut())(token);
            }));
            if result.is_err() {
                self.cancel(token);
            }
        }

        if !self.frame_entries.is_empty() && now + 0.05 >= self.next_frame_milliseconds {
            let interval = self.effective_frame_interval_ms();
            let mut missed: u64 = 0;
            if self.next_frame_milliseconds > 0.0 && now > self.next_frame_milliseconds {
                missed = missed_frame_count(self.next_frame_milliseconds, now, interval);
                self.skipped_frames = self.skipped_frames.saturating_add(missed);
            }
            self.requested_frames = self
                .requested_frames
                .saturating_add(missed.saturating_add(1));

            if self.diagnostics_enabled && self.last_delivered_frame_milliseconds > 0.0 {
                Self::push_sample(
                    &mut self.frame_interval_samples,
                    now - self.last_delivered_frame_milliseconds,
                );
            }
            self.last_delivered_frame_milliseconds = now;
            self.last_presentation_milliseconds = now;

            let mut frame_tokens = Vec::with_capacity(self.frame_entries.len());
            for &token in self.frame_entries.keys() {
                frame_tokens.push(token);
            }

            let work_start = Self::monotonic_milliseconds();
            for token in frame_tokens {
                let Some(entry) = self.frame_entries.get(&token) else {
                    continue;
                };
                let callback = Rc::clone(&entry.callback);
                let keep = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    (callback.borrow_mut())(now)
                }))
                .unwrap_or(false);
                if !keep {
                    self.frame_entries.remove(&token);
                }
            }
            let frame_work = Self::monotonic_milliseconds() - work_start;
            self.delivered_frames = self.delivered_frames.saturating_add(1);
            if self.diagnostics_enabled {
                Self::push_sample(&mut self.ui_work_samples, frame_work);
            }
            self.update_adaptive_rate(frame_work);

            if self.frame_entries.is_empty() {
                self.next_frame_milliseconds = 0.0;
                self.last_delivered_frame_milliseconds = 0.0;
            } else {
                let next_interval = self.effective_frame_interval_ms();
                self.next_frame_milliseconds += next_interval;
                while self.next_frame_milliseconds <= now {
                    self.next_frame_milliseconds += next_interval;
                }
            }
        }

        self.arm_next_wakeup();
    }

    /// Updates software-rendering state and re-evaluates the display rate.
    pub fn set_software_rendering(&mut self, software_rendering: bool) {
        self.software_rendering = software_rendering;
        self.refresh_display_rate();
    }

    /// Enumerates monitor refresh rates and resets adaptive pacing state.
    pub fn refresh_display_rate(&mut self) {
        let mut maximum = 0.0f64;
        // SAFETY: `maximum` outlives the synchronous enumeration callback.
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(accumulate_monitor_refresh_rate),
                LPARAM(&mut maximum as *mut f64 as isize),
            );
        }
        let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
        self.target_refresh_hz = clamp_target_refresh(maximum, self.software_rendering || remote);
        self.adaptive_divisor = 1;
        self.consecutive_over_budget_frames = 0;
        self.recovery_start_milliseconds = 0.0;
        self.last_presentation_milliseconds = 0.0;
        if !self.frame_entries.is_empty() {
            self.next_frame_milliseconds = Self::monotonic_milliseconds();
        }
        self.arm_next_wakeup();
    }

    /// Enables or disables diagnostics collection and resets counters.
    pub fn set_diagnostics_enabled(&mut self, enabled: bool) {
        self.diagnostics_enabled = enabled;
        self.frame_interval_samples.clear();
        self.ui_work_samples.clear();
        self.commit_samples.clear();
        self.requested_frames = 0;
        self.delivered_frames = 0;
        self.skipped_frames = 0;
    }

    /// Whether diagnostics are enabled.
    pub fn diagnostics_enabled(&self) -> bool {
        self.diagnostics_enabled
    }

    /// Returns a snapshot of scheduler metrics.
    pub fn metrics(&self) -> UiAnimationMetricsSnapshot {
        let mut result = UiAnimationMetricsSnapshot {
            enabled: self.diagnostics_enabled,
            target_refresh_hz: self.target_refresh_hz,
            effective_refresh_hz: 1000.0 / self.effective_frame_interval_ms(),
            requested_frames: self.requested_frames,
            delivered_frames: self.delivered_frames,
            skipped_frames: self.skipped_frames,
            active_animations: self.frame_entries.len(),
            active_timers: self.timer_entries.len(),
            ..Default::default()
        };
        if self.diagnostics_enabled {
            result.frame_interval_p50_ms = Self::percentile(&self.frame_interval_samples, 0.50);
            result.frame_interval_p95_ms = Self::percentile(&self.frame_interval_samples, 0.95);
            result.frame_interval_p99_ms = Self::percentile(&self.frame_interval_samples, 0.99);
            result.ui_work_p50_ms = Self::percentile(&self.ui_work_samples, 0.50);
            result.ui_work_p95_ms = Self::percentile(&self.ui_work_samples, 0.95);
            result.ui_work_p99_ms = Self::percentile(&self.ui_work_samples, 0.99);
            result.commit_p50_ms = Self::percentile(&self.commit_samples, 0.50);
            result.commit_p95_ms = Self::percentile(&self.commit_samples, 0.95);
            result.commit_p99_ms = Self::percentile(&self.commit_samples, 0.99);
        }
        result
    }

    /// Records one commit duration sample.
    pub fn record_commit_duration(&mut self, milliseconds: f64) {
        if self.diagnostics_enabled && milliseconds >= 0.0 {
            Self::push_sample(&mut self.commit_samples, milliseconds);
        }
    }

    /// Monotonic clock in milliseconds.
    pub fn monotonic_milliseconds() -> f64 {
        static FREQUENCY: OnceLock<i64> = OnceLock::new();
        let frequency = *FREQUENCY.get_or_init(|| {
            let mut value: i64 = 0;
            // SAFETY: writes one frequency value.
            unsafe {
                if QueryPerformanceFrequency(&mut value).is_ok() {
                    value
                } else {
                    0
                }
            }
        });
        let mut counter: i64 = 0;
        // SAFETY: writes one counter value.
        let queried = unsafe { QueryPerformanceCounter(&mut counter).is_ok() };
        if frequency <= 0 || !queried {
            return unsafe { GetTickCount64() } as f64;
        }
        counter as f64 * 1000.0 / frequency as f64
    }

    fn arm_next_wakeup(&self) {
        let Some(timer) = self.timer else {
            return;
        };

        let mut next = f64::INFINITY;
        if !self.frame_entries.is_empty() {
            next = self.next_frame_milliseconds;
        }
        for entry in self.timer_entries.values() {
            next = next.min(entry.due_milliseconds);
        }

        if !next.is_finite() {
            // SAFETY: timer handle is valid while stored.
            let _ = unsafe { CancelWaitableTimer(timer) };
            return;
        }

        let delay_milliseconds = (next - Self::monotonic_milliseconds()).max(0.0);
        let due: i64 = -(delay_milliseconds * 10000.0).ceil().max(1.0) as i64;
        // SAFETY: `due` is a valid relative due time for the waitable timer.
        let _ = unsafe { SetWaitableTimer(timer, &due as *const i64, 0, None, None, false) };
    }

    fn update_adaptive_rate(&mut self, frame_work_milliseconds: f64) {
        let now = Self::monotonic_milliseconds();
        let budget = self.effective_frame_interval_ms();
        if frame_work_milliseconds > budget {
            self.recovery_start_milliseconds = 0.0;
            self.consecutive_over_budget_frames =
                self.consecutive_over_budget_frames.saturating_add(1);
            if self.consecutive_over_budget_frames >= 3 {
                self.adaptive_divisor =
                    reduce_adaptive_divisor(self.target_refresh_hz, self.adaptive_divisor);
                self.consecutive_over_budget_frames = 0;
            }
            return;
        }

        self.consecutive_over_budget_frames = 0;
        if self.adaptive_divisor <= 1 || frame_work_milliseconds >= budget * 0.70 {
            self.recovery_start_milliseconds = 0.0;
            return;
        }

        if self.recovery_start_milliseconds <= 0.0 {
            self.recovery_start_milliseconds = now;
        } else if recovery_window_satisfied(
            now - self.recovery_start_milliseconds,
            frame_work_milliseconds,
            budget,
        ) {
            self.adaptive_divisor = (self.adaptive_divisor / 2).max(1);
            self.recovery_start_milliseconds = 0.0;
        }
    }

    fn effective_frame_interval_ms(&self) -> f64 {
        let effective_refresh = MINIMUM_REFRESH_HZ
            .max(self.target_refresh_hz / f64::from(self.adaptive_divisor.max(1)));
        1000.0 / effective_refresh
    }

    fn push_sample(samples: &mut Vec<f64>, value: f64) {
        if samples.len() >= METRIC_SAMPLE_CAPACITY {
            samples.remove(0);
        }
        samples.push(value);
    }

    fn percentile(samples: &[f64], percentile: f64) -> f64 {
        if samples.is_empty() {
            return 0.0;
        }
        let mut sorted = samples.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let position = percentile.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
        let lower = position.floor() as usize;
        let upper = position.ceil() as usize;
        let fraction = position - lower as f64;
        sorted[lower] + (sorted[upper] - sorted[lower]) * fraction
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn initialize_and_schedule_timer() {
        let mut scheduler = UiAnimationScheduler::new();
        assert!(scheduler.initialize());
        assert!(!scheduler.wait_handle().is_invalid());
        assert!(!scheduler.has_scheduled_work());

        let fired = Rc::new(Cell::new(0u64));
        let fired_clone = Rc::clone(&fired);
        let token = scheduler.schedule_once(
            0,
            Some(Box::new(move |token: UiScheduleToken| {
                fired_clone.set(token);
            })),
        );
        assert_ne!(token, 0);
        assert!(scheduler.has_scheduled_work());
        scheduler.dispatch_due();
        assert_eq!(fired.get(), token);
        assert!(!scheduler.has_scheduled_work());
        scheduler.shutdown();
        assert!(scheduler.wait_handle().is_invalid());
    }

    #[test]
    fn animation_frame_runs_and_stops_when_callback_returns_false() {
        let mut scheduler = UiAnimationScheduler::new();
        assert!(scheduler.initialize());
        let frames = Rc::new(Cell::new(0u32));
        let frames_clone = Rc::clone(&frames);
        let token = scheduler.start_animation(
            UiAnimationSurface::Desktop,
            Some(Box::new(move |_now| {
                frames_clone.set(frames_clone.get() + 1);
                false
            })),
        );
        assert_ne!(token, 0);
        scheduler.dispatch_due();
        assert_eq!(frames.get(), 1);
        assert_eq!(scheduler.metrics().active_animations, 0);
    }

    #[test]
    fn diagnostics_metrics_reset_and_percentile() {
        let mut scheduler = UiAnimationScheduler::new();
        scheduler.set_diagnostics_enabled(true);
        for value in [1.0, 4.0, 2.0, 3.0] {
            scheduler.record_commit_duration(value);
        }
        let metrics = scheduler.metrics();
        assert!(metrics.enabled);
        assert_eq!(metrics.target_refresh_hz, 60.0);
        assert!(metrics.commit_p50_ms >= 2.0 && metrics.commit_p50_ms <= 3.0);
        assert!((metrics.commit_p99_ms - 3.97).abs() < 1e-9);
        scheduler.set_diagnostics_enabled(false);
        let metrics = scheduler.metrics();
        assert_eq!(metrics.commit_p50_ms, 0.0);
    }

    #[test]
    fn cancel_resets_adaptive_state() {
        let mut scheduler = UiAnimationScheduler::new();
        scheduler.adaptive_divisor = 4;
        scheduler.cancel(0);
        assert_eq!(scheduler.adaptive_divisor, 4);
        scheduler.cancel(12345);
        assert_eq!(scheduler.adaptive_divisor, 1);
    }
}
