//! Per-monitor VBlank frame pacer for the Dynamic Island.
//!
//! The UI timer (`SetTimer`) is quantised to the default 15.6 ms Windows tick
//! and can drift against the display refresh. Animation frames that actually
//! need per-frame stepping are therefore driven by a small background thread
//! that waits on the DXGI output matching the island window's monitor
//! (`IDXGIOutput::WaitForVBlank`) and posts one coalesced custom message to
//! the island window. When no DXGI output can be resolved (remote session,
//! odd virtual display) the thread degrades to `DwmFlush`, then a short sleep.
//!
//! The thread is parked on a condition variable while no animation needs the
//! high-rate cadence, so an idle island costs no periodic wakeups. A single
//! pending latch coalesces messages if the UI thread is busy, matching the
//! island's "one dirty frame at a time" presenter.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput,
};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

struct ClockState {
    running: bool,
    active: bool,
}

struct Shared {
    state: Mutex<ClockState>,
    wake: Condvar,
    pending: AtomicBool,
    posted_frames: std::sync::atomic::AtomicU64,
}

impl Shared {
    fn new() -> Self {
        Self {
            state: Mutex::new(ClockState {
                running: true,
                active: false,
            }),
            wake: Condvar::new(),
            pending: AtomicBool::new(false),
            posted_frames: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn is_active(&self) -> bool {
        self.state
            .lock()
            .map(|state| state.running && state.active)
            .unwrap_or(false)
    }
}

/// How the frame thread is currently paced. Exposed for diagnostics/tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramePacingMode {
    /// Waiting for the monitor's VBlank via DXGI.
    VBlank,
    /// DWM composition heartbeat fallback.
    DwmFlush,
    /// Fixed ~8 ms fallback when neither display API is available.
    SleepFallback,
}

/// Owns the background VBlank thread. Dropping it stops and joins the thread.
pub struct FrameClock {
    shared: Option<Arc<Shared>>,
    thread: Option<JoinHandle<()>>,
    target_hwnd: isize,
    message: u32,
}

impl Default for FrameClock {
    fn default() -> Self {
        Self {
            shared: None,
            thread: None,
            target_hwnd: 0,
            message: 0,
        }
    }
}

impl FrameClock {
    /// Starts the thread for `hwnd` if it is not already running for it.
    pub fn start(&mut self, hwnd: HWND, message: u32) {
        let raw = hwnd.0 as isize;
        if raw == 0 || message == 0 {
            return;
        }
        if self.thread.is_some() && self.target_hwnd == raw && self.message == message {
            return;
        }
        self.stop();
        let shared = Arc::new(Shared::new());
        let thread_shared = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("np-island-vblank".to_owned())
            .spawn(move || frame_thread(thread_shared, raw, message));
        match spawned {
            Ok(thread) => {
                self.shared = Some(shared);
                self.thread = Some(thread);
                self.target_hwnd = raw;
                self.message = message;
            }
            Err(_) => {
                self.shared = None;
                self.thread = None;
                self.target_hwnd = 0;
                self.message = 0;
            }
        }
    }

    /// Stops and joins the thread. Safe to call more than once.
    pub fn stop(&mut self) {
        if let Some(shared) = self.shared.take() {
            if let Ok(mut state) = shared.state.lock() {
                state.running = false;
                state.active = false;
            }
            shared.wake.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.target_hwnd = 0;
        self.message = 0;
    }

    /// Parks/unparks VBlank waits without tearing down the thread.
    pub fn set_active(&self, active: bool) {
        let Some(shared) = self.shared.as_ref() else {
            return;
        };
        let Ok(mut state) = shared.state.lock() else {
            return;
        };
        if state.active == active {
            return;
        }
        state.active = active;
        if active {
            shared.wake.notify_all();
        }
    }

    /// Marks the previously posted frame message as handled so the next
    /// VBlank may post a new one. Called from the island UI thread.
    pub fn consume(&self) {
        if let Some(shared) = self.shared.as_ref() {
            shared.pending.store(false, Ordering::Release);
        }
    }

    /// Number of frame messages successfully posted since `start`.
    pub fn posted_frames(&self) -> u64 {
        self.shared
            .as_ref()
            .map(|shared| shared.posted_frames.load(Ordering::Relaxed))
            .unwrap_or(0)
    }
}

impl Drop for FrameClock {
    fn drop(&mut self) {
        self.stop();
    }
}

fn frame_thread(shared: Arc<Shared>, hwnd_raw: isize, message: u32) {
    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    let mut output: Option<IDXGIOutput> = None;
    let mut ticks_until_refresh = 0u32;

    loop {
        // Park cheaply while the island does not need animation frames.
        {
            let Ok(mut state) = shared.state.lock() else {
                return;
            };
            loop {
                if !state.running {
                    return;
                }
                if state.active {
                    break;
                }
                let Ok(next) = shared.wake.wait(state) else {
                    return;
                };
                state = next;
            }
        }

        if ticks_until_refresh == 0 {
            output = resolve_output_for_window(hwnd);
            ticks_until_refresh = 120;
        }
        ticks_until_refresh = ticks_until_refresh.saturating_sub(1);

        let _mode = wait_for_frame(&mut output);
        if !shared.is_active() {
            continue;
        }
        // Coalesce: never queue more than one pending frame message.
        if shared.pending.swap(true, Ordering::AcqRel) {
            continue;
        }
        // SAFETY: hwnd is owned by the UI thread and may have been destroyed;
        // PostMessageW simply fails in that case and clears the latch.
        let posted = unsafe {
            PostMessageW(
                Some(hwnd),
                message,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            )
        }
        .is_ok();
        if posted {
            shared.posted_frames.fetch_add(1, Ordering::Relaxed);
        } else {
            shared.pending.store(false, Ordering::Release);
            // Window may be going away; avoid a hot spin until stopped.
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}

fn wait_for_frame(output: &mut Option<IDXGIOutput>) -> FramePacingMode {
    if let Some(monitor_output) = output.as_ref() {
        // SAFETY: monitor_output is a live DXGI output for this monitor.
        if unsafe { monitor_output.WaitForVBlank() }.is_ok() {
            return FramePacingMode::VBlank;
        }
        // Output disappeared (display topology change): refresh next round.
        *output = None;
    }
    // SAFETY: DwmFlush has no pointer arguments.
    if unsafe { DwmFlush() }.is_ok() {
        return FramePacingMode::DwmFlush;
    }
    std::thread::sleep(Duration::from_millis(8));
    FramePacingMode::SleepFallback
}

fn resolve_output_for_window(hwnd: HWND) -> Option<IDXGIOutput> {
    // SAFETY: plain monitor lookup for a live (or just-destroyed) window.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    resolve_output_for_monitor(monitor)
}

fn resolve_output_for_monitor(monitor: HMONITOR) -> Option<IDXGIOutput> {
    if monitor.0.is_null() {
        return None;
    }
    // SAFETY: creates a DXGI 1.1 factory; failure falls back to DwmFlush.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    let mut adapter_index = 0u32;
    loop {
        // SAFETY: enumeration stops when DXGI returns NOT_FOUND.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(adapter_index) }) else {
            break;
        };
        adapter_index = adapter_index.saturating_add(1);
        let mut output_index = 0u32;
        loop {
            // SAFETY: adapter is live; EnumOutputs stops at NOT_FOUND.
            let Ok(output) = (unsafe { adapter.EnumOutputs(output_index) }) else {
                break;
            };
            output_index = output_index.saturating_add(1);
            // SAFETY: output is live.
            let Ok(desc) = (unsafe { output.GetDesc() }) else {
                continue;
            };
            if desc.AttachedToDesktop.as_bool() && desc.Monitor == monitor {
                return Some(output);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_clock_can_start_park_and_stop_without_a_window() {
        let mut clock = FrameClock::default();
        // Null HWND is rejected and leaves the clock stopped.
        clock.start(HWND::default(), 0x8000);
        clock.set_active(true);
        assert_eq!(clock.posted_frames(), 0);
        clock.consume();
        clock.stop();
        assert_eq!(clock.posted_frames(), 0);
    }

    #[test]
    fn frame_pacing_prefers_sleep_fallback_without_an_output() {
        // With no DXGI output the fallback must still return promptly and
        // without spinning at 100% CPU (DwmFlush or Sleep(8) path).
        let mut output = None;
        let mode = wait_for_frame(&mut output);
        assert!(matches!(
            mode,
            FramePacingMode::DwmFlush | FramePacingMode::SleepFallback
        ));
    }
}
