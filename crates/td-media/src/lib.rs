//! Media services for NeatPane.
//!
//! * [`MpvBackend`] loads libmpv at runtime, so a missing `mpv-2.dll` degrades
//!   to a normal error instead of a link failure.
//! * [`MediaEngine`] owns the libmpv backend on a dedicated worker thread;
//!   callers only send commands and receive events.
//! * [`WallpaperStore`] imports, lists and removes wallpaper packages, and can
//!   download one through a [`Downloader`] implementation.

#![deny(unsafe_op_in_unsafe_fn)]

mod mpv;
mod rules;
mod store;
mod worker;

pub use mpv::MpvBackend;
pub use rules::{RuleMonitor, SystemStateProbe};
pub use store::{
    DownloadError, DownloadedFile, Downloader, StoreError, WallpaperEntry, WallpaperKind,
    WallpaperManifest, WallpaperStore, WALLPAPER_STORE_SCHEMA_VERSION,
};
pub use worker::{MediaBackend, MediaCommand, MediaEngine, MediaError, MediaEvent};
