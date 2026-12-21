//! Port of the legacy `src/crashlog.h`.
//!
//! Uses dbghelp.dll to capture unhandled exceptions and write stack traces to
//! `crashdumps\crash.log` along with Windows minidumps.

use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME, GENERIC_WRITE, HANDLE, HMODULE};
use windows::Win32::Storage::FileSystem::{
    CompareFileTime, CreateDirectoryW, CreateFileW, DeleteFileW, FindClose, FindFirstFileW,
    FindNextFileW, WriteFile, CREATE_ALWAYS, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, OPEN_ALWAYS, WIN32_FIND_DATAW,
};
use windows::Win32::System::Diagnostics::Debug::{
    MiniDumpNormal, MiniDumpWithDataSegs, MiniDumpWithProcessThreadData, MiniDumpWithThreadInfo,
    MiniDumpWriteDump, RtlCaptureStackBackTrace, SymFromAddrW, SymGetLineFromAddrW64,
    SymGetModuleInfoW64, SymInitializeW, SymSetOptions, EXCEPTION_CONTINUE_SEARCH,
    EXCEPTION_EXECUTE_HANDLER, EXCEPTION_POINTERS, IMAGEHLP_LINEW64, IMAGEHLP_MODULEW64,
    MINIDUMP_EXCEPTION_INFORMATION, MINIDUMP_TYPE, SYMBOL_INFOW, SYMOPT_DEFERRED_LOADS,
    SYMOPT_LOAD_LINES, SYMOPT_NO_PROMPTS, SYMOPT_UNDNAME,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::System::ProcessStatus::{GetModuleInformation, MODULEINFO};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
};
use windows::Win32::UI::Shell::{IContextMenu, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX};

use crate::data_paths::get_data_subdirectory_path;

/// Installs the symbol loader; must be called exactly once at startup.
pub fn install_crash_handler() {
    let mut exe_dir = [0u16; 260];
    // SAFETY: buffer is valid and writable.
    let len = unsafe { GetModuleFileNameW(None, &mut exe_dir) } as usize;
    if let Some(slash) = exe_dir[..len]
        .iter()
        .rposition(|&unit| unit == u16::from(b'\\'))
    {
        exe_dir[slash] = 0;
    }

    // SAFETY: debug helper option bitmask has no preconditions.
    unsafe {
        SymSetOptions(
            SYMOPT_DEFERRED_LOADS | SYMOPT_LOAD_LINES | SYMOPT_UNDNAME | SYMOPT_NO_PROMPTS,
        );
    }
    // SAFETY: process pseudo-handle and NUL-terminated search path are valid.
    let _ = unsafe { SymInitializeW(GetCurrentProcess(), PCWSTR(exe_dir.as_ptr()), true) };
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

fn format_wide(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn dump_type() -> MINIDUMP_TYPE {
    MINIDUMP_TYPE(
        MiniDumpNormal.0
            | MiniDumpWithDataSegs.0
            | MiniDumpWithThreadInfo.0
            | MiniDumpWithProcessThreadData.0,
    )
}

/// Writes a Windows minidump and prunes old dumps so only the latest five remain.
pub fn write_mini_dump(info: *mut EXCEPTION_POINTERS, exe_dir: &Path) {
    let dir_wide = wide_path(exe_dir);
    // SAFETY: directory path is NUL-terminated.
    let _ = unsafe { CreateDirectoryW(PCWSTR(dir_wide.as_ptr()), None) };

    let pid = unsafe { GetCurrentProcessId() };
    let tick = unsafe { GetTickCount() };
    let path = exe_dir.join(format!("NeatPane_{pid}_{tick}.dmp"));
    let path_wide = wide_path(&path);

    // SAFETY: path is NUL-terminated.
    let Ok(handle) = (unsafe {
        CreateFileW(
            PCWSTR(path_wide.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_READ,
            None,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }) else {
        return;
    };

    let mei = MINIDUMP_EXCEPTION_INFORMATION {
        ThreadId: unsafe { GetCurrentThreadId() },
        ExceptionPointers: info,
        ClientPointers: false.into(),
    };

    // SAFETY: process handles and file handle are valid.
    let ok = unsafe {
        MiniDumpWriteDump(
            GetCurrentProcess(),
            pid,
            handle,
            dump_type(),
            Some(&mei),
            None,
            None,
        )
    }
    .is_ok();
    // SAFETY: handle was opened above.
    let _ = unsafe { CloseHandle(handle) };

    if !ok {
        // SAFETY: path is NUL-terminated.
        let _ = unsafe { DeleteFileW(PCWSTR(path_wide.as_ptr())) };
        return;
    }

    let mut dumps: Vec<(String, FILETIME)> = Vec::new();
    let pattern = wide_path(&exe_dir.join("NeatPane_*.dmp"));
    let mut fd = WIN32_FIND_DATAW::default();
    // SAFETY: pattern is NUL-terminated and `fd` is writable.
    let Ok(find_handle) = (unsafe { FindFirstFileW(PCWSTR(pattern.as_ptr()), &mut fd) }) else {
        return;
    };
    loop {
        if (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) == 0 {
            dumps.push((format_wide(&fd.cFileName), fd.ftLastWriteTime));
        }
        // SAFETY: find handle came from FindFirstFileW and `fd` is writable.
        if unsafe { FindNextFileW(find_handle, &mut fd) }.is_err() {
            break;
        }
    }
    // SAFETY: balances FindFirstFileW.
    let _ = unsafe { FindClose(find_handle) };

    const MAX_DUMPS: usize = 5;
    if dumps.len() <= MAX_DUMPS {
        return;
    }

    dumps.sort_by(|a, b| {
        // SAFETY: both FILETIMEs are valid references.
        let order = unsafe { CompareFileTime(&a.1, &b.1) };
        order.cmp(&0)
    });
    for (dump_name, _) in &dumps[..dumps.len() - MAX_DUMPS] {
        let dump_wide = wide_path(&exe_dir.join(dump_name));
        // SAFETY: path is NUL-terminated.
        let _ = unsafe { DeleteFileW(PCWSTR(dump_wide.as_ptr())) };
    }
}

fn write_utf16(handle: HANDLE, text: &str) {
    // SAFETY: UTF-16 code units are valid to view as bytes for the call duration.
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(text.as_ptr().cast::<u8>(), text.len() * 2) };
    // SAFETY: `handle` is open and the byte slice is valid.
    let _ = unsafe { WriteFile(handle, Some(bytes), None, None) };
}

/// Top-level unhandled exception handler.
///
/// # Safety
/// `info` must be a valid exception pointer provided by Windows.
pub unsafe extern "system" fn crash_handler(info: *const EXCEPTION_POINTERS) -> i32 {
    if info.is_null() || (*info).ExceptionRecord.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    let dump_dir: PathBuf = get_data_subdirectory_path("crashdumps");
    let log_path = dump_dir.join("crash.log");
    let log_wide = wide_path(&log_path);
    // SAFETY: path is NUL-terminated.
    let Ok(file) = (unsafe {
        CreateFileW(
            PCWSTR(log_wide.as_ptr()),
            FILE_APPEND_DATA.0,
            FILE_SHARE_READ,
            None,
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }) else {
        return EXCEPTION_CONTINUE_SEARCH;
    };

    // SAFETY: `info` was checked non-null and the record pointer checked above.
    let record = unsafe { &*(*info).ExceptionRecord };
    let code = record.ExceptionCode.0 as u32;
    let addr = record.ExceptionAddress as usize as u64;
    // SAFETY: process/thread IDs and tick count are infallible.
    let pid = unsafe { GetCurrentProcessId() };
    let tick = unsafe { GetTickCount() };
    let header =
        format!("\r\n=== CRASH 0x{code:08X} at 0x{addr:016X}  pid={pid}  tick={tick} ===\r\n");
    write_utf16(file, &header);

    // SAFETY: context pointer is valid for the exception being handled.
    let ctx = unsafe { (*info).ContextRecord };
    #[cfg(target_arch = "x86_64")]
    if !ctx.is_null() {
        // SAFETY: x64 CONTEXT pointer is valid.
        let ctx = unsafe { &*ctx };
        let line = format!(
            "  RIP={:016X} RSP={:016X} RBP={:016X}\r\n",
            ctx.Rip, ctx.Rsp, ctx.Rbp
        );
        write_utf16(file, &line);
    }
    #[cfg(target_arch = "x86")]
    if !ctx.is_null() {
        // SAFETY: x86 CONTEXT pointer is valid.
        let ctx = unsafe { &*ctx };
        let line = format!(
            "  EIP={:08X} ESP={:08X} EBP={:08X}\r\n",
            ctx.Eip, ctx.Esp, ctx.Ebp
        );
        write_utf16(file, &line);
    }

    // SAFETY: returns the current process pseudo-handle.
    let h_process = unsafe { GetCurrentProcess() };

    const SYM_NAME_CAPACITY: usize = 512;
    let total_bytes =
        std::mem::size_of::<SYMBOL_INFOW>() + SYM_NAME_CAPACITY * std::mem::size_of::<u16>();
    let mut sym_storage = vec![0u64; total_bytes.div_ceil(8)];
    let sym = sym_storage.as_mut_ptr().cast::<SYMBOL_INFOW>();
    // SAFETY: storage is large enough and aligned for SYMBOL_INFOW plus name buffer.
    unsafe {
        (*sym).SizeOfStruct = std::mem::size_of::<SYMBOL_INFOW>() as u32;
        (*sym).MaxNameLen = SYM_NAME_CAPACITY as u32;
    }

    let mut frames = [std::ptr::null_mut::<std::ffi::c_void>(); 64];
    // SAFETY: frame buffer and length match.
    let count = unsafe { RtlCaptureStackBackTrace(0, &mut frames, None) };

    for (i, frame) in frames.iter().take(count as usize).enumerate() {
        let frame_addr = *frame as usize as u64;
        let mut displacement = 0u64;
        // SAFETY: symbol buffer is initialized and large enough.
        if unsafe { SymFromAddrW(h_process, frame_addr, Some(&mut displacement), sym) }.is_ok() {
            // SAFETY: `sym` points to the populated symbol buffer.
            let sym_ref = unsafe { &*sym };
            let mut mod_info = IMAGEHLP_MODULEW64 {
                SizeOfStruct: std::mem::size_of::<IMAGEHLP_MODULEW64>() as u32,
                ..Default::default()
            };
            // SAFETY: `mod_info` is writable.
            let module_name = if unsafe {
                SymGetModuleInfoW64(h_process, sym_ref.ModBase, &mut mod_info)
            }
            .is_ok()
            {
                format_wide(&mod_info.ModuleName)
            } else {
                "?".to_string()
            };
            // SAFETY: `NameLen` units follow the fixed symbol header in the same allocation.
            let name_units = unsafe {
                std::slice::from_raw_parts(sym_ref.Name.as_ptr(), sym_ref.NameLen as usize)
            };
            let sym_name = String::from_utf16_lossy(name_units);

            let mut line = IMAGEHLP_LINEW64 {
                SizeOfStruct: std::mem::size_of::<IMAGEHLP_LINEW64>() as u32,
                ..Default::default()
            };
            let mut line_disp = 0u32;
            // SAFETY: `line` is writable.
            if unsafe { SymGetLineFromAddrW64(h_process, frame_addr, &mut line_disp, &mut line) }
                .is_ok()
            {
                let file_name = if line.FileName.is_null() {
                    String::new()
                } else {
                    // SAFETY: `FileName` points to a valid NUL-terminated string.
                    unsafe { line.FileName.to_string() }.unwrap_or_default()
                };
                let text = format!(
                    "  {:2}  {}!{}+0x{:X}  ({}:{})\r\n",
                    i, module_name, sym_name, displacement, file_name, line.LineNumber
                );
                write_utf16(file, &text);
            } else {
                let text = format!(
                    "  {:2}  {}!{}+0x{:X}\r\n",
                    i, module_name, sym_name, displacement
                );
                write_utf16(file, &text);
            }
        } else {
            let mut module = HMODULE::default();
            let mut module_base = 0u64;
            // SAFETY: address is a code pointer inside a loaded module.
            let found = unsafe {
                GetModuleHandleExW(
                    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                        | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                    PCWSTR(frame_addr as usize as *const u16),
                    &mut module,
                )
            }
            .is_ok()
                && !module.0.is_null();
            if found {
                let mut mi = MODULEINFO::default();
                // SAFETY: module handle is valid and `mi` is writable.
                if unsafe {
                    GetModuleInformation(
                        h_process,
                        module,
                        &mut mi,
                        std::mem::size_of::<MODULEINFO>() as u32,
                    )
                }
                .is_ok()
                {
                    module_base = mi.lpBaseOfDll as usize as u64;
                }
                let mut mod_path = [0u16; 260];
                // SAFETY: buffer is writable.
                let len = unsafe { GetModuleFileNameW(Some(module), &mut mod_path) } as usize;
                let name = mod_path[..len].to_vec();
                let name = match name.iter().rposition(|&unit| unit == u16::from(b'\\')) {
                    Some(slash) => format_wide(&name[slash + 1..]),
                    None => format_wide(&name),
                };
                let text = format!("  {:2}  {}+0x{:X}\r\n", i, name, frame_addr - module_base);
                write_utf16(file, &text);
            } else {
                let text = format!("  {:2}  0x{:016X}\r\n", i, frame_addr);
                write_utf16(file, &text);
            }
        }
    }

    write_utf16(file, "=== END ===\r\n");
    // SAFETY: file handle is open.
    let _ = unsafe { CloseHandle(file) };

    // SAFETY: `info` is valid for the duration of the crash handler.
    write_mini_dump(info as *mut EXCEPTION_POINTERS, &dump_dir);
    EXCEPTION_EXECUTE_HANDLER
}

/// Manually triggers an access violation to test the crash reporting pipeline.
pub fn trigger_crash_for_testing() {
    // SAFETY: intentionally dereferences null to trigger the installed crash handler.
    unsafe { std::ptr::write_volatile(std::ptr::null_mut::<i32>(), 0xDEAD) };
}

/// Safely invokes `IContextMenu::InvokeCommand`.
///
/// The legacy implementation wrapped the call in SEH to contain third-party
/// shell extension faults; Rust stable cannot express `__try/__except`, so the
/// direct call is performed here.
pub fn safe_invoke_command(ctx_menu: &IContextMenu, pici: *const CMINVOKECOMMANDINFOEX) -> bool {
    // SAFETY: the caller supplies a valid `CMINVOKECOMMANDINFO(EX)` pointer.
    unsafe { ctx_menu.InvokeCommand(pici.cast::<CMINVOKECOMMANDINFO>()) }.is_ok()
}
