# NeatPane Architecture

## 1. Goals

NeatPane is a Windows desktop organizer that replaces the Explorer icon layer
with a custom rendering surface and turns desktop content into a grid of pages
and widgets.

The Rust rewrite keeps the complete feature baseline:

- multi-monitor desktop pages with hot-plug and offline-page browsing;
- collections, collection groups, file categories, folder mappings, file groups;
- dock and floating dock, running-window previews, magnification;
- quick navigation, application indexing, Everything search;
- a Lua 5.4 widget platform with package management and a sandbox;
- libmpv video wallpapers with eight playback rules;
- an online wallpaper store and WebView2 HTML wallpapers;
- light/dark personalization, glass/acrylic surfaces, dynamic taskbar;
- full backup and migration between installations and portable data folders.

The rewrite also adds the following constraints:

- a native Slint settings application instead of WebView2/HTML/Tauri;
- on-demand lifecycle: the settings UI and the HTML wallpaper host exist only
  while they are needed;
- a pure, `unsafe`-free domain core;
- all Win32/COM `unsafe` isolated behind safe rendering and platform APIs.

## 2. Workspace layout

```
NeatPane/
├── crates/
│   ├── td-core/          pure domain model, no unsafe, serde persistence
│   ├── td-render/        windows-rs, Direct2D, D3D11, DirectComposition, host attachment
│   ├── td-media/         libmpv, wallpaper store, async downloads
│   ├── td-lua/           mlua sandbox and widget runtime
│   ├── td-search/        quick navigation, app index, Everything IPC
│   ├── td-settings-ui/   Slint views, design tokens, view models
│   ├── td-app/           composition root, tray, hotkeys, message bus
│   └── hook-dll/         minimal taskbar hook cdylib
├── docs/
└── .github/workflows/
```

### Dependency direction

```
td-core  <-  td-render / td-media / td-lua / td-search / td-settings-ui
                    \___________________________________________/
                                      td-app
```

`td-core` never depends on a platform crate. `td-app` is the only crate that
owns the process lifecycle and wires the other crates together.

### Unsafe isolation

- `td-core` starts with `#![forbid(unsafe_code)]`.
- `td-render` is the only crate allowed to call Win32/COM/Direct2D/D3D11/
  DirectComposition APIs. It exposes safe handles, frame callbacks, and
  event-driven types.
- `td-media` owns the libmpv FFI and keeps every raw pointer inside a worker
  thread. The public surface is a command/event API.
- `hook-dll` owns the injected code and has no dependency beyond what the hook
  needs.

## 3. Domain model (`td-core`)

### Geometry

`Point`, `Size`, `Rect`, and `Dpi` are shared primitives. A monitor carries
virtual-desktop bounds, a work area, and an effective DPI.

### Multi-monitor layout

- `Monitor` — identity, bounds, work area, DPI, primary flag.
- `GridMetrics` — columns, rows, cell size, gaps, margins.
- `GridPage` — page id, owning monitor, work area, grid metrics.
- `GridCell` / `GridSpan` — a cell and a rectangular span.
- `Layout` — monitors, pages, page assignments, saved page order, first/last
  page pins, and the current online monitor set.
- `GridOccupancy` — marks occupied spans and finds the first free area.

Online monitoring is runtime state and is not persisted. Pages belonging to a
monitor that is currently offline stay in the layout and can still be browsed;
when the monitor returns, its assignment is restored.

### Wallpaper rules

`WallpaperRule` has exactly eight members:

| Rule | Meaning |
| --- | --- |
| `ForegroundWindow` | a non-desktop foreground window exists |
| `Maximized` | the foreground window is maximized |
| `Fullscreen` | the foreground window is fullscreen |
| `OtherAudio` | another application is playing audio |
| `Suspend` | the system is suspended |
| `ScreenSaver` | a screen saver is active |
| `OnBattery` | the device is running on battery |
| `BatterySaver` | battery saver is enabled |

Each rule has a `RulePolicy { enabled, action }` where `action` is
`Keep`, `Pause`, `Stop`, or `MuteOnly`.

Arbitration is deterministic:

1. collect every enabled, triggered rule;
2. choose the strongest action with priority
   `Stop > Pause > MuteOnly > Keep`;
3. return both the action and the triggered rule list for UI badges.

`MuteOnly` is used by `OtherAudio` to mute playback without pausing, and it
never overrides `Pause` or `Stop`.

### Persistence

Domain documents are versioned and serialized with serde:

- `LayoutDocument { schema_version, layout }`
- `SettingsDocument { schema_version, wallpaper }`

JSON writing is atomic (temporary file + rename). Readers reject unknown
schema versions so a future migration can be inserted deliberately.

## 4. Rendering (`td-render`)

- `windows-rs` is the only Win32/COM layer: `windows-sys` raw bindings for
  host discovery and monitor enumeration, typed `windows` interfaces for
  D3D11/D2D/DComp. The safe contracts are in [`contracts.md`](contracts.md).
- Desktop surface: per monitor, a child HWND under the host, a Direct3D 11
  device, a flip-sequential composition swap chain, a Direct2D device context
  over the back buffer and a DirectComposition visual, attached below the
  Explorer icon layer.
- Host attachment: `Progman` / `WorkerW` discovery, re-attachment after Explorer
  restarts, per-monitor virtual-screen bounds.
- `DesktopSession` owns the STA COM apartment, Per-Monitor V2 awareness, a
  500 ms recovery timer and the Win32 message loop. Every third second it asks
  the app for a fresh scene, so desktop changes appear live.
- Item scene: the app resolves the user and public desktop folders with
  `SHGetKnownFolderPath`, extracts shell icons through
  `IShellItemImageFactory`/WIC, `td-core` assigns items to per-monitor grid
  cells and resolves hit tests, and `td-render` draws the visual subset
  belonging to each surface.
- Desktop takeover: the session hides `SHELLDLL_DefView`, routes mouse input
  through the render surface and restores the Explorer icon layer on exit; item
  actions are delivered back to the app as `DesktopAction` values.
- Input: clicks select, double clicks open, and a captured left-button drag moves
  an item live before snapping it to a free grid cell or back to its origin.
- DPI: per-monitor V2 awareness; layout metrics are computed in DIPs and
  converted at render time.
- Hot-plug: monitor topology changes update the safe layout snapshot, then the
  render crate rebuilds page bounds and composition surfaces.
- Text and icons: DirectWrite and WIC/Shell icon extraction.
- Drag and drop: OLE `IDropTarget`/`IDataObject` adapters, isolated from the
  domain model.
- Dock and floating dock: separate composition visuals and their own hit-test
  regions, sharing the same render device.

## 5. Settings UI (`td-settings-ui`)

The settings application uses Slint and is never resident.

- Opening settings creates the Slint window, view model, and backend.
- Closing settings destroys the window and releases the view model; no Slint
  window or render thread remains.
- The Slint UI talks to `td-app` through a typed command/event view model, not
  through direct Win32 calls.

### Visual system

- Left icon + text navigation, top title/search bar, right rounded card
  sections.
- Design tokens in `theme.slint`: light/dark palettes, 8/12 px radii, hairlines,
  soft shadows, hover/toggle/slider motion.
- Visual controls instead of raw number forms: monitor topology and grid
  preview, dock edge illustrations, wallpaper rule priority badges, wallpaper
  store card grid with download progress.

## 6. Media (`td-media`)

- libmpv lives on its own worker thread. The public API is `load`, `pause`,
  `stop`, `set_volume`, `set_muted`, and typed command/event messages.
- Volume defaults to 50% and is not muted; legacy zero-volume/muted state is
  not inherited.
- Non-16:9 video is filled with a cover crop.
- The eight-rule engine from `td-core` drives the player: `Keep` leaves playback
  alone, `Pause` freezes, `Stop` destroys the player instance, `MuteOnly` keeps
  video running with audio muted.
- The wallpaper store uses async HTTP, a searchable index, progress events, and
  package extraction for HTML wallpapers.

## 7. Lua (`td-lua`)

- `mlua` hosts one sandboxed Lua 5.4 state per widget instance.
- Memory and instruction quotas, restricted API registration, and permission
  checks match the existing widget contract.
- Package management covers install, enable/disable, update, rollback, offline
  catalogs, and a development hot-reload path.
- Built-in widgets are ported first; the Lua API stays compatible so existing
  packages continue to load.

## 8. Search (`td-search`)

- Quick navigation indexes desktop items, mapped folders, dock entries, and
  installed applications.
- Everything integration talks to the Everything IPC window and merges results
  into the same ranked list.
- All indexing runs off the UI thread and publishes immutable snapshots.

## 9. Application shell (`td-app`)

- Composition root and message loop.
- Tray icon, tray menu, and balloon notifications.
- Global hotkeys for quick navigation, desktop passthrough, and floating dock.
- Message bus connecting render events, settings commands, media state, and
  widget updates.
- Lifecycle scheduling for display topology changes, Explorer restarts, and
  suspend/resume.

## 10. Taskbar hook (`hook-dll`)

- A minimal `cdylib` injected into Explorer.
- Shared memory carries per-taskbar appearance requests; named events wake the
  hook.
- The hook must remain dependency-light so it can be replaced during a hot
  reload without keeping Explorer locked for long.

## 11. Data and migration

- Data lives beside the executable for portable builds and in the package
  `LocalState` for MSIX builds.
- JSON settings and layouts are versioned; backup archives contain a manifest
  and are validated before restore.
- Legacy data import (previous C++ desktop organizer) is a dedicated milestone:
  read old layout/settings files, map them into the new domain model, and keep
  the original files as a rollback copy.

## 12. Testing

- `td-core` is the primary unit-test target: grid geometry, occupancy, hot-plug,
  offline pages, rule arbitration, volume clamping, persistence round-trips.
- Rendering and media crates get contract tests for safe API boundaries.
- Manual verification covers Explorer attachment, DPI changes, monitor hot-plug,
  OLE drag/drop, taskbar hook reloads, and MSIX/portable data migration.
