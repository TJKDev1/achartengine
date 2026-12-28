//! The server of the developer control channel (ADR 0074): a local socket other processes of the
//! user's connect to, to steer the app they have open.
//!
//! [`Host::open_dev_channel`](crate::Host::open_dev_channel) opens it and returns a
//! [`DevChannel`]; dropping that closes it. While it is open, one thread waits on the listener and
//! one on each connection. A connection's thread checks the hello itself, then hands each request
//! to the event loop through an [`Inbox`] and writes the answer the loop gives back, so every
//! operation sees the graph between two steps. While it is closed there is no thread, socket,
//! file or inbox.

use std::fmt;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use achart_dev_channel::{DISCOVERY_FILE, Discovery, PROTOCOL};

use crate::locks::Held;
use crate::net::Wake;

mod connection;
mod inbox;
#[cfg(unix)]
pub(crate) mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

pub(crate) use inbox::{Finish, Inbox};

/// The most connections the host serves at once. A fifth closes as soon as it connects.
pub const MAX_CONNECTIONS: usize = 4;

/// How long a connection has to send its hello before the host closes it.
pub const HELLO_WITHIN: Duration = Duration::from_secs(5);

/// The folder in the dev folder with what the nodes of tools' plugins store.
pub(crate) const STORES_FOLDER: &str = "stores";

/// The folder in the dev folder with what the catalogs and quotes of tools' plugins store.
pub(crate) const CATALOGS_FOLDER: &str = "catalogs";

/// The folder the host writes files for clients into, emptied each time the channel opens.
pub const OUT_FOLDER: &str = "out";

/// The operations the host answers, in the order the hello lists them. The event loop answers
/// each in `host/dev_channel.rs`.
pub(crate) const OPERATIONS: &[&str] = &[
    "app.info",
    "commands.list",
    "commands.run",
    "graph.hash",
    "graph.nodes",
    "logs.read",
    "plugins.list",
    "plugins.load",
    "plugins.reload",
    "plugins.unload",
    "record.list",
    "record.start",
    "record.stop",
    "render.chart",
    "usage.read",
];

/// The engine's version, as the hello and `channel.json` give it.
pub(crate) const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The lock file the open channel holds, in the dev folder.
const LOCK_FILE: &str = "channel.lock";

/// `channel.json` is written here first and renamed over, so a client never reads half of it.
const DISCOVERY_TEMP: &str = "channel.json.tmp";

/// How long the listener waits after a failed accept before it tries again, so an error that
/// lasts, such as running out of file descriptors, doesn't spin a core.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// How often closing shuts a connection down again while its thread hasn't ended. On Windows a
/// cancel that lands just before the thread starts its next read misses that read.
const SHUT_DOWN_RETRY: Duration = Duration::from_millis(20);

/// An open developer control channel. Dropping it closes the channel.
///
/// Closing removes `channel.json`, wakes the listener's thread and shuts down each connection,
/// joins their threads, removes the socket and releases the lock, in that order (ADR 0074).
pub struct DevChannel {
    folder: PathBuf,
    address: platform::Address,
    shared: Arc<Shared>,
    listener_thread: Option<JoinHandle<()>>,
    /// Held locked while the channel is open; the operating system releases it if the process
    /// ends, so a crash never leaves the channel locked.
    _lock: Held,
}

impl DevChannel {
    /// Where clients connect: the socket's path on macOS and Linux, or the pipe's name on
    /// Windows, as `channel.json` gives it.
    #[must_use]
    pub fn address(&self) -> String {
        self.address.to_string()
    }

    /// The dev folder the channel was opened in.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

impl fmt::Debug for DevChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DevChannel")
            .field("folder", &self.folder)
            .field("address", &self.address.to_string())
            .finish_non_exhaustive()
    }
}

impl Drop for DevChannel {
    fn drop(&mut self) {
        // A client that finds no `channel.json` reports the app isn't running with dev mode on,
        // so it goes first. A failed removal leaves a file the next open replaces.
        drop(fs::remove_file(self.folder.join(DISCOVERY_FILE)));
        self.shared.closing.store(true, Ordering::Release);
        if let Some(listener_thread) = self.listener_thread.take() {
            // If nothing reaches the listener, such as after someone removed the socket, its
            // thread stays blocked in accept, and joining it would hang the app's exit.
            if platform::wake(&self.address).is_ok() {
                drop(listener_thread.join());
            }
        }
        // No connection hands the loop another request after this, and those waiting for an
        // answer stop waiting.
        self.shared.inbox.close();
        let connections = std::mem::take(&mut *self.shared.lock_connections());
        for connection in connections {
            connection.close();
        }
        platform::remove(&self.address);
    }
}

/// Why the channel couldn't open.
#[derive(Debug)]
pub enum DevChannelError {
    /// Another host, in this process or another, holds the channel in this folder, or this host
    /// has a channel open already.
    AlreadyOpen,
    /// The socket's path in the dev folder is longer than a Unix socket takes, and no
    /// `socket_folder` gave a shorter one.
    PathTooLong,
    /// The folder is a symbolic link.
    Symlink(PathBuf),
    /// The path isn't a folder.
    NotAFolder(PathBuf),
    /// The folder belongs to another user.
    NotOwned(PathBuf),
    /// Other users may open the folder: on macOS and Linux it has a group or other permission
    /// bit, and on Windows its access list gives someone other than the user, `SYSTEM` and
    /// `Administrators` access.
    OpenToOthers(PathBuf),
    /// The operating system's random source failed.
    Random(String),
    /// A file or the socket couldn't be made.
    Io(io::Error),
}

impl From<io::Error> for DevChannelError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for DevChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyOpen => f.write_str("another instance has the developer channel open"),
            Self::PathTooLong => f.write_str(
                "the channel's socket path is too long, and there is no shorter socket folder",
            ),
            Self::Symlink(path) => write!(f, "{} is a symbolic link", path.display()),
            Self::NotAFolder(path) => write!(f, "{} isn't a folder", path.display()),
            Self::NotOwned(path) => write!(f, "{} belongs to another user", path.display()),
            Self::OpenToOthers(path) => {
                write!(f, "other users can open {}", path.display())
            }
            Self::Random(error) => write!(f, "the system's random source failed: {error}"),
            Self::Io(error) => write!(f, "can't open the developer channel: {error}"),
        }
    }
}

impl std::error::Error for DevChannelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::AlreadyOpen
            | Self::PathTooLong
            | Self::Symlink(_)
            | Self::NotAFolder(_)
            | Self::NotOwned(_)
            | Self::OpenToOthers(_)
            | Self::Random(_) => None,
        }
    }
}

/// Whether a folder check may make the folder when it's missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Create {
    Yes,
    No,
}

/// What opening the channel needs besides the event loop's wake.
pub(crate) struct Options<'a> {
    pub(crate) folder: &'a Path,
    pub(crate) socket_folder: Option<&'a Path>,
    /// The app's name and version, such as `AChart 0.3.0`.
    pub(crate) app: &'a str,
    /// [`HELLO_WITHIN`], shorter in tests.
    pub(crate) hello_within: Duration,
}

/// Opens the channel described by `options`, whose requests ring `wake`, and returns it with the
/// inbox the event loop answers from.
pub(crate) fn open(
    options: &Options<'_>,
    wake: Wake,
) -> Result<(DevChannel, Arc<Inbox>), DevChannelError> {
    open_for_user(options, wake, platform::current_user()?)
}

fn open_for_user(
    options: &Options<'_>,
    wake: Wake,
    user: platform::User,
) -> Result<(DevChannel, Arc<Inbox>), DevChannelError> {
    platform::prepare_folder(options.folder, Create::Yes)?;
    let lock = take_lock(options.folder)?;
    empty_out_folder(options.folder)?;
    for name in [STORES_FOLDER, CATALOGS_FOLDER] {
        platform::prepare_folder(&options.folder.join(name), Create::Yes)?;
    }
    let token = random_hex(32)?;
    let (listener, address) = platform::bind(options.folder, options.socket_folder)?;
    let inbox = Arc::new(Inbox::new(wake));
    let shared = Arc::new(Shared {
        closing: AtomicBool::new(false),
        connections: Mutex::new(Vec::new()),
        inbox: Arc::clone(&inbox),
        hello: connection::HelloCheck {
            token,
            app: options.app.to_owned(),
            within: options.hello_within,
        },
        user,
    });
    // From here on, dropping `channel` cleans up whatever was made.
    let mut channel = DevChannel {
        folder: options.folder.to_owned(),
        address,
        shared,
        listener_thread: None,
        _lock: lock,
    };
    let discovery = Discovery {
        protocol: PROTOCOL,
        pid: std::process::id(),
        app: options.app.to_owned(),
        engine: ENGINE_VERSION.to_owned(),
        address: channel.address.to_string(),
        token: channel.shared.hello.token.clone(),
    };
    write_discovery(options.folder, &discovery)?;
    let shared = Arc::clone(&channel.shared);
    channel.listener_thread = Some(
        thread::Builder::new()
            .name("achart-dev-channel".to_owned())
            .spawn(move || listen(listener, &shared))?,
    );
    Ok((channel, inbox))
}

/// What the channel's threads share.
struct Shared {
    /// Set when the channel closes, so the listener stops at its next wake.
    closing: AtomicBool,
    connections: Mutex<Vec<Connection>>,
    inbox: Arc<Inbox>,
    hello: connection::HelloCheck,
    /// The user the host runs as, whom every client must run as too.
    user: platform::User,
}

impl Shared {
    fn lock_connections(&self) -> MutexGuard<'_, Vec<Connection>> {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// A connection's stream, which closing shuts down, and its thread.
struct Connection {
    /// The thread holds the only strong reference, so the stream closes as the thread ends.
    /// A shutdown alone doesn't always reach the client on macOS: now and then a read blocked
    /// on the other end misses it and waits on, while closing always ends it (#712, #726).
    stream: Weak<platform::Stream>,
    thread: JoinHandle<()>,
    /// Disconnects when the thread ends.
    ended: Receiver<()>,
}

impl Connection {
    /// Ends the thread's blocked read, which ends the thread, and joins it.
    fn close(self) {
        loop {
            // Gone once the thread let go of it, just before the thread ends.
            if let Some(stream) = self.stream.upgrade() {
                platform::interrupt(&stream);
            }
            if self.ended.recv_timeout(SHUT_DOWN_RETRY) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
        drop(self.thread.join());
    }
}

/// Accepts connections until the channel closes. A connection from another user, or one over
/// [`MAX_CONNECTIONS`], closes at once.
fn listen(mut listener: platform::Listener, shared: &Arc<Shared>) {
    loop {
        let accepted = listener.accept();
        if shared.closing.load(Ordering::Acquire) {
            return;
        }
        // A failed accept, such as a client that went before it was taken, ends only that
        // client's attempt.
        let Ok(stream) = accepted else {
            thread::park_timeout(ACCEPT_RETRY);
            continue;
        };
        if platform::peer_user(&stream).ok().as_ref() != Some(&shared.user) {
            platform::shut_down(&stream);
            continue;
        }
        let mut connections = shared.lock_connections();
        connections.retain(|connection| !connection.thread.is_finished());
        if connections.len() >= MAX_CONNECTIONS {
            platform::shut_down(&stream);
            continue;
        }
        let stream = Arc::new(stream);
        let watched = Arc::downgrade(&stream);
        let (ending, ended) = mpsc::channel::<()>();
        let thread = {
            let shared = Arc::clone(shared);
            thread::Builder::new()
                .name("achart-dev-connection".to_owned())
                .spawn(move || {
                    connection::serve(&stream, &shared.hello, &shared.inbox);
                    // Closes the stream, which the client sees even where the shutdown in
                    // `serve` didn't reach it.
                    drop(stream);
                    drop(ending);
                })
        };
        // A thread that didn't start dropped the stream with its closure, which closed it.
        if let Ok(thread) = thread {
            connections.push(Connection {
                stream: watched,
                thread,
                ended,
            });
        }
    }
}

/// Opens `channel.lock` and takes its lock, or fails with [`DevChannelError::AlreadyOpen`] if
/// another instance holds it.
fn take_lock(folder: &Path) -> Result<Held, DevChannelError> {
    let lock = platform::private_options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(LOCK_FILE))?;
    match lock.try_lock() {
        Ok(()) => Ok(Held::new(lock)),
        Err(fs::TryLockError::WouldBlock) => Err(DevChannelError::AlreadyOpen),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Removes whatever `out/` holds and makes it again, empty. A symbolic link named `out` is
/// removed as a link: the host never empties a folder it points to.
fn empty_out_folder(folder: &Path) -> io::Result<()> {
    let out = folder.join(OUT_FOLDER);
    // If `out` can't be read, making it below fails with the reason.
    if let Ok(metadata) = fs::symlink_metadata(&out) {
        if metadata.is_dir() {
            fs::remove_dir_all(&out)?;
        } else {
            fs::remove_file(&out)?;
        }
    }
    platform::create_private_folder(&out)
}

/// Recheck both directories at export time: either may have changed since discovery.
pub(crate) fn write_recording(folder: &Path, bytes: &[u8]) -> Result<PathBuf, DevChannelError> {
    write_export(folder, "achrec", |file| io::Write::write_all(file, bytes))
}

pub(crate) fn write_export(
    folder: &Path,
    extension: &str,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<PathBuf, DevChannelError> {
    platform::prepare_folder(folder, Create::No)?;
    let out = folder.join(OUT_FOLDER);
    platform::prepare_folder(&out, Create::No)?;
    let path = out.join(format!("{}.{extension}", random_hex(16)?));
    let mut file = platform::create_private_file(&path)?;
    if let Err(error) = write(&mut file).and_then(|()| file.sync_all()) {
        drop(file);
        remove_leftover(&path);
        return Err(error.into());
    }
    Ok(path)
}

/// Removes what a crash left at `path`, if anything. If it can't go, making a file in its place
/// fails with the reason.
fn remove_leftover(path: &Path) {
    drop(fs::remove_file(path));
}

/// Writes `channel.json` in `folder` through a temporary file renamed over it.
fn write_discovery(folder: &Path, discovery: &Discovery) -> io::Result<()> {
    let temp = folder.join(DISCOVERY_TEMP);
    // A crash may have left one. It holds an old token, so nothing of it is kept.
    remove_leftover(&temp);
    let mut file = platform::create_private_file(&temp)?;
    io::Write::write_all(&mut file, discovery.to_text().as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, folder.join(DISCOVERY_FILE))
}

/// `len` bytes from the operating system's random source, as `2 * len` lowercase hex digits.
pub(crate) fn random_hex(len: usize) -> Result<String, DevChannelError> {
    let mut bytes = vec![0_u8; len];
    getrandom::fill(&mut bytes).map_err(|error| DevChannelError::Random(error.to_string()))?;
    Ok(hex(&bytes))
}

/// `bytes` as lowercase hex digits, two for each byte.
fn hex(bytes: &[u8]) -> String {
    let digit = |nibble: u8| char::from_digit(u32::from(nibble), 16).unwrap_or('0');
    bytes
        .iter()
        .flat_map(|byte| [digit(byte >> 4), digit(byte & 0xf)])
        .collect()
}

#[cfg(test)]
mod tests;
