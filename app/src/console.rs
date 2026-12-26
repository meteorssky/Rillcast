//! Console access for the command-line (G0 experiment) modes.
//!
//! The executable is built for the Windows GUI subsystem so that the desktop app opens
//! without a console window. The experiment modes still print to stdout/stderr, so they call
//! [`attach_for_cli`] to reuse the parent shell's console.

use std::os::windows::io::AsRawHandle;

use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
    STD_OUTPUT_HANDLE, SetStdHandle,
};

/// True when a standard handle is missing or unusable (a GUI-subsystem process started
/// from a shell without redirection has none).
fn handle_unusable(handle: *mut core::ffi::c_void) -> bool {
    handle.is_null() || handle as isize == -1
}

/// Makes `println!`/`eprintln!` visible when the app is started from a terminal.
///
/// Handles that were redirected by the caller (pipes, files) are left untouched. When there
/// is no parent console (double-click), a new console is allocated so the output is not lost.
pub fn attach_for_cli() {
    // SAFETY: plain Win32 console calls; results are checked and failures are ignored
    // because the worst outcome is that no output is shown.
    unsafe {
        let out_missing = handle_unusable(GetStdHandle(STD_OUTPUT_HANDLE));
        let err_missing = handle_unusable(GetStdHandle(STD_ERROR_HANDLE));
        if !out_missing && !err_missing {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            AllocConsole();
        }
        if let Ok(conout) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
            let raw = conout.as_raw_handle();
            if out_missing {
                SetStdHandle(STD_OUTPUT_HANDLE, raw);
            }
            if err_missing {
                SetStdHandle(STD_ERROR_HANDLE, raw);
            }
            // The handle must stay open for the life of the process.
            std::mem::forget(conout);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::handle_unusable;

    #[test]
    fn null_and_invalid_handles_are_unusable() {
        assert!(handle_unusable(std::ptr::null_mut()));
        assert!(handle_unusable(-1_isize as *mut core::ffi::c_void));
        assert!(!handle_unusable(0x1234_usize as *mut core::ffi::c_void));
    }
}
