# 清序桌面 · NeatPane

A modern Windows desktop organizer written in Rust.

NeatPane replaces the Explorer icon layer with a custom Direct2D / Direct3D 11 /
DirectComposition surface, organizes desktop items into multi-monitor grid pages
and widgets, and ships a native Slint settings application that is created on
demand and destroyed when closed.

## Status

Early Rust rewrite. The workspace, pure domain model, architecture, and roadmap
are in place. Phase 1 attaches to the Explorer desktop, renders one transparent
Direct2D page grid per monitor through DirectComposition, follows per-monitor
DPI, and recovers from Explorer restarts and device loss. Phase 3 now enumerates
the user and public Desktop folders, places items on a per-monitor grid, loads
their real shell icons, hides the Explorer icon layer and handles hover, click
selection, double-click open, drag-to-move, and a right-click menu with open,
new folder, tidy, refresh and exit, plus show in folder, properties and rename on
items. Item positions are
saved to `%APPDATA%\NeatPane\item-layout.json` so later runs keep the layout
stable when files are added. Feature crates are migrated step by step, with each
step committed.

The scene refreshes every three seconds: files created or deleted on the desktop
appear or disappear without restarting NeatPane, and saved positions are kept.
Desktop folders are resolved through the shell, so redirected profiles and
OneDrive desktops are enumerated correctly. `--search` ranks desktop items,
Start-menu applications and optional Everything results. The Lua sandbox can
run first-party widget packages (`--widget widgets/clock`), and the desktop
shows a live clock card in the reserved bottom row of the primary monitor. Settings are saved
to `%APPDATA%\NeatPane\settings.json` when the settings window closes. The
desktop session adds a tray icon (Settings / Exit) and a `Ctrl+Alt+N` settings hotkey, and a named mutex prevents a
second takeover process. A portable package with the host, hook DLL and widgets
is produced by `scripts/package.ps1`.

## Build

Requirements: Rust stable (MSVC toolchain), Visual Studio 2022 Build Tools, and
the Windows 10 SDK.

```powershell
cargo build --workspace
cargo test --workspace
```

The host binary is `target\debug\neatpane.exe`:

```powershell
cargo run -p td-app                  # take over the desktop item layer
cargo run -p td-app -- --settings    # Slint settings window
cargo run -p td-app -- --once        # attach, present one frame, exit
cargo run -p td-app -- --seconds 10  # bounded takeover, restores icons on exit
cargo run -p td-app -- --restore-icons # recover after a forced termination
cargo run -p td-app -- --search code # search desktop items, apps and Everything
cargo run -p td-app -- --widget widgets/clock # render one widget frame
cargo run -p td-app -- --import-legacy <portable-dir> # import TidyDesktop data
```

## Workspace

| Crate | Responsibility |
| --- | --- |
| `td-core` | Pure domain model: monitors, grid pages, wallpaper rules, persistence. No `unsafe`. |
| `td-render` | Direct2D / D3D11 / DirectComposition, desktop host attachment, DPI and monitor hot-plug. |
| `td-media` | libmpv video wallpapers, async wallpaper store search and downloads. |
| `td-lua` | mlua sandbox and widget package runtime. |
| `td-search` | Quick navigation, application indexing, Everything integration. |
| `td-settings-ui` | Slint settings UI, design tokens, and view models with an on-demand lifecycle. |
| `td-app` | Process composition, tray, global hotkeys, message bus, lifecycle. |
| `hook-dll` | Minimal taskbar hook DLL. |

See [docs/architecture.md](docs/architecture.md) and
[docs/roadmap.md](docs/roadmap.md).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
