use std::collections::{BTreeMap, BTreeSet};
use std::net::TcpListener;

use achart_abi::manifest::Permission;
use achart_abi::{Settings, SettingsCodec};
use achart_chart::testing;
use achart_core::{Edge, HostEdit, NodeDescription, NodeId, Timestamp};

use super::{
    PluginCost, Request, RequestState, Shown, Source, Span, span_of_rows, span_without_gap,
    usual_gap,
};
use crate::host::tests::{add, host, no_settings, wake_and_step, wasm};
use crate::net::{Network, Tuning, Wake};
use crate::tests::empty_folder;
use crate::{FUEL_PER_REQUEST, Host, MAX_LOADED_ROWS, YourDefaults};

const SECOND: i64 = 1_000_000_000;

/// Charts that show output 0 of `node` from `from`. No range is given, so they never count as
/// moved.
fn shown(node: NodeId, from: i64) -> Shown {
    Shown {
        starts: BTreeMap::from([(node.output(0), Timestamp(from))]),
        ranges: BTreeMap::new(),
    }
}

#[test]
fn a_plugin_isnt_asked_again_while_it_fetches() {
    let mut host = host(&empty_folder("older-fetching"));
    // Every request goes to this proxy, which never answers, so the plugin's fetch stays open.
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    *host.network.borrow_mut() = Network::new(
        Tuning::DESKTOP,
        Some(ureq::Proxy::new(&address).unwrap()),
        Wake::default(),
    );
    let node = add(&mut host, "achart-test-plugin-history");
    // The plugin sends one bar, at the time of its first step.
    wake_and_step(&mut host, node, 100 * SECOND);
    assert!(
        host.ask_for_older(node, shown(node, 40 * SECOND)),
        "the first request"
    );
    host.step(Timestamp(101 * SECOND)).unwrap();
    assert!(
        host.links[&node].link.awaits_results(),
        "the plugin started its fetch"
    );
    host.step(Timestamp(110 * SECOND)).unwrap();
    assert!(
        !host.ask_for_older(node, shown(node, 40 * SECOND)),
        "its rows are still on their way"
    );
}

/// A host with a source of `rows` rows 10 ns apart behind an SMA over `period`, stepped once.
fn with_sma(test: &str, rows: i64, period: i64) -> (Host, NodeId, NodeId) {
    let mut host = host(&empty_folder(test));
    let plugin = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let settings = Settings::new()
        .with("column", "close")
        .with("period", period);
    let sma = host
        .add_node(&plugin, settings.encode().unwrap(), YourDefaults::none())
        .unwrap();
    let times = (0..rows).map(|row| row * 10).collect();
    let source = testing::rows(host.graph_mut(), times).unwrap();
    host.graph_mut()
        .connect(source.output(0), sma.input(0))
        .unwrap();
    host.step(Timestamp(0)).unwrap();
    (host, source, sma)
}

/// The time the source of `host` was asked for rows from.
fn asked_from(host: &mut Host, source: NodeId) -> Option<i64> {
    host.take_journal();
    host.ask_for_older(source, shown(source, -1))
        .then_some(())?;
    host.step(Timestamp(0)).unwrap();
    let journal = host.take_journal();
    let mut edits = journal.steps.iter().flat_map(|step| &step.edits);
    edits.find_map(|edit| {
        if let HostEdit::LoadOlder { from, .. } = edit {
            Some(from.0)
        } else {
            None
        }
    })
}

#[test]
fn a_page_leaves_the_indicators_behind_a_source_enough_fuel() {
    let (mut host, source, sma) = with_sma("older-fuel", 2_000, 20);
    let measured = host.older.costs[&sma].clone();
    assert_eq!(measured.rows, 2_000, "the update that worked out every row");
    assert!(measured.fuel > 1_000_000, "{measured:?}");
    let mut asked_at = |fuel: u64| {
        host.older.requests.clear();
        host.older.costs.insert(
            sma,
            PluginCost {
                fuel,
                ..measured.clone()
            },
        );
        asked_from(&mut host, source)
    };
    assert_eq!(
        asked_at(FUEL_PER_REQUEST / 2),
        Some(-10_000),
        "fuel for 3,000 rows, so a whole page"
    );
    assert_eq!(
        asked_at(FUEL_PER_REQUEST / 10 * 6),
        Some(-5_000),
        "fuel for 2,500 rows, so 500 more"
    );
    assert_eq!(
        asked_at(FUEL_PER_REQUEST / 100 * 73),
        None,
        "fuel for 2,054 rows, so too few more to ask for"
    );
    host.older.requests.clear();
    host.graph_mut().remove(sma);
    assert_eq!(
        asked_from(&mut host, source),
        Some(-10_000),
        "with no indicator behind it there is room"
    );
}

#[test]
fn a_plugin_that_failed_is_asked_again_once_it_is_built_again() {
    let mut host = host(&empty_folder("older-rebuilt"));
    // Without the network its fetch fails, and so does its update.
    let wasm = wasm("achart-test-plugin-history");
    let plugin = host.load_plugin(&wasm, &[Permission::Storage]).unwrap();
    let node = host
        .add_node(&plugin, no_settings(), YourDefaults::none())
        .unwrap();
    wake_and_step(&mut host, node, 100 * SECOND);
    assert!(
        host.ask_for_older(node, shown(node, 40 * SECOND)),
        "the first request"
    );
    assert!(host.step(Timestamp(101 * SECOND)).is_err(), "it fails");
    host.graph_mut().wake(node);
    // It starts over, with a bar at a later time.
    host.step(Timestamp(110 * SECOND)).unwrap();
    assert!(
        !host.ask_for_older(node, shown(node, 40 * SECOND)),
        "not after a failure"
    );

    host.with_factory(|graph, factory| graph.restart(node, factory))
        .unwrap();
    host.step(Timestamp(120 * SECOND)).unwrap();
    assert!(
        host.ask_for_older(node, shown(node, 40 * SECOND)),
        "a new build"
    );
}

#[test]
fn an_indicator_added_to_a_full_source_has_fuel_for_it() {
    let rows = i64::try_from(MAX_LOADED_ROWS).unwrap();
    let (host, _, sma) = with_sma("older-added", rows, 200);
    let fuel = host.older.costs[&sma].fuel;
    assert!(fuel < FUEL_PER_REQUEST / 4 * 3, "it took {fuel}");
}

#[test]
fn an_indicator_that_already_failed_doesnt_hold_the_others_back() {
    let (mut host, source, sma) = with_sma("older-failed-indicator", 2_000, 20);
    if let Some(update) = host.older.costs.get_mut(&sma) {
        update.fuel = FUEL_PER_REQUEST;
    }
    assert_eq!(asked_from(&mut host, source), None, "it still works");
    host.note_fuel(Timestamp(0), &BTreeSet::from([sma]));
    assert_eq!(asked_from(&mut host, source), Some(-10_000), "it failed");
}

/// `count` rows `gap` ns apart from `start`.
fn rows_from(start: i64, count: i64, gap: i64) -> impl Iterator<Item = i64> {
    (0..count).map(move |row| start + row * gap)
}

#[test]
fn the_usual_gap_is_that_of_the_densest_half_of_the_rows() {
    let weekend = 40_000;
    let bursts = (0..10).flat_map(|burst| rows_from(burst * 10_000_000_000, 30, 1_000));
    let cases: [(&str, Vec<i64>, Option<i128>); 9] = [
        ("no rows", vec![], None),
        ("one row", vec![5], None),
        ("one gap, which may be a weekend", vec![0, weekend], None),
        ("two gaps", vec![0, 10, 30], Some(10)),
        ("a weekend first", vec![0, weekend, weekend + 10], Some(10)),
        (
            "a weekend in the middle",
            rows_from(0, 50, 10)
                .chain(rows_from(weekend, 50, 10))
                .collect(),
            Some(10),
        ),
        // 150 trades in a row take at least four pauses and 29 us.
        ("bursts of 30 trades", bursts.collect(), Some(268_456_570)),
        (
            "a burst at one time",
            std::iter::repeat_n(0, 40).chain([100]).collect(),
            None,
        ),
        ("all at one time", vec![7; 40], None),
    ];
    for (case, times, gap) in cases {
        let times: Vec<Timestamp> = times.into_iter().map(Timestamp).collect();
        assert_eq!(usual_gap(&times), gap, "{case}");
    }
}

#[test]
fn a_span_grows_by_steps_up_to_its_limit() {
    let first = Timestamp(100_000);
    let span = |from, at_limit| Span {
        from: Timestamp(from),
        at_limit,
    };
    let by_gap = |step, room| span_of_rows(first, 10, step, room);
    assert_eq!(by_gap(0, 1_001), span(90_000, false), "a page");
    assert_eq!(by_gap(0, 1_000), span(90_000, true), "room for a page");
    assert_eq!(by_gap(0, 300), span(97_000, true), "room for less");
    assert_eq!(by_gap(2, 5_000), span(60_000, false), "four pages");
    assert_eq!(by_gap(40, 5_000), span(50_000, true), "far more pages");
    let without_gap = |step| span_without_gap(first, step, Timestamp(100_000 - 10_240));
    assert_eq!(without_gap(0), span(99_990, false), "a 1024th");
    assert_eq!(without_gap(1), span(99_960, false), "four times as long");
    assert_eq!(without_gap(4), span(97_440, false), "a quarter");
    assert_eq!(without_gap(5), span(89_760, true), "all of it");
    assert_eq!(without_gap(9), span(89_760, true), "no more than that");
    assert_eq!(
        span_without_gap(first, 0, Timestamp(99_990)),
        span(99_999, false),
        "at least a nanosecond"
    );
}

/// A request at step 3 to no source, which updated since.
fn request(by_gap: bool, at_limit: bool) -> Request {
    let mut graph = achart_core::Graph::new();
    let node = testing::rows(&mut graph, vec![0]).unwrap();
    Request {
        source: Source {
            description: NodeDescription {
                kind: "rows".into(),
                settings: Vec::new(),
                settings_version: 1,
            },
            meter: None,
        },
        port: node.output(0),
        first: Timestamp(0),
        shown: shown(node, -100),
        span_step: 3,
        rows: 1,
        by_gap,
        at_limit,
        state: RequestState::Read(Timestamp(0)),
    }
}

#[test]
fn the_next_span_is_longer_only_after_one_that_brought_nothing() {
    let next = |request: &Request| request.next_span_step(Some(10));
    assert_eq!(next(&request(true, false)), 4, "nothing came");
    assert_eq!(next(&request(true, true)), 3, "it can't be longer");
    let answered = Request {
        state: RequestState::Answered(Timestamp(0)),
        ..request(true, false)
    };
    assert_eq!(next(&answered), 3, "rows came");
    let by_time = request(false, true);
    assert_eq!(next(&by_time), 0, "the gap is known now");
    assert_eq!(request(false, false).next_span_step(None), 4, "it isn't");
}

#[test]
fn an_answer_of_a_page_shortens_the_next_span() {
    let by_gap = request(true, false);
    assert_eq!(by_gap.step_after_answer(1_000), 2, "a page");
    assert_eq!(by_gap.step_after_answer(999), 3, "less than a page");
    assert_eq!(request(false, false).step_after_answer(5), 0, "a new unit");
}

#[test]
fn a_source_is_full_with_less_than_a_hundred_rows_of_room() {
    for (rows, asked) in [(19_900, Some(-1_000)), (19_901, None)] {
        let mut host = host(&empty_folder("older-room"));
        let times = rows_from(0, rows, 10).collect();
        let source = testing::rows(host.graph_mut(), times).unwrap();
        host.step(Timestamp(0)).unwrap();
        assert_eq!(asked_from(&mut host, source), asked, "{rows} rows");
    }
}

/// Makes the heaviest update of `sma` take half the fuel there is, for its 2,000 rows.
fn make_heavy(host: &mut Host, sma: NodeId) {
    let cost = host.older.costs.get_mut(&sma).unwrap();
    assert_eq!(cost.rows, 2_000);
    cost.fuel = FUEL_PER_REQUEST / 2;
}

#[test]
fn only_plugins_a_source_feeds_forward_limit_its_room() {
    let (mut host, source, sma) = with_sma("older-feedback", 2_000, 20);
    make_heavy(&mut host, sma);
    assert_eq!(host.room_for_rows(source), 1_000, "fuel for 3,000 rows");
    let other = testing::rows(host.graph_mut(), vec![0, 10, 20]).unwrap();
    host.step(Timestamp(0)).unwrap();
    assert_eq!(host.room_for_rows(other), 19_997, "it feeds nothing");
    let wire = |edge| {
        let mut wires = host.graph().connections(sma).into_iter();
        wires.any(|wire| wire.edge == edge && wire.to.node == sma)
    };
    assert!(wire(Edge::Forward));
    host.graph_mut().disconnect(sma.input(0));
    host.graph_mut()
        .connect_feedback(source.output(0), sma.input(0))
        .unwrap();
    assert_eq!(host.room_for_rows(source), 18_000, "a feedback edge");
}

#[test]
fn a_plugins_heaviest_update_counts_until_it_is_built_again() {
    let (mut host, source, sma) = with_sma("older-heaviest", 2_000, 20);
    for (rows, heaviest) in [(4_000, 4_000), (10, 4_000)] {
        let times = rows_from(0, rows, 10).collect();
        let other = testing::rows(host.graph_mut(), times).unwrap();
        host.graph_mut().disconnect(sma.input(0));
        host.graph_mut()
            .connect(other.output(0), sma.input(0))
            .unwrap();
        host.step(Timestamp(1)).unwrap();
        let cost = &host.older.costs[&sma];
        assert_eq!(cost.rows, heaviest, "after an update of {rows} rows");
    }
    host.graph_mut().disconnect(sma.input(0));
    host.graph_mut()
        .connect(source.output(0), sma.input(0))
        .unwrap();
    let cost = host.older.costs.get_mut(&sma).unwrap();
    cost.fuel = FUEL_PER_REQUEST;
    assert_eq!(host.room_for_rows(source), 1_000, "fuel for 3,000 rows");
    host.with_factory(|graph, factory| graph.restart(sma, factory))
        .unwrap();
    assert_eq!(host.room_for_rows(source), 18_000, "it hasn't run yet");
}

#[test]
fn an_indicator_with_no_rows_says_nothing_of_its_cost() {
    let (host, _, sma) = with_sma("older-no-rows", 0, 20);
    assert!(!host.older.costs.contains_key(&sma));
}
