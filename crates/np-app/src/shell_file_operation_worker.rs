//! Port of legacy `src/shell_file_operation_worker.h/.cpp`.
//!
//! Serial STA worker for Shell copy, move and delete operations.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use windows::core::PCWSTR;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{SHFileOperationW, SHFILEOPSTRUCTW};
use windows::Win32::Foundation::HWND;

/// One path-based Shell operation executed by the worker.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellFileOperationStep {
    pub function: u32,
    pub sources: Vec<String>,
    pub destination: String,
    pub flags: u16,
}

/// A batch of Shell operations executed in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellFileOperationRequest {
    pub steps: Vec<ShellFileOperationStep>,
}

/// Callback invoked with whether the operation succeeded.
pub type Completion = Box<dyn FnOnce(bool) + Send + 'static>;

struct Task {
    request: ShellFileOperationRequest,
    completion: Option<Completion>,
    /// Hidden app helper window that owns Shell progress/confirmation UI.
    owner: isize,
}

#[derive(Default)]
struct WorkerState {
    tasks: VecDeque<Task>,
    started: bool,
    stopping: bool,
}

struct Inner {
    state: Mutex<WorkerState>,
    cv: Condvar,
}

/// Serial STA worker for Shell copy, move, and delete operations.
///
/// `SHFileOperationW` owns and pumps its progress UI on this worker thread.
/// Callers pass the hidden control window (not the full-screen desktop
/// surface) as the dialog owner, so modal progress/confirmation windows stay
/// associated with the app's hidden helper window instead of appearing as a
/// separate top-level taskbar/Alt-Tab window, and cannot disable the
/// full-screen input surface.
pub struct ShellFileOperationWorker {
    inner: Arc<Inner>,
    thread: Option<JoinHandle<()>>,
}

impl Default for ShellFileOperationWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellFileOperationWorker {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(WorkerState::default()),
                cv: Condvar::new(),
            }),
            thread: None,
        }
    }

    /// Mirrors `ShellFileOperationWorker::Enqueue`.
    pub fn enqueue(
        &mut self,
        request: ShellFileOperationRequest,
        completion: Option<Completion>,
    ) -> bool {
        self.enqueue_with_owner(request, completion, HWND::default())
    }

    /// Enqueues a request whose Shell UI is owned by `owner`.
    pub fn enqueue_with_owner(
        &mut self,
        request: ShellFileOperationRequest,
        completion: Option<Completion>,
        owner: HWND,
    ) -> bool {
        if request.steps.is_empty() {
            return false;
        }
        {
            let mut state = self.inner.state.lock().unwrap();
            if state.stopping {
                return false;
            }
            state.tasks.push_back(Task {
                request,
                completion,
                owner: owner.0 as isize,
            });
            if !state.started {
                let inner = Arc::clone(&self.inner);
                match thread::Builder::new().spawn(move || Self::run(inner)) {
                    Ok(handle) => {
                        self.thread = Some(handle);
                        state.started = true;
                    }
                    Err(_) => {
                        state.tasks.pop_back();
                        return false;
                    }
                }
            }
        }
        self.inner.cv.notify_one();
        true
    }

    /// Mirrors `ShellFileOperationWorker::Stop`.
    pub fn stop(&mut self) {
        let cancelled = {
            let mut state = self.inner.state.lock().unwrap();
            if state.stopping {
                return;
            }
            state.stopping = true;
            std::mem::take(&mut state.tasks)
        };
        for task in cancelled {
            if let Some(completion) = task.completion {
                completion(false);
            }
        }
        self.inner.cv.notify_all();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }

    /// Execute a request synchronously on the calling STA.
    pub fn execute(request: &ShellFileOperationRequest) -> bool {
        Self::execute_with_owner(request, HWND::default())
    }

    /// Executes a request with an explicit owner window for Shell UI.
    pub fn execute_with_owner(request: &ShellFileOperationRequest, owner: HWND) -> bool {
        let mut any_succeeded = false;
        for step in &request.steps {
            if step.function == 0 || step.sources.is_empty() {
                continue;
            }
            let sources = build_path_list(&step.sources);
            let destination = build_destination(&step.destination);
            let mut operation = SHFILEOPSTRUCTW {
                hwnd: owner,
                wFunc: step.function,
                pFrom: PCWSTR(sources.as_ptr()),
                pTo: match destination {
                    Some(ref value) => PCWSTR(value.as_ptr()),
                    None => PCWSTR(std::ptr::null()),
                },
                fFlags: step.flags,
                fAnyOperationsAborted: Default::default(),
                hNameMappings: std::ptr::null_mut(),
                lpszProgressTitle: PCWSTR(std::ptr::null()),
            };
            let result = unsafe { SHFileOperationW(&mut operation) };
            if result == 0 && !operation.fAnyOperationsAborted.as_bool() {
                any_succeeded = true;
            }
        }
        any_succeeded
    }

    fn run(inner: Arc<Inner>) {
        let com_result = unsafe {
            CoInitializeEx(
                None,
                COINIT(COINIT_APARTMENTTHREADED.0 | COINIT_DISABLE_OLE1DDE.0),
            )
        };
        loop {
            let task = {
                let mut state = inner.state.lock().unwrap();
                loop {
                    if state.stopping && state.tasks.is_empty() {
                        break None;
                    }
                    if let Some(task) = state.tasks.pop_front() {
                        break Some(task);
                    }
                    state = inner.cv.wait(state).unwrap();
                }
            };
            let Some(task) = task else {
                break;
            };
            let succeeded = Self::execute_with_owner(
                &task.request,
                HWND(task.owner as *mut core::ffi::c_void),
            );
            if let Some(completion) = task.completion {
                completion(succeeded);
            }
        }
        if com_result.is_ok() {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

impl Drop for ShellFileOperationWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn build_path_list(paths: &[String]) -> Vec<u16> {
    let mut result = Vec::new();
    for path in paths {
        if path.is_empty() {
            continue;
        }
        result.extend(path.encode_utf16());
        result.push(0);
    }
    result.push(0);
    result
}

fn build_destination(destination: &str) -> Option<Vec<u16>> {
    if destination.is_empty() {
        return None;
    }
    let mut result: Vec<u16> = destination.encode_utf16().collect();
    result.push(0);
    result.push(0);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_request_is_rejected_and_not_started() {
        let mut worker = ShellFileOperationWorker::new();
        assert!(!worker.enqueue(ShellFileOperationRequest::default(), None));
    }

    #[test]
    fn enqueue_with_owner_runs_completion() {
        let mut worker = ShellFileOperationWorker::new();
        let completed = Arc::new(Mutex::new(None));
        let completed_clone = Arc::clone(&completed);
        assert!(worker.enqueue_with_owner(
            ShellFileOperationRequest {
                steps: vec![ShellFileOperationStep::default()],
            },
            Some(Box::new(move |ok| {
                *completed_clone.lock().unwrap() = Some(ok);
            })),
            HWND::default(),
        ));
        worker.stop();
        assert_eq!(*completed.lock().unwrap(), Some(false));
    }

    #[test]
    fn executes_no_op_steps_without_shell_call() {
        let request = ShellFileOperationRequest {
            steps: vec![ShellFileOperationStep::default()],
        };
        assert!(!ShellFileOperationWorker::execute(&request));
    }

    #[test]
    fn path_lists_are_double_null_terminated() {
        let list = build_path_list(&["a".to_owned(), String::new(), "bc".to_owned()]);
        assert_eq!(list, vec![b'a' as u16, 0, b'b' as u16, b'c' as u16, 0, 0]);
        assert_eq!(build_destination(""), None);
        assert_eq!(
            build_destination("x"),
            Some(vec![b'x' as u16, 0, 0])
        );
    }

    #[test]
    fn stop_cancels_pending_tasks() {
        let mut worker = ShellFileOperationWorker::new();
        let flag = Arc::new(Mutex::new(None));
        let flag_clone = Arc::clone(&flag);
        let result = worker.enqueue(
            ShellFileOperationRequest {
                steps: vec![ShellFileOperationStep {
                    function: 0,
                    ..Default::default()
                }],
            },
            Some(Box::new(move |ok| {
                *flag_clone.lock().unwrap() = Some(ok);
            })),
        );
        assert!(result);
        worker.stop();
        let completed = *flag.lock().unwrap();
        if let Some(ok) = completed {
            assert!(!ok);
        }
        assert!(!worker.enqueue(
            ShellFileOperationRequest {
                steps: vec![ShellFileOperationStep::default()],
            },
            None
        ));
    }
}
