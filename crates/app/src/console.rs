//! The Windows console.
//!
//! Kikoeru is a console program, so that `kikoeru run` and the other commands
//! behave in a terminal as they do elsewhere: the shell waits for them, their
//! output can be piped, Ctrl-C reaches them. The price is that Windows opens a
//! console window for a console program started from the desktop, which the
//! graphical interface has no use for.

use std::ptr::null_mut;

use windows_sys::Win32::System::Console::{
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, FreeConsole, GetConsoleMode, GetConsoleProcessList,
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
    SetStdHandle,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

/// Lets go of the console if it was made for this program alone, which is how
/// a start from the desktop looks; the window then closes. A terminal the
/// program was started from stays attached. Returns whether it let go.
pub fn leave_if_own() -> bool {
    let mut processes = [0u32; 2];
    // SAFETY: the buffer is valid for the length given.
    let attached = unsafe { GetConsoleProcessList(processes.as_mut_ptr(), processes.len() as u32) };
    if attached != 1 {
        return false;
    }
    let streams = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    // SAFETY: both calls accept any handle value and report failure for one
    // that is not a console.
    let on_console = streams.map(|stream| unsafe {
        let mut mode = 0;
        GetConsoleMode(GetStdHandle(stream), &mut mode) != 0
    });
    // SAFETY: always valid to call; fails if there is no console.
    if unsafe { FreeConsole() } == 0 {
        return false;
    }
    // The handles to the console are dead now, and Windows may give their
    // numbers to files opened later. Forget them, so that nothing printed
    // from here on ends up in one of those. A stream that was redirected to a
    // file or a pipe is left as it is.
    for (stream, on_console) in streams.into_iter().zip(on_console) {
        if on_console {
            // SAFETY: a null handle is how a process without the stream looks.
            unsafe { SetStdHandle(stream, null_mut()) };
        }
    }
    true
}

/// Says in a dialog why the program is ending: after a start from the desktop
/// there is no terminal to read it in.
pub fn show_error(message: &str) {
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(message), wide("Kikoeru"));
    // SAFETY: both strings end in a NUL and outlive the call; a dialog needs
    // no owner window.
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

/// Makes the console understand the escape sequences the terminal front end
/// writes (dimmed text, erasing a line). Older console windows leave them off
/// until asked.
pub fn enable_escape_sequences() {
    for stream in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: both calls accept any handle value and report failure for
        // one that is not a console, which leaves nothing to do.
        unsafe {
            let handle = GetStdHandle(stream);
            let mut mode = 0;
            if GetConsoleMode(handle, &mut mode) != 0 {
                SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    }
}
