//! The socket peer's user on Linux and Android, from `SO_PEERCRED`.

use std::io;
use std::os::fd::RawFd;

use super::User;

#[expect(
    unsafe_code,
    reason = "SO_PEERCRED is read through libc; ADR 0074 requires the client to check the host's user"
)]
pub(super) fn peer_user(socket: RawFd) -> io::Result<User> {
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
