# NeatPane migration roadmap

This roadmap describes how the Rust rewrite reaches feature parity with the
previous C++ desktop organizer, and where the Windows-specific risks are. Each
phase ends with a working, tested increment and a commit on `main`.

## 1. Migration strategy

### 1.1 Port behavior, not code

The previous C++ application is a behavioral reference. The new repository has
a fresh history and a different architecture, so phases port *behavior and data
formats*, not source files:

- domain rules (grid layout, wallpaper priority, widget semantics) are
  re-expressed in `td-core` and covered by unit tests;
- Win32/COM behavior is re-expressed behind the safe contracts in `td-render`;
- the legacy data files are read by a dedicated importer and never written.

### 1.2 Vertical slices, not a big bang

Each phase should produce a runnable slice:

1. domain model and tests;
2. platform contract and implementation;
3. UI or shell integration;
4. manual acceptance on a real desktop.

A phase is not done when the code compiles; it is done when the acceptance
checks below pass on Windows 10 and Windows 11, at 100% and 125% DPI, on a
multi-monitor setup.

### 1.3 Safety boundary

- `td-core` has `#![forbid(unsafe_code)]` and no platform dependency.
- `td-render` is the only crate allowed to touch Win32, COM, D3D11, D2D or
  DComp. It exposes safe handles, frame callbacks and event-driven types.
- `td-media` keeps libmpv pointers inside a worker thread; callers only send
  commands and receive events.
- `td-lua` runs each widget in a restricted Lua state with quotas.
- `hook-dll` has no dependency beyond the hook protocol and stays small enough
  to unload quickly.

### 1.4 Parallel tracks

The renderer, media, Lua and settings tracks can advance independently once
their contracts are stable. The composition root (`td-app`) is the integration
point and lands after the first renderer and desktop-enumeration slices.

### 1.5 Rollback and dual run

- The old application and its data stay untouched until the importer and the
  acceptance matrix pass.
- The new application writes only to its own data directory until the user
  explicitly imports legacy data.
- Every schema is versioned; backups are validated before restore.
- Risky features (HTML wallpaper, taskbar hook, WebView2) sit behind runtime
  flags so they can be disabled without removing the rest of the app.

## 2. Phase status and deliverables

| Phase | Scope | Status |
| --- | --- | --- |
| 0 | Workspace, `td-core` domain model, docs, CI | Done (`d25acea`) |
| 1 | Desktop host and D3D11/D2D/DComp renderer | Surface, DPI, recovery and session done |
| 2 | Slint settings application | Done (`00ccd19`) |
| 3 | Desktop items and interaction | In progress: item model, enumeration, placement, labels |
| 4 | Widgets | Pending |
| 5 | Lua platform | Sandbox + package skeleton done (`7c2c204`); runtime next |
| 6 | Media and wallpapers | mpv worker + store skeleton done (`7c2c204`); wiring next |
| 7 | Search, dock, shell | Pending |
| 8 | Taskbar hook | Pending |
| 9 | Packaging and release | Pending |

### Phase 0 — Workspace and domain core (done)

Delivered:

- eight-crate Cargo workspace and Windows CI;
- `td-core` geometry, multi-monitor grid layout, occupancy, hot-plug, offline
  pages, eight wallpaper rules with priority arbitration, versioned JSON
  persistence;
- architecture, contracts and roadmap documents.

Exit criteria: `cargo test --workspace` and clippy pass; `td-core` has no
`unsafe`.

### Phase 1 — Desktop host and renderer (done)

Delivered:

- `DesktopHost`, `DesktopSurface` and `RenderBackend` contracts;
- `Progman`/`WorkerW` discovery, the `0x052C` spawn recipe, monitor enumeration,
  work-area extraction and per-monitor `GetDpiForMonitor`;
- one child HWND per monitor, a D3D11 device with BGRA support, a flip-sequential
  composition swap chain, a D2D device context over the back buffer, and a DComp
  visual tree;
- a transparent placeholder frame with a 96-DIP grid and card outlines;
- `DesktopSession`: STA COM apartment, Per-Monitor V2 DPI awareness, a message
  loop with a 500 ms recovery timer, re-attach after Explorer restart, rebuild
  after topology changes, and `DeviceLost` recovery.

Exit criteria: the overlay survives an Explorer restart; multi-monitor and
mixed-DPI layouts match the virtual screen; the render crate remains the only
crate with Win32 `unsafe`.

### Phase 2 — Slint settings application (done)

Delivered:

- `theme.slint` light/dark tokens, 8/12 px radii, hairlines and card shadows;
- sidebar navigation, top title/search bar, rounded cards;
- wallpaper rule matrix, volume/mute controls, monitor grid previews;
- Rust view model mapping rule rows to `td-core::WallpaperRules`;
- on-demand lifecycle: `SettingsWindow::open()` creates the Slint window and
  `close()` drops it; closing the window quits the event loop;
- settings persistence in `%APPDATA%\NeatPane\settings.json` with defaults on
  missing or malformed files.

Exit criteria: opening/closing settings repeatedly leaves no extra window or
Slint thread; theme switching updates every control; rule and volume edits
update the view model.

### Phase 3 — Desktop items and interaction (in progress)

Delivered so far:

- legacy TidyDesktop import (`--import-legacy`): collections become grid
  panels and a bottom dock, documents move to a second page, wallpaper rules
  are translated and the original files are left untouched (new stores keep
  `.bak` copies);
- two-page desktop with wheel/menu navigation, dock paging and hover
  magnification, This PC / Recycle Bin virtual items at their saved cells;
- legacy Lua widget drawing through a Direct2D display list, with items
  avoiding widget cells and an Add-widget picker in the context menu;

- `td-core::items`: `DesktopItem`, `ItemKind`, `ItemPlacement`, one-pass
  automatic grid placement with overflow, and cell hit testing;
- user and public Desktop folder enumeration with hidden/system filtering and
  `.lnk` / `.url` label cleanup;
- automatic per-monitor grid metrics derived from the work area and effective
  DPI;
- item rendering: rounded card, shell icon or category-colored tile, and a
  DirectWrite label, filtered per monitor by `DesktopSession::set_items`;
- real shell icons through `IShellItemImageFactory` and WIC, uploaded once per
  item and cached by `Arc` identity;
- cursor hit testing on the recovery timer with a hover highlight;
- takeover of Explorer's icon layer, restored on exit and through
  `--restore-icons`, with bounded `--seconds` runs for smoke tests;
- mouse input: click selection, double-click open through `DesktopAction`, and
  a minimal Open/Exit right-click menu;
- drag to move items between free cells with a live preview and snap-back on
  occupied or invalid targets; moves persist immediately;
- saved item positions in `%APPDATA%\NeatPane\item-layout.json`, applied before
  automatic placement so new files do not shift the existing layout;
- desktop folders resolved through `SHGetKnownFolderPath`, so redirected
  profiles and OneDrive desktops are picked up;
- live refresh: every three seconds the session asks for a new scene, new files
  appear and removed ones disappear without a restart, icons are extracted only
  for new items, and the store is written only when placements change;
- up to 24 grid columns so a 100+ item desktop fits on one 1920 px screen;
- thread-timer handling fixed to use the id returned by `SetTimer`;
- right-click menu actions: new folder with collision-free naming, tidy
  (discard saved positions and re-place), immediate refresh, show in folder,
  properties and rename with a modal name prompt; rename keeps the grid cell.

Next:

- shell namespace enumeration for virtual items and PIDLs;
- per-DPI icon reloading and a persistent icon cache;
- OLE drag and drop with Explorer and other applications, marquee selection,
  keyboard navigation and rename;
- a full shell context menu (new file/folder, properties, sort, view);
- desktop pages and page navigation, first/last page pins;
- desktop hide/restore and Explorer icon-layer toggling.

Dependencies: Phase 1 surface and hit-test regions.

Exit criteria: layout survives restart and monitor topology changes; drag/drop
works with Explorer and external apps; no icon duplication or z-order
regressions.

### Phase 4 — Widgets

Delivered so far:

- `WidgetVisual` cards, per-monitor filtering and Direct2D card rendering;
- a bottom-row reservation on the primary monitor and a live clock card built
  from the Lua widget runtime's frame format.

Deliverables:

- collection, collection group, file categories, folder mapping, file group;
- resize/move handles, scrolling, search, tabs, category filters;
- widget context menus and persisted widget state;
- widget preview and add-widget menu.

Dependencies: Phase 3 item model and hit testing.

Exit criteria: every widget can be added, resized, moved, renamed and removed;
layout/key migration preserves existing desktop content.

### Phase 5 — Lua platform

Delivered so far:

- `LuaSandbox` with `StdLib::ALL_SAFE`, dangerous globals removed, memory cap
  and instruction budget;
- `neatpane` host API (`log`, `storage_get`, `storage_set`);
- `WidgetPackage` validation and a package store with path/symlink checks;
- `WidgetRuntime` per-instance Lua state, `render(now)` frames with line caps,
  host storage, and a first-party clock package;
- `neatpane --widget DIR` development preview.

Next:

- host permission checks and per-widget storage backing;
- desktop widget cards and add/remove/resize interaction;
- built-in widgets: calendar, agenda, reminders, system monitor, media
  controls, sticky note, Pomodoro, RSS reader, quick launcher;
- development hot reload and a compatibility layer for existing packages.

Exit criteria: existing widget packages load through the compatibility layer;
a failed reload keeps the last known good VM; the sandbox cannot escape its
quotas or file boundaries.

### Phase 6 — Media and wallpapers

Delivered so far:

- `MediaEngine` command/event worker and `MediaBackend` contract;
- `MpvBackend` runtime loading of `mpv-2.dll`/`libmpv-2.dll`;
- `WallpaperStore` atomic imports, path validation and a `Downloader` seam;
- `SystemStateProbe` and `RuleMonitor`: live foreground/maximized/fullscreen,
  audio-session, screen-saver, AC/battery and battery-saver sampling, with
  change-driven playback decisions applied through the worker.

Next:

- load the active wallpaper at startup and reload it when a `Stop` rule clears;
- volume/mute and frame-rate settings wired to the worker;
- cover crop, frame-rate limit, playback persistence;
- store search, download progress, HTML package extraction;
- WebView2 HTML wallpaper host created only while an HTML wallpaper is active;
- wallpaper rotation.

Exit criteria: video and HTML wallpapers share the same rule decisions;
static/video wallpapers leave zero WebView2 processes; restart restores the
active wallpaper.

### Phase 7 — Search, dock and shell

Delivered so far:

- Start-menu application discovery with per-user/all-users precedence;
- ranked quick search over desktop items and applications (exact, prefix, word,
  substring, fuzzy and path matches) with a `--search` CLI;
- optional Everything results through its `es.exe` client;
- notification-area icon with Settings/Exit and double-click Settings;
- single-instance guard for the desktop takeover;
- `Ctrl+Alt+N` global hotkey for Settings;
- dock layout model: edge attachment, centred placements, hit testing and
  magnification bounds in `td-core::dock`.

Deliverables:

- quick navigation with sections, search, app index and Everything IPC;
- dock and floating dock, running-window previews, magnification, folder
  stacks;
- tray menu, global hotkeys, desktop passthrough;
- full data backup, restore and migration.

Exit criteria: quick navigation launches from every content source; dock
previews reflect live window state; backup/restore round-trips layouts,
settings, packages and widget storage.

### Phase 8 — Taskbar hook

Delivered so far:

- versioned 64-byte shared-memory state (`magic`, version, generation, checksum)
  and fixed mapping/event names in `td-core::hook`;
- DLL exports for protocol version, magic and state length.

Deliverables:

- `hook-dll` with a versioned shared-memory protocol and per-taskbar appearance;
- glass/acrylic styles, content theme and dynamic rules;
- hot reload without leaving Explorer locked.

Exit criteria: Explorer restart re-injects the hook cleanly; the hook can be
replaced without restarting Explorer, or the first upgrade explains why it
cannot.

### Phase 9 — Packaging and release

Delivered so far:

- `scripts/package.ps1` builds the release host and hook DLL, stages the
  executable, readme, licenses and built-in widgets, writes `version.json`,
  and produces a ZIP with a SHA-256 file under `artifacts/`;
- a tag-triggered release workflow publishes the archive and checksum;
- `scripts/package-msix.ps1` stages the release, generates logos and packs an
  unsigned MSIX with MakeAppx.

Next:

- MSIX signing and Microsoft Store identity;
- symbols, release notes and richer checksums;
- final license and third-party notice review for libmpv, Slint and mlua.

Exit criteria: portable and MSIX builds start on a clean machine; Store updates
preserve the package identity.

## 3. Feature parity matrix

| Area | Must have for first public beta | Later |
| --- | --- | --- |
| Desktop layer | WorkerW attach, multi-monitor, DPI, Explorer restart | Per-monitor animations, HDR |
| Items | Enumerate, place, rename, open, drag/drop, menus | Inline previews, stacks |
| Widgets | Collections, categories, folder mapping | Advanced filters, sharing |
| Lua | Sandbox, host API, built-in widgets, package install | Visual editor, marketplace |
| Media | libmpv video, eight rules, volume/mute | HDR, multi-audio tracks |
| HTML | WebView2 composition host, package assets | DevTools, remote debugging |
| Search | Desktop, apps, folders, Everything IPC | Semantic ranking |
| Dock | Dock, floating dock, previews, hotkeys | Magnification tuning |
| Hook | Per-taskbar appearance, hot reload | Animated taskbar themes |
| Data | Import legacy data, backup/restore | Cloud sync |

## 4. Windows deep-water guide

### 4.1 `Progman` / `WorkerW` differences

**What changes between Windows versions**

- Windows 10 and Windows 11 22H2/23H2 create a top-level `WorkerW` behind the
  desktop icons after `Progman` receives `0x052C`.
- Windows 11 24H2 sometimes keeps the wallpaper host in `Progman`, or changes
  which `WorkerW` owns the wallpaper. Widgets/Copilot updates have moved this
  topology before.
- Explorer restarts destroy the host window and every child surface.

**Rules**

- Probe at startup and after `WM_DISPLAYCHANGE`, `WM_DPICHANGED`, and every
  Explorer restart.
- Never assume a fixed child index. Find the window that owns a
  `SHELLDLL_DefView` child, then look for the following `WorkerW`; fall back to
  `Progman`.
- Use `SendMessageTimeoutW` with `SMTO_ABORTIFHUNG` and a short timeout; never
  block the UI thread.
- Parent each per-monitor surface to the host. Use `SWP_NOACTIVATE`; use
  `SWP_NOZORDER` only for position-only changes, not when establishing the
  initial z-order.
- Do not fight Wallpaper Engine or other wallpaper hosts. Detect a foreign
  host, disable the desktop layer, and explain the conflict.
- Keep one surface per monitor; the host spans the virtual screen, but each
  surface has its own bounds and DPI.

**Test matrix**: Windows 10 22H2, Windows 11 23H2, Windows 11 24H2; Explorer
restart; light/dark; 100%/125%/150% DPI; two monitors with different DPI;
monitor unplug/replug while the app is running.

### 4.2 COM smart-pointer lifetimes

**Thread model**

- The UI thread is STA (`CoInitializeEx(COINIT_APARTMENTTHREADED)`); the render
  thread owns D3D11/D2D/DComp and is initialized explicitly.
- D3D11 devices are thread-safe, but D2D device contexts and DComp devices are
  not. Create and use them on one render thread; pass snapshots, not COM
  pointers, back to the UI.
- Do not mark COM wrappers `Send`/`Sync` unless the interface is agile. If a
  cross-thread call is needed, marshal through the render-thread actor.

**Ownership**

- windows-rs `Interface` clones add a reference; prefer `Option<Interface>` and
  explicit `take()` when release order matters.
- Rust drops struct fields in declaration order. A `DComp` visual holds a
  reference to the D3D device, so release in this order: visual tree/target,
  D2D context, D2D device, D3D context, D3D device, DXGI factory.
- Never hold raw pointers across an Explorer restart, display change, or device
  loss.
- Balance `CoInitializeEx`; use RAII guards. Do not call COM from `DllMain`.

**Device loss**

- Handle `DXGI_ERROR_DEVICE_REMOVED`, `DXGI_ERROR_DEVICE_RESET` and
  `D2DERR_RECREATE_TARGET`.
- Separate device-independent resources (icon bytes, text strings, layout) from
  device-dependent resources (bitmaps, brushes, swap chains); rebuild only the
  latter.
- Recreate the composition target after a device loss; do not reuse stale
  visuals.

**Debugging**: enable the D3D11 debug layer and D2D debug level in debug
builds; watch the debug output for live-object leaks at shutdown.

### 4.3 HTML wallpaper zero-copy

**Composition, not capture**

- Use `CreateCoreWebView2CompositionController` and set
  `put_RootVisualTarget` to a DComp visual. This is the zero-copy path: WebView2
  renders into the composition tree.
- Do not use `CapturePreview` for a live wallpaper; it copies frames and cannot
  keep up.
- Set the WebView2 default background to transparent (alpha 0) and use
  premultiplied alpha on the D2D/D3D surface.
- Forward mouse and keyboard input to the composition controller only when the
  desktop layer is interactive; otherwise the desktop keeps input.

**Security and assets**

- Map the wallpaper package through
  `SetVirtualHostNameToFolderMapping`; never expose an arbitrary local folder.
- Extract HTML packages into a validated directory; reject zip-slip entries and
  symlinks.
- Deny permission requests by default; allow only what the wallpaper manifest
  declares.
- Never pass `--disable-web-security` or remote-debugging flags in production.

**Lifecycle**

- Create the WebView2 environment and controller only while an HTML wallpaper
  is active.
- On switch to static/video, close the controller, drop the environment and
  wait for the WebView2 processes to exit. Static/video wallpapers must leave
  zero WebView2 processes.
- Detect the Evergreen runtime with
  `GetAvailableCoreWebView2BrowserVersionString`; show a clear fallback message
  when it is missing.
- The WebView2 GPU process can lose its device independently; recreate the
  composition visual and reload the page if needed.

**Rules**: `Keep` keeps rendering, `Pause` hides or suspends the controller,
`Stop` closes it. The same arbitration result must drive video and HTML
wallpapers.

### 4.4 Hook DLL hot reload and file occupancy

**The problem**

Explorer loads `NeatPaneTaskbarHook.dll` into its own process. While loaded, the
file is locked; an in-place replacement fails with a sharing violation. A hook
crash takes Explorer down with it.

**Replacement strategy**

1. Ship versioned file names, e.g. `NeatPaneTaskbarHook-1.3.12.0.dll`.
2. Inject the new version under a new name; the old file stays locked but the
   new file is not.
3. Perform a handshake over versioned shared memory plus a named event: the new
   hook signals ready, the app stops sending to the old hook.
4. Export an unload entry point; remove hooks, free shared memory, then
   `FreeLibraryAndExitThread` from a worker thread.
5. Delete the old file on the next launch, or let the installer clean it up.
6. If the installed old hook has no unload support, require one Explorer
   restart for the first upgrade and explain the side effect.

**Protocol and safety**

- Shared memory contains only fixed-size fields and offsets, never pointers.
  Include `magic`, `version`, `size` and a writer mutex.
- Validate the version before reading; a mismatched hook must fail closed.
- Do not do COM, DLL loading, or blocking waits in `DllMain`. Do work on a
  worker thread or in the hook callback.
- Wrap callbacks and fail open; a panic or access violation in the hook must not
  take down Explorer.
- Match Explorer's architecture (x64); sign the DLL; EDR/anti-cheat products
  may block injection.
- Re-inject after Explorer restart and re-create the shared memory.

**Acceptance**: install v1, hot-upgrade to v2 without restarting Explorer,
restart Explorer and verify re-injection, then uninstall and verify the DLL is
released.

### 4.5 Other Windows traps

**DPI and monitors**

- Use per-monitor V2 awareness. Handle `WM_DPICHANGED`, `WM_DISPLAYCHANGE` and
  `WM_SETTINGCHANGE`.
- Never cache scaled pixels across DPI changes; re-rasterize icons and text.
- The virtual-screen origin can be negative and can move; compute page bounds
  from the current topology, not from an assumed `(0, 0)`.

**Shell and OLE**

- `OleInitialize` on the UI thread; keep `IDropTarget`/`IDataObject` reference
  counts balanced.
- Forward `IContextMenu2/3` messages for shell menus.
- Extract icons with `IShellItemImageFactory` and cache by PIDL + size + DPI;
  never block the UI on a slow network item.

**libmpv**

- Ship `mpv-2.dll` beside the executable; load from the app directory, not the
  current working directory. Use `SetDefaultDllDirectories` and validate the
  DLL hash/signature to reduce hijacking risk.
- Handle no-GPU and remote-desktop sessions; fall back to software or a static
  wallpaper.
- Keep all mpv calls on the worker thread; the UI only sends commands.

**WebView2 runtime**

- Evergreen runtime detection is mandatory; MSIX can declare the runtime as a
  dependency, portable builds need a clear installer path.
- Offline installations need a fixed-version runtime or a documented
  requirement.

**MSIX and portable data**

- The package identity is immutable once published; only display names change.
- Portable data lives beside the executable; MSIX data lives in `LocalState`.
  The importer must handle both and keep a rollback copy.
- The install directory may be read-only; never write settings there in MSIX
  mode.

**Single instance, tray, hotkeys**

- Use a named mutex for single instance and a named pipe/`WM_COPYDATA` to
  activate the existing process.
- `Shell_NotifyIcon` needs `NIM_SETVERSION`; re-add the icon after Explorer
  restart.
- Register global hotkeys on the UI thread and release them on exit; report
  conflicts instead of silently failing.

**Power and session**

- Handle `WM_POWERBROADCAST`, suspend/resume, lock and screen-saver events. The
  wallpaper rule engine must see these transitions even when no foreground
  window changes.
- Do not assume the audio session list is stable; re-enumerate on device
  changes.

**Security**

- Validate every archive path (zip slip), Lua package path and wallpaper id.
- Do not auto-elevate; request elevation only for actions that need it.
- Treat downloaded wallpapers and widget packages as untrusted data.

## 5. Cutover and acceptance

### 5.1 Legacy data import

- Read legacy layout/settings files with a dedicated, read-only importer.
- Map old monitor/page/widget identifiers into the new domain model; keep
  unknown fields for diagnostics.
- Copy wallpaper files and widget packages into the new store; verify hashes.
- Write a migration report (imported, skipped, failed) and keep the original
  data untouched.

### 5.2 Acceptance matrix

Run on Windows 10 and Windows 11, at 100% and 125% DPI, with one and two
monitors:

1. first launch, settings open/close, theme switch;
2. Explorer restart and re-attach;
3. monitor unplug/replug and mixed DPI;
4. desktop item open/rename/drag/drop;
5. widget add/resize/move/persist;
6. Lua package install, run, quota failure, reload;
7. video wallpaper rules (foreground, fullscreen, audio, battery);
8. HTML wallpaper on/off and zero WebView2 processes after switch;
9. search, dock and hotkeys;
10. taskbar hook inject, hot reload, Explorer restart;
11. backup/restore and legacy import;
12. portable ZIP and MSIX install/update/uninstall.

### 5.3 Rollback

- Keep the previous application version and data directory until the new
  version passes the matrix.
- Schema versions are monotonic; a downgrade requires an explicit export/import,
  never an in-place edit.
- The first public beta keeps the legacy importer read-only so users can return
  to the old app without losing data.

## 6. Immediate next steps

1. Implement the D3D11/D2D/DComp surface behind `WindowsRenderBackend` and
   render a placeholder grid.
2. Add the `td-app` composition root: message loop, render host, settings
   command channel and a tray stub.
3. Port desktop enumeration and icon extraction into `td-app`/`td-render`.
4. Wire `td-core` settings and the Slint view model to persisted documents.
5. Connect the media worker to the wallpaper rule engine with live system
   state.
