//! Port of the legacy `src/wallpaper/dynamic_wallpaper_host.h/.cpp`.
//!
//! Dynamic wallpaper host layer: creates/destroys the video host window
//! behind the desktop icons (parented to the WorkerW behind SHELLDLL_DefView).

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, FindWindowExW, FindWindowW,
    GetClassNameW, GetClientRect, GetSystemMetrics, IsWindow, IsWindowVisible, RegisterClassExW,
    SendMessageTimeoutW, SetWindowPos, SystemParametersInfoW, HWND_BOTTOM, SMTO_NORMAL,
    SPI_GETWORKAREA, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    WINDOW_EX_STYLE, WM_DISPLAYCHANGE, WM_ERASEBKGND, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS, WS_VISIBLE,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;

const HOST_CLASS_NAME: &str = "NeatPaneWallpaperHostWnd";
const SPAWN_WORKERW_MESSAGE: u32 = 0x052C;

static HOST_WINDOW: AtomicIsize = AtomicIsize::new(0);

fn wide_nul(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn hwnd_to_isize(hwnd: HWND) -> isize {
    hwnd.0 as isize
}

fn isize_to_hwnd(value: isize) -> HWND {
    HWND(value as *mut c_void)
}

struct EnumContext {
    worker_w: HWND,
}

fn is_worker_w(hwnd: HWND) -> bool {
    let mut class_name = [0u16; 64];
    let length = unsafe { GetClassNameW(hwnd, &mut class_name) };
    if length <= 0 {
        return false;
    }
    let name = String::from_utf16_lossy(&class_name[..length as usize]);
    name == "WorkerW"
}

fn find_worker_behind_icons_impl() -> HWND {
    let progman_name = wide_nul("Progman");
    let progman = unsafe { FindWindowW(PCWSTR(progman_name.as_ptr()), PCWSTR::null()) }
        .unwrap_or_default();
    if progman.0.is_null() {
        return HWND::default();
    }

    let mut unused = 0usize;
    unsafe {
        SendMessageTimeoutW(
            progman,
            SPAWN_WORKERW_MESSAGE,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL,
            1000,
            Some(&mut unused),
        );
    }

    let def_view_name = wide_nul("SHELLDLL_DefView");
    let worker_name = wide_nul("WorkerW");

    // Scheme 1 (Lively standard): find the WorkerW containing
    // SHELLDLL_DefView (the icon layer) and take its next sibling window
    // (the background wallpaper layer).
    unsafe extern "system" fn enum_worker_with_defview(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let worker = &mut *(lparam.0 as *mut HWND);
        if !is_worker_w(hwnd) {
            return BOOL::from(true);
        }
        let def_view_name = wide_nul("SHELLDLL_DefView");
        let worker_name = wide_nul("WorkerW");
        if let Ok(found) = FindWindowExW(
            Some(hwnd),
            None,
            PCWSTR(def_view_name.as_ptr()),
            PCWSTR::null(),
        ) {
            if !found.0.is_null() {
                if let Ok(next) = FindWindowExW(
                    None,
                    Some(hwnd),
                    PCWSTR(worker_name.as_ptr()),
                    PCWSTR::null(),
                ) {
                    *worker = next;
                }
                return BOOL::from(false);
            }
        }
        BOOL::from(true)
    }

    let mut worker = HWND::default();
    let _ = unsafe {
        EnumWindows(
            Some(enum_worker_with_defview),
            LPARAM((&mut worker as *mut HWND) as isize),
        )
    };
    if !worker.0.is_null() {
        return worker;
    }

    // Scheme 2: DefView is still inside Progman (0x052C had no effect /
    // system did not derive a WorkerW). Parent the host directly below the
    // icons in Progman.
    let def_view = unsafe {
        FindWindowExW(
            Some(progman),
            None,
            PCWSTR(def_view_name.as_ptr()),
            PCWSTR::null(),
        )
    }
    .unwrap_or_default();
    if !def_view.0.is_null() {
        return progman;
    }

    // Fallback: any visible WorkerW without SHELLDLL_DefView. Invisible
    // garbage WorkerW windows must be skipped.
    let mut context = EnumContext {
        worker_w: HWND::default(),
    };
    unsafe extern "system" fn enum_visible_worker(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let context = &mut *(lparam.0 as *mut EnumContext);
        if !is_worker_w(hwnd) || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL::from(true);
        }
        let def_view_name = wide_nul("SHELLDLL_DefView");
        if let Ok(found) = FindWindowExW(
            Some(hwnd),
            None,
            PCWSTR(def_view_name.as_ptr()),
            PCWSTR::null(),
        ) {
            if !found.0.is_null() {
                return BOOL::from(true);
            }
        }
        context.worker_w = hwnd;
        BOOL::from(false)
    }
    let _ = unsafe {
        EnumWindows(
            Some(enum_visible_worker),
            LPARAM((&mut context as *mut EnumContext) as isize),
        )
    };
    let _ = (&def_view_name, &worker_name);
    context.worker_w
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1), // video frames fill the client area
        WM_DISPLAYCHANGE => {
            DynamicWallpaperHost::ensure_size();
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Manages the video host window behind the WorkerW (behind desktop icons).
/// Single-instance semantics: at most one dynamic wallpaper at a time.
pub struct DynamicWallpaperHost;

impl DynamicWallpaperHost {
    /// Current host window handle; null when no dynamic wallpaper.
    pub fn get_host_window() -> HWND {
        let raw = HOST_WINDOW.load(Ordering::SeqCst);
        if raw == 0 {
            return HWND::default();
        }
        let hwnd = isize_to_hwnd(raw);
        if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            hwnd
        } else {
            HWND::default()
        }
    }

    /// Creates and mounts the host window (returns the existing one when
    /// present). Returns null on failure.
    pub fn acquire(hinstance: Option<windows::Win32::Foundation::HINSTANCE>) -> HWND {
        let existing = Self::get_host_window();
        if !existing.0.is_null() {
            return existing;
        }

        let worker_w = Self::find_worker_behind_icons_public();
        if worker_w.0.is_null() {
            return HWND::default();
        }

        let class_name = wide_nul(HOST_CLASS_NAME);
        let window_title = wide_nul("NeatPaneDynamicWallpaper");
        let hinstance = hinstance.unwrap_or_default();
        unsafe {
            let mut wc: WNDCLASSEXW = std::mem::zeroed();
            wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
            wc.lpfnWndProc = Some(host_wnd_proc);
            wc.hInstance = hinstance;
            wc.lpszClassName = PCWSTR(class_name.as_ptr());
            let _ = RegisterClassExW(&wc);
        }

        // Cover the whole screen corresponding to the primary work area.
        let mut screen = RECT::default();
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut screen as *mut RECT).cast::<c_void>()),
                windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };

        let host = match unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(window_title.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                0,
                0,
                width,
                height,
                Some(worker_w),
                None,
                Some(hinstance),
                None,
            )
        } {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            _ => return HWND::default(),
        };

        // Z-order: the host window must sit directly below the desktop icon
        // layer (SHELLDLL_DefView). HWND_BOTTOM alone does not work because
        // Explorer's derived WorkerW is visible and would cover it.
        let def_view_name = wide_nul("SHELLDLL_DefView");
        let def_view = unsafe {
            FindWindowExW(
                Some(worker_w),
                None,
                PCWSTR(def_view_name.as_ptr()),
                PCWSTR::null(),
            )
        }
        .unwrap_or_default();
        let _ = if !def_view.0.is_null() {
            unsafe {
                SetWindowPos(
                    host,
                    Some(def_view),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            }
        } else {
            unsafe {
                SetWindowPos(
                    host,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            }
        };
        HOST_WINDOW.store(hwnd_to_isize(host), Ordering::SeqCst);
        host
    }

    /// Destroys the host window.
    pub fn release() {
        let raw = HOST_WINDOW.load(Ordering::SeqCst);
        if raw == 0 {
            return;
        }
        let hwnd = isize_to_hwnd(raw);
        if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        HOST_WINDOW.store(0, Ordering::SeqCst);
    }

    /// Resizes the host window when its dimensions differ from the virtual
    /// screen.
    pub fn ensure_size() {
        let hwnd = Self::get_host_window();
        if hwnd.0.is_null() {
            return;
        }
        let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        if rc.right - rc.left != width || rc.bottom - rc.top != height {
            let _ = unsafe {
                SetWindowPos(hwnd, None, 0, 0, width, height, SWP_NOZORDER | SWP_NOMOVE)
            };
        }
    }

    /// Public WorkerW (behind icons) lookup shared with the Web wallpaper
    /// host.
    pub fn find_worker_behind_icons_public() -> HWND {
        find_worker_behind_icons_impl()
    }
}

/// Unused helper kept for parity with modules that query the DPI of a
/// wallpaper host window.
#[allow(dead_code)]
fn host_dpi(hwnd: HWND) -> u32 {
    unsafe { GetDpiForWindow(hwnd) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_host_window_initially() {
        // When no dynamic wallpaper has been acquired the getter returns null.
        if HOST_WINDOW.load(Ordering::SeqCst) == 0 {
            assert!(DynamicWallpaperHost::get_host_window().0.is_null());
        }
    }
}
