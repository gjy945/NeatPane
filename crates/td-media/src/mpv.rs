//! Minimal libmpv FFI.
//!
//! The library is loaded at runtime with `libloading`, so a build never
//! requires the mpv import library. The worker thread owns the handle; no
//! mpv call is made from the UI thread.

use std::ffi::{c_char, c_int, c_void, CString};
use std::path::Path;

use libloading::Library;

use crate::worker::{MediaBackend, MediaError};

#[cfg(windows)]
const MPV_CANDIDATES: &[&str] = &["mpv-2.dll", "libmpv-2.dll"];
#[cfg(not(windows))]
const MPV_CANDIDATES: &[&str] = &["libmpv.so.2", "libmpv.so", "libmpv.dylib"];

type MpvHandle = *mut c_void;
type MpvCreate = unsafe extern "C" fn() -> MpvHandle;
type MpvInitialize = unsafe extern "C" fn(MpvHandle) -> c_int;
type MpvDestroy = unsafe extern "C" fn(MpvHandle);
type MpvCommand = unsafe extern "C" fn(MpvHandle, *const *const c_char) -> c_int;
type MpvSetPropertyString = unsafe extern "C" fn(MpvHandle, *const c_char, *const c_char) -> c_int;

struct MpvLibrary {
    // Kept alive for as long as the function pointers are used.
    _library: Library,
    create: MpvCreate,
    initialize: MpvInitialize,
    destroy: MpvDestroy,
    command: MpvCommand,
    set_property_string: MpvSetPropertyString,
}

impl MpvLibrary {
    fn load() -> Result<Self, MediaError> {
        let mut last_error = String::from("no libmpv candidates were tried");

        for candidate in MPV_CANDIDATES {
            // SAFETY: loading a dynamic library executes its initialization
            // code. NeatPane ships mpv next to the executable; callers that
            // supply their own copy are responsible for trusting it.
            let library = match unsafe { Library::new(candidate) } {
                Ok(library) => library,
                Err(error) => {
                    last_error = format!("{candidate}: {error}");
                    continue;
                }
            };

            // SAFETY: these are the documented libmpv C entry points; each
            // symbol is copied out while `library` is still alive.
            let create = unsafe {
                library
                    .get::<MpvCreate>(b"mpv_create")
                    .map(|symbol| *symbol)
            };
            let initialize = unsafe {
                library
                    .get::<MpvInitialize>(b"mpv_initialize")
                    .map(|symbol| *symbol)
            };
            let destroy = unsafe {
                library
                    .get::<MpvDestroy>(b"mpv_destroy")
                    .map(|symbol| *symbol)
            };
            let command = unsafe {
                library
                    .get::<MpvCommand>(b"mpv_command")
                    .map(|symbol| *symbol)
            };
            let set_property_string = unsafe {
                library
                    .get::<MpvSetPropertyString>(b"mpv_set_property_string")
                    .map(|symbol| *symbol)
            };

            match (create, initialize, destroy, command, set_property_string) {
                (Ok(create), Ok(initialize), Ok(destroy), Ok(command), Ok(set_property_string)) => {
                    return Ok(Self {
                        _library: library,
                        create,
                        initialize,
                        destroy,
                        command,
                        set_property_string,
                    });
                }
                (create, initialize, destroy, command, set_property_string) => {
                    let missing = [
                        ("mpv_create", create.is_err()),
                        ("mpv_initialize", initialize.is_err()),
                        ("mpv_destroy", destroy.is_err()),
                        ("mpv_command", command.is_err()),
                        ("mpv_set_property_string", set_property_string.is_err()),
                    ]
                    .into_iter()
                    .filter_map(|(name, missing)| missing.then_some(name))
                    .collect::<Vec<_>>()
                    .join(", ");
                    last_error = format!("{candidate}: missing symbols: {missing}");
                }
            }
        }

        Err(MediaError::BackendUnavailable(last_error))
    }
}

/// libmpv-backed [`MediaBackend`].
pub struct MpvBackend {
    library: MpvLibrary,
    handle: MpvHandle,
}

// SAFETY: the handle is created on the media worker thread and is only ever
// touched through `&mut self` on that same thread. Moving the backend into the
// worker is safe; sharing it between threads is not.
unsafe impl Send for MpvBackend {}

impl MpvBackend {
    /// Loads libmpv and creates an initialized player handle.
    pub fn open() -> Result<Self, MediaError> {
        let library = MpvLibrary::load()?;
        // SAFETY: the symbol has the documented mpv_create signature.
        let handle = unsafe { (library.create)() };
        if handle.is_null() {
            return Err(MediaError::BackendUnavailable(
                "mpv_create returned a null handle".into(),
            ));
        }
        // SAFETY: `handle` was just created by mpv_create and is initialized
        // exactly once.
        let status = unsafe { (library.initialize)(handle) };
        if status < 0 {
            // SAFETY: the handle is valid and is destroyed exactly once here.
            unsafe { (library.destroy)(handle) };
            return Err(MediaError::Command(status));
        }
        Ok(Self { library, handle })
    }

    fn command(&self, args: &[&str]) -> Result<(), MediaError> {
        let strings = args
            .iter()
            .map(|argument| CString::new(*argument))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| MediaError::InvalidValue)?;
        let mut pointers = strings
            .iter()
            .map(|argument| argument.as_ptr())
            .collect::<Vec<_>>();
        pointers.push(std::ptr::null());
        // SAFETY: `pointers` is a NULL-terminated array of valid C strings
        // that outlives the call.
        let status = unsafe { (self.library.command)(self.handle, pointers.as_ptr()) };
        if status < 0 {
            Err(MediaError::Command(status))
        } else {
            Ok(())
        }
    }

    fn set_property(&self, name: &str, value: &str) -> Result<(), MediaError> {
        let name = CString::new(name).map_err(|_| MediaError::InvalidValue)?;
        let value = CString::new(value).map_err(|_| MediaError::InvalidValue)?;
        // SAFETY: both C strings are valid and NUL-terminated; the handle is
        // owned by this backend.
        let status = unsafe {
            (self.library.set_property_string)(self.handle, name.as_ptr(), value.as_ptr())
        };
        if status < 0 {
            Err(MediaError::Command(status))
        } else {
            Ok(())
        }
    }
}

impl MediaBackend for MpvBackend {
    fn load(&mut self, path: &Path) -> Result<(), MediaError> {
        let path = path.to_string_lossy();
        self.command(&["loadfile", path.as_ref()])?;
        self.set_property("pause", "no")
    }

    fn pause(&mut self, paused: bool) {
        let _ = self.set_property("pause", if paused { "yes" } else { "no" });
    }

    fn stop(&mut self) -> Result<(), MediaError> {
        self.command(&["stop"])
    }

    fn set_volume(&mut self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0) * 100.0;
        let _ = self.set_property("volume", &format!("{volume:.1}"));
    }

    fn set_muted(&mut self, muted: bool) {
        let _ = self.set_property("mute", if muted { "yes" } else { "no" });
    }
}

impl Drop for MpvBackend {
    fn drop(&mut self) {
        // SAFETY: the handle was created once and has not been destroyed.
        unsafe { (self.library.destroy)(self.handle) };
    }
}
