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
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // 设置窗口的 Slint 界面：编译期生成 Rust 代码，运行时零解析开销。
    slint_build::compile("ui/settings.slint").expect("slint build failed");
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let vendor_dir = std::path::Path::new(&manifest_dir)
        .join("vendor")
        .join("webview2_sdk");
    println!("cargo:rustc-link-search=native={}", vendor_dir.display());
    println!("cargo:rustc-link-lib=static=WebView2LoaderStatic");
    println!("cargo:rustc-link-lib=advapi32");

    stage_runtime_assets(Path::new(&manifest_dir));
}
