//! Port of legacy `src/settings/web_settings_commands.cpp`.
//!
//! Registers the settings-related commands consumed by the WebView2 UI.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OPENFILENAMEW,
};

use crate::category_settings::CategorySettings;
use crate::data_paths::{
    get_data_directory_path, get_data_file_path, get_executable_directory_path,
};
use crate::deployment_context::{get_package_local_state_path, is_packaged, VERSION};
use crate::dock_settings::{
    make_transparent_taskbar_appearance, restart_windows_explorer,
    set_system_taskbar_alignment_centered, set_system_taskbar_policy,
    set_windows_system_light_theme_enabled, DockMonitorScope, DockPosition,
    SystemTaskbarDynamicRule, SystemTaskbarPolicy, SystemTaskbarThemeMode,
};
use crate::full_data_backup::FullDataBackupManager;
use crate::island::settings::IslandSettings;
use crate::json_value::{parse_json, JsonValue};
use crate::l10n;
use crate::personalization::{
    make_appearance_preset, normalize_appearance_preset_id, WidgetStyle, APPEARANCE_PRESET_CUSTOM,
};
use crate::portable_data_migration::copy_data_tree;
use crate::settings_window::SettingsWindow;
use crate::utils::{json_escape_utf8, write_diagnostic_log_entry, DiagnosticLogLevel};
use crate::widget_engine::WidgetEngine;
use crate::widget_spacing_rules;

pub(crate) fn json_str(value: &str) -> String {
    format!("\"{}\"", json_escape_utf8(value))
}

/// Formats a floating-point value like C++ `std::ostringstream` default
/// precision (6 significant digits).
pub(crate) fn format_g6(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    if !value.is_finite() {
        return format!("{value}");
    }
    let abs = value.abs();
    let exponent = abs.log10().floor() as i32;
    if !(-4..6).contains(&exponent) {
        let raw = format!("{:.*e}", 5, value);
        let Some(e_pos) = raw.find('e') else {
            return raw;
        };
        let mantissa = raw[..e_pos].trim_end_matches('0').trim_end_matches('.');
        let exp_value: i32 = raw[e_pos + 1..].parse().unwrap_or(0);
        let sign = if exp_value < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exp_value.abs())
    } else {
        let decimals = (5 - exponent).max(0) as usize;
        let mut text = format!("{:.*}", decimals, value);
        if text.contains('.') {
            while text.ends_with('0') {
                text.pop();
            }
            if text.ends_with('.') {
                text.pop();
            }
        }
        text
    }
}

fn json_f32(value: f32) -> String {
    format_g6(f64::from(value))
}

fn json_num_i(value: i32) -> String {
    value.to_string()
}

pub(crate) fn local_read_version_text() -> String {
    let mut path = get_executable_directory_path().join("version.json");
    if !path.exists() {
        path = get_data_file_path("version.json");
    }
    if let Ok(bytes) = std::fs::read(&path) {
        let text = String::from_utf8_lossy(&bytes);
        if let Ok(value) = parse_json(&text) {
            if value.is_object() {
                if let Some(version) = value.find("version") {
                    if version.is_string() {
                        return version.string.clone();
                    }
                }
            }
        }
    }
    "0.0.0.0".to_owned()
}

fn local_make_full_backup_manager() -> FullDataBackupManager {
    let mut state_root = get_package_local_state_path();
    if state_root.as_os_str().is_empty() {
        state_root = get_executable_directory_path();
    }
    FullDataBackupManager::new(
        state_root,
        get_data_directory_path(),
        VERSION.to_owned(),
        if is_packaged() {
            "installed".to_owned()
        } else {
            "portable".to_owned()
        },
    )
}

static FULL_BACKUP_BUSY: AtomicBool = AtomicBool::new(false);
static NEXT_BACKUP_OP_ID: AtomicU64 = AtomicU64::new(1);

struct BackupBusyGuard {
    armed: bool,
}

impl BackupBusyGuard {
    fn release(mut self) {
        self.armed = false;
        FULL_BACKUP_BUSY.store(false, Ordering::Release);
    }
}

impl Drop for BackupBusyGuard {
    fn drop(&mut self) {
        if self.armed {
            FULL_BACKUP_BUSY.store(false, Ordering::Release);
        }
    }
}

/// Runs a heavy full-data backup operation on a worker thread so the main
/// thread (and the settings UI) stays responsive, reporting throttled progress
/// and a final result through the Slint event channel.
fn spawn_full_backup_operation<F>(op: &'static str, restart: bool, work: F) -> String
where
    F: FnOnce(&mut dyn FnMut(&str, usize, usize)) -> crate::full_data_backup::OperationResult
        + Send
        + 'static,
{
    if FULL_BACKUP_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return "{\"error\":\"已有备份任务正在进行，请稍候\"}".to_owned();
    }
    let op_id = NEXT_BACKUP_OP_ID.fetch_add(1, Ordering::Relaxed);
    let guard = BackupBusyGuard { armed: true };
    let spawned = std::thread::Builder::new()
        .name(format!("neatpane-backup-{op}"))
        .spawn(move || {
            let guard = guard;
            let mut last_stage = String::new();
            let mut last_emit =
                Instant::now() - Duration::from_secs(1);
            let mut report = |stage: &str, done: usize, total: usize| {
                let now = Instant::now();
                let stage_changed = stage != last_stage;
                let completed = total > 0 && done >= total;
                if stage_changed
                    || completed
                    || now.duration_since(last_emit) >= Duration::from_millis(100)
                {
                    let json = format!(
                        "{{\"opId\":{op_id},\"op\":{},\"stage\":{},\"done\":{done},\"total\":{total}}}",
                        json_str(op),
                        json_str(stage),
                    );
                    crate::settings_slint::post_event_to_ui("backup.progress", &json);
                    last_stage.clear();
                    last_stage.push_str(stage);
                    last_emit = now;
                }
            };
            let result = work(&mut report);
            drop(report);
            guard.release();
            let json = format!(
                "{{\"opId\":{op_id},\"op\":{},\"ok\":{},\"restart\":{},\"error\":{}}}",
                json_str(op),
                result.ok,
                restart,
                json_str(&result.error),
            );
            crate::settings_slint::post_event_to_ui("backup.done", &json);
        });
    if let Err(error) = spawned {
        FULL_BACKUP_BUSY.store(false, Ordering::Release);
        return format!(
            "{{\"error\":{}}}",
            json_str(&format!("cannot start backup operation: {error}"))
        );
    }
    format!("{{\"started\":true,\"opId\":{op_id}}}")
}

fn dock_position_from_int(value: i32) -> DockPosition {
    match value {
        1 => DockPosition::Top,
        2 => DockPosition::Left,
        3 => DockPosition::Right,
        _ => DockPosition::Bottom,
    }
}

fn dock_position_index(position: DockPosition) -> i32 {
    match position {
        DockPosition::Bottom => 0,
        DockPosition::Top => 1,
        DockPosition::Left => 2,
        DockPosition::Right => 3,
    }
}

fn monitor_scope_from_int(value: i32) -> DockMonitorScope {
    match value {
        1 => DockMonitorScope::Last,
        2 => DockMonitorScope::All,
        _ => DockMonitorScope::First,
    }
}

fn monitor_scope_index(scope: DockMonitorScope) -> i32 {
    match scope {
        DockMonitorScope::First => 0,
        DockMonitorScope::Last => 1,
        DockMonitorScope::All => 2,
    }
}

fn truncate_bytes_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

pub(crate) fn bool_str(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

fn topbar_settings_json(settings: &IslandSettings) -> String {
    format!(
        "{{\"enabled\":{},\"monitor\":{},\"theme\":{},\"material\":{},\"showMediaCenter\":{},\"showClipboard\":{},\"showScreenshot\":{},\"hoverExpand\":{},\"lowPowerMode\":{},\"reducedMotion\":{},\"autoPopup\":{},\"gameMode\":{},\"leftCompactWidget\":{},\"rightCompactWidget\":{},\"edgeEcho\":{},\"mute\":{},\"easterEggs\":{},\"dodgePointer\":{},\"autoHideIdle\":{},\"hiddenHoverWake\":{},\"showWeather\":{},\"maxWidthDip\":{}}}",
        bool_str(settings.enabled),
        json_str(&settings.monitor),
        json_str(&settings.theme),
        json_str(&settings.material),
        bool_str(settings.show_media),
        bool_str(settings.show_clipboard),
        bool_str(settings.show_screenshot),
        bool_str(settings.hover_expand),
        bool_str(settings.low_power),
        bool_str(settings.reduced_motion),
        bool_str(settings.auto_popup),
        bool_str(settings.game_mode),
        json_str(&settings.left_compact_widget),
        json_str(&settings.right_compact_widget),
        bool_str(settings.edge_echo),
        bool_str(settings.mute),
        bool_str(settings.easter_eggs),
        bool_str(settings.dodge_pointer),
        bool_str(settings.auto_hide_idle),
        bool_str(settings.hidden_hover_wake),
        bool_str(settings.show_weather),
        settings.max_width_dip,
    )
}

/// Applies a sparse per-widget style patch (`group = "widget:<id>"`).
fn write_widget_style(settings: &mut SettingsWindow, widget_id: &str, data: &JsonValue) -> String {
    let global = settings.personalization_.clone();
    let mut style = settings
        .widget_style_targets_provider_
        .as_mut()
        .and_then(|provider| provider().into_iter().find(|t| t.id == widget_id))
        .map(|target| target.style)
        .unwrap_or_default();
    let mut changed = false;

    if let Some(v) = data.find("backgroundPreset") {
        if v.is_number() {
            let preset = v.number as i32;
            if preset < 0 {
                style.clear_palette();
            } else if normalize_appearance_preset_id(preset) == APPEARANCE_PRESET_CUSTOM {
                style.begin_custom_palette(&global);
            } else {
                style.apply_palette_preset(preset);
            }
            changed = true;
        }
    }
    if let Some(v) = data.find("reset") {
        if v.is_string() && style.clear_field(&v.string) {
            changed = true;
        }
    }
    if let Some(v) = data.find("clearAll") {
        if v.is_boolean() && v.boolean {
            style = WidgetStyle::default();
            changed = true;
        }
    }
    if let Some(v) = data.find("copyFrom") {
        if v.is_string() {
            let source = v.string.as_str();
            if source == "global" {
                let mut copied = WidgetStyle::from_resolved(&global);
                copied.show_item_titles = None;
                style = copied;
                changed = true;
            } else if let Some(from) = settings
                .widget_style_targets_provider_
                .as_mut()
                .and_then(|provider| provider().into_iter().find(|t| t.id == source))
            {
                style = WidgetStyle::from_resolved(&from.resolved);
                changed = true;
            }
        }
    }
    for key in [
        "widgetBgR",
        "widgetBgG",
        "widgetBgB",
        "widgetAlpha",
        "widgetBorderR",
        "widgetBorderG",
        "widgetBorderB",
        "widgetBorderAlpha",
        "gradientEndA",
        "glassEnabled",
        "glassBlurRadius",
        "acrylicEnabled",
        "contentTheme",
        "cornerRadius",
        "barHeight",
        "iconOpacity",
        "titleOpacity",
        "showIconTitles",
        "compactRowGapPct",
    ] {
        if let Some(v) = data.find(key) {
            if style.apply_patch(key, v) {
                changed = true;
            }
        }
    }
    if changed {
        if let Some(callback) = settings.widget_style_edit_callback_.as_mut() {
            callback(widget_id, &style);
        }
    }
    "{\"ok\":true}".to_owned()
}

fn mark_personalization(settings: &mut SettingsWindow) {
    settings.personalization_dirty_ = true;
    settings.personalization_preview_dirty_ = true;
    settings.personalization_save_requested_ = true;
}

fn mark_dock(settings: &mut SettingsWindow) {
    settings.dock_settings_dirty_ = true;
    settings.dock_settings_preview_dirty_ = true;
    settings.dock_settings_save_requested_ = true;
}

fn call_display_changed(settings: &mut SettingsWindow) {
    if let Some(callback) = settings.display_settings_changed_callback_.as_mut() {
        callback();
    }
}

fn call_language_changed(settings: &mut SettingsWindow) {
    if let Some(callback) = settings.language_changed_callback_.as_mut() {
        callback();
    }
}

fn call_reload(settings: &mut SettingsWindow) {
    if let Some(callback) = settings.reload_callback_.as_mut() {
        callback();
    }
}

fn call_layout_restore(settings: &mut SettingsWindow) {
    if let Some(callback) = settings.layout_restore_callback_.as_mut() {
        callback();
    }
}

fn call_personalization_preview_changed(settings: &mut SettingsWindow) {
    let preview = settings.personalization_.clone();
    if let Some(callback) = settings.personalization_preview_changed_callback_.as_mut() {
        callback(&preview);
    }
}

fn call_dock_changed(settings: &mut SettingsWindow) {
    if let Some(callback) = settings.dock_settings_changed_callback_.as_mut() {
        callback();
    }
}

fn call_category_changed(settings: &mut SettingsWindow) {
    if let Some(callback) = settings.category_settings_changed_callback_.as_mut() {
        callback();
    }
}

fn call_animation_diagnostics_toggle(settings: &mut SettingsWindow, enabled: bool) {
    if let Some(callback) = settings.animation_diagnostics_toggle_callback_.as_mut() {
        callback(enabled);
    }
}

fn component_spacing_maximum(settings: &mut SettingsWindow) -> f32 {
    if let Some(provider) = settings.component_spacing_maximum_provider_.as_mut() {
        provider()
    } else {
        widget_spacing_rules::MAXIMUM_COMPONENT_SCALE
    }
}

fn apply_dynamic_rule(data: &JsonValue, key: &str, rule: &mut SystemTaskbarDynamicRule) -> bool {
    let Some(rule_value) = data.find(key) else {
        return false;
    };
    if !rule_value.is_object() {
        return false;
    }
    let mut dirty = false;
    if let Some(value) = rule_value.find("enabled") {
        if value.is_boolean() {
            rule.enabled = value.boolean;
            dirty = true;
        }
    }
    if let Some(value) = rule_value.find("themeMode") {
        if value.is_number() {
            rule.theme_mode = SystemTaskbarThemeMode::from_index(value.number as i32);
            dirty = true;
        }
    }
    if let Some(value) = rule_value.find("contentTheme") {
        if value.is_number() {
            rule.content_theme = value.number as i32;
            dirty = true;
        }
    }
    dirty
}

impl SettingsWindow {
    pub fn register_web_settings_commands(&mut self) {
        if self.web_ui_.is_none() {
            return;
        }
        // Legacy `RegisterWebCommands` registers the wallpaper/store/rotation
        // suite first, then delegates to the general settings commands.
        self.register_wallpaper_web_commands();
        let this = self as *mut SettingsWindow;
        let Some(ui) = self.web_ui_.as_ref() else {
            return;
        };

        // ── settings.read ───────────────────────────────────────────────
        ui.register_command(
            "settings.read",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                let authorized_max_scale = component_spacing_maximum(settings);
                let component_spacing_max =
                    std::cmp::max(50, (authorized_max_scale * 100.0).round() as i32);
                let mut os = String::new();
                let _ = write!(
                    os,
                    "{{\"general\":{{\"autoStart\":{},\"softwareDesktopEnabled\":{},\"language\":{},\"doubleClickHide\":{},\"themeMode\":{}}},",
                    bool_str(settings.is_auto_start_enabled()),
                    bool_str(settings.general_settings_.software_desktop_enabled),
                    json_str(&settings.general_settings_.language),
                    bool_str(settings.general_settings_.double_click_hide_desktop),
                    settings.general_settings_.theme_mode,
                );
                let p = &settings.personalization_;
                let _ = write!(
                    os,
                    "\"personalization\":{{\"backgroundPreset\":{},\"widgetBgR\":{},\"widgetBgG\":{},\"widgetBgB\":{},\"widgetAlpha\":{},\"widgetBorderR\":{},\"widgetBorderG\":{},\"widgetBorderB\":{},\"widgetBorderAlpha\":{},\"gradientEnabled\":{},\"gradientEndA\":{},\"glassEnabled\":{},\"glassBlurRadius\":{},\"acrylicEnabled\":{},\"contentTheme\":{},\"contextMenuStyle\":{},\"cornerRadius\":{},\"barHeight\":{},\"categorizedTabFontSize\":{},\"componentSpacingPct\":{},\"componentSpacingMax\":{},\"iconOpacity\":{},\"titleOpacity\":{},\"dockIconOpacity\":{},\"dockTitleOpacity\":{},\"showIconTitles\":{},\"compactRowGap\":{}}},",
                    p.background_preset,
                    json_f32(p.widget_bg_r),
                    json_f32(p.widget_bg_g),
                    json_f32(p.widget_bg_b),
                    json_f32(p.widget_alpha),
                    json_f32(p.widget_border_r),
                    json_f32(p.widget_border_g),
                    json_f32(p.widget_border_b),
                    json_f32(p.widget_border_alpha),
                    bool_str(p.gradient_end_a > 0.001),
                    json_f32(p.gradient_end_a),
                    bool_str(p.glass_enabled),
                    json_f32(p.glass_blur_radius),
                    bool_str(p.acrylic_enabled),
                    p.content_theme,
                    p.context_menu_style,
                    json_f32(p.corner_radius),
                    json_f32(p.bar_height),
                    json_f32(p.categorized_tab_font_size),
                    settings.component_spacing_pct_,
                    component_spacing_max,
                    json_f32(p.icon_opacity),
                    json_f32(p.title_opacity),
                    json_f32(p.dock_icon_opacity),
                    json_f32(p.dock_title_opacity),
                    bool_str(p.show_icon_titles),
                    json_f32(p.compact_row_gap),
                );
                let targets = settings
                    .widget_style_targets_provider_
                    .as_mut()
                    .map(|provider| provider())
                    .unwrap_or_default();
                let mut widget_styles = String::from("[");
                for (index, target) in targets.iter().enumerate() {
                    if index > 0 {
                        widget_styles.push(',');
                    }
                    let _ = write!(
                        widget_styles,
                        "{{\"id\":{},\"name\":{},\"kind\":{},\"style\":{{",
                        json_str(&target.id),
                        json_str(&target.name),
                        json_str(&target.kind),
                    );
                    target.style.write_json_fields(&mut widget_styles);
                    let r = &target.resolved;
                    let _ = write!(
                        widget_styles,
                        "}},\"resolved\":{{\"backgroundPreset\":{},\"widgetBgR\":{},\"widgetBgG\":{},\"widgetBgB\":{},\"widgetAlpha\":{},\"widgetBorderR\":{},\"widgetBorderG\":{},\"widgetBorderB\":{},\"widgetBorderAlpha\":{},\"gradientEndA\":{},\"glassEnabled\":{},\"glassBlurRadius\":{},\"acrylicEnabled\":{},\"contentTheme\":{},\"cornerRadius\":{},\"barHeight\":{},\"iconOpacity\":{},\"titleOpacity\":{},\"showIconTitles\":{},\"compactRowGap\":{}}}}}",
                        r.background_preset,
                        json_f32(r.widget_bg_r),
                        json_f32(r.widget_bg_g),
                        json_f32(r.widget_bg_b),
                        json_f32(r.widget_alpha),
                        json_f32(r.widget_border_r),
                        json_f32(r.widget_border_g),
                        json_f32(r.widget_border_b),
                        json_f32(r.widget_border_alpha),
                        json_f32(r.gradient_end_a),
                        bool_str(r.glass_enabled),
                        json_f32(r.glass_blur_radius),
                        bool_str(r.acrylic_enabled),
                        r.content_theme,
                        json_f32(r.corner_radius),
                        json_f32(r.bar_height),
                        json_f32(r.icon_opacity),
                        json_f32(r.title_opacity),
                        bool_str(r.show_icon_titles),
                        json_f32(r.compact_row_gap),
                    );
                }
                widget_styles.push(']');
                let _ = write!(os, "\"widgetStyles\":{widget_styles},");
                // compactRowGap is emitted as part of the personalization
                // object below via a dedicated field appended there.
                let d = &settings.dock_settings_;
                let _ = write!(
                    os,
                    "\"dock\":{{\"enabled\":{},\"position\":{},\"edgeAttached\":{},\"floatingEdgeSwipe\":{},\"monitorScope\":{},\"showWindowsButton\":{},\"showFrequentItems\":{},\"keepWhenDesktopHidden\":{},\"frequentItemCount\":{},\"thicknessScale\":{},\"autoHideTaskbar\":{},\"taskbarPolicy\":{},\"taskbarAlignment\":{}}},",
                    bool_str(settings.dock_enabled_),
                    dock_position_index(d.position),
                    bool_str(d.edge_attached),
                    bool_str(d.floating_edge_swipe_enabled),
                    monitor_scope_index(d.monitor_scope),
                    bool_str(d.show_windows_button),
                    bool_str(d.show_frequent_items),
                    bool_str(d.keep_when_desktop_hidden),
                    d.frequent_item_count,
                    json_f32(d.thickness_scale),
                    bool_str(d.system_taskbar_auto_hide),
                    json_str(d.system_taskbar_policy.name()),
                    d.system_taskbar_alignment,
                );
                let _ = write!(
                    os,
                    "\"display\":{{\"iconSpacingPct\":{},\"itemFontSize\":{},\"itemFontWeight\":{},\"shortcutArrowMode\":{},\"iconBeautifyEnabled\":{},\"iconBeautifyMode\":{},\"iconBeautifyBgPreset\":{},\"iconBeautifyBgOpacity\":{},\"iconBeautifyGradientEnabled\":{},\"iconBeautifyGradientDirection\":{},\"iconBeautifyBgStartR\":{},\"iconBeautifyBgStartG\":{},\"iconBeautifyBgStartB\":{},\"iconBeautifyBgEndR\":{},\"iconBeautifyBgEndG\":{},\"iconBeautifyBgEndB\":{}}},",
                    settings.display_spacing_pct_,
                    json_f32(settings.item_font_size_),
                    json_f32(settings.item_font_weight_),
                    settings.shortcut_arrow_mode_,
                    bool_str(settings.icon_beautify_enabled_),
                    settings.icon_beautify_mode_,
                    settings.icon_beautify_bg_preset_,
                    json_f32(settings.icon_beautify_bg_opacity_),
                    bool_str(settings.icon_beautify_gradient_enabled_),
                    settings.icon_beautify_gradient_direction_,
                    json_f32(settings.icon_beautify_bg_start_r_),
                    json_f32(settings.icon_beautify_bg_start_g_),
                    json_f32(settings.icon_beautify_bg_start_b_),
                    json_f32(settings.icon_beautify_bg_end_r_),
                    json_f32(settings.icon_beautify_bg_end_g_),
                    json_f32(settings.icon_beautify_bg_end_b_),
                );
                let app = &d.system_taskbar_appearance;
                let _ = write!(
                    os,
                    "\"taskbar\":{{\"backdropEnabled\":{},\"followPersonalization\":{},\"contentTheme\":{},\"appearancePreset\":{},\"appearanceBgR\":{},\"appearanceBgG\":{},\"appearanceBgB\":{},\"appearanceAlpha\":{},\"appearanceBorderR\":{},\"appearanceBorderG\":{},\"appearanceBorderB\":{},\"appearanceBorderAlpha\":{},\"appearanceGlassEnabled\":{},\"appearanceGlassBlurRadius\":{},\"appearanceAcrylicEnabled\":{},\"appearanceContentTheme\":{},\"dynamicVisibleWindow\":{{\"enabled\":{},\"themeMode\":{},\"contentTheme\":{}}},\"dynamicMaximizedWindow\":{{\"enabled\":{},\"themeMode\":{},\"contentTheme\":{}}},\"dynamicShellUi\":{{\"enabled\":{},\"themeMode\":{},\"contentTheme\":{}}},\"windowsSystemLightTheme\":{}}},",
                    bool_str(d.system_taskbar_backdrop_enabled),
                    bool_str(d.system_taskbar_follow_personalization),
                    d.system_taskbar_content_theme,
                    app.background_preset,
                    json_f32(app.widget_bg_r),
                    json_f32(app.widget_bg_g),
                    json_f32(app.widget_bg_b),
                    json_f32(app.widget_alpha),
                    json_f32(app.widget_border_r),
                    json_f32(app.widget_border_g),
                    json_f32(app.widget_border_b),
                    json_f32(app.widget_border_alpha),
                    bool_str(app.glass_enabled),
                    json_f32(app.glass_blur_radius),
                    bool_str(app.acrylic_enabled),
                    app.content_theme,
                    bool_str(d.system_taskbar_visible_window.enabled),
                    d.system_taskbar_visible_window.theme_mode.as_index(),
                    d.system_taskbar_visible_window.content_theme,
                    bool_str(d.system_taskbar_maximized_window.enabled),
                    d.system_taskbar_maximized_window.theme_mode.as_index(),
                    d.system_taskbar_maximized_window.content_theme,
                    bool_str(d.system_taskbar_shell_ui.enabled),
                    d.system_taskbar_shell_ui.theme_mode.as_index(),
                    d.system_taskbar_shell_ui.content_theme,
                    bool_str(crate::dock_settings::is_windows_system_light_theme_enabled()),
                );
                let topbar = IslandSettings::load();
                let _ = write!(os, "\"topbar\":{},", topbar_settings_json(&topbar));
                let history = crate::island::model::load_history_file();
                let history_json = serde_json::to_string(
                    &crate::island::model::history_to_json(&history),
                )
                .unwrap_or_else(|_| "[]".to_owned());
                let _ = write!(os, "\"islandHistory\":{},", history_json);
                os.push_str("\"category\":{\"tabFontSize\":");
                let _ = write!(
                    os,
                    "{},\"rules\":[",
                    json_f32(settings.category_settings_.tab_font_size)
                );
                for (index, rule) in settings.category_settings_.rules.iter().enumerate() {
                    if index > 0 {
                        os.push(',');
                    }
                    let _ = write!(
                        os,
                        "{{\"id\":{},\"label\":{},\"extensions\":{}}}",
                        json_str(&rule.id),
                        json_str(&rule.custom_label),
                        json_str(&rule.extensions)
                    );
                }
                let _ = write!(
                    os,
                    "]}},\"debug\":{{\"unlocked\":{},\"animationDiagnosticsEnabled\":{}}},\"about\":{{\"version\":{},\"author\":{},\"packaged\":{}}}}}",
                    bool_str(settings.debug_unlocked_),
                    bool_str(settings.animation_diagnostics_enabled_),
                    json_str(&local_read_version_text()),
                    json_str("gjy945"),
                    bool_str(is_packaged()),
                );
                os
            }),
        );

        // ── settings.write ─────────────────────────────────────────────
        ui.register_command(
            "settings.write",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let group = args.find("group");
                let data = args.find("data");
                let (Some(group), Some(data)) = (group, data) else {
                    return "{\"error\":\"missing group or data\"}".to_owned();
                };
                if !group.is_string() || !data.is_object() {
                    return "{\"error\":\"missing group or data\"}".to_owned();
                }
                let g = group.string.clone();

                if g == "topbar" {
                    let mut top = IslandSettings::load();
                    if let Some(v) = data.find("enabled") {
                        if v.is_boolean() {
                            top.enabled = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("theme") {
                        if v.is_string() {
                            top.theme = v.string.clone();
                        }
                    }
                    if let Some(v) = data.find("monitor") {
                        if v.is_string() {
                            top.monitor = v.string.clone();
                        }
                    }
                    if let Some(v) = data.find("material") {
                        if v.is_string() {
                            top.material = v.string.clone();
                        }
                    }
                    if let Some(v) = data.find("showMediaCenter") {
                        if v.is_boolean() {
                            top.show_media = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("showClipboard") {
                        if v.is_boolean() {
                            top.show_clipboard = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("showScreenshot") {
                        if v.is_boolean() {
                            top.show_screenshot = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("hoverExpand") {
                        if v.is_boolean() {
                            top.hover_expand = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("lowPowerMode") {
                        if v.is_boolean() {
                            top.low_power = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("reducedMotion") {
                        if v.is_boolean() {
                            top.reduced_motion = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("autoPopup") {
                        if v.is_boolean() {
                            top.auto_popup = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("gameMode") {
                        if v.is_boolean() {
                            top.game_mode = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("leftCompactWidget") {
                        if v.is_string() {
                            top.left_compact_widget = v.string.clone();
                        }
                    }
                    if let Some(v) = data.find("rightCompactWidget") {
                        if v.is_string() {
                            top.right_compact_widget = v.string.clone();
                        }
                    }
                    if let Some(v) = data.find("edgeEcho") {
                        if v.is_boolean() {
                            top.edge_echo = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("mute") {
                        if v.is_boolean() {
                            top.mute = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("easterEggs") {
                        if v.is_boolean() {
                            top.easter_eggs = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("dodgePointer") {
                        if v.is_boolean() {
                            top.dodge_pointer = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("autoHideIdle") {
                        if v.is_boolean() {
                            top.auto_hide_idle = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("hiddenHoverWake") {
                        if v.is_boolean() {
                            top.hidden_hover_wake = v.boolean;
                        }
                    }
                    if let Some(v) = data.find("showWeather") {
                        if v.is_boolean() {
                            top.show_weather = v.boolean;
                            if v.boolean {
                                if top.right_compact_widget == "none" {
                                    top.right_compact_widget = "weather".to_string();
                                }
                            } else if top.right_compact_widget == "weather" {
                                top.right_compact_widget = "none".to_string();
                            }
                        }
                    }
                    if let Some(v) = data.find("maxWidthDip") {
                        if v.is_number() {
                            top.max_width_dip = v.number.round() as i32;
                        }
                    }
                    top.normalize();
                    top.save();
                    settings.topbar_settings_dirty_ = true;
                    return "{\"ok\":true}".to_string();
                }

                if g == "general" {
                    if let Some(v) = data.find("autoStart") {
                        if v.is_boolean() {
                            settings.set_auto_start(v.boolean);
                        }
                    }
                    if let Some(v) = data.find("softwareDesktopEnabled") {
                        if v.is_boolean() {
                            settings.general_settings_.software_desktop_enabled = v.boolean;
                            settings.general_settings_dirty_ = true;
                        }
                    }
                    if let Some(v) = data.find("doubleClickHide") {
                        if v.is_boolean() {
                            settings.general_settings_.double_click_hide_desktop = v.boolean;
                            settings.general_settings_dirty_ = true;
                        }
                    }
                    if let Some(v) = data.find("language") {
                        if v.is_string() {
                            let language = truncate_bytes_utf8(&v.string, 84);
                            settings.general_settings_.language = language.clone();
                            l10n::set_language(&language);
                            settings.general_settings_dirty_ = true;
                            call_language_changed(settings);
                            settings.render_requested_ = true;
                        }
                    }
                    if let Some(v) = data.find("themeMode") {
                        if v.is_number() {
                            let mode = (v.number as i32).clamp(0, 2);
                            settings.general_settings_.theme_mode = mode;
                            settings.general_settings_dirty_ = true;
                            crate::settings_slint::post_event_to_ui(
                                "theme.changed",
                                &format!("{{\"mode\":{mode}}}"),
                            );
                        }
                    }
                    return "{\"ok\":true}".to_owned();
                }

                if let Some(widget_id) = g.strip_prefix("widget:") {
                    return write_widget_style(settings, widget_id, data);
                }

                if g == "personalization" {
                    if let Some(v) = data.find("backgroundPreset") {
                        if v.is_number() {
                            let preset = normalize_appearance_preset_id(v.number as i32);
                            let current = settings.personalization_.background_preset;
                            if preset != APPEARANCE_PRESET_CUSTOM {
                                if current == APPEARANCE_PRESET_CUSTOM {
                                    settings.personalization_.remember_custom_snapshot();
                                }
                                let corner_radius = settings.personalization_.corner_radius;
                                let bar_height = settings.personalization_.bar_height;
                                let categorized_tab_font_size =
                                    settings.personalization_.categorized_tab_font_size;
                                let context_menu_style =
                                    settings.personalization_.context_menu_style;
                                let icon_opacity = settings.personalization_.icon_opacity;
                                let title_opacity = settings.personalization_.title_opacity;
                                let dock_icon_opacity = settings.personalization_.dock_icon_opacity;
                                let dock_title_opacity =
                                    settings.personalization_.dock_title_opacity;
                                let show_icon_titles = settings.personalization_.show_icon_titles;
                                let compact_row_gap = settings.personalization_.compact_row_gap;
                                let snapshot = settings.personalization_.custom_snapshot.take();
                                settings.personalization_ = make_appearance_preset(preset);
                                settings.personalization_.corner_radius = corner_radius;
                                settings.personalization_.bar_height = bar_height;
                                settings.personalization_.categorized_tab_font_size =
                                    categorized_tab_font_size;
                                settings.personalization_.context_menu_style = context_menu_style;
                                settings.personalization_.icon_opacity = icon_opacity;
                                settings.personalization_.title_opacity = title_opacity;
                                settings.personalization_.dock_icon_opacity = dock_icon_opacity;
                                settings.personalization_.dock_title_opacity = dock_title_opacity;
                                settings.personalization_.show_icon_titles = show_icon_titles;
                                settings.personalization_.compact_row_gap = compact_row_gap;
                                settings.personalization_.custom_snapshot = snapshot;
                            } else if current != APPEARANCE_PRESET_CUSTOM {
                                // Switching back to 「自定义」 restores the
                                // values edited last time instead of defaults.
                                let snapshot = settings.personalization_.custom_snapshot.clone();
                                if let Some(snapshot) = snapshot {
                                    settings.personalization_.restore_custom_snapshot(&snapshot);
                                } else {
                                    let fresh = make_appearance_preset(APPEARANCE_PRESET_CUSTOM);
                                    settings.personalization_.copy_palette_from(&fresh);
                                }
                                settings.personalization_.background_preset =
                                    APPEARANCE_PRESET_CUSTOM;
                            }
                            mark_personalization(settings);
                        }
                    } else if [
                        "widgetBgR",
                        "widgetBgG",
                        "widgetBgB",
                        "widgetAlpha",
                        "widgetBorderR",
                        "widgetBorderG",
                        "widgetBorderB",
                        "widgetBorderAlpha",
                        "gradientEndA",
                        "glassEnabled",
                        "glassBlurRadius",
                        "acrylicEnabled",
                        "contentTheme",
                    ]
                    .iter()
                    .any(|key| data.find(key).is_some())
                    {
                        // Editing the panel palette turns the active preset
                        // into the editable custom one.
                        settings.personalization_.background_preset = APPEARANCE_PRESET_CUSTOM;
                        mark_personalization(settings);
                    }
                    macro_rules! apply_float {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_number() {
                                    settings.personalization_.$field = v.number as f32;
                                    mark_personalization(settings);
                                }
                            }
                        };
                    }
                    macro_rules! apply_bool {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_boolean() {
                                    settings.personalization_.$field = v.boolean;
                                    mark_personalization(settings);
                                }
                            }
                        };
                    }
                    macro_rules! apply_int {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_number() {
                                    settings.personalization_.$field = v.number as i32;
                                    mark_personalization(settings);
                                }
                            }
                        };
                    }
                    apply_float!("widgetBgR", widget_bg_r);
                    apply_float!("widgetBgG", widget_bg_g);
                    apply_float!("widgetBgB", widget_bg_b);
                    apply_float!("widgetAlpha", widget_alpha);
                    apply_float!("widgetBorderR", widget_border_r);
                    apply_float!("widgetBorderG", widget_border_g);
                    apply_float!("widgetBorderB", widget_border_b);
                    apply_float!("widgetBorderAlpha", widget_border_alpha);
                    apply_float!("gradientEndA", gradient_end_a);
                    apply_float!("glassBlurRadius", glass_blur_radius);
                    apply_bool!("glassEnabled", glass_enabled);
                    apply_bool!("acrylicEnabled", acrylic_enabled);
                    apply_int!("contentTheme", content_theme);
                    apply_int!("contextMenuStyle", context_menu_style);
                    apply_float!("cornerRadius", corner_radius);
                    apply_float!("barHeight", bar_height);
                    apply_float!("categorizedTabFontSize", categorized_tab_font_size);
                    apply_float!("iconOpacity", icon_opacity);
                    apply_float!("titleOpacity", title_opacity);
                    apply_float!("dockIconOpacity", dock_icon_opacity);
                    apply_float!("dockTitleOpacity", dock_title_opacity);
                    apply_bool!("showIconTitles", show_icon_titles);
                    if let Some(v) = data.find("compactRowGapPct") {
                        if v.is_number() {
                            settings.personalization_.compact_row_gap =
                                ((v.number as f32) / 100.0).clamp(0.0, 3.0);
                            mark_personalization(settings);
                        }
                    }
                    if settings.personalization_dirty_
                        && settings.personalization_.background_preset == APPEARANCE_PRESET_CUSTOM
                    {
                        settings.personalization_.remember_custom_snapshot();
                    }

                    if let Some(v) = data.find("componentSpacingPct") {
                        if v.is_number() {
                            settings.component_spacing_pct_ = v.number as i32;
                            let max_scale = component_spacing_maximum(settings);
                            settings.component_spacing_scale_ =
                                widget_spacing_rules::clamp_component_scale(
                                    settings.component_spacing_pct_ as f32 / 100.0,
                                    max_scale,
                                );
                            call_display_changed(settings);
                        }
                    }

                    if settings.personalization_dirty_ {
                        call_personalization_preview_changed(settings);
                    }
                    return "{\"ok\":true}".to_owned();
                }

                if g == "dock" {
                    macro_rules! dock_bool {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_boolean() {
                                    settings.dock_settings_.$field = v.boolean;
                                    mark_dock(settings);
                                }
                            }
                        };
                    }
                    macro_rules! dock_int {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_number() {
                                    settings.dock_settings_.$field = v.number as i32;
                                    mark_dock(settings);
                                }
                            }
                        };
                    }
                    macro_rules! dock_float {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_number() {
                                    settings.dock_settings_.$field = v.number as f32;
                                    mark_dock(settings);
                                }
                            }
                        };
                    }
                    if let Some(v) = data.find("enabled") {
                        if v.is_boolean() {
                            settings.dock_enabled_ = v.boolean;
                            let enabled = settings.dock_enabled_;
                            if let Some(callback) = settings.dock_enabled_changed_callback_.as_mut()
                            {
                                callback(enabled);
                            }
                        }
                    }
                    if let Some(v) = data.find("position") {
                        if v.is_number() {
                            settings.dock_settings_.position =
                                dock_position_from_int(v.number as i32);
                            mark_dock(settings);
                        }
                    }
                    if let Some(v) = data.find("monitorScope") {
                        if v.is_number() {
                            settings.dock_settings_.monitor_scope =
                                monitor_scope_from_int(v.number as i32);
                            mark_dock(settings);
                        }
                    }
                    dock_bool!("edgeAttached", edge_attached);
                    dock_bool!("floatingEdgeSwipe", floating_edge_swipe_enabled);
                    dock_bool!("showWindowsButton", show_windows_button);
                    dock_bool!("showFrequentItems", show_frequent_items);
                    dock_bool!("keepWhenDesktopHidden", keep_when_desktop_hidden);
                    dock_int!("frequentItemCount", frequent_item_count);
                    dock_float!("thicknessScale", thickness_scale);
                    dock_bool!("autoHideTaskbar", system_taskbar_auto_hide);
                    if let Some(v) = data.find("taskbarPolicy") {
                        if v.is_string() {
                            if let Some(policy) = SystemTaskbarPolicy::parse(&v.string) {
                                settings.dock_settings_.system_taskbar_policy = policy;
                                mark_dock(settings);
                            }
                        }
                    }
                    dock_int!("taskbarAlignment", system_taskbar_alignment);

                    if data.find("taskbarAlignment").is_some() {
                        set_system_taskbar_alignment_centered(
                            settings.dock_settings_.system_taskbar_alignment == 1,
                        );
                    }
                    if data.find("autoHideTaskbar").is_some()
                        || data.find("taskbarPolicy").is_some()
                    {
                        set_system_taskbar_policy(settings.dock_settings_.system_taskbar_policy);
                    }
                    if settings.dock_settings_dirty_ {
                        call_dock_changed(settings);
                    }
                    return "{\"ok\":true}".to_owned();
                }

                if g == "taskbar" {
                    if let Some(v) = data.find("themeMode") {
                        if v.is_number() {
                            let mode = v.number as i32;
                            match mode {
                                0 => {
                                    settings.dock_settings_.system_taskbar_backdrop_enabled = false;
                                }
                                1 => {
                                    settings.dock_settings_.system_taskbar_backdrop_enabled = true;
                                    settings
                                        .dock_settings_
                                        .system_taskbar_follow_personalization = true;
                                    settings.dock_settings_.system_taskbar_content_theme = -1;
                                }
                                2..=7 => {
                                    settings.dock_settings_.system_taskbar_backdrop_enabled = true;
                                    settings
                                        .dock_settings_
                                        .system_taskbar_follow_personalization = false;
                                    settings.dock_settings_.system_taskbar_content_theme = -1;
                                    let mode_to_preset = [-1, -1, 0, 1, 6, 7, 10, 11];
                                    let preset = mode_to_preset[mode as usize];
                                    settings.dock_settings_.system_taskbar_appearance =
                                        make_appearance_preset(preset);
                                }
                                8 => {
                                    settings.dock_settings_.system_taskbar_backdrop_enabled = true;
                                    settings
                                        .dock_settings_
                                        .system_taskbar_follow_personalization = false;
                                    settings
                                        .dock_settings_
                                        .system_taskbar_appearance
                                        .background_preset = APPEARANCE_PRESET_CUSTOM;
                                    if settings.dock_settings_.system_taskbar_content_theme < 0 {
                                        settings.dock_settings_.system_taskbar_content_theme =
                                            settings
                                                .dock_settings_
                                                .system_taskbar_appearance
                                                .content_theme;
                                    }
                                }
                                9 => {
                                    settings.dock_settings_.system_taskbar_backdrop_enabled = true;
                                    settings
                                        .dock_settings_
                                        .system_taskbar_follow_personalization = false;
                                    settings.dock_settings_.system_taskbar_content_theme = -1;
                                    settings.dock_settings_.system_taskbar_appearance =
                                        make_transparent_taskbar_appearance();
                                }
                                _ => {}
                            }
                            mark_dock(settings);
                        }
                    }
                    if let Some(v) = data.find("contentTheme") {
                        if v.is_number() {
                            settings.dock_settings_.system_taskbar_content_theme = v.number as i32;
                            mark_dock(settings);
                        }
                    }
                    macro_rules! taskbar_appearance_float {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_number() {
                                    settings.dock_settings_.system_taskbar_appearance.$field =
                                        v.number as f32;
                                    settings
                                        .dock_settings_
                                        .system_taskbar_appearance
                                        .background_preset = APPEARANCE_PRESET_CUSTOM;
                                    mark_dock(settings);
                                }
                            }
                        };
                    }
                    macro_rules! taskbar_appearance_int {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_number() {
                                    settings.dock_settings_.system_taskbar_appearance.$field =
                                        v.number as i32;
                                    settings
                                        .dock_settings_
                                        .system_taskbar_appearance
                                        .background_preset = APPEARANCE_PRESET_CUSTOM;
                                    mark_dock(settings);
                                }
                            }
                        };
                    }
                    macro_rules! taskbar_appearance_bool {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_boolean() {
                                    settings.dock_settings_.system_taskbar_appearance.$field =
                                        v.boolean;
                                    settings
                                        .dock_settings_
                                        .system_taskbar_appearance
                                        .background_preset = APPEARANCE_PRESET_CUSTOM;
                                    mark_dock(settings);
                                }
                            }
                        };
                    }
                    taskbar_appearance_float!("appearanceBgR", widget_bg_r);
                    taskbar_appearance_float!("appearanceBgG", widget_bg_g);
                    taskbar_appearance_float!("appearanceBgB", widget_bg_b);
                    taskbar_appearance_float!("appearanceAlpha", widget_alpha);
                    taskbar_appearance_float!("appearanceBorderR", widget_border_r);
                    taskbar_appearance_float!("appearanceBorderG", widget_border_g);
                    taskbar_appearance_float!("appearanceBorderB", widget_border_b);
                    taskbar_appearance_float!("appearanceBorderAlpha", widget_border_alpha);
                    taskbar_appearance_bool!("appearanceGlassEnabled", glass_enabled);
                    taskbar_appearance_float!("appearanceGlassBlurRadius", glass_blur_radius);
                    taskbar_appearance_bool!("appearanceAcrylicEnabled", acrylic_enabled);
                    taskbar_appearance_int!("appearanceContentTheme", content_theme);

                    let visible_dirty = apply_dynamic_rule(
                        data,
                        "dynamicVisibleWindow",
                        &mut settings.dock_settings_.system_taskbar_visible_window,
                    );
                    let maximized_dirty = apply_dynamic_rule(
                        data,
                        "dynamicMaximizedWindow",
                        &mut settings.dock_settings_.system_taskbar_maximized_window,
                    );
                    let shell_dirty = apply_dynamic_rule(
                        data,
                        "dynamicShellUi",
                        &mut settings.dock_settings_.system_taskbar_shell_ui,
                    );
                    if visible_dirty || maximized_dirty || shell_dirty {
                        mark_dock(settings);
                    }

                    if let Some(v) = data.find("windowsSystemLightTheme") {
                        if v.is_boolean() {
                            set_windows_system_light_theme_enabled(v.boolean);
                            mark_dock(settings);
                        }
                    }

                    if settings.dock_settings_dirty_ {
                        call_dock_changed(settings);
                    }
                    return "{\"ok\":true}".to_owned();
                }

                if g == "display" {
                    if let Some(v) = data.find("iconSpacingPct") {
                        if v.is_number() {
                            settings.display_spacing_pct_ = v.number as i32;
                            settings.icon_spacing_scale_ =
                                settings.display_spacing_pct_ as f32 / 100.0;
                            let max_scale = component_spacing_maximum(settings);
                            settings.component_spacing_scale_ =
                                widget_spacing_rules::clamp_component_scale(
                                    settings.component_spacing_scale_,
                                    max_scale,
                                );
                            settings.component_spacing_pct_ =
                                (settings.component_spacing_scale_ * 100.0).round() as i32;
                            call_display_changed(settings);
                        }
                    }
                    if let Some(v) = data.find("itemFontSize") {
                        if v.is_number() {
                            settings.item_font_size_ = v.number as f32;
                            call_display_changed(settings);
                        }
                    }
                    if let Some(v) = data.find("itemFontWeight") {
                        if v.is_number() {
                            settings.item_font_weight_ = v.number as f32;
                            call_display_changed(settings);
                        }
                    }
                    if let Some(v) = data.find("shortcutArrowMode") {
                        if v.is_number() {
                            settings.shortcut_arrow_mode_ = (v.number as i32).clamp(0, 2);
                            call_display_changed(settings);
                        }
                    }
                    macro_rules! display_bool {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_boolean() {
                                    settings.$field = v.boolean;
                                    call_display_changed(settings);
                                }
                            }
                        };
                    }
                    macro_rules! display_int {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_number() {
                                    settings.$field = (v.number as i32).clamp(0, 3);
                                    call_display_changed(settings);
                                }
                            }
                        };
                    }
                    macro_rules! display_float {
                        ($key:literal, $field:ident) => {
                            if let Some(v) = data.find($key) {
                                if v.is_number() {
                                    settings.$field = v.number as f32;
                                    call_display_changed(settings);
                                }
                            }
                        };
                    }
                    display_bool!("iconBeautifyEnabled", icon_beautify_enabled_);
                    display_int!("iconBeautifyMode", icon_beautify_mode_);
                    display_float!("iconBeautifyBgOpacity", icon_beautify_bg_opacity_);
                    display_bool!(
                        "iconBeautifyGradientEnabled",
                        icon_beautify_gradient_enabled_
                    );
                    display_int!(
                        "iconBeautifyGradientDirection",
                        icon_beautify_gradient_direction_
                    );
                    display_float!("iconBeautifyBgStartR", icon_beautify_bg_start_r_);
                    display_float!("iconBeautifyBgStartG", icon_beautify_bg_start_g_);
                    display_float!("iconBeautifyBgStartB", icon_beautify_bg_start_b_);
                    display_float!("iconBeautifyBgEndR", icon_beautify_bg_end_r_);
                    display_float!("iconBeautifyBgEndG", icon_beautify_bg_end_g_);
                    display_float!("iconBeautifyBgEndB", icon_beautify_bg_end_b_);

                    if data.find("iconBeautifyBgStartR").is_some()
                        || data.find("iconBeautifyBgEndR").is_some()
                        || data.find("iconBeautifyBgOpacity").is_some()
                        || data.find("iconBeautifyGradientDirection").is_some()
                        || data.find("iconBeautifyGradientEnabled").is_some()
                    {
                        settings.icon_beautify_bg_preset_ = 0;
                    }
                    if let Some(v) = data.find("iconBeautifyBgPreset") {
                        if v.is_number() {
                            settings.icon_beautify_bg_preset_ = v.number as i32;
                            match settings.icon_beautify_bg_preset_ {
                                2 => {
                                    settings.icon_beautify_bg_opacity_ = 0.50;
                                    settings.icon_beautify_gradient_enabled_ = false;
                                    settings.icon_beautify_gradient_direction_ = 0;
                                    settings.icon_beautify_bg_start_r_ = 1.0_f32;
                                    settings.icon_beautify_bg_start_g_ = 1.0_f32;
                                    settings.icon_beautify_bg_start_b_ = 1.0_f32;
                                    settings.icon_beautify_bg_end_r_ =
                                        settings.icon_beautify_bg_start_r_;
                                    settings.icon_beautify_bg_end_g_ =
                                        settings.icon_beautify_bg_start_g_;
                                    settings.icon_beautify_bg_end_b_ =
                                        settings.icon_beautify_bg_start_b_;
                                }
                                3 => {
                                    settings.icon_beautify_bg_opacity_ = 0.82;
                                    settings.icon_beautify_gradient_enabled_ = true;
                                    settings.icon_beautify_gradient_direction_ = 2;
                                    settings.icon_beautify_bg_start_r_ = 156.0 / 255.0;
                                    settings.icon_beautify_bg_start_g_ = 216.0 / 255.0;
                                    settings.icon_beautify_bg_start_b_ = 1.0_f32;
                                    settings.icon_beautify_bg_end_r_ = 74.0 / 255.0;
                                    settings.icon_beautify_bg_end_g_ = 128.0 / 255.0;
                                    settings.icon_beautify_bg_end_b_ = 1.0_f32;
                                }
                                4 => {
                                    settings.icon_beautify_bg_opacity_ = 0.78;
                                    settings.icon_beautify_gradient_enabled_ = true;
                                    settings.icon_beautify_gradient_direction_ = 3;
                                    settings.icon_beautify_bg_start_r_ = 1.0_f32;
                                    settings.icon_beautify_bg_start_g_ = 218.0 / 255.0;
                                    settings.icon_beautify_bg_start_b_ = 138.0 / 255.0;
                                    settings.icon_beautify_bg_end_r_ = 1.0_f32;
                                    settings.icon_beautify_bg_end_g_ = 122.0 / 255.0;
                                    settings.icon_beautify_bg_end_b_ = 164.0 / 255.0;
                                }
                                5 => {
                                    settings.icon_beautify_bg_opacity_ = 0.70;
                                    settings.icon_beautify_gradient_enabled_ = true;
                                    settings.icon_beautify_gradient_direction_ = 1;
                                    settings.icon_beautify_bg_start_r_ = 24.0 / 255.0;
                                    settings.icon_beautify_bg_start_g_ = 32.0 / 255.0;
                                    settings.icon_beautify_bg_start_b_ = 48.0 / 255.0;
                                    settings.icon_beautify_bg_end_r_ = 87.0 / 255.0;
                                    settings.icon_beautify_bg_end_g_ = 105.0 / 255.0;
                                    settings.icon_beautify_bg_end_b_ = 135.0 / 255.0;
                                }
                                _ => {
                                    settings.icon_beautify_bg_preset_ = 1;
                                    settings.icon_beautify_bg_opacity_ = 0.65;
                                    settings.icon_beautify_gradient_enabled_ = false;
                                    settings.icon_beautify_gradient_direction_ = 0;
                                    settings.icon_beautify_bg_start_r_ = 232.0 / 255.0;
                                    settings.icon_beautify_bg_start_g_ = 236.0 / 255.0;
                                    settings.icon_beautify_bg_start_b_ = 244.0 / 255.0;
                                    settings.icon_beautify_bg_end_r_ = 222.0 / 255.0;
                                    settings.icon_beautify_bg_end_g_ = 228.0 / 255.0;
                                    settings.icon_beautify_bg_end_b_ = 240.0 / 255.0;
                                }
                            }
                            call_display_changed(settings);
                        }
                    }
                    return "{\"ok\":true}".to_owned();
                }

                if g == "category" {
                    if let Some(v) = data.find("tabFontSize") {
                        if v.is_number() {
                            let value = (v.number as f32).clamp(10.0, 22.0);
                            settings.category_settings_.tab_font_size = value;
                            // Categorized widgets read their tab font size from
                            // personalization; keep both copies in sync so the
                            // category settings slider takes effect immediately.
                            settings.personalization_.categorized_tab_font_size = value;
                            mark_personalization(settings);
                            settings.category_settings_dirty_ = true;
                            settings.category_settings_save_requested_ = true;
                        }
                    }
                    if let Some(v) = data.find("rules") {
                        if v.is_array() {
                            settings.category_settings_.rules.clear();
                            for rule_value in &v.array {
                                if !rule_value.is_object() {
                                    continue;
                                }
                                let mut rule = crate::category_settings::CategoryRule::default();
                                if let Some(id) = rule_value.find("id") {
                                    if id.is_string() {
                                        rule.id = id.string.clone();
                                    }
                                }
                                if let Some(label) = rule_value.find("label") {
                                    if label.is_string() {
                                        rule.custom_label = label.string.clone();
                                    }
                                }
                                if let Some(ext) = rule_value.find("extensions") {
                                    if ext.is_string() {
                                        rule.extensions = ext.string.clone();
                                    }
                                }
                                settings.category_settings_.rules.push(rule);
                            }
                            settings.category_settings_dirty_ = true;
                            settings.category_settings_save_requested_ = true;
                        }
                    }
                    if let Some(v) = data.find("restoreDefaults") {
                        if v.is_boolean() && v.boolean {
                            settings.category_settings_ = CategorySettings::defaults();
                            settings.personalization_.categorized_tab_font_size =
                                settings.category_settings_.tab_font_size;
                            mark_personalization(settings);
                            settings.category_settings_dirty_ = true;
                            settings.category_settings_save_requested_ = true;
                        }
                    }
                    if settings.category_settings_dirty_ {
                        call_category_changed(settings);
                    }
                    if settings.personalization_dirty_ {
                        call_personalization_preview_changed(settings);
                    }
                    return "{\"ok\":true}".to_owned();
                }

                if g == "debug" {
                    if let Some(v) = data.find("animationDiagnosticsEnabled") {
                        if v.is_boolean() {
                            settings.animation_diagnostics_enabled_ = v.boolean;
                            call_animation_diagnostics_toggle(
                                settings,
                                settings.animation_diagnostics_enabled_,
                            );
                        }
                    }
                    return "{\"ok\":true}".to_owned();
                }

                "{\"error\":\"unknown group\"}".to_owned()
            }),
        );

        // ── settings.backup ────────────────────────────────────────────
        ui.register_command(
            "settings.backup",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let Some(action) = args.find("action") else {
                    return "{\"error\":\"missing action\"}".to_owned();
                };
                if !action.is_string() {
                    return "{\"error\":\"missing action\"}".to_owned();
                }
                let act = action.string.clone();

                if act == "list" {
                    let backups = settings.list_backups();
                    let mut items = String::new();
                    for backup in backups {
                        if !items.is_empty() {
                            items.push(',');
                        }
                        let _ = write!(
                            items,
                            "{{\"filename\":{},\"name\":{}}}",
                            json_str(&backup.filename),
                            json_str(&backup.display_name)
                        );
                    }
                    let full_backups = local_make_full_backup_manager().list();
                    let mut full_items = String::new();
                    for backup in full_backups {
                        if !full_items.is_empty() {
                            full_items.push(',');
                        }
                        let _ = write!(
                            full_items,
                            "{{\"id\":{},\"createdAt\":{},\"fileCount\":{},\"totalBytes\":{},\"migrationRollback\":{},\"root\":{}}}",
                            json_str(&backup.id),
                            json_str(&backup.created_at),
                            backup.file_count,
                            backup.total_bytes,
                            backup.migration_rollback,
                            json_str(&backup.root.to_string_lossy())
                        );
                    }
                    return format!(
                        "{{\"items\":[{items}],\"fullItems\":[{full_items}]}}"
                    );
                }

                if act == "create" {
                    let name = args
                        .find("name")
                        .filter(|v| v.is_string())
                        .map(|v| v.string.clone())
                        .unwrap_or_default();
                    let backup_name = if name.is_empty() {
                        settings.make_backup_timestamp_name()
                    } else {
                        name
                    };
                    let ok = settings.save_backup(&backup_name);
                    return if ok {
                        "{\"ok\":true}".to_owned()
                    } else {
                        "{\"error\":\"save failed\"}".to_owned()
                    };
                }

                if act == "restore" {
                    let Some(name) = args.find("filename").filter(|v| v.is_string()) else {
                        return "{\"error\":\"missing filename\"}".to_owned();
                    };
                    let restored = settings.restore_backup(&name.string);
                    if restored {
                        call_layout_restore(settings);
                        return "{\"ok\":true}".to_owned();
                    }
                    return "{\"error\":\"restore failed\"}".to_owned();
                }

                if act == "delete" {
                    let Some(name) = args.find("filename").filter(|v| v.is_string()) else {
                        return "{\"error\":\"missing filename\"}".to_owned();
                    };
                    if settings.delete_backup(&name.string) {
                        return "{\"ok\":true}".to_owned();
                    }
                    return "{\"error\":\"delete failed\"}".to_owned();
                }

                if act == "full.create" {
                    let manager = local_make_full_backup_manager();
                    return spawn_full_backup_operation("full.create", false, move |progress| {
                        manager.create_with_progress(progress)
                    });
                }

                if act == "full.pickImport" {
                    return match settings.pick_backup_import_file() {
                        Some(path) => format!(
                            "{{\"path\":{}}}",
                            json_str(&path.to_string_lossy())
                        ),
                        None => "{\"cancelled\":true}".to_owned(),
                    };
                }

                if act == "full.importApply" {
                    let Some(path) = args.find("path").filter(|v| v.is_string()) else {
                        return "{\"error\":\"missing path\"}".to_owned();
                    };
                    let manager = local_make_full_backup_manager();
                    let archive = std::path::PathBuf::from(&path.string);
                    return spawn_full_backup_operation(
                        "full.importApply",
                        true,
                        move |progress| manager.import_and_queue_with_progress(&archive, progress),
                    );
                }

                if act == "full.finishRestart" {
                    settings.finish_data_replacement();
                    return "{\"ok\":true}".to_owned();
                }

                if act == "full.import" {
                    settings.import_full_data_backup();
                    return "{\"ok\":true}".to_owned();
                }

                if act == "full.openFolder" {
                    let manager = local_make_full_backup_manager();
                    let _ = std::fs::create_dir_all(manager.backup_root());
                    let operation = "open";
                    let file = manager
                        .backup_root()
                        .as_os_str()
                        .encode_wide_z();
                    let operation = operation
                        .encode_utf16()
                        .chain(Some(0))
                        .collect::<Vec<u16>>();
                    unsafe {
                        windows::Win32::UI::Shell::ShellExecuteW(
                            None,
                            PCWSTR(operation.as_ptr()),
                            PCWSTR(file.as_ptr()),
                            PCWSTR::null(),
                            PCWSTR::null(),
                            windows::Win32::UI::WindowsAndMessaging::SW_SHOW,
                        );
                    }
                    return "{\"ok\":true}".to_owned();
                }

                if act == "migrate.pick" {
                    return match settings.pick_migration_folder() {
                        Some(path) => format!(
                            "{{\"path\":{}}}",
                            json_str(&path.to_string_lossy())
                        ),
                        None => "{\"cancelled\":true}".to_owned(),
                    };
                }

                if act == "migrate.apply" {
                    let Some(path) = args.find("path").filter(|v| v.is_string()) else {
                        return "{\"error\":\"missing path\"}".to_owned();
                    };
                    return match settings.migrate_data_from_selected(std::path::Path::new(&path.string))
                    {
                        Ok(()) => "{\"ok\":true}".to_owned(),
                        Err(error) => format!("{{\"error\":{}}}", json_str(&error)),
                    };
                }

                if act == "full.restore"
                    || act == "full.export"
                    || act == "full.open"
                    || act == "full.delete"
                {
                    let Some(id) = args.find("id").filter(|v| v.is_string()) else {
                        return "{\"error\":\"missing id\"}".to_owned();
                    };
                    let manager = local_make_full_backup_manager();
                    let full_backups = manager.list();
                    for backup in full_backups {
                        if backup.id == id.string {
                            if act == "full.restore" {
                                let worker_manager = manager.clone();
                                let target = backup.clone();
                                return spawn_full_backup_operation(
                                    "full.restore",
                                    true,
                                    move |progress| {
                                        worker_manager
                                            .queue_restore_with_progress(&target, progress)
                                    },
                                );
                            } else if act == "full.export" {
                                let Some(selected) = settings.pick_backup_export_file(&backup)
                                else {
                                    return "{\"cancelled\":true}".to_owned();
                                };
                                let worker_manager = manager.clone();
                                let target = backup.clone();
                                return spawn_full_backup_operation(
                                    "full.export",
                                    false,
                                    move |progress| {
                                        worker_manager
                                            .export_with_progress(&target, &selected, progress)
                                    },
                                );
                            } else if act == "full.open" {
                                let operation = "open"
                                    .encode_utf16()
                                    .chain(Some(0))
                                    .collect::<Vec<u16>>();
                                let file = backup
                                    .root
                                    .as_os_str()
                                    .encode_wide_z();
                                unsafe {
                                    windows::Win32::UI::Shell::ShellExecuteW(
                                        None,
                                        PCWSTR(operation.as_ptr()),
                                        PCWSTR(file.as_ptr()),
                                        PCWSTR::null(),
                                        PCWSTR::null(),
                                        windows::Win32::UI::WindowsAndMessaging::SW_SHOW,
                                    );
                                }
                            } else {
                                let worker_manager = manager.clone();
                                let target = backup.clone();
                                return spawn_full_backup_operation(
                                    "full.delete",
                                    false,
                                    move |progress| {
                                        progress("delete", 0, 0);
                                        worker_manager.delete(&target)
                                    },
                                );
                            }
                            return "{\"ok\":true}".to_owned();
                        }
                    }
                    return "{\"error\":\"backup not found\"}".to_owned();
                }

                "{\"error\":\"unknown action\"}".to_owned()
            }),
        );

        // ── settings.action.* ──────────────────────────────────────────
        ui.register_command(
            "settings.action",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let Some(action) = args.find("action") else {
                    return "{\"error\":\"missing action\"}".to_owned();
                };
                if !action.is_string() {
                    return "{\"error\":\"missing action\"}".to_owned();
                }
                let act = action.string.clone();

                if act == "openDataFolder" {
                    shell_open_path(&get_data_directory_path());
                    return "{\"ok\":true}".to_owned();
                }

                if act == "restartExplorer" {
                    if !restart_windows_explorer() {
                        return "{\"error\":\"restart failed\"}".to_owned();
                    }
                    return "{\"ok\":true}".to_owned();
                }

                if act == "migrate" {
                    settings.migrate_all_data();
                    return "{\"ok\":true}".to_owned();
                }

                if act == "checkUpdate" {
                    return format!("{{\"version\":{}}}", json_str(&local_read_version_text()));
                }

                if act == "openUrl" {
                    let Some(url) = args.find("url").filter(|v| v.is_string()) else {
                        return "{\"error\":\"missing url\"}".to_owned();
                    };
                    let operation = "open".encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
                    let file = url
                        .string
                        .encode_utf16()
                        .chain(Some(0))
                        .collect::<Vec<u16>>();
                    unsafe {
                        windows::Win32::UI::Shell::ShellExecuteW(
                            None,
                            PCWSTR(operation.as_ptr()),
                            PCWSTR(file.as_ptr()),
                            PCWSTR::null(),
                            PCWSTR::null(),
                            windows::Win32::UI::WindowsAndMessaging::SW_SHOW,
                        );
                    }
                    return "{\"ok\":true}".to_owned();
                }

                if act == "debug.unlock" {
                    if !settings.debug_unlocked_ {
                        settings.version_click_count_ += 1;
                        if settings.version_click_count_ >= 5 {
                            settings.debug_unlocked_ = true;
                        }
                    }
                    return format!("{{\"unlocked\":{}}}", bool_str(settings.debug_unlocked_));
                }

                if act == "debug.crashTest" {
                    if !settings.debug_unlocked_ {
                        return "{\"error\":\"locked\"}".to_owned();
                    }
                    crate::crashlog::trigger_crash_for_testing();
                    return "{\"ok\":true}".to_owned();
                }

                if act == "debug.diagnostics" {
                    if settings.animation_diagnostics_enabled_ {
                        if let Some(provider) = settings.animation_diagnostics_provider_.as_mut() {
                            let status = provider();
                            return format!("{{\"status\":{}}}", json_str(&status));
                        }
                    }
                    return "{\"status\":\"\"}".to_owned();
                }

                "{\"error\":\"unknown action\"}".to_owned()
            }),
        );

        // ── widgets.list ───────────────────────────────────────────────
        ui.register_command(
            "widgets.list",
            Box::new(move |_args| {
                let packages = WidgetEngine::list_widget_packages();
                let mut items = String::new();
                for package in packages {
                    if !items.is_empty() {
                        items.push(',');
                    }
                    let manifest = &package.manifest;
                    let permissions = if package.granted_permissions.is_empty() {
                        &manifest.permissions
                    } else {
                        &package.granted_permissions
                    };
                    let mut permission_array = String::new();
                    for (index, permission) in permissions.iter().enumerate() {
                        if index > 0 {
                            permission_array.push(',');
                        }
                        permission_array.push_str(&json_str(permission));
                    }
                    let _ = write!(
                        items,
                        "{{\"id\":{},\"name\":{},\"version\":{},\"author\":{},\"description\":{},\"enabled\":{},\"active\":{},\"builtin\":{},\"development\":{},\"permissions\":[{}]}}",
                        json_str(&manifest.id),
                        json_str(&manifest.name),
                        json_str(&manifest.version),
                        json_str(&manifest.author),
                        json_str(&manifest.description),
                        bool_str(package.enabled),
                        bool_str(package.active),
                        bool_str(package.builtin),
                        bool_str(package.development),
                        permission_array,
                    );
                }
                let legacy = WidgetEngine::list_legacy_widget_packages();
                let mut legacy_items = String::new();
                for item in legacy {
                    if !legacy_items.is_empty() {
                        legacy_items.push(',');
                    }
                    let _ = write!(
                        legacy_items,
                        "{{\"name\":{}}}",
                        json_str(&item.legacy_name)
                    );
                }
                format!("{{\"items\":[{items}],\"legacy\":[{legacy_items}]}}")
            }),
        );

        // ── widgets.action ─────────────────────────────────────────────
        ui.register_command(
            "widgets.action",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let Some(action) = args.find("action") else {
                    return "{\"error\":\"missing action\"}".to_owned();
                };
                if !action.is_string() {
                    return "{\"error\":\"missing action\"}".to_owned();
                }
                let act = action.string.clone();

                if act == "setEnabled" {
                    let id = args.find("id");
                    let enabled = args.find("enabled");
                    let (Some(id), Some(enabled)) = (id, enabled) else {
                        return "{\"error\":\"invalid args\"}".to_owned();
                    };
                    if !id.is_string() || !enabled.is_boolean() {
                        return "{\"error\":\"invalid args\"}".to_owned();
                    }
                    let mut error = String::new();
                    let ok = WidgetEngine::set_widget_package_enabled(
                        &id.string,
                        enabled.boolean,
                        &mut error,
                    );
                    if ok {
                        if !enabled.boolean {
                            if let Some(engine_ptr) = settings.widget_engine_ {
                                let engine = unsafe { &mut *engine_ptr };
                                let instances: Vec<String> = engine
                                    .get_widgets()
                                    .iter()
                                    .filter(|widget| widget.package_id == id.string)
                                    .map(|widget| widget.widget_id.clone())
                                    .collect();
                                for instance in instances {
                                    engine.unload_widget(&instance);
                                }
                            }
                        }
                        call_reload(settings);
                        return "{\"ok\":true}".to_owned();
                    }
                    return format!("{{\"ok\":false,\"error\":{}}}", json_str(&error));
                }

                if act == "uninstall" {
                    let Some(id) = args.find("id").filter(|v| v.is_string()) else {
                        return "{\"error\":\"invalid args\"}".to_owned();
                    };
                    let mut error = String::new();
                    if let Some(engine_ptr) = settings.widget_engine_ {
                        let engine = unsafe { &mut *engine_ptr };
                        let instances: Vec<String> = engine
                            .get_widgets()
                            .iter()
                            .filter(|widget| widget.package_id == id.string)
                            .map(|widget| widget.widget_id.clone())
                            .collect();
                        for instance in instances {
                            engine.unload_widget(&instance);
                        }
                    }
                    if WidgetEngine::uninstall_widget_package(&id.string, &mut error) {
                        call_reload(settings);
                        return "{\"ok\":true}".to_owned();
                    }
                    return format!("{{\"ok\":false,\"error\":{}}}", json_str(&error));
                }

                if act == "rollback" {
                    let id = args.find("id");
                    let version = args.find("version");
                    let (Some(id), Some(version)) = (id, version) else {
                        return "{\"error\":\"invalid args\"}".to_owned();
                    };
                    if !id.is_string() || !version.is_string() {
                        return "{\"error\":\"invalid args\"}".to_owned();
                    }
                    let mut error = String::new();
                    if WidgetEngine::rollback_widget_package(
                        &id.string,
                        &version.string,
                        &mut error,
                    ) {
                        if let Some(engine_ptr) = settings.widget_engine_ {
                            let engine = unsafe { &mut *engine_ptr };
                            let instances: Vec<String> = engine
                                .get_widgets()
                                .iter()
                                .filter(|widget| widget.package_id == id.string)
                                .map(|widget| widget.widget_id.clone())
                                .collect();
                            for instance in instances {
                                let _ = engine.reload_widget(&instance);
                            }
                        }
                        call_reload(settings);
                        return "{\"ok\":true}".to_owned();
                    }
                    return format!("{{\"ok\":false,\"error\":{}}}", json_str(&error));
                }

                if act == "installLocal" {
                    const MAX_PATH: usize = 260;
                    let mut path_buffer = vec![0u16; MAX_PATH];
                    let filter_text =
                        "NeatPane Component\0*.npwidget;widget.json\0All Files\0*.*\0";
                    let mut filter: Vec<u16> = filter_text.encode_utf16().collect();
                    filter.push(0);
                    let mut ofn = OPENFILENAMEW {
                        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
                        hwndOwner: settings.hwnd_,
                        lpstrFilter: PCWSTR(filter.as_ptr()),
                        lpstrFile: PWSTR(path_buffer.as_mut_ptr()),
                        nMaxFile: MAX_PATH as u32,
                        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
                        ..Default::default()
                    };
                    let selected = unsafe { GetOpenFileNameW(&mut ofn) }.as_bool();
                    if !selected {
                        return "{\"ok\":false,\"error\":\"cancelled\"}".to_owned();
                    }
                    let length = path_buffer
                        .iter()
                        .position(|&unit| unit == 0)
                        .unwrap_or(path_buffer.len());
                    let path_text = String::from_utf16_lossy(&path_buffer[..length]);
                    let path = PathBuf::from(&path_text);
                    let mut install_error = String::new();
                    let installed = if let Some(engine_ptr) = settings.widget_engine_ {
                        let engine = unsafe { &mut *engine_ptr };
                        engine.install_and_verify_widget_package(
                            &path,
                            &mut install_error,
                            false,
                            false,
                        )
                    } else {
                        false
                    };
                    if installed {
                        call_reload(settings);
                        return "{\"ok\":true}".to_owned();
                    }
                    if install_error.contains("requires explicit confirmation")
                        || install_error.contains("requests a new permission")
                        || install_error.contains("expands network access")
                    {
                        return format!(
                            "{{\"confirm\":true,\"path\":{},\"error\":{}}}",
                            json_str(&path_text),
                            json_str(&install_error)
                        );
                    }
                    return format!("{{\"ok\":false,\"error\":{}}}", json_str(&install_error));
                }

                if act == "installLocalConfirmed" {
                    let Some(path_value) = args.find("path").filter(|v| v.is_string()) else {
                        return "{\"error\":\"missing path\"}".to_owned();
                    };
                    let mut install_error = String::new();
                    let installed = if let Some(engine_ptr) = settings.widget_engine_ {
                        let engine = unsafe { &mut *engine_ptr };
                        engine.install_and_verify_widget_package(
                            &PathBuf::from(&path_value.string),
                            &mut install_error,
                            true,
                            true,
                        )
                    } else {
                        false
                    };
                    if installed {
                        call_reload(settings);
                        return "{\"ok\":true}".to_owned();
                    }
                    return format!("{{\"ok\":false,\"error\":{}}}", json_str(&install_error));
                }

                if act == "openDevFolder" {
                    let paths = WidgetEngine::get_widget_package_paths();
                    let _ = std::fs::create_dir_all(&paths.development);
                    shell_open_path(&paths.development);
                    return "{\"ok\":true}".to_owned();
                }

                if act == "openBuildSkill" {
                    let paths = WidgetEngine::get_widget_package_paths();
                    let source = paths.builtin.join("neatpane-lua-widget");
                    if !source.is_dir() {
                        return "{\"ok\":false,\"error\":\"missing\"}".to_owned();
                    }
                    let mut target = source.clone();
                    if is_packaged() {
                        let base = paths
                            .registry
                            .parent()
                            .map(PathBuf::from)
                            .unwrap_or_default();
                        target = base.join("authoring").join("neatpane-lua-widget");
                        if !copy_data_tree(&source, &target).ok {
                            return "{\"ok\":false,\"error\":\"export failed\"}".to_owned();
                        }
                    }
                    shell_open_path(&target);
                    return "{\"ok\":true}".to_owned();
                }

                if act == "migrateLegacy" {
                    let Some(name) = args.find("name").filter(|v| v.is_string()) else {
                        return "{\"error\":\"missing name\"}".to_owned();
                    };
                    let legacy = WidgetEngine::list_legacy_widget_packages();
                    for item in legacy {
                        if item.legacy_name == name.string {
                            let result = WidgetEngine::migrate_legacy_widget_package(&item);
                            if result.ok {
                                call_reload(settings);
                            }
                            return if result.ok {
                                "{\"ok\":true}".to_owned()
                            } else {
                                format!("{{\"ok\":false,\"error\":{}}}", json_str(&result.error))
                            };
                        }
                    }
                    return "{\"error\":\"legacy package not found\"}".to_owned();
                }

                if act == "migrateLegacyAll" {
                    let legacy = WidgetEngine::list_legacy_widget_packages();
                    let total = legacy.len();
                    let mut migrated = 0i32;
                    let mut failures = String::new();
                    for candidate in legacy {
                        let result = WidgetEngine::migrate_legacy_widget_package(&candidate);
                        if result.ok {
                            migrated += 1;
                        } else {
                            let _ =
                                writeln!(failures, "{}: {}", candidate.legacy_name, result.error);
                        }
                    }
                    if migrated > 0 {
                        call_reload(settings);
                    }
                    return format!(
                        "{{\"ok\":true,\"migrated\":{},\"total\":{},\"failures\":{}}}",
                        migrated,
                        total,
                        json_str(&failures)
                    );
                }

                if act == "snapshotError" {
                    if let Some(engine_ptr) = settings.widget_engine_ {
                        let engine = unsafe { &*engine_ptr };
                        let error = engine.get_system_snapshot_error();
                        return format!("{{\"error\":{}}}", json_str(&error));
                    }
                    return "{\"error\":\"\"}".to_owned();
                }

                "{\"error\":\"unknown action\"}".to_owned()
            }),
        );

        write_diagnostic_log_entry(
            "[webui] settings commands registered",
            DiagnosticLogLevel::Info,
        );
    }
}

trait EncodeWideZ {
    fn encode_wide_z(&self) -> Vec<u16>;
}

impl EncodeWideZ for std::ffi::OsStr {
    fn encode_wide_z(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().chain(Some(0)).collect()
    }
}

fn shell_open_path(path: &std::path::Path) {
    let operation = "open".encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let file = path.as_os_str().encode_wide_z();
    unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOW,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g6_format_matches_legacy_stream_precision() {
        assert_eq!(format_g6(0.0), "0");
        assert_eq!(format_g6(0.36), "0.36");
        assert_eq!(format_g6(f64::from(232.0f32 / 255.0f32)), "0.909804");
        assert_eq!(format_g6(12.0), "12");
        assert_eq!(format_g6(123456.0), "123456");
        assert_eq!(format_g6(0.0000123456), "1.23456e-05");
    }

    #[test]
    fn truncation_respects_utf8_boundaries() {
        assert_eq!(truncate_bytes_utf8("zh-CN", 84), "zh-CN");
        assert_eq!(truncate_bytes_utf8("a中文", 4), "a中");
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn topbar_snapshot_exposes_every_switch_and_select() {
        let mut settings = IslandSettings::default();
        settings.material = "frosted".into();
        settings.auto_hide_idle = true;
        settings.hidden_hover_wake = true;
        settings.show_weather = false;
        settings.easter_eggs = false;
        settings.dodge_pointer = true;
        let json = topbar_settings_json(&settings);
        for key in [
            "enabled",
            "monitor",
            "theme",
            "material",
            "showMediaCenter",
            "showClipboard",
            "showScreenshot",
            "hoverExpand",
            "lowPowerMode",
            "reducedMotion",
            "autoPopup",
            "gameMode",
            "leftCompactWidget",
            "rightCompactWidget",
            "edgeEcho",
            "mute",
            "easterEggs",
            "dodgePointer",
            "autoHideIdle",
            "hiddenHoverWake",
            "showWeather",
            "maxWidthDip",
        ] {
            assert!(
                json.contains(&format!("\"{key}\":")),
                "missing {key}: {json}"
            );
        }
        assert!(json.contains("\"material\":\"frosted\""));
        assert!(json.contains("\"autoHideIdle\":true"));
        assert!(json.contains("\"hiddenHoverWake\":true"));
        assert!(json.contains("\"showWeather\":false"));
        assert!(json.contains("\"easterEggs\":false"));
        assert!(json.contains("\"dodgePointer\":true"));
        assert!(json.contains("\"reducedMotion\":"));
        assert!(json.contains("\"autoPopup\":"));
        assert!(json.contains("\"gameMode\":"));
        assert!(json.contains("\"leftCompactWidget\":"));
        assert!(json.contains("\"rightCompactWidget\":"));
    }
}
