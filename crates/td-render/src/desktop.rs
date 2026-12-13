//! Long-running desktop session: host lifetime, monitor topology and recovery.

use std::sync::OnceLock;

use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, SetTimer, TranslateMessage, MSG, WM_TIMER,
};

use crate::windows::{WindowsDesktopHost, WindowsRenderBackend};
use crate::{
    DesktopHost, DesktopSurface, DesktopTarget, RenderBackend, RenderError, SurfaceConfig,
};

const TICK_TIMER_ID: usize = 1;
const TICK_INTERVAL_MS: u32 = 500;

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

/// Owns the desktop host, one surface per monitor and the recovery loop.
pub struct DesktopSession {
    host: WindowsDesktopHost,
    backend: Option<WindowsRenderBackend>,
    surfaces: Vec<MonitorSurface>,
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
}
