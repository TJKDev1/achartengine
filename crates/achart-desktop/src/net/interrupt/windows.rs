//! Ends a blocked read on Windows, where a shutdown refuses later reads but leaves one that is
//! already waiting (ADR 0072).

use std::net::TcpStream;
use std::os::windows::io::AsRawSocket as _;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::System::IO::CancelIoEx;

/// How often the read is cancelled at most. With [`BETWEEN_CANCELS`] this gives up within half a
/// second, even where Windows stretches each wait to its 16 ms timer.
const CANCELS: u32 = 25;

/// How long the reader gets to end after each cancel.
const BETWEEN_CANCELS: Duration = Duration::from_millis(10);

/// Cancels the read that waits on `tcp` until `reader_ended` says that the reader has stopped
/// using it.
///
/// One cancel may not be enough: it ends only a read that is waiting already, and the reader may
/// have called `recv` just before the shutdown without waiting in it yet.
pub(super) fn cancel_reads_until(tcp: &TcpStream, reader_ended: impl Fn() -> bool) {
    for _ in 0..CANCELS {
        if reader_ended() {
            return;
        }
        cancel_reads(tcp);
        thread::park_timeout(BETWEEN_CANCELS);
    }
}

#[expect(
    unsafe_code,
    reason = "a Win32 call that ends another thread's blocked read (ADR 0072)"
)]
fn cancel_reads(tcp: &TcpStream) {
    let Ok(socket) = usize::try_from(tcp.as_raw_socket()) else {
        return;
    };
    // SAFETY: `tcp` keeps the socket open during the call, a socket is a kernel handle, and a
    // null OVERLAPPED asks for every operation on the handle. The call fails if nothing was
    // waiting, which needs no answer.
    unsafe {
        CancelIoEx(std::ptr::without_provenance_mut(socket), std::ptr::null());
    }
}
