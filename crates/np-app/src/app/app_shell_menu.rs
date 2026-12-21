//! Port of the legacy `src/app/app_shell_menu.cpp`.

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{
    CLSID_NewMenu, IContextMenu, IContextMenu2, IContextMenu3, ILFree, IShellExtInit, IShellFolder,
    SHBindToParent, SHParseDisplayName, CMF_CANRENAME, CMF_EXPLORE, CMF_NORMAL,
    CMF_SYNCCASCADEMENU, CMINVOKECOMMANDINFOEX, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FO_DELETE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetSubMenu, RemoveMenu, SetForegroundWindow,
    TrackPopupMenuEx, MF_BYPOSITION, SW_SHOWNORMAL, TPM_LEFTALIGN, TPM_LEFTBUTTON, TPM_RETURNCMD,
    TPM_RIGHTBUTTON,
};

use crate::app::desktop_app::DesktopApp;
use crate::shell_context_menu_invoke::{
    desktop_shell_invocation_directory, set_shell_invocation_directory,
    shell_invocation_directory_for_item, ShellInvocationDirectoryStorage,
};
use crate::shell_context_menu_site::ShellContextMenuSite;
use crate::shell_file_operation_worker::ShellFileOperationStep;
use crate::types::DesktopWidgetType;

const DESKTOP_ICON_CLSID_THIS_PC: &str = "{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
const DESKTOP_ICON_CLSID_USER_FILES: &str = "{59031A47-3F72-44A7-89C5-5595FE6B30EE}";
const DESKTOP_ICON_CLSID_NETWORK: &str = "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";
const DESKTOP_ICON_CLSID_CONTROL_PANEL: &str = "{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}";
const DESKTOP_ICON_CLSID_RECYCLE_BIN: &str = "{645FF040-5081-101B-9F08-00AA002F954E}";

const FIRST_COMMAND: u32 = 1;
const LAST_COMMAND: u32 = 0x7FFF;

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

impl DesktopApp {
    /// Legacy `ApplyFloatingDockLayerPolicy`.
    pub(crate) fn apply_floating_dock_layer_policy(&mut self) {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WS_EX_TOPMOST,
        };

        if !self.floating_dock_visible
            || self.floating_dock_hwnd.0.is_null()
            || !unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.floating_dock_hwnd))
            }
            .as_bool()
        {
            return;
        }
        let should_be_topmost = crate::floating_dock_rules::should_floating_dock_be_topmost(
            true,
            self.shell_popup_menu_layer_depth,
        );
        // SAFETY: plain extended-style query.
        let is_topmost = (unsafe { GetWindowLongPtrW(self.floating_dock_hwnd, GWL_EXSTYLE) }
            & WS_EX_TOPMOST.0 as isize)
            != 0;
        if crate::floating_dock_rules::should_change_floating_dock_topmost(
            is_topmost,
            should_be_topmost,
        ) {
            // SAFETY: restacks the floating host without activating it.
            let _ = unsafe {
                SetWindowPos(
                    self.floating_dock_hwnd,
                    Some(if should_be_topmost {
                        HWND_TOPMOST
                    } else {
                        HWND_NOTOPMOST
                    }),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            };
        }
        self.floating_dock_backdrop_compositor
            .set_popup_topmost(should_be_topmost);
    }

    /// Legacy `BeginShellPopupMenuLayer`.
    fn begin_shell_popup_menu_layer(&mut self) {
        // TrackPopupMenuEx enters a private modal loop, so flush the frame that
        // opened the native menu before the normal application loop stops.
        let _ = self.flush_pending_composition_commit();
        self.shell_popup_menu_layer_depth = self.shell_popup_menu_layer_depth.saturating_add(1);
        self.apply_floating_dock_layer_policy();
    }

    /// Legacy `EndShellPopupMenuLayer`.
    fn end_shell_popup_menu_layer(&mut self) {
        if self.shell_popup_menu_layer_depth > 0 {
            self.shell_popup_menu_layer_depth -= 1;
        } else {
            self.shell_popup_menu_layer_depth = 0;
        }
        self.apply_floating_dock_layer_policy();
        unsafe { self.refocus_floating_dock_keyboard_session() };
        let _ = self.flush_pending_composition_commit();
    }

    /// Legacy `IsProtectedDesktopIcon`.
    #[must_use]
    pub(crate) fn is_protected_desktop_icon(&self, item: &crate::types::DesktopItem) -> bool {
        let clsid = if !item.desktop_icon_clsid.is_empty() {
            item.desktop_icon_clsid.clone()
        } else {
            crate::utils::extract_clsid_text(&item.parsing_name)
        };
        clsid.eq_ignore_ascii_case(DESKTOP_ICON_CLSID_THIS_PC)
            || clsid.eq_ignore_ascii_case(DESKTOP_ICON_CLSID_USER_FILES)
            || clsid.eq_ignore_ascii_case(DESKTOP_ICON_CLSID_NETWORK)
            || clsid.eq_ignore_ascii_case(DESKTOP_ICON_CLSID_CONTROL_PANEL)
            || clsid.eq_ignore_ascii_case(DESKTOP_ICON_CLSID_RECYCLE_BIN)
    }

    /// Shows a classic `IContextMenu` popup for an already prepared site.
    ///
    /// Returns the invoked command offset (relative to `FIRST_COMMAND`), or
    /// `None` when dismissed. The caller keeps `context_menu` and the site
    /// alive until the call returns.
    #[allow(clippy::too_many_arguments)]
    unsafe fn track_shell_context_menu(
        &mut self,
        menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
        context_menu: &IContextMenu,
        screen_point: POINT,
        menu_owner: HWND,
    ) -> Option<u32> {
        self.active_context_menu2 = context_menu.cast::<IContextMenu2>().ok();
        self.active_context_menu3 = context_menu.cast::<IContextMenu3>().ok();
        // SAFETY: the menu is live and the owner window is valid.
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
        if command == 0 {
            None
        } else {
            Some(command - FIRST_COMMAND)
        }
    }

    /// Legacy `ShowDesktopBackgroundContextMenu`.
    pub(crate) fn show_desktop_background_context_menu(&mut self, screen_point: POINT) {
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
        // SAFETY: the site host window belongs to this thread.
        let Ok(context_menu) =
            (unsafe { desktop_folder.CreateViewObject::<IContextMenu>(shell_owner) })
        else {
            return;
        };
        menu_site.attach(Some(&context_menu));

        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };
        // SAFETY: the popup menu is live.
        if unsafe {
            context_menu.QueryContextMenu(
                menu,
                0,
                FIRST_COMMAND,
                LAST_COMMAND,
                CMF_NORMAL | CMF_SYNCCASCADEMENU,
            )
        }
        .is_err()
        {
            let _ = unsafe { DestroyMenu(menu) };
            self.restore_desktop_window_layer();
            return;
        }

        self.begin_shell_popup_menu_layer();
        let command =
            unsafe { self.track_shell_context_menu(menu, &context_menu, screen_point, menu_owner) };
        self.end_shell_popup_menu_layer();

        if let Some(command_offset) = command {
            let invocation_directory = desktop_shell_invocation_directory();
            let mut directory_storage = ShellInvocationDirectoryStorage::new("");
            let mut invoke = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: 0x0000_4000 | 0x0000_2000 | 0x0000_0002, // UNICODE | PTINVOKE | HWND
                hwnd: self.shell_dialog_owner_hwnd(),
                lpVerb: windows::core::PCSTR(command_offset as usize as *const u8),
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
            crate::crashlog::safe_invoke_command(&context_menu, &invoke);
            self.reload_items();
        }

        let _ = unsafe { DestroyMenu(menu) };
        self.restore_desktop_window_layer();
    }

    /// Legacy `ShowShellContextMenuForPath` (folder background menu).
    pub(crate) fn show_shell_context_menu_for_path(
        &mut self,
        folder_path: &str,
        screen_point: POINT,
    ) {
        let folder_path_wide = wide_z(folder_path);
        let mut pidl: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: the path is NUL-terminated and the PIDL is freed below.
        if unsafe {
            SHParseDisplayName(PCWSTR(folder_path_wide.as_ptr()), None, &mut pidl, 0, None)
        }
        .is_err()
            || pidl.is_null()
        {
            return;
        }
        let mut child: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: the parent folder keeps the child PIDL alive.
        let parent: Result<IShellFolder, _> = unsafe { SHBindToParent(pidl, Some(&mut child)) };
        let Ok(parent_folder) = parent else {
            unsafe { ILFree(Some(pidl.cast_const())) };
            return;
        };
        // SAFETY: the child belongs to the parsed PIDL.
        let folder: Result<IShellFolder, _> = unsafe {
            parent_folder.BindToObject(child, None::<&windows::Win32::System::Com::IBindCtx>)
        };
        if folder.is_err() {
            unsafe { ILFree(Some(pidl.cast_const())) };
            return;
        }
        let folder = folder.unwrap();

        let menu_owner = self.shell_dialog_owner_hwnd();
        let mut menu_site = ShellContextMenuSite::new();
        menu_site.initialize(Some(&folder), menu_owner);
        let shell_owner = if menu_site.host_window().0.is_null() {
            menu_owner
        } else {
            menu_site.host_window()
        };
        // SAFETY: the folder interface is live.
        let context_menu = unsafe { folder.CreateViewObject::<IContextMenu>(shell_owner) };
        let Ok(context_menu) = context_menu else {
            unsafe { ILFree(Some(pidl.cast_const())) };
            return;
        };
        menu_site.attach(Some(&context_menu));

        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            unsafe { ILFree(Some(pidl.cast_const())) };
            return;
        };
        // SAFETY: the popup menu is live.
        if unsafe {
            context_menu.QueryContextMenu(
                menu,
                0,
                FIRST_COMMAND,
                LAST_COMMAND,
                CMF_NORMAL | CMF_EXPLORE | CMF_CANRENAME | CMF_SYNCCASCADEMENU,
            )
        }
        .is_err()
        {
            let _ = unsafe { DestroyMenu(menu) };
            self.restore_desktop_window_layer();
            unsafe { ILFree(Some(pidl.cast_const())) };
            return;
        }

        self.begin_shell_popup_menu_layer();
        let command =
            unsafe { self.track_shell_context_menu(menu, &context_menu, screen_point, menu_owner) };
        self.end_shell_popup_menu_layer();

        if let Some(command_offset) = command {
            let mut directory_storage = ShellInvocationDirectoryStorage::new("");
            let mut invoke = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: 0x0000_4000 | 0x0000_2000 | 0x0000_0002, // UNICODE | PTINVOKE | HWND
                hwnd: self.shell_dialog_owner_hwnd(),
                lpVerb: windows::core::PCSTR(command_offset as usize as *const u8),
                lpVerbW: PCWSTR(command_offset as usize as *const u16),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: screen_point,
                ..Default::default()
            };
            set_shell_invocation_directory(&mut invoke, folder_path, &mut directory_storage);
            crate::crashlog::safe_invoke_command(&context_menu, &invoke);
            self.reload_items();
        }

        let _ = unsafe { DestroyMenu(menu) };
        self.restore_desktop_window_layer();
        unsafe { ILFree(Some(pidl.cast_const())) };
    }

    /// Legacy `ShowShellItemContextMenuForPath`.
    pub(crate) fn show_shell_item_context_menu_for_path(
        &mut self,
        item_path: &str,
        screen_point: POINT,
    ) {
        let item_path_wide = wide_z(item_path);
        let mut pidl: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: the path is NUL-terminated and the PIDL is freed below.
        if unsafe { SHParseDisplayName(PCWSTR(item_path_wide.as_ptr()), None, &mut pidl, 0, None) }
            .is_err()
            || pidl.is_null()
        {
            return;
        }
        let mut child: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: the parent folder keeps the child PIDL alive.
        let parent: Result<IShellFolder, _> = unsafe { SHBindToParent(pidl, Some(&mut child)) };
        let Ok(parent_folder) = parent else {
            unsafe { ILFree(Some(pidl.cast_const())) };
            return;
        };

        let menu_owner = self.shell_dialog_owner_hwnd();
        let mut menu_site = ShellContextMenuSite::new();
        menu_site.initialize(Some(&parent_folder), menu_owner);
        let shell_owner = if menu_site.host_window().0.is_null() {
            menu_owner
        } else {
            menu_site.host_window()
        };
        // SAFETY: the child PIDL is valid and owned by the parsed PIDL.
        let context_menu = unsafe {
            parent_folder.GetUIObjectOf::<IContextMenu>(shell_owner, &[child.cast_const()], None)
        };
        let Ok(context_menu) = context_menu else {
            unsafe { ILFree(Some(pidl.cast_const())) };
            return;
        };
        menu_site.attach(Some(&context_menu));

        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            unsafe { ILFree(Some(pidl.cast_const())) };
            return;
        };
        // SAFETY: the popup menu is live.
        if unsafe {
            context_menu.QueryContextMenu(
                menu,
                0,
                FIRST_COMMAND,
                LAST_COMMAND,
                CMF_NORMAL | CMF_EXPLORE | CMF_CANRENAME | CMF_SYNCCASCADEMENU,
            )
        }
        .is_err()
        {
            let _ = unsafe { DestroyMenu(menu) };
            unsafe { ILFree(Some(pidl.cast_const())) };
            return;
        }

        self.begin_shell_popup_menu_layer();
        let command =
            unsafe { self.track_shell_context_menu(menu, &context_menu, screen_point, menu_owner) };
        self.end_shell_popup_menu_layer();

        if let Some(command_offset) = command {
            let is_delete = self.is_shell_delete_command(&context_menu, command_offset);
            if is_delete {
                let _ = unsafe { DestroyMenu(menu) };
                self.restore_desktop_window_layer();
                unsafe { ILFree(Some(pidl.cast_const())) };
                let steps = vec![ShellFileOperationStep {
                    function: FO_DELETE,
                    sources: vec![item_path.to_owned()],
                    destination: String::new(),
                    flags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0) as u16,
                }];
                self.queue_shell_file_operation(
                    steps,
                    Some(Box::new(|app, _| {
                        app.reload_items();
                    })),
                );
                return;
            }
            let invocation_directory = shell_invocation_directory_for_item(item_path);
            let mut directory_storage = ShellInvocationDirectoryStorage::new("");
            let mut invoke = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: 0x0000_4000 | 0x0000_2000 | 0x0000_0002, // UNICODE | PTINVOKE | HWND
                hwnd: self.shell_dialog_owner_hwnd(),
                lpVerb: windows::core::PCSTR(command_offset as usize as *const u8),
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
            crate::crashlog::safe_invoke_command(&context_menu, &invoke);
            for widget_index in 0..self.widgets.len() {
                if self.widgets[widget_index].widget_type == DesktopWidgetType::FolderMapping {
                    self.refresh_folder_mapping_widget(widget_index);
                }
            }
            self.reload_items();
        }

        let _ = unsafe { DestroyMenu(menu) };
        self.restore_desktop_window_layer();
        unsafe { ILFree(Some(pidl.cast_const())) };
    }

    /// Legacy `ShowNewMenuAndInvoke`.
    pub(crate) fn show_new_menu_and_invoke(&mut self, screen_point: POINT, target_dir: &str) {
        // SAFETY: COM is initialized on the UI thread.
        let created = unsafe {
            CoCreateInstance::<_, IContextMenu>(
                &CLSID_NewMenu,
                None::<&windows::core::IUnknown>,
                CLSCTX_INPROC_SERVER,
            )
        };
        let Ok(context_menu) = created else {
            return;
        };
        let shell_ext: Result<IShellExtInit, _> = context_menu.cast();
        let Ok(shell_ext) = shell_ext else {
            return;
        };

        let target_wide = wide_z(target_dir);
        let mut pidl: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: the path is NUL-terminated and the PIDL is freed below.
        if unsafe { SHParseDisplayName(PCWSTR(target_wide.as_ptr()), None, &mut pidl, 0, None) }
            .is_err()
            || pidl.is_null()
        {
            return;
        }
        // SAFETY: the shell extension owns its initialization.
        let initialized = unsafe {
            shell_ext.Initialize(
                Some(pidl),
                None::<&windows::Win32::System::Com::IDataObject>,
                None,
            )
        };
        unsafe { ILFree(Some(pidl.cast_const())) };
        if initialized.is_err() {
            return;
        }

        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };
        // SAFETY: the popup menu is live.
        if unsafe { context_menu.QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL) }.is_err() {
            let _ = unsafe { DestroyMenu(menu) };
            return;
        }
        let sub_menu = unsafe { GetSubMenu(menu, 0) };
        if sub_menu.0.is_null() {
            let _ = unsafe { DestroyMenu(menu) };
            return;
        }

        let menu_owner = self.shell_dialog_owner_hwnd();
        // 旧版把 New 菜单的 IContextMenu2/3 挂到成员上，WndProc 才能把
        // WM_INITMENUPOPUP 转发给 shell 扩展；子菜单里的
        // 新建文件夹/快捷方式/Office 模板正是这段消息里懒加载出来的。
        self.active_context_menu2 = context_menu.cast::<IContextMenu2>().ok();
        self.active_context_menu3 = context_menu.cast::<IContextMenu3>().ok();
        // SAFETY: plain foreground activation for the popup owner.
        unsafe {
            let _ = SetForegroundWindow(menu_owner);
        }
        self.begin_shell_popup_menu_layer();
        // SAFETY: the submenu belongs to the popup menu above.
        let command = unsafe {
            TrackPopupMenuEx(
                sub_menu,
                (TPM_RETURNCMD | TPM_LEFTALIGN | TPM_LEFTBUTTON).0,
                screen_point.x,
                screen_point.y,
                menu_owner,
                None,
            )
        }
        .0 as u32;
        self.active_context_menu2 = None;
        self.active_context_menu3 = None;
        self.end_shell_popup_menu_layer();

        if command != 0 && command >= 1 {
            let mut directory_storage = ShellInvocationDirectoryStorage::new("");
            let mut invoke = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: 0x0000_4000 | 0x0000_0002, // UNICODE | HWND
                hwnd: self.shell_dialog_owner_hwnd(),
                lpVerb: windows::core::PCSTR((command - 1) as usize as *const u8),
                lpVerbW: PCWSTR((command - 1) as usize as *const u16),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            set_shell_invocation_directory(&mut invoke, target_dir, &mut directory_storage);
            crate::crashlog::safe_invoke_command(&context_menu, &invoke);
        }

        // SAFETY: the temporary submenu rows are removed before destruction.
        unsafe {
            for index in (0..GetMenuItemCount(Some(menu))).rev() {
                if GetSubMenu(menu, index).0.is_null() {
                    let _ = RemoveMenu(menu, index as u32, MF_BYPOSITION);
                }
            }
            let _ = DestroyMenu(menu);
        }
        self.restore_desktop_window_layer();
        // SAFETY: restores focus to the app-owned input proxy (legacy tail).
        unsafe { self.restore_interaction_input_focus() };
    }
}
