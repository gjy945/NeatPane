# NeatPane taskbar hook DLL

`NeatPaneTaskbarHook.dll` is injected into Explorer by the host application
(`crates/np-app/src/dock_settings.rs`) with a `WH_CALLWNDPROC` hook. It installs
a XAML diagnostics TAP, subclasses `Shell_TrayWnd` / `Shell_SecondaryTrayWnd`
and applies the glass/acrylic backdrop and taskbar content theme described by
the shared-memory protocol (`crates/np-app/src/taskbar_hook_protocol.rs`,
version 5).

## Why part of this crate is C++

The TAP is a C++/WinRT program: it implements WinRT runtime classes deriving
from `XamlCompositionBrushBase` (custom Gaussian blur + tint brush), watches the
Explorer visual tree through `IVisualTreeService3`, and uses the C++/WinRT
`implements<>` machinery for the diagnostics callback and class factory.

`windows-rs` does not project the XAML namespaces and cannot implement WinRT
runtime classes that derive from XAML base classes, so this file is kept as the
original C++/WinRT implementation (`cpp/taskbar_hook.cpp`, GPL-3.0-only,
derived from TranslucentTB) and compiled into the Rust cdylib by `build.rs`.
Everything else — protocol layout, host controller, injection, status polling —
is Rust.

The C++ sources are used verbatim apart from the DLL entry point: `DllMain`
moved to `src/lib.rs` so the Rust linker owns the entry, and it forwards
`DLL_PROCESS_ATTACH` to `NeatPaneHookDllAttach`. `DllGetClassObject` is exported
with a linker `/EXPORT` because the Windows headers declare it without
`dllexport`.

## Building

This crate is its own workspace so it can link the static CRT (Explorer does
not guarantee the Visual C++ redistributable). Build it from this directory:

```powershell
cargo build --release
```

`scripts/package.ps1` builds it with `--target-dir <repo>/target` and copies
`hook_dll.dll` to `NeatPaneTaskbarHook.dll`.

`build.rs` locates the newest installed Windows SDK that contains the C++/WinRT
projections (`Include/<version>/cppwinrt`), the ABI interop headers
(`Include/<version>/winrt`) and `windowsapp.lib`. Set
`NEATPANE_WINDOWS_SDK_DIR` to override the SDK root.
