//! Background hardware telemetry providers for the top status bar.
//!
//! Each provider runs on its own lightweight thread, publishes into an
//! isolated `ProviderCell`, and degrades independently: a failed or stale
//! sample never blocks the UI thread and is rendered as a placeholder.

pub mod format;
pub mod hub;
pub mod providers;

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

/// Lower bound for every provider sampling period.
pub const MIN_INTERVAL_MS: u64 = 150;

/// Latest sample state for one provider.
pub struct SampleState<T> {
    pub value: Option<T>,
    pub updated_at: Option<Instant>,
    pub error: Option<String>,
}

/// Shared cell written by a provider thread and read by the UI thread.
pub struct ProviderCell<T> {
    state: Mutex<SampleState<T>>,
    on_dirty: Arc<dyn Fn() + Send + Sync>,
}

impl<T> ProviderCell<T> {
    pub fn new(on_dirty: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            state: Mutex::new(SampleState {
                value: None,
                updated_at: None,
                error: None,
            }),
            on_dirty,
        }
    }

    pub fn publish(&self, result: Result<T, String>, now: Instant) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match result {
                Ok(value) => {
                    state.value = Some(value);
                    state.error = None;
                }
                Err(message) => {
                    state.error = Some(message);
                }
            }
            state.updated_at = Some(now);
        }
        (self.on_dirty)();
    }
}

/// Stops the provider thread and allows changing its sampling period.
pub struct ProviderControl {
    stop: Arc<(Mutex<bool>, Condvar)>,
    interval_ms: Arc<AtomicU64>,
    join: Option<JoinHandle<()>>,
}

impl ProviderControl {
    pub fn set_interval_ms(&self, ms: u64) {
        self.interval_ms
            .store(ms.max(MIN_INTERVAL_MS), Ordering::Relaxed);
        let (lock, cvar) = &*self.stop;
        if let Ok(guard) = lock.lock() {
            drop(guard);
        }
        cvar.notify_all();
    }

    pub fn stop(&mut self) {
        if let Some(join) = self.join.take() {
            let (lock, cvar) = &*self.stop;
            if let Ok(mut stop) = lock.lock() {
                *stop = true;
                cvar.notify_all();
            }
            let _ = join.join();
        }
    }
}

impl Drop for ProviderControl {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) fn stop_requested(stop: &(Mutex<bool>, Condvar)) -> bool {
    let guard = stop.0.lock().unwrap_or_else(|e| e.into_inner());
    *guard
}

/// Waits until `deadline` in short slices so that stop requests are observed
/// within 250 ms without busy polling.
pub(crate) fn wait_until(stop: &(Mutex<bool>, Condvar), deadline: Instant) {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        let wait = (deadline - now).min(Duration::from_millis(250));
        let guard = stop.0.lock().unwrap_or_else(|e| e.into_inner());
        if *guard {
            return;
        }
        let _ = stop.1.wait_timeout(guard, wait).unwrap_or_else(|e| e.into_inner());
    }
}

/// Spawns a provider thread that samples on a fixed interval with exponential
/// backoff after failures and panic isolation.
pub fn spawn_provider<T, F>(
    name: &'static str,
    initial_interval_ms: u64,
    cell: Arc<ProviderCell<T>>,
    mut sample: F,
) -> ProviderControl
where
    T: Clone + Send + 'static,
    F: FnMut() -> Result<T, String> + Send + 'static,
{
    let stop = Arc::new((Mutex::new(false), Condvar::new()));
    let interval_ms = Arc::new(AtomicU64::new(initial_interval_ms.max(MIN_INTERVAL_MS)));
    let stop_thread = Arc::clone(&stop);
    let interval_thread = Arc::clone(&interval_ms);
    let join = std::thread::Builder::new()
        .name(format!("np-telemetry-{name}"))
        .spawn(move || {
            let mut failures = 0u32;
            let mut next_tick = Instant::now();
            let mut last_error: Option<String> = None;
            loop {
                let interval = Duration::from_millis(interval_thread.load(Ordering::Relaxed));
                let now = Instant::now();
                if now < next_tick {
                    wait_until(&stop_thread, next_tick);
                    if stop_requested(&stop_thread) {
                        break;
                    }
                    continue;
                }
                if stop_requested(&stop_thread) {
                    break;
                }
                let started = Instant::now();
                let result =
                    std::panic::catch_unwind(AssertUnwindSafe(|| sample()));
                let elapsed = started.elapsed();
                let sampled_at = Instant::now();
                match result {
                    Ok(Ok(value)) => {
                        failures = 0;
                        if last_error.take().is_some() {
                            write_diagnostic_log_entry(
                                &format!("Island telemetry provider {name} recovered"),
                                DiagnosticLogLevel::Info,
                            );
                        }
                        cell.publish(Ok(value), sampled_at);
                        next_tick = sampled_at + interval;
                    }
                    Ok(Err(message)) => {
                        failures = failures.saturating_add(1);
                        let changed = last_error.as_deref() != Some(message.as_str());
                        if changed {
                            write_diagnostic_log_entry(
                                &format!("Island telemetry provider {name} failed: {message}"),
                                DiagnosticLogLevel::Warning,
                            );
                            last_error = Some(message.clone());
                        }
                        cell.publish(Err(message), sampled_at);
                        let factor = 1u32 << failures.min(4);
                        let backoff = (interval * factor).min(Duration::from_secs(30));
                        next_tick = sampled_at + backoff;
                    }
                    Err(_) => {
                        failures = failures.saturating_add(1);
                        let message = "provider panicked".to_owned();
                        if last_error.as_deref() != Some(message.as_str()) {
                            write_diagnostic_log_entry(
                                &format!("Island telemetry provider {name} panicked"),
                                DiagnosticLogLevel::Error,
                            );
                            last_error = Some(message.clone());
                        }
                        cell.publish(Err(message), sampled_at);
                        next_tick = sampled_at + interval;
                    }
                }
                if !elapsed.is_zero() && elapsed > interval / 2 {
                    write_diagnostic_log_entry(
                        &format!("Island telemetry provider {name} slow: {elapsed:?}"),
                        DiagnosticLogLevel::Warning,
                    );
                }
            }
        })
        .expect("spawn telemetry provider");
    ProviderControl {
        stop,
        interval_ms,
        join: Some(join),
    }
}

/// Non-blocking UI read: returns `None` when the cell is busy, errored, or
/// older than `3 * interval + 500 ms` so the caller draws a placeholder.
pub fn read_fresh<T: Clone>(cell: &ProviderCell<T>, interval_ms: u64) -> Option<T> {
    let state = cell.state.try_lock().ok()?;
    let value = state.value.as_ref()?.clone();
    if state.error.is_some() {
        return None;
    }
    let updated = state.updated_at?;
    let stale_after =
        Duration::from_millis(interval_ms.saturating_mul(3).saturating_add(500));
    (updated.elapsed() <= stale_after).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn read_fresh_returns_stale_none_when_expired() {
        let cell: Arc<ProviderCell<u32>> = Arc::new(ProviderCell::new(Arc::new(|| {})));
        cell.publish(Ok(42), Instant::now() - Duration::from_secs(10));
        assert_eq!(read_fresh(&cell, 500), None);
    }

    #[test]
    fn read_fresh_returns_value_after_publish() {
        let cell: Arc<ProviderCell<u32>> = Arc::new(ProviderCell::new(Arc::new(|| {})));
        cell.publish(Ok(7), Instant::now());
        assert_eq!(read_fresh(&cell, 500), Some(7));
        cell.publish(Err("boom".into()), Instant::now());
        assert_eq!(read_fresh(&cell, 500), None);
    }

    #[test]
    fn provider_reports_panic_and_keeps_thread_alive() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_thread = Arc::clone(&calls);
        let notified = Arc::new(AtomicUsize::new(0));
        let notified_thread = Arc::clone(&notified);
        let cell = Arc::new(ProviderCell::new(Arc::new(move || {
            notified_thread.fetch_add(1, Ordering::Relaxed);
        })));
        let cell_thread = Arc::clone(&cell);
        let mut control = spawn_provider(
            "test-panic",
            MIN_INTERVAL_MS,
            cell_thread,
            move || {
                let count = calls_thread.fetch_add(1, Ordering::Relaxed);
                if count == 0 {
                    panic!("injected failure");
                }
                Ok(count as u32)
            },
        );
        std::thread::sleep(Duration::from_millis(600));
        let state = cell.state.lock().unwrap();
        assert!(state.error.is_none(), "provider should recover after panic");
        assert!(matches!(state.value, Some(value) if value >= 1));
        drop(state);
        control.stop();
        assert!(notified.load(Ordering::Relaxed) >= 2);
    }
}
