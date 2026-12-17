//! Dock quick-search popup.
//!
//! The Dock search slot opens a compact topmost panel that searches desktop
//! items, start-menu applications and (when available) Everything results.
//! It is a small standalone Win32 popup so it can take keyboard focus while
//! the desktop overlay itself stays behind normal windows.

use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, GetMonitorInfoW, GetStockObject, InvalidateRect, LineTo, MonitorFromPoint, MoveToEx,
    RoundRect, SelectObject, SetBkColor, SetBkMode, SetTextColor, SetWindowRgn,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
    DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_BOLD, FW_NORMAL,
    FW_SEMIBOLD, HBRUSH, HDC, HFONT, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    NULL_BRUSH, NULL_PEN, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Controls::EM_SETMARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, IsWindow, LoadCursorW, PostMessageW, RegisterClassExW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
    ShowWindow, CREATESTRUCTW, CS_DBLCLKS, EC_LEFTMARGIN, EC_RIGHTMARGIN, ES_AUTOHSCROLL, ES_LEFT,
    GWLP_USERDATA, HMENU, HWND_TOPMOST, IDC_ARROW, SW_SHOW, SWP_SHOWWINDOW, WM_ACTIVATE,
    WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_SETFOCUS, WM_SIZE,
    WNDCLASSEXW, WINDOW_EX_STYLE, WINDOW_STYLE, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::app::desktop_app::DesktopApp;
use crate::l10n;
use crate::search_match::{name_search_match_rank, K_NAME_SEARCH_NO_MATCH_RANK};
use crate::utils::to_upper_invariant;


const QUICK_SEARCH_CLASS: &str = "NeatPaneQuickSearch";
const ID_SEARCH_EDIT: usize = 0x51;
const EN_CHANGE: u16 = 0x0300;
const EM_SETCUEBANNER: u32 = 0x1501;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_QUICKSEARCH_ACTIVATE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x71;
const MAX_RESULTS: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResultKind {
    Desktop,
    Folder,
    App,
    Everything,
}

#[derive(Clone)]
enum QuickSearchAction {
    LaunchDesktopItem(usize),
    OpenPath(String),
    OpenApp(String),
}

#[derive(Clone)]
struct QuickSearchResult {
    name: String,
    detail: String,
    action: QuickSearchAction,
    kind: ResultKind,
}

struct QuickSearchState {
    app: *mut DesktopApp,
    hwnd: HWND,
    edit: HWND,
    query: String,
    results: Vec<QuickSearchResult>,
    selected: usize,
    scroll_top: usize,
    hover: i32,
    dpi: u32,
    font_body: HFONT,
    font_name: HFONT,
    font_small: HFONT,
    font_icon: HFONT,
    edit_brush: HBRUSH,
    closing: bool,
    tracking_mouse: bool,
    was_active: bool,
}

impl Drop for QuickSearchState {
    fn drop(&mut self) {
        // SAFETY: every GDI object is created by this state and released once.
        unsafe {
            for font in [self.font_body, self.font_name, self.font_small, self.font_icon] {
                if !font.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
            if !self.edit_brush.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(self.edit_brush.0));
            }
        }
    }
}

fn rgb(r: u32, g: u32, b: u32) -> COLORREF {
    COLORREF(r | (g << 8) | (b << 16))
}

fn gdi(handle: *mut c_void) -> HGDIOBJ {
    HGDIOBJ(handle)
}

fn scale(dpi: u32, value: i32) -> i32 {
    ((i64::from(value) * i64::from(dpi) + 48) / 96) as i32
}

fn get_x_lparam(lparam: LPARAM) -> i32 {
    (lparam.0 & 0xffff) as u16 as i16 as i32
}

fn get_y_lparam(lparam: LPARAM) -> i32 {
    ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32
}

fn wide_string(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn result_kind_color(kind: ResultKind) -> COLORREF {
    match kind {
        ResultKind::Desktop => rgb(37, 99, 235),
        ResultKind::Folder => rgb(13, 148, 136),
        ResultKind::App => rgb(124, 58, 237),
        ResultKind::Everything => rgb(217, 119, 6),
    }
}

fn app_launch_path(parsing_name: &str) -> String {
    let lower = parsing_name.to_ascii_lowercase();
    let has_shell_prefix = lower.starts_with("shell:");
    let has_namespace_prefix = parsing_name.starts_with("::");
    let has_drive_prefix =
        parsing_name.len() >= 2 && parsing_name.as_bytes().get(1) == Some(&b':');
    let has_unc_prefix = parsing_name.starts_with("\\\\");
    if has_shell_prefix || has_namespace_prefix || has_drive_prefix || has_unc_prefix {
        parsing_name.to_owned()
    } else {
        format!("shell:AppsFolder\\{parsing_name}")
    }
}

fn rebuild_results(state: &mut QuickSearchState) {
    let query = state.query.trim().to_owned();
    let mut results: Vec<QuickSearchResult> = Vec::new();
    let Some(app) = (unsafe { state.app.as_mut() }) else {
        state.results.clear();
        state.selected = 0;
        state.scroll_top = 0;
        return;
    };

    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let dock_label = l10n::tr("app.nav.source_dock");
    let desktop_label = l10n::tr("app.nav.tab_desktop");
    let app_label = l10n::tr("app.nav.app_label");
    let collection_label = l10n::tr("widget.collection");

    let push_desktop = |results: &mut Vec<QuickSearchResult>,
                        seen: &mut std::collections::HashSet<String>,
                        item_index: usize,
                        source: &str| {
        let Some(item) = app.items.get(item_index) else {
            return;
        };
        if item.name.is_empty() {
            return;
        }
        let key = to_upper_invariant(if item.layout_key.is_empty() {
            &item.parsing_name
        } else {
            &item.layout_key
        });
        if key.is_empty() || !seen.insert(format!("D:{key}")) {
            return;
        }
        let detail = if item.parsing_name.is_empty() || item.parsing_name == item.name {
            source.to_owned()
        } else {
            format!("{source} · {}", item.parsing_name)
        };
        results.push(QuickSearchResult {
            name: item.name.clone(),
            detail,
            action: QuickSearchAction::LaunchDesktopItem(item_index),
            kind: ResultKind::Desktop,
        });
    };

    if query.is_empty() {
        // Dock entries first.
        for entry in &app.dock_entries {
            if entry.entry_type != crate::types::DockEntryType::DesktopItem {
                continue;
            }
            if let Some(index) = app.find_item_index_by_key(&entry.reference) {
                push_desktop(&mut results, &mut seen, index, &dock_label);
            }
        }
        // Collection / category widget members.
        for widget in &app.widgets {
            if matches!(
                widget.widget_type,
                crate::types::DesktopWidgetType::Collection
                    | crate::types::DesktopWidgetType::FileCategories
            ) {
                let source = if widget.title.is_empty() {
                    collection_label.as_str()
                } else {
                    widget.title.as_str()
                };
                for key in &widget.item_keys {
                    if let Some(index) = app.find_item_index_by_key(key) {
                        push_desktop(&mut results, &mut seen, index, source);
                    }
                }
            } else if widget.widget_type == crate::types::DesktopWidgetType::FolderMapping {
                let source = if widget.title.is_empty() {
                    l10n::tr("widget.folder_mapping")
                } else {
                    widget.title.clone()
                };
                for entry in &widget.folder_entries {
                    let key = format!("F:{}", to_upper_invariant(&entry.full_path));
                    if entry.name.is_empty() || !seen.insert(key) {
                        continue;
                    }
                    results.push(QuickSearchResult {
                        name: entry.name.clone(),
                        detail: format!("{source} · {}", entry.full_path),
                        action: QuickSearchAction::OpenPath(entry.full_path.clone()),
                        kind: ResultKind::Folder,
                    });
                }
            }
            if results.len() >= MAX_RESULTS {
                break;
            }
        }
        // Remaining loose desktop items.
        for index in 0..app.items.len() {
            if results.len() >= MAX_RESULTS {
                break;
            }
            push_desktop(&mut results, &mut seen, index, &desktop_label);
        }
    } else {
        // Ranked desktop items.
        let mut desktop_matches: Vec<(i32, usize)> = Vec::new();
        for (index, item) in app.items.iter().enumerate() {
            if item.name.is_empty() {
                continue;
            }
            let rank = name_search_match_rank(&item.name, &query);
            if rank < K_NAME_SEARCH_NO_MATCH_RANK {
                desktop_matches.push((rank, index));
            }
        }
        desktop_matches.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| app.items[a.1].name.cmp(&app.items[b.1].name))
        });
        for (_, index) in desktop_matches {
            if results.len() >= 24 {
                break;
            }
            push_desktop(&mut results, &mut seen, index, &desktop_label);
        }
        // Folder mapping entries.
        for widget in &app.widgets {
            if widget.widget_type != crate::types::DesktopWidgetType::FolderMapping {
                continue;
            }
            let source = if widget.title.is_empty() {
                l10n::tr("widget.folder_mapping")
            } else {
                widget.title.clone()
            };
            for entry in &widget.folder_entries {
                if results.len() >= MAX_RESULTS {
                    break;
                }
                if entry.name.is_empty() {
                    continue;
                }
                let rank = name_search_match_rank(&entry.name, &query);
                if rank >= K_NAME_SEARCH_NO_MATCH_RANK {
                    continue;
                }
                let key = format!("F:{}", to_upper_invariant(&entry.full_path));
                if !seen.insert(key) {
                    continue;
                }
                results.push(QuickSearchResult {
                    name: entry.name.clone(),
                    detail: format!("{source} · {}", entry.full_path),
                    action: QuickSearchAction::OpenPath(entry.full_path.clone()),
                    kind: ResultKind::Folder,
                });
            }
        }
        // Start-menu applications.
        for (name, parsing_name) in crate::app::lua_app_index::search_apps(&query, 24) {
            if results.len() >= MAX_RESULTS {
                break;
            }
            let key = format!("A:{}", to_upper_invariant(&parsing_name));
            if !seen.insert(key) {
                continue;
            }
            let detail = if parsing_name.is_empty() {
                app_label.clone()
            } else {
                format!("{app_label} · {parsing_name}")
            };
            results.push(QuickSearchResult {
                name,
                detail,
                action: QuickSearchAction::OpenApp(parsing_name),
                kind: ResultKind::App,
            });
        }
        // Everything file search.
        for entry in app.search_everything_cached(&query, 20) {
            if results.len() >= MAX_RESULTS {
                break;
            }
            let name = if entry.name.is_empty() {
                crate::everything_search::file_name_from_path(&entry.path)
            } else {
                entry.name.clone()
            };
            if name.is_empty() {
                continue;
            }
            let key = format!("E:{}", to_upper_invariant(&entry.path));
            if !seen.insert(key) {
                continue;
            }
            results.push(QuickSearchResult {
                name,
                detail: format!("Everything · {}", entry.path),
                action: QuickSearchAction::OpenPath(entry.path.clone()),
                kind: ResultKind::Everything,
            });
        }
    }

    if results.len() > MAX_RESULTS {
        results.truncate(MAX_RESULTS);
    }
    state.results = results;
    state.selected = 0;
    state.scroll_top = 0;
    state.hover = -1;
}

fn visible_row_count(state: &QuickSearchState) -> usize {
    let mut client = RECT::default();
    // SAFETY: plain client rect query for our own window.
    let _ = unsafe { GetClientRect(state.hwnd, &mut client) };
    let height = (client.bottom - client.top).max(0);
    let content_top = scale(state.dpi, 86);
    let footer = scale(state.dpi, 34);
    let row_h = scale(state.dpi, 56).max(1);
    (((height - content_top - footer).max(0)) / row_h).max(1) as usize
}

fn ensure_selected_visible(state: &mut QuickSearchState) {
    let visible = visible_row_count(state);
    if state.results.is_empty() {
        state.selected = 0;
        state.scroll_top = 0;
        return;
    }
    state.selected = state.selected.min(state.results.len() - 1);
    if state.selected < state.scroll_top {
        state.scroll_top = state.selected;
    } else if state.selected >= state.scroll_top + visible {
        state.scroll_top = state.selected + 1 - visible;
    }
    let max_scroll = state.results.len().saturating_sub(visible);
    state.scroll_top = state.scroll_top.min(max_scroll);
}

fn row_index_at_point(state: &QuickSearchState, x: i32, y: i32) -> Option<usize> {
    let mut client = RECT::default();
    // SAFETY: plain client rect query for our own window.
    let _ = unsafe { GetClientRect(state.hwnd, &mut client) };
    let inset = scale(state.dpi, 8);
    if x < inset || x >= client.right - inset {
        return None;
    }
    let content_top = scale(state.dpi, 86);
    let row_h = scale(state.dpi, 56).max(1);
    if y < content_top {
        return None;
    }
    let visual = ((y - content_top) / row_h) as usize;
    let index = state.scroll_top + visual;
    if index < state.results.len() && visual < visible_row_count(state) {
        Some(index)
    } else {
        None
    }
}

fn invalidate(state: &QuickSearchState) {
    // SAFETY: plain invalidation of our own window.
    unsafe {
        let _ = InvalidateRect(Some(state.hwnd), None, false);
    }
}

unsafe fn draw_quick_search_paint(state: &mut QuickSearchState) {
    // SAFETY: called from WM_PAINT; all GDI objects are released below.
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(state.hwnd, &mut paint);
        if dc.0.is_null() {
            return;
        }
        let mut client = RECT::default();
        let _ = GetClientRect(state.hwnd, &mut client);
        let width = (client.right - client.left).max(1);
        let height = (client.bottom - client.top).max(1);
        let memory_dc = CreateCompatibleDC(Some(dc));
        let bitmap = CreateCompatibleBitmap(dc, width, height);
        let old_bitmap = SelectObject(memory_dc, gdi(bitmap.0));

        let background = rgb(27, 30, 38);
        let panel_border = rgb(62, 69, 84);
        let search_fill = rgb(38, 43, 54);
        let search_border = rgb(64, 73, 90);
        let text_primary = rgb(240, 243, 248);
        let text_secondary = rgb(154, 164, 180);
        let divider = rgb(48, 54, 66);
        let row_selected = rgb(35, 72, 106);
        let row_hover = rgb(33, 39, 50);

        let background_brush = CreateSolidBrush(background);
        FillRect(memory_dc, &client, background_brush);
        let _ = DeleteObject(gdi(background_brush.0));

        let corner = scale(state.dpi, 16);
        let panel_brush = CreateSolidBrush(background);
        let panel_pen = CreatePen(PS_SOLID, 1, panel_border);
        let old_brush = SelectObject(memory_dc, gdi(panel_brush.0));
        let old_pen = SelectObject(memory_dc, gdi(panel_pen.0));
        let _ = RoundRect(memory_dc, 0, 0, width, height, corner * 2, corner * 2);
        SelectObject(memory_dc, old_pen);
        SelectObject(memory_dc, old_brush);
        let _ = DeleteObject(gdi(panel_pen.0));
        let _ = DeleteObject(gdi(panel_brush.0));

        SetBkMode(memory_dc, TRANSPARENT);

        // Search field chrome.
        let search_left = scale(state.dpi, 16);
        let search_top = scale(state.dpi, 16);
        let search_right = width - scale(state.dpi, 16);
        let search_bottom = search_top + scale(state.dpi, 44);
        let search_radius = scale(state.dpi, 10);
        let search_brush = CreateSolidBrush(search_fill);
        let search_pen = CreatePen(PS_SOLID, 1, search_border);
        let old_brush = SelectObject(memory_dc, gdi(search_brush.0));
        let old_pen = SelectObject(memory_dc, gdi(search_pen.0));
        let _ = RoundRect(
            memory_dc,
            search_left,
            search_top,
            search_right,
            search_bottom,
            search_radius * 2,
            search_radius * 2,
        );
        SelectObject(memory_dc, old_pen);
        SelectObject(memory_dc, old_brush);
        let _ = DeleteObject(gdi(search_pen.0));
        let _ = DeleteObject(gdi(search_brush.0));

        // Magnifier glyph.
        let glyph_color = rgb(148, 160, 178);
        let glyph_pen = CreatePen(PS_SOLID, scale(state.dpi, 2).max(1), glyph_color);
        let old_pen = SelectObject(memory_dc, gdi(glyph_pen.0));
        let old_brush = SelectObject(memory_dc, GetStockObject(NULL_BRUSH));
        let gx = search_left + scale(state.dpi, 16);
        let gy = search_top + scale(state.dpi, 12);
        let gr = scale(state.dpi, 6);
        let _ = Ellipse(memory_dc, gx, gy, gx + gr * 2, gy + gr * 2);
        let _ = MoveToEx(
            memory_dc,
            gx + gr + scale(state.dpi, 1),
            gy + gr + scale(state.dpi, 1),
            None,
        );
        let _ = LineTo(
            memory_dc,
            gx + gr + scale(state.dpi, 6),
            gy + gr + scale(state.dpi, 6),
        );
        SelectObject(memory_dc, old_brush);
        SelectObject(memory_dc, old_pen);
        let _ = DeleteObject(gdi(glyph_pen.0));

        // Divider below the search box.
        let divider_pen = CreatePen(PS_SOLID, 1, divider);
        let old_pen = SelectObject(memory_dc, gdi(divider_pen.0));
        let divider_y = scale(state.dpi, 74);
        let _ = MoveToEx(memory_dc, search_left, divider_y, None);
        let _ = LineTo(memory_dc, search_right, divider_y);
        SelectObject(memory_dc, old_pen);
        let _ = DeleteObject(gdi(divider_pen.0));

        // Results.
        let content_top = scale(state.dpi, 86);
        let row_h = scale(state.dpi, 56).max(1);
        let row_inset = scale(state.dpi, 8);
        let row_gap = scale(state.dpi, 6);
        let visible = visible_row_count(state);
        if state.results.is_empty() {
            let message = if state.query.trim().is_empty() {
                l10n::tr("app.nav.empty_collection")
            } else {
                l10n::tr("app.nav.no_results")
            };
            let mut rect = RECT {
                left: search_left,
                top: content_top,
                right: search_right,
                bottom: height - scale(state.dpi, 34),
            };
            let old_font = SelectObject(memory_dc, gdi(state.font_body.0));
            SetTextColor(memory_dc, text_secondary);
            let mut wide = message.encode_utf16().collect::<Vec<_>>();
            DrawTextW(
                memory_dc,
                &mut wide,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(memory_dc, old_font);
        } else {
            let end = (state.scroll_top + visible).min(state.results.len());
            for index in state.scroll_top..end {
                let visual = index - state.scroll_top;
                let top = content_top + visual as i32 * row_h + scale(state.dpi, 4);
                let row_rect = RECT {
                    left: row_inset,
                    top,
                    right: width - row_inset,
                    bottom: top + row_h - row_gap,
                };
                if state.results.get(index).is_none() {
                    continue;
                }
                if index == state.selected || state.hover == index as i32 {
                    let fill = if index == state.selected {
                        row_selected
                    } else {
                        row_hover
                    };
                    let fill_brush = CreateSolidBrush(fill);
                    let radius = scale(state.dpi, 9);
                    let old_brush = SelectObject(memory_dc, gdi(fill_brush.0));
                    let old_pen2 = SelectObject(memory_dc, GetStockObject(NULL_PEN));
                    let _ = RoundRect(
                        memory_dc,
                        row_rect.left,
                        row_rect.top,
                        row_rect.right,
                        row_rect.bottom,
                        radius * 2,
                        radius * 2,
                    );
                    SelectObject(memory_dc, old_pen2);
                    SelectObject(memory_dc, old_brush);
                    let _ = DeleteObject(gdi(fill_brush.0));
                }

                let result = &state.results[index];
                let icon_size = scale(state.dpi, 34);
                let icon_left = row_rect.left + scale(state.dpi, 12);
                let icon_top = (row_rect.top + row_rect.bottom - icon_size) / 2;
                let icon_brush = CreateSolidBrush(result_kind_color(result.kind));
                let icon_radius = scale(state.dpi, 8);
                let old_brush = SelectObject(memory_dc, gdi(icon_brush.0));
                let old_pen2 = SelectObject(memory_dc, GetStockObject(NULL_PEN));
                let _ = RoundRect(
                    memory_dc,
                    icon_left,
                    icon_top,
                    icon_left + icon_size,
                    icon_top + icon_size,
                    icon_radius * 2,
                    icon_radius * 2,
                );
                SelectObject(memory_dc, old_pen2);
                SelectObject(memory_dc, old_brush);
                let _ = DeleteObject(gdi(icon_brush.0));

                let mut label = result
                    .name
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .collect::<String>()
                    .encode_utf16()
                    .collect::<Vec<_>>();
                let mut icon_text_rect = RECT {
                    left: icon_left,
                    top: icon_top,
                    right: icon_left + icon_size,
                    bottom: icon_top + icon_size,
                };
                let old_font = SelectObject(memory_dc, gdi(state.font_icon.0));
                SetTextColor(memory_dc, rgb(255, 255, 255));
                DrawTextW(
                    memory_dc,
                    &mut label,
                    &mut icon_text_rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                SelectObject(memory_dc, old_font);

                let text_left = icon_left + icon_size + scale(state.dpi, 12);
                let text_right = row_rect.right - scale(state.dpi, 12);
                let mut name_rect = RECT {
                    left: text_left,
                    top: row_rect.top + scale(state.dpi, 6),
                    right: text_right,
                    bottom: row_rect.top + scale(state.dpi, 28),
                };
                let mut name_wide = result.name.encode_utf16().collect::<Vec<_>>();
                let old_font = SelectObject(memory_dc, gdi(state.font_name.0));
                SetTextColor(memory_dc, text_primary);
                DrawTextW(
                    memory_dc,
                    &mut name_wide,
                    &mut name_rect,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(memory_dc, old_font);

                let mut detail_rect = RECT {
                    left: text_left,
                    top: row_rect.top + scale(state.dpi, 27),
                    right: text_right,
                    bottom: row_rect.bottom - scale(state.dpi, 5),
                };
                let mut detail_wide = result.detail.encode_utf16().collect::<Vec<_>>();
                let old_font = SelectObject(memory_dc, gdi(state.font_small.0));
                SetTextColor(memory_dc, text_secondary);
                DrawTextW(
                    memory_dc,
                    &mut detail_wide,
                    &mut detail_rect,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(memory_dc, old_font);
            }
        }

        // Footer hint.
        let footer_top = height - scale(state.dpi, 34);
        let footer_pen = CreatePen(PS_SOLID, 1, divider);
        let old_pen = SelectObject(memory_dc, gdi(footer_pen.0));
        let _ = MoveToEx(memory_dc, search_left, footer_top, None);
        let _ = LineTo(memory_dc, search_right, footer_top);
        SelectObject(memory_dc, old_pen);
        let _ = DeleteObject(gdi(footer_pen.0));
        let old_font = SelectObject(memory_dc, gdi(state.font_small.0));
        SetTextColor(memory_dc, text_secondary);
        let mut hint_rect = RECT {
            left: search_left,
            top: footer_top + 1,
            right: search_right,
            bottom: height - 1,
        };
        let hint = "↑↓ 选择  ·  Enter 打开  ·  Esc 关闭";
        let mut hint_wide = hint.encode_utf16().collect::<Vec<_>>();
        DrawTextW(
            memory_dc,
            &mut hint_wide,
            &mut hint_rect,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        if !state.query.trim().is_empty() {
            if let Some(app) = state.app.as_ref() {
                if !app.everything_search_available {
                    let note = l10n::tr("app.interact.everything_not_running");
                    let mut note_rect = RECT {
                        left: search_left,
                        top: footer_top + 1,
                        right: search_right - scale(state.dpi, 4),
                        bottom: height - 1,
                    };
                    let mut note_wide = note.encode_utf16().collect::<Vec<_>>();
                    DrawTextW(
                        memory_dc,
                        &mut note_wide,
                        &mut note_rect,
                        DT_SINGLELINE
                            | DT_VCENTER
                            | DT_END_ELLIPSIS
                            | DT_NOPREFIX
                            | windows::Win32::Graphics::Gdi::DT_RIGHT,
                    );
                }
            }
        }
        SelectObject(memory_dc, old_font);

        let _ = BitBlt(dc, 0, 0, width, height, Some(memory_dc), 0, 0, SRCCOPY);
        SelectObject(memory_dc, old_bitmap);
        let _ = DeleteObject(gdi(bitmap.0));
        let _ = DeleteDC(memory_dc);
        let _ = EndPaint(state.hwnd, &paint);
    }
}

fn activate_selected(state_ptr: *mut QuickSearchState, index: usize) {
    if state_ptr.is_null() {
        return;
    }
    // SAFETY: the state belongs to the live quick-search window.
    let state = unsafe { &mut *state_ptr };
    if state.closing {
        return;
    }
    let Some(result) = state.results.get(index).cloned() else {
        return;
    };
    state.closing = true;
    let hwnd = state.hwnd;
    // Hide immediately so the launched application does not open behind the
    // popup; destruction follows on the next message.
    // SAFETY: plain window operations on our own popup.
    unsafe {
        let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    let Some(app) = (unsafe { state.app.as_mut() }) else {
        return;
    };
    match result.action {
        QuickSearchAction::LaunchDesktopItem(item_index) => {
            let _ = app.launch_desktop_item(item_index, false);
        }
        QuickSearchAction::OpenPath(path) => {
            let _ = app.lua_open_path(&path);
        }
        QuickSearchAction::OpenApp(parsing_name) => {
            let path = app_launch_path(&parsing_name);
            let _ = app.lua_open_path(&path);
        }
    }
}

unsafe extern "system" fn quick_search_subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass_id: usize,
    ref_data: usize,
) -> LRESULT {
    let state_ptr = ref_data as *mut QuickSearchState;
    if state_ptr.is_null() {
        return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    }
    if matches!(message, 0x0001 | 0x0002 | 0x0007 | 0x0008 | 0x000D | 0x0113 | 0x0300) {
    }
    // SAFETY: the state lives until the owning window is destroyed.
    let state = unsafe { &mut *state_ptr };
    if message == WM_KEYDOWN {
        let key = wparam.0 as u32;
        if key == VK_ESCAPE.0 as u32 {
            if !state.closing {
                state.closing = true;
                // SAFETY: posts to our own popup window.
                unsafe {
                    let _ = PostMessageW(Some(state.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        if key == VK_RETURN.0 as u32 {
            if !state.results.is_empty() {
                let index = state.selected;
                // SAFETY: posted to the owning popup for safe deferred activation.
                unsafe {
                    let _ = PostMessageW(
                        Some(state.hwnd),
                        WM_QUICKSEARCH_ACTIVATE,
                        WPARAM(index),
                        LPARAM(0),
                    );
                }
            }
            return LRESULT(0);
        }
        if key == VK_DOWN.0 as u32 || key == VK_UP.0 as u32 {
            if !state.results.is_empty() {
                if key == VK_DOWN.0 as u32 {
                    state.selected = (state.selected + 1).min(state.results.len() - 1);
                } else {
                    state.selected = state.selected.saturating_sub(1);
                }
                ensure_selected_visible(state);
                invalidate(state);
            }
            return LRESULT(0);
        }
        if key == VK_NEXT.0 as u32 || key == VK_PRIOR.0 as u32 {
            if !state.results.is_empty() {
                let page = visible_row_count(state).max(1);
                if key == VK_NEXT.0 as u32 {
                    state.selected = (state.selected + page).min(state.results.len() - 1);
                } else {
                    state.selected = state.selected.saturating_sub(page);
                }
                ensure_selected_visible(state);
                invalidate(state);
            }
            return LRESULT(0);
        }
    }
    // SAFETY: forwarded with the caller's arguments.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

unsafe extern "system" fn quick_search_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        // SAFETY: lparam is a CREATESTRUCTW during WM_NCCREATE.
        let create = lparam.0 as *const CREATESTRUCTW;
        if let Some(create) = unsafe { create.as_ref() } {
            // SAFETY: stores the state pointer for the window lifetime.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            }
        }
        return LRESULT(1);
    }
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut QuickSearchState };
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    // SAFETY: the state lives until WM_NCDESTROY drops it below.
    let state = unsafe { &mut *state_ptr };
    let result = match message {
        WM_SIZE => {
            let mut client = RECT::default();
            // SAFETY: plain client rect query.
            let _ = unsafe { GetClientRect(hwnd, &mut client) };
            let width = (client.right - client.left).max(1);
            let height = (client.bottom - client.top).max(1);
            let radius = scale(state.dpi, 16) * 2;
            // SAFETY: region ownership transfers to the window.
            unsafe {
                let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius);
                if !region.0.is_null() {
                    SetWindowRgn(hwnd, Some(region), true);
                }
            }
            let search_left = scale(state.dpi, 16);
            let search_top = scale(state.dpi, 16);
            let search_right = width - scale(state.dpi, 16);
            // SAFETY: moves the child edit inside our own window.
            unsafe {
                let _ = SetWindowPos(
                    state.edit,
                    None,
                    search_left + scale(state.dpi, 36),
                    search_top + scale(state.dpi, 7),
                    (search_right - search_left - scale(state.dpi, 46)).max(1),
                    scale(state.dpi, 30),
                    windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
                );
            }
            ensure_selected_visible(state);
            LRESULT(0)
        }
        WM_PAINT => {
            // SAFETY: painting our own window.
            unsafe { draw_quick_search_paint(state) };
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_CTLCOLOREDIT => {
            let dc = HDC(wparam.0 as *mut c_void);
            // SAFETY: dc is the edit control's paint DC supplied by Windows.
            unsafe {
                SetTextColor(dc, rgb(240, 243, 248));
                SetBkColor(dc, rgb(38, 43, 54));
            }
            LRESULT(state.edit_brush.0 as isize)
        }
        WM_COMMAND => {
            let notification = ((wparam.0 >> 16) & 0xFFFF) as u16;
            let control_id = wparam.0 & 0xFFFF;
            if control_id == ID_SEARCH_EDIT && notification == EN_CHANGE {
                // SAFETY: reads the child edit text; buffer grows as needed.
                let length = unsafe { GetWindowTextLengthW(state.edit) }.max(0) as usize;
                let mut buffer = vec![0u16; length + 1];
                // SAFETY: buffer is writable and sized for the text.
                let copied = unsafe { GetWindowTextW(state.edit, &mut buffer) }.max(0) as usize;
                state.query = String::from_utf16_lossy(&buffer[..copied.min(buffer.len())]);
                rebuild_results(state);
                ensure_selected_visible(state);
                invalidate(state);
            }
            LRESULT(0)
        }
        WM_QUICKSEARCH_ACTIVATE => {
            activate_selected(state_ptr, wparam.0);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = get_x_lparam(lparam);
            let y = get_y_lparam(lparam);
            if let Some(index) = row_index_at_point(state, x, y) {
                // SAFETY: posted to self for deferred activation.
                unsafe {
                    let _ = PostMessageW(
                        Some(hwnd),
                        WM_QUICKSEARCH_ACTIVATE,
                        WPARAM(index),
                        LPARAM(0),
                    );
                }
            }
            // SAFETY: keep keyboard input in the search field after a click.
            unsafe {
                let _ = SetFocus(Some(state.edit));
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !state.tracking_mouse {
                // SAFETY: registers for the mouse-leave notification.
                unsafe {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut track);
                }
                state.tracking_mouse = true;
            }
            let x = get_x_lparam(lparam);
            let y = get_y_lparam(lparam);
            let hover = row_index_at_point(state, x, y)
                .map(|index| index as i32)
                .unwrap_or(-1);
            if hover != state.hover {
                state.hover = hover;
                invalidate(state);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse = false;
            if state.hover != -1 {
                state.hover = -1;
                invalidate(state);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            let step = (delta / 120) * 3;
            if step != 0 && !state.results.is_empty() {
                let visible = visible_row_count(state);
                let max_scroll = state.results.len().saturating_sub(visible);
                let next = (state.scroll_top as i32 - step).clamp(0, max_scroll as i32);
                if next as usize != state.scroll_top {
                    state.scroll_top = next as usize;
                    invalidate(state);
                }
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            // SAFETY: keep typing in the search field.
            unsafe {
                let _ = SetFocus(Some(state.edit));
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32;
            if active != 0 {
                state.was_active = true;
            } else if state.was_active && !state.closing {
                state.closing = true;
                // SAFETY: posts close to self.
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: closes our own popup.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: the state was allocated with Box::into_raw in open().
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(state_ptr));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    };
    result
}

impl DesktopApp {
    /// Opens the Dock quick-search popup and focuses its search field.
    pub(crate) fn open_quick_search(&mut self) {
        if !self.quick_search_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.quick_search_hwnd)).as_bool() }
        {
            unsafe {
                let _ = ShowWindow(self.quick_search_hwnd, SW_SHOW);
                let _ = SetForegroundWindow(self.quick_search_hwnd);
            }
            return;
        }
        let instance: HINSTANCE = unsafe {
            GetModuleHandleW(None)
                .map(|m| HINSTANCE(m.0))
                .unwrap_or_default()
        };
        // SAFETY: plain module/class Win32 setup.
        unsafe {
            let class = wide_string(QUICK_SEARCH_CLASS);
            let window_class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS,
                lpfnWndProc: Some(quick_search_wnd_proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&window_class);
        }

        // Resolve monitor + DPI.
        let mut cursor = POINT::default();
        // SAFETY: plain cursor query.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor) };
        let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut dpi = 96u32;
        // SAFETY: monitor info query; fallback to a sane work area.
        unsafe {
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                let mut x_dpi = 96u32;
                let mut y_dpi = 96u32;
                if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x_dpi, &mut y_dpi).is_ok()
                    && x_dpi >= 96
                {
                    dpi = x_dpi;
                }
            } else {
                info.rcWork = RECT {
                    left: 0,
                    top: 0,
                    right: 1280,
                    bottom: 720,
                };
            }
        }
        let work = info.rcWork;
        let work_width = (work.right - work.left).max(1);
        let work_height = (work.bottom - work.top).max(1);
        let width = scale(dpi, 760)
            .min(work_width - scale(dpi, 32))
            .max(scale(dpi, 360));
        let height = scale(dpi, 540)
            .min(work_height - scale(dpi, 32))
            .max(scale(dpi, 260));
        let left = work.left + (work_width - width) / 2;
        let top = work.top + (work_height - height) / 2;

        // Fonts.
        let face = wide_string("Segoe UI");
        let make_font = |px: i32, weight: i32| -> HFONT {
            // SAFETY: font description pointers live for the call.
            unsafe {
                CreateFontW(
                    -scale(dpi, px),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    (DEFAULT_PITCH.0 as u32) | (FF_DONTCARE.0 as u32),
                    PCWSTR(face.as_ptr()),
                )
            }
        };
        let font_body = make_font(17, FW_NORMAL.0 as i32);
        let font_name = make_font(17, FW_SEMIBOLD.0 as i32);
        let font_small = make_font(13, FW_NORMAL.0 as i32);
        let font_icon = make_font(16, FW_BOLD.0 as i32);
        let edit_brush = unsafe { CreateSolidBrush(rgb(38, 43, 54)) };
        let app_ptr = if self.self_ptr.get().is_null() {
            self as *mut DesktopApp
        } else {
            self.self_ptr.get()
        };
        let state = Box::new(QuickSearchState {
            app: app_ptr,
            hwnd: HWND::default(),
            edit: HWND::default(),
            query: String::new(),
            results: Vec::new(),
            selected: 0,
            scroll_top: 0,
            hover: -1,
            dpi,
            font_body,
            font_name,
            font_small,
            font_icon,
            edit_brush,
            closing: false,
            tracking_mouse: false,
            was_active: false,
        });
        let state_ptr = Box::into_raw(state);
        let class = wide_string(QUICK_SEARCH_CLASS);
        let title = wide_string(&l10n::tr("app.dock.quick_search"));
        // SAFETY: creates our popup and initializes it via WM_NCCREATE.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_CLIPCHILDREN,
                left,
                top,
                width,
                height,
                None,
                None,
                Some(instance),
                Some(state_ptr as *const c_void),
            )
        };
        let Ok(hwnd) = hwnd else {
            // SAFETY: creation failed; reclaim the state allocation.
            unsafe {
                drop(Box::from_raw(state_ptr));
            }
            return;
        };
        // SAFETY: state was just installed; fill handles and build the edit.
        let state = unsafe { &mut *state_ptr };
        state.hwnd = hwnd;
        self.quick_search_hwnd = hwnd;

        let edit_class = wide_string("EDIT");
        let edit_text = wide_string("");
        let search_left = scale(dpi, 16);
        let search_top = scale(dpi, 16);
        let search_right = width - scale(dpi, 16);
        let edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(edit_class.as_ptr()),
                PCWSTR(edit_text.as_ptr()),
                WINDOW_STYLE(
                    WS_CHILD.0 | WS_VISIBLE.0 | ES_LEFT as u32 | ES_AUTOHSCROLL as u32,
                ),
                search_left + scale(dpi, 36),
                search_top + scale(dpi, 7),
                (search_right - search_left - scale(dpi, 46)).max(1),
                scale(dpi, 30),
                Some(hwnd),
                Some(HMENU(ID_SEARCH_EDIT as *mut c_void)),
                Some(instance),
                None,
            )
        }
        .unwrap_or_default();
        if edit.0.is_null() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        state.edit = edit;
        // SAFETY: configure the edit control and its subclass.
        unsafe {
            let _ = SendMessageW(
                edit,
                windows::Win32::UI::WindowsAndMessaging::WM_SETFONT,
                Some(WPARAM(state.font_body.0 as usize)),
                Some(LPARAM(1)),
            );
            let _ = SendMessageW(
                edit,
                EM_SETMARGINS,
                Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)),
                Some(LPARAM(0)),
            );
            let cue = wide_string(&l10n::tr("app.nav.search_hint"));
            let _ = SendMessageW(
                edit,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(cue.as_ptr() as isize)),
            );
            let _ = SetWindowSubclass(
                edit,
                Some(quick_search_subclass_proc),
                0x5153,
                state_ptr as usize,
            );
            let region = CreateRoundRectRgn(
                0,
                0,
                width + 1,
                height + 1,
                scale(dpi, 16) * 2,
                scale(dpi, 16) * 2,
            );
            if !region.0.is_null() {
                SetWindowRgn(hwnd, Some(region), false);
            }
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                left,
                top,
                width,
                height,
                SWP_SHOWWINDOW,
            );
            let _ = SetWindowTextW(edit, w!(""));
            rebuild_results(state);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(edit));
            let _ = InvalidateRect(Some(hwnd), None, true);
        }
    }

    /// Closes the Dock quick-search popup if it is open.
    pub(crate) fn close_quick_search(&mut self) {
        let hwnd = self.quick_search_hwnd;
        if hwnd.0.is_null() {
            return;
        }
        // SAFETY: destroys our own topmost popup window.
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = DestroyWindow(hwnd);
            }
        }
        self.quick_search_hwnd = HWND::default();
    }
}
