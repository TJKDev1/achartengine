//! Price feeds, with a source that a test can make fail (`achart-test-plugin-feed`), and a server
//! on this machine where a connection matters.

use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use achart_abi::commands::Availability;
use achart_abi::manifest::{self, StaticManifest, StaticPermission};
use achart_abi::services::{SECTION, StaticNeeded, StaticServices};
use achart_abi::settings_schema::{
    self, StaticField, StaticGroup, StaticRename, StaticSettingsSchema, StaticStep, encode_static,
    static_len,
};
use achart_abi::{ConnectionState, Settings, SettingsCodec as _};
use achart_core::{
    Change, ColumnValues, Context, Dataset, Graph, Input, Node, NodeError, NodeId, Schema,
    Timestamp,
};
use achart_host::manifest::Permission;
use achart_host::{LogAuthor, LogSource, StopReason, StopSlot, read_settings_schema, with_section};
use tungstenite::{Message, WebSocket};

use super::{ANSWER_WAIT, Feed, FeedId, FeedState, FeedUnfit, Vacant, market, vacant};
use crate::host::loading::tests::{finish_after_wakes, rings};
use crate::host::restarts::SECOND;
use crate::host::tests::{host, wasm};
use crate::install::fixtures::{PLAIN, encoded};
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::{Approval, Host, YourDefaults};

const FEED: &str = "test.feed";
const PACKAGE: &str = "achart-test-plugin-feed";
const CONNECTED: Option<ConnectionState> = Some(ConnectionState::Connected);

/// The open connections, and what wakes a test that waits for one to open or close.
type Connections = Arc<(Mutex<Vec<Connection>>, Condvar)>;

/// A connection's number, and what sends it a message.
type Connection = (usize, Sender<String>);

/// A connection's number, counted from 1, and whether it `opened` or `closed`.
type News = (usize, &'static str);

/// What a test gives the server to send so that it closes its connections instead.
const HANG_UP: &str = "hang up";

/// A server that sends a message to every open connection.
struct Server {
    port: u16,
    open: Connections,
    news: Receiver<News>,
}

/// Sends the messages from `messages` over `socket` until the other end closes it.
fn serve(mut socket: WebSocket<TcpStream>, messages: &Receiver<String>) {
    let wait = Some(Duration::from_millis(5));
    socket.get_ref().set_read_timeout(wait).unwrap();
    loop {
        for message in messages.try_iter() {
            if message == HANG_UP {
                return;
            }
            let _gone = socket.send(Message::text(message));
        }
        match socket.read() {
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

/// Runs the connection `number`, and tells when it opens and closes.
fn keep(number: usize, stream: TcpStream, told: &Sender<News>, open: &Connections) {
    let (sender, messages) = mpsc::channel();
    let (open, changed) = &**open;
    // Before the handshake: the client may count as connected before `accept` returns, and a test
    // may send something then.
    open.lock().unwrap().push((number, sender));
    changed.notify_all();
    let accepted = tungstenite::accept(stream);
    let has_opened = accepted.is_ok();
    if let Ok(socket) = accepted {
        let _gone = told.send((number, "opened"));
        serve(socket, &messages);
    }
    open.lock().unwrap().retain(|one| one.0 != number);
    changed.notify_all();
    if has_opened {
        let _gone = told.send((number, "closed"));
    }
}

impl Server {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let open = Connections::default();
        let (told, news) = mpsc::channel();
        let connections = Arc::clone(&open);
        thread::spawn(move || {
            for (number, stream) in (1..).zip(listener.incoming()) {
                let (told, open) = (told.clone(), Arc::clone(&connections));
                thread::spawn(move || keep(number, stream.unwrap(), &told, &open));
            }
        });
        Self { port, open, news }
    }

    /// Sends `message` to the `count` connections that are open. Waits until that many are, so that
    /// none is missed and an old one that still closes isn't taken for a new one.
    #[track_caller]
    fn send(&self, count: usize, message: &str) {
        let (open, changed) = &*self.open;
        let wait = Duration::from_secs(5);
        let open = open.lock().unwrap();
        let waited = changed.wait_timeout_while(open, wait, |open| open.len() != count);
        let (open, _) = waited.unwrap();
        assert_eq!(open.len(), count, "connections open for {message:?}");
        for (_, connection) in open.iter() {
            connection.send(message.into()).unwrap();
        }
    }

    /// Waits until connections have opened or closed `count` more times, and returns what each did,
    /// by its number. Each has a thread of its own, so which of two was first says nothing.
    #[track_caller]
    fn next(&self, count: usize) -> Vec<News> {
        let next = || self.news.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut news: Vec<News> = (0..count).map(|_| next()).collect();
        news.sort_by_key(|&(number, _)| number);
        news
    }

    fn settings(&self) -> Settings {
        settings().with("url", format!("ws://127.0.0.1:{}/", self.port))
    }
}

/// A source without a server.
fn settings() -> Settings {
    let schema = read_settings_schema(&wasm(PACKAGE)).unwrap().unwrap();
    schema.defaults()
}

fn bytes(settings: &Settings) -> Vec<u8> {
    settings.encode().unwrap()
}

/// What approves the source's store and `servers`.
fn approved(servers: &[&Server]) -> Vec<Permission> {
    let hosts = servers.iter().map(|one| format!("127.0.0.1:{}", one.port));
    vec![
        Permission::Storage,
        Permission::Net(hosts.collect()),
        Permission::UserHosts,
    ]
}

/// A host whose feeds are open, and its clock.
struct Desk {
    host: Host,
    now: i64,
    rang: Receiver<()>,
}

impl Desk {
    fn new(test: &str, servers: &[&Server]) -> Self {
        let mut desk = Self::without_the_plugin(test);
        desk.load(&wasm(PACKAGE), servers);
        desk
    }

    fn without_the_plugin(test: &str) -> Self {
        let folder = empty_folder(test);
        let mut host = host(&folder);
        let store = empty_folder(&format!("{test}-feeds"));
        host.open_feeds(FileStorage::new(store, 1_000_000));
        let (bell, rang) = mpsc::channel();
        host.network_wake().set(move || {
            let _gone = bell.send(());
        });
        let now = 1_000 * SECOND;
        Self { host, now, rang }
    }

    fn load(&mut self, module: &[u8], servers: &[&Server]) {
        self.host.load_plugin(module, &approved(servers)).unwrap();
    }

    fn start(&mut self, settings: &Settings) -> FeedId {
        self.host.start_feed(FEED, bytes(settings), 1).unwrap()
    }

    fn node(&mut self, settings: &Settings) -> NodeId {
        let settings = bytes(settings);
        self.host
            .add_node(FEED, settings, YourDefaults::none())
            .unwrap()
    }

    /// Steps `nanos` later. No error of a feed is one of the step.
    fn step_after(&mut self, nanos: i64) {
        self.now += nanos;
        self.host.step(Timestamp(self.now)).unwrap();
    }

    fn step(&mut self) {
        self.step_after(1);
    }

    /// Steps when the network wakes the host, as the loop does, until `done`.
    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&Host) -> bool) {
        for _ in 0..200 {
            self.step_after(1_000_000);
            if done(&self.host) {
                return;
            }
            let _quiet = self.rang.recv_timeout(Duration::from_millis(50));
        }
        panic!("not in time: {what}");
    }

    fn feed(&self, id: FeedId) -> &Feed {
        self.host.feed(id).unwrap()
    }

    fn state(&self, id: FeedId) -> &FeedState {
        self.feed(id).state()
    }

    /// The error and how many seconds are left of the wait.
    #[track_caller]
    fn waits(&self, id: FeedId) -> (&str, i64) {
        let FeedState::Waiting { error, retry_at } = self.state(id) else {
            panic!("{:?}", self.state(id));
        };
        (&error.message, (retry_at.0 - self.now) / SECOND)
    }

    /// Reloads the plugin from `module`.
    fn reload(&mut self, module: Vec<u8>, servers: &[&Server]) {
        let approval = Approval {
            asked: self.host.manifest(FEED).unwrap().permissions.clone(),
            approved: approved(servers),
        };
        let loads = rings(&self.host);
        self.host.begin_reload(FEED, module, &approval).unwrap();
        let mut done = finish_after_wakes(&mut self.host, &loads, 1);
        done.remove(0).result.unwrap();
    }
}

fn is_connected(host: &Host, id: FeedId) -> bool {
    match host.feed(id).unwrap().state() {
        FeedState::Running { connection } => connection.map(|(state, _)| state) == CONNECTED,
        FeedState::Starting | FeedState::Waiting { .. } | FeedState::Unfit(_) => false,
    }
}

fn closes(rows: Option<&Dataset>) -> Vec<f64> {
    rows.map(|rows| prices(rows, "close")).unwrap_or_default()
}

fn prices(rows: &Dataset, column: &str) -> Vec<f64> {
    let ColumnValues::F64(prices) = &rows.column(column).unwrap().values else {
        panic!("the prices are numbers");
    };
    prices.clone()
}

fn of_node(host: &Host, node: NodeId) -> Vec<f64> {
    closes(host.graph().output(node.output(1)))
}

/// Whether the source that runs as `node` holds the name it claims.
fn holds(graph: &Graph, node: NodeId) -> bool {
    let rows = graph.output(node.output(0)).unwrap();
    let ColumnValues::Bool(holds) = &rows.column("holds").unwrap().values else {
        panic!("holds is a flag");
    };
    holds == &[true]
}

/// The feeds' graph, and the node in it where an instance of the feed `id` runs.
fn runs_at(host: &Host, id: FeedId) -> (&Graph, NodeId) {
    let feeds = host.feeds.as_ref().unwrap();
    let (node, _) = feeds.by_id[&id].running().unwrap();
    (&feeds.graph, node)
}

fn feed_holds(host: &Host, id: FeedId) -> bool {
    let (graph, node) = runs_at(host, id);
    holds(graph, node)
}

/// How often the feed's instance has updated.
fn updates(host: &Host, id: FeedId) -> i64 {
    let (graph, node) = runs_at(host, id);
    let rows = graph.output(node.output(0)).unwrap();
    let ColumnValues::I64(updates) = &rows.column("updates").unwrap().values else {
        panic!("the updates are a count");
    };
    updates[0]
}

/// How many places the feeds' graph has. It never removes one, so each has a node.
fn places(host: &Host) -> usize {
    host.feeds.as_ref().unwrap().graph.descriptions().count()
}

/// Why the plugin can't run the feed, if it is about the settings.
#[track_caller]
fn misfit(state: &FeedState) -> &str {
    let FeedState::Unfit(FeedUnfit::Settings(why)) = state else {
        panic!("{state:?}");
    };
    why
}

/// The plugin's settings, as its schema has them.
const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Feed",
    &[
        StaticField::text("url", "Server", "").local(),
        StaticField::text("market", "Market", "none").not_local(),
        StaticField::text("claim", "Claim", "").not_local(),
        StaticField::text("fails", "Fails", "").not_local(),
        StaticField::bool("tradable", "Tradable", false),
        StaticField::bool("reads", "Reads", false),
        StaticField::bool("reports", "Reports", false),
    ],
)]);

/// A schema without a setting.
const NONE: StaticSettingsSchema = StaticSettingsSchema::new(&[]);

/// The plugin at settings version `$version`, with the steps that lead there from version 1.
macro_rules! version {
    ($version:expr, $steps:expr) => {{
        const SCHEMA: StaticSettingsSchema = StaticSettingsSchema {
            version: $version,
            ..SETTINGS.with_steps($steps)
        };
        let bytes = encode_static::<{ static_len(&SCHEMA) }>(&SCHEMA).unwrap();
        with_section(&wasm(PACKAGE), settings_schema::SECTION, &bytes).unwrap()
    }};
}

/// The plugin `module` as if it had no settings section.
fn undeclared(module: &[u8]) -> Vec<u8> {
    let name = settings_schema::SECTION.as_bytes();
    let at = module.windows(name.len()).position(|bytes| bytes == name);
    let at = at.unwrap();
    let mut module = module.to_vec();
    module[at] = b'x';
    module
}

#[test]
fn the_tests_have_the_plugins_own_settings() {
    let own = read_settings_schema(&wasm(PACKAGE)).unwrap();
    assert_eq!(read_settings_schema(&version!(1, &[])).unwrap(), own);
}

#[test]
fn a_feed_runs_beside_a_node_of_the_same_id() {
    let (ours, theirs) = (Server::new(), Server::new());
    let mut desk = Desk::new("feeds-both", &[&ours, &theirs]);
    let node = desk.node(&theirs.settings());
    let feed = desk.start(&ours.settings());
    desk.until("both connect", |host| {
        is_connected(host, feed) && host.connection_state(node) == CONNECTED
    });
    assert_eq!(
        runs_at(&desk.host, feed).1,
        node,
        "each graph counts from 0"
    );
    ours.send(1, "1");
    theirs.send(1, "7");
    ours.send(1, "2");
    desk.until("the bars", |host| {
        closes(host.feed_bars(feed)).len() == 2 && of_node(host, node).len() == 1
    });
    assert_eq!(closes(desk.host.feed_bars(feed)), [1.0, 2.0]);
    assert_eq!(of_node(&desk.host, node), [7.0]);
    // The workspace knows nothing of it.
    assert_eq!(desk.host.graph().save().nodes.len(), 1);
    let _walked = desk.host.undo().unwrap();
    assert!(desk.host.graph().description(node).is_none());
    assert!(!desk.host.graph().journal().steps.is_empty());
    let feeds = &desk.host.feeds.as_ref().unwrap().graph;
    assert!(feeds.undo_label().is_none() && feeds.journal().steps.is_empty());
    ours.send(1, "3");
    desk.until("it goes on", |host| closes(host.feed_bars(feed)).len() == 3);
    assert_eq!(desk.feed(feed).starts(), 1);
    assert!(desk.host.remove_feed(feed));
    assert!(!desk.host.remove_feed(feed) && desk.host.feed(feed).is_none());
    assert_eq!(ours.next(2), [(1, "opened"), (1, "closed")]);
    assert_ne!(desk.start(&settings()), feed, "no number comes twice");
}

#[test]
fn a_stopped_source_starts_again_and_leaves_the_other_graph_alone() {
    let (ours, theirs) = (Server::new(), Server::new());
    for (first, how, reason) in [
        (1, "trap", Some(StopReason::Crashed)),
        (3, "spin", Some(StopReason::RanTooLong)),
        (5, "fail", None),
    ] {
        let mut desk = Desk::new(&format!("feeds-{how}"), &[&ours, &theirs]);
        let node = desk.node(&theirs.settings());
        let feed = desk.start(&ours.settings());
        desk.until("both connect", |host| {
            is_connected(host, feed) && host.connection_state(node) == CONNECTED
        });
        assert_eq!(ours.next(1), [(first, "opened")]);
        ours.send(1, "1");
        desk.until("a bar", |host| !closes(host.feed_bars(feed)).is_empty());
        ours.send(1, how);
        desk.until("it stops", |host| {
            matches!(host.feed(feed).unwrap().state(), FeedState::Waiting { .. })
        });
        assert_eq!(
            ours.next(1),
            [(first, "closed")],
            "no connection stays open"
        );
        assert_eq!(desk.waits(feed).1, 1);
        assert_eq!(desk.host.feed_bars(feed), None);
        let stops = desk.host.logs().stops();
        let stops: Vec<_> = stops
            .iter()
            .map(|one| (one.slot, one.stopped.reason))
            .collect();
        let kept = reason.map(|reason| (StopSlot::Feed(feed.0), reason));
        assert_eq!(stops, kept.into_iter().collect::<Vec<_>>(), "{how}");
        theirs.send(1, "5");
        desk.until("the other goes on", |host| of_node(host, node) == [5.0]);
        assert_eq!(desk.feed(feed).starts(), 1, "it still waits");
        desk.step_after(SECOND);
        assert_eq!(desk.feed(feed).starts(), 2);
        assert_eq!(desk.host.logs().stops(), [], "it runs again");
        desk.until("it connects again", |host| is_connected(host, feed));
        assert_eq!(ours.next(1), [(first + 1, "opened")]);
        ours.send(1, "9");
        desk.until("a new bar", |host| closes(host.feed_bars(feed)) == [9.0]);
        drop(desk);
        assert_eq!(ours.next(1), [(first + 1, "closed")]);
    }
}

#[test]
fn a_source_that_fails_at_each_start_waits_longer_each_time() {
    for (fails, says) in [("init", "the start"), ("first", "the first update")] {
        let mut desk = Desk::new(&format!("feeds-waits-{fails}"), &[]);
        let feed = desk.start(&settings().with("fails", fails));
        assert_eq!(desk.host.until_feeds(), Some(Duration::ZERO), "it starts");
        desk.step();
        for wait in [1, 2, 4, 8] {
            let (error, left) = desk.waits(feed);
            assert!(error.contains(says), "{error}");
            assert_eq!(left, wait);
            let left = Duration::from_secs(wait.unsigned_abs());
            assert_eq!(desk.host.until_feeds(), Some(left));
            desk.step_after(wait * SECOND - 1);
            assert_eq!(desk.host.until_feeds(), Some(Duration::from_nanos(1)));
            assert_eq!(desk.waits(feed), (says, 0), "not yet");
            desk.step();
        }
        // Each line says which feed, and none says a node.
        let lines = desk.host.logs().plugin_lines(FEED);
        let source = LogSource {
            plugin: FEED.into(),
            node: None,
            feed: Some(feed.0),
        };
        assert!(
            lines
                .iter()
                .all(|line| line.source.as_ref() == Some(&source))
        );
        let of_host = lines.iter().filter(|line| line.author == LogAuthor::Host);
        let of_host: Vec<&str> = of_host.map(|line| line.message.as_str()).collect();
        assert_eq!(
            of_host[0],
            "the price feed stopped, and starts again in 1 s"
        );
        assert_eq!(
            of_host[1],
            "the price feed stopped, and starts again in 2 s"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.message == says && line.author == LogAuthor::Plugin)
        );
    }
}

#[test]
fn a_feed_that_ran_for_a_minute_starts_the_waits_again() {
    let server = Server::new();
    let mut desk = Desk::new("feeds-ran-long", &[&server]);
    let feed = desk.start(&server.settings());
    for (number, runs, wait) in [(1, 0, 1), (2, 59, 2), (3, 59, 4), (4, 61, 1)] {
        desk.until("it connects", |host| is_connected(host, feed));
        desk.step_after(runs * SECOND);
        server.send(1, "fail");
        desk.until("it fails", |host| {
            matches!(host.feed(feed).unwrap().state(), FeedState::Waiting { .. })
        });
        assert_eq!(desk.waits(feed), ("the server said so", wait));
        assert_eq!(server.next(2), [(number, "opened"), (number, "closed")]);
        desk.step_after(wait * SECOND);
    }
}

/// A plugin that needs a service of another one.
const NEEDS: StaticServices = StaticServices {
    provides: &[],
    needs: &[StaticNeeded {
        name: "calendar",
        range: "^0.3",
    }],
};

#[test]
fn only_a_source_that_can_run_alone_becomes_a_feed() {
    let folder = empty_folder("feeds-not-open");
    let mut closed = host(&folder);
    closed.load_plugin(&wasm(PACKAGE), &approved(&[])).unwrap();
    let refused = closed.start_feed(FEED, bytes(&settings()), 1);
    assert_eq!(refused, Err(FeedUnfit::NotOpen));
    closed.step(Timestamp(1)).unwrap();
    assert_eq!(closed.until_feeds(), None);
    assert!(!closed.remove_feed(FeedId(0)) && closed.feed_bars(FeedId(0)).is_none());

    let mut desk = Desk::without_the_plugin("feeds-refused");
    let refused = desk.host.start_feed(FEED, bytes(&settings()), 1);
    assert_eq!(refused, Err(FeedUnfit::NoPlugin));
    let needy = with_section(&wasm(PACKAGE), SECTION, &encoded!(NEEDS)).unwrap();
    desk.load(&needy, &[]);
    let refused = desk.host.start_feed(FEED, bytes(&settings()), 1);
    let why = FeedUnfit::NeedsService("calendar".into());
    assert_eq!(refused, Err(why));
    // A panel, and settings that don't fit.
    let panel = wasm("achart-test-plugin-panel");
    let panel = desk.host.load_plugin(&panel, &[]).unwrap();
    let refused = desk.host.start_feed(&panel, bytes(&Settings::new()), 1);
    assert_eq!(refused, Err(FeedUnfit::NoSource));
    desk.reload(wasm(PACKAGE), &[]);
    let refused = desk.host.start_feed(FEED, bytes(&Settings::new()), 1);
    assert!(
        matches!(refused, Err(FeedUnfit::Settings(_))),
        "{refused:?}"
    );
    assert_eq!(desk.host.feeds_of(FEED), [], "none was made");

    // That it takes an input shows once it has started.
    let feed = desk.start(&settings().with("reads", true));
    desk.step();
    assert_eq!(desk.state(feed), &FeedState::Unfit(FeedUnfit::NoSource));
    assert_eq!(
        desk.host.until_feeds(),
        None,
        "it doesn't try again by itself"
    );
    let mut nodes = desk.host.feeds.as_ref().unwrap().graph.descriptions();
    assert!(nodes.all(|(_, node)| node.kind != FEED), "it is gone");
}

#[test]
fn a_reload_starts_the_source_again_in_both_graphs() {
    let (ours, theirs) = (Server::new(), Server::new());
    let servers = [&ours, &theirs];
    let mut desk = Desk::new("feeds-reload", &servers);
    let node = desk.node(&theirs.settings().with("claim", "main"));
    let feed = desk.start(&ours.settings().with("claim", "main"));
    let rival = desk.start(&settings().with("claim", "main"));
    let waiting = desk.start(&settings().with("fails", "first"));
    let claims_nothing = desk.start(&settings());
    let connected =
        move |host: &Host| is_connected(host, feed) && host.connection_state(node) == CONNECTED;
    desk.until("both connect", connected);
    desk.step_after(SECOND);
    assert_eq!(desk.waits(waiting).1, 2);
    let next = with_section(&wasm(PACKAGE), "test.build", &[2]).unwrap();
    desk.reload(next, &servers);
    assert_eq!(desk.state(waiting), &FeedState::Starting, "at once");
    let old = [(1, "opened"), (1, "closed")];
    assert_eq!(ours.next(2), old, "before the new one opens");
    desk.step();
    assert_eq!(desk.waits(waiting).1, 1, "its waits begin anew");
    assert_eq!(desk.feed(feed).starts(), 2);
    desk.until("both connect again", connected);
    ours.send(1, "4");
    theirs.send(1, "6");
    desk.until("a bar each", |host| {
        closes(host.feed_bars(feed)) == [4.0] && of_node(host, node) == [6.0]
    });
    // Each graph has stores of its own, and in each one node holds the name.
    assert!(holds(desk.host.graph(), node) && feed_holds(&desk.host, feed));
    assert!(!feed_holds(&desk.host, rival));
    assert_eq!(ours.next(1), [(2, "opened")]);
    // Other grants build them again too, so none goes on with the old ones.
    let mut fewer = approved(&servers);
    fewer.retain(|one| *one != Permission::Storage);
    desk.host.set_approval(FEED, &fewer).unwrap();
    assert_eq!(desk.state(feed), &FeedState::Starting);
    assert_eq!(ours.next(1), [(2, "closed")]);
    desk.step();
    let (error, _) = desk.waits(claims_nothing);
    assert!(error.contains("storage"), "it can't store: {error}");
}

#[test]
fn a_new_version_takes_the_settings_over_or_the_feed_stops_until_one_does() {
    let server = Server::new();
    let mut desk = Desk::new("feeds-upgrade", &[&server]);
    let first = bytes(&server.settings().with("market", "BTC/USD"));
    let feed = desk.host.start_feed(FEED, first.clone(), 1).unwrap();
    assert_eq!(desk.feed(feed).settings(), (first.as_slice(), 1));
    desk.until("it connects", |host| is_connected(host, feed));
    // No node of the workspace is of this plugin, and the feed is brought along all the same.
    desk.reload(version!(2, &[StaticStep::to(2)]), &[&server]);
    assert_eq!(desk.feed(feed).settings(), (first.as_slice(), 2));
    desk.until("it connects again", |host| is_connected(host, feed));
    let news = [(1, "opened"), (1, "closed"), (2, "opened")];
    assert_eq!(server.next(3), news);
    // This one forgets the market, and would go on with the default.
    desk.reload(
        version!(
            3,
            &[
                StaticStep::to(2),
                StaticStep::to(3).with_resets(&["market"]),
            ]
        ),
        &[&server],
    );
    let why = misfit(desk.state(feed));
    assert_eq!(why, "settings version 3 can't take over `market`");
    assert_eq!(
        server.next(1),
        [(2, "closed")],
        "the old module doesn't go on"
    );
    desk.step_after(100 * SECOND);
    assert_eq!(desk.feed(feed).starts(), 2);
    assert_eq!(
        desk.feed(feed).settings(),
        (first.as_slice(), 2),
        "the last good ones"
    );
    // The next version can.
    desk.reload(
        version!(
            4,
            &[StaticStep::to(2), StaticStep::to(3), StaticStep::to(4),]
        ),
        &[&server],
    );
    assert_eq!(desk.feed(feed).settings(), (first.as_slice(), 4));
    desk.until("it is back", |host| is_connected(host, feed));
}

#[test]
fn a_saved_feed_starts_with_the_version_its_settings_are_for() {
    let mut desk = Desk::without_the_plugin("feeds-saved");
    let saved = bytes(
        &settings()
            .with("market", "BTC/USD")
            .with("claim", "ETH/USD"),
    );
    // While the app was closed, the two settings changed places.
    let remapped = version!(
        2,
        &[StaticStep::to(2).with_renames(&[
            StaticRename::new("market", "claim"),
            StaticRename::new("claim", "market"),
        ])]
    );
    desk.load(&remapped, &[]);
    let feed = desk.host.start_feed(FEED, saved.clone(), 1).unwrap();
    let swapped = bytes(
        &settings()
            .with("market", "ETH/USD")
            .with("claim", "BTC/USD"),
    );
    assert_eq!(desk.feed(feed).settings(), (swapped.as_slice(), 2));
    // With the version they have now they stay as they are.
    let feed = desk.host.start_feed(FEED, saved.clone(), 2).unwrap();
    assert_eq!(desk.feed(feed).settings(), (saved.as_slice(), 2));
    // A version that only adds a setting gives it its default.
    let all = settings();
    let older = all.iter().filter(|(name, _)| *name != "reports");
    let before = older.fold(Settings::new(), |before, (name, value)| {
        before.with(name, value.clone())
    });
    let feed = desk.host.start_feed(FEED, bytes(&before), 1);
    assert_eq!(feed.map(|feed| desk.feed(feed).settings().1), Ok(2));
    let refused = |version, settings: &[u8]| {
        let refused = desk
            .host
            .settings_for_feed(FEED, settings.to_vec(), version);
        refused.unwrap_err().to_string()
    };
    assert!(refused(3, &saved).contains("settings version 3, and it has 2"));
    assert!(refused(1, &[0xc1]).contains("can't be read"));
    let stranger = bytes(&settings().with("depth", 5_i64));
    let why = refused(1, &stranger);
    assert!(why.contains("can't take over `depth`"), "{why}");
    let other_kind = bytes(&settings().with("reads", "yes"));
    let why = refused(1, &other_kind);
    assert!(why.contains("can't take over `reads`"), "{why}");
}

#[test]
fn a_plugin_that_declares_no_settings_cant_be_a_feed() {
    let server = Server::new();
    let mut desk = Desk::new("feeds-no-schema", &[&server]);
    let feed = desk.start(&server.settings().with("market", "BTC/USD"));
    desk.until("it connects", |host| is_connected(host, feed));
    // It would run at version 1 with whatever market it has built in.
    desk.reload(undeclared(&wasm(PACKAGE)), &[&server]);
    assert_eq!(desk.state(feed), &FeedState::Unfit(FeedUnfit::NoSettings));
    assert_eq!(server.next(2), [(1, "opened"), (1, "closed")]);
    let told = "the price feed stopped, since the plugin can't run it";
    let lines = desk.host.logs().plugin_lines(FEED);
    let told = lines.iter().filter(|line| line.message == told);
    assert_eq!(told.count(), 1, "a reload tries each feed once");
    let empty = encode_static::<{ static_len(&NONE) }>(&NONE).unwrap();
    let empty = with_section(&wasm(PACKAGE), settings_schema::SECTION, &empty).unwrap();
    for module in [undeclared(&wasm(PACKAGE)), empty] {
        desk.reload(module, &[&server]);
        // Also with empty ones: a later version could add the market, with a default.
        for settings in [settings(), Settings::new()] {
            let refused = desk.host.start_feed(FEED, bytes(&settings), 1);
            assert_eq!(refused, Err(FeedUnfit::NoSettings));
        }
    }
    desk.reload(wasm(PACKAGE), &[&server]);
    desk.until("it is back", |host| is_connected(host, feed));
}

#[test]
fn a_source_that_reports_on_its_commands_runs_as_a_feed() {
    let mut desk = Desk::new("feeds-commands", &[]);
    let feed = desk.start(&settings().with("reports", true));
    let known = |host: &Host| host.feeds.as_ref().unwrap().bus.commands().len();
    desk.step();
    assert_eq!(desk.state(feed), &FeedState::Running { connection: None });
    let bus = &desk.host.feeds.as_ref().unwrap().bus;
    assert_eq!(bus.command_state(FEED, "pause"), Some(true));
    assert_eq!(
        bus.command_availability(FEED, "pause"),
        Availability::Hidden
    );
    assert_eq!(desk.host.bus().command_state(FEED, "pause"), None);
    let next = with_section(&wasm(PACKAGE), "test.build", &[2]).unwrap();
    desk.reload(next, &[]);
    desk.step();
    assert_eq!(desk.state(feed), &FeedState::Running { connection: None });
    assert_eq!(known(&desk.host), 1);
    desk.host.unload_plugin(FEED).unwrap();
    assert_eq!(known(&desk.host), 0, "they go with the plugin");
    desk.load(&wasm(PACKAGE), &[]);
    desk.step();
    assert_eq!(desk.state(feed), &FeedState::Running { connection: None });
    assert_eq!(desk.feed(feed).starts(), 3);
}

#[test]
fn the_feeds_graph_has_no_more_places_than_there_were_feeds() {
    let mut desk = Desk::new("feeds-places", &[]);
    let feeds = ["init", "first", "trap", ""];
    let feeds = feeds.map(|fails| desk.start(&settings().with("fails", fails)));
    for _ in 0..20 {
        desk.step_after(60 * SECOND);
    }
    assert_eq!(desk.feed(feeds[1]).starts(), 20);
    // The one that fails in Init has never had a node.
    assert_eq!(places(&desk.host), 3);
    desk.reload(wasm(PACKAGE), &[]);
    desk.step();
    assert_eq!(places(&desk.host), 3);
    for (removed, feed) in feeds.into_iter().enumerate() {
        assert!(desk.host.remove_feed(feed));
        let _next = desk.start(&settings());
        desk.step();
        // The first one removed had none to leave.
        assert_eq!(places(&desk.host), 4, "{removed}");
    }
}

#[test]
fn a_source_that_cant_store_anything_fails_once_it_is_told() {
    let mut desk = Desk::without_the_plugin("feeds-full");
    let no_room = FileStorage::new(empty_folder("feeds-full-feeds"), 0);
    desk.host.open_feeds(no_room);
    desk.load(&wasm(PACKAGE), &[]);
    let feed = desk.start(&settings());
    desk.step();
    assert_eq!(desk.state(feed), &FeedState::Running { connection: None });
    desk.step();
    let (error, _) = desk.waits(feed);
    assert!(error.contains("past its quota"), "{error}");
}

#[test]
fn a_vacant_place_has_no_inputs_and_no_outputs_and_never_fails() {
    let mut graph = Graph::new();
    let place = graph.add_node(Box::new(Vacant), vacant());
    assert_eq!(graph.step(Timestamp(1)), Ok(()));
    assert_eq!(graph.inputs(place), Some(&[][..]));
    assert_eq!(graph.outputs(place), Some(&[][..]));
}

#[test]
fn a_removed_feed_frees_the_name_that_another_waits_for() {
    let mut desk = Desk::new("feeds-claims", &[]);
    let claims = settings().with("claim", "main");
    let first = desk.start(&claims);
    desk.step();
    let second = desk.start(&claims);
    desk.step();
    desk.step();
    assert!(feed_holds(&desk.host, first) && !feed_holds(&desk.host, second));
    assert!(desk.host.remove_feed(first));
    // One that takes the first one's place in the graph doesn't get the name with it.
    let unrelated = desk.start(&settings());
    let third = desk.start(&claims);
    desk.step();
    desk.step();
    assert!(feed_holds(&desk.host, third) && !feed_holds(&desk.host, unrelated));
}

#[test]
fn nothing_of_an_unloaded_plugins_feeds_stays_in_the_log() {
    let mut desk = Desk::new("feeds-log", &[]);
    let feed = desk.start(&settings());
    let trapped = desk.start(&settings().with("fails", "trap"));
    desk.step();
    assert_eq!(desk.host.logs().stops().len(), 1);
    desk.host.unload_plugin(FEED).unwrap();
    for feed in [feed, trapped] {
        assert_eq!(desk.state(feed), &FeedState::Unfit(FeedUnfit::NoPlugin));
    }
    assert_eq!(desk.host.logs().plugin_lines(FEED), []);
    assert_eq!(desk.host.logs().stops(), []);
}

#[test]
fn a_feed_comes_back_with_its_plugin() {
    let server = Server::new();
    let mut desk = Desk::new("feeds-unload", &[&server]);
    let feed = desk.start(&server.settings());
    let node = desk.node(&settings());
    desk.until("it connects", |host| is_connected(host, feed));
    desk.host.unload_plugin(FEED).unwrap();
    assert_eq!(desk.state(feed), &FeedState::Unfit(FeedUnfit::NoPlugin));
    assert_eq!(server.next(2), [(1, "opened"), (1, "closed")]);
    desk.step();
    assert!(desk.host.graph().description(node).is_none());
    // An undo brings back the workspace's node only.
    let _walked = desk.host.undo().unwrap();
    assert_eq!(desk.host.unbuilt_nodes().len(), 1);
    desk.load(&wasm(PACKAGE), &[&server]);
    desk.until("it is back", |host| is_connected(host, feed));
    assert_eq!(desk.feed(feed).starts(), 2);
}

#[test]
fn a_feed_goes_on_while_another_workspace_opens() {
    let server = Server::new();
    let mut desk = Desk::new("feeds-workspace", &[&server]);
    let settings = server.settings().with("claim", "main");
    let feed = desk.start(&settings);
    let stopped = desk.start(&self::settings().with("fails", "trap"));
    let _node = desk.node(&settings);
    let saved = empty_folder("feeds-workspace-saved");
    desk.host.save_workspace(Path::new(&saved), &[]).unwrap();
    desk.step();
    assert_eq!(server.next(2), [(1, "opened"), (2, "opened")]);
    for price in 1..=5 {
        server.send(2, &price.to_string());
    }
    desk.host.open_workspace(Path::new(&saved)).unwrap();
    // The workspace's own source starts anew.
    let news = server.next(2);
    assert!(
        matches!(news[..], [(1 | 2, "closed"), (3, "opened")]),
        "{news:?}"
    );
    for price in 6..=10 {
        server.send(2, &price.to_string());
    }
    desk.until("all ten", |host| closes(host.feed_bars(feed)).len() == 10);
    let all: Vec<f64> = (1..=10).map(f64::from).collect();
    let bars = desk.host.feed_bars(feed).unwrap();
    assert_eq!(closes(Some(bars)), all, "none lost, none twice");
    // A stop fills at a high or a low, so each price has to be the source's.
    for (column, above) in [("open", -0.5), ("high", 2.0), ("low", -1.0)] {
        let expected: Vec<f64> = all.iter().map(|close| close + above).collect();
        assert_eq!(prices(bars, column), expected, "{column}");
    }
    let times = ColumnValues::Timestamp((0..10).map(Timestamp).collect());
    assert_eq!(
        bars.column("time").unwrap().values,
        times,
        "as the source sent them"
    );
    assert!(feed_holds(&desk.host, feed));
    assert_eq!(desk.feed(feed).starts(), 1);
    // Why the other one stopped is still there.
    let slots = desk.host.logs().stops().into_iter().map(|stop| stop.slot);
    assert_eq!(slots.collect::<Vec<_>>(), [StopSlot::Feed(stopped.0)]);
    assert!(desk.host.remove_feed(stopped));
    assert_eq!(desk.host.logs().stops(), []);
}

/// The same source as a plugin of its own.
const OTHER: StaticManifest = StaticManifest {
    id: "test.other-feed",
    permissions: &[StaticPermission::Storage],
    ..PLAIN
};

#[test]
fn a_feed_takes_only_its_own_stop_out_of_the_list() {
    let mut desk = Desk::new("feeds-own-stop", &[]);
    let other = with_section(&wasm(PACKAGE), manifest::SECTION, &encoded!(OTHER)).unwrap();
    desk.load(&other, &[]);
    let traps = settings().with("fails", "trap");
    let feed = desk.start(&traps);
    let others = desk.host.start_feed(OTHER.id, bytes(&traps), 1).unwrap();
    let stopped = |host: &Host| {
        let slots = host.logs().stops().into_iter().map(|stop| stop.slot);
        slots.collect::<Vec<_>>()
    };
    let (feeds_stop, others_stop) = (StopSlot::Feed(feed.0), StopSlot::Feed(others.0));
    desk.step();
    assert_eq!(stopped(&desk.host), [feeds_stop, others_stop]);
    desk.reload(wasm(PACKAGE), &[]);
    assert_eq!(stopped(&desk.host), [others_stop], "it starts again");
    desk.step();
    assert_eq!(stopped(&desk.host), [others_stop, feeds_stop]);
    assert!(desk.host.remove_feed(feed));
    assert_eq!(stopped(&desk.host), [others_stop], "it is removed");
}

#[test]
fn the_feeds_step_before_the_workspace() {
    let mut desk = Desk::new("feeds-first", &[]);
    let fails = settings().with("fails", "trap");
    let node = desk.node(&fails);
    let feed = desk.start(&fails);
    let error = desk.host.step(Timestamp(desk.now)).unwrap_err().to_string();
    assert!(
        error.contains("trapped") || error.contains("node 0"),
        "{error}"
    );
    let slots = desk.host.logs().stops().into_iter().map(|stop| stop.slot);
    let in_order = [StopSlot::Feed(feed.0), StopSlot::Node(node)];
    assert_eq!(slots.collect::<Vec<_>>(), in_order, "as they stopped");
}

#[test]
fn the_host_says_when_the_feeds_need_a_step() {
    let mut desk = Desk::new("feeds-wake", &[]);
    desk.step();
    assert_eq!(desk.host.until_feeds(), None, "no feed");
    let quiet = desk.start(&settings());
    assert_eq!(desk.host.until_feeds(), Some(Duration::ZERO), "it starts");
    desk.step();
    // It stored something in its first update, and hears of it.
    assert_eq!(desk.host.until_feeds(), Some(ANSWER_WAIT));
    desk.step();
    let second = Duration::from_secs(1);
    assert_eq!(
        desk.host.until_feeds(),
        Some(second),
        "nothing waits for it"
    );
    assert_eq!(updates(&desk.host, quiet), 2);
    desk.step_after(SECOND / 4);
    assert_eq!(updates(&desk.host, quiet), 2, "it isn't due");
    assert_eq!(desk.host.until_feeds(), Some(second * 3 / 4));
    desk.step_after(SECOND * 3 / 4);
    assert_eq!(
        updates(&desk.host, quiet),
        3,
        "it may have a wait of its own"
    );
    assert_eq!(desk.host.until_feeds(), Some(second));
    // The one that is due first counts.
    assert!(desk.host.remove_feed(quiet));
    let _slow = desk.start(&settings().with("fails", "first"));
    desk.step();
    let _next = desk.start(&settings().with("fails", "first"));
    desk.step_after(SECOND / 2);
    assert_eq!(desk.host.until_feeds(), Some(Duration::from_millis(500)));
}

/// A node that works in pieces and is never done.
#[derive(Debug)]
struct InPieces;

impl Node for InPieces {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        context.update_again();
        Ok(Vec::new())
    }
}

#[test]
fn a_feed_with_more_to_do_needs_a_step_at_once() {
    let mut desk = Desk::new("feeds-pieces", &[]);
    let _quiet = desk.start(&settings());
    desk.step();
    desk.step();
    assert_eq!(desk.host.until_feeds(), Some(Duration::from_secs(1)));
    let feeds = desk.host.feeds.as_mut().unwrap();
    feeds.graph.add_node(Box::new(InPieces), vacant());
    desk.step();
    assert_eq!(desk.host.until_feeds(), Some(Duration::ZERO));
}

#[test]
fn a_feed_says_since_when_its_source_is_connected() {
    let server = Server::new();
    let mut desk = Desk::new("feeds-since", &[&server]);
    let silent = desk.start(&settings());
    let feed = desk.start(&server.settings());
    desk.step();
    let started = Timestamp(desk.now);
    let running = |connection| FeedState::Running { connection };
    assert_eq!(desk.state(silent), &running(None));
    let connecting = running(Some((ConnectionState::Connecting, started)));
    assert_eq!(desk.state(feed), &connecting);
    desk.until("it connects", |host| is_connected(host, feed));
    let since = Timestamp(desk.now);
    let connected = running(Some((ConnectionState::Connected, since)));
    assert_eq!(desk.state(feed), &connected);
    server.send(1, "1");
    desk.until("a bar", |host| !closes(host.feed_bars(feed)).is_empty());
    assert_eq!(desk.state(feed), &connected, "since then");
}

#[test]
fn a_lost_connection_is_no_failure() {
    let server = Server::new();
    let mut desk = Desk::new("feeds-lost", &[&server]);
    let feed = desk.start(&server.settings());
    desk.until("it connects", |host| is_connected(host, feed));
    server.send(1, "1");
    server.send(1, "2");
    desk.until("the bars", |host| {
        closes(host.feed_bars(feed)) == [1.0, 2.0]
    });
    let before = desk.now;
    server.send(1, HANG_UP);
    desk.until("it connects again", |host| {
        let FeedState::Running { connection } = host.feed(feed).unwrap().state() else {
            panic!("the feed goes on");
        };
        connection
            .is_some_and(|(state, since)| Some(state) == CONNECTED && since > Timestamp(before))
    });
    let news = [(1, "opened"), (1, "closed"), (2, "opened")];
    assert_eq!(server.next(3), news);
    assert_eq!(desk.feed(feed).starts(), 1);
    for _ in 0..3 {
        desk.step_after(SECOND);
    }
    let bars = closes(desk.host.feed_bars(feed));
    assert_eq!(bars, [1.0, 2.0], "they stay, and none comes twice");
}

#[test]
fn the_account_finds_the_bars_and_the_market_by_their_columns() {
    let mut desk = Desk::new("feeds-outputs", &[]);
    let tradable = settings().with("tradable", true).with("market", "BTC/USD");
    let feed = desk.start(&tradable);
    let other = desk.start(&settings());
    assert!(
        desk.host.feed_market(feed).is_none(),
        "before its first update"
    );
    desk.step();
    let market = desk.host.feed_market(feed).unwrap();
    let ColumnValues::Str(ids) = &market.column("market").unwrap().values else {
        panic!("a text");
    };
    assert_eq!((ids.get(0), ids.len()), (Some("BTC/USD"), 1));
    assert_eq!(desk.host.feed_bars(feed).unwrap().row_count(), 0);
    assert!(desk.host.feed_bars(other).is_some());
    assert!(
        desk.host.feed_market(other).is_none(),
        "it runs without one"
    );
    assert!(matches!(desk.state(other), FeedState::Running { .. }));
}

#[test]
fn the_schemas_are_those_that_sources_have() {
    assert_eq!(market(), achart_trading::market_schema());
    let rows = achart_trading::terms_schema();
    assert!(rows.satisfies(&market()).is_err(), "a broker's terms");
}

#[test]
fn each_reason_says_why_a_plugin_cant_run_a_feed() {
    let all = [
        FeedUnfit::NotOpen,
        FeedUnfit::NoPlugin,
        FeedUnfit::DeveloperTool,
        FeedUnfit::NoSource,
        FeedUnfit::NeedsService("calendar".into()),
        FeedUnfit::Settings("too long".into()),
        FeedUnfit::NoSettings,
    ];
    let texts = all.map(|unfit| unfit.to_string());
    assert!(texts[4].contains("calendar") && texts[5].contains("too long"));
    assert!(texts[6].contains("which market"), "{}", texts[6]);
    let different: std::collections::BTreeSet<_> = texts.iter().collect();
    assert_eq!(different.len(), texts.len());
}
