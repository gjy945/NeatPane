//! Port of the legacy `src/app/app_shell_context_menu.cpp`.

use windows::core::{Interface, PCSTR, PCWSTR, PSTR};
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu};
use windows::Win32::UI::Shell::{
    IContextMenu, IContextMenu2, IContextMenu3, CMF_CANRENAME,
    CMF_NORMAL, CMF_SYNCCASCADEMENU, CMINVOKECOMMANDINFOEX, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FO_DELETE, SHGetPathFromIDListW, SHEmptyRecycleBinW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMenuStringW, SetForegroundWindow, TrackPopupMenuEx, MF_BYCOMMAND, SW_SHOWNORMAL,
    TPM_RETURNCMD, TPM_RIGHTBUTTON,
};

use crate::app::app_context_commands::{
    copy_paths_to_clipboard, is_administrator_runnable_path, menu_row, menu_separator,
    run_path_as_administrator, show_path_properties, with_quick_action, CONTEXT_COPY_COMMAND,
    CONTEXT_COPY_PATH_COMMAND, CONTEXT_CUT_COMMAND, CONTEXT_DELETE_COMMAND, CONTEXT_MORE_COMMAND,
    CONTEXT_OPEN_COMMAND, CONTEXT_PROPERTIES_COMMAND, CONTEXT_RENAME_COMMAND,
    CONTEXT_REVEAL_LOCATION_COMMAND, CONTEXT_RUN_AS_ADMINISTRATOR_COMMAND,
};
use crate::app::desktop_app::DesktopApp;
use crate::menu_fluent_glyphs;
use crate::menu_quick_icon::MenuQuickIcon;
use crate::modern_menu::{IconFont, MenuItem};

const GLYPH_OPEN: &str = "\u{F582}";
const GLYPH_FOLDER_OPEN: &str = "\u{F42E}";
const GLYPH_RENAME: &str = "\u{F669}";
const GLYPH_CUT: &str = "\u{F33A}";
const GLYPH_COPY: &str = "\u{F32B}";
const GLYPH_DELETE: &str = "\u{F34C}";
use crate::shell_context_menu_invoke::{
    set_shell_invocation_directory, ShellInvocationDirectoryStorage,
};
use crate::shell_context_menu_site::ShellContextMenuSite;
use crate::shell_file_operation_worker::ShellFileOperationStep;

const WM_DRAWITEM: u32 = 0x002B;
const WM_MEASUREITEM: u32 = 0x002C;
const WM_INITMENUPOPUP: u32 = 0x0117;
const WM_MENUCHAR: u32 = 0x0120;

const GCS_VERBW: u32 = 4;
const GCS_VERBA: u32 = 0;
const CMIC_MASK_HWND: u32 = 0x0000_0002;

/// Returns the canonical verb string for a shell menu command, if exposed.
fn shell_command_verb(context_menu: &IContextMenu, command_offset: u32) -> String {
    let mut verb_wide = [0u16; 128];
    // SAFETY: the buffer matches the legacy command-string size.
    if unsafe {
        context_menu.GetCommandString(
            command_offset as usize,
            GCS_VERBW,
            None,
            PSTR(verb_wide.as_mut_ptr().cast()),
            verb_wide.len() as u32,
        )
    }
    .is_ok()
    {
        let length = verb_wide
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(verb_wide.len());
        return String::from_utf16_lossy(&verb_wide[..length]);
    }
    let mut verb_ansi = [0u8; 128];
    // SAFETY: the buffer matches the legacy command-string size.
    if unsafe {
        context_menu.GetCommandString(
            command_offset as usize,
            GCS_VERBA,
            None,
            PSTR(verb_ansi.as_mut_ptr()),
            verb_ansi.len() as u32,
        )
    }
    .is_ok()
    {
        let length = verb_ansi
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(verb_ansi.len());
        if let Ok(verb) = std::str::from_utf8(&verb_ansi[..length]) {
            return verb.to_owned();
        }
    }
    String::new()
}

/// Strips zero-width characters Windows 11 injects into some shell labels.
fn normalized_menu_text(text: &str) -> String {
    text.chars()
        .filter(|character| {
            !matches!(
                *character,
                '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'
            )
        })
        .collect::<String>()
        .to_lowercase()
}

fn is_empty_recycle_bin_menu_text(text: &str) -> bool {
    let normalized = normalized_menu_text(text);
    normalized.contains("清空回收站")
        || normalized.starts_with("清空")
        || normalized.contains("empty recycle bin")
}

/// Reads the filesystem path of a desktop item through its absolute PIDL.
fn desktop_item_path(item: &crate::types::DesktopItem) -> Option<String> {
    let mut buffer = [0u16; 260];
    let pidl = item.absolute_pidl.get();
    if pidl.is_null() {
        return None;
    }
    // SAFETY: the PIDL belongs to the desktop item and the buffer is writable.
    if !unsafe { SHGetPathFromIDListW(pidl.cast_const(), &mut buffer) }.as_bool() {
        return None;
    }
    let length = buffer.iter().position(|unit| *unit == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}

impl DesktopApp {
    /// Legacy `HandleShellContextMenuMessage`.
    pub(crate) fn handle_shell_context_menu_message(
        &mut self,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        let supports_context_menu2 =
            message == WM_INITMENUPOPUP || message == WM_DRAWITEM || message == WM_MEASUREITEM;
        let supports_context_menu3 = supports_context_menu2 || message == WM_MENUCHAR;
        if !supports_context_menu3 {
            return None;
        }

        if let Some(menu) = self.active_context_menu3.as_ref() {
            let mut result = LRESULT(0);
            // SAFETY: the menu is alive while the tracked menu is running.
            if unsafe { menu.HandleMenuMsg2(message, wparam, lparam, Some(&mut result)) }.is_ok() {
                return Some(result);
            }
        }
        if supports_context_menu2 {
            if let Some(menu) = self.active_context_menu2.as_ref() {
                // SAFETY: the menu is alive while the tracked menu is running.
                if unsafe { menu.HandleMenuMsg(message, wparam, lparam) }.is_ok() {
                    return Some(LRESULT(0));
                }
            }
        }
        None
    }

    /// Legacy `IsShellRenameCommand`.
    fn is_shell_rename_command(&self, context_menu: &IContextMenu, command_offset: u32) -> bool {
        let mut verb_wide = [0u16; 128];
        // SAFETY: the buffer matches the legacy command-string size.
        if unsafe {
            context_menu.GetCommandString(
                command_offset as usize,
                GCS_VERBW,
                None,
                PSTR(verb_wide.as_mut_ptr().cast()),
                verb_wide.len() as u32,
            )
        }
        .is_ok()
        {
            let length = verb_wide
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(verb_wide.len());
            if String::from_utf16_lossy(&verb_wide[..length]).eq_ignore_ascii_case("rename") {
                return true;
            }
        }
        let mut verb_ansi = [0u8; 128];
        // SAFETY: the buffer matches the legacy command-string size.
        if unsafe {
            context_menu.GetCommandString(
                command_offset as usize,
                GCS_VERBA,
                None,
                PSTR(verb_ansi.as_mut_ptr()),
                verb_ansi.len() as u32,
            )
        }
        .is_ok()
        {
            let length = verb_ansi
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(verb_ansi.len());
            if std::str::from_utf8(&verb_ansi[..length])
                .is_ok_and(|verb| verb.eq_ignore_ascii_case("rename"))
            {
                return true;
            }
        }
        false
    }

    /// Legacy `IsShellDeleteCommand`.
    pub(crate) fn is_shell_delete_command(&self, context_menu: &IContextMenu, command_offset: u32) -> bool {
        let mut verb_wide = [0u16; 128];
        // SAFETY: the buffer matches the legacy command-string size.
        if unsafe {
            context_menu.GetCommandString(
                command_offset as usize,
                GCS_VERBW,
                None,
                PSTR(verb_wide.as_mut_ptr().cast()),
                verb_wide.len() as u32,
            )
        }
        .is_ok()
        {
            let length = verb_wide
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(verb_wide.len());
            if String::from_utf16_lossy(&verb_wide[..length]).eq_ignore_ascii_case("delete") {
                return true;
            }
        }
        let mut verb_ansi = [0u8; 128];
        // SAFETY: the buffer matches the legacy command-string size.
        if unsafe {
            context_menu.GetCommandString(
                command_offset as usize,
                GCS_VERBA,
                None,
                PSTR(verb_ansi.as_mut_ptr()),
                verb_ansi.len() as u32,
            )
        }
        .is_ok()
        {
            let length = verb_ansi
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(verb_ansi.len());
            if std::str::from_utf8(&verb_ansi[..length])
                .is_ok_and(|verb| verb.eq_ignore_ascii_case("delete"))
            {
                return true;
            }
        }
        false
    }

    /// Queues the legacy undoable delete for the selected desktop items.
    pub(crate) fn queue_selected_desktop_delete(&mut self, item_index: i32) {
        let mut delete_paths: Vec<String> = Vec::new();
        for item in &self.items {
            if !item.selected || !item.desktop_icon_clsid.is_empty() {
                continue;
            }
            if let Some(path) = desktop_item_path(item) {
                delete_paths.push(path);
            }
        }
        if delete_paths.is_empty() && item_index >= 0 {
            if let Some(item) = self.items.get(item_index as usize) {
                if let Some(path) = desktop_item_path(item) {
                    delete_paths.push(path);
                }
            }
        }
        if delete_paths.is_empty() {
            return;
        }
        let steps = vec![ShellFileOperationStep {
            function: FO_DELETE,
            sources: delete_paths,
            destination: String::new(),
            flags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0) as u16,
        }];
        self.queue_shell_file_operation(
            steps,
            Some(Box::new(|app, _| {
                app.reload_items();
            })),
        );
    }

    /// Legacy `ShowFolderEntryContextMenu`.
    pub(crate) fn show_folder_entry_context_menu(
        &mut self,
        screen_point: POINT,
        widget_index: usize,
        member_index: usize,
    ) {
        if widget_index >= self.widgets.len()
            || self.widgets[widget_index].widget_type
                != crate::types::DesktopWidgetType::FolderMapping
            || member_index >= self.widgets[widget_index].folder_entries.len()
        {
            return;
        }
        self.prepare_menu_appearance(screen_point);

        let full_path = self.widgets[widget_index].folder_entries[member_index]
            .full_path
            .clone();
        let (selected_paths, _) = self.get_selected_folder_entry_paths();
        let has_selection = !selected_paths.is_empty();
        let single_selection = selected_paths.len() == 1;
        let can_run_as_administrator = single_selection
            && selected_paths
                .first()
                .is_some_and(|path| is_administrator_runnable_path(path));
        let can_show_properties = single_selection;

        let items: Vec<MenuItem> = vec![
            menu_row(
                CONTEXT_OPEN_COMMAND,
                &crate::l10n::tr("app.menu.open"),
                has_selection,
                GLYPH_OPEN,
                IconFont::FluentRegular,
            ),
            menu_row(
                CONTEXT_COPY_PATH_COMMAND,
                &crate::l10n::tr("app.menu.copy_path"),
                has_selection,
                menu_fluent_glyphs::K_COPY,
                IconFont::FluentRegular,
            ),
            menu_row(
                CONTEXT_REVEAL_LOCATION_COMMAND,
                &crate::l10n::tr("app.menu.open_file_location"),
                single_selection && crate::item_location::can_reveal(&full_path),
                GLYPH_FOLDER_OPEN,
                IconFont::FluentRegular,
            ),
            menu_separator(),
            menu_row(
                CONTEXT_RUN_AS_ADMINISTRATOR_COMMAND,
                &crate::l10n::tr("app.menu.run_as_administrator"),
                can_run_as_administrator,
                menu_fluent_glyphs::K_SHIELD,
                IconFont::FluentRegular,
            ),
            menu_row(
                CONTEXT_PROPERTIES_COMMAND,
                &crate::l10n::tr("app.menu.properties"),
                can_show_properties,
                menu_fluent_glyphs::K_INFO,
                IconFont::FluentRegular,
            ),
            menu_separator(),
            with_quick_action(
                menu_row(
                    CONTEXT_RENAME_COMMAND,
                    &crate::l10n::tr("app.menu.rename"),
                    single_selection,
                    GLYPH_RENAME,
                    IconFont::FluentRegular,
                ),
                MenuQuickIcon::Rename,
            ),
            menu_separator(),
            with_quick_action(
                menu_row(
                    CONTEXT_CUT_COMMAND,
                    &crate::l10n::tr("app.menu.cut"),
                    has_selection,
                    GLYPH_CUT,
                    IconFont::FluentRegular,
                ),
                MenuQuickIcon::Cut,
            ),
            with_quick_action(
                menu_row(
                    CONTEXT_COPY_COMMAND,
                    &crate::l10n::tr("app.menu.copy"),
                    has_selection,
                    GLYPH_COPY,
                    IconFont::FluentRegular,
                ),
                MenuQuickIcon::Copy,
            ),
            with_quick_action(
                menu_row(
                    CONTEXT_DELETE_COMMAND,
                    &crate::l10n::tr("app.settings.delete"),
                    has_selection,
                    GLYPH_DELETE,
                    IconFont::FluentRegular,
                ),
                MenuQuickIcon::Delete,
            ),
            menu_separator(),
            menu_row(
                CONTEXT_MORE_COMMAND,
                &crate::l10n::tr("app.menu.more_options"),
                single_selection,
                menu_fluent_glyphs::K_MORE_OPTIONS,
                IconFont::FluentRegular,
            ),
        ];

        let command = self.show_app_menu(&items, screen_point).command;
        let mut inline_editor_started = false;

        match command {
            CONTEXT_OPEN_COMMAND => {
                for path in &selected_paths {
                    self.open_shell_path(path);
                }
            }
            CONTEXT_REVEAL_LOCATION_COMMAND => {
                if single_selection {
                    let _ = crate::item_location::reveal(self.hwnd, &full_path);
                }
            }
            CONTEXT_COPY_PATH_COMMAND => {
                copy_paths_to_clipboard(self.shell_dialog_owner_hwnd(), &selected_paths);
            }
            CONTEXT_RUN_AS_ADMINISTRATOR_COMMAND => {
                if can_run_as_administrator {
                    if let Some(path) = selected_paths.first() {
                        run_path_as_administrator(self.shell_dialog_owner_hwnd(), path);
                    }
                }
            }
            CONTEXT_PROPERTIES_COMMAND => {
                if can_show_properties {
                    if let Some(path) = selected_paths.first() {
                        show_path_properties(self.shell_dialog_owner_hwnd(), path);
                    }
                }
            }
            CONTEXT_RENAME_COMMAND => {
                if single_selection {
                    self.begin_rename_folder_entry(widget_index, member_index);
                    inline_editor_started = !self.rename_edit.is_invalid();
                }
            }
            CONTEXT_CUT_COMMAND => {
                self.copy_cut_selected_folder_entries(true);
            }
            CONTEXT_COPY_COMMAND => {
                self.copy_cut_selected_folder_entries(false);
            }
            CONTEXT_DELETE_COMMAND => {
                self.delete_selected_folder_entries(false);
            }
            CONTEXT_MORE_COMMAND if single_selection => {
                self.show_shell_item_context_menu_for_path(&full_path, screen_point);
            }
            _ => {}
        }
        self.restore_desktop_window_layer();
        if crate::right_click_contract::should_restore_interaction_focus_after_menu(
            inline_editor_started,
        ) {
            // SAFETY: restores focus to the app-owned input proxy.
            unsafe { self.restore_interaction_input_focus() };
        }
    }

    /// Legacy `ShowShellContextMenu`.
    pub(crate) fn show_shell_context_menu(
        &mut self,
        screen_point: POINT,
        item_index: i32,
        _dock_rename_anchor: Option<RECT>,
        _dock_mapping_entry_index: Option<usize>,
    ) {
        use windows::Win32::UI::Shell::Common::ITEMIDLIST;

        let mut pidls: Vec<*const ITEMIDLIST> = Vec::new();
        if item_index >= 0 && (item_index as usize) < self.items.len() {
            for item in &self.items {
                if item.selected {
                    pidls.push(item.child_pidl.get().cast_const());
                }
            }
            if pidls.is_empty() {
                pidls.push(
                    self.items[item_index as usize]
                        .child_pidl
                        .get()
                        .cast_const(),
                );
            }
        }
        if pidls.is_empty() {
            return;
        }

        let Some(desktop_folder) = self.desktop_folder.clone() else {
            return;
        };
        let menu_owner = self.shell_dialog_owner_hwnd();
        let mut menu_site = ShellContextMenuSite::new();
        menu_site.initialize(Some(&desktop_folder), menu_owner);
        let shell_owner = if menu_site.host_window().0.is_null() {
            menu_owner
        } else {
            menu_site.host_window()
        };
        // SAFETY: the child PIDLs belong to the shell desktop folder.
        let Ok(context_menu) = (unsafe {
            desktop_folder.GetUIObjectOf::<IContextMenu>(shell_owner, &pidls, None)
        }) else {
            return;
        };
        menu_site.attach(Some(&context_menu));

        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };
        const FIRST_COMMAND: u32 = 1;
        const LAST_COMMAND: u32 = 0x7FFF;
        // SAFETY: the popup menu is live and the context menu is attached.
        let query = unsafe {
            context_menu.QueryContextMenu(
                menu,
                0,
                FIRST_COMMAND,
                LAST_COMMAND,
                CMF_NORMAL | CMF_CANRENAME | CMF_SYNCCASCADEMENU,
            )
        };
        if query.is_err() {
            // SAFETY: the menu was created above.
            let _ = unsafe { DestroyMenu(menu) };
            return;
        }

        self.active_context_menu2 = context_menu.cast::<IContextMenu2>().ok();
        self.active_context_menu3 = context_menu.cast::<IContextMenu3>().ok();

        // SAFETY: plain foreground activation for the popup owner (mirrors
        // legacy `ShowShellContextMenu`).
        unsafe {
            let _ = SetForegroundWindow(menu_owner);
        }

        // SAFETY: the owner window is valid for this thread.
        let command = unsafe {
            TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                screen_point.x,
                screen_point.y,
                menu_owner,
                None,
            )
        }
        .0 as u32;

        self.active_context_menu2 = None;
        self.active_context_menu3 = None;

        if command != 0 {
            let command_offset = command - FIRST_COMMAND;
            let verb = shell_command_verb(&context_menu, command_offset);
            let mut rename_command = self.is_shell_rename_command(&context_menu, command_offset);
            let mut delete_command = self.is_shell_delete_command(&context_menu, command_offset);
            let mut empty_recycle_bin_command = verb.eq_ignore_ascii_case("empty");
            if !rename_command || !empty_recycle_bin_command {
                let mut menu_text = [0u16; 128];
                // SAFETY: the menu is live and the buffer is writable.
                if unsafe {
                    GetMenuStringW(menu, command, Some(&mut menu_text), MF_BYCOMMAND)
                } > 0
                {
                    let text = String::from_utf16_lossy(
                        &menu_text[..menu_text.iter().position(|unit| *unit == 0).unwrap_or(0)],
                    );
                    let text_lower = text.to_lowercase();
                    rename_command = rename_command
                        || text_lower.contains("重命名")
                        || text_lower.contains("rename");
                    delete_command = delete_command
                        || text_lower.contains("删除")
                        || text_lower.contains("delete");
                    empty_recycle_bin_command =
                        empty_recycle_bin_command || is_empty_recycle_bin_menu_text(&text);
                }
            }

            if empty_recycle_bin_command {
                // SAFETY: the menu was created above.
                let _ = unsafe { DestroyMenu(menu) };
                self.restore_desktop_window_layer();
                let owner = self.shell_dialog_owner_hwnd();
                // The Recycle Bin shell verb fails to show UI when invoked
                // through our hidden context-menu site; use the dedicated
                // Shell API so the standard confirmation/progress UI runs.
                // SAFETY: flags 0 request the normal confirmation dialog.
                if let Err(error) =
                    unsafe { SHEmptyRecycleBinW(Some(owner), PCWSTR::null(), 0) }
                {
                    crate::utils::write_diagnostic_log_entry(
                        &format!("SHEmptyRecycleBinW failed: {error}"),
                        crate::utils::DiagnosticLogLevel::Warning,
                    );
                }
                self.reload_items();
                return;
            }

            if rename_command {
                self.begin_rename_selected(None);
            } else if delete_command {
                self.queue_selected_desktop_delete(item_index);
            } else {
                let invocation_directory =
                    crate::shell_context_menu_invoke::desktop_shell_invocation_directory();
                let mut directory_storage = ShellInvocationDirectoryStorage::new("");
                let mut invoke = CMINVOKECOMMANDINFOEX {
                    cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: 0x0000_4000 | 0x0000_2000 | CMIC_MASK_HWND, // UNICODE | PTINVOKE | HWND
                    hwnd: self.shell_dialog_owner_hwnd(),
                    lpVerb: PCSTR(command_offset as usize as *const u8),
                    lpVerbW: PCWSTR(command_offset as usize as *const u16),
                    nShow: SW_SHOWNORMAL.0,
                    ptInvoke: screen_point,
                    ..Default::default()
                };
                set_shell_invocation_directory(
                    &mut invoke,
                    &invocation_directory,
                    &mut directory_storage,
                );
                if !crate::crashlog::safe_invoke_command(&context_menu, &invoke) {
                    crate::utils::write_diagnostic_log_entry(
                        &format!(
                            "Shell InvokeCommand failed for verb='{verb}' offset={command_offset}"
                        ),
                        crate::utils::DiagnosticLogLevel::Warning,
                    );
                }
                self.reload_items();
            }
        }

        // SAFETY: the menu was created above.
        let _ = unsafe { DestroyMenu(menu) };
        self.restore_desktop_window_layer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_recycle_bin_label_is_detected_with_zero_width_characters() {
        assert!(is_empty_recycle_bin_menu_text("清空\u{200B}\u{200B}回收站"));
        assert!(is_empty_recycle_bin_menu_text("清空回收站(&B)"));
        assert!(is_empty_recycle_bin_menu_text("Empty Recycle Bin"));
        assert!(!is_empty_recycle_bin_menu_text("重命名"));
        assert!(!is_empty_recycle_bin_menu_text("删除"));
    }
}
