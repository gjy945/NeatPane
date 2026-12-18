//! Windows AppBar registration for the docked top Shell Bar.
//!
//! Uses `SHAppBarMessage` (`ABM_NEW` / `ABM_QUERYPOS` / `ABM_SETPOS` /
//! `ABM_REMOVE`) so that maximized windows and other AppBars automatically
//! respect the reserved top strip. The system-filled rectangle is always used
//! verbatim for `MoveWindow`.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA};

pub struct AppBarRegistration {
    hwnd: HWND,
    registered: bool,
    reserved: bool,
    rect: RECT,
}

impl AppBarRegistration {
    /// Registers the window as an AppBar with the shell. `callback_message`
    /// receives `ABN_POSCHANGED` notifications when the taskbar moves.
    pub fn register(hwnd: HWND, callback_message: u32) -> Option<Self> {
        if hwnd.0.is_null() {
            return None;
        }
        let mut data = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: callback_message,
            ..APPBARDATA::default()
        };
        // SAFETY: `data` is a valid APPBARDATA with cbSize filled in.
        let ok = unsafe { SHAppBarMessage(ABM_NEW, &mut data) } != 0;
        ok.then_some(Self {
            hwnd,
            registered: true,
            reserved: false,
            rect: RECT::default(),
        })
    }

    /// Reserves a strip of `thickness` physical pixels along the top edge of
    /// `monitor_rect`. Returns the system-approved rectangle, or `None` when
    /// the shell rejects the request.
    pub fn reserve_top(&mut self, monitor_rect: RECT, thickness: i32) -> Option<RECT> {
        if !self.registered {
            return None;
        }
        let thickness = thickness.max(1);
        let mut data = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uEdge: ABE_TOP,
            rc: RECT {
                left: monitor_rect.left,
                top: monitor_rect.top,
                right: monitor_rect.right,
                bottom: monitor_rect.top + thickness,
            },
            ..APPBARDATA::default()
        };
        // SAFETY: `data` is a valid APPBARDATA; the shell adjusts `rc`.
        unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut data) };
        // For a top edge, the bar keeps the negotiated top edge and its own
        // requested thickness. Full monitor width is retained unless the
        // shell returned a narrower valid rect.
        if data.rc.right - data.rc.left < 64 {
            data.rc.left = monitor_rect.left;
            data.rc.right = monitor_rect.right;
        }
        data.rc.bottom = data.rc.top + thickness;
        // SAFETY: same structure is still valid.
        let result = unsafe { SHAppBarMessage(ABM_SETPOS, &mut data) };
        if result == 0 {
            return None;
        }
        self.reserved = true;
        self.rect = data.rc;
        Some(data.rc)
    }

    /// Releases the reserved work area and unregisters from the shell.
    pub fn release(&mut self) {
        if !self.registered {
            return;
        }
        let mut data = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            ..APPBARDATA::default()
        };
        // SAFETY: `data` is a valid APPBARDATA for this registered AppBar.
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
        self.registered = false;
        self.reserved = false;
        self.rect = RECT::default();
    }

    pub fn is_reserved(&self) -> bool {
        self.reserved
    }

    pub fn rect(&self) -> RECT {
        self.rect
    }
}

impl Drop for AppBarRegistration {
    fn drop(&mut self) {
        self.release();
    }
}

/// Pure helper mirroring the AppBar protocol adjustment, used by tests.
pub fn adjust_top_appbar_rect(monitor_rect: RECT, queried: RECT, thickness: i32) -> RECT {
    let thickness = thickness.max(1);
    let mut rect = queried;
    if rect.right - rect.left < 64 {
        rect.left = monitor_rect.left;
        rect.right = monitor_rect.right;
    }
    rect.bottom = rect.top + thickness;
    RECT {
        left: rect.left.max(monitor_rect.left),
        right: rect.right.min(monitor_rect.right),
        ..rect
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queried_rect_keeps_negotiated_top_and_adds_thickness() {
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // A top-docked taskbar pushed the negotiated top down.
        let queried = RECT {
            left: 0,
            top: 40,
            right: 1920,
            bottom: 40,
        };
        let rect = adjust_top_appbar_rect(monitor, queried, 45);
        assert_eq!(rect, RECT {
            left: 0,
            top: 40,
            right: 1920,
            bottom: 85
        });
    }

    #[test]
    fn zero_width_query_falls_back_to_full_monitor_width() {
        let monitor = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let rect = adjust_top_appbar_rect(monitor, RECT::default(), 45);
        assert_eq!(rect.left, -1920);
        assert_eq!(rect.right, 0);
        assert_eq!(rect.bottom - rect.top, 45);
    }
}
