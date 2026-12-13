//! Fallbacks for non-Windows builds.

use std::time::Duration;

use crate::{
    DesktopAction, DesktopHost, DesktopSurface, DesktopTarget, DesktopUpdate, ItemVisual, PageGrid,
    RenderBackend, RenderError, SurfaceConfig,
};

/// A desktop host that is never available.
#[derive(Debug, Default)]
pub struct UnsupportedDesktopHost;

impl DesktopHost for UnsupportedDesktopHost {
    fn attach(&mut self) -> Result<(), RenderError> {
        Err(RenderError::Unsupported)
    }

    fn is_attached(&self) -> bool {
        false
    }

    fn targets(&self) -> &[DesktopTarget] {
        &[]
    }

    fn refresh(&mut self) -> Result<(), RenderError> {
        Err(RenderError::Unsupported)
    }
}

/// A render backend that is never available.
#[derive(Debug, Default)]
pub struct UnsupportedRenderBackend;

impl RenderBackend for UnsupportedRenderBackend {
    fn create_surface(
        &mut self,
        _config: &SurfaceConfig,
    ) -> Result<Box<dyn DesktopSurface>, RenderError> {
        Err(RenderError::Unsupported)
    }
}

/// Explorer's icon layer does not exist off Windows.
pub fn restore_explorer_icons() -> Result<(), RenderError> {
    Err(RenderError::Unsupported)
}

/// A desktop session that is never available off Windows.
#[derive(Debug, Default)]
pub struct DesktopSession;

impl DesktopSession {
    /// Always fails on unsupported platforms.
    pub fn new() -> Result<Self, RenderError> {
        Err(RenderError::Unsupported)
    }

    /// Always fails on unsupported platforms.
    pub fn attach(&mut self) -> Result<(), RenderError> {
        Err(RenderError::Unsupported)
    }

    /// Always fails on unsupported platforms.
    pub fn present(&mut self) -> Result<(), RenderError> {
        Err(RenderError::Unsupported)
    }

    /// Always fails on unsupported platforms.
    pub fn run(&mut self) -> Result<(), RenderError> {
        Err(RenderError::Unsupported)
    }

    /// Always fails on unsupported platforms.
    pub fn run_for(&mut self, _duration: Duration) -> Result<(), RenderError> {
        Err(RenderError::Unsupported)
    }

    /// Ignores the scene off Windows.
    pub fn set_items(&mut self, _items: Vec<ItemVisual>) {}

    /// Ignores the grid pages off Windows.
    pub fn set_grids(&mut self, _grids: Vec<PageGrid>) {}

    /// Ignores the action handler off Windows.
    pub fn set_action_handler(
        &mut self,
        _handler: impl FnMut(DesktopAction) -> Option<DesktopUpdate> + 'static,
    ) {
    }

    /// No monitors are covered.
    #[must_use]
    pub fn targets(&self) -> Vec<DesktopTarget> {
        Vec::new()
    }

    /// Always fails on unsupported platforms.
    pub fn take_over_icons(&mut self) -> Result<(), RenderError> {
        Err(RenderError::Unsupported)
    }

    /// Always fails on unsupported platforms.
    pub fn show_explorer_icons(&mut self) -> Result<(), RenderError> {
        Err(RenderError::Unsupported)
    }

    /// No monitors are covered.
    #[must_use]
    pub fn monitor_count(&self) -> usize {
        0
    }
}
