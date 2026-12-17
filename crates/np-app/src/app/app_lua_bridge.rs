//! Port of the legacy `src/app/app_lua_bridge.cpp`.
//!
//! Lua widget data conversion, application-service calls and the inline text
//! editor host. The functions are consumed by the widget engine once its Lua
//! runtime callbacks land; the host-side plumbing is complete here.
#![allow(dead_code)]

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, GetStockObject, MapWindowPoints, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_GUI_FONT, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL,
    HBRUSH, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::Controls::{EM_SETMARGINS, EM_SETSEL};
use windows::Win32::UI::Input::Ime::GCS_RESULTSTR;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, ShellExecuteExW, ShellExecuteW,
    SHParseDisplayName, SEE_MASK_IDLIST, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowTextLengthW, GetWindowTextW, SendMessageW,
    SetWindowPos, EC_LEFTMARGIN, EC_RIGHTMARGIN, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_LEFT,
    ES_MULTILINE, ES_NOHIDESEL, ES_WANTRETURN, HWND_TOPMOST, SWP_SHOWWINDOW, SW_SHOWNORMAL,
    WM_CHAR, WM_CLEAR, WM_CUT, WM_IME_COMPOSITION, WM_KEYDOWN, WM_KILLFOCUS, WM_PASTE,
    WM_SETFONT, WM_UNDO, WINDOW_STYLE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    WS_VSCROLL,
};

use crate::app::desktop_app::{pcwstr, wide_z, DesktopApp};
use crate::everything_search::file_name_from_path;
use crate::search_match::name_search_match_rank;
use crate::types::{DesktopItem, DesktopWidgetType, Pidl};
use crate::utils::{is_rect_empty_rect, to_upper_invariant};
use crate::widget_engine::{LuaDesktopItemInfo, LuaInlineTextEditRequest};

const WS_EX_TOOLWINDOW_TOPMOST: u32 = WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0;

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

fn read_edit_text(edit: HWND) -> String {
    let length = unsafe { GetWindowTextLengthW(edit) }.max(0) as usize;
    let mut buffer = vec![0u16; length + 1];
    let read = unsafe { GetWindowTextW(edit, &mut buffer) }.max(0) as usize;
    String::from_utf16_lossy(&buffer[..read])
}

impl DesktopApp {
    /// Legacy `BuildLuaDesktopSnapshot`.
    #[must_use]
    pub(crate) fn build_lua_desktop_snapshot(
        &self,
        selected_only: bool,
    ) -> Vec<LuaDesktopItemInfo> {
        fn push_desktop_item(
            result: &mut Vec<LuaDesktopItemInfo>,
            item: &DesktopItem,
            source: &str,
            selected_only: bool,
        ) {
            if selected_only && !item.selected {
                return;
            }
            result.push(LuaDesktopItemInfo {
                id: if item.layout_key.is_empty() {
                    item.parsing_name.clone()
                } else {
                    item.layout_key.clone()
                },
                title: item.name.clone(),
                path: item.parsing_name.clone(),
                source: source.to_owned(),
                r#type: if item.type_name.is_empty() {
                    "desktopItem".to_owned()
                } else {
                    item.type_name.clone()
                },
                selected: item.selected,
            });
        }

        let mut result = Vec::new();
        for item in &self.items {
            if !self.is_item_in_any_widget(item) {
                push_desktop_item(&mut result, item, "desktop", selected_only);
            }
        }

        for widget in &self.widgets {
            if widget.widget_type == DesktopWidgetType::FolderMapping {
                for entry in &widget.folder_entries {
                    if selected_only && !entry.selected {
                        continue;
                    }
                    result.push(LuaDesktopItemInfo {
                        id: entry.full_path.clone(),
                        title: entry.name.clone(),
                        path: entry.full_path.clone(),
                        source: if widget.title.is_empty() {
                            "folderMapping".to_owned()
                        } else {
                            widget.title.clone()
                        },
                        r#type: if entry.is_directory {
                            "folder".to_owned()
                        } else {
                            "file".to_owned()
                        },
                        selected: entry.selected,
                    });
                }
                continue;
            }

            for key in &widget.item_keys {
                if let Some(index) = self.find_item_index_by_key(key) {
                    let source = if widget.title.is_empty() {
                        "widget"
                    } else {
                        widget.title.as_str()
                    };
                    push_desktop_item(&mut result, &self.items[index], source, selected_only);
                }
            }
        }
        result
    }

    /// Legacy `BuildLuaApplicationSearch` (backed by the start-menu index).
    pub(crate) fn build_lua_application_search(
        &mut self,
        query: &str,
        max_results: i32,
    ) -> Vec<LuaDesktopItemInfo> {
        let mut result = Vec::new();
        for (name, parsing_name) in
            crate::app::lua_app_index::search_apps(query, max_results)
        {
            let mut launch_path = parsing_name.clone();
            let lower = launch_path.to_ascii_lowercase();
            let has_shell_prefix = lower.starts_with("shell:");
            let has_namespace_prefix = launch_path.starts_with("::");
            let has_drive_prefix =
                launch_path.len() >= 2 && launch_path.as_bytes().get(1) == Some(&b':');
            let has_unc_prefix = launch_path.starts_with("\\\\");
            if !has_shell_prefix
                && !has_namespace_prefix
                && !has_drive_prefix
                && !has_unc_prefix
            {
                launch_path = format!("shell:AppsFolder\\{launch_path}");
            }
            result.push(LuaDesktopItemInfo {
                id: parsing_name,
                title: name,
                path: launch_path,
                source: "Applications".to_owned(),
                r#type: "application".to_owned(),
                selected: false,
            });
        }
        result
    }

    /// Caches Everything queries for two seconds (shared by widget searches).
    pub(crate) fn search_everything_cached(
        &mut self,
        query: &str,
        max_results: u32,
    ) -> Vec<crate::everything_search::EverythingSearchResult> {
        if query.is_empty() || max_results == 0 {
            return Vec::new();
        }
        // SAFETY: reads the system tick counter.
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        let cache_fresh = self.everything_search_cache_query == query
            && self.everything_search_cache_max_results >= max_results
            && now.wrapping_sub(self.everything_search_cache_tick) < 2000;
        if cache_fresh {
            let count = self
                .everything_search_cache_results
                .len()
                .min(max_results as usize);
            return self.everything_search_cache_results[..count].to_vec();
        }

        self.everything_search_cache_query = query.to_owned();
        self.everything_search_cache_max_results = max_results;
        self.everything_search_cache_tick = now;
        self.everything_search_cache_results = self.everything_search.search(query, max_results);
        self.everything_search_available = self.everything_search.last_error() != 2;
        let normalized_query = to_upper_invariant(query);
        let items = &mut self.everything_search_cache_results;
        items.sort_by(|a, b| {
            let a_name = if a.name.is_empty() {
                file_name_from_path(&a.path)
            } else {
                a.name.clone()
            };
            let b_name = if b.name.is_empty() {
                file_name_from_path(&b.path)
            } else {
                b.name.clone()
            };
            let a_rank = name_search_match_rank(&a_name, &normalized_query);
            let b_rank = name_search_match_rank(&b_name, &normalized_query);
            if a_rank != b_rank {
                return a_rank.cmp(&b_rank);
            }
            a_name.to_uppercase().cmp(&b_name.to_uppercase())
        });
        self.everything_search_cache_results.clone()
    }

    /// Legacy `BuildLuaEverythingSearch`.
    pub(crate) fn build_lua_everything_search(
        &mut self,
        query: &str,
        max_results: i32,
    ) -> Vec<LuaDesktopItemInfo> {
        let mut result = Vec::new();
        if query.is_empty() || max_results <= 0 {
            return result;
        }
        let mut seen_paths = std::collections::HashSet::new();
        let limit = max_results.clamp(1, 200) as u32;
        for entry in self.search_everything_cached(query, limit) {
            let normalized = to_upper_invariant(&entry.path);
            if normalized.is_empty() || seen_paths.contains(&normalized) {
                continue;
            }
            seen_paths.insert(normalized);
            let name = if entry.name.is_empty() {
                file_name_from_path(&entry.path)
            } else {
                entry.name.clone()
            };
            result.push(LuaDesktopItemInfo {
                id: entry.path.clone(),
                title: name,
                path: entry.path.clone(),
                source: "Everything".to_owned(),
                r#type: if entry.is_directory {
                    "folder".to_owned()
                } else {
                    "file".to_owned()
                },
                selected: false,
            });
        }
        result
    }

    /// Legacy `LuaOpenPath`.
    pub(crate) fn lua_open_path(&self, path: &str) -> bool {
        if path.is_empty() {
            return false;
        }
        if path.len() >= 6 && path[..6].eq_ignore_ascii_case("shell:") {
            let path_wide = wide_z(path);
            let mut raw_pidl = std::ptr::null_mut();
            // SAFETY: `path_wide` is NUL-terminated and `raw_pidl` is writable.
            let parsed = unsafe {
                SHParseDisplayName(PCWSTR(path_wide.as_ptr()), None, &mut raw_pidl, 0, None)
            };
            if parsed.is_ok() && !raw_pidl.is_null() {
                let pidl = Pidl::new(raw_pidl);
                let mut execute_info = SHELLEXECUTEINFOW {
                    cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: SEE_MASK_IDLIST,
                    hwnd: self.hwnd,
                    lpIDList: pidl.get().cast(),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                // SAFETY: the struct is fully initialized and the PIDL is alive.
                if unsafe { ShellExecuteExW(&mut execute_info) }.is_ok() {
                    return true;
                }
            }
        }
        let path_wide = wide_z(path);
        let operation = wide_z("open");
        // SAFETY: both strings are NUL-terminated.
        let result = unsafe {
            ShellExecuteW(
                Some(self.hwnd),
                pcwstr(&operation),
                pcwstr(&path_wide),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        result.0 as isize > 32
    }

    /// Legacy `LuaRevealPath`.
    pub(crate) fn lua_reveal_path(&self, path: &str) -> bool {
        crate::item_location::reveal(self.hwnd, path)
    }

    /// Legacy `ShowWidgetEditorHost` lookup used by `widget.openSettings`.
    pub(crate) fn open_lua_widget_settings(&mut self, widget_id: &str) {
        if let Some(index) = self.widgets.iter().position(|widget| {
            widget.id == widget_id && widget.widget_type == DesktopWidgetType::LuaScript
        }) {
            self.show_widget_editor_host(index);
        }
    }

    /// Legacy `LuaSetWidgetTitle`.
    pub(crate) fn lua_set_widget_title(&mut self, widget_id: &str, title: &str) {
        if title.is_empty() {
            return;
        }
        for widget in &mut self.widgets {
            if widget.id != widget_id {
                continue;
            }
            widget.script_title = title.to_owned();
            if !widget.custom_title.is_empty() {
                return;
            }
            if widget.title == title {
                return;
            }
            widget.title = title.to_owned();
            self.save_layout_slots();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
            return;
        }
    }

    /// Legacy `BeginLuaInlineTextEdit`.
    pub(crate) fn begin_lua_inline_text_edit(&mut self, request: &LuaInlineTextEditRequest) {
        if !self.rename_edit.is_invalid()
            || request.widget_id.is_empty()
            || request.storage_key.is_empty()
        {
            return;
        }
        if !self.lua_inline_edit.is_invalid() {
            self.commit_lua_inline_text_edit(false);
        }

        let Some(widget_index) = self.widgets.iter().position(|widget| {
            widget.id == request.widget_id
                && widget.widget_type == DesktopWidgetType::LuaScript
        }) else {
            return;
        };

        let frame = self.get_standalone_widget_frame_rect(&self.widgets[widget_index]);
        let mut rect = RECT {
            left: frame.left + request.local_rect.left,
            top: frame.top + request.local_rect.top,
            right: frame.left + request.local_rect.right,
            bottom: frame.top + request.local_rect.bottom,
        };
        rect.left = (frame.left + 2).max(rect.left.min(frame.right - 4));
        rect.top = (frame.top + 2).max(rect.top.min(frame.bottom - 4));
        rect.right = rect.right.max(rect.left + 24).min(frame.right - 2);
        rect.bottom = rect.bottom.max(rect.top + 22).min(frame.bottom - 2);
        if is_rect_empty_rect(&rect) {
            return;
        }

        let mut points = [
            POINT {
                x: rect.left,
                y: rect.top,
            },
            POINT {
                x: rect.right,
                y: rect.bottom,
            },
        ];
        // SAFETY: plain coordinate mapping of two stack points.
        unsafe {
            MapWindowPoints(Some(self.hwnd), None, &mut points);
        }
        let screen_rect = RECT {
            left: points[0].x,
            top: points[0].y,
            right: points[1].x,
            bottom: points[1].y,
        };

        let initial = request.text.clone();
        let mut style = WS_POPUP.0
            | WS_VISIBLE.0
            | ES_LEFT as u32
            | ES_NOHIDESEL as u32
            | ES_AUTOVSCROLL as u32;
        if request.multiline {
            style |= (ES_MULTILINE | ES_WANTRETURN) as u32 | WS_VSCROLL.0;
        } else {
            style |= ES_AUTOHSCROLL as u32;
        }

        let class_name = wide_z("EDIT");
        let window_text = wide_z(&initial);
        // SAFETY: plain native EDIT creation owned by the overlay window.
        let created = unsafe {
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(
                    WS_EX_TOOLWINDOW_TOPMOST,
                ),
                pcwstr(&class_name),
                pcwstr(&window_text),
                WINDOW_STYLE(style),
                screen_rect.left,
                screen_rect.top,
                screen_rect.right - screen_rect.left,
                screen_rect.bottom - screen_rect.top,
                Some(self.hwnd),
                None,
                Some(self.instance),
                None,
            )
        };
        let Ok(edit) = created else {
            return;
        };
        self.lua_inline_edit = edit;
        self.lua_inline_edit_widget_id = request.widget_id.clone();
        self.interaction_pinned_widget_id = request.widget_id.clone();
        self.lua_inline_edit_storage_key = request.storage_key.clone();
        self.lua_inline_edit_original_text = initial;
        self.lua_inline_edit_multiline = request.multiline;
        self.lua_inline_edit_live_update = request.live_update;
        self.lua_inline_edit_text_color = rgb(
            ((request.text_color >> 16) & 0xFF) as u8,
            ((request.text_color >> 8) & 0xFF) as u8,
            (request.text_color & 0xFF) as u8,
        );
        self.lua_inline_edit_background_color = rgb(
            ((request.background_color >> 16) & 0xFF) as u8,
            ((request.background_color >> 8) & 0xFF) as u8,
            (request.background_color & 0xFF) as u8,
        );
        if !self.lua_inline_edit_background_brush.is_invalid() {
            // SAFETY: the brush is owned by this app.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.lua_inline_edit_background_brush.0));
            }
        }
        // SAFETY: plain GDI brush creation from a COLORREF.
        self.lua_inline_edit_background_brush =
            unsafe { CreateSolidBrush(self.lua_inline_edit_background_color) };

        if !self.lua_inline_edit_font.is_invalid() {
            // SAFETY: the font is owned by this app.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.lua_inline_edit_font.0));
            }
        }
        let edit_font_size = (request.font_size.round() as i32).clamp(9, 96);
        let face = wide_z("Segoe UI");
        // SAFETY: plain GDI font creation.
        self.lua_inline_edit_font = unsafe {
            CreateFontW(
                -edit_font_size,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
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
        };
        let font_handle = if self.lua_inline_edit_font.is_invalid() {
            // SAFETY: stock fonts are process-wide.
            HGDIOBJ(unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0)
        } else {
            HGDIOBJ(self.lua_inline_edit_font.0)
        };
        let margins = 8u32 | (8u32 << 16);
        // SAFETY: messages to the freshly created EDIT window.
        unsafe {
            let _ = SendMessageW(
                edit,
                WM_SETFONT,
                Some(WPARAM(font_handle.0 as usize)),
                Some(LPARAM(1)),
            );
            let _ = SendMessageW(
                edit,
                EM_SETMARGINS,
                Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)),
                Some(LPARAM(margins as isize)),
            );
            let _ = SetWindowSubclass(
                edit,
                Some(DesktopApp::lua_inline_edit_subclass_proc),
                1,
                self as *mut Self as usize,
            );
            let _ = SetWindowPos(
                edit,
                Some(HWND_TOPMOST),
                screen_rect.left,
                screen_rect.top,
                screen_rect.right - screen_rect.left,
                screen_rect.bottom - screen_rect.top,
                SWP_SHOWWINDOW,
            );
            let selection_start: isize = if request.select_all { 0 } else { -1 };
            let _ = SendMessageW(
                edit,
                EM_SETSEL,
                Some(WPARAM(selection_start as usize)),
                Some(LPARAM(-1)),
            );
            let _ = SetFocus(Some(edit));
        }
    }

    /// Legacy `PreviewLuaInlineTextEdit`.
    pub(crate) fn preview_lua_inline_text_edit(&mut self) {
        if !self.lua_inline_edit_live_update
            || self.lua_inline_edit.is_invalid()
            || self.lua_inline_edit_widget_id.is_empty()
            || self.lua_inline_edit_storage_key.is_empty()
        {
            return;
        }
        let value = read_edit_text(self.lua_inline_edit);
        if let Some(engine) = self.widget_engine.as_mut() {
            engine.runtime_set_storage_value(
                &self.lua_inline_edit_widget_id,
                &self.lua_inline_edit_storage_key,
                &value,
            );
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `CommitLuaInlineTextEdit`.
    pub(crate) fn commit_lua_inline_text_edit(&mut self, cancel: bool) {
        if self.lua_inline_edit.is_invalid() {
            return;
        }
        let edit = self.lua_inline_edit;
        self.lua_inline_edit = HWND::default();
        // SAFETY: removes the subclass installed by this app.
        unsafe {
            let _ = RemoveWindowSubclass(edit, Some(DesktopApp::lua_inline_edit_subclass_proc), 1);
        }

        let value = if cancel {
            String::new()
        } else {
            read_edit_text(edit)
        };
        // SAFETY: the edit is owned by this app.
        unsafe {
            let _ = DestroyWindow(edit);
        }
        if !self.lua_inline_edit_font.is_invalid() {
            // SAFETY: the font is owned by this app.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.lua_inline_edit_font.0));
            }
            self.lua_inline_edit_font = HFONT::default();
        }
        if !self.lua_inline_edit_background_brush.is_invalid() {
            // SAFETY: the brush is owned by this app.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.lua_inline_edit_background_brush.0));
            }
            self.lua_inline_edit_background_brush = HBRUSH::default();
        }

        if !self.lua_inline_edit_widget_id.is_empty()
            && !self.lua_inline_edit_storage_key.is_empty()
        {
            let write_value = if cancel && self.lua_inline_edit_live_update {
                Some(self.lua_inline_edit_original_text.clone())
            } else if !cancel {
                Some(value)
            } else {
                None
            };
            if let (Some(value), Some(engine)) = (write_value, self.widget_engine.as_mut()) {
                engine.runtime_set_storage_value(
                    &self.lua_inline_edit_widget_id,
                    &self.lua_inline_edit_storage_key,
                    &value,
                );
            }
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
        }

        self.lua_inline_edit_widget_id.clear();
        self.lua_inline_edit_storage_key.clear();
        self.lua_inline_edit_original_text.clear();
        self.lua_inline_edit_multiline = false;
        self.lua_inline_edit_live_update = false;
        self.lua_inline_edit_text_color = rgb(0, 0, 0);
        self.lua_inline_edit_background_color = rgb(255, 255, 255);
        self.interaction_pinned_widget_id.clear();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `LuaInlineEditSubclassProc`.
    pub(crate) unsafe extern "system" fn lua_inline_edit_subclass_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _subclass_id: usize,
        ref_data: usize,
    ) -> LRESULT {
        let app = ref_data as *mut DesktopApp;
        if app.is_null() {
            return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        }
        // SAFETY: the pointer comes from the live app stored as ref data.
        let app = unsafe { &mut *app };
        match message {
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE.0 as usize {
                    app.commit_lua_inline_text_edit(true);
                    return LRESULT(0);
                }
                if wparam.0 == VK_RETURN.0 as usize {
                    let ctrl = (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;
                    if !app.lua_inline_edit_multiline || ctrl {
                        app.commit_lua_inline_text_edit(false);
                        return LRESULT(0);
                    }
                }
                if wparam.0 == VK_DELETE.0 as usize && app.lua_inline_edit_live_update {
                    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
                    app.preview_lua_inline_text_edit();
                    return result;
                }
            }
            WM_CHAR | WM_PASTE | WM_CUT | WM_CLEAR | WM_UNDO => {
                let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
                app.preview_lua_inline_text_edit();
                return result;
            }
            WM_IME_COMPOSITION => {
                let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
                if (lparam.0 & GCS_RESULTSTR.0 as isize) != 0 {
                    app.preview_lua_inline_text_edit();
                }
                return result;
            }
            WM_KILLFOCUS => {
                app.commit_lua_inline_text_edit(false);
                return LRESULT(0);
            }
            _ => {}
        }
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }
}
