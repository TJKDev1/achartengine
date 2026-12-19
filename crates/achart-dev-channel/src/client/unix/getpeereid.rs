//! The socket peer's user on macOS and the BSDs, from `getpeereid`.

use std::io;
use std::os::fd::RawFd;

use super::User;

#[expect(
    unsafe_code,
    reason = "getpeereid is a libc call; ADR 0074 requires the client to check the host's user"
)]
pub(super) fn peer_user(socket: RawFd) -> io::Result<User> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: `uid` and `gid` are live locals that getpeereid writes one id each into.
    let result = unsafe { libc::getpeereid(socket, &raw mut uid, &raw mut gid) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}
