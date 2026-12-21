use std::path::{Path, PathBuf};

fn copy_tree(source: &Path, target: &Path) {
    let Ok(entries) = std::fs::read_dir(source) else {
        return;
    };
    if std::fs::create_dir_all(target).is_err() {
        return;
    }
    for entry in entries.flatten() {
        let source_path = entry.path();
        let target_path = target.join(entry.file_name());
        if source_path.is_dir() {
            copy_tree(&source_path, &target_path);
        } else {
            let _ = std::fs::copy(&source_path, &target_path);
        }
    }
}

/// Mirrors the runtime data shipped next to the executable (`lang/` and
/// `data/web-settings/`) into the cargo profile directory so debug runs can
/// load the settings page and translations without a packaging step.
fn stage_runtime_assets(manifest_dir: &Path) {
    let Some(workspace_dir) = manifest_dir.parent().and_then(Path::parent) else {
        return;
    };
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "debug".to_owned());
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_dir.join("target"));
    let profile_dir = target_dir.join(profile);

    let lang_source = workspace_dir.join("lang");
    println!("cargo:rerun-if-changed={}", lang_source.display());
    copy_tree(&lang_source, &profile_dir.join("lang"));

    let web_source = workspace_dir.join("assets").join("web-settings");
    println!("cargo:rerun-if-changed={}", web_source.display());
    copy_tree(&web_source, &profile_dir.join("data").join("web-settings"));

    // The About/status bar reads version.json next to the executable; stage it
    // so debug runs do not report v0.0.0.0.
    let version_source = workspace_dir.join("version.json");
    println!("cargo:rerun-if-changed={}", version_source.display());
    let _ = std::fs::copy(&version_source, profile_dir.join("version.json"));
}

/// Locates the Windows SDK resource compiler. Embedding the icon is a
/// best-effort step: machines without the SDK still build, just without the
/// Explorer icon.
fn find_rc_exe() -> Option<PathBuf> {
    if let Some(rc) = std::env::var_os("RC") {
        let path = PathBuf::from(rc);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(program_files) = std::env::var_os("ProgramFiles(x86)") {
        let bin = Path::new(&program_files)
            .join("Windows Kits")
            .join("10")
            .join("bin");
        if let Ok(entries) = std::fs::read_dir(&bin) {
            let mut versions: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
            versions.sort();
            for version in versions.into_iter().rev() {
                let rc = version.join("x64").join("rc.exe");
                if rc.is_file() {
                    return Some(rc);
                }
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let rc = dir.join("rc.exe");
            if rc.is_file() {
                return Some(rc);
            }
        }
    }
    None
}

/// Compiles `assets/icons/app_icon.rc` and links the resulting `.res` into the
/// binary so Explorer, the taskbar and Alt+Tab see the NeatPane icon even
/// before the app calls `WM_SETICON`.
fn embed_exe_icon(manifest_dir: &Path) {
    let icons_dir = manifest_dir.join("assets").join("icons");
    let rc_file = icons_dir.join("app_icon.rc");
    println!("cargo:rerun-if-changed={}", rc_file.display());
    println!(
        "cargo:rerun-if-changed={}",
        icons_dir.join("icon.ico").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        icons_dir.join("icon_small.ico").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        icons_dir.join("app.manifest").display()
    );

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; exe icon will not be embedded");
        return;
    };
    let Some(out_dir) = std::env::var_os("OUT_DIR") else {
        return;
    };
    let res_file = Path::new(&out_dir).join("app_icon.res");
    let status = std::process::Command::new(&rc_exe)
        .current_dir(&icons_dir)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status();
    match status {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg-bins={}", res_file.display());
        }
        Ok(status) => {
            println!("cargo:warning=rc.exe failed ({status}); exe icon will not be embedded")
        }
        Err(error) => {
            println!("cargo:warning=failed to run rc.exe ({error}); exe icon will not be embedded");
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // 设置窗口的 Slint 界面：编译期生成 Rust 代码，运行时零解析开销。
    slint_build::compile("ui/main.slint").expect("slint build failed");
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let vendor_dir = std::path::Path::new(&manifest_dir)
        .join("vendor")
        .join("webview2_sdk");
    println!("cargo:rustc-link-search=native={}", vendor_dir.display());
    println!("cargo:rustc-link-lib=static=WebView2LoaderStatic");
    println!("cargo:rustc-link-lib=advapi32");

    stage_runtime_assets(Path::new(&manifest_dir));
    embed_exe_icon(Path::new(&manifest_dir));
}
