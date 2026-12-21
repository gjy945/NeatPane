//! Port of the legacy `src/taskbar_hook/taskview_visibility.h`.
//!
//! Undocumented Explorer interfaces used to observe Task View (derived from
//! TranslucentTB, GPL-3.0-only). They are queried only inside Explorer and
//! failure is treated as an optional detector being unavailable.

use windows::core::{IUnknown, IUnknown_Vtbl, GUID, HRESULT};

pub const IMMERSIVE_SHELL_CLSID: GUID = GUID::from_u128(0xC2F03A33_21F5_47FA_B4BB_156362A2F239);
pub const MULTITASKING_VIEW_VISIBILITY_SERVICE_SID: GUID =
    GUID::from_u128(0x785702DD_B8EF_469F_8C19_E91B5F4CA564);

pub type MultitaskingViewType = i32;
pub const MULTITASKING_VIEW_NONE: MultitaskingViewType = 0x0;
pub const MULTITASKING_VIEW_ALT_TAB: MultitaskingViewType = 0x1;
pub const MULTITASKING_VIEW_TASK_VIEW: MultitaskingViewType = 0x2;
pub const MULTITASKING_VIEW_SNAP_ASSIST: MultitaskingViewType = 0x4;
pub const MULTITASKING_VIEW_ANY: MultitaskingViewType = 0xF;

pub const IID_IMULTITASKING_VIEW_VISIBILITY_NOTIFICATION: GUID =
    GUID::from_u128(0xc59a7a3c_0676_4526_8192_5d0bf9b89b95);
pub const IID_IMULTITASKING_VIEW_VISIBILITY_SERVICE: GUID =
    GUID::from_u128(0xac11cda3_1601_4ad7_a40e_fe2ced187307);

#[repr(C)]
#[allow(non_snake_case)]
pub struct IMultitaskingViewVisibilityNotificationVtbl {
    pub base__: IUnknown_Vtbl,
    pub MultitaskingViewShown:
        unsafe extern "system" fn(*mut core::ffi::c_void, MultitaskingViewType) -> HRESULT,
    pub MultitaskingViewDismissed:
        unsafe extern "system" fn(*mut core::ffi::c_void, MultitaskingViewType) -> HRESULT,
}

#[repr(C)]
#[allow(non_snake_case)]
pub struct IMultitaskingViewVisibilityServiceVtbl {
    pub base__: IUnknown_Vtbl,
    pub IsViewVisible: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        MultitaskingViewType,
        *mut MultitaskingViewType,
    ) -> HRESULT,
    pub Register: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *mut u32,
    ) -> HRESULT,
    pub Unregister: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
}

// Keep the parent interface type referenced for callers using `IUnknown`.
const _: Option<IUnknown> = None;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_and_flags_match_legacy() {
        assert_eq!(MULTITASKING_VIEW_ANY, 0xF);
        assert_eq!(MULTITASKING_VIEW_NONE | MULTITASKING_VIEW_TASK_VIEW, 0x2);
        assert_eq!(
            IMMERSIVE_SHELL_CLSID.to_u128(),
            0xC2F03A3321F547FAB4BB156362A2F239
        );
        assert_eq!(
            MULTITASKING_VIEW_VISIBILITY_SERVICE_SID.to_u128(),
            0x785702DDB8EF469F8C19E91B5F4CA564
        );
    }
}
