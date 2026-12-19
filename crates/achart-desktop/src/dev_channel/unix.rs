//! The channel's socket and checks on macOS and Linux: a Unix domain socket in a folder only the
//! user can open, set to 0600, and each client's user from `getpeereid` or `SO_PEERCRED`.

use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use super::{Create, DevChannelError, random_hex, remove_if_present};

// The two ways to read the peer's user live in files of their own, so CI's mutation testing,
// which runs on Linux, can leave out the one it can't build (`.cargo/mutants.toml`).
#[cfg(not(any(target_os = "linux", target_os = "android")))]
mod getpeereid;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod so_peercred;

#[cfg(not(any(target_os = "linux", target_os = "android")))]
use getpeereid::peer_uid;
#[cfg(any(target_os = "linux", target_os = "android"))]
use so_peercred::peer_uid;

pub(super) type Stream = UnixStream;

/// A user id.
pub(super) type User = libc::uid_t;

/// The socket's path.
pub(super) struct Address(PathBuf);

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.display())
    }
}

/// The socket's name in the dev folder.
const SOCKET_FILE: &str = "channel.sock";

/// The longest path a Unix socket takes, in bytes: `sun_path` holds 104 on macOS and the BSDs
/// and 108 on Linux, one of them for the closing nul.
#[cfg(any(target_os = "linux", target_os = "android"))]
const MAX_SOCKET_PATH: usize = 107;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
const MAX_SOCKET_PATH: usize = 103;

/// The user this process runs as: the effective user, which is what `getpeereid` and
/// `SO_PEERCRED` give for a client.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the same signature as on Windows, where reading the user can fail"
)]
#[expect(
    unsafe_code,
    reason = "geteuid is a libc call; ADR 0074 compares it with each client's user"
)]
pub(super) fn current_user() -> io::Result<User> {
    // SAFETY: geteuid takes no arguments, can't fail and touches no memory of ours.
    Ok(unsafe { libc::geteuid() })
}

/// Checks `folder` is a folder, not a symbolic link, that the user owns and no one else may
/// open, making it with mode 0700 if it's missing and `create` allows. It never changes the mode
/// of a folder it didn't make.
pub(super) fn prepare_folder(folder: &Path, create: Create) -> Result<(), DevChannelError> {
    let metadata = match fs::symlink_metadata(folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound && create == Create::Yes => {
            return Ok(create_private_folder(folder)?);
        }
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        return Err(DevChannelError::Symlink(folder.to_owned()));
    }
    if !metadata.is_dir() {
        return Err(DevChannelError::NotAFolder(folder.to_owned()));
    }
    if metadata.uid() != current_user()? {
        return Err(DevChannelError::NotOwned(folder.to_owned()));
    }
    // ADR 0074 refuses a folder others may read or enter. Write without those is no use to
    // them, but a folder with any of the bits was set up for sharing, so it's refused as well.
    if metadata.mode() & 0o077 != 0 {
        return Err(DevChannelError::OpenToOthers(folder.to_owned()));
    }
    Ok(())
}

/// Makes `folder` with mode 0700.
pub(super) fn create_private_folder(folder: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(folder)
}

/// Options that make a file with mode 0600.
pub(super) fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.mode(0o600);
    options
}

/// Makes a new file at `path` with mode 0600. It fails if anything has the name, a symbolic
/// link included.
pub(super) fn create_private_file(path: &Path) -> io::Result<File> {
    private_options().write(true).create_new(true).open(path)
}

/// Binds the socket: `channel.sock` in `folder`, or a randomly named one in `socket_folder` if
/// that path is too long (ADR 0074). The socket is set to 0600 right after it is bound; the
/// folder's mode covers the moment between.
pub(super) fn bind(
    folder: &Path,
    socket_folder: Option<&Path>,
) -> Result<(Listener, Address), DevChannelError> {
    let path = socket_path(folder, socket_folder)?;
    let listener = UnixListener::bind(&path)?;
    if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
        drop(fs::remove_file(&path));
        return Err(error.into());
    }
    Ok((Listener(listener), Address(path)))
}

/// Where the socket goes. In the dev folder a socket a crash left is removed first: the lock
/// says no other host uses it.
fn socket_path(folder: &Path, socket_folder: Option<&Path>) -> Result<PathBuf, DevChannelError> {
    let in_folder = folder.join(SOCKET_FILE);
    if fits(&in_folder) {
        remove_if_present(&in_folder)?;
        return Ok(in_folder);
    }
    let socket_folder = socket_folder.ok_or(DevChannelError::PathTooLong)?;
    // The name is new, so a socket another channel made in the shared folder is never touched.
    let path = socket_folder.join(format!("achart-dev-{}.sock", random_hex(16)?));
    if !fits(&path) {
        return Err(DevChannelError::PathTooLong);
    }
    prepare_folder(socket_folder, Create::No)?;
    Ok(path)
}

fn fits(path: &Path) -> bool {
    path.as_os_str().as_bytes().len() <= MAX_SOCKET_PATH
}

/// The bound socket.
pub(super) struct Listener(UnixListener);

impl Listener {
    /// Waits for the next client.
    pub(super) fn accept(&mut self) -> io::Result<Stream> {
        self.0.accept().map(|(stream, _)| stream)
    }
}

/// Connects to the socket and lets go, which wakes a listener blocked in [`Listener::accept`].
pub(super) fn wake(address: &Address) -> io::Result<()> {
    UnixStream::connect(&address.0).map(drop)
}

/// The user the client at the other end of `stream` runs as.
pub(super) fn peer_user(stream: &Stream) -> io::Result<User> {
    peer_uid(stream.as_raw_fd())
}

/// Shuts `stream` down, which ends a read blocked on it in another thread and tells the client
/// the connection closed.
pub(super) fn shut_down(stream: &Stream) {
    // The client may have closed it already.
    drop(stream.shutdown(Shutdown::Both));
}

/// Ends a read another thread is blocked in on `stream`; on a socket that is a shutdown.
pub(super) fn interrupt(stream: &Stream) {
    shut_down(stream);
}

/// Removes the socket, the name the host made.
pub(super) fn remove(address: &Address) {
    drop(fs::remove_file(&address.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_path_fits_up_to_the_systems_limit() {
        let at_limit = "a".repeat(MAX_SOCKET_PATH);
        let over = "a".repeat(MAX_SOCKET_PATH + 1);
        assert!(fits(Path::new(&at_limit)), "{MAX_SOCKET_PATH} bytes fit");
        assert!(!fits(Path::new(&over)), "one byte more doesn't");
    }
}
