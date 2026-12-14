//! Port of the legacy `src/taskbar_dynamic/search_visibility_detector.h/.cpp`.
//!
//! Observes Windows 11 Shell views (Search, FindInStart, ActionCenter,
//! ControlCenter, Dashboard) through the WindowsUdk UI Shell
//! `ShellViewCoordinator` WinRT class to know whether a search flyout is
//! visible.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use windows::core::{GUID, HRESULT, HSTRING};
use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, S_OK};
use windows::Win32::System::WinRT::RoGetActivationFactory;

const SHELL_VIEW_ACTION_CENTER: i32 = 0;
const SHELL_VIEW_SEARCH: i32 = 1;
const SHELL_VIEW_DASHBOARD: i32 = 4;
const SHELL_VIEW_CONTROL_CENTER: i32 = 6;
const SHELL_VIEW_FIND_IN_START: i32 = 25;

const VIEW_VISIBILITY_VISIBLE: i32 = 0;

#[derive(Debug)]
struct ShellViewCoordinatorFactory(*mut c_void);

impl Clone for ShellViewCoordinatorFactory {
    fn clone(&self) -> Self {
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(vtbl_fn(self.0, 1));
            f(self.0);
        }
        Self(self.0)
    }
}

impl Drop for ShellViewCoordinatorFactory {
    fn drop(&mut self) {
        unsafe {
            com_release(self.0);
        }
    }
}

// Minimal Interface marker used only to ask RoGetActivationFactory for the
// IShellViewCoordinatorFactory IID; vtable calls are issued manually below.
unsafe impl windows::core::Interface for ShellViewCoordinatorFactory {
    type Vtable = ();
    const IID: GUID = GUID::from_u128(0xbb8446e1_05d0_5510_80dd_96e9ebd9e006);
}

// IShellViewCoordinator (BC6FD3A4-3561-5629-ABDD-170AB289EF2F) vtable indexes
// after IInspectable (3 + 3 = 6 base slots):
//   6  ShowRequested add
//   7  ShowRequested remove
//   8  DismissRequested add
//   9  DismissRequested remove
//   10 ReportVisibility
//   11 TryShowAsync
//   12 TryDismissAsync
//   13 VisibilityChanged add
//   14 VisibilityChanged remove
//   15 Visibility getter
const COORD_VISIBILITY_CHANGED_ADD: usize = 13;
const COORD_VISIBILITY_CHANGED_REMOVE: usize = 14;
const COORD_VISIBILITY_GET: usize = 15;

fn vtbl_fn(ptr: *mut c_void, index: usize) -> *const c_void {
    unsafe {
        let vtbl = *(ptr as *const *const *const c_void);
        *vtbl.add(index)
    }
}

unsafe fn com_release(ptr: *mut c_void) {
    if !ptr.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(vtbl_fn(ptr, 2));
        f(ptr);
    }
}

unsafe fn coord_visibility_get(coordinator: *mut c_void) -> Option<i32> {
    let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT =
        std::mem::transmute(vtbl_fn(coordinator, COORD_VISIBILITY_GET));
    let mut visibility: i32 = -1;
    let hr = f(coordinator, &mut visibility);
    if hr.is_ok() {
        Some(visibility)
    } else {
        None
    }
}

unsafe fn coord_visibility_changed_add(
    coordinator: *mut c_void,
    handler: *mut c_void,
) -> (HRESULT, i64) {
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT =
        std::mem::transmute(vtbl_fn(coordinator, COORD_VISIBILITY_CHANGED_ADD));
    let mut token: i64 = 0;
    let hr = f(coordinator, handler, &mut token);
    (hr, token)
}

unsafe fn coord_visibility_changed_remove(coordinator: *mut c_void, token: i64) -> HRESULT {
    let f: unsafe extern "system" fn(*mut c_void, i64) -> HRESULT =
        std::mem::transmute(vtbl_fn(coordinator, COORD_VISIBILITY_CHANGED_REMOVE));
    f(coordinator, token)
}

struct SendCoordinator(*mut c_void);
// SAFETY: WinRT ShellViewCoordinator is agile; access is serialized by the
// state mutex below.
unsafe impl Send for SendCoordinator {}

struct CoordinatorState {
    coordinators: [Option<SendCoordinator>; 5],
    tokens: [i64; 5],
    available: bool,
}

// ── VisibilityChanged WinRT TypedEventHandler COM object ─────────────────

#[repr(C)]
struct HandlerVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_iids: unsafe extern "system" fn(*mut c_void, *mut u32, *mut *mut GUID) -> HRESULT,
    get_runtime_class_name: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    get_trust_level: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    invoke: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT,
}

#[repr(C)]
struct VisibilityChangedHandler {
    vtbl: *const HandlerVtbl,
    refcount: AtomicU32,
    context: *const Impl,
}

unsafe extern "system" fn handler_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    if riid.is_null() {
        return E_NOINTERFACE;
    }
    // Keep this agile object for any delegate interface query asked by the
    // shell (the parameterized delegate IID is not fixed at compile time).
    let _ = riid;
    handler_add_ref(this);
    *out = this;
    S_OK
}

unsafe fn handler_add_ref(this: *mut c_void) -> u32 {
    let handler = &*(this as *const VisibilityChangedHandler);
    handler.refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn handler_addref_fn(this: *mut c_void) -> u32 {
    unsafe { handler_add_ref(this) }
}

unsafe extern "system" fn handler_release_fn(this: *mut c_void) -> u32 {
    let handler = &*(this as *const VisibilityChangedHandler);
    let previous = handler.refcount.fetch_sub(1, Ordering::SeqCst);
    if previous == 1 {
        drop(Box::from_raw(this as *mut VisibilityChangedHandler));
        0
    } else {
        previous - 1
    }
}

unsafe extern "system" fn handler_get_iids(
    _this: *mut c_void,
    iid_count: *mut u32,
    iids: *mut *mut GUID,
) -> HRESULT {
    if iid_count.is_null() || iids.is_null() {
        return E_POINTER;
    }
    *iid_count = 0;
    *iids = std::ptr::null_mut();
    S_OK
}

unsafe extern "system" fn handler_get_runtime_class_name(
    _this: *mut c_void,
    name: *mut *mut c_void,
) -> HRESULT {
    if name.is_null() {
        return E_POINTER;
    }
    *name = std::ptr::null_mut();
    S_OK
}

unsafe extern "system" fn handler_get_trust_level(
    _this: *mut c_void,
    level: *mut i32,
) -> HRESULT {
    if level.is_null() {
        return E_POINTER;
    }
    *level = 0;
    S_OK
}

unsafe extern "system" fn handler_invoke(
    this: *mut c_void,
    _sender: *mut c_void,
    _args: *mut c_void,
) -> HRESULT {
    let handler = &*(this as *const VisibilityChangedHandler);
    if !handler.context.is_null() {
        let implementation = &*handler.context;
        implementation.update();
    }
    S_OK
}

static HANDLER_VTABLE: HandlerVtbl = HandlerVtbl {
    query_interface: handler_query_interface,
    add_ref: handler_addref_fn,
    release: handler_release_fn,
    get_iids: handler_get_iids,
    get_runtime_class_name: handler_get_runtime_class_name,
    get_trust_level: handler_get_trust_level,
    invoke: handler_invoke,
};

// ── Detector implementation ───────────────────────────────────────────────

struct Impl {
    state_changed: Option<Box<dyn Fn() + Send + Sync>>,
    state: Mutex<CoordinatorState>,
    available: AtomicBool,
    visible: AtomicBool,
}

impl Impl {
    fn new(state_changed: Option<Box<dyn Fn() + Send + Sync>>) -> Box<Self> {
        let implementation = Box::new(Self {
            state_changed,
            state: Mutex::new(CoordinatorState {
                coordinators: [None, None, None, None, None],
                tokens: [0; 5],
                available: false,
            }),
            available: AtomicBool::new(false),
            visible: AtomicBool::new(false),
        });
        let context = &*implementation as *const Impl;
        let views = [
            SHELL_VIEW_SEARCH,
            SHELL_VIEW_FIND_IN_START,
            SHELL_VIEW_ACTION_CENTER,
            SHELL_VIEW_CONTROL_CENTER,
            SHELL_VIEW_DASHBOARD,
        ];
        let mut any_available = false;
        for (index, view) in views.iter().enumerate() {
            let factory = match unsafe {
                RoGetActivationFactory::<ShellViewCoordinatorFactory>(&HSTRING::from(
                    "WindowsUdk.UI.Shell.ShellViewCoordinator",
                ))
            } {
                Ok(factory) => factory,
                Err(_) => continue,
            };
            let mut coordinator: *mut c_void = std::ptr::null_mut();
            let hr = unsafe {
                let create: unsafe extern "system" fn(
                    *mut c_void,
                    i32,
                    *mut *mut c_void,
                ) -> HRESULT = std::mem::transmute(vtbl_fn(factory.0, 6));
                create(factory.0, *view, &mut coordinator)
            };
            if hr.is_err() || coordinator.is_null() {
                continue;
            }
            implementation.state.lock().unwrap().coordinators[index] =
                Some(SendCoordinator(coordinator));
            let handler = Box::new(VisibilityChangedHandler {
                vtbl: &HANDLER_VTABLE,
                refcount: AtomicU32::new(1),
                context,
            });
            let handler_ptr = Box::into_raw(handler) as *mut c_void;
            let (add_hr, token) =
                unsafe { coord_visibility_changed_add(coordinator, handler_ptr) };
            unsafe {
                com_release(handler_ptr);
            }
            if add_hr.is_ok() {
                implementation.state.lock().unwrap().tokens[index] = token;
                any_available = true;
            }
            // Keep parity with the legacy loop: a failure in one view is
            // swallowed and the others are still attempted.
            let _ = view;
        }
        if any_available {
            implementation.state.lock().unwrap().available = true;
        }
        // The legacy Update() only proceeds when at least one coordinator
        // initialized: `available` was set true inside the loop.
        if any_available {
            implementation.update();
        }
        implementation
    }

    fn update(&self) {
        {
            let state = self.state.lock().unwrap();
            if !state.available {
                return;
            }
        }
        let mut current = false;
        let mut any_available = false;
        {
            let mut state = self.state.lock().unwrap();
            for slot in state.coordinators.iter_mut() {
                let Some(coordinator) = slot else {
                    continue;
                };
                if let Some(visibility) = unsafe { coord_visibility_get(coordinator.0) } {
                    if visibility == VIEW_VISIBILITY_VISIBLE {
                        current = true;
                    }
                    any_available = true;
                } else {
                    let raw = coordinator.0;
                    *slot = None;
                    unsafe {
                        com_release(raw);
                    }
                }
            }
            state.available = any_available;
        }
        self.available.store(any_available, Ordering::SeqCst);
        let previous = self.visible.swap(current, Ordering::SeqCst);
        if previous != current {
            if let Some(callback) = &self.state_changed {
                callback();
            }
        }
    }

    fn reset(&self) {
        let (coordinators, tokens) = {
            let mut state = self.state.lock().unwrap();
            let coordinators = std::mem::take(&mut state.coordinators);
            let tokens = std::mem::take(&mut state.tokens);
            state.available = false;
            (coordinators, tokens)
        };
        for (index, coordinator) in coordinators.into_iter().enumerate() {
            let Some(coordinator) = coordinator else {
                continue;
            };
            if tokens[index] != 0 {
                let _ = unsafe { coord_visibility_changed_remove(coordinator.0, tokens[index]) };
            }
            unsafe {
                com_release(coordinator.0);
            }
        }
        self.available.store(false, Ordering::SeqCst);
        self.visible.store(false, Ordering::SeqCst);
    }
}

impl Drop for Impl {
    fn drop(&mut self) {
        self.reset();
    }
}

/// Observes Windows 11 shell search/flyout visibility.
pub struct SearchVisibilityDetector {
    implementation: Box<Impl>,
}

impl SearchVisibilityDetector {
    pub fn new(state_changed: Option<Box<dyn Fn() + Send + Sync>>) -> Self {
        Self {
            implementation: Impl::new(state_changed),
        }
    }

    pub fn is_available(&self) -> bool {
        self.implementation.available.load(Ordering::SeqCst)
    }

    pub fn is_visible(&self) -> bool {
        self.implementation.available.load(Ordering::SeqCst)
            && self.implementation.visible.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detector_constructs_and_reports_hidden_without_panics() {
        let detector = SearchVisibilityDetector::new(None);
        assert!(!detector.is_visible());
        drop(detector);
    }
}
