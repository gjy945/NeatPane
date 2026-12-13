//! Fallbacks for non-Windows builds.

use crate::{
    DesktopHost, DesktopSurface, DesktopTarget, RenderBackend, RenderError, SurfaceConfig,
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

    /// No monitors are covered.
    #[must_use]
    pub fn monitor_count(&self) -> usize {
        0
    }
}
