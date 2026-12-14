# Runtime contracts

This page records the interfaces established in step 3. Later steps fill in the
implementations without changing the boundaries below.

## Rendering (`td-render`)

All Win32, Direct3D 11, Direct2D and DirectComposition code stays in
`td-render`. The rest of the application uses three traits:

- `DesktopHost` attaches to the desktop and enumerates `DesktopTarget`s.
- `DesktopSurface` owns one monitor-sized surface (`resize`, `present`,
  `native_handle`).
- `RenderBackend` creates a surface from a `SurfaceConfig`.

`DesktopTarget` stores the native handle as a `usize` so the safe contract does
not leak a Win32 handle type. The Windows host performs the classic WorkerW
attachment:

1. `FindWindowW("Progman")`.
2. `SendMessageTimeoutW(Progman, 0x052C, 0xD, 0, ...)` to spawn the wallpaper
   worker.
3. `EnumWindows` for a window containing `SHELLDLL_DefView`, then
   `FindWindowExW` for the following `WorkerW`.
4. Fall back to `Progman` when Windows 11 does not expose a separate WorkerW.

`EnumDisplayMonitors`, `GetMonitorInfoW` and `GetDpiForMonitor` produce monitor
bounds, work areas and effective DPI.

`WindowsRenderBackend::create_surface` builds, per monitor, a child HWND under
the host (`WS_EX_NOREDIRECTIONBITMAP | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE |
WS_EX_TOOLWINDOW`), a D3D11 device with BGRA support, a `FLIP_SEQUENTIAL`
composition swap chain in `B8G8R8A8_UNORM` with premultiplied alpha, a D2D
device context whose target is the back buffer, and a DComp target/visual rooted
at the swap chain. The placeholder frame is transparent, with a faint 96-DIP grid
and card outlines so the layer is visible while the item model is still being
built.

`DesktopSession` owns the single-threaded COM apartment, enables Per-Monitor V2
DPI awareness, enumerates one surface per monitor, and runs a Win32 message
loop. A 500 ms timer drives recovery: it re-attaches when the `Progman`/`WorkerW`
host disappears (Explorer restart), rebuilds every surface when the monitor
topology changes, and rebuilds after `DeviceLost` from `EndDraw` or `Present`.
A thread timer ignores the requested id and generates its own, so the session
matches and kills the value returned by `SetTimer` rather than the constant
passed in.

The session creates a notification-area icon (`NIM_ADD`) on a hidden message
window. Its menu offers Settings and Exit, and a double click opens Settings;
Settings is spawned as a separate `neatpane --settings` process without a
console window. The icon is re-added when Explorer broadcasts `TaskbarCreated`.
Only one desktop process runs at a time: a named `Local\\NeatPane.Instance.v1`
mutex makes a second takeover exit immediately.

Every second tick (one second) the session emits
`DesktopAction::Refresh { targets }`. The handler may return a `DesktopUpdate`
with replacement `ItemVisual`s and `PageGrid`s, which the session applies before
the next frame; this is how files created or deleted on the desktop appear
without a restart. Refresh is skipped while a drag is active so a rebuild cannot
discard the live preview. `DesktopUpdate` also carries the current page and the
page count so the context menu can show the right navigation entries.

The desktop scene is a `Vec<ItemVisual>` in virtual-desktop pixel coordinates.
`DesktopSession::set_items` filters the scene per monitor and calls
`DesktopSurface::set_items`; the Windows surface draws each item as a rounded
card, a shell icon (or a category-colored tile while none is available) and a
DirectWrite label. Item placement and hit testing are platform-neutral and live
in `td-core::items`. The session hit-tests the cursor position on its recovery
timer and highlights the item under the pointer.

`DesktopSession::take_over_icons` hides Explorer's `SHELLDLL_DefView` icon view;
the wallpaper lives elsewhere, so it stays visible. The layer is restored by
`show_explorer_icons`, by `Drop`, and by `td_render::restore_explorer_icons`
(`neatpane --restore-icons`) after a forced termination. While taken over, the
surface receives mouse input: a left click selects an item, a double click emits
`DesktopAction::Open` to the application handler, and a right click opens the
legacy context menu, in the legacy order and wording, drawn by
`td-render::menu` (GDI popup windows) so it can show Segoe MDL2 icons, the
horizontal quick-action row and check marks like the old custom menu. On an item it offers
打开, 复制路径, 打开文件所在位置, 以管理员身份运行, 属性, 重命名, 剪切, 复制,
删除 and 展开更多选项 (the shell's own `IContextMenu`); file actions are
disabled for This PC and the Recycle Bin. On the background it offers 粘贴
(disabled when the clipboard holds no files), 新建 (the shell's
`CLSID_NewMenu`), 刷新, 展开更多选项 (the desktop's shell menu), 排序方式 with
名称/类型 × 正序/反序, 显示设置 (行列调整, 图标间距 50–200 %, 标题字号,
标题粗细, 更多外观选项), 添加组件 (legacy Lua packages), 上一页/下一页,
跳转到, 新增页 and 设置. Rename floats a native `EDIT` directly over the item
label (`rename_editor.rs`, ported from `app_rename_editor.cpp`): the item
label font, centered multiline text, the file stem selected but not the
extension, `Enter` to commit, `Esc` to cancel and commit on focus loss. It
emits `DesktopAction::Rename`; the application renames the file, carries the
old grid placement to the new path and refreshes. Show in folder launches Explorer with
`/select`, Properties uses `SHObjectProperties`. Delete moves the item to the
Recycle Bin without the legacy extra prompt; Cut/Copy put `CF_HDROP` and the
preferred drop effect on the clipboard, and Copy path writes `CF_UNICODETEXT`.
Mouse coordinates come from `lParam` and are mapped to virtual-desktop pixels
with `ClientToScreen`. Appearance settings live in
`%APPDATA%\NeatPane\desktop_style.json`: spacing scales the grid gap, and font
size/weight rebuild the DirectWrite item format. Dragging an item
over another application starts a shell drag through `DoDragDrop`, and the
surface registers an OLE drop target so files dragged from Explorer are moved
into the desktop folder. A double click on empty background hides or restores
the item layer. The desktop has two pages when imported collections exist:
collection members and virtual items on the first, documents inside the legacy
"桌面文件" card on the second — a six-column card at column 7 with an inline
search field, category tab row and a six-row icon grid, its title in the bottom
bar. Clicking the search box floats a themed edit control over it; `EN_CHANGE`
is posted to the desktop loop, which emits `SetFileSearch` and rebuilds the
card live. The tabs emit `SetFileTab` with the same immediate refresh. The
card keeps a six-column, five-row window over the auto-collected desktop
files (new top-level files appear on the next refresh and deleted ones are
pruned); the wheel over the card emits `ScrollFiles` and shifts that window
one row at a time.
The wheel or the context menu switches pages (新增页 adds empty pages). The
horizontal bottom bar is not a dock: in the legacy data it is an ordinary
`collection` widget stretched to `w × 1` (imported as `GroupKind::Dock`). It
keeps the authored `x/y/w/h` span and lays its visible members out in one row;
an overflow keeps the last cell as the title tile.

A collection panel keeps the footprint authored in the legacy layout instead
of growing to fit its members. When the members overflow that footprint, the
last cell holds a tile labelled with the collection title (办公, 游戏, …) and a
2 x 2 mosaic of the first hidden member icons; clicking it opens a Fluent-style
popup (`collection_popup.rs`) with every member, a search field and a
six-column icon grid, and the chosen entry is opened through the regular
`DesktopAction::Open` path. The dock uses the same rule with its authored
width: nine entries plus the 游戏 tile for the imported layout. Panels, the
bottom collection and their eight-row grid do not reserve the clock row,
matching the legacy layout.

Every collection is drawn as the legacy widget frame: a 12 DIP rounded glass
rectangle with the authored grid span, expanded to the neighbouring cell gaps.
Its bottom bar is the move handle and the bar's right end is the resize handle
(`WidgetContainer::GetMoveHandleRect` / `GetResizeHandleRect`). Dragging the bar
snaps the top-left cell and emits `DesktopAction::MoveCollection`; dragging the
right end snaps the span and emits `DesktopAction::ResizeCollection`. Both
reflow the visible members onto the new cells, persist `collections.json` and
re-save placements. Items themselves are drawn bare (the legacy
`iconBeautifyEnabled` default is off); only selection and hover paint an accent
card.

Legacy Lua widgets are replayed through `WidgetDraw` display lists: `draw.rect`,
`strokeRect`, `circle`, `line`, `text` and `measureText` become primitives that
`td-render` draws with Direct2D, while `layout`, `sys.getTime`, `storage` and
`l10n` are provided by `td-lua::LegacyWidgetRuntime`.

`ItemVisual::slot` carries each item's page and cell, and `PageGrid` describes a
page's work area and grid metrics. A left-button drag starts after a 4 px
threshold, captures the mouse and moves the visual live. On release the drop
point is mapped with `GridMetrics::cell_from_point`; a free cell updates the
item's slot and emits `DesktopAction::MoveItem`, while an occupied cell, a gap or
a point outside every page restores the original bounds and slot. The
application persists the new `SavedPlacement` through the same layout store.

`td-core::items::ItemPlacement::arrange` applies saved positions before falling
back to automatic placement. A saved entry is accepted only when the item still
exists, its monitor is online, its page is active, and its cell is inside the
grid and free; everything else is auto-placed. `td-app` stores the resulting
`SavedPlacement` list in `%APPDATA%\NeatPane\item-layout.json` through the
versioned `ItemLayoutDocument` (schema 1). Positions are saved on takeover so
new files get appended cells instead of shifting the existing layout.

Widget cards use the same per-monitor pipeline: `WidgetVisual` carries an id,
title, body lines and a pixel rectangle, and `DesktopSession::set_widgets`
forwards each monitor its cards. The application reserves the bottom grid row
of the primary monitor for a two-cell clock card, so items never overlap it;
the clock frame refreshes with the three-second scene update.

Icons stay outside the renderer's platform boundary: `td-app` asks
`IShellItemImageFactory` for a 96 px image, converts it to premultiplied BGRA
through WIC and shares it as `Arc<IconImage>`. The surface uploads each icon once
into a Direct2D bitmap and reuses it while the `Arc` pointer and item id are
unchanged. A periodic refresh extracts icons only for items seen for the first
time, drops cached icons for removed items, and rewrites the layout store only
when the placement list actually changed.

Desktop folders come from `SHGetKnownFolderPath` (`FOLDERID_Desktop` and
`FOLDERID_PublicDesktop`), not from `%USERPROFILE%` and `%PUBLIC%`: profile
redirection and OneDrive move the real desktop elsewhere. Grid metrics use up to
24 columns at a 96 x 116 DIP cell, which keeps a large desktop (100+ items) on
one screen.

## Media (`td-media`)

`MediaEngine` is the UI-facing handle. It owns a command channel and an event
channel, and a dedicated thread owns the actual backend:

```text
MediaEngine --MediaCommand--> worker thread --MediaBackend--> libmpv
MediaEngine <--MediaEvent--- worker thread
```

`MpvBackend` loads `mpv-2.dll` / `libmpv-2.dll` at runtime with `libloading`, so
a missing player is an ordinary `MediaError::BackendUnavailable` instead of a
link-time failure. The backend is explicitly `Send` but never shared: it moves
into the worker thread and is only touched through `&mut self` there.

`SystemStateProbe` supplies the live inputs for the eight rules: foreground
window (other process, not desktop or taskbar), maximized, fullscreen by
monitor-bounds comparison, active audio sessions on the default render device,
screen saver, AC/battery and battery saver. Suspension is event-driven and is
injected with `RuleMonitor::set_suspended`. `RuleMonitor::apply` arbitrates the
snapshot and sends `Pause`/`MuteOnly`/`Stop`/`Keep` to the worker only when the
decision changed, so polling does not flood the command channel.

`WallpaperStore` uses one directory per wallpaper:

```text
<root>/<id>/manifest.json
<root>/<id>/source.<ext>
```

Imports write to `.tmp-<id>-<nonce>` and rename into place, so a crash cannot
leave a visible half-written wallpaper. IDs and manifest source names are
validated as single path components; `..`, absolute paths and separators are
rejected. `Downloader` is the asynchronous HTTP seam; the concrete client is
supplied by the app, which keeps the store testable without a network.

## Lua (`td-lua`)

`LuaSandbox` creates a fresh Lua 5.4 state from `StdLib::ALL_SAFE`, removes
`os`, `io`, `package`, `debug`, `dofile`, `loadfile` and `require`, caps the
heap, and installs an instruction hook that aborts a chunk after its budget.
The only host surface is the `neatpane` table:

- `neatpane.log(message)`
- `neatpane.storage_get(key)`
- `neatpane.storage_set(key, value)`

`WidgetHost` is the Rust side of that table. `NullHost` is the test/default
implementation.

`WidgetRuntime` loads a validated package once, keeps its Lua state, and calls
the global `render(now)` on demand. The function returns
`{ lines = { "..." } }`; the runtime trims the frame to 20 lines of 200
characters, so a widget cannot flood the renderer. The first-party
`widgets/clock` package renders the local time the host supplies — the sandbox
has no clock of its own. `td-app --widget DIR [TIME]` renders one frame for
development.

`WidgetPackage::open` parses `manifest.json`, validates the widget id, rejects
absolute or parent-directory entries, canonicalizes the entry and verifies it
stays under the package root. `WidgetPackageStore` copies packages into
`<root>/<id>/` through a temporary directory, rejects symlinks while copying,
lists installed manifests, and removes by validated id.

## Search (`td-search`)

`scan_start_menu` walks the per-user and all-users Start menu folders, keeps
`.lnk`, `.url` and `.appref-ms` shortcuts up to six levels deep, and prefers the
per-user entry when names collide. `SearchIndex` ranks entries by exact title,
prefix, word start, substring, fuzzy subsequence and finally path, then breaks
ties by title and path. Queries are case-insensitive and empty queries return
nothing.

`EverythingCli` shells out to Everything's documented `es.exe` client (`-n`
limit) instead of reimplementing its private IPC window protocol. The binary is
found through `NEATPANE_EVERYTHING`, `PATH`, or the default install folder, and
missing results simply omit Everything. `td-app --search TEXT` combines desktop
items, applications and Everything results, de-duplicates paths and prints the
top 20.

## Taskbar hook (`hook-dll`)

`td_core::hook` defines a 64-byte, versioned shared-memory state with magic
`NPHK`, protocol version, generation counter, and a taskbar appearance
(enabled, style, ARGB tint, opacity, corner radius). A trailing FNV-1a checksum
covers the header, so a torn or foreign mapping is rejected instead of applied.
The mapping and event names are fixed strings (`Local\\NeatPane.TaskbarHook.*`);
no pointers cross the boundary. The DLL exports `NeatPaneHookProtocolVersion`,
`NeatPaneHookMagic` and `NeatPaneHookStateLength` so the application can verify
a loaded module. Taskbar subclassing and appearance application remain in the
hook milestone.

Settings are stored in `%APPDATA%\NeatPane\settings.json` through
`SettingsDocument` (schema 1). `--settings` loads the document, binds the Slint
view model, quits the event loop when the window is closed, and saves the
snapshot; a missing or malformed file falls back to defaults.

## Dock (`td-core::dock`)

`DockLayout` places a single centred row or column of icons along a screen
edge, returns `DockPlacement` rectangles, hit-tests a point, and computes a
clamped magnification rectangle. The model is platform-free and shared by the
renderer and settings UI; rendering and the floating dock window are still
pending.

## Next steps

- Connect the media worker to the wallpaper rule arbitration in `td-core`.
- Add desktop widget cards and permission checks on top of `WidgetHost`.
- Render and persist dock/floating-dock items.
