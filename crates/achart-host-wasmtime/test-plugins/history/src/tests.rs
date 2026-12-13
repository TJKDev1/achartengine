use achart_sdk::SettingsCodec;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use achart_host_wasmtime::testing::{
    HttpResponse, MemoryStorage, NodeLink, TestHost, plugin_node_in,
};
use achart_sdk::Settings;
use achart_sdk::core::{
    ColumnSpec, ColumnType, ColumnValues, Graph, NodeDescription, NodeId, Schema, Timestamp,
};

use crate::CACHE_PREFIX;

/// Enough for the 4200 bars of the test that passes the limit on a host call.
const FUEL: u64 = 100_000_000;

/// The feed's URL for the bars from `from` up to `to`.
fn feed_url(from: i64, to: i64) -> String {
    format!("https://history.example.com/bars?from={from}&to={to}")
}

/// Has the feed answer a request for the bars from `from` up to `to` with `body`.
fn feed(host: &TestHost, from: i64, to: i64, body: &str) {
    let response = HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    };
    host.net
        .borrow_mut()
        .respond(&feed_url(from, to), Ok(response));
}

/// The URLs the plugins in `host` have fetched, in order.
fn fetched(host: &TestHost) -> Vec<String> {
    let net = host.net.borrow();
    net.sent()
        .iter()
        .map(|(_plugin, request)| request.url.to_string())
        .collect()
}

/// A graph running the history plugin in `host`, woken as an app wakes it.
struct Run {
    graph: Graph,
    node: NodeId,
    link: NodeLink,
    now: i64,
}

impl Run {
    /// Starts the plugin and runs its first step at `now`, where it sends its live bar.
    fn start(host: &TestHost, now: i64) -> Self {
        let mut run = Self::build(host, now);
        run.settle();
        run
    }

    /// Builds the plugin's graph without running a step.
    fn build(host: &TestHost, now: i64) -> Self {
        let wasm = achart_host_wasmtime::build_plugin!().unwrap();
        let settings = Settings::new().encode().unwrap();
        let (node, link) = plugin_node_in(host, &wasm, &settings, FUEL).unwrap();
        assert!(
            node.journaled(),
            "a plugin with storage and net is journaled"
        );
        let bars = Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        assert_eq!(node.outputs(), [bars], "bars of closes, keyed by time");
        let mut graph = Graph::with_seed(1);
        let description = NodeDescription {
            kind: "test.history".into(),
            settings,
            settings_version: 1,
        };
        let node = graph.add_node(node, description);
        Self {
            graph,
            node,
            link,
            now,
        }
    }

    /// Asks the source for its bars from `from`, as the app does when the user scrolls back,
    /// and runs steps until no results wait.
    fn load_older(&mut self, from: i64) {
        assert!(self.graph.load_older(self.node, Timestamp(from)));
        self.settle();
    }

    /// Runs steps, waking the node whenever results wait for it as an app does, until none do.
    fn settle(&mut self) {
        for _ in 0..10 {
            self.graph.step(Timestamp(self.now)).unwrap();
            self.now += 1;
            if !self.link.has_results() {
                return;
            }
            self.graph.wake(self.node);
        }
        panic!("results still wait after 10 steps");
    }

    /// The times and closes of the bars the node outputs.
    fn bars(&self) -> Vec<(i64, f64)> {
        let output = self.graph.output(self.node.output(0)).unwrap();
        let ColumnValues::Timestamp(times) = &output.column("time").unwrap().values else {
            panic!("the time is a timestamp column");
        };
        let ColumnValues::F64(closes) = &output.column("close").unwrap().values else {
            panic!("the close is an f64 column");
        };
        times
            .iter()
            .map(|time| time.0)
            .zip(closes.iter().copied())
            .collect()
    }
}

/// The ranges in the cache's list, each with the generation its rows' key is named after,
/// read as the SDK's list format 1 lays them out: a version byte, then `from`, `to` and the
/// generation as little-endian words.
fn listed(host: &TestHost) -> Option<Vec<(i64, i64, u64)>> {
    let storage = host.storage.borrow();
    let bytes = storage.get("test.history", &format!("{CACHE_PREFIX}/ranges"))?;
    let (&1, entries) = bytes.split_first()? else {
        panic!("the list is format 1");
    };
    let word = |bytes: &[u8]| <[u8; 8]>::try_from(bytes).unwrap();
    let ranges = entries
        .chunks(24)
        .map(|entry| {
            let from = i64::from_le_bytes(word(&entry[..8]));
            let to = i64::from_le_bytes(word(&entry[8..16]));
            (from, to, u64::from_le_bytes(word(&entry[16..])))
        })
        .collect();
    Some(ranges)
}

/// The ranges in the cache's list.
fn stored_ranges(host: &TestHost) -> Option<Vec<(i64, i64)>> {
    let ranges = listed(host)?;
    Some(ranges.into_iter().map(|(from, to, _)| (from, to)).collect())
}

/// The bytes stored for the listed range from `from` up to `to`.
fn stored_rows(host: &TestHost, from: i64, to: i64) -> Option<Vec<u8>> {
    let (_, _, generation) = listed(host)?
        .into_iter()
        .find(|&(listed_from, listed_to, _)| (listed_from, listed_to) == (from, to))?;
    let storage = host.storage.borrow();
    let key = format!("{CACHE_PREFIX}/rows/{generation}");
    storage.get("test.history", &key).map(<[u8]>::to_vec)
}

fn range(from: i64, to: i64) -> (i64, i64) {
    (from, to)
}

/// The keys in the plugin's store.
fn keys(host: &TestHost) -> Vec<String> {
    host.storage.borrow().keys("test.history")
}

#[test]
fn older_bars_are_fetched_once_and_read_from_the_store_after_a_restart() {
    let host = TestHost::default();
    // The feed sends the bar at 100 too, which the source has already sent live.
    feed(&host, 40, 100, "40 1.5\n50 2.5\n90 3.5\n100 9.5\n");
    let mut first = Run::start(&host, 100);
    assert_eq!(first.bars(), [(100, 100.0)], "the live bar");
    first.load_older(40);
    let merged = [(40, 1.5), (50, 2.5), (90, 3.5), (100, 100.0)];
    assert_eq!(
        first.bars(),
        merged,
        "the older bars before the live one, which keeps its close"
    );
    assert_eq!(
        fetched(&host),
        [feed_url(40, 100)],
        "one fetch, up to the live bar"
    );
    assert_eq!(
        stored_ranges(&host),
        Some(vec![range(40, 100)]),
        "the fetched range is in the list"
    );
    assert!(stored_rows(&host, 40, 100).is_some(), "its bars are stored");

    let mut second = Run::start(&host, 100);
    assert_eq!(
        second.bars(),
        [(100, 100.0)],
        "the restarted source's live bar"
    );
    second.load_older(40);
    assert_eq!(second.bars(), merged, "the same bars, from the store");
    assert_eq!(fetched(&host).len(), 1, "the restart fetched nothing");
}

#[test]
fn a_request_at_the_first_step_reads_the_store() {
    let host = TestHost::default();
    feed(&host, 40, 100, "40 1.5\n90 3.5\n");
    let mut first = Run::start(&host, 100);
    first.load_older(40);
    assert_eq!(fetched(&host), [feed_url(40, 100)], "the first run fetches");

    // The request comes with the restarted source's first step, as the cache opens.
    let mut second = Run::build(&host, 100);
    assert!(second.graph.load_older(second.node, Timestamp(40)));
    second.settle();
    assert_eq!(
        second.bars(),
        [(40, 1.5), (90, 3.5), (100, 100.0)],
        "the bars, from the store"
    );
    assert_eq!(fetched(&host).len(), 1, "the restart fetched nothing");
}

#[test]
fn a_span_the_store_covers_only_in_part_is_fetched_and_joined_after() {
    let host = TestHost::default();
    feed(&host, 40, 100, "40 1.5\n90 3.5\n");
    Run::start(&host, 100).load_older(40);
    // Started later, the source's live bar is at 110, and the store has nothing from 100 up
    // to 110, so it fetches the whole span.
    feed(&host, 40, 110, "40 1.5\n90 3.5\n100 4.5\n");
    let mut later = Run::start(&host, 110);
    later.load_older(40);
    let joined = [(40, 1.5), (90, 3.5), (100, 4.5), (110, 100.0)];
    assert_eq!(later.bars(), joined, "the fetched bars before the live one");
    assert_eq!(fetched(&host), [feed_url(40, 100), feed_url(40, 110)]);
    assert_eq!(
        stored_ranges(&host),
        Some(vec![range(40, 110)]),
        "the new range replaced the one inside it"
    );
    assert_eq!(
        keys(&host),
        [
            format!("{CACHE_PREFIX}/ranges"),
            format!("{CACHE_PREFIX}/rows/1")
        ],
        "the replaced range's rows, under rows/0, are deleted"
    );

    let mut again = Run::start(&host, 110);
    again.load_older(40);
    assert_eq!(again.bars(), joined, "the same bars, from the store");
    assert_eq!(fetched(&host).len(), 2, "nothing more was fetched");
}

#[test]
fn requests_load_from_the_first_bar_sent() {
    let host = TestHost::default();
    feed(&host, 40, 100, "40 1.5\n90 3.5\n");
    feed(&host, 20, 40, "20 0.5\n");
    let mut run = Run::start(&host, 100);
    run.load_older(100);
    assert_eq!(
        fetched(&host),
        Vec::<String>::new(),
        "nothing is before the live bar"
    );
    run.load_older(40);
    run.load_older(20);
    assert_eq!(
        fetched(&host),
        [feed_url(40, 100), feed_url(20, 40)],
        "the second request ends where the first one's bars start"
    );
    assert_eq!(run.bars(), [(20, 0.5), (40, 1.5), (90, 3.5), (100, 100.0)]);
}

#[test]
fn a_failed_fetch_fails_the_update_and_stores_nothing() {
    let host = TestHost::default();
    let mut run = Run::start(&host, 100);
    assert!(run.graph.load_older(run.node, Timestamp(40)));
    run.graph.step(Timestamp(101)).unwrap();
    run.graph.wake(run.node);
    let errors = run.graph.step(Timestamp(102)).unwrap_err();
    let shown = format!("{errors:?}");
    assert!(shown.contains("history.example.com"), "{shown}");
    assert_eq!(stored_ranges(&host), None, "no range is in the list");
}

#[test]
fn a_range_whose_bars_dont_fit_the_store_is_fetched_again() {
    // The bars of 40 up to 100 take 14 bytes of key, 16 of times and 32 of bars, past a quota
    // of 40.
    let host = TestHost {
        storage: Rc::new(RefCell::new(MemoryStorage::new(40))),
        ..TestHost::default()
    };
    feed(&host, 40, 100, "40 1.5\n90 3.5\n");
    let mut first = Run::start(&host, 100);
    first.load_older(40);
    assert_eq!(
        first.bars(),
        [(40, 1.5), (90, 3.5), (100, 100.0)],
        "the fetch still arrives"
    );
    assert_eq!(stored_ranges(&host), None, "the range isn't in the list");
    Run::start(&host, 100).load_older(40);
    assert_eq!(
        fetched(&host),
        [feed_url(40, 100), feed_url(40, 100)],
        "the restart fetches it again"
    );
}

#[test]
fn a_range_whose_bars_pass_the_limit_on_a_call_still_arrives() {
    // 4200 bars take 67 200 bytes, so the host refuses the call that would store them.
    let times = 0..4200;
    let body = times.clone().fold(String::new(), |mut body, time| {
        writeln!(body, "{time} 1").unwrap();
        body
    });
    let host = TestHost::default();
    feed(&host, 0, 5000, &body);
    let mut first = Run::start(&host, 5000);
    first.load_older(0);
    let mut expected: Vec<(i64, f64)> = times.map(|time| (time, 1.0)).collect();
    expected.push((5000, 100.0));
    assert_eq!(first.bars(), expected, "the fetch still arrives");
    assert_eq!(stored_ranges(&host), None, "the range isn't in the list");
    Run::start(&host, 5000).load_older(0);
    assert_eq!(
        fetched(&host),
        [feed_url(0, 5000), feed_url(0, 5000)],
        "the restart fetches it again"
    );
}

#[test]
fn rows_a_stop_left_unlisted_are_deleted_at_the_next_start() {
    // The bars of 40 up to 100 take 62 bytes with their key and times, and the list naming them
    // 39 more, past a quota of 80: the rows are stored and the list isn't, as when the source
    // stops between the two writes.
    let host = TestHost {
        storage: Rc::new(RefCell::new(MemoryStorage::new(80))),
        ..TestHost::default()
    };
    feed(&host, 40, 100, "40 1.5\n90 3.5\n");
    Run::start(&host, 100).load_older(40);
    assert_eq!(
        keys(&host),
        [format!("{CACHE_PREFIX}/rows/0")],
        "rows no list names"
    );
    let mut restarted = Run::start(&host, 100);
    assert_eq!(
        keys(&host),
        Vec::<String>::new(),
        "deleted when the cache opens"
    );
    restarted.load_older(40);
    assert_eq!(
        fetched(&host),
        [feed_url(40, 100), feed_url(40, 100)],
        "the range is fetched again"
    );
}

#[test]
fn a_range_another_node_wrote_over_is_fetched_again() {
    // Two nodes of the source share its store and the cache's prefix, and both give their first
    // range generation 0.
    let host = TestHost::default();
    feed(&host, 40, 100, "");
    feed(&host, 20, 100, "20 0.5\n");
    let mut first = Run::start(&host, 100);
    let mut second = Run::start(&host, 100);
    first.load_older(40);
    second.load_older(20);
    assert_eq!(
        listed(&host),
        Some(vec![(20, 100, 0)]),
        "the second node's range replaced the first's, under the same key"
    );
    // The feed had no bars from 40, so the first node asks again, and its list names its own
    // range under the key the second node wrote.
    first.load_older(40);
    assert_eq!(
        first.bars(),
        [(100, 100.0)],
        "the second node's bars, from 20, aren't read as the range from 40"
    );
    assert_eq!(
        fetched(&host),
        [feed_url(40, 100), feed_url(20, 100), feed_url(40, 100)],
        "the first node fetched its range again"
    );
    assert_eq!(
        stored_ranges(&host),
        Some(vec![range(40, 100)]),
        "and stored it in place of the one it lost"
    );
}
