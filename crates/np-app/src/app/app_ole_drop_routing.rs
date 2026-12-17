//! Port of legacy `src/app/app_ole_drop_routing.cpp`.
//!
//! OLE surface classification, effect choice and coordinate conversion.

use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetCursorPos, GetDesktopWindow, IsChild, IsWindow, IsWindowVisible,
    WindowFromPoint, GA_ROOT,
};

use crate::app::desktop_app::DesktopApp;
use crate::core::drop_model::{MK_ALT, MK_CONTROL, MK_SHIFT};

impl DesktopApp {
    /// Legacy `IsSameWindowTree`.
    fn is_same_window_tree(parent: HWND, window: HWND) -> bool {
        !parent.0.is_null()
            && !window.0.is_null()
            && (window == parent ||
                // SAFETY: plain window-tree query.
                unsafe { IsChild(parent, window).as_bool() })
    }

    /// Legacy `IsKnownDesktopSurfaceWindow`.
    #[must_use]
    pub(crate) fn is_known_desktop_surface_window(&self, window: HWND) -> bool {
        if window.0.is_null() {
            return false;
        }
        // SAFETY: plain window-tree query.
        let mut root = unsafe { GetAncestor(window, GA_ROOT) };
        if root.0.is_null() {
            root = window;
        }

        if Self::is_same_window_tree(self.hwnd, window)
            || window == self.hwnd
            || root == self.hwnd
        {
            return true;
        }
        // The Lua inline editor belongs to the Lua panel suite.
        if Self::is_same_window_tree(self.hint_hwnd, window) || root == self.hint_hwnd {
            return true;
        }
        if Self::is_same_window_tree(self.control_hwnd, window) || root == self.control_hwnd {
            return true;
        }
        if Self::is_same_window_tree(self.input_hwnd, window) || root == self.input_hwnd {
            return true;
        }

        let is_surface = |candidate: HWND| {
            !candidate.0.is_null()
                && (window == candidate
                    || root == candidate ||
                    // SAFETY: plain window-tree query.
                    unsafe { IsChild(candidate, window).as_bool() })
        };
        if is_surface(self.desktop_windows.host)
            || is_surface(self.desktop_windows.progman)
            || is_surface(self.desktop_windows.def_view)
            || is_surface(self.desktop_windows.list_view)
        {
            return true;
        }

        // SAFETY: plain desktop window query.
        let desktop = unsafe { GetDesktopWindow() };
        window == desktop || root == desktop
    }

    /// Legacy `IsDesktopInteractionSurfaceWindow`.
    #[must_use]
    pub(crate) fn is_desktop_interaction_surface_window(&self, window: HWND) -> bool {
        if window.0.is_null() {
            return false;
        }
        if self.is_known_desktop_surface_window(window) {
            return true;
        }
        // SAFETY: plain window-tree query.
        let mut root = unsafe { GetAncestor(window, GA_ROOT) };
        if root.0.is_null() {
            root = window;
        }
        let belongs_to = |candidate: HWND| {
            !candidate.0.is_null()
                && (window == candidate
                    || root == candidate
                    // SAFETY: plain window-tree query.
                    || unsafe { IsChild(candidate, window).as_bool() })
        };
        if belongs_to(self.floating_dock_hwnd) {
            return true;
        }
        if self
            .dock_window_preview
            .as_ref()
            .is_some_and(|preview| belongs_to(preview.get_window()))
        {
            return true;
        }
        let compositor = self.desktop_backdrop_compositor.borrow();
        if compositor.is_backdrop_window(window) || compositor.is_backdrop_window(root) {
            return true;
        }
        let floating = &self.floating_dock_backdrop_compositor;
        floating.is_backdrop_window(window) || floating.is_backdrop_window(root)
    }

    /// Legacy `TryGetDesktopHoverPointFromCursor`.
    pub(crate) fn try_get_desktop_hover_point_from_cursor(&self, point: &mut POINT) -> bool {
        let mut screen_point = POINT::default();
        if self.hwnd.0.is_null()
            // SAFETY: plain window query.
            || !unsafe { IsWindow(Some(self.hwnd)).as_bool() }
            // SAFETY: plain cursor query.
            || unsafe { GetCursorPos(&mut screen_point) }.is_err()
        {
            return false;
        }
        // SAFETY: plain window hit-test.
        if !self.is_desktop_interaction_surface_window(unsafe { WindowFromPoint(screen_point) }) {
            return false;
        }

        let mut client_point = screen_point;
        // SAFETY: plain coordinate conversion.
        if !unsafe { ScreenToClient(self.hwnd, &mut client_point) }.as_bool() {
            return false;
        }
        *point = client_point;
        true
    }

    /// Legacy `IsExternalDropWindowAt`.
    #[must_use]
    pub(crate) fn is_external_drop_window_at(&self, client_point: POINT) -> bool {
        let mut screen_point = client_point;
        // SAFETY: plain coordinate conversion.
        let _ = unsafe { ClientToScreen(self.hwnd, &mut screen_point) };
        // SAFETY: plain window hit-test.
        let hit = unsafe { WindowFromPoint(screen_point) };
        if hit.0.is_null() || self.is_known_desktop_surface_window(hit) {
            return false;
        }
        // SAFETY: plain window-tree query.
        let mut root = unsafe { GetAncestor(hit, GA_ROOT) };
        if root.0.is_null() {
            root = hit;
        }
        // SAFETY: plain window query.
        unsafe { IsWindowVisible(root).as_bool() }
    }

    /// Legacy `ChooseDropEffect`.
    #[must_use]
    pub(crate) fn choose_drop_effect(&self, key_state: u32, allowed: DROPEFFECT) -> DROPEFFECT {
        if key_state & MK_ALT as u32 != 0 {
            return DROPEFFECT_LINK;
        }
        if key_state & MK_SHIFT as u32 != 0 {
            return DROPEFFECT_MOVE;
        }
        if key_state & MK_CONTROL as u32 != 0 {
            return DROPEFFECT_COPY;
        }

        let mut available = allowed & (DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK);
        if available.0 == 0 {
            available = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        }
        if available.contains(DROPEFFECT_MOVE) {
            return DROPEFFECT_MOVE;
        }
        if available.contains(DROPEFFECT_COPY) {
            return DROPEFFECT_COPY;
        }
        DROPEFFECT_LINK
    }

    /// Legacy `ScreenPointToClient`.
    #[must_use]
    pub(crate) fn screen_point_to_client(&self, screen: POINTL) -> POINT {
        let mut point = POINT {
            x: screen.x,
            y: screen.y,
        };
        // SAFETY: plain window query and coordinate conversion.
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            // SAFETY: `hwnd` is a live window checked above.
            let _ = unsafe { ScreenToClient(self.hwnd, &mut point) };
        }
        point
    }
}
