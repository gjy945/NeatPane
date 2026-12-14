//! From-scratch 1:1 port of the legacy TidyDesktop C++ application.
//!
//! Files mirror the old `src/` tree one by one. The old `td-*` crates stay in
//! the workspace only as a reference implementation until this port replaces
//! them.

#![cfg(windows)]
#![allow(dead_code)]

pub mod atomic_file;
pub mod category_settings;
pub mod collection_popup_layout;
pub mod constants;
pub mod core;
pub mod data_paths;
pub mod deployment_context;
pub mod dock_rename_layout;
pub mod dock_settings;
pub mod dock_settings_rules;
pub mod folder_sort_rules;
pub mod general_settings;
pub mod item_layout_rules;
pub mod json_value;
pub mod l10n;
pub mod language_fallback;
pub mod layout_storage;
pub mod navigation_settings;
pub mod personalization;
pub mod portable_data_migration;
pub mod taskbar_hook_protocol;
pub mod types;
pub mod ui_theme;
