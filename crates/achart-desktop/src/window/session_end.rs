//! Tells the event loop, before Windows may end the process, that the user's session ends
//! (ADR 0099).

use std::cell::Cell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PostMessageW, WM_CLOSE, WM_ENDSESSION, WM_NCDESTROY, WM_NULL,
};
use windows_sys::w;
use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use winit::window::Window;

/// Tells this subclass of a window from any other code's. Any number does; this is the issue's.
const SUBCLASS: usize = 396;

thread_local! {
    /// Whether Windows said the session ends. A window's procedure runs on the thread of the
    /// event loop, so both see the same one.
    static ENDED: Cell<bool> = const { Cell::new(false) };
}

/// Whether the session has ended. A `CloseRequested` then asks for the app's last call, not for
/// the window to close.
pub(super) fn has_ended() -> bool {
    ENDED.get()
}

/// Makes the session's end reach the event loop as a `CloseRequested` of `window`, with
/// [`has_ended`] true, which winit hands over before Windows gets its answer.
#[expect(
    unsafe_code,
    reason = "a Win32 call; winit doesn't pass on that the session ends (ADR 0099)"
)]
pub(super) fn watch(window: &Window) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd: HWND = std::ptr::without_provenance_mut(handle.hwnd.get().cast_unsigned());
    // SAFETY: the window is open and belongs to this thread, `on_message` is a subclass
    // procedure that needs no data, and it takes itself off as the window goes. If the call
    // fails, the session ends as it did without it.
    unsafe {
        SetWindowSubclass(hwnd, Some(on_message), SUBCLASS, 0);
    }
}

/// Passes `window`'s messages on to winit, and for the end of the session a `WM_CLOSE` in place
/// of the message.
///
/// winit catches a panic of the app's handler and resumes it in the event loop, so none crosses
/// this function.
#[expect(
    unsafe_code,
    reason = "a window procedure and its Win32 calls (ADR 0099)"
)]
unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass: usize,
    _data: usize,
) -> LRESULT {
    // With a `wparam` of 0 the user or another app stopped the session's end.
    if message == WM_ENDSESSION && wparam != 0 {
        ENDED.set(true);
        // SAFETY: `window` is the open window Windows calls this for, on its own thread, and the
        // reason is a constant. If this fails, Windows' shutdown screen doesn't say why it waits.
        unsafe {
            ShutdownBlockReasonCreate(window, w!("Saving your work"));
        }
        // SAFETY: as above, and a `WM_CLOSE` carries no data.
        unsafe {
            DefSubclassProc(window, WM_CLOSE, 0, 0);
        }
        // SAFETY: as above; the window is still open, because it closes only once the loop has
        // ended.
        unsafe {
            ShutdownBlockReasonDestroy(window);
        }
        // winit looks for a panic it kept, and whether to end the loop, after a posted message.
        // SAFETY: as above, and a `WM_NULL` does nothing. If it fails, the next message will do.
        unsafe {
            PostMessageW(window, WM_NULL, 0, 0);
        }
        return 0;
    }
    if message == WM_NCDESTROY {
        // SAFETY: as above; this is the window's last message.
        unsafe {
            RemoveWindowSubclass(window, Some(on_message), SUBCLASS);
        }
    }
    // SAFETY: the arguments are the ones Windows gave.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests;
