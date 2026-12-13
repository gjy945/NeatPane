//! Slint settings shell for NeatPane.
//!
//! The UI is compiled from `ui/app-window.slint` at build time. The Rust side
//! owns the window lifecycle: [`SettingsWindow::open`] creates the Slint
//! component on demand and [`SettingsWindow::close`] drops it again, so the
//! settings process only holds UI memory while the window is visible.

slint::include_modules!();

mod view_model;

pub use slint::run_event_loop;
pub use view_model::SettingsWindow;
