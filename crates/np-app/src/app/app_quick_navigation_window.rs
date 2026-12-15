//! Port of the legacy `src/app/app_quick_navigation_window.cpp`.
//!
//! Quick-navigation hotkey, window, search edit and positioning lifecycle.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateRoundRectRgn, DeleteObject, GetStockObject, InvalidateRect,
    MonitorFromPoint, SetWindowRgn, UpdateWindow, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
    DEFAULT_CHARSET, DEFAULT_GUI_FONT, DEFAULT_PITCH, FF_SWISS, FW_NORMAL, HGDIOBJ,
    MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::UI::Controls::{EM_SETCUEBANNER, EM_SETMARGINS, EM_SETSEL};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, RegisterHotKey, SetFocus, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::Shell::{
    RemoveWindowSubclass, SetWindowSubclass, SHGetFileInfoW, SHFILEINFOW, SHGFI_SMALLICON,
    SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetCursorPos, GetWindowTextLengthW, GetWindowTextW, IsWindow,
    SendMessageW, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, EC_LEFTMARGIN, EC_RIGHTMARGIN, ES_AUTOHSCROLL, GWLP_ID,
    HWND_NOTOPMOST, HWND_TOPMOST, LWA_ALPHA, MB_ICONWARNING, SET_WINDOW_POS_FLAGS, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WM_SETFONT,
    WINDOW_EX_STYLE, WINDOW_STYLE, WS_CLIPCHILDREN, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Matrix3x2;

use crate::app::desktop_app::{
    DesktopApp, QuickNavigationEverythingEntry, QuickNavigationInvocationSource,
    QuickNavigationPostCloseAction,
};
use crate::app::quick_navigation_helpers::{
    quick_navigation_format_modified_time, quick_navigation_read_ime_composition_string,
};
use crate::constants::{
    QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE, QUICK_NAVIGATION_HOTKEY_ID,
    QUICK_NAVIGATION_WINDOW_CLASS_NAME,
};
use crate::dock_launch_animation::system_animations_enabled;
use crate::types::DesktopWidgetType;
use crate::ui_animation_scheduler::UiAnimationScheduler;
use crate::utils::{
    make_rect, to_upper_invariant, write_diagnostic_log_entry, DiagnosticLogLevel,
};

fn window_valid(window: HWND) -> bool {
    !window.0.is_null() && unsafe { IsWindow(Some(window)) }.as_bool()
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn colorref_zero() -> windows::Win32::Foundation::COLORREF {
    windows::Win32::Foundation::COLORREF(0)
}

/// Mirror of `PathFindExtensionW` for the cases used here (the dot after the
/// last path separator).
fn path_find_extension(path: &str) -> &str {
    let Some(dot) = path.rfind('.') else {
        return "";
    };
    let tail = &path[dot..];
    if tail.contains('\\') || tail.contains('/') {
        return "";
    }
    tail
}

impl DesktopApp {
    /// Legacy `UnregisterNavigationHotkey`.
    pub(crate) unsafe fn unregister_navigation_hotkey(&mut self) {
        if self.navigation_hotkey_registered && !self.navigation_hotkey_hwnd.0.is_null() {
            let _ = unsafe {
                UnregisterHotKey(
                    Some(self.navigation_hotkey_hwnd),
                    QUICK_NAVIGATION_HOTKEY_ID,
                )
            };
        }
        self.navigation_hotkey_registered = false;
        self.navigation_hotkey_hwnd = HWND::default();
    }

    /// Legacy `CreateQuickNavigationWindow`.
    pub(crate) unsafe fn create_quick_navigation_window(&mut self) -> bool {
        if window_valid(self.quick_navigation_hwnd) {
            return true;
        }

        let class = wide_z(QUICK_NAVIGATION_WINDOW_CLASS_NAME);
        let title = wide_z(&crate::l10n::tr("app.interact.quick_nav_title"));
        let mut ex_style = WS_EX_TOOLWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0;
        if self.quick_navigation_topmost {
            ex_style |= WS_EX_TOPMOST.0;
        }
        // SAFETY: creates the quick-navigation host owned by this app.
        let created = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(ex_style),
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(self.instance),
                Some(self as *mut Self as *const c_void),
            )
        };
        let Ok(hwnd) = created else {
            return false;
        };
        self.quick_navigation_hwnd = hwnd;
        true
    }

    /// Legacy `DestroyQuickNavigationWindow`.
    pub(crate) fn destroy_quick_navigation_window(&mut self) {
        self.quick_navigation_has_last_edit_animation_frame = false;
        self.quick_nav_backdrop_compositor.reset();
        if window_valid(self.quick_navigation_search_edit) {
            // SAFETY: removes the subclass installed by this app and destroys
            // the owned edit control.
            unsafe {
                let _ = RemoveWindowSubclass(
                    self.quick_navigation_search_edit,
                    Some(Self::quick_navigation_search_subclass_proc),
                    1,
                );
                let _ = DestroyWindow(self.quick_navigation_search_edit);
            }
        }
        self.quick_navigation_search_edit = HWND::default();
        if !self.quick_navigation_search_font.is_invalid() {
            // SAFETY: the font is owned by this app.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.quick_navigation_search_font.0));
            }
            self.quick_navigation_search_font = Default::default();
        }
        self.reset_quick_nav_composition_resources();
        self.quick_nav_dcomp_effect = None;
        self.quick_nav_dcomp_visual = None;
        self.quick_nav_dcomp_target = None;
        self.quick_nav_dcomp_device = None;
        self.quick_nav_composition_commit_pending = false;
        self.quick_nav_tab_text_format = None;
        self.quick_nav_item_text_format = None;
        self.quick_nav_path_text_format = None;
        self.quick_nav_fluent_text_format = None;
        if window_valid(self.quick_navigation_hwnd) {
            // SAFETY: destroys the owned host window.
            unsafe {
                let _ = DestroyWindow(self.quick_navigation_hwnd);
            }
        }
        self.quick_navigation_hwnd = HWND::default();
        self.quick_navigation_window_region_expanded = false;
        self.quick_navigation_hover_regions.clear();
        self.quick_navigation_pointer_target = Default::default();
        self.quick_navigation_animation.reset_hidden();
        self.quick_navigation_topmost = true;
    }

    /// Legacy `SetQuickNavigationTopmost`.
    pub(crate) fn set_quick_navigation_topmost(&mut self, topmost: bool) {
        self.quick_navigation_topmost = topmost;
        let insert_after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        const FLAGS: u32 = SWP_NOMOVE.0 | SWP_NOSIZE.0 | SWP_NOACTIVATE.0;

        if window_valid(self.quick_navigation_hwnd) {
            // SAFETY: plain z-order update of the owned host.
            unsafe {
                let _ = SetWindowPos(
                    self.quick_navigation_hwnd,
                    Some(insert_after),
                    0,
                    0,
                    0,
                    0,
                    SET_WINDOW_POS_FLAGS(FLAGS),
                );
            }
        }
        self.quick_nav_backdrop_compositor
            .set_popup_topmost(topmost);
        if window_valid(self.quick_navigation_search_edit) {
            // SAFETY: plain z-order update of the owned edit control.
            unsafe {
                let _ = SetWindowPos(
                    self.quick_navigation_search_edit,
                    Some(insert_after),
                    0,
                    0,
                    0,
                    0,
                    SET_WINDOW_POS_FLAGS(FLAGS),
                );
            }
        }
    }

    /// Legacy `UpdateQuickNavigationBackdrop`.
    pub(crate) fn update_quick_navigation_backdrop(&mut self) {
        if !self.quick_nav_glass_theme || !window_valid(self.quick_navigation_hwnd) {
            self.quick_nav_backdrop_compositor.reset();
            return;
        }

        if !self.quick_nav_backdrop_compositor.is_available() {
            let initially_visible = self.quick_navigation_animation.get_visual().visible;
            if !self.quick_nav_backdrop_compositor.initialize_popup(
                self.quick_navigation_hwnd,
                self.quick_navigation_topmost,
                initially_visible,
            ) {
                let message = format!(
                    "Quick navigation native backdrop unavailable: {}",
                    self.quick_nav_backdrop_compositor.last_error()
                );
                write_diagnostic_log_entry(&message, DiagnosticLogLevel::Info);
                return;
            }
            write_diagnostic_log_entry(
                "Quick navigation native CompositionBackdropBrush initialized",
                DiagnosticLogLevel::Info,
            );
        } else {
            self.quick_nav_backdrop_compositor
                .reattach(self.quick_navigation_hwnd);
        }

        let client_rect = RECT {
            left: self.quick_navigation_rect.left - self.quick_navigation_host_rect.left,
            top: self.quick_navigation_rect.top - self.quick_navigation_host_rect.top,
            right: self.quick_navigation_rect.right - self.quick_navigation_host_rect.left,
            bottom: self.quick_navigation_rect.bottom - self.quick_navigation_host_rect.top,
        };
        if crate::utils::is_rect_empty_rect(&client_rect) {
            return;
        }
        let corner_radius = self.quick_nav_scale(16) as f32 / 2.0;
        self.quick_nav_backdrop_compositor.begin_frame(true);
        self.quick_nav_backdrop_compositor
            .add_panel(client_rect, corner_radius, self.quick_nav_blur_radius);
        self.quick_nav_backdrop_compositor.end_frame(true);
        let visual = self.quick_navigation_animation.get_visual();
        let anchor_x =
            (self.quick_navigation_animation_anchor_point.x - self.quick_navigation_host_rect.left)
                as f32;
        let anchor_y =
            (self.quick_navigation_animation_anchor_point.y - self.quick_navigation_host_rect.top)
                as f32;
        self.quick_nav_backdrop_compositor.set_visual_transform(
            visual.scale,
            visual.opacity,
            anchor_x,
            anchor_y,
        );
        self.quick_nav_backdrop_compositor
            .set_visible(visual.visible);
    }

    /// Legacy `EnsureQuickNavigationSearchEdit`.
    pub(crate) fn ensure_quick_navigation_search_edit(&mut self) {
        if !window_valid(self.quick_navigation_hwnd) {
            return;
        }
        if window_valid(self.quick_navigation_search_edit) {
            return;
        }

        // The no-redirection DComp host cannot reliably carry a GDI child, so
        // the search box uses its own popup HWND on the same UI thread.
        let mut ex_style = WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0;
        if self.quick_navigation_topmost {
            ex_style |= WS_EX_TOPMOST.0;
        }
        let class = wide_z("EDIT");
        let empty = wide_z("");
        // SAFETY: creates the owned search edit.
        let created = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(ex_style),
                PCWSTR(class.as_ptr()),
                PCWSTR(empty.as_ptr()),
                WINDOW_STYLE(WS_POPUP.0 | ES_AUTOHSCROLL as u32),
                0,
                0,
                1,
                1,
                Some(self.quick_navigation_hwnd),
                None,
                Some(self.instance),
                None,
            )
        };
        let Ok(edit) = created else {
            return;
        };
        self.quick_navigation_search_edit = edit;
        // SAFETY: plain control id assignment.
        unsafe {
            SetWindowLongPtrW(edit, GWLP_ID, 1002);
        }

        let face = wide_z("Segoe UI");
        // SAFETY: plain GDI font creation.
        self.quick_navigation_search_font = unsafe {
            CreateFontW(
                -self.quick_nav_scale(15),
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
                (DEFAULT_PITCH.0 as u32) | (FF_SWISS.0 as u32),
                PCWSTR(face.as_ptr()),
            )
        };
        let font_handle = if self.quick_navigation_search_font.is_invalid() {
            // SAFETY: stock fonts are process-wide.
            HGDIOBJ(unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0)
        } else {
            HGDIOBJ(self.quick_navigation_search_font.0)
        };
        let margin = (self.quick_nav_scale(10).max(1) & 0xFFFF) as u32;
        let margins = (margin & 0xFFFF) | (margin << 16);
        let hint = wide_z(&crate::l10n::tr("app.nav.search_hint"));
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
            let _ = SendMessageW(
                edit,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(hint.as_ptr() as isize)),
            );
            let _ = SetWindowSubclass(
                edit,
                Some(Self::quick_navigation_search_subclass_proc),
                1,
                self as *mut Self as usize,
            );
        }
    }

    /// Legacy `UpdateQuickNavigationSearchEditRect`.
    pub(crate) fn update_quick_navigation_search_edit_rect(&mut self) {
        if !window_valid(self.quick_navigation_search_edit) {
            return;
        }
        let search = self.get_quick_navigation_search_rect(self.quick_navigation_rect);
        let width = (search.right - search.left - self.quick_nav_scale(8)).max(1);
        let height = (search.bottom - search.top - self.quick_nav_scale(10)).max(1);
        let insert_after = if self.quick_navigation_topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        // SAFETY: plain placement of the owned edit control.
        unsafe {
            let _ = SetWindowPos(
                self.quick_navigation_search_edit,
                Some(insert_after),
                search.left + self.virtual_left + self.quick_nav_scale(4),
                search.top + self.virtual_top + self.quick_nav_scale(6),
                width,
                height,
                SWP_NOACTIVATE,
            );
            let region = CreateRoundRectRgn(
                0,
                0,
                width + 1,
                height + 1,
                self.quick_nav_scale(8),
                self.quick_nav_scale(8),
            );
            if !region.is_invalid()
                && SetWindowRgn(self.quick_navigation_search_edit, Some(region), false) == 0
            {
                let _ = DeleteObject(HGDIOBJ(region.0));
            }
        }
    }

    /// Legacy `GetQuickNavigationEffectiveSearchText`.
    #[must_use]
    pub(crate) fn get_quick_navigation_effective_search_text(&self) -> String {
        let mut result = self.quick_navigation_search_text.clone();
        result.push_str(&self.quick_navigation_search_composition_text);
        result
    }

    /// Legacy `RefreshQuickNavigationSearchCompositionText`.
    pub(crate) fn refresh_quick_navigation_search_composition_text(
        &mut self,
        edit: HWND,
        composition_flags: LPARAM,
    ) {
        const GCS_COMPSTR: i32 = 0x0008;
        if (composition_flags.0 as i32 & GCS_COMPSTR) == 0 {
            return;
        }

        let previous_query = self.get_quick_navigation_effective_search_text();
        self.quick_navigation_search_composition_text =
            quick_navigation_read_ime_composition_string(edit);
        if self.get_quick_navigation_effective_search_text() != previous_query {
            self.quick_navigation_initial_jump_open = false;
            self.reset_quick_navigation_keyboard_target();
            self.quick_navigation_everything_result_limit =
                QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE;
            self.refresh_quick_navigation_everything_results();
            self.quick_navigation_scroll_offset = 0;
            self.invalidate_quick_navigation_window(false);
        }
    }

    /// Legacy `ClearQuickNavigationSearchCompositionText`.
    pub(crate) fn clear_quick_navigation_search_composition_text(&mut self) {
        if self.quick_navigation_search_composition_text.is_empty() {
            return;
        }

        let previous_query = self.get_quick_navigation_effective_search_text();
        self.quick_navigation_search_composition_text.clear();
        if self.get_quick_navigation_effective_search_text() != previous_query {
            self.quick_navigation_initial_jump_open = false;
            self.reset_quick_navigation_keyboard_target();
            self.quick_navigation_everything_result_limit =
                QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE;
            self.refresh_quick_navigation_everything_results();
            self.quick_navigation_scroll_offset = 0;
            self.invalidate_quick_navigation_window(false);
        }
    }

    /// Legacy `RefreshQuickNavigationSearchText`.
    pub(crate) fn refresh_quick_navigation_search_text(&mut self) {
        self.reset_quick_navigation_keyboard_target();
        self.quick_navigation_initial_jump_open = false;
        let previous_query = self.get_quick_navigation_effective_search_text();
        self.quick_navigation_search_text.clear();
        if !window_valid(self.quick_navigation_search_edit) {
            if !previous_query.is_empty() {
                self.clear_quick_navigation_everything_results();
            }
            return;
        }
        // SAFETY: plain text queries against the owned edit control.
        let length =
            unsafe { GetWindowTextLengthW(self.quick_navigation_search_edit) }.max(0) as usize;
        if length == 0 {
            if self.get_quick_navigation_effective_search_text() != previous_query {
                self.quick_navigation_everything_result_limit =
                    QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE;
                self.refresh_quick_navigation_everything_results();
            }
            return;
        }
        let mut buffer = vec![0u16; length + 1];
        // SAFETY: the buffer is sized for `length` characters plus a terminator.
        let copied = unsafe {
            GetWindowTextW(
                self.quick_navigation_search_edit,
                &mut buffer[..length + 1],
            )
        };
        buffer.truncate(copied.max(0) as usize);
        self.quick_navigation_search_text = String::from_utf16_lossy(&buffer);
        if self.get_quick_navigation_effective_search_text() != previous_query {
            self.quick_navigation_everything_result_limit =
                QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE;
            self.refresh_quick_navigation_everything_results();
        }
    }

    /// Legacy `ClearQuickNavigationEverythingResults`.
    pub(crate) fn clear_quick_navigation_everything_results(&mut self) {
        self.quick_navigation_app_result_indices.clear();
        self.quick_navigation_apps_expanded = false;
        self.quick_navigation_everything_results.clear();
        self.quick_navigation_everything_has_more = false;
        self.quick_navigation_everything_result_limit =
            QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE;
    }

    /// Legacy `GetQuickNavigationEverythingIconIndex`.
    pub(crate) fn get_quick_navigation_everything_icon_index(
        &mut self,
        path: &str,
        is_directory: bool,
    ) -> i32 {
        if is_directory {
            if let Some(cached) = self
                .quick_navigation_everything_icon_cache
                .get("<DIR>")
            {
                return *cached;
            }

            let mut info = SHFILEINFOW::default();
            let query = if path.is_empty() { "<DIR>" } else { path };
            let query_wide = wide_z(query);
            // SAFETY: path-based file info query with a writable output.
            let image_list = unsafe {
                SHGetFileInfoW(
                    PCWSTR(query_wide.as_ptr()),
                    FILE_ATTRIBUTE_DIRECTORY,
                    Some(&mut info),
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
                )
            };
            let icon_index = if image_list != 0 { info.iIcon } else { -1 };
            if image_list != 0 {
                self.quick_navigation_system_image_list_small = image_list as isize;
            }
            self.quick_navigation_everything_icon_cache
                .insert("<DIR>".to_owned(), icon_index);
            return icon_index;
        }

        let mut extension = to_upper_invariant(path_find_extension(path));
        if extension.is_empty() {
            extension = "<FILE>".to_owned();
        }

        let per_file_icon = !path.is_empty()
            && matches!(
                extension.as_str(),
                ".EXE" | ".LNK" | ".DLL" | ".ICO" | ".SCR" | ".MSI" | ".CPL"
            );
        let cache_key = if per_file_icon {
            to_upper_invariant(path)
        } else {
            extension.clone()
        };

        if let Some(cached) = self
            .quick_navigation_everything_icon_cache
            .get(&cache_key)
        {
            return *cached;
        }

        let mut info = SHFILEINFOW::default();
        let mut image_list = 0usize;
        if per_file_icon {
            let path_wide = wide_z(path);
            // SAFETY: path-based file info query with a writable output.
            image_list = unsafe {
                SHGetFileInfoW(
                    PCWSTR(path_wide.as_ptr()),
                    windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
                    Some(&mut info),
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_SYSICONINDEX | SHGFI_SMALLICON,
                )
            };
        }
        if image_list == 0 {
            let extension_wide = wide_z(&extension);
            // SAFETY: extension-based file info query with a writable output.
            image_list = unsafe {
                SHGetFileInfoW(
                    PCWSTR(extension_wide.as_ptr()),
                    FILE_ATTRIBUTE_NORMAL,
                    Some(&mut info),
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
                )
            };
        }

        let icon_index = if image_list != 0 { info.iIcon } else { -1 };
        if image_list != 0 {
            self.quick_navigation_system_image_list_small = image_list as isize;
        }
        self.quick_navigation_everything_icon_cache
            .insert(cache_key, icon_index);
        icon_index
    }

    /// Legacy `RefreshQuickNavigationEverythingResults`.
    pub(crate) fn refresh_quick_navigation_everything_results(&mut self) {
        let preserve_loaded_order = self.quick_navigation_everything_result_limit
            > QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE
            && !self.quick_navigation_everything_results.is_empty();
        let previous_results = if preserve_loaded_order {
            self.quick_navigation_everything_results.clone()
        } else {
            Vec::new()
        };

        self.quick_navigation_app_result_indices.clear();
        self.quick_navigation_apps_expanded = false;
        self.quick_navigation_everything_results.clear();
        self.quick_navigation_everything_has_more = false;
        let query = self.get_quick_navigation_effective_search_text();
        if query.is_empty() {
            return;
        }

        self.refresh_quick_navigation_app_results();

        let request_limit = self
            .quick_navigation_everything_result_limit
            .max(QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE);
        self.quick_navigation_everything_result_limit = request_limit;
        let search_results = self.search_everything_cached(&query, request_limit);
        self.quick_navigation_everything_has_more =
            search_results.len() >= request_limit as usize;

        let mut seen_paths: HashSet<String> = HashSet::new();
        let mut appended: Vec<QuickNavigationEverythingEntry> = Vec::new();
        let append_result =
            |app: &mut Self,
             appended: &mut Vec<QuickNavigationEverythingEntry>,
             seen_paths: &mut HashSet<String>,
             result: &crate::everything_search::EverythingSearchResult| {
                if result.path.is_empty() {
                    return;
                }
                if crate::shell_item_visibility::is_always_hidden(if result.name.is_empty() {
                    &result.path
                } else {
                    &result.name
                }) {
                    return;
                }
                let normalized = to_upper_invariant(&result.path);
                if !seen_paths.insert(normalized) {
                    return;
                }

                let name = if result.name.is_empty() {
                    crate::everything_search::file_name_from_path(&result.path)
                } else {
                    result.name.clone()
                };
                let icon_index =
                    app.get_quick_navigation_everything_icon_index(&result.path, result.is_directory);
                appended.push(QuickNavigationEverythingEntry {
                    name,
                    path: result.path.clone(),
                    date_modified: result.date_modified,
                    modified_text: quick_navigation_format_modified_time(&result.date_modified),
                    is_directory: result.is_directory,
                    system_icon_index: icon_index,
                });
            };

        if preserve_loaded_order {
            let mut result_indices_by_path: HashMap<String, usize> =
                HashMap::with_capacity(search_results.len());
            for (index, result) in search_results.iter().enumerate() {
                if result.path.is_empty() {
                    continue;
                }
                result_indices_by_path.insert(to_upper_invariant(&result.path), index);
            }

            for previous in &previous_results {
                let key = to_upper_invariant(&previous.path);
                if let Some(&index) = result_indices_by_path.get(&key) {
                    append_result(self, &mut appended, &mut seen_paths, &search_results[index]);
                }
            }
        }

        for result in &search_results {
            append_result(self, &mut appended, &mut seen_paths, result);
        }
        self.quick_navigation_everything_results = appended;
    }

    /// Legacy `PositionQuickNavigationWindow`.
    pub(crate) fn position_quick_navigation_window(&mut self) {
        if !window_valid(self.quick_navigation_hwnd) {
            return;
        }

        self.quick_navigation_rect = self.get_quick_navigation_rect();
        let anchor_rect = make_rect(
            self.quick_navigation_animation_anchor_point.x - 1,
            self.quick_navigation_animation_anchor_point.y - 1,
            self.quick_navigation_animation_anchor_point.x + 2,
            self.quick_navigation_animation_anchor_point.y + 2,
        );
        self.quick_navigation_host_rect = union_rect(self.quick_navigation_rect, anchor_rect);
        self.quick_navigation_host_rect.left -= 2;
        self.quick_navigation_host_rect.top -= 2;
        self.quick_navigation_host_rect.right += 2;
        self.quick_navigation_host_rect.bottom += 2;
        let width =
            (self.quick_navigation_host_rect.right - self.quick_navigation_host_rect.left).max(1);
        let height =
            (self.quick_navigation_host_rect.bottom - self.quick_navigation_host_rect.top).max(1);

        // Reserve the complete animation path once; the animation frame shrinks
        // the region to the final panel once the transform reaches rest.
        self.update_quick_navigation_window_region(true);
        const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
        const DWMWCP_DONOTROUND: i32 = 1;
        let corner: i32 = DWMWCP_DONOTROUND;
        // SAFETY: plain DWM attribute update.
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.quick_navigation_hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(
                    DWMWA_WINDOW_CORNER_PREFERENCE as i32,
                ),
                (&raw const corner).cast(),
                std::mem::size_of::<i32>() as u32,
            );
        }

        let insert_after = if self.quick_navigation_topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        // SAFETY: plain placement of the owned host window.
        unsafe {
            let _ = SetWindowPos(
                self.quick_navigation_hwnd,
                Some(insert_after),
                self.quick_navigation_host_rect.left + self.virtual_left,
                self.quick_navigation_host_rect.top + self.virtual_top,
                width,
                height,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            );
        }
        self.update_quick_navigation_backdrop();
        self.ensure_quick_navigation_search_edit();
        self.update_quick_navigation_search_edit_rect();
        self.apply_quick_navigation_animation_frame();
    }

    /// Legacy `UpdateQuickNavigationWindowRegion`.
    pub(crate) fn update_quick_navigation_window_region(&mut self, expanded: bool) {
        if !window_valid(self.quick_navigation_hwnd)
            || self.quick_navigation_window_region_expanded == expanded
        {
            return;
        }
        if expanded {
            // SAFETY: clearing the window region.
            if unsafe { SetWindowRgn(self.quick_navigation_hwnd, None, false) } != 0 {
                self.quick_navigation_window_region_expanded = true;
            }
            return;
        }

        let panel_region_rect = RECT {
            left: self.quick_navigation_rect.left - self.quick_navigation_host_rect.left,
            top: self.quick_navigation_rect.top - self.quick_navigation_host_rect.top,
            right: self.quick_navigation_rect.right - self.quick_navigation_host_rect.left,
            bottom: self.quick_navigation_rect.bottom - self.quick_navigation_host_rect.top,
        };
        // SAFETY: region creation and assignment on the owned host.
        unsafe {
            let panel_region = CreateRoundRectRgn(
                panel_region_rect.left,
                panel_region_rect.top,
                panel_region_rect.right + 1,
                panel_region_rect.bottom + 1,
                self.quick_nav_scale(16),
                self.quick_nav_scale(16),
            );
            if !panel_region.is_invalid() {
                if SetWindowRgn(self.quick_navigation_hwnd, Some(panel_region), false) == 0 {
                    let _ = DeleteObject(HGDIOBJ(panel_region.0));
                } else {
                    self.quick_navigation_window_region_expanded = false;
                }
            }
        }
    }

    /// Legacy `InvalidateQuickNavigationWindow`.
    pub(crate) fn invalidate_quick_navigation_window(&mut self, immediate: bool) {
        if window_valid(self.quick_navigation_hwnd) {
            // SAFETY: plain invalidation of the owned host.
            unsafe {
                let _ = InvalidateRect(Some(self.quick_navigation_hwnd), None, false);
                // WM_MOUSEMOVE dispatches before WM_PAINT; hover callers present
                // each target transition synchronously.
                if immediate && !self.quick_nav_composition_paint_in_progress {
                    let _ = UpdateWindow(self.quick_navigation_hwnd);
                }
            }
        }
    }

    /// Legacy `ApplyNavigationHotkey`.
    pub(crate) unsafe fn apply_navigation_hotkey(&mut self) {
        unsafe { self.unregister_navigation_hotkey() };
        if !self.navigation_settings.enabled || self.navigation_settings.virtual_key == 0 {
            return;
        }

        let hotkey_window = if !self.input_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() }
        {
            self.input_hwnd
        } else if !self.control_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.control_hwnd)).as_bool() }
        {
            self.control_hwnd
        } else {
            self.hwnd
        };
        if hotkey_window.0.is_null() {
            return;
        }

        let modifiers = HOT_KEY_MODIFIERS(self.navigation_settings.modifiers | MOD_NOREPEAT.0);
        let registered = unsafe {
            RegisterHotKey(
                Some(hotkey_window),
                QUICK_NAVIGATION_HOTKEY_ID,
                modifiers,
                self.navigation_settings.virtual_key,
            )
        }
        .is_ok();
        self.navigation_hotkey_registered = registered;
        if registered {
            self.navigation_hotkey_hwnd = hotkey_window;
        }
    }

    /// Legacy `GetQuickNavTabLabel`.
    #[must_use]
    pub(crate) fn get_quick_nav_tab_label(&self, tab: usize) -> String {
        if tab == 0 {
            return crate::l10n::tr("app.nav.tab_desktop");
        }
        if tab == 1 {
            return crate::l10n::tr("app.nav.tab_mapping");
        }
        let collection_indices = self.get_quick_navigation_collection_indices();
        let Some(&widget_index) = collection_indices.get(tab - 2) else {
            return String::new();
        };
        let widget = &self.widgets[widget_index];
        if !widget.title.is_empty() {
            return widget.title.clone();
        }
        if widget.widget_type == DesktopWidgetType::FileCategories {
            return crate::l10n::tr("widget.desktop_files");
        }
        if widget.widget_type == DesktopWidgetType::FolderMapping {
            return crate::l10n::tr("widget.folder_mapping");
        }
        format!("{}{}", crate::l10n::tr("widget.collection"), tab - 1)
    }

    /// Legacy `UpdateQuickNavTabWidths`.
    pub(crate) fn update_quick_nav_tab_widths(&mut self) {
        let collection_indices = self.get_quick_navigation_collection_indices();
        let tab_count = collection_indices.len() + 2;
        self.quick_nav_tab_widths = vec![self.quick_nav_scale(72); tab_count];

        let (Some(factory), Some(format)) = (
            self.dwrite_factory.as_ref(),
            self.quick_nav_tab_text_format.as_ref(),
        ) else {
            return;
        };

        for index in 0..tab_count {
            let label = self.get_quick_nav_tab_label(index);
            let wide: Vec<u16> = label.encode_utf16().collect();
            // SAFETY: COM call with valid buffers.
            let Ok(layout) = (unsafe {
                factory.CreateTextLayout(&wide, format, 10000.0, 10000.0)
            }) else {
                continue;
            };
            let mut metrics = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
            // SAFETY: COM getter with a writable structure.
            let _ = unsafe { layout.GetMetrics(&mut metrics) };
            let measured = ((metrics.widthIncludingTrailingWhitespace.ceil() as i32)
                + self.quick_nav_scale(20))
            .clamp(self.quick_nav_scale(72), self.quick_nav_scale(200));
            self.quick_nav_tab_widths[index] = measured;
        }
    }

    /// Legacy `GetQuickNavTabDragTarget`.
    #[must_use]
    pub(crate) fn get_quick_nav_tab_drag_target(&self, drag_tab: usize, delta_x: i32) -> i32 {
        let widths = &self.quick_nav_tab_widths;
        if widths.is_empty() || drag_tab >= widths.len() {
            return 2;
        }
        let overlay = self.quick_navigation_rect;
        let source_center =
            self.get_quick_navigation_tab_rect(overlay, drag_tab).left + widths[drag_tab] / 2
                + delta_x;
        let mut target = 2i32;
        for (index, width) in widths.iter().enumerate().skip(2) {
            let rect = self.get_quick_navigation_tab_rect(overlay, index);
            if source_center < rect.left + width / 2 {
                target = index as i32;
                break;
            }
        }
        if target > widths.len() as i32 - 1 {
            target = widths.len() as i32 - 1;
        }
        target
    }

    /// Legacy `OpenQuickNavigation`.
    pub(crate) fn open_quick_navigation(&mut self, source: QuickNavigationInvocationSource) {
        if self.quick_navigation_open {
            return;
        }
        self.quick_navigation_post_close_action = None;
        self.quick_navigation_has_last_edit_animation_frame = false;
        if self.drag_session.is_active() || self.drag_drop_controller.is_external_drag_active() {
            return;
        }
        self.quick_navigation_invocation_source = source;

        let reversing_close = self.quick_navigation_animation.is_closing()
            && window_valid(self.quick_navigation_hwnd);
        if reversing_close {
            if source == QuickNavigationInvocationSource::DockSearch {
                let mut cursor = POINT::default();
                // SAFETY: plain cursor query.
                if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                    let app_point = POINT {
                        x: cursor.x - self.virtual_left,
                        y: cursor.y - self.virtual_top,
                    };
                    if let Some(dock) = self.get_dock_container_at_point(app_point) {
                        // SAFETY: dock containers live in the app-owned tree.
                        let (is_search, search_rect) = unsafe {
                            ((*dock).is_search_point(app_point), (*dock).get_search_rect())
                        };
                        if is_search && !crate::utils::is_rect_empty_rect(&search_rect) {
                            self.quick_navigation_animation_anchor_point = POINT {
                                x: (search_rect.left + search_rect.right) / 2,
                                y: (search_rect.top + search_rect.bottom) / 2,
                            };
                            self.position_quick_navigation_window();
                        }
                    }
                }
            }
            self.quick_navigation_open = true;
            if window_valid(self.quick_navigation_search_edit) {
                // SAFETY: plain visibility updates of the owned edit control.
                unsafe {
                    let _ = EnableWindow(self.quick_navigation_search_edit, true);
                    let _ = ShowWindow(self.quick_navigation_search_edit, SW_SHOWNOACTIVATE);
                }
            }
            if system_animations_enabled() {
                self.quick_navigation_animation
                    .open(UiAnimationScheduler::monotonic_milliseconds() as u64);
                self.ensure_ui_animation_frame();
            } else {
                self.quick_navigation_animation.show_immediately();
            }
            self.apply_quick_navigation_animation_frame();
            if window_valid(self.quick_navigation_search_edit) {
                // SAFETY: plain focus updates on the owned edit control.
                unsafe {
                    let _ = SetForegroundWindow(self.quick_navigation_search_edit);
                    let _ = SetFocus(Some(self.quick_navigation_search_edit));
                    let _ = SendMessageW(
                        self.quick_navigation_search_edit,
                        EM_SETSEL,
                        Some(WPARAM(0)),
                        Some(LPARAM(-1)),
                    );
                }
            } else if window_valid(self.quick_navigation_hwnd) {
                // SAFETY: plain focus updates on the owned host.
                unsafe {
                    let _ = SetForegroundWindow(self.quick_navigation_hwnd);
                    let _ = SetFocus(Some(self.quick_navigation_hwnd));
                }
            }
            return;
        }

        let mut cursor = POINT::default();
        // SAFETY: plain cursor query.
        if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
            self.quick_navigation_open_point = POINT {
                x: cursor.x - self.virtual_left,
                y: cursor.y - self.virtual_top,
            };
            self.quick_navigation_last_mouse_point = self.quick_navigation_open_point;
            let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            if !monitor.0.is_null() {
                // SAFETY: plain monitor DPI query.
                let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
            }
            self.quick_nav_dpi_scale = dpi_x as f32 / 96.0;
        } else {
            self.quick_navigation_open_point = self.last_mouse_point;
            self.quick_navigation_last_mouse_point = self.quick_navigation_open_point;
        }
        self.quick_navigation_animation_anchor_point = self.quick_navigation_open_point;
        if source == QuickNavigationInvocationSource::DockSearch {
            if let Some(dock) = self.get_dock_container_at_point(self.quick_navigation_open_point) {
                // SAFETY: dock containers live in the app-owned tree.
                let (is_search, search_rect) = unsafe {
                    (
                        (*dock).is_search_point(self.quick_navigation_open_point),
                        (*dock).get_search_rect(),
                    )
                };
                if is_search && !crate::utils::is_rect_empty_rect(&search_rect) {
                    self.quick_navigation_animation_anchor_point = POINT {
                        x: (search_rect.left + search_rect.right) / 2,
                        y: (search_rect.top + search_rect.bottom) / 2,
                    };
                }
            }
        }

        self.ensure_quick_nav_text_formats();
        self.update_quick_nav_tab_widths();
        self.quick_navigation_open = true;
        self.ensure_nav_tab_order();
        let active = self.quick_navigation_active_widget_index;
        let keep_mapping_tab = active == usize::MAX - 1;
        let valid_collection = active < self.widgets.len()
            && matches!(
                self.widgets[active].widget_type,
                DesktopWidgetType::Collection
                    | DesktopWidgetType::FileCategories
                    | DesktopWidgetType::FolderMapping
            );
        if !keep_mapping_tab && !valid_collection {
            self.quick_navigation_active_widget_index = usize::MAX;
        }
        self.quick_navigation_scroll_offset = 0;
        self.quick_navigation_tab_scroll_offset = 0;
        self.quick_navigation_initial_jump_open = false;
        self.reset_quick_navigation_keyboard_target();
        self.quick_navigation_search_text.clear();
        self.quick_navigation_search_composition_text.clear();
        self.clear_quick_navigation_everything_results();
        self.start_quick_navigation_app_indexing();
        self.quick_navigation_animation.reset_hidden();
        // SAFETY: creates the quick-navigation host.
        if !unsafe { self.create_quick_navigation_window() } {
            self.quick_navigation_open = false;
            // SAFETY: plain beep.
            unsafe {
                let _ = MessageBeep(MB_ICONWARNING);
            }
            return;
        }
        self.position_quick_navigation_window();
        if window_valid(self.quick_navigation_search_edit) {
            // SAFETY: clears the owned edit control.
            unsafe {
                let _ = SetWindowTextW(self.quick_navigation_search_edit, PCWSTR(wide_z("").as_ptr()));
            }
        }
        // Positioning leaves every visual at zero opacity. Build and present
        // the first content surface while still hidden.
        self.invalidate_quick_navigation_window(true);
        if window_valid(self.quick_navigation_search_edit) {
            // SAFETY: plain visibility/transparency updates of the owned edit.
            unsafe {
                let _ = EnableWindow(self.quick_navigation_search_edit, true);
                let _ = SetLayeredWindowAttributes(
                    self.quick_navigation_search_edit,
                    colorref_zero(),
                    0,
                    LWA_ALPHA,
                );
                let _ = ShowWindow(self.quick_navigation_search_edit, SW_SHOWNOACTIVATE);
            }
        }
        if system_animations_enabled() {
            self.quick_navigation_animation
                .open(UiAnimationScheduler::monotonic_milliseconds() as u64);
            self.ensure_ui_animation_frame();
        } else {
            self.quick_navigation_animation.show_immediately();
        }
        self.apply_quick_navigation_animation_frame();
        if window_valid(self.quick_navigation_search_edit) {
            // SAFETY: plain focus updates on the owned edit control.
            unsafe {
                let _ = SetForegroundWindow(self.quick_navigation_search_edit);
                let _ = SetFocus(Some(self.quick_navigation_search_edit));
                let _ = SendMessageW(
                    self.quick_navigation_search_edit,
                    EM_SETSEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(-1)),
                );
            }
        } else if window_valid(self.quick_navigation_hwnd) {
            // SAFETY: plain focus updates on the owned host.
            unsafe {
                let _ = SetForegroundWindow(self.quick_navigation_hwnd);
                let _ = SetFocus(Some(self.quick_navigation_hwnd));
            }
        }
    }

    /// Legacy `CloseQuickNavigation`.
    pub(crate) fn close_quick_navigation(&mut self) {
        if !self.quick_navigation_open {
            return;
        }
        if self.rename_controller.is_quick_navigation_presentation()
            && window_valid(self.rename_edit)
        {
            self.commit_rename(false);
        }
        let mut animation_anchor_changed = false;
        let mut cursor = POINT::default();
        // SAFETY: plain cursor query.
        if self.quick_navigation_invocation_source != QuickNavigationInvocationSource::DockSearch
            && unsafe { GetCursorPos(&mut cursor) }.is_ok()
        {
            let current_pointer = POINT {
                x: cursor.x - self.virtual_left,
                y: cursor.y - self.virtual_top,
            };
            if current_pointer.x != self.quick_navigation_animation_anchor_point.x
                || current_pointer.y != self.quick_navigation_animation_anchor_point.y
            {
                self.quick_navigation_animation_anchor_point = current_pointer;
                animation_anchor_changed = true;
            }
        }
        if animation_anchor_changed && window_valid(self.quick_navigation_hwnd) {
            // Pointer-mode close animations collapse toward the current pointer;
            // recompute the compact host so the anchor remains inside it.
            self.position_quick_navigation_window();
        }
        self.quick_navigation_open = false;
        self.reset_quick_navigation_keyboard_target();
        self.quick_nav_tab_drag_index = usize::MAX;
        self.quick_nav_tab_drag_delta_x = 0;
        self.quick_nav_tab_dragging = false;
        if window_valid(self.quick_navigation_search_edit) {
            // SAFETY: plain enable update of the owned edit control.
            unsafe {
                let _ = EnableWindow(self.quick_navigation_search_edit, false);
            }
        }
        if self.custom_desktop_visible {
            // SAFETY: focuses the app-owned desktop input window.
            unsafe { self.focus_desktop_input_window() };
        }

        if !window_valid(self.quick_navigation_hwnd) {
            self.finalize_close_quick_navigation();
            return;
        }

        if system_animations_enabled() {
            self.quick_navigation_animation
                .close(UiAnimationScheduler::monotonic_milliseconds() as u64);
        } else {
            self.quick_navigation_animation.reset_hidden();
        }
        if self.quick_navigation_animation.is_hidden() {
            self.finalize_close_quick_navigation();
            return;
        }
        self.ensure_ui_animation_frame();
        self.invalidate_quick_navigation_window(false);
        self.apply_quick_navigation_animation_frame();
    }

    /// Legacy `CloseQuickNavigationThen`.
    pub(crate) fn close_quick_navigation_then(&mut self, mut action: QuickNavigationPostCloseAction) {
        if !self.quick_navigation_open {
            action(self);
            return;
        }
        self.quick_navigation_post_close_action = Some(action);
        self.close_quick_navigation();
    }

    /// Legacy `ApplyQuickNavigationAnimationFrame`.
    pub(crate) fn apply_quick_navigation_animation_frame(&mut self) {
        let visual = self.quick_navigation_animation.get_visual();
        let anchor_x = (self.quick_navigation_animation_anchor_point.x
            - self.quick_navigation_host_rect.left) as f32;
        let anchor_y = (self.quick_navigation_animation_anchor_point.y
            - self.quick_navigation_host_rect.top) as f32;

        self.quick_nav_backdrop_compositor.set_visual_transform(
            visual.scale,
            visual.opacity,
            anchor_x,
            anchor_y,
        );
        self.quick_nav_backdrop_compositor
            .set_visible(visual.visible);
        self.update_quick_navigation_window_region(
            self.quick_navigation_animation.is_animating() || !visual.visible,
        );

        if self.quick_nav_dcomp_visual.is_some() && window_valid(self.quick_navigation_hwnd) {
            let transform = Matrix3x2::scale_around(
                visual.scale,
                visual.scale,
                windows_numerics::Vector2 {
                    X: (self.quick_navigation_animation_anchor_point.x
                        - self.quick_navigation_rect.left) as f32,
                    Y: (self.quick_navigation_animation_anchor_point.y
                        - self.quick_navigation_rect.top) as f32,
                },
            );
            if let Some(visual_target) = self.quick_nav_dcomp_visual.as_ref() {
                // SAFETY: DComp property updates on the owned visual.
                unsafe {
                    let _ = visual_target.SetOffsetX2(
                        (self.quick_navigation_rect.left - self.quick_navigation_host_rect.left)
                            as f32,
                    );
                    let _ = visual_target.SetOffsetY2(
                        (self.quick_navigation_rect.top - self.quick_navigation_host_rect.top) as f32,
                    );
                    let _ = visual_target.SetTransform2(&transform);
                }
            }
            if let Some(effect) = self.quick_nav_dcomp_effect.as_ref() {
                // SAFETY: DComp property update on the owned effect.
                unsafe {
                    let _ = effect.SetOpacity2(visual.opacity);
                }
            }
            if self.quick_nav_dcomp_device.is_some() {
                self.commit_quick_navigation_composition_frame();
            }
        }

        if window_valid(self.quick_navigation_search_edit) {
            if !visual.visible {
                // SAFETY: plain visibility update of the owned edit control.
                unsafe {
                    let _ = ShowWindow(self.quick_navigation_search_edit, SW_HIDE);
                }
                self.quick_navigation_last_edit_animation_opacity = 0;
                self.quick_navigation_has_last_edit_animation_frame = true;
                return;
            }
            let opacity = if self.quick_navigation_animation.is_animating() {
                0u8
            } else {
                255u8
            };
            if !self.quick_navigation_has_last_edit_animation_frame
                || opacity != self.quick_navigation_last_edit_animation_opacity
            {
                // SAFETY: plain transparency update of the owned edit control.
                unsafe {
                    let _ = SetLayeredWindowAttributes(
                        self.quick_navigation_search_edit,
                        colorref_zero(),
                        opacity,
                        LWA_ALPHA,
                    );
                }
            }
            self.quick_navigation_last_edit_animation_opacity = opacity;
            self.quick_navigation_has_last_edit_animation_frame = true;
        }
    }

    /// Legacy `FinalizeCloseQuickNavigation`.
    pub(crate) fn finalize_close_quick_navigation(&mut self) {
        let mut post_close_action = self.quick_navigation_post_close_action.take();
        self.quick_navigation_last_mouse_point = POINT {
            x: i32::MIN,
            y: i32::MIN,
        };
        self.quick_navigation_has_last_edit_animation_frame = false;
        if window_valid(self.quick_navigation_search_edit) {
            // SAFETY: plain visibility update of the owned edit control.
            unsafe {
                let _ = ShowWindow(self.quick_navigation_search_edit, SW_HIDE);
            }
        }
        if window_valid(self.quick_navigation_hwnd) {
            // SAFETY: plain visibility update of the owned host.
            unsafe {
                let _ = ShowWindow(self.quick_navigation_hwnd, SW_HIDE);
            }
        }

        self.quick_navigation_scroll_offset = 0;
        self.quick_navigation_tab_scroll_offset = 0;
        self.quick_navigation_initial_jump_open = false;
        self.quick_navigation_search_text.clear();
        self.quick_navigation_search_composition_text.clear();
        self.clear_quick_navigation_everything_results();
        self.quick_navigation_rect = RECT::default();
        self.quick_navigation_host_rect = RECT::default();
        self.quick_navigation_animation.reset_hidden();
        self.destroy_quick_navigation_window();
        self.quick_navigation_invocation_source = QuickNavigationInvocationSource::Pointer;
        if let Some(action) = post_close_action.as_mut() {
            action(self);
        }
    }
}

fn union_rect(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}
