//! Port of the legacy `src/autostart_task.h/.cpp`.
//!
//! Portable-build logon autostart implemented with a Task Scheduler COM task.

use std::path::Path;

use windows::core::{Interface, BSTR};
use windows::Win32::Foundation::{
    RPC_E_CHANGED_MODE, VARIANT_FALSE, VARIANT_TRUE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT,
    COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED,
};
use windows::Win32::System::TaskScheduler::{
    IExecAction, ILogonTrigger, ITaskService, TASK_ACTION_EXEC,
    TASK_CREATE_OR_UPDATE, TASK_INSTANCES_IGNORE_NEW, TASK_LOGON_INTERACTIVE_TOKEN,
    TASK_RUNLEVEL_LUA, TASK_STATE_QUEUED, TASK_STATE_READY, TASK_STATE_RUNNING,
    TASK_TRIGGER_LOGON,
};
use windows::Win32::System::Variant::VARIANT;

const K_TASK_FOLDER: &str = "\\";
const K_TASK_NAME: &str = "NeatPaneStartup";
const K_TASK_AUTHOR: &str = "NeatPane";
const K_TASK_DESCRIPTION: &str = "Starts NeatPane when the user logs on.";

/// Task Scheduler service class identifier `CLSID_TaskScheduler`.
const CLSID_TASK_SCHEDULER: windows::core::GUID =
    windows::core::GUID::from_u128(0x0f87369f_a4e5_4cfc_bd3e_73e6154572dd);

struct ComScope {
    initialized: bool,
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: matches the successful CoInitializeEx in `run_task_service_com`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Runs a Task Scheduler COM operation in an MTA scope. Returns false when
/// COM initialization or the operation fails.
fn run_task_service_com<F: FnOnce() -> bool>(operation: F) -> bool {
    // SAFETY: `pvreserved` must be null for CoInitializeEx.
    let hr = unsafe {
        CoInitializeEx(
            None,
            COINIT(COINIT_MULTITHREADED.0 | COINIT_DISABLE_OLE1DDE.0),
        )
    };
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        return false;
    }
    let _scope = ComScope {
        initialized: hr.is_ok() || hr == RPC_E_CHANGED_MODE,
    };

    operation()
}

fn bstr(value: &str) -> BSTR {
    BSTR::from(value)
}

fn connect_service() -> Option<ITaskService> {
    // SAFETY: standard COM activation of the in-proc Task Scheduler service.
    let service: ITaskService =
        unsafe { CoCreateInstance(&CLSID_TASK_SCHEDULER, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let empty = VARIANT::default();
    // SAFETY: all four VARIANT arguments are valid empty variants.
    unsafe { service.Connect(&empty, &empty, &empty, &empty) }.ok()?;
    Some(service)
}

/// Registers the NeatPane logon autostart task in Task Scheduler.
pub fn register_auto_start_task(exe_path: &str) -> bool {
    run_task_service_com(|| {
        // SAFETY: every COM call is checked and the interface handles are
        // released at scope end.
        unsafe {
            let Some(service) = connect_service() else {
                return false;
            };

            let Ok(root_folder) = service.GetFolder(&bstr(K_TASK_FOLDER)) else {
                return false;
            };
            drop(service);

            // Delete an existing same-named task first to keep registration
            // idempotent.
            if root_folder.GetTask(&bstr(K_TASK_NAME)).is_ok() {
                let _ = root_folder.DeleteTask(&bstr(K_TASK_NAME), 0);
            }

            // Creating a task definition requires an ITaskService handle.
            let Some(svc2) = connect_service() else {
                return false;
            };
            let Ok(task) = svc2.NewTask(0) else {
                return false;
            };
            drop(svc2);

            if let Ok(reg_info) = task.RegistrationInfo() {
                let _ = reg_info.SetAuthor(&bstr(K_TASK_AUTHOR));
                let _ = reg_info.SetDescription(&bstr(K_TASK_DESCRIPTION));
            }

            let Ok(triggers) = task.Triggers() else {
                return false;
            };
            let Ok(trigger) = triggers.Create(TASK_TRIGGER_LOGON) else {
                return false;
            };
            if let Ok(logon_trigger) = trigger.cast::<ILogonTrigger>() {
                let _ = logon_trigger.SetId(&bstr("LogonTrigger"));
                // Trigger on any user logon so moving the task keeps working.
                let _ = logon_trigger.SetUserId(&bstr(""));
            }

            let Ok(actions) = task.Actions() else {
                return false;
            };
            let Ok(action) = actions.Create(TASK_ACTION_EXEC) else {
                return false;
            };
            let Ok(exec_action) = action.cast::<IExecAction>() else {
                return false;
            };
            let _ = exec_action.SetPath(&bstr(exe_path));
            let work_dir = Path::new(exe_path)
                .parent()
                .map(|path| path.to_string_lossy().to_string())
                .unwrap_or_default();
            let _ = exec_action.SetWorkingDirectory(&bstr(&work_dir));

            if let Ok(principal) = task.Principal() {
                let _ = principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN);
                let _ = principal.SetRunLevel(TASK_RUNLEVEL_LUA);
                let _ = principal.SetUserId(&bstr(""));
            }

            if let Ok(settings) = task.Settings() {
                let _ = settings.SetStartWhenAvailable(VARIANT_TRUE);
                let _ = settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE);
                let _ = settings.SetStopIfGoingOnBatteries(VARIANT_FALSE);
                let _ = settings.SetExecutionTimeLimit(&bstr("PT0S"));
                let _ = settings.SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW);
                let _ = settings.SetAllowDemandStart(VARIANT_TRUE);
                let _ = settings.SetEnabled(VARIANT_TRUE);
            }

            let empty = VARIANT::default();
            // The windows crate exposes the enum-typed parameter as i32 while
            // the legacy code passes the enum value directly.
            root_folder
                .RegisterTaskDefinition(
                    &bstr(K_TASK_NAME),
                    &task,
                    TASK_CREATE_OR_UPDATE.0,
                    &empty,
                    &empty,
                    TASK_LOGON_INTERACTIVE_TOKEN,
                    &empty,
                )
                .is_ok()
        }
    })
}

/// Removes the autostart task; a missing task counts as success.
pub fn unregister_auto_start_task() -> bool {
    run_task_service_com(|| {
        // SAFETY: every COM call is checked.
        unsafe {
            let Some(service) = connect_service() else {
                return false;
            };
            let Ok(root_folder) = service.GetFolder(&bstr(K_TASK_FOLDER)) else {
                return false;
            };
            drop(service);

            if root_folder.GetTask(&bstr(K_TASK_NAME)).is_err() {
                // The task does not exist, which counts as removed.
                return true;
            }
            root_folder.DeleteTask(&bstr(K_TASK_NAME), 0).is_ok()
        }
    })
}

/// Queries whether the autostart task is registered and active.
pub fn is_auto_start_task_registered() -> bool {
    run_task_service_com(|| {
        // SAFETY: every COM call is checked.
        unsafe {
            let Some(service) = connect_service() else {
                return false;
            };
            let Ok(root_folder) = service.GetFolder(&bstr(K_TASK_FOLDER)) else {
                return false;
            };
            drop(service);

            let Ok(existing) = root_folder.GetTask(&bstr(K_TASK_NAME)) else {
                return false;
            };
            let Ok(state) = existing.State() else {
                return false;
            };
            state == TASK_STATE_READY || state == TASK_STATE_RUNNING || state == TASK_STATE_QUEUED
        }
    })
}

/// Parses a wide (UTF-16) path into a Rust string; helper used by tests.
pub fn register_auto_start_task_wide(exe_path: &[u16]) -> bool {
    register_auto_start_task(&String::from_utf16_lossy(exe_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_constants_match_legacy() {
        assert_eq!(K_TASK_FOLDER, "\\");
        assert_eq!(K_TASK_NAME, "NeatPaneStartup");
        assert_eq!(K_TASK_AUTHOR, "NeatPane");
        assert_eq!(K_TASK_DESCRIPTION, "Starts NeatPane when the user logs on.");
    }

    #[test]
    fn com_scope_runs_operation() {
        let result = run_task_service_com(|| true);
        assert!(result);
        assert!(!run_task_service_com(|| false));
    }
}
