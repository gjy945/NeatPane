# NeatPane Roadmap

Each phase ends with a working, tested increment and a commit on `main`.

## Phase 0 — Workspace and domain core (this step)

Deliverables:

- Cargo workspace with eight crates.
- `td-core`: geometry, multi-monitor grid layout, occupancy, hot-plug,
  offline pages, eight wallpaper rules with priority arbitration, versioned
  JSON persistence, and unit tests.
- Architecture and roadmap documents.
- Windows CI for format, clippy, tests, and build.

Acceptance:

- `cargo test --workspace` passes.
- `cargo clippy --workspace --all-targets -- -D warnings` passes.
- `td-core` contains no `unsafe`.

## Phase 1 — Desktop host and renderer

Deliverables:

- `td-render` safe API: device, composition surface, frame callback, resize.
- `Progman`/`WorkerW` discovery and attachment below the icon layer.
- Re-attach after Explorer restart.
- Per-monitor V2 DPI, virtual-screen bounds, monitor hot-plug events.
- A visible placeholder grid rendered with Direct2D.

Acceptance:

- Overlay survives Explorer restart.
- Multi-monitor and mixed-DPI layouts match the virtual screen.
- The render crate is the only crate with Win32 `unsafe`.

## Phase 2 — Slint settings application

Deliverables:

- Slint `theme.slint` with light/dark tokens, 8/12 px radii, hairlines, shadows.
- Navigation shell, top search bar, rounded card sections.
- Wallpaper rule matrix, volume slider, monitor/grid preview components.
- View model and Rust command/event bridge.
- On-demand lifecycle: create on open, destroy on close, no resident Slint
  window or render thread.

Acceptance:

- Opening/closing settings repeatedly leaves no extra window or thread.
- Theme switching updates all controls without a restart.
- Rules and volume changes apply to the media layer immediately.

## Phase 3 — Desktop items and interaction

Deliverables:

- Shell desktop enumeration (icons, names, PIDLs, system items).
- Icon extraction and bitmap caching.
- Grid placement, persistence, page navigation, first/last page pins.
- Hit testing, marquee selection, keyboard navigation, rename.
- OLE drag/drop in and out, context menus, new-file menu.
- Desktop hide/restore and Explorer icon-layer toggling.

Acceptance:

- Desktop layout survives restart and monitor topology changes.
- Drag/drop works with Explorer and external applications.
- No Explorer icon duplication or z-order regressions.

## Phase 4 — Widgets

Deliverables:

- Collection, collection group, file categories, folder mapping, file group.
- Resize/move handles, scrolling, search, tabs, category filters.
- Widget context menus and persisted widget state.
- Widget preview and add-widget menu.

Acceptance:

- Every widget can be added, resized, moved, renamed, and removed.
- Layout/key migration preserves existing desktop content.

## Phase 5 — Lua platform

Deliverables:

- `td-lua` sandbox, quotas, permission model, package manager.
- Built-in widgets: analog/digital clock, month calendar, agenda, reminders,
  system monitor, media controls, sticky note, Pomodoro, RSS reader, quick
  launcher.
- Development hot reload and package validation.

Acceptance:

- Existing widget packages load through a compatibility layer.
- A failed reload keeps the last known good VM.

## Phase 6 — Media and wallpapers

Deliverables:

- libmpv worker, apply/pause/resume/stop, volume/mute, cover crop.
- Eight-rule engine wired to system state.
- Wallpaper store search, downloads, progress, HTML package extraction.
- WebView2 HTML wallpaper host created only while an HTML wallpaper is active.
- Wallpaper rotation and playback persistence.

Acceptance:

- Video and HTML wallpapers share the same rule decisions.
- Static/video wallpapers leave zero WebView2 processes.
- Restart restores the active wallpaper.

## Phase 7 — Search, dock, shell

Deliverables:

- Quick navigation with sections, search, app index, Everything IPC.
- Dock and floating dock, running-window previews, magnification, folder stacks.
- Tray menu, global hotkeys, desktop passthrough.
- Full data backup, restore, and migration.

Acceptance:

- Quick navigation launches items from every content source.
- Dock previews reflect live window state.
- Backup/restore round-trips layouts, settings, packages, and widget storage.

## Phase 8 — Taskbar hook

Deliverables:

- `hook-dll` with shared-memory protocol and per-taskbar appearance.
- Glass/acrylic styles, content theme, dynamic rules.
- Hot reload without leaving Explorer locked.

Acceptance:

- Explorer restart re-injects the hook cleanly.
- The hook can be replaced without restarting Explorer.

## Phase 9 — Packaging and release

Deliverables:

- Portable ZIP, MSIX, symbols, and release notes.
- Versioned artifacts and checksums.
- Microsoft Store identity and display names.
- License and third-party notices for libmpv, WebView2 loader, Slint, mlua.

Acceptance:

- Portable and MSIX builds start from a clean machine.
- Store package updates preserve the package identity.

## Windows pitfalls checklist

### `WorkerW` / `Progman` differences

- Windows 10 and 11 create different `WorkerW` hierarchies. Probe both
  `Progman` children and top-level `WorkerW` windows, and re-probe after
  Explorer restarts.
- Never assume a fixed child index. Match by window class and the presence of
  the `SHELLDLL_DefView` child.
- Keep `SWP_NOZORDER` on every position change; omitting it can bring the host
  above the icon layer.

### COM lifetimes

- Keep every COM pointer on the thread that created it.
- Do not hold raw pointers across an Explorer restart or device loss.
- Release Direct2D/D3D/DComp interfaces before the device; use RAII wrappers.
- `CoInitializeEx` should be balanced, and UI-thread COM should stay STA.

### DirectComposition and Direct2D

- Recreate device-dependent resources after device loss.
- Handle `D2DERR_RECREATE_TARGET` and `DXGI_ERROR_DEVICE_REMOVED`.
- Resize composition surfaces on DPI/monitor changes, not only window resize.
- Use premultiplied alpha for layered/transparent visuals.

### HTML wallpaper zero-copy

- Mount WebView2 as a child of the desktop layer below the icon layer.
- Map the wallpaper folder through a virtual host so relative css/js assets load.
- Create the WebView2 environment only while an HTML wallpaper is active; drop
  it when switching to static or video wallpapers.
- Never put the WebView2 host above the icon layer; use `SWP_NOZORDER` and
  explicit composition z-order.

### Drag and drop

- Register the OLE drop target on the correct thread and window.
- Forward `IContextMenu2/3` messages for shell menus.
- Rebind drag sources after every widget rebuild.

### Taskbar hook hot reload

- Keep `hook-dll` dependency-light.
- Preflight-check that Explorer is not holding the DLL before replacing it.
- Use a versioned shared-memory protocol and a named ready event.
- If the old hook is still loaded, require an Explorer restart for the first
  upgrade.

### DPI and multi-monitor

- Use per-monitor V2 awareness.
- Convert layout units at render time; never cache scaled pixels across DPI
  changes.
- Recompute page bounds when the virtual screen origin changes.

### MSIX and data

- The package identity (`identityName` / package family name) is immutable once
  published; only display names can change safely.
- Migrate portable and `LocalState` data with copy-on-write semantics, and keep
  the old files for rollback.
- Validate backup manifests before replacing live data.
