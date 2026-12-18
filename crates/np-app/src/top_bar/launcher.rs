//! Pure layout, filtering and persistence model for the lightweight NeatPane
//! launcher & search panel.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{json, Value};
use windows::Win32::Foundation::RECT;
use windows::Win32::System::WindowsProgramming::MulDiv;

pub const LAUNCHER_STATE_FILE_NAME: &str = "NeatPane.launcher.json";

pub const LAUNCHER_WIDTH_DIP: i32 = 560;
pub const LAUNCHER_MAX_HEIGHT_DIP: i32 = 440;
pub const LAUNCHER_PAD_DIP: i32 = 12;
pub const LAUNCHER_SEARCH_H_DIP: i32 = 38;
pub const LAUNCHER_SEARCH_GAP_DIP: i32 = 8;
pub const LAUNCHER_ROW_H_DIP: i32 = 44;
pub const LAUNCHER_ICON_DIP: i32 = 20;
pub const LAUNCHER_FOOTER_H_DIP: i32 = 20;
pub const LAUNCHER_FOOTER_GAP_DIP: i32 = 6;
/// 24 + 38 + 8 + rows*44 + 6 + 20 <= 440 => at most 7 visible rows.
pub const LAUNCHER_MAX_ROWS: usize = 7;

/// What happens when a launcher row is activated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherAction {
    /// Launch an executable / shortcut path (also used for pinned apps).
    Launch(String),
    /// Bring an already running window group to the foreground.
    Activate { exe_path: String, title: String },
    /// NeatPane settings window.
    Settings,
    /// Reload `NeatPane.topbar.json`.
    Reload,
    TaskManager,
    Lock,
    Logoff,
    Restart,
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LauncherKind {
    Recent,
    App,
    Command,
    Power,
}

#[derive(Clone, Debug)]
pub struct LauncherEntry {
    pub title: String,
    pub subtitle: String,
    pub kind: LauncherKind,
    pub action: LauncherAction,
}

impl LauncherEntry {
    /// Stable icon/usage key for this entry.
    pub fn icon_key(&self) -> String {
        match &self.action {
            LauncherAction::Launch(path) => format!("launch:{}", path.to_lowercase()),
            LauncherAction::Activate { exe_path, .. } => format!("exe:{}", exe_path.to_lowercase()),
            LauncherAction::Settings => "cmd:settings".to_string(),
            LauncherAction::Reload => "cmd:reload".to_string(),
            LauncherAction::TaskManager => "cmd:taskmgr".to_string(),
            LauncherAction::Lock => "cmd:lock".to_string(),
            LauncherAction::Logoff => "cmd:logoff".to_string(),
            LauncherAction::Restart => "cmd:restart".to_string(),
            LauncherAction::Shutdown => "cmd:shutdown".to_string(),
        }
    }

    /// File-system path the entry launches, if any.
    pub fn target_path(&self) -> Option<String> {
        match &self.action {
            LauncherAction::Launch(path) => Some(path.clone()),
            LauncherAction::Activate { exe_path, .. } => Some(exe_path.clone()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LauncherLayout {
    pub search_rect: RECT,
    pub search_icon_rect: RECT,
    pub search_text_rect: RECT,
    pub clear_rect: RECT,
    pub list_rect: RECT,
    pub footer_rect: RECT,
    pub rows: [RECT; LAUNCHER_MAX_ROWS],
    pub row_count: usize,
}

fn px(value: i32, dpi: u32) -> i32 {
    // SAFETY: pure arithmetic.
    unsafe { MulDiv(value, dpi.max(96) as i32, 96) }.max(1)
}

fn rect(start: i32, end: i32, top: i32, bottom: i32) -> RECT {
    RECT {
        left: start,
        top,
        right: end.max(start),
        bottom: bottom.max(top),
    }
}

/// Dynamic panel height for `row_count` results (clamped to 440 DIP max).
pub fn launcher_panel_height_dip(row_count: usize) -> i32 {
    let rows = row_count.clamp(1, LAUNCHER_MAX_ROWS) as i32;
    let height = LAUNCHER_PAD_DIP * 2
        + LAUNCHER_SEARCH_H_DIP
        + LAUNCHER_SEARCH_GAP_DIP
        + rows * LAUNCHER_ROW_H_DIP
        + LAUNCHER_FOOTER_GAP_DIP
        + LAUNCHER_FOOTER_H_DIP;
    height.min(LAUNCHER_MAX_HEIGHT_DIP)
}

/// Lays out the launcher panel at the given client size.
pub fn layout_launcher(width: i32, height: i32, dpi: u32, row_count: usize) -> LauncherLayout {
    let pad = px(LAUNCHER_PAD_DIP, dpi);
    let search_h = px(LAUNCHER_SEARCH_H_DIP, dpi);
    let row_h = px(LAUNCHER_ROW_H_DIP, dpi);
    let footer_h = px(LAUNCHER_FOOTER_H_DIP, dpi);
    let search_rect = rect(pad, width - pad, pad, pad + search_h);
    let icon_size = px(18, dpi);
    let icon_pad = px(10, dpi);
    let search_icon_rect = rect(
        search_rect.left + icon_pad,
        search_rect.left + icon_pad + icon_size,
        search_rect.top + (search_h - icon_size) / 2,
        search_rect.top + (search_h - icon_size) / 2 + icon_size,
    );
    let clear_size = px(24, dpi);
    let clear_rect = rect(
        search_rect.right - px(6, dpi) - clear_size,
        search_rect.right - px(6, dpi),
        search_rect.top + (search_h - clear_size) / 2,
        search_rect.top + (search_h - clear_size) / 2 + clear_size,
    );
    let text_left = search_icon_rect.right + px(6, dpi);
    let text_right = (clear_rect.left - px(6, dpi)).max(text_left);
    let search_text_rect = rect(text_left, text_right, search_rect.top, search_rect.bottom);

    let list_top = search_rect.bottom + px(LAUNCHER_SEARCH_GAP_DIP, dpi);
    let footer_top = height - pad - footer_h;
    let footer_rect = rect(pad, width - pad, footer_top, height - pad);
    let list_bottom = (footer_top - px(LAUNCHER_FOOTER_GAP_DIP, dpi)).max(list_top);
    let list_rect = rect(pad, width - pad, list_top, list_bottom);
    let mut rows = [RECT::default(); LAUNCHER_MAX_ROWS];
    let count = row_count.min(LAUNCHER_MAX_ROWS);
    let mut y = list_top;
    for row in rows.iter_mut().take(count) {
        if y + row_h > list_bottom + 1 {
            break;
        }
        *row = rect(pad, width - pad, y, y + row_h);
        y += row_h;
    }
    LauncherLayout {
        search_rect,
        search_icon_rect,
        search_text_rect,
        clear_rect,
        list_rect,
        footer_rect,
        rows,
        row_count: count,
    }
}

/// Returns the index of the visible result row under client `y`.
pub fn launcher_row_at(layout: &LauncherLayout, y: i32) -> Option<usize> {
    for (index, row) in layout.rows.iter().enumerate().take(layout.row_count) {
        if y >= row.top && y < row.bottom {
            return Some(index);
        }
    }
    None
}

fn score(entry: &LauncherEntry, query_lower: &str) -> Option<u8> {
    let title = entry.title.to_lowercase();
    let subtitle = entry.subtitle.to_lowercase();
    if title == query_lower {
        Some(0)
    } else if title.starts_with(query_lower) {
        Some(1)
    } else if title.contains(query_lower) {
        Some(2)
    } else if subtitle.contains(query_lower) {
        Some(3)
    } else {
        None
    }
}

/// Filters and ranks entries by match quality then launch frequency.
pub fn filter_launcher_entries(
    entries: &[LauncherEntry],
    query: &str,
    usage: &HashMap<String, u32>,
) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut matches: Vec<(u8, std::cmp::Reverse<u32>, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let score = if query.is_empty() {
                Some(0)
            } else {
                score(entry, &query)
            }?;
            let count = usage.get(&entry.icon_key()).copied().unwrap_or(0);
            Some((score, std::cmp::Reverse(count), index))
        })
        .collect();
    matches.sort_by_key(|item| (item.0, item.1, item.2));
    matches.into_iter().map(|(_, _, index)| index).collect()
}

/// Builds the always-available quick command and power entries.
pub fn command_entries() -> Vec<LauncherEntry> {
    let command = |title: &str, action: LauncherAction, kind: LauncherKind| LauncherEntry {
        title: title.to_string(),
        subtitle: String::new(),
        kind,
        action,
    };
    vec![
        command("打开 NeatPane 设置", LauncherAction::Settings, LauncherKind::Command),
        command("重新加载配置", LauncherAction::Reload, LauncherKind::Command),
        command("打开任务管理器", LauncherAction::TaskManager, LauncherKind::Command),
        command("锁定", LauncherAction::Lock, LauncherKind::Power),
        command("注销", LauncherAction::Logoff, LauncherKind::Power),
        command("重启", LauncherAction::Restart, LauncherKind::Power),
        command("关机", LauncherAction::Shutdown, LauncherKind::Power),
    ]
}

/// True when a Start Menu shortcut name looks like a leftover/uninstaller.
pub fn is_noise_shortcut_name(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    if lower.is_empty() || lower.starts_with("~$") || lower.ends_with(".pdb") {
        return true;
    }
    lower.starts_with("unins")
        || lower.starts_with("uninstall")
        || lower.contains("卸载")
        || lower == "debug"
        || lower.ends_with(" (debug)")
        || lower.starts_with("debug ")
}

/// True when a shortcut target lives in a debug/temporary build directory.
pub fn is_noise_path(path: &str) -> bool {
    let lower = path.replace('/', "\\").to_lowercase();
    lower.contains("\\debug\\")
        || lower.ends_with("\\debug")
        || lower.contains("\\obj\\")
        || lower.contains("\\bin\\debug\\")
        || lower.contains("\\temp\\")
        || lower.contains("\\tmp\\")
        || lower.contains("\\windows\\temp\\")
        || lower.contains("\\inetcache\\")
}

/// Clamps the scroll offset so `selected` stays inside the visible window.
pub fn clamp_scroll(selected: usize, scroll: usize, total: usize) -> usize {
    if total <= LAUNCHER_MAX_ROWS {
        return 0;
    }
    let max_scroll = total - LAUNCHER_MAX_ROWS;
    if selected < scroll {
        selected.min(max_scroll)
    } else if selected >= scroll + LAUNCHER_MAX_ROWS {
        (selected + 1 - LAUNCHER_MAX_ROWS).min(max_scroll)
    } else {
        scroll.min(max_scroll)
    }
}

/// Loads launch usage counts and recent paths from the launcher state file.
pub fn load_launcher_state(path: &Path) -> (HashMap<String, u32>, Vec<String>) {
    let mut contents = String::new();
    let mut error = None;
    if !crate::atomic_file::read_all(path, &mut contents, &mut error) {
        return (HashMap::new(), Vec::new());
    }
    let Ok(value) = serde_json::from_str::<Value>(&contents) else {
        return (HashMap::new(), Vec::new());
    };
    let usage = value
        .get("usage")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| value.as_u64().map(|count| (key.clone(), count as u32)))
                .collect()
        })
        .unwrap_or_default();
    let recent = value
        .get("recent")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    (usage, recent)
}

/// Persists launch usage counts and recent paths.
pub fn save_launcher_state(
    path: &Path,
    usage: &HashMap<String, u32>,
    recent: &[String],
) {
    let mut map = serde_json::Map::new();
    for (key, count) in usage {
        map.insert(key.clone(), json!(*count));
    }
    let value = json!({ "usage": map, "recent": recent });
    let Ok(bytes) = serde_json::to_vec_pretty(&value) else {
        return;
    };
    let mut error = None;
    let _ = crate::atomic_file::write_all(path, &bytes, None, &mut error);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entries() -> Vec<LauncherEntry> {
        vec![
            LauncherEntry {
                title: "微信".into(),
                subtitle: "C:/Apps/WeChat.exe".into(),
                kind: LauncherKind::App,
                action: LauncherAction::Launch("C:/Apps/WeChat.exe".into()),
            },
            LauncherEntry {
                title: "记事本".into(),
                subtitle: "C:/Windows/notepad.exe".into(),
                kind: LauncherKind::App,
                action: LauncherAction::Launch("C:/Windows/notepad.exe".into()),
            },
            LauncherEntry {
                title: "打开任务管理器".into(),
                subtitle: String::new(),
                kind: LauncherKind::Command,
                action: LauncherAction::TaskManager,
            },
        ]
    }

    #[test]
    fn filters_rank_by_match_and_usage() {
        let entries = sample_entries();
        let mut usage = HashMap::new();
        assert_eq!(filter_launcher_entries(&entries, "", &usage), vec![0, 1, 2]);
        usage.insert("cmd:taskmgr".to_string(), 5);
        assert_eq!(filter_launcher_entries(&entries, "", &usage)[0], 2);
        assert_eq!(filter_launcher_entries(&entries, "任务", &usage)[0], 2);
        assert_eq!(filter_launcher_entries(&entries, "notepad", &usage), vec![1]);
        assert!(filter_launcher_entries(&entries, "zzz", &usage).is_empty());
    }

    #[test]
    fn layout_matches_pixel_spec_and_stays_inside_panel() {
        let height = launcher_panel_height_dip(LAUNCHER_MAX_ROWS);
        assert!(height <= LAUNCHER_MAX_HEIGHT_DIP);
        assert_eq!(LAUNCHER_WIDTH_DIP, 560);
        let layout = layout_launcher(560, height, 96, 7);
        assert_eq!(layout.row_count, 7);
        assert_eq!(layout.search_rect.top, 12);
        assert_eq!(layout.search_rect.bottom - layout.search_rect.top, 38);
        assert_eq!(layout.rows[0].bottom - layout.rows[0].top, 44);
        assert_eq!(layout.rows[1].top, layout.rows[0].bottom);
        assert!(layout.search_icon_rect.left > layout.search_rect.left);
        assert!(layout.clear_rect.right < layout.search_rect.right);
        assert!(layout.search_text_rect.left >= layout.search_icon_rect.right);
        assert!(layout.search_text_rect.right <= layout.clear_rect.left);
        assert!(layout.rows[6].bottom <= layout.list_rect.bottom + 1);
        assert!(layout.list_rect.bottom <= layout.footer_rect.top);
        assert_eq!(launcher_row_at(&layout, layout.rows[3].top + 1), Some(3));
        assert_eq!(launcher_row_at(&layout, layout.footer_rect.top), None);
    }

    #[test]
    fn scroll_follows_selection() {
        assert_eq!(clamp_scroll(10, 0, 20), 4);
        assert_eq!(clamp_scroll(1, 5, 20), 1);
        assert_eq!(clamp_scroll(9, 4, 20), 4);
        assert_eq!(clamp_scroll(9, 0, 5), 0);
    }

    #[test]
    fn noise_filters_catch_debug_temp_and_uninstallers() {
        assert!(is_noise_path(r"C:\Projects\App\bin\Debug\App.exe"));
        assert!(is_noise_path(r"C:\Users\x\AppData\Local\Temp\Tool.exe"));
        assert!(!is_noise_path(r"C:\Program Files\WeChat\WeChat.exe"));
        assert!(is_noise_shortcut_name("unins000"));
        assert!(is_noise_shortcut_name("卸载 WeChat"));
        assert!(!is_noise_shortcut_name("微信"));
    }
}
