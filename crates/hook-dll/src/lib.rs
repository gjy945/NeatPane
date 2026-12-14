//! Minimal taskbar hook DLL for NeatPane.
//!
//! The DLL currently exports the shared-memory protocol identity so the
//! application can verify the loaded module before injecting it. The window
//! subclassing and appearance application are wired up in the taskbar-hook
//! milestone; the mapping format itself lives in `td_core::hook` and is tested
//! there.

use td_core::hook::{HOOK_MAGIC, HOOK_PROTOCOL_VERSION, HOOK_STATE_LEN};

/// Protocol version implemented by this DLL.
#[no_mangle]
pub extern "system" fn NeatPaneHookProtocolVersion() -> u32 {
    HOOK_PROTOCOL_VERSION
}

/// Magic value expected at the start of every shared-memory state.
#[no_mangle]
pub extern "system" fn NeatPaneHookMagic() -> u32 {
    HOOK_MAGIC
}

/// Size of the shared-memory state in bytes.
#[no_mangle]
pub extern "system" fn NeatPaneHookStateLength() -> u32 {
    HOOK_STATE_LEN as u32
}
