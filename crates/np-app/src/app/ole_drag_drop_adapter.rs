//! Port of legacy `src/app/ole_drag_drop_adapter.h/.cpp`.
//!
//! Windows OLE boundary for NeatPane drag and drop. The adapter owns the COM
//! identity and reference counting; it translates OLE callbacks into the
//! application-level handlers without making `DesktopApp` a COM object.

use std::sync::atomic::{AtomicUsize, Ordering};

use windows::core::{implement, Ref, Result as WinResult};
use windows::Win32::Foundation::{POINTL, E_UNEXPECTED};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{
    IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl, DROPEFFECT,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;

use crate::app::desktop_app::DesktopApp;

/// COM adapter implementing `IDropTarget` and `IDropSource`.
#[implement(IDropTarget, IDropSource)]
pub(crate) struct OleDragDropAdapter {
    handler: AtomicUsize,
}

impl OleDragDropAdapter {
    /// Creates an adapter forwarding to `handler`.
    #[must_use]
    pub fn new(handler: *mut DesktopApp) -> Self {
        Self {
            handler: AtomicUsize::new(handler as usize),
        }
    }

    /// Legacy `Detach`: drops the handler pointer.
    pub fn detach(&self) {
        self.handler.store(0, Ordering::SeqCst);
    }

    fn handler(&self) -> *mut DesktopApp {
        self.handler.load(Ordering::SeqCst) as *mut DesktopApp
    }
}

impl IDropTarget_Impl for OleDragDropAdapter_Impl {
    fn DragEnter(
        &self,
        data_object: Ref<IDataObject>,
        key_state: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let handler = self.handler();
        if handler.is_null() {
            return E_UNEXPECTED.ok();
        }
        // SAFETY: the handler lives in the boxed app for the process lifetime.
        unsafe {
            (*handler).handle_ole_drag_enter(data_object.as_ref(), key_state.0, *point, effect)
        }
        .ok()
    }

    fn DragOver(
        &self,
        key_state: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let handler = self.handler();
        if handler.is_null() {
            return E_UNEXPECTED.ok();
        }
        // SAFETY: the handler lives in the boxed app for the process lifetime.
        unsafe { (*handler).handle_ole_drag_over(key_state.0, *point, effect) }.ok()
    }

    fn DragLeave(&self) -> WinResult<()> {
        let handler = self.handler();
        if handler.is_null() {
            return E_UNEXPECTED.ok();
        }
        // SAFETY: the handler lives in the boxed app for the process lifetime.
        unsafe { (*handler).handle_ole_drag_leave() }.ok()
    }

    fn Drop(
        &self,
        data_object: Ref<IDataObject>,
        key_state: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let handler = self.handler();
        if handler.is_null() {
            return E_UNEXPECTED.ok();
        }
        // SAFETY: the handler lives in the boxed app for the process lifetime.
        unsafe { (*handler).handle_ole_drop(data_object.as_ref(), key_state.0, *point, effect) }
            .ok()
    }
}

impl IDropSource_Impl for OleDragDropAdapter_Impl {
    fn QueryContinueDrag(
        &self,
        escape_pressed: windows::core::BOOL,
        key_state: MODIFIERKEYS_FLAGS,
    ) -> windows::core::HRESULT {
        let handler = self.handler();
        if handler.is_null() {
            return windows::Win32::Foundation::DRAGDROP_S_CANCEL;
        }
        // SAFETY: the handler lives in the boxed app for the process lifetime.
        unsafe { (*handler).handle_ole_query_continue_drag(escape_pressed, key_state.0) }
    }

    fn GiveFeedback(&self, effect: DROPEFFECT) -> windows::core::HRESULT {
        let handler = self.handler();
        if handler.is_null() {
            return windows::Win32::Foundation::DRAGDROP_S_USEDEFAULTCURSORS;
        }
        // SAFETY: the handler lives in the boxed app for the process lifetime.
        unsafe { (*handler).handle_ole_give_feedback(effect) }
    }
}

impl DesktopApp {
    /// Legacy `EnsureOleDragDropAdapter`.
    pub(crate) fn ensure_ole_drag_drop_adapter(&mut self) -> Option<IDropTarget> {
        if self.ole_drop_target.is_none() {
            let adapter = OleDragDropAdapter::new(self.self_ptr.get());
            let target: IDropTarget = adapter.into();
            self.ole_drop_target = Some(target);
        }
        self.ole_drop_target.clone()
    }

    /// Legacy `RegisterOleDropTarget`.
    pub(crate) fn register_ole_drop_target(&mut self) {
        if self.hwnd.0.is_null()
            || !unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
            || self.drop_target_registered
        {
            return;
        }
        let Some(adapter) = self.ensure_ole_drag_drop_adapter() else {
            return;
        };
        // SAFETY: OLE registration on the live overlay window.
        self.drop_target_registered =
            unsafe { windows::Win32::System::Ole::RegisterDragDrop(self.hwnd, &adapter) }.is_ok();
    }

    /// Revokes the OLE drop target during window teardown.
    pub(crate) fn revoke_ole_drop_target(&mut self) {
        if self.drop_target_registered {
            // SAFETY: matching `RegisterDragDrop`.
            unsafe {
                let _ = windows::Win32::System::Ole::RevokeDragDrop(self.hwnd);
            }
            self.drop_target_registered = false;
        }
    }

    /// Legacy `EnsureOleDragDropAdapter` drop-source view for self drags.
    pub(crate) fn ole_drop_source(&mut self) -> Option<IDropSource> {
        let target = self.ensure_ole_drag_drop_adapter()?;
        windows::core::Interface::cast::<IDropSource>(&target).ok()
    }
}
