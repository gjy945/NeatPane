//! Builds the vendored C++/WinRT taskbar TAP into the Rust cdylib.
//!
//! The Windows SDK ships the C++/WinRT projections (`Include/<ver>/cppwinrt`)
//! and the ABI interop headers (`Include/<ver>/winrt`), so no projection
//! generation step is needed. The DLL is linked with the static CRT (like the
//! legacy hook) so Explorer does not need the Visual C++ redistributable.

use std::env;
use std::path::{Path, PathBuf};

fn version_key(name: &str) -> Vec<u32> {
    name.split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect()
}

fn sdk_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(explicit) = env::var("NEATPANE_WINDOWS_SDK_DIR") {
        if !explicit.is_empty() {
            roots.push(PathBuf::from(explicit));
        }
    }
    if let Ok(dir) = env::var("WindowsSdkDir") {
        if !dir.is_empty() {
            roots.push(PathBuf::from(dir));
        }
    }
    for variable in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Ok(base) = env::var(variable) {
            roots.push(Path::new(&base).join("Windows Kits").join("10"));
        }
    }
    roots
}

/// Picks the newest SDK that has the C++/WinRT projection, ABI interop
/// headers and the `windowsapp` import library.
fn find_sdk() -> Option<(PathBuf, PathBuf)> {
    let mut best: Option<(Vec<u32>, PathBuf, PathBuf)> = None;
    for root in sdk_roots() {
        let include_root = root.join("Include");
        let lib_root = root.join("Lib");
        let Ok(entries) = std::fs::read_dir(&include_root) else {
            continue;
        };
        for entry in entries.flatten() {
            let version = entry.file_name().to_string_lossy().into_owned();
            let include_dir = entry.path();
            let complete = include_dir
                .join("cppwinrt")
                .join("winrt")
                .join("base.h")
                .is_file()
                && include_dir
                    .join("winrt")
                    .join("windows.graphics.effects.interop.h")
                    .is_file()
                && include_dir.join("um").join("xamlOM.h").is_file()
                && lib_root
                    .join(&version)
                    .join("um")
                    .join("x64")
                    .join("windowsapp.lib")
                    .is_file();
            if !complete {
                continue;
            }
            let key = version_key(&version);
            if best
                .as_ref()
                .is_none_or(|(best_key, _, _)| key > *best_key)
            {
                best = Some((key, include_dir, root.join("Lib").join(&version)));
            }
        }
    }
    best.map(|(_, include_dir, lib_dir)| (include_dir, lib_dir))
}

fn main() {
    println!("cargo:rerun-if-changed=cpp/taskbar_hook.cpp");
    println!("cargo:rerun-if-changed=cpp/taskbar_hook_protocol.h");
    println!("cargo:rerun-if-changed=cpp/taskview_visibility.h");
    println!("cargo:rerun-if-env-changed=NEATPANE_WINDOWS_SDK_DIR");

    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("x86_64") {
        panic!("hook-dll currently targets x86_64 Windows only");
    }

    let Some((include_dir, lib_dir)) = find_sdk() else {
        panic!(
            "Windows SDK with C++/WinRT projections was not found; install the \
             Windows 10/11 SDK or set NEATPANE_WINDOWS_SDK_DIR"
        );
    };

    println!(
        "cargo:rustc-link-search=native={}",
        lib_dir.join("um").join("x64").display()
    );
    println!(
        "cargo:rustc-link-search=native={}",
        lib_dir.join("ucrt").join("x64").display()
    );
    for library in [
        "comctl32",
        "d2d1",
        "dxguid",
        "ole32",
        "runtimeobject",
        "user32",
        "windowsapp",
    ] {
        println!("cargo:rustc-link-lib={library}");
    }
    // `DllGetClassObject` is declared by the Windows headers without
    // `dllexport`, so export it at link time (the legacy DLL used a .def).
    println!("cargo:rustc-cdylib-link-arg=/EXPORT:DllGetClassObject");

    // The build script may run outside a Visual Studio developer prompt, so
    // take cl.exe and its INCLUDE/LIB environment from the installed
    // toolchain explicitly.
    let target = env::var("TARGET").unwrap_or_default();
    let tool = cc::windows_registry::find_tool(&target, "cl.exe")
        .expect("MSVC cl.exe was not found; install Visual C++ build tools");
    let mut build = cc::Build::new();
    build.compiler(tool.path());
    for (key, value) in tool.get_envs() {
        build.env(key, value);
    }
    build
        .cpp(true)
        .std("c++20")
        .file("cpp/taskbar_hook.cpp")
        .include("cpp")
        .include(include_dir.join("cppwinrt"))
        .include(include_dir.join("winrt"))
        .include(include_dir.join("um"))
        .include(include_dir.join("shared"))
        .include(include_dir.join("ucrt"))
        .define("UNICODE", None)
        .define("_UNICODE", None)
        .define("NOMINMAX", None)
        .define("WIN32_LEAN_AND_MEAN", None)
        .define("_CRT_SECURE_NO_WARNINGS", None)
        .define("WINVER", "0x0A00")
        .define("_WIN32_WINNT", "0x0A00")
        .define("WINRT_NO_MODULE_LOCK", None)
        // Static CRT: the DLL runs inside Explorer, where the Visual C++
        // redistributable is not guaranteed to be present.
        .static_crt(true)
        .warnings(false)
        .flag_if_supported("/EHsc")
        .flag_if_supported("/utf-8")
        .flag_if_supported("/permissive-");
    build.compile("neatpane_taskbar_hook_cpp");
}
