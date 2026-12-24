//! The client's socket and user check on macOS and Linux: a Unix domain socket, and the peer's
//! user id from `getpeereid` or `SO_PEERCRED`.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use super::ClientError;
use crate::discovery::Discovery;

// The two ways to read the peer's user live in files of their own, so CI's mutation testing,
// which runs on Linux, can leave out the one it can't build (`.cargo/mutants.toml`).
#[cfg(not(any(target_os = "linux", target_os = "android")))]
mod getpeereid;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod so_peercred;

#[cfg(not(any(target_os = "linux", target_os = "android")))]
use getpeereid::peer_user;
#[cfg(any(target_os = "linux", target_os = "android"))]
use so_peercred::peer_user;

pub(super) type Stream = UnixStream;

/// A user id.
pub(super) type User = libc::uid_t;

/// Connects to the socket at `address`, which must be an absolute path, so the client's working
/// folder never decides which socket it reaches.
pub(super) fn open(address: &str) -> Result<Stream, ClientError> {
    let path = Path::new(address);
    if !path.is_absolute() {
        return Err(ClientError::BadAddress(address.to_owned()));
    }
    UnixStream::connect(path).map_err(ClientError::Unreachable)
}

/// Reads what has arrived, waiting at most `timeout` for something to, or without a limit for
/// `None`. A wait that runs out fails with [`io::ErrorKind::TimedOut`]. `timeout` must not be
/// zero. After the host has closed, this still reads what it sent before, and then the end.
pub(super) fn read(
    stream: &mut Stream,
    buf: &mut [u8],
    timeout: Option<Duration>,
) -> io::Result<usize> {
    ignore_closed(stream.set_read_timeout(timeout))?;
    stream.read(buf).map_err(would_block_as_timed_out)
}

/// Writes what fits, waiting at most `timeout` for room, or without a limit for `None`. A wait
/// that runs out fails with [`io::ErrorKind::TimedOut`]. `timeout` must not be zero.
pub(super) fn write(
    stream: &mut Stream,
    buf: &[u8],
    timeout: Option<Duration>,
) -> io::Result<usize> {
    ignore_closed(stream.set_write_timeout(timeout))?;
    stream.write(buf).map_err(would_block_as_timed_out)
}

/// The result of setting a timeout, without the `EINVAL` that macOS gives once the other end has
/// closed. The read or write after it doesn't wait then, and reports the close itself (#1008).
pub(super) fn ignore_closed(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        result => result,
    }
}

/// Whether a read or write failed because the host closed the connection.
pub(super) fn is_closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
    )
}

/// A socket reports a wait that ran out as [`io::ErrorKind::WouldBlock`]; the client expects
/// [`io::ErrorKind::TimedOut`], as on Windows.
fn would_block_as_timed_out(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::WouldBlock {
        io::ErrorKind::TimedOut.into()
    } else {
        error
    }
}

/// The user the socket's other end runs as. The socket has no process to check against the
/// `pid` in `channel.json`, and doesn't need one: the peer's user comes from the kernel.
pub(super) fn server_user(stream: &Stream, _discovery: &Discovery) -> Result<User, ClientError> {
    peer_user(stream.as_raw_fd()).map_err(ClientError::PeerCheck)
}

/// The user this process runs as.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the same signature as on Windows, where reading the user can fail"
)]
#[expect(
    unsafe_code,
    reason = "geteuid is a libc call; ADR 0074 compares it with the host's user"
)]
pub(super) fn current_user() -> Result<User, ClientError> {
    // The effective user, which is what getpeereid and SO_PEERCRED give for the host.
    // SAFETY: geteuid takes no arguments, can't fail and touches no memory of ours.
    Ok(unsafe { libc::geteuid() })
}
