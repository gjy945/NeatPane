//! Long-running desktop session: host lifetime, item input and recovery.

use std::cell::RefCell;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use td_core::{GridCell, Point, Rect};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetStockObject, DEFAULT_GUI_FONT, HBRUSH};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, ReleaseCapture, SetCapture, SetFocus, UnregisterHotKey, MOD_ALT, MOD_CONTROL,
    VK_N,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClassNameW, GetCursorPos,
    GetMessageW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsDialogMessageW,
    KillTimer, PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowTextW, ShowWindow, TranslateMessage, WindowFromPoint, HMENU, MSG, SW_SHOW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_HOTKEY, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
    WM_SETFONT, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME,
    WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::collection_popup;
use crate::inline_search::{self, InlineSearch};
use crate::menu::MenuItem;
use crate::tray::{TrayIcon, TRAY_SETTINGS_MESSAGE};
use crate::windows::{WindowsDesktopHost, WindowsRenderBackend};
use crate::{
    CollectionView, DesktopAction, DesktopHost, DesktopSurface, DesktopTarget, DesktopUpdate,
    ItemSlot, ItemVisual, PageGrid, RenderBackend, RenderError, SortKey, SurfaceConfig,
    WidgetVisual,
};

const VK_ESCAPE: usize = 0x1B;

/// Synthetic identity prefix for an overflowing collection's "all" tile.
const COLLECTION_ALL_PREFIX: &str = "collection-all::";

const TICK_TIMER_ID: usize = 1;
const TICK_INTERVAL_MS: u32 = 500;
/// Ask the application for a fresh scene every this many ticks (3 seconds).
const REFRESH_TICKS: u32 = 2;
const SETTINGS_HOTKEY_ID: i32 = 0x4E50;
const MENU_OPEN: usize = 1;
const MENU_REFRESH: usize = 4;
const MENU_SHOW_IN_FOLDER: usize = 5;
const MENU_PROPERTIES: usize = 6;
const MENU_RENAME: usize = 7;
const MENU_DELETE: usize = 11;
const MENU_PASTE: usize = 12;
const MENU_SETTINGS: usize = 13;
const MENU_PAGE_PREV: usize = 14;
const MENU_PAGE_NEXT: usize = 15;
const MENU_SORT_NAME_ASC: usize = 20;
const MENU_SORT_TYPE_ASC: usize = 21;
const MENU_SORT_NAME_DESC: usize = 24;
const MENU_SORT_TYPE_DESC: usize = 25;
const MENU_MORE: usize = 30;
const MENU_SPACING_INC: usize = 31;
const MENU_SPACING_DEC: usize = 32;
const MENU_FONT_SMALL: usize = 33;
const MENU_FONT_MEDIUM: usize = 34;
const MENU_FONT_LARGE: usize = 35;
const MENU_WEIGHT_BOLD: usize = 36;
const MENU_WEIGHT_MEDIUM: usize = 37;
const MENU_WEIGHT_LIGHT: usize = 38;
const MENU_MORE_APPEARANCE: usize = 39;
const MENU_GRID_ADJUST: usize = 40;
const MENU_NEW_SHELL: usize = 41;
const MENU_ADD_PAGE: usize = 42;
const MENU_CUT: usize = 43;
const MENU_COPY: usize = 44;
const MENU_COPY_PATH: usize = 45;
const MENU_RUN_ADMIN: usize = 46;
const MENU_WIDGET_BASE: usize = 100;
const MENU_GOTO_BASE: usize = 200;
const MENU_SPACING_BASE: usize = 300;

/// Label sizes offered by 显示设置 > 标题字号, matching the legacy values.
const FONT_SMALL: f32 = 10.5;
const FONT_MEDIUM: f32 = 12.5;
const FONT_LARGE: f32 = 13.5;
const DIALOG_OK: usize = 1;
const DIALOG_CANCEL: usize = 2;
const ES_AUTOHSCROLL: u32 = 0x0080;
const BS_DEFPUSHBUTTON: u32 = 0x0000_0001;
/// `EM_SETSEL` from the edit control message set.
const EM_SETSEL: u32 = 0x00B1;

struct RenameDialogState {
    edit: HWND,
    result: Option<String>,
}

thread_local! {
    static RENAME_DIALOG: RefCell<Option<RenameDialogState>> = const { RefCell::new(None) };
}

/// Enables Per-Monitor V2 DPI awareness once per process.
///
/// A manifest may already have set the awareness, in which case the call
/// fails with "access denied"; that is fine, so failures are ignored.
fn ensure_dpi_awareness() {
    static DPI: OnceLock<()> = OnceLock::new();
    DPI.get_or_init(|| {
        // SAFETY: the process-wide DPI context is set before any NeatPane
        // window exists; the return value is deliberately ignored.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    });
}

/// Reads the current text of a window, trimmed to a reasonable file name.
fn window_text(hwnd: HWND) -> Option<String> {
    let mut buffer = vec![0u16; 512];
    // SAFETY: `buffer` is a valid mutable slice for the call.
    let length = unsafe { GetWindowTextW(hwnd, &mut buffer) }.max(0) as usize;
    (length > 0).then(|| String::from_utf16_lossy(&buffer[..length]))
}

unsafe extern "system" fn rename_dialog_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND => {
            let command = wparam.0 & 0xFFFF;
            if command == DIALOG_OK {
                let text = RENAME_DIALOG.with(|state| {
                    state
                        .borrow()
                        .as_ref()
                        .and_then(|state| window_text(state.edit))
                });
                RENAME_DIALOG.with(|state| {
                    if let Some(state) = state.borrow_mut().as_mut() {
                        state.result = text;
                    }
                });
                // SAFETY: destroys this dialog; `WM_DESTROY` ends the loop.
                let _ = unsafe { DestroyWindow(hwnd) };
                LRESULT(0)
            } else if command == DIALOG_CANCEL {
                // SAFETY: destroys this dialog; `WM_DESTROY` ends the loop.
                let _ = unsafe { DestroyWindow(hwnd) };
                LRESULT(0)
            } else {
                // SAFETY: forwards unhandled messages to the default procedure.
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_CLOSE => {
            // SAFETY: destroys this dialog; `WM_DESTROY` ends the loop.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends only the nested rename message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: forwards unhandled messages to the default procedure.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Shows a small modal rename box and returns the accepted name.
///
/// Runs a nested message loop on the calling (STA) thread and consumes the
/// `WM_QUIT` posted by the dialog's `WM_DESTROY`, so the desktop loop is not
/// affected.
fn prompt_text(parent: HWND, title_text: &str, initial: &str) -> Option<String> {
    // SAFETY: every window is created and destroyed on this thread; the class
    // and the wide strings outlive the calls that use them.
    unsafe {
        let scale = GetDpiForWindow(parent).max(96) as f32 / 96.0;
        let px = |value: i32| (value as f32 * scale).round() as i32;
        let width = px(420);
        let height = px(150);

        let mut parent_rect = RECT::default();
        let (left, top) = if GetWindowRect(parent, &mut parent_rect).is_ok() {
            (
                parent_rect.left + (parent_rect.right - parent_rect.left - width) / 2,
                parent_rect.top + (parent_rect.bottom - parent_rect.top - height) / 2,
            )
        } else {
            (px(320), px(320))
        };

        let instance = GetModuleHandleW(None).ok()?;
        let class_name = w!("NeatPaneRenameDialog");
        let class = WNDCLASSW {
            lpfnWndProc: Some(rename_dialog_proc),
            hInstance: instance.into(),
            hbrBackground: HBRUSH(6usize as *mut core::ffi::c_void),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&class);

        let title: Vec<u16> = format!("{title_text}\0").encode_utf16().collect();
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class_name,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            left,
            top,
            width,
            height,
            Some(parent),
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;

        let empty: Vec<u16> = "\0".encode_utf16().collect();
        let edit = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            PCWSTR(empty.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL),
            px(16),
            px(16),
            width - px(32),
            px(30),
            Some(hwnd),
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        let ok = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            w!("确定"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON),
            width - px(16) - px(90) * 2 - px(8),
            height - px(46),
            px(90),
            px(30),
            Some(hwnd),
            Some(HMENU(DIALOG_OK as *mut core::ffi::c_void)),
            Some(instance.into()),
            None,
        )
        .ok()?;
        let cancel = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            w!("取消"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            width - px(16) - px(90),
            height - px(46),
            px(90),
            px(30),
            Some(hwnd),
            Some(HMENU(DIALOG_CANCEL as *mut core::ffi::c_void)),
            Some(instance.into()),
            None,
        )
        .ok()?;

        let font = GetStockObject(DEFAULT_GUI_FONT);
        for control in [edit, ok, cancel] {
            SendMessageW(
                control,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }

        let initial: Vec<u16> = initial.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = SetWindowTextW(edit, PCWSTR(initial.as_ptr()));
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let _ = SetFocus(Some(edit));

        RENAME_DIALOG.with(|state| {
            *state.borrow_mut() = Some(RenameDialogState { edit, result: None });
        });
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);

        let mut message = MSG::default();
        loop {
            let status = GetMessageW(&mut message, None, 0, 0);
            if status.0 <= 0 {
                break;
            }
            if IsDialogMessageW(hwnd, &message).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        RENAME_DIALOG.with(|state| state.borrow_mut().take().and_then(|state| state.result))
    }
}

/// Shows the legacy rename box.
fn prompt_rename(parent: HWND, initial: &str) -> Option<String> {
    prompt_text(parent, "重命名 / Rename", initial)
}

/// Keeps the thread in a single-threaded COM apartment while the session lives.
struct ComGuard;

impl ComGuard {
    fn new() -> Result<Self, RenderError> {
        // SAFETY: COM is initialized exactly once on this thread and balanced
        // by `Drop`.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result.is_err() {
            return Err(RenderError::Platform(format!(
                "CoInitializeEx failed: {result:?}"
            )));
        }
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` in `new`.
        unsafe { CoUninitialize() };
    }
}

struct MonitorSurface {
    target: DesktopTarget,
    surface: Box<dyn DesktopSurface>,
}

struct DragState {
    hwnd: HWND,
    id: String,
    start: Point,
    original_bounds: Rect,
    original_slot: Option<ItemSlot>,
    active: bool,
}

type ActionHandler = RefCell<Box<dyn FnMut(DesktopAction) -> Option<DesktopUpdate>>>;

/// Owns the desktop host, one surface per monitor, the item scene and input.
pub struct DesktopSession {
    host: WindowsDesktopHost,
    backend: Option<WindowsRenderBackend>,
    surfaces: Vec<MonitorSurface>,
    items: Vec<ItemVisual>,
    widgets: Vec<WidgetVisual>,
    grids: Vec<PageGrid>,
    collections: Vec<CollectionView>,
    search_edit: Option<InlineSearch>,
    files_search: String,
    hovered: Option<String>,
    selected: Option<String>,
    dock_base: std::collections::HashMap<String, Rect>,
    hidden: bool,
    widget_menu: Vec<(String, String)>,
    page: usize,
    page_count: usize,
    drag: Option<DragState>,
    action_handler: Option<ActionHandler>,
    ticks: u32,
    tray: Option<TrayIcon>,
    hide_icons: bool,
    _com: ComGuard,
}

impl DesktopSession {
    /// Attaches to the desktop and creates one surface per monitor.
    pub fn new() -> Result<Self, RenderError> {
        ensure_dpi_awareness();
        let com = ComGuard::new()?;
        let mut session = Self {
            host: WindowsDesktopHost::new(),
            backend: None,
            surfaces: Vec::new(),
            items: Vec::new(),
            widgets: Vec::new(),
            grids: Vec::new(),
            collections: Vec::new(),
            search_edit: None,
            files_search: String::new(),
            hovered: None,
            selected: None,
            dock_base: std::collections::HashMap::new(),
            hidden: false,
            widget_menu: Vec::new(),
            page: 0,
            page_count: 1,
            drag: None,
            action_handler: None,
            ticks: 0,
            tray: TrayIcon::create(),
            hide_icons: false,
            _com: com,
        };
        session.attach()?;
        Ok(session)
    }

    /// (Re)attaches to `Progman`/`WorkerW` and rebuilds every surface.
    pub fn attach(&mut self) -> Result<(), RenderError> {
        self.close_search_edit();
        self.surfaces.clear();
        self.backend = None;

        if !self.host.is_attached() || !self.host.is_host_alive() {
            self.host.attach()?;
        }

        let mut backend = WindowsRenderBackend::from_desktop(&self.host)?;
        let targets = self.host.targets().to_vec();
        let mut surfaces = Vec::with_capacity(targets.len());
        for target in targets {
            let surface = backend.create_surface(&SurfaceConfig::for_target(target.clone()))?;
            surfaces.push(MonitorSurface { target, surface });
        }

        self.backend = Some(backend);
        self.surfaces = surfaces;
        self.apply_items();

        if self.hide_icons {
            let _ = crate::windows::set_explorer_icons_visible(false);
        }
        Ok(())
    }

    /// Supplies the legacy widget packages offered in the context menu.
    pub fn set_widget_menu(&mut self, widgets: Vec<(String, String)>) {
        self.widget_menu = widgets;
    }

    /// Replaces the item scene and forwards each monitor its visible subset.
    pub fn set_items(&mut self, items: Vec<ItemVisual>) {
        self.dock_base.retain(|id, _| {
            items
                .iter()
                .any(|item| item.dock && item.id.as_str() == id.as_str())
        });
        for item in &items {
            if item.dock {
                self.dock_base.insert(item.id.clone(), item.bounds);
            }
        }
        self.items = items;
        self.apply_dock_magnification();
        self.apply_items();
    }

    /// Replaces the widget cards and forwards each monitor its subset.
    pub fn set_widgets(&mut self, widgets: Vec<WidgetVisual>) {
        self.widgets = widgets;
        self.apply_items();
    }

    /// Replaces the grid pages used for drop targeting.
    pub fn set_grids(&mut self, grids: Vec<PageGrid>) {
        self.grids = grids;
    }

    /// Replaces the overflowing collections opened by their "all" tiles.
    pub fn set_collections(&mut self, collections: Vec<CollectionView>) {
        self.collections = collections;
    }

    /// Registers the callback for item actions such as opening or moving.
    ///
    /// The handler may return a replacement scene, which the session applies
    /// before the next frame. This is how a periodic [`DesktopAction::Refresh`]
    /// turns into a live desktop.
    pub fn set_action_handler(
        &mut self,
        handler: impl FnMut(DesktopAction) -> Option<DesktopUpdate> + 'static,
    ) {
        self.action_handler = Some(RefCell::new(Box::new(handler)));
    }

    /// Returns the monitors covered by the current surfaces.
    #[must_use]
    pub fn targets(&self) -> Vec<DesktopTarget> {
        self.surfaces
            .iter()
            .map(|entry| entry.target.clone())
            .collect()
    }

    /// Hides Explorer's icon layer so NeatPane owns the desktop items.
    ///
    /// The layer is restored by `show_explorer_icons`, by `Drop`, and by the
    /// `--restore-icons` command after a forced termination.
    pub fn take_over_icons(&mut self) -> Result<(), RenderError> {
        crate::windows::set_explorer_icons_visible(false)?;
        self.hide_icons = true;
        Ok(())
    }

    /// Restores Explorer's icon layer.
    pub fn show_explorer_icons(&mut self) -> Result<(), RenderError> {
        crate::windows::set_explorer_icons_visible(true)?;
        self.hide_icons = false;
        Ok(())
    }

    /// Presents one frame on every monitor, rebuilding after device loss.
    pub fn present(&mut self) -> Result<(), RenderError> {
        let mut device_lost = false;
        for entry in &mut self.surfaces {
            match entry.surface.present() {
                Ok(()) => {}
                Err(RenderError::DeviceLost) => {
                    device_lost = true;
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        if device_lost {
            self.attach()?;
        }
        Ok(())
    }

    /// One recovery tick: re-attach after Explorer restarts, follow topology
    /// changes, otherwise present.
    pub fn tick(&mut self) -> Result<(), RenderError> {
        if !self.host.is_attached() || !self.host.is_host_alive() {
            self.attach()?;
            return Ok(());
        }
        if self.host.refresh().is_ok() && !self.topology_matches() {
            self.attach()?;
            return Ok(());
        }
        self.ticks = self.ticks.wrapping_add(1);
        let dropped = crate::surface::take_dropped_files();
        if !dropped.is_empty() {
            let update = self.emit(DesktopAction::ImportFiles { paths: dropped });
            if let Some(update) = update {
                self.apply_update(update);
            }
        }
        if self.drag.is_none() && self.ticks % REFRESH_TICKS == 0 {
            let update = self.emit(DesktopAction::Refresh {
                targets: self.targets(),
            });
            if let Some(update) = update {
                self.apply_update(update);
            }
        }
        self.update_hover();
        self.present()
    }

    /// Replaces the scene with a handler-produced update, keeping selection
    /// only while the selected item still exists.
    fn apply_update(&mut self, update: DesktopUpdate) {
        self.items = update.items;
        self.widgets = update.widgets;
        self.grids = update.grids;
        self.collections = update.collections;
        self.files_search = update.search_text;
        if update.page as usize != self.page {
            self.close_search_edit();
        }
        self.page = update.page as usize;
        self.page_count = (update.page_count as usize).max(1);
        if self
            .selected
            .as_deref()
            .is_some_and(|id| !self.items.iter().any(|item| item.id == id))
        {
            self.selected = None;
        }
        self.hovered = None;
        self.apply_items();
    }

    fn topology_matches(&mut self) -> bool {
        let targets = self.host.targets();
        if targets.len() != self.surfaces.len() {
            return false;
        }
        self.surfaces.iter().zip(targets).all(|(entry, target)| {
            entry.target.monitor_id == target.monitor_id
                && entry.target.bounds == target.bounds
                && entry.target.dpi == target.dpi
                && entry.target.native_handle == target.native_handle
        })
    }

    /// Runs the desktop message loop until `WM_QUIT`.
    pub fn run(&mut self) -> Result<(), RenderError> {
        self.run_until(None)
    }

    /// Runs the desktop message loop for a bounded time.
    ///
    /// Used by smoke tests and demos so the process exits through `Drop` and
    /// restores Explorer's icon layer.
    pub fn run_for(&mut self, duration: Duration) -> Result<(), RenderError> {
        self.run_until(Some(Instant::now() + duration))
    }

    fn run_until(&mut self, deadline: Option<Instant>) -> Result<(), RenderError> {
        self.present()?;

        // SAFETY: the timer is owned by this thread and killed below.
        let timer = unsafe { SetTimer(None, TICK_TIMER_ID, TICK_INTERVAL_MS, None) };
        if timer == 0 {
            return Err(RenderError::Platform("SetTimer failed".into()));
        }

        // SAFETY: global hotkey registration is best effort; a conflict leaves
        // the tray and menu paths available.
        let hotkey = unsafe {
            RegisterHotKey(
                None,
                SETTINGS_HOTKEY_ID,
                MOD_CONTROL | MOD_ALT,
                u32::from(VK_N.0),
            )
        };
        if hotkey.is_err() {
            eprintln!("neatpane: Ctrl+Alt+N is already registered; use the tray menu");
        }

        let mut message = MSG::default();
        let mut result = Ok(());
        loop {
            // SAFETY: `message` is a live MSG and the loop runs on the thread
            // that owns every surface.
            let status = unsafe { GetMessageW(&mut message, None, 0, 0) };
            if status.0 == -1 {
                result = Err(RenderError::Platform("GetMessageW failed".into()));
                break;
            }
            if status.0 == 0 {
                break;
            }
            // SAFETY: standard message dispatch for the current thread.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            let tray_settings = self.tray.as_ref().is_some_and(|tray| {
                message.hwnd == tray.hwnd() && message.message == TRAY_SETTINGS_MESSAGE
            });
            if message.message == WM_HOTKEY && message.wParam.0 == SETTINGS_HOTKEY_ID as usize {
                let _ = self.emit(DesktopAction::OpenSettings);
            } else if tray_settings {
                let _ = self.emit(DesktopAction::OpenSettings);
            // Thread timers ignore the requested id and generate their own, so
            // the value returned by `SetTimer` is the one to match and kill.
            } else if message.message == WM_TIMER && message.wParam.0 == timer {
                if let Err(error) = self.tick() {
                    result = Err(error);
                    break;
                }
            } else if message.message == inline_search::CHANGED_MESSAGE {
                self.sync_inline_search();
            } else if message.message == WM_KEYDOWN
                && self
                    .search_edit
                    .as_ref()
                    .is_some_and(|search| message.hwnd == search.edit)
                && (message.wParam.0 & 0xFFFF) == VK_ESCAPE
            {
                self.close_search_edit();
            } else {
                self.handle_input(&message);
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                break;
            }
        }

        if hotkey.is_ok() {
            // SAFETY: balances the successful `RegisterHotKey`.
            let _ = unsafe { UnregisterHotKey(None, SETTINGS_HOTKEY_ID) };
        }
        // SAFETY: balances `SetTimer` above.
        let _ = unsafe { KillTimer(None, timer) };
        result
    }

    /// Number of monitors currently covered by a surface.
    #[must_use]
    pub fn monitor_count(&self) -> usize {
        self.surfaces.len()
    }

    fn apply_items(&mut self) {
        if self.hidden {
            for entry in &mut self.surfaces {
                entry.surface.set_items(Vec::new());
                entry.surface.set_widgets(Vec::new());
            }
            return;
        }
        for index in 0..self.surfaces.len() {
            let bounds = self.surfaces[index].target.bounds;
            let visible: Vec<ItemVisual> = self
                .items
                .iter()
                .filter(|item| bounds.intersect(&item.bounds).is_some())
                .map(|item| {
                    let mut item = item.clone();
                    item.selected = self.selected.as_deref() == Some(item.id.as_str())
                        || self.hovered.as_deref() == Some(item.id.as_str());
                    item
                })
                .collect();
            let visible_widgets: Vec<WidgetVisual> = self
                .widgets
                .iter()
                .filter(|widget| bounds.intersect(&widget.bounds).is_some())
                .cloned()
                .collect();
            self.surfaces[index].surface.set_items(visible);
            self.surfaces[index].surface.set_widgets(visible_widgets);
        }
    }

    /// Highlights the item under the system cursor.
    fn update_hover(&mut self) {
        let mut point = POINT::default();
        // SAFETY: `point` is a valid POINT for the call.
        let hovered = if unsafe { GetCursorPos(&mut point) }.is_ok() {
            let point = Point::new(point.x, point.y);
            self.item_at(point).map(|item| item.id.clone())
        } else {
            None
        };

        if hovered != self.hovered {
            self.hovered = hovered;
            self.apply_dock_magnification();
            self.apply_items();
        }
    }

    /// Grows the hovered dock entry, mirroring the legacy dock behaviour.
    fn apply_dock_magnification(&mut self) {
        if self.dock_base.is_empty() {
            return;
        }
        let hovered = self.hovered.clone();
        for item in &mut self.items {
            if !item.dock {
                continue;
            }
            let Some(base) = self.dock_base.get(&item.id).copied() else {
                continue;
            };
            item.bounds = if hovered.as_deref() == Some(item.id.as_str()) {
                let width = (base.width() as f32 * 1.18).round() as i32;
                let height = (base.height() as f32 * 1.18).round() as i32;
                Rect::new(
                    base.left - (width - base.width() as i32) / 2,
                    base.bottom - height,
                    base.left + (width + base.width() as i32) / 2,
                    base.bottom,
                )
            } else {
                base
            };
        }
    }

    fn surface_hwnd(&self, hwnd: HWND) -> Option<HWND> {
        let handle = hwnd.0 as usize;
        self.surfaces
            .iter()
            .any(|entry| entry.surface.native_handle() == handle)
            .then_some(hwnd)
    }

    fn item_at(&self, point: Point) -> Option<&ItemVisual> {
        if self.hidden {
            return None;
        }
        self.items.iter().find(|item| item.bounds.contains(point))
    }

    fn handle_input(&mut self, message: &MSG) {
        let Some(hwnd) = self.surface_hwnd(message.hwnd) else {
            return;
        };

        let mut screen = POINT {
            x: signed_loword(message.lParam.0),
            y: signed_highword(message.lParam.0),
        };
        // SAFETY: `hwnd` is a live surface window and `screen` is valid.
        if !unsafe { ClientToScreen(hwnd, &mut screen) }.as_bool() {
            return;
        }
        let point = Point::new(screen.x, screen.y);

        let update = match message.message {
            WM_LBUTTONDOWN => {
                self.begin_drag(hwnd, point);
                None
            }
            WM_LBUTTONDBLCLK => {
                if let Some(id) = self.item_at(point).map(|item| item.id.clone()) {
                    self.open_any(hwnd, id)
                } else {
                    self.hidden = !self.hidden;
                    if self.hidden {
                        self.close_search_edit();
                    }
                    self.apply_items();
                    None
                }
            }
            WM_MOUSEMOVE => {
                let update = self.drag_to(point);
                if self.drag.is_none() {
                    self.update_hover();
                }
                update
            }
            WM_LBUTTONUP => self
                .finish_drag(point)
                .or_else(|| self.file_panel_click(hwnd, point)),
            WM_RBUTTONUP => self.show_context_menu(hwnd, screen),
            WM_MOUSEWHEEL => {
                let delta = ((message.wParam.0 >> 16) & 0xFFFF) as u16 as i16;
                let step = if delta < 0 { 1 } else { -1 };
                let mut cursor = POINT::default();
                // SAFETY: `cursor` is a valid POINT for the call.
                let got_cursor = unsafe { GetCursorPos(&mut cursor) }.is_ok();
                let cursor_point = Point::new(cursor.x, cursor.y);
                let over_dock =
                    got_cursor && self.item_at(cursor_point).is_some_and(|item| item.dock);
                let over_files = self.widgets.iter().any(|widget| {
                    widget.id == "files-panel" && widget.bounds.contains(cursor_point)
                });
                if over_dock {
                    self.emit(DesktopAction::DockScroll { delta: step })
                } else if over_files {
                    self.emit(DesktopAction::ScrollFiles { delta: step })
                } else {
                    self.emit(DesktopAction::SwitchPage { delta: step })
                }
            }
            _ => None,
        };
        if let Some(update) = update {
            self.apply_update(update);
        }
        // Mouse movement updates item bounds; present right away instead of
        // waiting for the half-second recovery tick.
        if message.message == WM_MOUSEMOVE {
            let _ = self.present();
        }
    }

    fn begin_drag(&mut self, hwnd: HWND, point: Point) {
        let Some((id, bounds, slot)) = self
            .item_at(point)
            .map(|item| (item.id.clone(), item.bounds, item.slot.clone()))
        else {
            self.select(None);
            self.drag = None;
            return;
        };

        self.select(Some(id.clone()));
        self.drag = Some(DragState {
            hwnd,
            id,
            start: point,
            original_bounds: bounds,
            original_slot: slot,
            active: false,
        });
    }

    fn drag_to(&mut self, point: Point) -> Option<DesktopUpdate> {
        let drag = self.drag.as_mut()?;
        if drag.id.starts_with("dock::") || drag.id.starts_with(COLLECTION_ALL_PREFIX) {
            return None;
        }

        if !drag.active {
            let dx = point.x - drag.start.x;
            let dy = point.y - drag.start.y;
            if dx * dx + dy * dy < 16 {
                return None;
            }
            drag.active = true;
            // SAFETY: the surface window is live while it owns the mouse.
            let _ = unsafe { SetCapture(drag.hwnd) };
        }

        // Once the pointer is over another application the gesture becomes a
        // shell drag so the item can be dropped in Explorer.
        if over_foreign_window(point) {
            let drag = self.drag.take()?;
            // SAFETY: balances `SetCapture` above.
            let _ = unsafe { ReleaseCapture() };
            if let Some(item) = self.items.iter_mut().find(|item| item.id == drag.id) {
                item.bounds = drag.original_bounds;
                item.slot = drag.original_slot;
            }
            self.apply_items();
            return self.emit(DesktopAction::ShellDrag { id: drag.id });
        }

        let id = drag.id.clone();
        let dx = point.x - drag.start.x;
        let dy = point.y - drag.start.y;
        let original = drag.original_bounds;
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            item.bounds = Rect::new(
                original.left + dx,
                original.top + dy,
                original.right + dx,
                original.bottom + dy,
            );
        }
        self.apply_items();
        None
    }

    fn finish_drag(&mut self, point: Point) -> Option<DesktopUpdate> {
        let drag = self.drag.take()?;
        if !drag.active {
            if drag.id.starts_with(COLLECTION_ALL_PREFIX) {
                return self.open_any(drag.hwnd, drag.id);
            }
            if drag.id.starts_with("dock::") {
                return self.emit(DesktopAction::Open { id: drag.id });
            }
            return None;
        }

        // SAFETY: balances `SetCapture` in `drag_to`.
        let _ = unsafe { ReleaseCapture() };

        let Some((grid, cell)) = drop_target(&self.grids, &self.items, &drag.id, point) else {
            if let Some(item) = self.items.iter_mut().find(|item| item.id == drag.id) {
                item.bounds = drag.original_bounds;
                item.slot = drag.original_slot;
            }
            self.apply_items();
            return None;
        };

        if let Some(item) = self.items.iter_mut().find(|item| item.id == drag.id) {
            if let Some(bounds) = grid.metrics.cell_rect(grid.area, cell) {
                item.bounds = bounds;
                item.slot = Some(ItemSlot {
                    page_id: grid.page_id.clone(),
                    cell,
                });
            }
        }
        self.apply_items();
        self.emit(DesktopAction::MoveItem {
            id: drag.id,
            monitor_id: grid.monitor_id,
            cell,
        })
    }

    fn select(&mut self, id: Option<String>) {
        if self.selected != id {
            self.selected = id;
            self.apply_items();
        }
    }

    /// Handles clicks on the 桌面文件 card's search box and category tabs.
    fn file_panel_click(&mut self, hwnd: HWND, point: Point) -> Option<DesktopUpdate> {
        let widget = self
            .widgets
            .iter()
            .find(|widget| widget.id == "files-panel")?;
        if point.x < widget.bounds.left
            || point.y < widget.bounds.top
            || point.x >= widget.bounds.right
            || point.y >= widget.bounds.bottom
        {
            return None;
        }
        let scale = self
            .surfaces
            .iter()
            .find(|entry| {
                entry.target.bounds.left <= point.x
                    && point.x < entry.target.bounds.right
                    && entry.target.bounds.top <= point.y
                    && point.y < entry.target.bounds.bottom
            })
            .map(|entry| entry.target.dpi.x.max(96) as f32 / 96.0)
            .unwrap_or(1.0);
        let local_x = (point.x - widget.bounds.left) as f32 / scale;
        let local_y = (point.y - widget.bounds.top) as f32 / scale;

        if (44.0..66.0).contains(&local_y) {
            let mut left = 12.0;
            for (index, label) in ["全部", "文档", "图片", "视频", "文件夹", "其他"]
                .iter()
                .enumerate()
            {
                let width = label.chars().count() as f32 * 13.0 + 18.0;
                if (left..left + width).contains(&local_x) {
                    return self.emit(DesktopAction::SetFileTab { tab: index as u32 });
                }
                left += width;
            }
            return None;
        }
        if (6.0..36.0).contains(&local_y) {
            if let Some(search) = self.search_edit.as_ref() {
                search.focus();
                return None;
            }
            let rect = RECT {
                left: widget.bounds.left + (10.0 * scale) as i32,
                top: widget.bounds.top + (6.0 * scale) as i32,
                right: widget.bounds.right - (10.0 * scale) as i32,
                bottom: widget.bounds.top + (36.0 * scale) as i32,
            };
            let initial = self.files_search.clone();
            self.search_edit = inline_search::open(hwnd, rect, scale, &initial);
            return None;
        }
        None
    }

    /// Pushes the inline search text into the controller as the user types.
    fn sync_inline_search(&mut self) {
        let Some(search) = self.search_edit.as_ref() else {
            return;
        };
        let text = search.text();
        if text == self.files_search {
            return;
        }
        self.files_search.clone_from(&text);
        if let Some(update) = self.emit(DesktopAction::SetFileSearch { text }) {
            self.apply_update(update);
        }
    }

    fn close_search_edit(&mut self) {
        if let Some(search) = self.search_edit.take() {
            inline_search::close(search);
        }
    }

    fn open(&self, id: String) -> Option<DesktopUpdate> {
        self.emit(DesktopAction::Open { id })
    }

    /// Opens an item, showing the full collection list for an "all" tile.
    fn open_any(&mut self, hwnd: HWND, id: String) -> Option<DesktopUpdate> {
        if !id.starts_with(COLLECTION_ALL_PREFIX) {
            return self.open(id);
        }
        let collection = self
            .collections
            .iter()
            .find(|collection| collection.id == id)?;
        let title = collection.title.clone();
        let entries = collection.entries.clone();
        let chosen = collection_popup::show_collection(hwnd, &title, entries)?;
        self.open(chosen)
    }

    fn emit(&self, action: DesktopAction) -> Option<DesktopUpdate> {
        // A shell drag pumps messages, so a timer tick can re-enter while the
        // handler is already borrowed; skip those nested actions.
        let handler = self.action_handler.as_ref()?;
        let mut handler = handler.try_borrow_mut().ok()?;
        handler(action)
    }

    fn show_context_menu(&mut self, hwnd: HWND, point: POINT) -> Option<DesktopUpdate> {
        let hit = self
            .item_at(Point::new(point.x, point.y))
            .map(|item| item.id.clone())
            .filter(|id| !id.starts_with("dock::"));
        let virtual_item = hit
            .as_deref()
            .is_some_and(|id| id.starts_with('{') || id.starts_with(COLLECTION_ALL_PREFIX));

        let owner = hwnd.0 as isize;
        let style = td_core::DesktopStyle::load();

        let mut items = Vec::new();
        if hit.is_some() {
            items.push(
                MenuItem::new("重命名", Some('\u{E8AC}'), MENU_RENAME)
                    .quick()
                    .enabled(!virtual_item),
            );
            items.push(
                MenuItem::new("剪切", Some('\u{E8C6}'), MENU_CUT)
                    .quick()
                    .enabled(!virtual_item),
            );
            items.push(
                MenuItem::new("复制", Some('\u{E8C8}'), MENU_COPY)
                    .quick()
                    .enabled(!virtual_item),
            );
            items.push(
                MenuItem::new("删除", Some('\u{E74D}'), MENU_DELETE)
                    .quick()
                    .enabled(!virtual_item),
            );
            items.push(MenuItem::separator());
            items.push(MenuItem::new("打开", Some('\u{E8E5}'), MENU_OPEN));
            items.push(
                MenuItem::new("复制路径", Some('\u{E8C8}'), MENU_COPY_PATH).enabled(!virtual_item),
            );
            items.push(
                MenuItem::new("打开文件所在位置", Some('\u{E838}'), MENU_SHOW_IN_FOLDER)
                    .enabled(!virtual_item),
            );
            items.push(MenuItem::separator());
            items.push(
                MenuItem::new("以管理员身份运行", Some('\u{E7EF}'), MENU_RUN_ADMIN)
                    .enabled(!virtual_item),
            );
            items.push(
                MenuItem::new("属性", Some('\u{E946}'), MENU_PROPERTIES).enabled(!virtual_item),
            );
            items.push(MenuItem::separator());
            items.push(MenuItem::new("展开更多选项", Some('\u{E712}'), MENU_MORE));
        } else {
            let pasteable =
                // SAFETY: the clipboard query takes only a format id.
                unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32) }.is_ok();
            items.push(
                MenuItem::new("粘贴", Some('\u{E77F}'), MENU_PASTE)
                    .quick()
                    .enabled(pasteable),
            );
            items.push(MenuItem::new("新建", Some('\u{E710}'), MENU_NEW_SHELL).quick());
            items.push(MenuItem::new("刷新", Some('\u{E72C}'), MENU_REFRESH).quick());
            items.push(MenuItem::separator());
            items.push(MenuItem::new("展开更多选项", Some('\u{E712}'), MENU_MORE));
            items.push(MenuItem::separator());

            let name_menu = vec![
                MenuItem::new("正序", Some('\u{E74A}'), MENU_SORT_NAME_ASC),
                MenuItem::new("反序", Some('\u{E74B}'), MENU_SORT_NAME_DESC),
            ];
            let type_menu = vec![
                MenuItem::new("正序", Some('\u{E74A}'), MENU_SORT_TYPE_ASC),
                MenuItem::new("反序", Some('\u{E74B}'), MENU_SORT_TYPE_DESC),
            ];
            items.push(MenuItem::submenu(
                "排序方式",
                Some('\u{E8CB}'),
                vec![
                    MenuItem::submenu("名称", None, name_menu),
                    MenuItem::submenu("类型", None, type_menu),
                ],
            ));

            let (columns, rows) = self
                .grids
                .first()
                .map(|grid| (grid.metrics.columns, grid.metrics.rows))
                .unwrap_or((0, 0));
            let mut display = vec![MenuItem::new(
                format!("行列调整（{columns}列 × {rows}行）"),
                Some('\u{E80A}'),
                MENU_GRID_ADJUST,
            )
            .enabled(false)];
            let mut spacing = Vec::new();
            for percent in [50u32, 70, 80, 90, 100, 110, 120, 130, 150, 200] {
                spacing.push(
                    MenuItem::new(
                        format!("{percent}%"),
                        None,
                        MENU_SPACING_BASE + percent as usize,
                    )
                    .checked(style.icon_spacing == percent),
                );
            }
            spacing.push(MenuItem::separator());
            spacing.push(MenuItem::new(
                "增加间距 (+10%)",
                Some('\u{E710}'),
                MENU_SPACING_INC,
            ));
            spacing.push(MenuItem::new(
                "减少间距 (-10%)",
                Some('\u{E738}'),
                MENU_SPACING_DEC,
            ));
            display.push(MenuItem::submenu(
                format!("图标间距：{}%", style.icon_spacing),
                Some('\u{E80A}'),
                spacing,
            ));
            display.push(MenuItem::submenu(
                format!("标题字号：{}pt", font_points(style.font_size)),
                Some('\u{E8D2}'),
                vec![
                    MenuItem::new("小 (12pt)", None, MENU_FONT_SMALL)
                        .checked((style.font_size - FONT_SMALL).abs() < 0.01),
                    MenuItem::new("中 (15pt)", None, MENU_FONT_MEDIUM)
                        .checked((style.font_size - FONT_MEDIUM).abs() < 0.01),
                    MenuItem::new("大 (16pt)", None, MENU_FONT_LARGE)
                        .checked((style.font_size - FONT_LARGE).abs() < 0.01),
                ],
            ));
            display.push(MenuItem::submenu(
                match style.font_weight {
                    700 => "标题粗细：粗",
                    400 => "标题粗细：细",
                    _ => "标题粗细：中",
                },
                Some('\u{E8D2}'),
                vec![
                    MenuItem::new("粗", None, MENU_WEIGHT_BOLD).checked(style.font_weight == 700),
                    MenuItem::new("中", None, MENU_WEIGHT_MEDIUM).checked(style.font_weight == 600),
                    MenuItem::new("细", None, MENU_WEIGHT_LIGHT).checked(style.font_weight == 400),
                ],
            ));
            display.push(MenuItem::separator());
            display.push(MenuItem::new(
                "更多外观选项",
                Some('\u{E713}'),
                MENU_MORE_APPEARANCE,
            ));
            items.push(MenuItem::submenu("显示设置", Some('\u{E7F4}'), display));

            if !self.widget_menu.is_empty() {
                let widgets = self
                    .widget_menu
                    .iter()
                    .enumerate()
                    .map(|(index, (_, title))| {
                        MenuItem::new(title.clone(), Some('\u{F122}'), MENU_WIDGET_BASE + index)
                    })
                    .collect();
                items.push(MenuItem::submenu("添加组件", Some('\u{F10C}'), widgets));
            }

            items.push(MenuItem::separator());
            if self.page_count > 1 {
                if self.page > 0 {
                    items.push(MenuItem::new("上一页", Some('\u{E76B}'), MENU_PAGE_PREV));
                }
                if self.page + 1 < self.page_count {
                    items.push(MenuItem::new("下一页", Some('\u{E76C}'), MENU_PAGE_NEXT));
                }
                let pages = (0..self.page_count.min(32))
                    .map(|page| {
                        MenuItem::new(format!("第{}页", page + 1), None, MENU_GOTO_BASE + page)
                            .checked(page == self.page)
                    })
                    .collect();
                items.push(MenuItem::submenu("跳转到", Some('\u{E8A7}'), pages));
                items.push(MenuItem::separator());
            }
            items.push(MenuItem::new("新增页", Some('\u{E710}'), MENU_ADD_PAGE));
            items.push(MenuItem::separator());
            items.push(MenuItem::new("设置", Some('\u{E713}'), MENU_SETTINGS));
        }

        let command = crate::menu::show_menu(hwnd, point.x, point.y, items).unwrap_or(0);

        match command {
            MENU_OPEN => hit.and_then(|id| self.open_any(hwnd, id)),
            MENU_COPY_PATH => hit.and_then(|id| self.emit(DesktopAction::CopyPath { id })),
            MENU_SHOW_IN_FOLDER => hit.and_then(|id| self.emit(DesktopAction::ShowInFolder { id })),
            MENU_RUN_ADMIN => {
                hit.and_then(|id| self.emit(DesktopAction::RunAsAdministrator { id }))
            }
            MENU_PROPERTIES => hit.and_then(|id| self.emit(DesktopAction::Properties { id })),
            MENU_CUT => hit.and_then(|id| self.emit(DesktopAction::Cut { id })),
            MENU_COPY => hit.and_then(|id| self.emit(DesktopAction::Copy { id })),
            MENU_DELETE => hit.and_then(|id| self.emit(DesktopAction::Delete { id })),
            MENU_RENAME => {
                let id = hit?;
                let initial = Path::new(&id)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default();
                let name = prompt_rename(hwnd, initial)?;
                self.emit(DesktopAction::Rename { id, name })
            }
            MENU_PASTE => self.emit(DesktopAction::Paste),
            MENU_MORE => self.emit(DesktopAction::ShellMenu {
                id: hit,
                x: point.x,
                y: point.y,
                owner,
            }),
            MENU_NEW_SHELL => self.emit(DesktopAction::NewMenu {
                x: point.x,
                y: point.y,
                owner,
            }),
            MENU_SETTINGS => self.emit(DesktopAction::OpenSettings),
            MENU_REFRESH => self.emit(DesktopAction::Refresh {
                targets: self.targets(),
            }),
            MENU_PAGE_PREV => self.emit(DesktopAction::SwitchPage { delta: -1 }),
            MENU_PAGE_NEXT => self.emit(DesktopAction::SwitchPage { delta: 1 }),
            MENU_ADD_PAGE => self.emit(DesktopAction::AddPage),
            MENU_SORT_NAME_ASC => self.emit(DesktopAction::Sort {
                key: SortKey::Name,
                descending: false,
            }),
            MENU_SORT_NAME_DESC => self.emit(DesktopAction::Sort {
                key: SortKey::Name,
                descending: true,
            }),
            MENU_SORT_TYPE_ASC => self.emit(DesktopAction::Sort {
                key: SortKey::Type,
                descending: false,
            }),
            MENU_SORT_TYPE_DESC => self.emit(DesktopAction::Sort {
                key: SortKey::Type,
                descending: true,
            }),
            MENU_SPACING_INC => self.emit(DesktopAction::SetIconSpacing {
                percent: (style.icon_spacing + 10).min(200),
            }),
            MENU_SPACING_DEC => self.emit(DesktopAction::SetIconSpacing {
                percent: style.icon_spacing.saturating_sub(10).max(50),
            }),
            MENU_FONT_SMALL => self.emit(DesktopAction::SetFontSize { size: FONT_SMALL }),
            MENU_FONT_MEDIUM => self.emit(DesktopAction::SetFontSize { size: FONT_MEDIUM }),
            MENU_FONT_LARGE => self.emit(DesktopAction::SetFontSize { size: FONT_LARGE }),
            MENU_WEIGHT_BOLD => self.emit(DesktopAction::SetFontWeight { weight: 700 }),
            MENU_WEIGHT_MEDIUM => self.emit(DesktopAction::SetFontWeight { weight: 600 }),
            MENU_WEIGHT_LIGHT => self.emit(DesktopAction::SetFontWeight { weight: 400 }),
            MENU_MORE_APPEARANCE => self.emit(DesktopAction::OpenSettings),
            command if (MENU_GOTO_BASE..MENU_GOTO_BASE + 32).contains(&command) => {
                self.emit(DesktopAction::GoToPage {
                    page: (command - MENU_GOTO_BASE) as u32,
                })
            }
            command if (MENU_WIDGET_BASE..MENU_GOTO_BASE).contains(&command) => self
                .widget_menu
                .get(command - MENU_WIDGET_BASE)
                .and_then(|(package, _)| {
                    self.emit(DesktopAction::AddWidget {
                        package: package.clone(),
                    })
                }),
            command if (MENU_SPACING_BASE..MENU_SPACING_BASE + 256).contains(&command) => self
                .emit(DesktopAction::SetIconSpacing {
                    percent: (command - MENU_SPACING_BASE) as u32,
                }),
            _ => None,
        }
    }
}

/// Legacy point size label for the stored label size in DIPs.
fn font_points(size: f32) -> u32 {
    if (size - FONT_SMALL).abs() < 0.01 {
        12
    } else if (size - FONT_LARGE).abs() < 0.01 {
        16
    } else {
        15
    }
}

fn drop_target(
    grids: &[PageGrid],
    items: &[ItemVisual],
    id: &str,
    point: Point,
) -> Option<(PageGrid, GridCell)> {
    for grid in grids {
        let Some(cell) = grid.metrics.cell_from_point(grid.area, point) else {
            continue;
        };
        let occupied = items.iter().any(|item| {
            item.id != id
                && item
                    .slot
                    .as_ref()
                    .is_some_and(|slot| slot.page_id == grid.page_id && slot.cell == cell)
        });
        if occupied {
            return None;
        }
        return Some((grid.clone(), cell));
    }
    None
}

fn signed_loword(value: isize) -> i32 {
    (value as u16) as i16 as i32
}

fn signed_highword(value: isize) -> i32 {
    ((value as usize >> 16) as u16) as i16 as i32
}

impl Drop for DesktopSession {
    fn drop(&mut self) {
        if self.hide_icons {
            let _ = crate::windows::set_explorer_icons_visible(true);
        }
    }
}

/// Whether the window under `point` belongs to another process and is not one
/// of Explorer's desktop containers.
fn over_foreign_window(point: Point) -> bool {
    // SAFETY: reading the window under a screen point has no preconditions.
    let found = unsafe {
        WindowFromPoint(POINT {
            x: point.x,
            y: point.y,
        })
    };
    if found.0.is_null() {
        return false;
    }
    let mut process = 0u32;
    // SAFETY: `found` is a live window and `process` is a valid out pointer.
    unsafe { GetWindowThreadProcessId(found, Some(&mut process)) };
    // SAFETY: trivially safe.
    if process == unsafe { GetCurrentProcessId() } {
        return false;
    }
    let mut class = [0u16; 64];
    // SAFETY: the buffer is valid for the call and the returned length is
    // bounded by the buffer size.
    let length = unsafe { GetClassNameW(found, &mut class) }.max(0) as usize;
    let class = String::from_utf16_lossy(&class[..length.min(class.len())]);
    !matches!(
        class.as_str(),
        "WorkerW" | "Progman" | "SHELLDLL_DefView" | "SysListView32"
    )
}

#[cfg(test)]
mod tests {
    use super::{drop_target, signed_highword, signed_loword};
    use crate::{ItemKind, ItemSlot, ItemVisual, PageGrid};
    use td_core::{GridCell, GridMetrics, Point, Rect};

    fn grid() -> PageGrid {
        PageGrid {
            page_id: "p1".into(),
            monitor_id: "m1".into(),
            area: Rect::from_xywh(0, 0, 400, 300),
            metrics: GridMetrics {
                columns: 3,
                rows: 2,
                cell_width: 100,
                cell_height: 100,
                gap_x: 10,
                gap_y: 10,
                margin_x: 10,
                margin_y: 10,
            },
        }
    }

    fn item(id: &str, cell: Option<GridCell>) -> ItemVisual {
        ItemVisual {
            id: id.into(),
            label: id.into(),
            kind: ItemKind::File,
            bounds: Rect::from_xywh(0, 0, 100, 100),
            selected: false,
            icon: None,
            dock: false,
            slot: cell.map(|cell| ItemSlot {
                page_id: "p1".into(),
                cell,
            }),
        }
    }

    #[test]
    fn drop_target_rejects_occupied_cells_and_gaps() {
        let grids = [grid()];
        let items = [item("a", Some(GridCell::new(1, 0))), item("b", None)];

        assert!(drop_target(&grids, &items, "b", Point::new(150, 30)).is_none());
        assert_eq!(
            drop_target(&grids, &items, "b", Point::new(30, 30)).map(|(_, cell)| cell),
            Some(GridCell::new(0, 0))
        );
        assert!(drop_target(&grids, &items, "b", Point::new(115, 30)).is_none());
        assert!(drop_target(&grids, &items, "b", Point::new(500, 30)).is_none());
    }

    #[test]
    fn mouse_coordinates_decode_signed_words() {
        let packed = (300isize) << 16 | 100;
        assert_eq!(signed_loword(packed), 100);
        assert_eq!(signed_highword(packed), 300);

        // -5 in the low word and -7 in the high word.
        let negative = 0xFFF9isize << 16 | 0xFFFB;
        assert_eq!(signed_loword(negative), -5);
        assert_eq!(signed_highword(negative), -7);
    }
}
