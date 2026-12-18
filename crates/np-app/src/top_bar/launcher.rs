//! Pure layout and filtering model for the lightweight NeatPane launcher.

use windows::Win32::Foundation::RECT;
use windows::Win32::System::WindowsProgramming::MulDiv;

pub const LAUNCHER_WIDTH_DIP: i32 = 520;
pub const LAUNCHER_HEIGHT_DIP: i32 = 420;
pub const LAUNCHER_PAD_DIP: i32 = 12;
pub const LAUNCHER_SEARCH_H_DIP: i32 = 36;
pub const LAUNCHER_ROW_H_DIP: i32 = 34;
pub const LAUNCHER_ROW_GAP_DIP: i32 = 2;
pub const LAUNCHER_MAX_ROWS: usize = 9;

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
    /// Stable icon cache key for this entry.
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
}

#[derive(Clone, Copy, Debug)]
pub struct LauncherLayout {
    pub search_rect: RECT,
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

/// Lays out the launcher panel. `row_count` is the number of visible result
/// rows (already scroll-clipped to at most `LAUNCHER_MAX_ROWS`).
pub fn layout_launcher(width: i32, height: i32, dpi: u32, row_count: usize) -> LauncherLayout {
    let pad = px(LAUNCHER_PAD_DIP, dpi);
    let search_h = px(LAUNCHER_SEARCH_H_DIP, dpi);
    let row_h = px(LAUNCHER_ROW_H_DIP, dpi);
    let gap = px(LAUNCHER_ROW_GAP_DIP, dpi);
    let footer_h = px(22, dpi);
    let search_rect = rect(pad, width - pad, pad + px(6, dpi), pad + px(6, dpi) + search_h);
    let list_top = search_rect.bottom + px(8, dpi);
    let list_bottom = height - pad - footer_h;
    let list_rect = rect(pad, width - pad, list_top, list_bottom);
    let footer_rect = rect(pad, width - pad, height - pad - footer_h, height - pad);
    let mut rows = [RECT::default(); LAUNCHER_MAX_ROWS];
    let count = row_count.min(LAUNCHER_MAX_ROWS);
    let mut y = list_top;
    for (index, row) in rows.iter_mut().enumerate().take(count) {
        if y + row_h > list_bottom {
            break;
        }
        *row = rect(pad, width - pad, y, y + row_h);
        y += row_h + gap;
        let _ = index;
    }
    LauncherLayout {
        search_rect,
        list_rect,
        footer_rect,
        rows,
        row_count: count,
    }
}

/// Returns the index of the result row under `y` in client space, if any.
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

/// Filters and ranks entries for `query`. An empty query returns all entries
/// in their original order (recent apps first).
pub fn filter_launcher_entries(entries: &[LauncherEntry], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..entries.len()).collect();
    }
    let mut matches: Vec<(u8, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| score(entry, &query).map(|score| (score, index)))
        .collect();
    matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    matches.into_iter().map(|(_, index)| index).collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entries() -> Vec<LauncherEntry> {
        vec![
            LauncherEntry {
                title: "微信".into(),
                subtitle: "WeChat.exe".into(),
                kind: LauncherKind::App,
                action: LauncherAction::Launch("C:/WeChat.exe".into()),
            },
            LauncherEntry {
                title: "记事本".into(),
                subtitle: "notepad.exe".into(),
                kind: LauncherKind::App,
                action: LauncherAction::Launch("C:/notepad.exe".into()),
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
    fn empty_query_keeps_order_and_filters_rank_prefix_first() {
        let entries = sample_entries();
        assert_eq!(filter_launcher_entries(&entries, ""), vec![0, 1, 2]);
        assert_eq!(filter_launcher_entries(&entries, "任务")[0], 2);
        assert_eq!(filter_launcher_entries(&entries, "notepad"), vec![1]);
        assert!(filter_launcher_entries(&entries, "zzz").is_empty());
    }

    #[test]
    fn layout_rows_fit_inside_the_panel() {
        let layout = layout_launcher(520, 420, 96, 9);
        assert_eq!(layout.row_count, 9);
        assert!(layout.rows[8].bottom <= layout.list_rect.bottom);
        assert!(layout.search_rect.bottom < layout.list_rect.top);
        assert!(layout.list_rect.bottom <= layout.footer_rect.top);
        assert_eq!(launcher_row_at(&layout, layout.rows[3].top + 1), Some(3));
        assert_eq!(launcher_row_at(&layout, layout.rows[3].bottom + 1), None);
    }

    #[test]
    fn scroll_follows_selection() {
        assert_eq!(clamp_scroll(12, 0, 20), 4);
        assert_eq!(clamp_scroll(1, 5, 20), 1);
        assert_eq!(clamp_scroll(9, 4, 20), 4);
        assert_eq!(clamp_scroll(9, 0, 5), 0);
    }
}
