//! NeatPane taskbar hook DLL.
//!
//! This cdylib is injected into Explorer by the host application. The XAML TAP
//! (visual-tree watcher, composition brushes and taskbar subclassing) is ported
//! from the legacy `src/taskbar_hook/taskbar_hook.cpp` and lives in `cpp/`:
//! C++/WinRT is required because `windows-rs` does not project the XAML
//! namespaces and cannot implement WinRT runtime classes deriving from
//! `XamlCompositionBrushBase`. Everything around it (protocol layout, host
//! controller, injection) is Rust.

use std::ffi::c_void;

const DLL_PROCESS_ATTACH: u32 = 1;

extern "system" {
    /// `cpp/taskbar_hook.cpp`: sets up the module and starts the TAP
    /// installation thread when loaded inside Explorer.
    fn NeatPaneHookDllAttach(instance: *mut c_void) -> i32;
}

/// DLL entry point. Rust now owns `DllMain`; the C++ side receives the
/// process-attach notification through [`NeatPaneHookDllAttach`].
///
/// # Safety
/// Called by the Windows loader with the module handle it loaded; `instance`
/// must be a valid `HINSTANCE` for this module.
#[no_mangle]
pub unsafe extern "system" fn DllMain(
    instance: *mut c_void,
    reason: u32,
    _reserved: *mut c_void,
) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: `instance` is the module handle supplied by the loader.
        unsafe {
            NeatPaneHookDllAttach(instance);
        }
    }
    1
}
