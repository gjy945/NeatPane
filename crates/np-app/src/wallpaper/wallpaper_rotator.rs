//! Port of the legacy `src/wallpaper/wallpaper_rotator.h/.cpp`.
//!
//! Timed wallpaper rotation (carousel): switches automatically between
//! candidate wallpapers at an interval, delivering the chosen path to the
//! caller's callback so rendering/application happens on the UI thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::data_paths::get_data_file_path;
use crate::json_value::parse_json;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

/// Rotation settings persisted to `NeatPane.wallpaperRotation.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperRotationSettings {
    /// Master switch.
    pub enabled: bool,
    /// Switch interval in minutes (minimum 1).
    pub interval_minutes: i32,
    /// Local folder wallpapers participate in rotation.
    pub include_local: bool,
    /// Downloaded store wallpapers participate in rotation.
    pub include_downloads: bool,
    /// Steam workshop videos participate in rotation.
    pub include_workshop: bool,
    /// 0 = sequential, 1 = random.
    pub order: i32,
    /// Last item index (sequential resume; -1 = not started).
    pub last_index: i32,
}

impl Default for WallpaperRotationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: 30,
            include_local: true,
            include_downloads: true,
            include_workshop: false,
            order: 0,
            last_index: -1,
        }
    }
}

/// One wallpaper candidate (absolute path + display name).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RotationCandidate {
    pub path: String,
    pub title: String,
}

/// Callback delivering the chosen candidate path on the rotation thread.
pub type RotationDeliverFn = Arc<dyn Fn(&str) + Send + Sync>;

struct RotatorState {
    settings: WallpaperRotationSettings,
    candidates: Vec<RotationCandidate>,
    deliver: Option<RotationDeliverFn>,
}

struct RotatorInner {
    mtx: Mutex<RotatorState>,
    cv: Condvar,
    running: AtomicBool,
    advance_requested: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl RotatorInner {
    fn apply_next<'a>(
        self: &'a Arc<Self>,
        mut guard: std::sync::MutexGuard<'a, RotatorState>,
    ) -> std::sync::MutexGuard<'a, RotatorState> {
        if guard.candidates.is_empty() || guard.deliver.is_none() {
            return guard;
        }

        let count = guard.candidates.len();
        let mut next = (guard.settings.last_index as isize as usize)
            .wrapping_add(1)
            .wrapping_add(count)
            % count;
        if guard.settings.order == 1 && count > 1 {
            // Random: avoid repeating the same item immediately.
            let seed = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos() as u64)
                .unwrap_or(0);
            // Simple pseudo-random generator (legacy used std::mt19937 seeded
            // from steady_clock).
            let mut state = (seed as u32) ^ 0x9E37_79B9;
            loop {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let pick = (state as usize) % count;
                if pick != guard.settings.last_index as isize as usize
                    || guard.settings.last_index < 0
                {
                    next = pick;
                    break;
                }
            }
        }

        let path = guard.candidates[next].path.clone();
        let title = guard.candidates[next].title.clone();
        let index = next as i32;
        guard.settings.last_index = index;

        let deliver = guard.deliver.clone();
        drop(guard);
        // Rotation thread only delivers the path; application (WorkerW/D3D)
        // runs on the UI thread.
        if let Some(deliver) = deliver {
            deliver(&path);
        }
        write_diagnostic_log_entry(
            &format!("[rotator] advance → {}", title),
            DiagnosticLogLevel::Info,
        );
        // Persist lastIndex (sequential resume after restart).
        let snapshot = self.mtx.lock().unwrap().settings.clone();
        let _ = WallpaperRotator::save_settings(&snapshot);
        self.mtx.lock().unwrap()
    }

    fn thread_loop(self: Arc<Self>) {
        let mut guard = self.mtx.lock().unwrap();
        while self.running.load(Ordering::SeqCst) {
            let minutes = guard.settings.interval_minutes.clamp(1, 24 * 60);
            let advanced = self.advance_requested.swap(false, Ordering::SeqCst);
            let predicate = |_: &mut RotatorState| {
                self.advance_requested.load(Ordering::SeqCst)
                    || !self.running.load(Ordering::SeqCst)
            };
            // Wait for the interval, an external advance request, or stop.
            let (next_guard, wait_result) = self
                .cv
                .wait_timeout_while(
                    guard,
                    Duration::from_secs(minutes as u64 * 60),
                    predicate,
                )
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard = next_guard;
            let timed_out = wait_result.timed_out();
            if !self.running.load(Ordering::SeqCst) {
                break;
            }
            if timed_out || advanced {
                guard = self.apply_next(guard);
            }
        }
    }
}

/// Wallpaper rotator (single-instance semantics per process).
pub struct WallpaperRotator {
    inner: Arc<RotatorInner>,
}

impl Default for WallpaperRotator {
    fn default() -> Self {
        Self::new()
    }
}

impl WallpaperRotator {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RotatorInner {
                mtx: Mutex::new(RotatorState {
                    settings: WallpaperRotationSettings::default(),
                    candidates: Vec::new(),
                    deliver: None,
                }),
                cv: Condvar::new(),
                running: AtomicBool::new(false),
                advance_requested: AtomicBool::new(false),
                thread: Mutex::new(None),
            }),
        }
    }

    /// Configures candidates and the application deliver callback (call
    /// before Start; may be updated while running). The callback runs on the
    /// rotation thread and must marshal the apply action to the UI thread.
    pub fn configure(
        &self,
        candidates: Vec<RotationCandidate>,
        deliver: Option<RotationDeliverFn>,
    ) {
        let mut state = self.inner.mtx.lock().unwrap();
        state.candidates = candidates;
        state.deliver = deliver;
    }

    /// Starts rotation (if already running, applies settings and resets
    /// timing).
    pub fn start(&self, settings: &WallpaperRotationSettings) {
        let mut state = self.inner.mtx.lock().unwrap();
        state.settings = settings.clone();
        state.settings.interval_minutes = state.settings.interval_minutes.clamp(1, 24 * 60);
        let was_running = self.inner.running.swap(true, Ordering::SeqCst);
        if !was_running {
            let inner = self.inner.clone();
            let handle = thread::spawn(move || inner.thread_loop());
            *self.inner.thread.lock().unwrap() = Some(handle);
        }
        drop(state);
        self.inner.cv.notify_all(); // wake up to apply the new interval
    }

    /// Stops the rotation thread (idempotent).
    pub fn stop(&self) {
        {
            let _state = self.inner.mtx.lock().unwrap();
            if !self.inner.running.swap(false, Ordering::SeqCst) {
                return;
            }
        }
        self.inner.cv.notify_all();
        let handle = self.inner.thread.lock().unwrap().take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    /// Whether rotation is running.
    pub fn is_running(&self) -> bool {
        self.inner.running.load(Ordering::SeqCst)
    }

    /// Immediately switches to the next candidate (tray "next" uses this).
    pub fn advance_now(&self) {
        {
            let _state = self.inner.mtx.lock().unwrap();
            self.inner.advance_requested.store(true, Ordering::SeqCst);
        }
        self.inner.cv.notify_all();
    }

    /// Snapshot of the current settings.
    pub fn settings(&self) -> WallpaperRotationSettings {
        self.inner.mtx.lock().unwrap().settings.clone()
    }

    /// Persistence path (`data/NeatPane.wallpaperRotation.json`).
    pub fn settings_path() -> String {
        get_data_file_path("NeatPane.wallpaperRotation.json")
            .to_string_lossy()
            .to_string()
    }

    /// Reads persisted settings (static, used directly by settings commands).
    pub fn load_settings(out: &mut WallpaperRotationSettings) -> bool {
        *out = WallpaperRotationSettings::default();
        let Ok(text) = std::fs::read_to_string(Self::settings_path()) else {
            return false;
        };
        if text.is_empty() {
            return false;
        }
        let Ok(root) = parse_json(&text) else {
            return false;
        };
        if !root.is_object() {
            return false;
        }
        if let Some(value) = root.find("enabled") {
            if value.is_boolean() {
                out.enabled = value.boolean;
            }
        }
        if let Some(value) = root.find("intervalMinutes") {
            if value.is_number() {
                out.interval_minutes = (value.number as i32).clamp(1, 24 * 60);
            }
        }
        if let Some(value) = root.find("includeLocal") {
            if value.is_boolean() {
                out.include_local = value.boolean;
            }
        }
        if let Some(value) = root.find("includeDownloads") {
            if value.is_boolean() {
                out.include_downloads = value.boolean;
            }
        }
        if let Some(value) = root.find("includeWorkshop") {
            if value.is_boolean() {
                out.include_workshop = value.boolean;
            }
        }
        if let Some(value) = root.find("order") {
            if value.is_number() {
                out.order = if value.number == 1.0 { 1 } else { 0 };
            }
        }
        if let Some(value) = root.find("lastIndex") {
            if value.is_number() {
                out.last_index = value.number as i32;
            }
        }
        true
    }

    /// Writes persisted settings.
    pub fn save_settings(settings: &WallpaperRotationSettings) -> bool {
        let path = std::path::PathBuf::from(Self::settings_path());
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut out = String::new();
        out.push_str("{\n");
        out.push_str(if settings.enabled {
            "  \"enabled\": true,\n"
        } else {
            "  \"enabled\": false,\n"
        });
        out.push_str(&format!(
            "  \"intervalMinutes\": {},\n",
            settings.interval_minutes
        ));
        out.push_str(if settings.include_local {
            "  \"includeLocal\": true,\n"
        } else {
            "  \"includeLocal\": false,\n"
        });
        out.push_str(if settings.include_downloads {
            "  \"includeDownloads\": true,\n"
        } else {
            "  \"includeDownloads\": false,\n"
        });
        out.push_str(if settings.include_workshop {
            "  \"includeWorkshop\": true,\n"
        } else {
            "  \"includeWorkshop\": false,\n"
        });
        out.push_str(&format!("  \"order\": {},\n", settings.order));
        out.push_str(&format!("  \"lastIndex\": {}\n", settings.last_index));
        out.push_str("}\n");
        std::fs::write(path, out).is_ok()
    }
}

impl Drop for WallpaperRotator {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_match_legacy() {
        let settings = WallpaperRotationSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.interval_minutes, 30);
        assert!(settings.include_local);
        assert!(settings.include_downloads);
        assert!(!settings.include_workshop);
        assert_eq!(settings.order, 0);
        assert_eq!(settings.last_index, -1);
    }

    #[test]
    fn rotator_starts_and_stops_without_candidates() {
        let rotator = WallpaperRotator::new();
        assert!(!rotator.is_running());
        rotator.start(&WallpaperRotationSettings::default());
        assert!(rotator.is_running());
        assert_eq!(rotator.settings().interval_minutes, 30);
        rotator.stop();
        assert!(!rotator.is_running());
        rotator.stop(); // idempotent
    }

    #[test]
    fn rotator_clamps_interval_on_start() {
        let rotator = WallpaperRotator::new();
        let settings = WallpaperRotationSettings {
            interval_minutes: 0,
            ..Default::default()
        };
        rotator.start(&settings);
        assert_eq!(rotator.settings().interval_minutes, 1);
        rotator.stop();
        let settings = WallpaperRotationSettings {
            interval_minutes: 5000,
            ..Default::default()
        };
        rotator.start(&settings);
        assert_eq!(rotator.settings().interval_minutes, 1440);
        rotator.stop();
    }
}
