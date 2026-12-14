//! Per-widget Lua runtime instances.
//!
//! A runtime loads a validated package entry once and calls its `render(now)`
//! function on demand. Widgets return plain text lines, which keeps the first
//! runtime slice renderer-agnostic; the desktop widget cards consume the same
//! structure later.

use std::sync::Arc;

use mlua::Table;
use thiserror::Error;

use crate::package::{PackageError, WidgetPackage};
use crate::sandbox::{LuaSandbox, LuaSandboxError, SandboxLimits, WidgetHost};

const MAX_LINES: usize = 20;
const MAX_LINE_CHARS: usize = 200;

/// One frame produced by a widget.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WidgetRender {
    /// Card title from the manifest.
    pub title: String,
    /// Text lines, trimmed to a safe size.
    pub lines: Vec<String>,
}

/// Errors raised while loading or rendering a widget.
#[derive(Debug, Error)]
pub enum WidgetRuntimeError {
    /// The package could not be opened or read.
    #[error("widget package error: {0}")]
    Package(#[from] PackageError),
    /// The sandbox rejected the script or exceeded a limit.
    #[error("widget sandbox error: {0}")]
    Sandbox(#[from] LuaSandboxError),
    /// `render` returned something other than `{ lines = { ... } }`.
    #[error("invalid widget render result: {0}")]
    Render(String),
}

/// A widget instance backed by its own Lua state.
pub struct WidgetRuntime {
    sandbox: LuaSandbox,
    title: String,
}

impl WidgetRuntime {
    /// Loads a package entry script and keeps the Lua state for later frames.
    pub fn new(
        package: &WidgetPackage,
        host: Arc<dyn WidgetHost>,
        limits: SandboxLimits,
    ) -> Result<Self, WidgetRuntimeError> {
        let sandbox = LuaSandbox::new(limits, host)?;
        sandbox.run(&package.script()?)?;
        Ok(Self {
            sandbox,
            title: package.manifest().name.clone(),
        })
    }

    /// Returns the widget title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Calls `render(now)` and converts its table into a frame.
    pub fn render(&self, now: &str) -> Result<WidgetRender, WidgetRuntimeError> {
        let table: Table = self.sandbox.call("render", now)?;
        let lines = table
            .get::<Vec<String>>("lines")
            .map_err(|error| WidgetRuntimeError::Render(error.to_string()))?;

        let lines = lines
            .into_iter()
            .take(MAX_LINES)
            .map(|line| line.chars().take(MAX_LINE_CHARS).collect())
            .collect();
        Ok(WidgetRender {
            title: self.title.clone(),
            lines,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::WidgetRuntime;
    use crate::sandbox::{NullHost, SandboxLimits};
    use crate::WidgetPackage;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn make_package(script: &str) -> (std::path::PathBuf, WidgetPackage) {
        let root = std::env::temp_dir().join(format!(
            "neatpane-widget-runtime-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        std::fs::write(
            root.join("manifest.json"),
            r#"{"id":"clock","name":"Clock","version":"1.0.0","entry":"main.lua"}"#,
        )
        .expect("manifest");
        std::fs::write(root.join("main.lua"), script).expect("script");
        let package = WidgetPackage::open(&root).expect("package");
        (root, package)
    }

    #[test]
    fn renders_lines_and_caps_their_size() {
        let (root, package) = make_package(
            r#"
            function render(now)
              return { lines = { "Now: " .. now, string.rep("x", 500) } }
            end
            "#,
        );
        let runtime = WidgetRuntime::new(&package, Arc::new(NullHost), SandboxLimits::default())
            .expect("runtime");
        let frame = runtime.render("12:00").expect("render");
        assert_eq!(frame.title, "Clock");
        assert_eq!(frame.lines[0], "Now: 12:00");
        assert_eq!(frame.lines[1].chars().count(), 200);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn missing_or_invalid_render_is_an_error() {
        let (root, package) = make_package("local value = 1");
        let runtime = WidgetRuntime::new(&package, Arc::new(NullHost), SandboxLimits::default())
            .expect("runtime");
        assert!(runtime.render("12:00").is_err());
        std::fs::remove_dir_all(root).expect("cleanup");

        let (root, package) = make_package(r#"function render() return { lines = "no" } end"#);
        let runtime = WidgetRuntime::new(&package, Arc::new(NullHost), SandboxLimits::default())
            .expect("runtime");
        assert!(runtime.render("12:00").is_err());
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn host_storage_survives_between_frames() {
        let root = std::env::temp_dir().join(format!(
            "neatpane-widget-runtime-storage-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        std::fs::write(
            root.join("manifest.json"),
            r#"{"id":"note","name":"Note","version":"1.0.0","entry":"main.lua"}"#,
        )
        .expect("manifest");
        std::fs::write(
            root.join("main.lua"),
            r#"
            function render(now)
              local last = neatpane.storage_get("last")
              neatpane.storage_set("last", now)
              return { lines = { last or "first" } }
            end
            "#,
        )
        .expect("script");
        let package = WidgetPackage::open(&root).expect("package");
        let runtime = WidgetRuntime::new(
            &package,
            Arc::new(RecordingHost::default()),
            SandboxLimits::default(),
        )
        .expect("runtime");
        assert_eq!(runtime.render("12:00").expect("first").lines[0], "first");
        assert_eq!(runtime.render("12:01").expect("second").lines[0], "12:00");
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[derive(Default)]
    struct RecordingHost {
        storage: std::sync::Mutex<std::collections::HashMap<String, String>>,
    }

    impl crate::WidgetHost for RecordingHost {
        fn log(&self, _message: &str) {}

        fn storage_get(&self, key: &str) -> Option<String> {
            self.storage.lock().expect("storage lock").get(key).cloned()
        }

        fn storage_set(&self, key: &str, value: &str) {
            self.storage
                .lock()
                .expect("storage lock")
                .insert(key.to_owned(), value.to_owned());
        }
    }
}
