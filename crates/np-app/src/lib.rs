//! From-scratch 1:1 port of the legacy TidyDesktop C++ application.
//!
//! Files mirror the old `src/` tree one by one. The old `td-*` crates stay in
//! the workspace only as a reference implementation until this port replaces
//! them.

#![cfg(windows)]
#![allow(dead_code)]

pub mod app;
pub mod atomic_file;
pub mod autostart_task;
pub mod calendar_service;
pub mod category_settings;
pub mod collection_popup_layout;
pub mod constants;
pub mod core;
pub mod crashlog;
pub mod data_paths;
pub mod deployment_context;
pub mod desktop_hover_rules;
pub mod desktop_item_reference_migration;
pub mod desktop_window_discovery_rules;
pub mod display_topology_refresh;
pub mod dock_collection_icon_rules;
pub mod dock_drop_rules;
pub mod dock_folder_rules;
pub mod dock_launch_animation;
pub mod dock_window_preview;
pub mod dock_magnification;
pub mod dock_rename_layout;
pub mod dock_settings;
pub mod dock_settings_rules;
pub mod dock_window_rules;
pub mod dock_window_transition;
pub mod everything_search;
pub mod floating_dock_rules;
pub mod folder_self_drop_rules;
pub mod folder_sort_rules;
pub mod full_data_backup;
pub mod general_settings;
pub mod hotkey_utils;
pub mod http_runtime;
pub mod item_layout_rules;
pub mod item_location;
pub mod json_value;
pub mod l10n;
pub mod language_fallback;
pub mod layout_storage;
pub mod menu_fluent_glyphs;
pub mod menu_icon_render;
pub mod menu_quick_icon;
pub mod component_preview;
pub mod modern_menu;
pub mod modern_menu_appearance_rules;
pub mod name_pinyin;
pub mod navigation_settings;
pub mod personalization;
pub mod pinyin_full_table;
pub mod popup_animation_rules;
pub mod popup_drag_rules;
pub mod portable_data_migration;
pub mod quick_navigation_animation_rules;
pub mod quick_navigation_rules;
pub mod resource;
pub mod right_click_contract;
pub mod search_match;
pub mod settings;
pub mod settings_slint;
pub mod settings_window;
pub mod settings_window_host;
pub mod shell_context_menu_invoke;
pub mod shell_context_menu_site;
pub mod shell_file_operation_worker;
pub mod shell_item_visibility;
pub mod shortcut_application_rules;
pub mod single_instance;
pub mod steam_workshop_source;
pub mod steam_workshop_sync;
pub mod system_snapshot;
pub mod taskbar_dynamic;
pub mod taskbar_hook;
pub mod taskbar_hook_protocol;
pub mod types;
pub mod ui_animation_scheduler;
pub mod ui_animation_scheduler_rules;
pub mod ui_theme;
pub mod utils;
pub mod wallpaper;
pub mod widget_engine;
pub mod widget_package;
pub mod widget_preview_scene;
pub mod widget_scroll_rules;
pub mod widget_spacing_rules;
pub mod widget_visibility_rules;
pub mod widgets;
