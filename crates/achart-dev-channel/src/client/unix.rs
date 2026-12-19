//! The client's socket and user check on macOS and Linux: a Unix domain socket, and the peer's
//! user id from `getpeereid` or `SO_PEERCRED`.

use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;

use super::ClientError;
use crate::discovery::Discovery;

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

#[cfg(any(target_os = "linux", target_os = "android"))]
#[expect(
    unsafe_code,
    reason = "SO_PEERCRED is read through libc; ADR 0074 requires the client to check the host's user"
)]
fn peer_user(socket: RawFd) -> io::Result<User> {
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length =
        libc::socklen_t::try_from(size_of::<libc::ucred>()).map_err(io::Error::other)?;
    // SAFETY: `credentials` and `length` are live locals, and `length` holds the size of
    // `credentials`, so the kernel writes only inside it.
    let result = unsafe {
        libc::getsockopt(
            socket,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut credentials).cast(),
            &raw mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(credentials.uid)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[expect(
    unsafe_code,
    reason = "getpeereid is a libc call; ADR 0074 requires the client to check the host's user"
)]
fn peer_user(socket: RawFd) -> io::Result<User> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: `uid` and `gid` are live locals that getpeereid writes one id each into.
    let result = unsafe { libc::getpeereid(socket, &raw mut uid, &raw mut gid) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}
