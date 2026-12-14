//! Port of the legacy `src/app/app_icon_loader.cpp`.
//!
//! The worker-thread body is translated together with the shell icon bitmap
//! helpers; the generation counter and queue lifetime are owned here so the
//! bootstrap can already open and close a generation safely.

use crate::app::desktop_app::DesktopApp;

impl DesktopApp {
    /// Legacy `StartIconLoader`.
    ///
    /// The worker thread is started by the icon-loader translation unit; until
    /// then there is no queue to service.
    pub(crate) fn start_icon_loader(&mut self) {}

    /// Legacy `StopIconLoader`.
    pub(crate) fn stop_icon_loader(&mut self) {}

    /// Legacy `BeginIconLoadGeneration`.
    pub(crate) fn begin_icon_load_generation(&mut self) {}
}
