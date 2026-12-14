//! Desktop rendering contracts and the Windows D3D11/D2D/DComp layer.
//!
//! This crate is the only place allowed to touch Win32, Direct3D, Direct2D or
//! DirectComposition. The rest of the application talks to the small traits in
//! [`contract`] and never sees a raw handle.
//!
//! On Windows, [`DesktopSession`] attaches to the `Progman`/`WorkerW` host,
//! creates one composition surface per monitor, and drives a placeholder grid
//! through a thread timer. The session re-attaches after Explorer restarts and
//! rebuilds surfaces when the display topology changes.

#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(windows)]
mod collection_popup;
mod contract;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod inline_search;
#[cfg(windows)]
mod menu;
#[cfg(windows)]
mod rename_editor;
#[cfg(windows)]
mod surface;
#[cfg(windows)]
mod tray;
#[cfg(not(windows))]
mod unsupported;
#[cfg(windows)]
mod windows;

pub use contract::{
    CollectionEntry, CollectionFrame, CollectionView, DesktopAction, DesktopHost, DesktopSurface,
    DesktopTarget, DesktopUpdate, IconImage, ItemKind, ItemSlot, ItemVisual, PageGrid,
    RenderBackend, RenderError, SortKey, SurfaceConfig, WidgetDraw, WidgetVisual,
};

#[cfg(windows)]
pub use desktop::DesktopSession;
#[cfg(windows)]
pub use windows::{restore_explorer_icons, WindowsDesktopHost, WindowsRenderBackend};

#[cfg(not(windows))]
pub use unsupported::{
    restore_explorer_icons, DesktopSession, UnsupportedDesktopHost, UnsupportedRenderBackend,
};
