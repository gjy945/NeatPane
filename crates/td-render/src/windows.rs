//! Windows desktop-host attachment.
//!
//! Explorer hosts the desktop wallpaper in a `WorkerW` window. The classic
//! recipe is:
//!
//! 1. find `Progman`;
//! 2. send it `0x052C` so Explorer spawns the wallpaper `WorkerW`;
//! 3. find the `WorkerW` that follows the window containing
//!    `SHELLDLL_DefView`;
//! 4. parent the render window to that `WorkerW`.
//!
//! Windows 11 24H2 changed some of this topology; when the `WorkerW` lookup
//! fails we fall back to `Progman`, which is the host on those builds.

use td_core::{Dpi, Rect};
use windows::Win32::Graphics::Gdi::HMONITOR as WindowsMonitor;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, IsWindow, SendMessageTimeoutW, ShowWindow,
    MONITORINFOF_PRIMARY, SMTO_NORMAL, SW_HIDE, SW_SHOW,
};

use crate::{
    DesktopHost, DesktopSurface, DesktopTarget, RenderBackend, RenderError, SurfaceConfig,
};

const WM_SPAWN_WORKER: u32 = 0x052C;

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

struct HostSearch {
    worker: HWND,
}

unsafe extern "system" fn find_worker_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `find_desktop_host` passes a pointer to a live `HostSearch` for
    // the duration of `EnumWindows`.
    let search = unsafe { &mut *(lparam as *mut HostSearch) };

    let defview_class = wide("SHELLDLL_DefView");
    // SAFETY: both class names are NUL-terminated UTF-16 strings that outlive
    // the call, and null is a valid "no window name" argument.
    let defview = unsafe {
        FindWindowExW(
            hwnd,
            std::ptr::null_mut(),
            defview_class.as_ptr(),
            std::ptr::null(),
        )
    };
    if !defview.is_null() {
        let worker_class = wide("WorkerW");
        // The wallpaper WorkerW is the next top-level sibling after the window
        // that owns SHELLDLL_DefView.
        // SAFETY: same reasoning as above; `hwnd` is a valid sibling anchor.
        let worker = unsafe {
            FindWindowExW(
                std::ptr::null_mut(),
                hwnd,
                worker_class.as_ptr(),
                std::ptr::null(),
            )
        };
        if !worker.is_null() {
            search.worker = worker;
            return 0;
        }
    }
    1
}

fn find_desktop_host() -> Option<HWND> {
    let progman_class = wide("Progman");
    // SAFETY: the class name is a NUL-terminated UTF-16 string.
    let progman = unsafe { FindWindowW(progman_class.as_ptr(), std::ptr::null()) };
    if progman.is_null() {
        return None;
    }

    // Ask Explorer to spawn the wallpaper WorkerW. A timeout is acceptable:
    // the fallback below still returns Progman.
    let mut result = 0usize;
    // SAFETY: `progman` is a window handle returned by FindWindowW and the
    // result pointer is valid for the duration of the call.
    unsafe {
        SendMessageTimeoutW(
            progman,
            WM_SPAWN_WORKER,
            0xD,
            0,
            SMTO_NORMAL,
            1_000,
            &mut result,
        );
    }

    let mut search = HostSearch {
        worker: std::ptr::null_mut(),
    };
    // SAFETY: the callback only reads its `HostSearch` argument and calls
    // user32 functions with valid handles and NUL-terminated strings.
    unsafe {
        EnumWindows(
            Some(find_worker_proc),
            &mut search as *mut HostSearch as LPARAM,
        );
    }

    if search.worker.is_null() {
        Some(progman)
    } else {
        Some(search.worker)
    }
}

struct IconViewSearch {
    view: HWND,
}

unsafe extern "system" fn find_icon_view_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: the caller passes a pointer to a live `IconViewSearch` for the
    // duration of `EnumWindows`.
    let search = unsafe { &mut *(lparam as *mut IconViewSearch) };
    let class = wide("SHELLDLL_DefView");
    // SAFETY: `hwnd` is a valid top-level window and the class name is a
    // NUL-terminated UTF-16 string.
    let view =
        unsafe { FindWindowExW(hwnd, std::ptr::null_mut(), class.as_ptr(), std::ptr::null()) };
    if !view.is_null() {
        search.view = view;
        return 0;
    }
    1
}

/// Finds Explorer's icon view (`SHELLDLL_DefView`).
fn find_icon_view() -> Option<HWND> {
    let progman_class = wide("Progman");
    // SAFETY: the class name is a NUL-terminated UTF-16 string.
    let progman = unsafe { FindWindowW(progman_class.as_ptr(), std::ptr::null()) };
    if !progman.is_null() {
        let class = wide("SHELLDLL_DefView");
        // SAFETY: `progman` is a valid window and the class name is valid.
        let view = unsafe {
            FindWindowExW(
                progman,
                std::ptr::null_mut(),
                class.as_ptr(),
                std::ptr::null(),
            )
        };
        if !view.is_null() {
            return Some(view);
        }
    }

    let mut search = IconViewSearch {
        view: std::ptr::null_mut(),
    };
    // SAFETY: the callback only reads its `IconViewSearch` argument and calls
    // user32 functions with valid handles and strings.
    unsafe {
        EnumWindows(
            Some(find_icon_view_proc),
            &mut search as *mut IconViewSearch as LPARAM,
        );
    }
    (!search.view.is_null()).then_some(search.view)
}

/// Shows or hides Explorer's icon layer.
///
/// The wallpaper itself lives outside `SHELLDLL_DefView`, so hiding the view
/// removes the icons without blanking the desktop.
pub fn set_explorer_icons_visible(visible: bool) -> Result<(), RenderError> {
    let view = find_icon_view().ok_or(RenderError::DesktopHostNotFound)?;
    // SAFETY: `view` is a live window; ShowWindow only changes its visibility.
    unsafe {
        ShowWindow(view, if visible { SW_SHOW } else { SW_HIDE });
    }
    Ok(())
}

/// Restores Explorer's icon layer after a takeover.
///
/// Exposed as a command so a forced termination can be recovered without
/// restarting Explorer.
pub fn restore_explorer_icons() -> Result<(), RenderError> {
    set_explorer_icons_visible(true)
}

struct MonitorSearch {
    host: HWND,
    targets: Vec<DesktopTarget>,
}

unsafe extern "system" fn monitor_proc(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    // SAFETY: `enumerate_monitors` passes a pointer to a live `MonitorSearch`
    // for the duration of `EnumDisplayMonitors`.
    let search = unsafe { &mut *(lparam as *mut MonitorSearch) };

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `monitor` comes from EnumDisplayMonitors and `info` is a valid,
    // correctly sized MONITORINFOEXW.
    let ok = unsafe {
        GetMonitorInfoW(
            monitor,
            &mut info as *mut MONITORINFOEXW as *mut MONITORINFO,
        )
    };
    if ok != 0 {
        let device_len = info
            .szDevice
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(info.szDevice.len());
        let device = String::from_utf16_lossy(&info.szDevice[..device_len]);
        let bounds = info.monitorInfo.rcMonitor;
        let work = info.monitorInfo.rcWork;
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        // SAFETY: `monitor` is the HMONITOR supplied by the OS and the output
        // pointers are valid for the call. Failure falls back to 96 DPI.
        let _ = unsafe {
            GetDpiForMonitor(
                WindowsMonitor(monitor),
                MDT_EFFECTIVE_DPI,
                &mut dpi_x,
                &mut dpi_y,
            )
        };
        search.targets.push(DesktopTarget {
            monitor_id: if device.is_empty() {
                format!("monitor-{}", search.targets.len())
            } else {
                device
            },
            bounds: Rect::from_xywh(
                bounds.left,
                bounds.top,
                (bounds.right - bounds.left).max(0) as u32,
                (bounds.bottom - bounds.top).max(0) as u32,
            ),
            work_area: Rect::from_xywh(
                work.left,
                work.top,
                (work.right - work.left).max(0) as u32,
                (work.bottom - work.top).max(0) as u32,
            ),
            dpi: Dpi::new(dpi_x.max(1), dpi_y.max(1)),
            native_handle: search.host as usize,
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    1
}

fn enumerate_monitors(host: HWND) -> Vec<DesktopTarget> {
    let mut search = MonitorSearch {
        host,
        targets: Vec::new(),
    };
    // SAFETY: the callback only reads its `MonitorSearch` argument and calls
    // GetMonitorInfoW with the HMONITOR supplied by the OS.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(monitor_proc),
            &mut search as *mut MonitorSearch as LPARAM,
        );
    }
    search.targets
}

/// The `Progman`/`WorkerW` desktop host.
#[derive(Debug, Default)]
pub struct WindowsDesktopHost {
    host: Option<HWND>,
    targets: Vec<DesktopTarget>,
}

impl WindowsDesktopHost {
    /// Creates an unattached host.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the native host handle after a successful attach.
    #[must_use]
    pub fn host_handle(&self) -> Option<usize> {
        self.host.map(|hwnd| hwnd as usize)
    }
}

impl DesktopHost for WindowsDesktopHost {
    fn attach(&mut self) -> Result<(), RenderError> {
        let host = find_desktop_host().ok_or(RenderError::DesktopHostNotFound)?;
        let targets = enumerate_monitors(host);
        if targets.is_empty() {
            return Err(RenderError::DesktopHostNotFound);
        }
        self.host = Some(host);
        self.targets = targets;
        Ok(())
    }

    fn is_attached(&self) -> bool {
        self.host.is_some()
    }

    fn is_host_alive(&self) -> bool {
        self.host.is_some_and(|hwnd| unsafe { IsWindow(hwnd) != 0 })
    }

    fn targets(&self) -> &[DesktopTarget] {
        &self.targets
    }

    fn refresh(&mut self) -> Result<(), RenderError> {
        let host = self.host.ok_or(RenderError::NotAttached)?;
        let targets = enumerate_monitors(host);
        if targets.is_empty() {
            return Err(RenderError::DesktopHostNotFound);
        }
        self.targets = targets;
        Ok(())
    }
}

/// The Windows render backend.
///
/// Each surface owns a child HWND under the desktop host, a D3D11 device and
/// composition swap chain, a Direct2D context and a DirectComposition visual.
#[derive(Debug)]
pub struct WindowsRenderBackend {
    host: HWND,
}

impl WindowsRenderBackend {
    fn new(host: HWND) -> Self {
        Self { host }
    }

    /// Creates a backend for an attached desktop host.
    pub fn from_desktop(host: &WindowsDesktopHost) -> Result<Self, RenderError> {
        host.host.map(Self::new).ok_or(RenderError::NotAttached)
    }

    /// Returns the native host handle.
    #[must_use]
    pub fn host_handle(&self) -> usize {
        self.host as usize
    }
}

impl RenderBackend for WindowsRenderBackend {
    fn create_surface(
        &mut self,
        config: &SurfaceConfig,
    ) -> Result<Box<dyn DesktopSurface>, RenderError> {
        let surface = crate::surface::create_surface(self.host, config)?;
        Ok(Box::new(surface))
    }
}

#[cfg(test)]
mod tests {
    use super::wide;

    #[test]
    fn wide_strings_are_nul_terminated() {
        let value = wide("Progman");
        assert_eq!(value.last(), Some(&0));
        assert_eq!(value.len(), "Progman".len() + 1);
    }
}
