//! Port of the legacy `src/taskbar_hook/taskbar_hook_protocol.h`.
//!
//! Shared-memory layout exchanged with `NeatPaneTaskbarHook.dll`. Every field
//! order, size and default mirrors the C++ header exactly.

use std::sync::atomic::AtomicI32;

pub const SHARED_STATE_MAGIC: u32 = 0x5344_5442; // "SDTB"
pub const SHARED_STATE_VERSION: u32 = 5;
pub const MAXIMUM_TASKBAR_TARGETS: usize = 32;

pub const SHARED_STATE_NAME: &str = "Local\\NeatPane.TaskbarBackdrop.State.v5";
pub const READY_EVENT_NAME: &str = "Local\\NeatPane.TaskbarBackdrop.Ready.v5";
pub const APPLY_MESSAGE_NAME: &str = "NeatPane.TaskbarBackdrop.Apply.v5";
pub const TASK_VIEW_STATE_MESSAGE_NAME: &str = "NeatPane.Taskbar.Dynamic.TaskView.v1";

pub const STATUS_IDLE: i32 = 0;
pub const STATUS_INJECTING: i32 = 1;
pub const STATUS_CONNECTED: i32 = 2;
pub const STATUS_APPLIED: i32 = 3;
pub const STATUS_FAILED: i32 = -1;

pub const STYLE_GLASS_BACKDROP: i32 = 1 << 0;
pub const STYLE_ACRYLIC_BACKDROP: i32 = 1 << 1;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TargetAppearance {
    pub taskbar: usize,
    pub enabled: i32,
    pub style: i32,
    pub content_theme: i32,
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
    pub blur_amount: f32,
    pub border_red: f32,
    pub border_green: f32,
    pub border_blue: f32,
    pub border_alpha: f32,
}

impl Default for TargetAppearance {
    fn default() -> Self {
        Self {
            taskbar: 0,
            enabled: 0,
            style: 0,
            content_theme: 0,
            red: 0.08,
            green: 0.10,
            blue: 0.13,
            alpha: 0.36,
            blur_amount: 24.0,
            border_red: 1.0,
            border_green: 1.0,
            border_blue: 1.0,
            border_alpha: 0.40,
        }
    }
}

#[repr(C)]
pub struct SharedState {
    pub magic: u32,
    pub version: u32,
    pub size: u32,
    pub generation: AtomicI32,
    /// Controls hook lifetime.
    pub enabled: AtomicI32,
    /// Visual fallback when no per-taskbar record matches.
    pub default_enabled: AtomicI32,
    pub style: AtomicI32,
    /// 0 = dark (white text), 1 = light (black text).
    pub content_theme: AtomicI32,
    /// 1 = system light, 0 = system dark.
    pub system_uses_light_theme: AtomicI32,
    pub owner_process_id: u32,
    pub explorer_process_id: u32,
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
    pub blur_amount: f32,
    pub border_red: f32,
    pub border_green: f32,
    pub border_blue: f32,
    pub border_alpha: f32,
    pub target_count: AtomicI32,
    pub targets: [TargetAppearance; MAXIMUM_TASKBAR_TARGETS],
    pub status: AtomicI32,
    pub last_error: AtomicI32,
    pub diagnostic_stage: AtomicI32,
}

impl SharedState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            magic: SHARED_STATE_MAGIC,
            version: SHARED_STATE_VERSION,
            size: std::mem::size_of::<SharedState>() as u32,
            generation: AtomicI32::new(0),
            enabled: AtomicI32::new(0),
            default_enabled: AtomicI32::new(0),
            style: AtomicI32::new(0),
            content_theme: AtomicI32::new(0),
            system_uses_light_theme: AtomicI32::new(1),
            owner_process_id: 0,
            explorer_process_id: 0,
            red: 0.08,
            green: 0.10,
            blue: 0.13,
            alpha: 0.36,
            blur_amount: 24.0,
            border_red: 1.0,
            border_green: 1.0,
            border_blue: 1.0,
            border_alpha: 0.40,
            target_count: AtomicI32::new(0),
            targets: [TargetAppearance::default(); MAXIMUM_TASKBAR_TARGETS],
            status: AtomicI32::new(STATUS_IDLE),
            last_error: AtomicI32::new(0),
            diagnostic_stage: AtomicI32::new(0),
        }
    }
}

impl Default for SharedState {
    fn default() -> Self {
        Self::new()
    }
}

/// Plain snapshot of the shared state (used by the hook DLL).
#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub generation: i32,
    pub enabled: bool,
    pub default_enabled: bool,
    pub style: i32,
    pub content_theme: i32,
    pub system_uses_light_theme: i32,
    pub owner_process_id: u32,
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
    pub blur_amount: f32,
    pub border_red: f32,
    pub border_green: f32,
    pub border_blue: f32,
    pub border_alpha: f32,
    pub target_count: i32,
    pub targets: [TargetAppearance; MAXIMUM_TASKBAR_TARGETS],
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            generation: 0,
            enabled: false,
            default_enabled: false,
            style: 0,
            content_theme: 0,
            system_uses_light_theme: 1,
            owner_process_id: 0,
            red: 0.08,
            green: 0.10,
            blue: 0.13,
            alpha: 0.36,
            blur_amount: 24.0,
            border_red: 1.0,
            border_green: 1.0,
            border_blue: 1.0,
            border_alpha: 0.40,
            target_count: 0,
            targets: [TargetAppearance::default(); MAXIMUM_TASKBAR_TARGETS],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SharedState, TargetAppearance, MAXIMUM_TASKBAR_TARGETS};
    use std::mem::{offset_of, size_of};

    #[test]
    fn target_layout_matches_the_hook_dll() {
        assert_eq!(size_of::<TargetAppearance>(), 56);
        assert_eq!(offset_of!(TargetAppearance, enabled), 8);
        assert_eq!(offset_of!(TargetAppearance, red), 20);
        assert_eq!(offset_of!(TargetAppearance, border_alpha), 52);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn shared_state_layout_matches_the_hook_dll() {
        assert_eq!(offset_of!(SharedState, generation), 12);
        assert_eq!(offset_of!(SharedState, owner_process_id), 36);
        assert_eq!(offset_of!(SharedState, explorer_process_id), 40);
        assert_eq!(offset_of!(SharedState, red), 44);
        assert_eq!(offset_of!(SharedState, target_count), 80);
        assert_eq!(offset_of!(SharedState, targets), 88);
        assert_eq!(offset_of!(SharedState, status), 1880);
        assert_eq!(offset_of!(SharedState, last_error), 1884);
        assert_eq!(offset_of!(SharedState, diagnostic_stage), 1888);
        assert_eq!(size_of::<SharedState>(), 1896);
        assert_eq!(
            size_of::<TargetAppearance>() * MAXIMUM_TASKBAR_TARGETS,
            1792
        );
    }
}
