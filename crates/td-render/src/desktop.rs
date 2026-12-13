//! Long-running desktop session: host lifetime, item input and recovery.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use td_core::Point;
use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, DispatchMessageW, GetCursorPos, GetMessageW,
    KillTimer, PostQuitMessage, SetForegroundWindow, SetTimer, TrackPopupMenu, TranslateMessage,
    MF_STRING, MSG, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_RBUTTONUP,
    WM_TIMER,
};

use crate::windows::{WindowsDesktopHost, WindowsRenderBackend};
use crate::{
    DesktopAction, DesktopHost, DesktopSurface, DesktopTarget, ItemVisual, RenderBackend,
    RenderError, SurfaceConfig,
};

const TICK_TIMER_ID: usize = 1;
const TICK_INTERVAL_MS: u32 = 500;
const MENU_OPEN: usize = 1;
const MENU_EXIT: usize = 2;

/// Enables Per-Monitor V2 DPI awareness once per process.
///
/// A manifest may already have set the awareness, in which case the call
/// fails with "access denied"; that is fine, so failures are ignored.
fn ensure_dpi_awareness() {
    static DPI: OnceLock<()> = OnceLock::new();
    DPI.get_or_init(|| {
        // SAFETY: the process-wide DPI context is set before any NeatPane
        // window exists; the return value is deliberately ignored.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    });
}

/// Keeps the thread in a single-threaded COM apartment while the session lives.
struct ComGuard;

impl ComGuard {
    fn new() -> Result<Self, RenderError> {
        // SAFETY: COM is initialized exactly once on this thread and balanced
        // by `Drop`.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result.is_err() {
            return Err(RenderError::Platform(format!(
                "CoInitializeEx failed: {result:?}"
            )));
        }
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` in `new`.
        unsafe { CoUninitialize() };
    }
}

struct MonitorSurface {
    target: DesktopTarget,
    surface: Box<dyn DesktopSurface>,
}

/// Owns the desktop host, one surface per monitor, the item scene and input.
pub struct DesktopSession {
    host: WindowsDesktopHost,
    backend: Option<WindowsRenderBackend>,
    surfaces: Vec<MonitorSurface>,
    items: Vec<ItemVisual>,
    hovered: Option<String>,
    selected: Option<String>,
    action_handler: Option<Box<dyn Fn(DesktopAction)>>,
    hide_icons: bool,
    _com: ComGuard,
}

impl DesktopSession {
    /// Attaches to the desktop and creates one surface per monitor.
    pub fn new() -> Result<Self, RenderError> {
        ensure_dpi_awareness();
        let com = ComGuard::new()?;
        let mut session = Self {
            host: WindowsDesktopHost::new(),
            backend: None,
            surfaces: Vec::new(),
            items: Vec::new(),
            hovered: None,
            selected: None,
            action_handler: None,
            hide_icons: false,
            _com: com,
        };
        session.attach()?;
        Ok(session)
    }

    /// (Re)attaches to `Progman`/`WorkerW` and rebuilds every surface.
    pub fn attach(&mut self) -> Result<(), RenderError> {
        self.surfaces.clear();
        self.backend = None;

        if !self.host.is_attached() || !self.host.is_host_alive() {
            self.host.attach()?;
        }

        let mut backend = WindowsRenderBackend::from_desktop(&self.host)?;
        let targets = self.host.targets().to_vec();
        let mut surfaces = Vec::with_capacity(targets.len());
        for target in targets {
            let surface = backend.create_surface(&SurfaceConfig::for_target(target.clone()))?;
            surfaces.push(MonitorSurface { target, surface });
        }

        self.backend = Some(backend);
        self.surfaces = surfaces;
        self.apply_items();

        if self.hide_icons {
            let _ = crate::windows::set_explorer_icons_visible(false);
        }
        Ok(())
    }

    /// Replaces the item scene and forwards each monitor its visible subset.
    pub fn set_items(&mut self, items: Vec<ItemVisual>) {
        self.items = items;
        self.apply_items();
    }

    /// Registers the callback for item actions such as opening a file.
    pub fn set_action_handler(&mut self, handler: impl Fn(DesktopAction) + 'static) {
        self.action_handler = Some(Box::new(handler));
    }

    /// Returns the monitors covered by the current surfaces.
    #[must_use]
    pub fn targets(&self) -> Vec<DesktopTarget> {
        self.surfaces
            .iter()
            .map(|entry| entry.target.clone())
            .collect()
    }

    /// Hides Explorer's icon layer so NeatPane owns the desktop items.
    ///
    /// The layer is restored by `show_explorer_icons`, by `Drop`, and by the
    /// `--restore-icons` command after a forced termination.
    pub fn take_over_icons(&mut self) -> Result<(), RenderError> {
        crate::windows::set_explorer_icons_visible(false)?;
        self.hide_icons = true;
        Ok(())
    }

    /// Restores Explorer's icon layer.
    pub fn show_explorer_icons(&mut self) -> Result<(), RenderError> {
        crate::windows::set_explorer_icons_visible(true)?;
        self.hide_icons = false;
        Ok(())
    }

    /// Presents one frame on every monitor, rebuilding after device loss.
    pub fn present(&mut self) -> Result<(), RenderError> {
        let mut device_lost = false;
        for entry in &mut self.surfaces {
            match entry.surface.present() {
                Ok(()) => {}
                Err(RenderError::DeviceLost) => {
                    device_lost = true;
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        if device_lost {
            self.attach()?;
        }
        Ok(())
    }

    /// One recovery tick: re-attach after Explorer restarts, follow topology
    /// changes, otherwise present.
    pub fn tick(&mut self) -> Result<(), RenderError> {
        if !self.host.is_attached() || !self.host.is_host_alive() {
            self.attach()?;
            return Ok(());
        }
        if self.host.refresh().is_ok() && !self.topology_matches() {
            self.attach()?;
            return Ok(());
        }
        self.update_hover();
        self.present()
    }

    fn topology_matches(&mut self) -> bool {
        let targets = self.host.targets();
        if targets.len() != self.surfaces.len() {
            return false;
        }
        self.surfaces.iter().zip(targets).all(|(entry, target)| {
            entry.target.monitor_id == target.monitor_id
                && entry.target.bounds == target.bounds
                && entry.target.dpi == target.dpi
                && entry.target.native_handle == target.native_handle
        })
    }

    /// Runs the desktop message loop until `WM_QUIT`.
    pub fn run(&mut self) -> Result<(), RenderError> {
        self.run_until(None)
    }

    /// Runs the desktop message loop for a bounded time.
    ///
    /// Used by smoke tests and demos so the process exits through `Drop` and
    /// restores Explorer's icon layer.
    pub fn run_for(&mut self, duration: Duration) -> Result<(), RenderError> {
        self.run_until(Some(Instant::now() + duration))
    }

    fn run_until(&mut self, deadline: Option<Instant>) -> Result<(), RenderError> {
        self.present()?;

        // SAFETY: the timer is owned by this thread and killed below.
        let timer = unsafe { SetTimer(None, TICK_TIMER_ID, TICK_INTERVAL_MS, None) };
        if timer == 0 {
            return Err(RenderError::Platform("SetTimer failed".into()));
        }

        let mut message = MSG::default();
        let mut result = Ok(());
        loop {
            // SAFETY: `message` is a live MSG and the loop runs on the thread
            // that owns every surface.
            let status = unsafe { GetMessageW(&mut message, None, 0, 0) };
            if status.0 == -1 {
                result = Err(RenderError::Platform("GetMessageW failed".into()));
                break;
            }
            if status.0 == 0 {
                break;
            }
            // SAFETY: standard message dispatch for the current thread.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if message.message == WM_TIMER && message.wParam.0 == TICK_TIMER_ID {
                if let Err(error) = self.tick() {
                    result = Err(error);
                    break;
                }
            } else {
                self.handle_input(&message);
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                break;
            }
        }

        // SAFETY: balances `SetTimer` above.
        let _ = unsafe { KillTimer(None, TICK_TIMER_ID) };
        result
    }

    /// Number of monitors currently covered by a surface.
    #[must_use]
    pub fn monitor_count(&self) -> usize {
        self.surfaces.len()
    }

    fn apply_items(&mut self) {
        for index in 0..self.surfaces.len() {
            let bounds = self.surfaces[index].target.bounds;
            let visible: Vec<ItemVisual> = self
                .items
                .iter()
                .filter(|item| bounds.intersect(&item.bounds).is_some())
                .map(|item| {
                    let mut item = item.clone();
                    item.selected = self.selected.as_deref() == Some(item.id.as_str())
                        || self.hovered.as_deref() == Some(item.id.as_str());
                    item
                })
                .collect();
            self.surfaces[index].surface.set_items(visible);
        }
    }

    /// Highlights the item under the system cursor.
    fn update_hover(&mut self) {
        let mut point = POINT::default();
        // SAFETY: `point` is a valid POINT for the call.
        let hovered = if unsafe { GetCursorPos(&mut point) }.is_ok() {
            let point = Point::new(point.x, point.y);
            self.item_at(point).map(|item| item.id.clone())
        } else {
            None
        };

        if hovered != self.hovered {
            self.hovered = hovered;
            self.apply_items();
        }
    }

    fn surface_hwnd(&self, hwnd: HWND) -> Option<HWND> {
        let handle = hwnd.0 as usize;
        self.surfaces
            .iter()
            .any(|entry| entry.surface.native_handle() == handle)
            .then_some(hwnd)
    }

    fn item_at(&self, point: Point) -> Option<&ItemVisual> {
        self.items.iter().find(|item| item.bounds.contains(point))
    }

    fn handle_input(&mut self, message: &MSG) {
        let Some(hwnd) = self.surface_hwnd(message.hwnd) else {
            return;
        };

        let mut screen = POINT {
            x: signed_loword(message.lParam.0),
            y: signed_highword(message.lParam.0),
        };
        // SAFETY: `hwnd` is a live surface window and `screen` is valid.
        if !unsafe { ClientToScreen(hwnd, &mut screen) }.as_bool() {
            return;
        }
        let point = Point::new(screen.x, screen.y);

        match message.message {
            WM_LBUTTONDOWN => {
                let id = self.item_at(point).map(|item| item.id.clone());
                self.select(id);
            }
            WM_LBUTTONDBLCLK => {
                if let Some(id) = self.item_at(point).map(|item| item.id.clone()) {
                    self.open(id);
                }
            }
            WM_RBUTTONUP => self.show_context_menu(hwnd, screen),
            _ => {}
        }
    }

    fn select(&mut self, id: Option<String>) {
        if self.selected != id {
            self.selected = id;
            self.apply_items();
        }
    }

    fn open(&self, id: String) {
        if let Some(handler) = &self.action_handler {
            handler(DesktopAction::Open { id });
        }
    }

    fn show_context_menu(&self, hwnd: HWND, point: POINT) {
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };
        let hit = self
            .item_at(Point::new(point.x, point.y))
            .map(|item| item.id.clone());

        // SAFETY: `menu` is a live popup menu and the strings outlive the call.
        unsafe {
            if hit.is_some() {
                let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("打开 / Open"));
            }
            let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("退出 NeatPane / Exit"));
        }

        // SAFETY: the owner window is live; the menu is destroyed below.
        let _ = unsafe { SetForegroundWindow(hwnd) };
        let command = unsafe {
            TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                hwnd,
                None,
            )
        }
        .0 as usize;
        // SAFETY: `menu` is no longer used after this call.
        let _ = unsafe { DestroyMenu(menu) };

        match command {
            MENU_OPEN => {
                if let Some(id) = hit {
                    self.open(id);
                }
            }
            MENU_EXIT => {
                // SAFETY: posting WM_QUIT to the current thread ends `run`.
                unsafe { PostQuitMessage(0) };
            }
            _ => {}
        }
    }
}

fn signed_loword(value: isize) -> i32 {
    (value as u16) as i16 as i32
}

fn signed_highword(value: isize) -> i32 {
    ((value as usize >> 16) as u16) as i16 as i32
}

impl Drop for DesktopSession {
    fn drop(&mut self) {
        if self.hide_icons {
            let _ = crate::windows::set_explorer_icons_visible(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{signed_highword, signed_loword};

    #[test]
    fn mouse_coordinates_decode_signed_words() {
        let packed = (300isize) << 16 | 100;
        assert_eq!(signed_loword(packed), 100);
        assert_eq!(signed_highword(packed), 300);

        // -5 in the low word and -7 in the high word.
        let negative = 0xFFF9isize << 16 | 0xFFFB;
        assert_eq!(signed_loword(negative), -5);
        assert_eq!(signed_highword(negative), -7);
    }
}
