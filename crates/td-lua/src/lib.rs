//! Lua widget runtime for NeatPane.
//!
//! Widgets run in a fresh Lua state created with `StdLib::ALL_SAFE`. The
//! dangerous globals (`os`, `io`, `package`, `debug`, `dofile`, `loadfile`,
//! `require`) are removed, memory is capped, and an instruction hook aborts
//! runaway scripts. Host access is exposed only through the `neatpane` table.
//!
//! [`WidgetPackage`] validates a package directory before any script runs, and
//! rejects entries that escape the package root.

#![forbid(unsafe_code)]

mod legacy;
mod package;
mod runtime;
mod sandbox;

pub use legacy::{
    utc_now, LegacyDraw, LegacyLayout, LegacyWidgetError, LegacyWidgetRuntime, TimeSource,
};
pub use package::{
    PackageError, WidgetManifest, WidgetPackage, WidgetPackageStore, WidgetPermission,
};
pub use runtime::{WidgetRender, WidgetRuntime, WidgetRuntimeError};
pub use sandbox::{LuaSandbox, LuaSandboxError, NullHost, SandboxLimits, WidgetHost};
