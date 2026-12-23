//! Shuts a TCP connection down and ends another thread's read that already waits on it
//! (ADR 0072).

use std::net::{Shutdown, TcpStream};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::cancel_reads_until;

/// Shuts `tcp` down and ends the read that waits on it, even while the server keeps its side
/// open and sends nothing. On Windows it waits until `reader_ended` says that the reader has
/// stopped using it, for half a second at most.
pub(super) fn shut_down(tcp: &TcpStream, reader_ended: impl Fn() -> bool) {
    // It fails if the connection is gone already, which has ended the read too.
    let _gone = tcp.shutdown(Shutdown::Both);
    cancel_reads_until(tcp, reader_ended);
}

/// Does nothing: outside Windows the shutdown has ended the read.
#[cfg(not(windows))]
fn cancel_reads_until(_tcp: &TcpStream, _reader_ended: impl Fn() -> bool) {}
