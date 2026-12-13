//! Desktop rendering contracts and the Windows WorkerW host.
//!
//! This crate is the only place allowed to touch Win32, Direct3D, Direct2D or
//! DirectComposition. The rest of the application talks to the small traits in
//! [`contract`] and never sees a raw handle.
//!
//! Step 3 establishes the contracts and the desktop-host attachment. The
//! D3D11/D2D/DComp surface implementation plugs into [`RenderBackend`] in a
//! later step; until then the Windows backend reports
//! [`RenderError::NotImplemented`] instead of pretending to render.

#![deny(unsafe_op_in_unsafe_fn)]

mod contract;
#[cfg(not(windows))]
mod unsupported;
#[cfg(windows)]
mod windows;

pub use contract::{
    DesktopHost, DesktopSurface, DesktopTarget, RenderBackend, RenderError, SurfaceConfig,
};

#[cfg(not(windows))]
pub use unsupported::{UnsupportedDesktopHost, UnsupportedRenderBackend};
#[cfg(windows)]
pub use windows::{WindowsDesktopHost, WindowsRenderBackend};
