//! Port of legacy `src/shell_context_menu_site.h/.cpp`.
//!
//! Hosts a minimal hidden Shell view while a classic context menu is open.
//! Cascading verbs backed by `IExplorerCommand` query their site for
//! `IServiceProvider`/`IFolderView`/`IShellBrowser`. Without that site they
//! can leave an empty placeholder submenu even though `QueryContextMenu`
//! succeeded.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::{Interface, BOOL, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, E_NOINTERFACE, E_NOTIMPL, E_POINTER, HWND, RECT, S_FALSE, S_OK};
use windows::Win32::System::Com::IServiceProvider;
use windows::Win32::System::Ole::{IObjectWithSite, IOleWindow};
use windows::Win32::UI::Shell::{
    IContextMenu, IFolderView, IShellBrowser, IShellFolder, IShellView, FOLDERSETTINGS,
    FOLDERFLAGS, FOLDERVIEWMODE, FVM_DETAILS, FWF_NOBROWSERVIEWSTATE, FWF_NOCLIENTEDGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, IsWindow, ShowWindow, SW_HIDE, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const SID_STOP_LEVEL_BROWSER: GUID =
    GUID::from_u128(0x4c96be40_915c_11cf_99d3_00aa004ae837);
const SID_IN_PLACE_BROWSER: GUID =
    GUID::from_u128(0x1d2ae02b_3655_46cc_b63a_285988153bca);

#[repr(C)]
struct ServicePart {
    vtbl: *const ServiceVtbl,
}

#[repr(C)]
struct BrowserSite {
    vtbl: *const BrowserVtbl,
    refcount: AtomicU32,
    service_part: ServicePart,
    window: HWND,
    view: *mut c_void,
}

#[repr(C)]
struct BrowserVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_window: unsafe extern "system" fn(*mut c_void, *mut HWND) -> HRESULT,
    context_sensitive_help: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT,
    insert_menus_sb: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT,
    set_menu_sb:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, HWND) -> HRESULT,
    remove_menus_sb: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    set_status_text_sb: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    enable_modeless_sb: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT,
    translate_accelerator_sb:
        unsafe extern "system" fn(*mut c_void, *const c_void, u16) -> HRESULT,
    browse_object: unsafe extern "system" fn(*mut c_void, *const c_void, u32) -> HRESULT,
    get_view_state_stream:
        unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    get_control_window: unsafe extern "system" fn(*mut c_void, u32, *mut HWND) -> HRESULT,
    send_control_msg: unsafe extern "system" fn(
        *mut c_void,
        u32,
        u32,
        usize,
        isize,
        *mut isize,
    ) -> HRESULT,
    query_active_shell_view: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    on_view_window_active: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    set_toolbar_items:
        unsafe extern "system" fn(*mut c_void, *const c_void, u32, u32) -> HRESULT,
}

#[repr(C)]
struct ServiceVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    query_service: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT,
}

static BROWSER_VTBL: BrowserVtbl = BrowserVtbl {
    query_interface: browser_query_interface,
    add_ref: browser_add_ref,
    release: browser_release,
    get_window: browser_get_window,
    context_sensitive_help: browser_context_sensitive_help,
    insert_menus_sb: browser_insert_menus_sb,
    set_menu_sb: browser_set_menu_sb,
    remove_menus_sb: browser_remove_menus_sb,
    set_status_text_sb: browser_set_status_text_sb,
    enable_modeless_sb: browser_enable_modeless_sb,
    translate_accelerator_sb: browser_translate_accelerator_sb,
    browse_object: browser_browse_object,
    get_view_state_stream: browser_get_view_state_stream,
    get_control_window: browser_get_control_window,
    send_control_msg: browser_send_control_msg,
    query_active_shell_view: browser_query_active_shell_view,
    on_view_window_active: browser_on_view_window_active,
    set_toolbar_items: browser_set_toolbar_items,
};

static SERVICE_VTBL: ServiceVtbl = ServiceVtbl {
    query_interface: service_query_interface,
    add_ref: service_add_ref,
    release: service_release,
    query_service: service_query_service,
};

unsafe fn vtable_ptr(ptr: *mut c_void) -> *const *const c_void {
    // COM 对象首字段才是 vtable 指针，必须解引用取出，不能直接强转。
    unsafe { *(ptr as *const *const *const c_void) }
}

unsafe fn raw_add_ref(ptr: *mut c_void) -> u32 {
    let vtbl = unsafe { vtable_ptr(ptr) };
    let func: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { std::mem::transmute(*vtbl.add(1)) };
    unsafe { func(ptr) }
}

unsafe fn raw_release(ptr: *mut c_void) -> u32 {
    let vtbl = unsafe { vtable_ptr(ptr) };
    let func: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { std::mem::transmute(*vtbl.add(2)) };
    unsafe { func(ptr) }
}

unsafe fn raw_query_interface(
    ptr: *mut c_void,
    iid: &GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    let vtbl = unsafe { vtable_ptr(ptr) };
    let func: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(*vtbl) };
    unsafe { func(ptr, iid, object) }
}

unsafe fn raw_set_site(ptr: *mut c_void, site: *mut c_void) -> HRESULT {
    let vtbl = unsafe { vtable_ptr(ptr) };
    let func: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(*vtbl.add(3)) };
    unsafe { func(ptr, site) }
}

unsafe fn site_from_primary(this: *mut c_void) -> &'static mut BrowserSite {
    unsafe { &mut *(this as *mut BrowserSite) }
}

unsafe fn site_from_service(this: *mut c_void) -> &'static mut BrowserSite {
    let offset = std::mem::offset_of!(BrowserSite, service_part);
    unsafe { &mut *((this as *mut u8).offset(-(offset as isize)) as *mut BrowserSite) }
}

fn service_pointer(site: *mut BrowserSite) -> *mut c_void {
    unsafe { std::ptr::addr_of_mut!((*site).service_part) as *mut c_void }
}

unsafe fn add_browser_ref(site: *mut BrowserSite) -> u32 {
    let site_ref = unsafe { &*site };
    site_ref.refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe fn release_browser_ref(site: *mut BrowserSite) -> u32 {
    let site_ref = unsafe { &*site };
    let previous = site_ref.refcount.fetch_sub(1, Ordering::SeqCst);
    if previous == 1 {
        let view = site_ref.view;
        if !view.is_null() {
            unsafe {
                raw_release(view);
            }
        }
        let _ = unsafe { Box::from_raw(site) };
        0
    } else {
        previous - 1
    }
}

unsafe extern "system" fn browser_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if object.is_null() {
        return E_POINTER;
    }
    unsafe {
        *object = std::ptr::null_mut();
    }
    if riid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { *riid };
    let site = this as *mut BrowserSite;
    if iid == IID_UNKNOWN
        || iid == IShellBrowser::IID
        || iid == IOleWindow::IID
    {
        unsafe {
            add_browser_ref(site);
            *object = site as *mut c_void;
        }
        return S_OK;
    }
    if iid == IServiceProvider::IID {
        unsafe {
            add_browser_ref(site);
            *object = service_pointer(site);
        }
        return S_OK;
    }
    E_NOINTERFACE
}

unsafe extern "system" fn browser_add_ref(this: *mut c_void) -> u32 {
    unsafe { add_browser_ref(this as *mut BrowserSite) }
}

unsafe extern "system" fn browser_release(this: *mut c_void) -> u32 {
    unsafe { release_browser_ref(this as *mut BrowserSite) }
}

unsafe extern "system" fn browser_get_window(this: *mut c_void, window: *mut HWND) -> HRESULT {
    if window.is_null() {
        return E_POINTER;
    }
    let site = unsafe { site_from_primary(this) };
    unsafe {
        *window = site.window;
    }
    if site.window.0.is_null() {
        E_FAIL
    } else {
        S_OK
    }
}

unsafe extern "system" fn browser_context_sensitive_help(
    _this: *mut c_void,
    _help: BOOL,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn browser_insert_menus_sb(
    _this: *mut c_void,
    _menu: *mut c_void,
    _widths: *mut c_void,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn browser_set_menu_sb(
    _this: *mut c_void,
    _menu: *mut c_void,
    _reserved: *mut c_void,
    _active_object: HWND,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn browser_remove_menus_sb(
    _this: *mut c_void,
    _menu: *mut c_void,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn browser_set_status_text_sb(
    _this: *mut c_void,
    _text: PCWSTR,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn browser_enable_modeless_sb(
    _this: *mut c_void,
    _enable: BOOL,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn browser_translate_accelerator_sb(
    _this: *mut c_void,
    _msg: *const c_void,
    _id: u16,
) -> HRESULT {
    S_FALSE
}

unsafe extern "system" fn browser_browse_object(
    _this: *mut c_void,
    _pidl: *const c_void,
    _flags: u32,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn browser_get_view_state_stream(
    _this: *mut c_void,
    _mode: u32,
    stream: *mut *mut c_void,
) -> HRESULT {
    if !stream.is_null() {
        unsafe {
            *stream = std::ptr::null_mut();
        }
    }
    E_NOTIMPL
}

unsafe extern "system" fn browser_get_control_window(
    _this: *mut c_void,
    _id: u32,
    window: *mut HWND,
) -> HRESULT {
    if !window.is_null() {
        unsafe {
            *window = HWND::default();
        }
    }
    E_NOTIMPL
}

unsafe extern "system" fn browser_send_control_msg(
    _this: *mut c_void,
    _id: u32,
    _msg: u32,
    _wparam: usize,
    _lparam: isize,
    result: *mut isize,
) -> HRESULT {
    if !result.is_null() {
        unsafe {
            *result = 0;
        }
    }
    E_NOTIMPL
}

unsafe extern "system" fn browser_query_active_shell_view(
    this: *mut c_void,
    view: *mut *mut c_void,
) -> HRESULT {
    if view.is_null() {
        return E_POINTER;
    }
    let site = unsafe { site_from_primary(this) };
    unsafe {
        *view = site.view;
    }
    if site.view.is_null() {
        return E_FAIL;
    }
    unsafe {
        raw_add_ref(site.view);
    }
    S_OK
}

unsafe extern "system" fn browser_on_view_window_active(
    _this: *mut c_void,
    _view: *mut c_void,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn browser_set_toolbar_items(
    _this: *mut c_void,
    _buttons: *const c_void,
    _count: u32,
    _flags: u32,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn service_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    let site = unsafe { site_from_service(this) } as *mut BrowserSite;
    unsafe { browser_query_interface(site as *mut c_void, riid, object) }
}

unsafe extern "system" fn service_add_ref(this: *mut c_void) -> u32 {
    let site = unsafe { site_from_service(this) } as *mut BrowserSite;
    unsafe { add_browser_ref(site) }
}

unsafe extern "system" fn service_release(this: *mut c_void) -> u32 {
    let site = unsafe { site_from_service(this) } as *mut BrowserSite;
    unsafe { release_browser_ref(site) }
}

unsafe extern "system" fn service_query_service(
    this: *mut c_void,
    service: *const GUID,
    interface_id: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if object.is_null() {
        return E_POINTER;
    }
    unsafe {
        *object = std::ptr::null_mut();
    }
    if service.is_null() || interface_id.is_null() {
        return E_POINTER;
    }
    let service_guid = unsafe { *service };
    let site = unsafe { site_from_service(this) } as *mut BrowserSite;
    if service_guid == IFolderView::IID {
        let view = unsafe { (*site).view };
        if !view.is_null() {
            return unsafe { raw_query_interface(view, &*interface_id, object) };
        }
        return E_NOINTERFACE;
    }
    if service_guid == IShellBrowser::IID
        || service_guid == SID_STOP_LEVEL_BROWSER
        || service_guid == SID_IN_PLACE_BROWSER
    {
        return unsafe { browser_query_interface(site as *mut c_void, interface_id, object) };
    }
    E_NOINTERFACE
}

unsafe fn set_browser_view(site: *mut BrowserSite, view: *mut c_void) {
    if !view.is_null() {
        unsafe {
            raw_add_ref(view);
        }
    }
    let old = unsafe { (*site).view };
    if !old.is_null() {
        unsafe {
            raw_release(old);
        }
    }
    unsafe {
        (*site).view = view;
    }
}

fn create_browser_site(window: HWND) -> *mut BrowserSite {
    let site = Box::new(BrowserSite {
        vtbl: &BROWSER_VTBL,
        refcount: AtomicU32::new(1),
        service_part: ServicePart {
            vtbl: &SERVICE_VTBL,
        },
        window,
        view: std::ptr::null_mut(),
    });
    Box::into_raw(site)
}

struct Impl {
    host_window: HWND,
    view_window: HWND,
    view: Option<IShellView>,
    browser: *mut BrowserSite,
    attached_menu: *mut c_void,
}

impl Impl {
    fn new() -> Self {
        Self {
            host_window: HWND::default(),
            view_window: HWND::default(),
            view: None,
            browser: std::ptr::null_mut(),
            attached_menu: std::ptr::null_mut(),
        }
    }

    fn reset(&mut self) {
        if !self.attached_menu.is_null() {
            unsafe {
                let _ = raw_set_site(self.attached_menu, std::ptr::null_mut());
                raw_release(self.attached_menu);
            }
            self.attached_menu = std::ptr::null_mut();
        }
        if let Some(view) = &self.view {
            if !self.view_window.0.is_null() {
                let _ = unsafe { view.DestroyViewWindow() };
            }
        }
        self.view_window = HWND::default();
        if !self.browser.is_null() {
            unsafe {
                set_browser_view(self.browser, std::ptr::null_mut());
                release_browser_ref(self.browser);
            }
            self.browser = std::ptr::null_mut();
        }
        self.view = None;
        if !self.host_window.0.is_null() {
            let _ = unsafe { DestroyWindow(self.host_window) };
        }
        self.host_window = HWND::default();
    }
}

impl Drop for Impl {
    fn drop(&mut self) {
        self.reset();
    }
}

/// Minimal hidden Shell view hosting a classic context menu.
pub struct ShellContextMenuSite {
    impl_: Box<Impl>,
}

impl Default for ShellContextMenuSite {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellContextMenuSite {
    pub fn new() -> Self {
        Self {
            impl_: Box::new(Impl::new()),
        }
    }

    /// Mirrors `ShellContextMenuSite::Initialize`.
    pub fn initialize(&mut self, folder: Option<&IShellFolder>, owner: HWND) -> bool {
        self.impl_.reset();
        let Some(folder) = folder else {
            return false;
        };
        if owner.0.is_null() || !unsafe { IsWindow(Some(owner)) }.as_bool() {
            return false;
        }

        let host = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                windows::core::w!("STATIC"),
                windows::core::w!("NeatPane Shell Menu Site"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(owner),
                None,
                None,
                None,
            )
        };
        let Ok(host_window) = host else {
            return false;
        };
        if host_window.0.is_null() {
            return false;
        }
        self.impl_.host_window = host_window;

        let view: IShellView = match unsafe { folder.CreateViewObject(host_window) } {
            Ok(view) => view,
            Err(_) => {
                self.impl_.reset();
                return false;
            }
        };
        let view_raw = Interface::as_raw(&view);
        if view_raw.is_null() {
            self.impl_.reset();
            return false;
        }
        self.impl_.view = Some(view);

        let browser = create_browser_site(host_window);
        if browser.is_null() {
            self.impl_.reset();
            return false;
        }
        self.impl_.browser = browser;
        unsafe {
            set_browser_view(browser, view_raw);
        }

        let settings = FOLDERSETTINGS {
            ViewMode: FVM_DETAILS.0 as u32,
            fFlags: (FWF_NOCLIENTEDGE.0 | FWF_NOBROWSERVIEWSTATE.0) as u32,
        };
        let bounds = RECT {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        };
        let view_ref = self.impl_.view.as_ref().unwrap();
        let browser_iface = unsafe {
            raw_add_ref(browser as *mut c_void);
            IShellBrowser::from_raw(browser as *mut c_void)
        };
        let result = unsafe {
            view_ref.CreateViewWindow(None, &settings, &browser_iface, &bounds)
        };
        drop(browser_iface);
        let view_window = match result {
            Ok(window) if !window.0.is_null() => window,
            _ => {
                self.impl_.reset();
                return false;
            }
        };
        self.impl_.view_window = view_window;
        unsafe {
            let _ = ShowWindow(view_window, SW_HIDE);
        }
        true
    }

    /// Mirrors `ShellContextMenuSite::Attach`.
    pub fn attach(&mut self, context_menu: Option<&IContextMenu>) -> bool {
        let Some(context_menu) = context_menu else {
            return false;
        };
        if self.impl_.browser.is_null() || self.impl_.view_window.0.is_null() {
            return false;
        }
        if !self.impl_.attached_menu.is_null() {
            unsafe {
                raw_release(self.impl_.attached_menu);
            }
            self.impl_.attached_menu = std::ptr::null_mut();
        }
        let raw_menu = Interface::as_raw(context_menu);
        if raw_menu.is_null() {
            return false;
        }
        let mut attached: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            raw_query_interface(raw_menu, &IObjectWithSite::IID, &mut attached)
        };
        if hr.is_err() || attached.is_null() {
            return false;
        }
        let service = service_pointer(self.impl_.browser);
        let result = unsafe { raw_set_site(attached, service) };
        if result.is_err() {
            unsafe {
                raw_release(attached);
            }
            return false;
        }
        self.impl_.attached_menu = attached;
        true
    }

    /// Mirrors `ShellContextMenuSite::HostWindow`.
    pub fn host_window(&self) -> HWND {
        self.impl_.host_window
    }
}

// Keep the unused imports referenced for symmetry with the legacy header.
#[allow(dead_code)]
fn _assert_types(_: FOLDERFLAGS, _: FOLDERVIEWMODE) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_site_rejects_missing_inputs() {
        let mut site = ShellContextMenuSite::new();
        assert!(site.host_window().0.is_null());
        assert!(!site.initialize(None, HWND::default()));
        assert!(!site.attach(None));
        assert!(site.host_window().0.is_null());
    }

    #[test]
    fn service_pointer_round_trip() {
        let browser = create_browser_site(HWND::default());
        let service = service_pointer(browser);
        let recovered = unsafe { site_from_service(service) } as *mut BrowserSite;
        assert_eq!(recovered, browser);
        unsafe {
            let _ = release_browser_ref(browser);
        }
    }
}
