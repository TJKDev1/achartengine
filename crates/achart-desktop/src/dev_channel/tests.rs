//! The channel against `achart-dev-channel`'s client, on a real socket or pipe. The tests with
//! raw clients and the folder checks are in `tests/unix.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use achart_dev_channel::{Client, ClientError, Discovery, ErrorKind, PROTOCOL};

use super::*;
use crate::host::AppView;
use crate::{FileStorage, Host};

/// The longest a test waits for something that happens in a passing run: an answer, a close,
/// a ring, a thread's end. A passing run never waits this long, so it only bounds a broken host,
/// and it is long enough that a busy machine (other tests build plugins with cargo, and
/// pre-push runs while other builds share the machine) can't make a passing run reach it.
const PATIENCE: Duration = Duration::from_secs(30);

/// How long a test connection has to say hello. No test waits for it to pass, so it is
/// [`PATIENCE`]: a hello sent at once must never lose a race with this deadline. The
/// late-hello test sets a short one of its own.
const TEST_HELLO_WITHIN: Duration = PATIENCE;

const APP: &str = "Test App 1.2.3";

/// A fresh folder for a test's dev folder and stores, short enough for a socket path.
fn scratch(case: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("adc-{}-{case}", std::process::id()));
    drop(fs::remove_dir_all(&folder));
    fs::create_dir(&folder).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    folder
}

/// A host whose channel wakes are sent to the returned receiver, so the test thread can serve
/// them as the event loop would.
fn host(scratch: &Path) -> (Host, Receiver<()>) {
    let storage = FileStorage::new(scratch.join("stores"), 1024);
    let catalogs = FileStorage::new(scratch.join("catalogs"), 1024);
    let host = Host::new(1, storage, catalogs).unwrap();
    let (rang, rings) = mpsc::channel();
    host.dev_wake().set(move || {
        // The test may have finished.
        let _finished = rang.send(());
    });
    (host, rings)
}

fn open(host: &mut Host, folder: &Path, hello_within: Duration) -> Open {
    Open(Some(
        host.open_dev_channel_with(&Options {
            folder,
            socket_folder: None,
            app: APP,
            hello_within,
        })
        .unwrap(),
    ))
}

/// An open channel that closes within [`PATIENCE`] or fails the test. A broken close would
/// otherwise hang the test, even while it unwinds from a failed assert.
struct Open(Option<DevChannel>);

impl Open {
    fn close(mut self) {
        self.close_now();
    }

    fn close_now(&mut self) {
        let Some(channel) = self.0.take() else {
            return;
        };
        let closing = thread::spawn(move || drop(channel));
        // Panicking again while a failed assert unwinds would abort every test.
        assert!(
            finishes(&closing) || thread::panicking(),
            "closing the channel took over {PATIENCE:?}"
        );
    }
}

impl std::ops::Deref for Open {
    type Target = DevChannel;

    fn deref(&self) -> &DevChannel {
        self.0.as_ref().expect("open until closed")
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.close_now();
    }
}

/// Runs `work` on its own thread and returns what it gives, failing the test if it takes over
/// [`PATIENCE`]. The client has no timeout of its own (#609), so a broken host would hang it.
fn within<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let worker = thread::spawn(work);
    assert!(finishes(&worker), "the work finished within {PATIENCE:?}");
    worker.join().unwrap()
}

/// Waits up to [`PATIENCE`] for `worker` to finish, and says whether it did.
fn finishes<T>(worker: &JoinHandle<T>) -> bool {
    for _ in 0..LOOP_TURNS {
        if worker.is_finished() {
            return true;
        }
        thread::park_timeout(LOOP_TURN);
    }
    worker.is_finished()
}

/// Runs `client` on its own thread while this thread answers the channel's requests, as the
/// event loop does, and returns what `client` returns. The client has no timeout of its own
/// (#609), so a host that never answers fails the test after [`PATIENCE`] instead of hanging it.
fn with_loop<T: Send + 'static>(
    host: &mut Host,
    rings: &Receiver<()>,
    client: impl FnOnce() -> T + Send + 'static,
) -> T {
    let client = thread::spawn(client);
    for _ in 0..LOOP_TURNS {
        if client.is_finished() {
            break;
        }
        if rings.recv_timeout(LOOP_TURN).is_ok() {
            host.serve_dev_channel(&AppView::default());
        }
    }
    assert!(client.is_finished(), "the client got its answers in time");
    client.join().unwrap()
}

/// How long [`with_loop`] and [`finishes`] wait at a time, and how many times: at least
/// [`PATIENCE`] in all, since a turn on a busy machine takes longer, never shorter.
const LOOP_TURN: Duration = Duration::from_millis(10);
const LOOP_TURNS: u32 = 3000;

fn connect(discovery: &Discovery) -> Result<Client, ClientError> {
    let discovery = discovery.clone();
    within(move || Client::connect(&discovery, "test 0.0.0"))
}

#[test]
fn a_client_says_hello_and_the_loop_answers_its_requests() {
    let scratch = scratch("round-trip");
    let folder = scratch.join("dev");
    let (mut host, rings) = host(&scratch);
    let channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    assert!(host.dev_channel_open(), "open after open_dev_channel");
    assert_eq!(channel.folder(), folder, "the channel's folder");

    let discovery = Discovery::read(&folder).unwrap();
    assert_eq!(discovery.app, APP, "channel.json's app");
    assert_eq!(discovery.pid, std::process::id(), "channel.json's pid");
    assert_eq!(
        discovery.address,
        channel.address(),
        "channel.json's address"
    );
    #[cfg(unix)]
    assert_eq!(
        discovery.address,
        folder.join("channel.sock").display().to_string(),
        "the socket is in the dev folder"
    );
    let reach = discovery.clone();
    let (hello, answer) = with_loop(&mut host, &rings, move || {
        let mut client = connect(&reach).unwrap();
        let answer = client.request("no.such", None).unwrap();
        (client.host().clone(), answer)
    });
    let shown = format!("{:?}", *channel);
    assert!(
        shown.starts_with("DevChannel") && shown.contains(&format!("{:?}", discovery.address)),
        "Debug names the channel and its address: {shown}"
    );
    assert!(!shown.contains(&discovery.token), "Debug hides the token");
    assert_eq!(hello.app, APP, "the hello's app");
    assert_eq!(hello.engine, ENGINE_VERSION, "the hello's engine");
    assert_eq!(hello.protocol, PROTOCOL, "the hello's protocol");
    assert_reviewed_operations(&hello.ops);
    let error = answer.unwrap_err();
    assert_eq!(
        error.kind,
        ErrorKind::UnknownOp,
        "the loop answers an operation it doesn't have: {error}"
    );
    assert!(error.message.contains("no.such"), "{error}");
}

fn assert_reviewed_operations(ops: &[String]) {
    // Review each new operation against ADR 0074 before adding it here.
    assert_eq!(
        ops,
        [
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
        ],
        "the hello lists only the reviewed operations"
    );
}

#[test]
fn a_wrong_token_is_refused() {
    let scratch = scratch("token");
    let folder = scratch.join("dev");
    let (mut host, _rings) = host(&scratch);
    let _channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    let mut discovery = Discovery::read(&folder).unwrap();
    let wrong = "0".repeat(64);
    assert_ne!(discovery.token, wrong, "the test needs another token");
    discovery.token = wrong;

    let Err(ClientError::HelloRefused(error)) = connect(&discovery) else {
        panic!("a wrong token is refused");
    };
    assert_eq!(error.kind, ErrorKind::Refused, "{error}");
}

#[test]
fn a_fifth_connection_is_closed_at_once() {
    let scratch = scratch("fifth");
    let folder = scratch.join("dev");
    let (mut host, _rings) = host(&scratch);
    let _channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    let discovery = Discovery::read(&folder).unwrap();

    let clients: Vec<_> = (0..MAX_CONNECTIONS)
        .map(|n| connect(&discovery).unwrap_or_else(|error| panic!("client {n}: {error}")))
        .collect();
    let fifth = connect(&discovery);
    assert!(
        matches!(
            fifth,
            Err(ClientError::Closed | ClientError::Io(_) | ClientError::Line(_))
        ),
        "the fifth connection is closed before its hello is answered: {fifth:?}"
    );
    assert_eq!(clients.len(), 4, "four at once are served");
}

#[test]
fn a_second_host_gets_already_open_until_the_first_closes() {
    let scratch = scratch("second");
    let folder = scratch.join("dev");
    let (mut first, _rings) = host(&scratch);
    let (mut second, _second_rings) = host(&scratch);
    let channel = open(&mut first, &folder, TEST_HELLO_WITHIN);
    let old = Discovery::read(&folder).unwrap();

    let again = second.open_dev_channel(&folder, None, APP);
    assert!(
        matches!(again, Err(DevChannelError::AlreadyOpen)),
        "another host on the folder: {again:?}"
    );
    let twice = first.open_dev_channel(&scratch.join("other"), None, APP);
    assert!(
        matches!(twice, Err(DevChannelError::AlreadyOpen)),
        "the same host in another folder: {twice:?}"
    );
    assert!(!second.dev_channel_open(), "the second host has no channel");

    channel.close();
    let reopened = Open(Some(second.open_dev_channel(&folder, None, APP).unwrap()));
    let new = Discovery::read(&folder).unwrap();
    assert_ne!(new.token, old.token, "each open has a new token");
    reopened.close();
}

#[test]
fn a_closed_channel_is_free_while_a_process_that_starts_has_a_copy_of_its_lock() {
    let folder = scratch("lock-copy");
    let lock = take_lock(&folder).unwrap();
    assert!(matches!(
        take_lock(&folder),
        Err(DevChannelError::AlreadyOpen)
    ));
    let _copy = lock.copy();
    drop(lock);
    assert!(take_lock(&folder).is_ok());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn closing_joins_every_thread_and_removes_its_files() {
    let scratch = scratch("close");
    let folder = scratch.join("dev");
    let (mut host, rings) = host(&scratch);
    let channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    let discovery = Discovery::read(&folder).unwrap();
    let address = discovery.clone();
    let idle = connect(&discovery).unwrap();
    rings
        .recv_timeout(PATIENCE)
        .expect("opening rings the loop, which adds the Dev mark");
    host.serve_dev_channel(&AppView::default());
    // A request the loop never answers: closing must end its wait too.
    let waiting = thread::spawn(move || {
        let mut client = connect(&discovery).unwrap();
        client.request("app.info", None).map(drop)
    });
    rings.recv_timeout(PATIENCE).unwrap();

    // `drop` returns once every thread is joined.
    channel.close();
    assert!(finishes(&waiting), "the waiting request ends");
    let waited = waiting.join().unwrap();
    assert!(
        matches!(
            waited,
            Err(ClientError::Closed | ClientError::Io(_) | ClientError::Line(_))
        ),
        "the waiting request ends without an answer: {waited:?}"
    );
    let idle_after = within(move || {
        let mut idle = idle;
        idle.request("app.info", None).map(drop)
    });
    assert!(
        matches!(
            idle_after,
            Err(ClientError::Closed | ClientError::Io(_) | ClientError::Line(_))
        ),
        "the idle client finds the connection closed: {idle_after:?}"
    );
    assert!(
        !folder.join(DISCOVERY_FILE).exists(),
        "channel.json is removed"
    );
    #[cfg(unix)]
    assert!(
        !folder.join("channel.sock").exists(),
        "the socket is removed"
    );
    assert!(!host.dev_channel_open(), "closed once the handle dropped");
    host.serve_dev_channel(&AppView::default());
    let error = connect(&address).unwrap_err();
    assert!(
        matches!(error, ClientError::Unreachable(_)),
        "nothing listens: {error}"
    );
}

#[test]
fn a_request_before_the_loop_starts_is_answered_and_later_rings_arrive() {
    let scratch = scratch("early");
    let folder = scratch.join("dev");
    let storage = FileStorage::new(scratch.join("stores"), 1024);
    let catalogs = FileStorage::new(scratch.join("catalogs"), 1024);
    let mut host = Host::new(1, storage, catalogs).unwrap();
    let _channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    let discovery = Discovery::read(&folder).unwrap();
    let mut client = connect(&discovery).unwrap();
    // No ring is set yet, as before the event loop starts.
    let early = thread::spawn(move || {
        let answer = client.request("early", None).unwrap();
        (client, answer)
    });
    // Served with no ring set, as before the event loop starts. The request may not have
    // reached the inbox yet, so this serves until it has been answered.
    for _ in 0..LOOP_TURNS {
        if early.is_finished() {
            break;
        }
        host.serve_dev_channel(&AppView::default());
        thread::park_timeout(LOOP_TURN);
    }
    assert!(finishes(&early), "the early request is answered in time");
    let (mut client, early) = early.join().unwrap();
    assert!(early.is_err(), "the early request is answered");

    // What `run_windows` does: set the ring, then serve once. A request that arrived between
    // a serve's clearing the wake and its taking the requests left the wake pending, and this
    // serve clears it; without it, the next ring would be swallowed.
    let (rang, rings) = mpsc::channel();
    host.dev_wake().set(move || {
        let _finished = rang.send(());
    });
    host.serve_dev_channel(&AppView::default());
    let later = with_loop(&mut host, &rings, move || {
        client.request("later", None).unwrap()
    });
    assert!(
        later.is_err(),
        "the later request rings the loop and is answered"
    );
}

#[test]
fn hex_writes_two_lowercase_digits_a_byte() {
    assert_eq!(hex(&[0x01, 0xab, 0xf0]), "01abf0", "high digit first");
    let token = random_hex(32).unwrap();
    assert_eq!(token.len(), 64, "32 bytes");
    assert_ne!(token, random_hex(32).unwrap(), "new each time");
}

#[test]
fn errors_say_what_failed() {
    use std::error::Error as _;

    let path = PathBuf::from("/x");
    let cases = [
        (DevChannelError::AlreadyOpen, "another instance has"),
        (DevChannelError::PathTooLong, "socket path is too long"),
        (
            DevChannelError::Symlink(path.clone()),
            "/x is a symbolic link",
        ),
        (
            DevChannelError::NotAFolder(path.clone()),
            "/x isn't a folder",
        ),
        (
            DevChannelError::NotOwned(path.clone()),
            "/x belongs to another",
        ),
        (
            DevChannelError::OpenToOthers(path),
            "other users can open /x",
        ),
        (
            DevChannelError::Random("no".to_owned()),
            "random source failed: no",
        ),
    ];
    for (error, message) in cases {
        assert!(
            error.to_string().contains(message),
            "`{error}` should say `{message}`"
        );
        assert!(error.source().is_none(), "{error} has no source");
    }
    let io = DevChannelError::from(io::Error::other("disk"));
    assert!(io.to_string().contains("disk"), "{io}");
    assert!(io.source().is_some(), "an I/O error keeps its cause");
}

#[cfg(unix)]
mod unix;

#[test]
fn a_peer_with_a_different_user_is_disconnected_even_with_the_right_token() {
    let folder = scratch("peer").join("dev");
    let options = Options {
        folder: &folder,
        socket_folder: None,
        app: APP,
        hello_within: TEST_HELLO_WITHIN,
    };
    // Change the expected user so the test needs no second account.
    #[cfg(unix)]
    let other = platform::current_user().unwrap().wrapping_add(1);
    #[cfg(windows)]
    let other = Vec::new();
    let (channel, _inbox) = open_for_user(&options, Wake::default(), other).unwrap();
    let _channel = Open(Some(channel));
    let discovery = Discovery::read(&folder).unwrap();
    assert!(matches!(
        connect(&discovery),
        Err(ClientError::Closed | ClientError::Io(_) | ClientError::Line(_))
    ));
}

#[test]
fn the_connection_finishes_its_own_answer() {
    let wake = Wake::default();
    let (rang, rings) = mpsc::channel();
    wake.set(move || rang.send(()).unwrap());
    let inbox = Arc::new(Inbox::new(wake));
    let client = Arc::clone(&inbox);
    let worker = thread::spawn(move || {
        client
            .ask(
                achart_dev_channel::Request {
                    id: 17,
                    op: "render.chart".into(),
                    args: None,
                },
                "test",
            )
            .unwrap()
    });
    rings.recv_timeout(PATIENCE).unwrap();
    let waiting = inbox.take().unwrap().pop().unwrap();
    let connection = worker.thread().id();
    waiting.answer(Box::new(move || {
        assert_eq!(thread::current().id(), connection);
        Ok(achart_dev_channel::Json::Null)
    }));
    let answer = worker.join().unwrap();
    assert_eq!(answer.id, 17);
    assert_eq!(answer.result.unwrap(), achart_dev_channel::Json::Null);
}
