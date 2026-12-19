//! Port of the legacy `src/app/app_shell_file_operation.cpp`.

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, PeekMessageW, PostMessageW, SetTimer, MSG, PM_REMOVE,
};

use crate::app::desktop_app::DesktopApp;
use crate::shell_file_operation_worker::{ShellFileOperationRequest, ShellFileOperationStep};

/// UI-thread callback executed after a queued Shell operation completes.
pub(crate) type ShellFileCompletion = Box<dyn FnOnce(&mut DesktopApp, bool)>;

struct ShellFileOperationUiCompletion {
    succeeded: bool,
    callback: Option<ShellFileCompletion>,
}

impl DesktopApp {
    /// Window that receives the completion message.
    fn shell_file_completion_window(&self) -> windows::Win32::Foundation::HWND {
        if !self.control_hwnd.0.is_null() && unsafe { IsWindow(Some(self.control_hwnd)).as_bool() } {
            self.control_hwnd
        } else {
            self.hwnd
        }
    }

    /// Legacy `QueueShellFileOperation`.
    pub(crate) fn queue_shell_file_operation(
        &mut self,
        steps: Vec<ShellFileOperationStep>,
        completion: Option<ShellFileCompletion>,
    ) -> bool {
        let completion_window = self.shell_file_completion_window();
        if completion_window.0.is_null()
            || !unsafe { IsWindow(Some(completion_window)).as_bool() }
            || steps.is_empty()
        {
            return false;
        }

        let result = Box::into_raw(Box::new(ShellFileOperationUiCompletion {
            succeeded: false,
            callback: completion,
        }));
        let result_address = result as usize;
        let request = ShellFileOperationRequest { steps };
        let completion_window_address = completion_window.0 as isize;
        // Own Shell progress/confirmation dialogs with the hidden helper
        // window instead of leaving them unowned top-level windows of this
        // process. The owner is not the desktop surface, so modal UI does not
        // disable desktop input.
        let dialog_owner = self.shell_dialog_owner_hwnd();
        let queued = self.shell_file_operation_worker.enqueue_with_owner(
            request,
            Some(Box::new(move |succeeded| {
                let pointer = result_address as *mut ShellFileOperationUiCompletion;
                // SAFETY: the pointer comes from `Box::into_raw` above and is
                // owned by this completion until it is posted or freed.
                unsafe {
                    (*pointer).succeeded = succeeded;
                    let completion_window = windows::Win32::Foundation::HWND(
                        completion_window_address as *mut core::ffi::c_void,
                    );
                    if PostMessageW(
                        Some(completion_window),
                        crate::constants::SHELL_FILE_OPERATION_COMPLETED_MESSAGE,
                        WPARAM(0),
                        LPARAM(pointer as isize),
                    )
                    .is_err()
                    {
                        drop(Box::from_raw(pointer));
                    }
                }
            })),
            dialog_owner,
        );
        if !queued {
            // SAFETY: the completion never ran, so this box is still owned here.
            unsafe { drop(Box::from_raw(result)) };
            return false;
        }
        self.shell_file_operation_in_flight = self.shell_file_operation_in_flight.saturating_add(1);
        true
    }

    /// Legacy `OnShellFileOperationCompleted`.
    pub(crate) fn on_shell_file_operation_completed(&mut self, lparam: isize) {
        let pointer = lparam as *mut ShellFileOperationUiCompletion;
        if pointer.is_null() {
            return;
        }
        // SAFETY: the message carries the box allocated by the completion.
        let result = unsafe { Box::from_raw(pointer) };
        if self.exit_requested {
            return;
        }
        if let Some(callback) = result.callback {
            callback(self, result.succeeded);
        }
        if self.shell_file_operation_in_flight > 0 {
            self.shell_file_operation_in_flight -= 1;
        }
        if self.shell_change_deferred && self.shell_file_operation_in_flight == 0 {
            // One coalesced refresh after the copy/move/delete finishes.
            self.shell_change_deferred = false;
            if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
                // SAFETY: debounce timer owned by the overlay window.
                unsafe {
                    let _ = SetTimer(
                        Some(self.hwnd),
                        crate::constants::SHELL_CHANGE_TIMER_ID,
                        120,
                        None,
                    );
                }
            }
        }
        let now = crate::island::IslandHost::now_ms();
        let event = if result.succeeded {
            crate::island::model::IslandEvent::new(
                crate::island::model::EventKind::TaskComplete,
                "文件操作完成",
                "任务已成功完成",
            )
        } else {
            crate::island::model::IslandEvent::new(
                crate::island::model::EventKind::Alert,
                "文件操作未完成",
                "部分或全部步骤失败",
            )
            .with_priority(crate::island::model::Priority::High)
        };
        self.island
            .model
            .enqueue(event.with_source_key("shell-file-op"), now);
        self.island_invalidate();
        self.restore_desktop_window_layer();
    }

    /// Legacy `StopShellFileOperationWorker`.
    pub(crate) fn stop_shell_file_operation_worker(&mut self) {
        self.shell_file_operation_worker.stop();
        self.shell_file_operation_in_flight = 0;

        let completion_window = self.shell_file_completion_window();
        if completion_window.0.is_null()
            || !unsafe { IsWindow(Some(completion_window)).as_bool() }
        {
            return;
        }
        let mut message = MSG::default();
        // SAFETY: drains messages targeted at the completion window.
        while unsafe {
            PeekMessageW(
                &mut message,
                Some(completion_window),
                crate::constants::SHELL_FILE_OPERATION_COMPLETED_MESSAGE,
                crate::constants::SHELL_FILE_OPERATION_COMPLETED_MESSAGE,
                PM_REMOVE,
            )
        }
        .as_bool()
        {
            let pointer = message.lParam.0 as *mut ShellFileOperationUiCompletion;
            if !pointer.is_null() {
                // SAFETY: the posted message owns the box.
                unsafe { drop(Box::from_raw(pointer)) };
            }
        }
    }
}
