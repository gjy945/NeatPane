//! Port of the legacy `AsyncShellIconLoader` (`src/widget_engine.cpp`).
//!
//! Shell icons requested by `draw.icon` are resolved on a worker thread that
//! owns its own COM apartment. Results travel back as raw `HBITMAP` handles;
//! the UI thread converts them to Direct2D bitmaps while replaying the next
//! frame.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::SHParseDisplayName;

use crate::utils::get_high_resolution_shell_icon_bitmap;

/// Legacy `requests_.size() >= 128` cap.
const MAX_QUEUED_REQUESTS: usize = 128;

/// One finished shell icon load.
///
/// `bitmap` is only ever touched on the UI thread; the worker stores the raw
/// handle value in the shared queue because `HBITMAP` is not `Send`.
pub(crate) struct ShellIconResult {
    pub path: String,
    pub bitmap: Option<HBITMAP>,
}

#[derive(Default)]
struct LoaderState {
    requests: Vec<(String, String)>,
    pending: HashSet<String>,
    completed: VecDeque<(String, isize)>,
    ready: Vec<String>,
    stopping: bool,
}

/// Legacy `AsyncShellIconLoader`.
pub(crate) struct AsyncShellIconLoader {
    state: Arc<(Mutex<LoaderState>, Condvar)>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl AsyncShellIconLoader {
    pub(crate) fn new() -> Self {
        let state = Arc::new((Mutex::new(LoaderState::default()), Condvar::new()));
        let worker_state = state.clone();
        let worker = std::thread::Builder::new()
            .name("neatpane-shell-icon".to_owned())
            .spawn(move || run_worker(worker_state))
            .ok();
        Self { state, worker }
    }

    /// Legacy `Request`: queues one path unless it is already pending.
    pub(crate) fn request(&self, path: &str, widget_id: &str) {
        if path.is_empty() {
            return;
        }
        let (lock, condition) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        if state.stopping
            || state.pending.contains(path)
            || state.requests.len() >= MAX_QUEUED_REQUESTS
        {
            return;
        }
        state.pending.insert(path.to_owned());
        state.requests.push((path.to_owned(), widget_id.to_owned()));
        drop(state);
        condition.notify_one();
    }

    /// Legacy `Drain`: finishes every completed load and clears their pending keys.
    pub(crate) fn drain(&self) -> Vec<ShellIconResult> {
        let (lock, _) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        let mut results = Vec::with_capacity(state.completed.len());
        while let Some((path, raw)) = state.completed.pop_front() {
            state.pending.remove(&path);
            results.push(ShellIconResult {
                path,
                bitmap: std::ptr::NonNull::new(raw as *mut core::ffi::c_void)
                    .map(|pointer| HBITMAP(pointer.as_ptr())),
            });
        }
        results
    }

    /// Widget ids whose icon finished loading since the last call.
    pub(crate) fn take_ready_widgets(&self) -> Vec<String> {
        let (lock, _) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut state.ready)
    }
}

impl Default for AsyncShellIconLoader {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AsyncShellIconLoader {
    fn drop(&mut self) {
        {
            let (lock, condition) = &*self.state;
            let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
            state.stopping = true;
            state.requests.clear();
            drop(state);
            condition.notify_all();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // The worker has stopped: any bitmap it produced belongs to this thread.
        let (lock, _) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        while let Some((_, raw)) = state.completed.pop_front() {
            if raw != 0 {
                // SAFETY: the handle is owned by the loader and never handed out.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::DeleteObject(HBITMAP(
                        raw as *mut core::ffi::c_void,
                    )
                    .into());
                }
            }
        }
    }
}

fn run_worker(shared: Arc<(Mutex<LoaderState>, Condvar)>) {
    // SAFETY: the worker owns its COM apartment for its lifetime.
    let com_result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    loop {
        let request = {
            let (lock, condition) = &*shared;
            let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
            while state.requests.is_empty() && !state.stopping {
                state = condition
                    .wait(state)
                    .unwrap_or_else(|error| error.into_inner());
            }
            if state.stopping {
                break;
            }
            state.requests.pop()
        };
        let Some((path, widget_id)) = request else {
            break;
        };
        let bitmap = load_shell_icon(&path);
        {
            let (lock, _) = &*shared;
            let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
            state.completed.push_back((
                path,
                bitmap.map_or(0, |bitmap| bitmap.0 as isize),
            ));
            state.ready.push(widget_id);
        }
    }
    if com_result.is_ok() {
        // SAFETY: balances the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
}

/// Legacy worker body: parse the path into a PIDL and fetch the high
/// resolution shell icon.
fn load_shell_icon(path: &str) -> Option<HBITMAP> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut pidl = std::ptr::null_mut();
    // SAFETY: `wide` is nul-terminated; the PIDL is freed below.
    let parsed = unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None) };
    if parsed.is_err() || pidl.is_null() {
        return None;
    }
    let bitmap = get_high_resolution_shell_icon_bitmap(pidl, 0, false).map(|(bitmap, _)| bitmap);
    // SAFETY: the PIDL was allocated by SHParseDisplayName.
    unsafe { CoTaskMemFree(Some(pidl as *const core::ffi::c_void)) };
    bitmap
}
