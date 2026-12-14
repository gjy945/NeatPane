//! Sandboxed Lua execution.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use mlua::{FromLua, HookTriggers, IntoLuaMulti, Lua, LuaOptions, StdLib, Value, VmState};
use thiserror::Error;

/// Per-script resource limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxLimits {
    /// Maximum number of VM instructions a single chunk may execute.
    pub max_instructions: u64,
    /// Maximum Lua heap size in bytes.
    pub max_memory_bytes: usize,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        Self {
            max_instructions: 5_000_000,
            max_memory_bytes: 32 * 1024 * 1024,
        }
    }
}

/// Host services exposed to a widget as `neatpane.*`.
pub trait WidgetHost: Send + Sync {
    /// Writes a line to the application log.
    fn log(&self, message: &str);
    /// Reads a widget-scoped setting.
    fn storage_get(&self, key: &str) -> Option<String>;
    /// Writes a widget-scoped setting.
    fn storage_set(&self, key: &str, value: &str);
}

/// A host that discards every call.
#[derive(Debug, Default)]
pub struct NullHost;

impl WidgetHost for NullHost {
    fn log(&self, _message: &str) {}

    fn storage_get(&self, _key: &str) -> Option<String> {
        None
    }

    fn storage_set(&self, _key: &str, _value: &str) {}
}

/// Sandbox execution errors.
#[derive(Debug, Error)]
pub enum LuaSandboxError {
    /// The Lua state could not be created or configured.
    #[error("Lua initialization failed: {0}")]
    Init(String),
    /// The script raised a Lua error.
    #[error("Lua runtime error: {0}")]
    Runtime(String),
    /// The instruction budget was exhausted.
    #[error("the instruction budget was exceeded")]
    InstructionBudget,
    /// The memory limit was exhausted.
    #[error("the memory limit was exceeded: {0}")]
    Memory(String),
}

/// A Lua state restricted to the widget API.
pub struct LuaSandbox {
    lua: Lua,
    limits: SandboxLimits,
}

impl LuaSandbox {
    /// Creates a fresh Lua state with the widget host API installed.
    pub fn new(limits: SandboxLimits, host: Arc<dyn WidgetHost>) -> Result<Self, LuaSandboxError> {
        let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::default())
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;
        lua.set_memory_limit(limits.max_memory_bytes)
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;

        let globals = lua.globals();
        for name in [
            "os", "io", "package", "debug", "dofile", "loadfile", "require",
        ] {
            globals
                .set(name, Value::Nil)
                .map_err(|error| LuaSandboxError::Init(error.to_string()))?;
        }

        let api = lua
            .create_table()
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;

        let log_host = host.clone();
        let log = lua
            .create_function(move |_, message: String| {
                log_host.log(&message);
                Ok(())
            })
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;
        api.set("log", log)
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;

        let get_host = host.clone();
        let storage_get = lua
            .create_function(move |_, key: String| Ok(get_host.storage_get(&key)))
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;
        api.set("storage_get", storage_get)
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;

        let set_host = host;
        let storage_set = lua
            .create_function(move |_, (key, value): (String, String)| {
                set_host.storage_set(&key, &value);
                Ok(())
            })
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;
        api.set("storage_set", storage_set)
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;

        globals
            .set("neatpane", api)
            .map_err(|error| LuaSandboxError::Init(error.to_string()))?;

        Ok(Self { lua, limits })
    }

    /// Returns the underlying Lua state for compatibility APIs.
    pub(crate) fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Returns the configured limits.
    #[must_use]
    pub fn limits(&self) -> SandboxLimits {
        self.limits
    }

    /// Executes a chunk for its side effects.
    pub fn run(&self, script: &str) -> Result<(), LuaSandboxError> {
        self.install_hook()?;
        let result = self.lua.load(script).exec();
        self.lua.remove_hook();
        map_result(result)
    }

    /// Executes a chunk and converts its return value.
    pub fn eval<T: FromLua>(&self, script: &str) -> Result<T, LuaSandboxError> {
        self.install_hook()?;
        let result = self.lua.load(script).eval::<T>();
        self.lua.remove_hook();
        map_result(result)
    }

    /// Calls a global Lua function and converts its return value.
    pub fn call<R: FromLua, A: IntoLuaMulti>(
        &self,
        name: &str,
        args: A,
    ) -> Result<R, LuaSandboxError> {
        self.install_hook()?;
        let result = (|| {
            let function: mlua::Function = self.lua.globals().get(name)?;
            function.call::<R>(args)
        })();
        self.lua.remove_hook();
        map_result(result)
    }

    fn install_hook(&self) -> Result<(), LuaSandboxError> {
        let executed = Arc::new(AtomicU64::new(0));
        let limit = self.limits.max_instructions;
        let counter = executed;
        self.lua
            .set_hook(
                HookTriggers::new().every_nth_instruction(1_000),
                move |_, _| {
                    let executed = counter.fetch_add(1_000, Ordering::Relaxed) + 1_000;
                    if executed > limit {
                        Err(mlua::Error::runtime("instruction budget exceeded"))
                    } else {
                        Ok(VmState::Continue)
                    }
                },
            )
            .map_err(|error| LuaSandboxError::Runtime(error.to_string()))
    }
}

fn map_result<T>(result: mlua::Result<T>) -> Result<T, LuaSandboxError> {
    match result {
        Ok(value) => Ok(value),
        Err(mlua::Error::RuntimeError(message))
            if message.contains("instruction budget exceeded") =>
        {
            Err(LuaSandboxError::InstructionBudget)
        }
        Err(mlua::Error::MemoryError(message)) => Err(LuaSandboxError::Memory(message)),
        Err(error) => Err(LuaSandboxError::Runtime(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct RecordingHost {
        logs: Mutex<Vec<String>>,
        storage: Mutex<HashMap<String, String>>,
    }

    impl WidgetHost for RecordingHost {
        fn log(&self, message: &str) {
            self.logs
                .lock()
                .expect("log lock")
                .push(message.to_string());
        }

        fn storage_get(&self, key: &str) -> Option<String> {
            self.storage.lock().expect("storage lock").get(key).cloned()
        }

        fn storage_set(&self, key: &str, value: &str) {
            self.storage
                .lock()
                .expect("storage lock")
                .insert(key.to_string(), value.to_string());
        }
    }

    fn sandbox(limits: SandboxLimits) -> (LuaSandbox, Arc<RecordingHost>) {
        let host = Arc::new(RecordingHost::default());
        let sandbox = LuaSandbox::new(limits, host.clone()).expect("create the Lua sandbox");
        (sandbox, host)
    }

    #[test]
    fn runs_a_script_and_calls_the_host_api() {
        let (sandbox, host) = sandbox(SandboxLimits::default());
        sandbox
            .run(r#"neatpane.log("hello"); neatpane.storage_set("theme", "dark")"#)
            .expect("run");
        assert_eq!(host.logs.lock().expect("log lock").as_slice(), ["hello"]);
        assert_eq!(
            host.storage
                .lock()
                .expect("storage lock")
                .get("theme")
                .map(String::as_str),
            Some("dark")
        );
    }

    #[test]
    fn dangerous_globals_are_removed() {
        let (sandbox, _) = sandbox(SandboxLimits::default());
        sandbox
            .run(
                r#"
                if os ~= nil then error("os is available") end
                if io ~= nil then error("io is available") end
                if package ~= nil then error("package is available") end
                if debug ~= nil then error("debug is available") end
                "#,
            )
            .expect("run");
        assert!(sandbox.eval::<bool>("return os == nil").expect("eval"));
    }

    #[test]
    fn storage_reads_back_through_the_host() {
        let (sandbox, _) = sandbox(SandboxLimits::default());
        sandbox
            .run(r#"neatpane.storage_set("k", "v")"#)
            .expect("run");
        let value: String = sandbox
            .eval(r#"return neatpane.storage_get("k")"#)
            .expect("eval");
        assert_eq!(value, "v");
    }

    #[test]
    fn calls_global_functions_with_arguments() {
        let (sandbox, _) = sandbox(SandboxLimits::default());
        sandbox
            .run(r#"function greet(name) return "hello " .. name end"#)
            .expect("run");
        let greeting: String = sandbox.call("greet", "widget").expect("call");
        assert_eq!(greeting, "hello widget");
        assert!(sandbox.call::<String, _>("missing", ()).is_err());
    }

    #[test]
    fn instruction_budget_stops_infinite_loops() {
        let (sandbox, _) = sandbox(SandboxLimits {
            max_instructions: 10_000,
            max_memory_bytes: 4 * 1024 * 1024,
        });
        let error = sandbox.run("while true do end").expect_err("budget error");
        assert!(matches!(error, LuaSandboxError::InstructionBudget));
    }
}
