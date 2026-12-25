use std::collections::{BTreeMap, BTreeSet};
use std::net::TcpListener;

use achart_abi::manifest::Permission;
use achart_abi::{Settings, SettingsCodec};
use achart_chart::testing;
use achart_core::{ChartId, Edge, HostEdit, NodeDescription, NodeId, OutputPort, Timestamp};
use achart_view::{ChartRange, Latest};

use super::{
    Gaps, Held, PluginCost, Request, RequestState, Search, Shown, Span, gaps_in, span_at,
    span_lengths,
};
use crate::host::tests::test_broker::{native, viewer};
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
        host.older.asked.clear();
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
    host.older.asked.clear();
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
fn the_gaps_leave_out_a_weekend_and_count_the_pauses_between_trades() {
    let weekend = 40_000;
    let bursts = (0..10).flat_map(|burst| rows_from(burst * 10_000_000_000, 30, 1_000));
    let gaps = |usual, wide| Some(Gaps { usual, wide });
    let same = |gap| gaps(gap, gap);
    let cases: [(&str, Vec<i64>, Option<Gaps>); 11] = [
        ("no rows", vec![], None),
        ("one row", vec![5], None),
        ("one gap, which may be a weekend", vec![0, weekend], None),
        ("two gaps", vec![0, 10, 30], same(10)),
        ("a weekend first", vec![0, weekend, weekend + 10], same(10)),
        (
            "a weekend in the middle",
            rows_from(0, 50, 10)
                .chain(rows_from(weekend, 50, 10))
                .collect(),
            same(10),
        ),
        // 150 trades in a row take at least four pauses and 29 us.
        ("bursts of 30 trades", bursts.collect(), same(268_456_570)),
        // The mean of 9 of its 10 gaps of 100 and its 10 of 1.
        (
            "a long burst",
            rows_from(0, 11, 100)
                .chain(rows_from(1_001, 10, 1))
                .collect(),
            gaps(1, 47),
        ),
        (
            "a long burst at one time",
            rows_from(0, 11, 100)
                .chain(std::iter::repeat_n(1_000, 10))
                .collect(),
            same(47),
        ),
        (
            "almost all at one time",
            std::iter::repeat_n(0, 40).chain([100]).collect(),
            None,
        ),
        ("all at one time", vec![7; 40], None),
    ];
    for (case, times, expected) in cases {
        let times: Vec<Timestamp> = times.into_iter().map(Timestamp).collect();
        assert_eq!(gaps_in(&times), expected, "{case}");
    }
}

#[test]
fn a_span_grows_by_steps_up_to_its_limit() {
    let first = Timestamp(100_000);
    let span = |from, at_limit| Span {
        from: Timestamp(from),
        at_limit,
    };
    let by_gap = |step, room| span_at(first, step, &span_lengths(&[10], room, 0));
    assert_eq!(by_gap(0, 1_001), span(90_000, false), "a page");
    assert_eq!(by_gap(0, 1_000), span(90_000, true), "room for a page");
    assert_eq!(by_gap(0, 300), span(97_000, true), "room for less");
    assert_eq!(by_gap(2, 5_000), span(60_000, false), "four pages");
    assert_eq!(by_gap(3, 5_000), span(50_000, true), "all the room");
    assert_eq!(by_gap(40, 5_000), span(50_000, true), "no more than that");
    let by_two = |step| span_at(first, step, &span_lengths(&[10, 30], 2_500, 0));
    assert_eq!(by_two(2), span(75_000, false), "all the room by the first");
    assert_eq!(by_two(3), span(70_000, false), "a page by the second");
    assert_eq!(by_two(4), span(40_000, false), "two");
    assert_eq!(by_two(5), span(25_000, true), "all the room by the second");
    let level = span_lengths(&[10, 30], 3_000, 0);
    assert_eq!(level, [10_000, 20_000, 30_000, 60_000, 90_000]);
    // A 1024th of the way back, then four times as long each time.
    let by_time = span_lengths(&[], 5_000, 10_240);
    assert_eq!(by_time, [10, 40, 160, 640, 2_560, 10_240]);
    assert_eq!(span_lengths(&[], 5_000, 40), [2, 10, 40], "whole ns only");
    let both = span_lengths(&[1], 1_000, 10_240);
    assert_eq!(both, [1_000, 2_560, 10_240], "by the gap first");
}

/// A search whose latest request had the span of step 3.
fn search(own_gap: bool, at_limit: bool) -> Search {
    Search {
        step: 3,
        own_gap,
        at_limit,
        ended: None,
    }
}

#[test]
fn the_next_span_is_longer_after_one_that_brought_little() {
    let at = Timestamp(7);
    let got = |got_older| Held {
        first: Some(Timestamp(0)),
        rows: 1,
        got_older,
    };
    let answer = |state, came| Request {
        state,
        came,
        held: vec![got(true)],
        ..request(&[Some(0)])
    };
    let step = |search: Search, state, came| {
        let after = search.after(&answer(state, came));
        assert_eq!(after.ended, None);
        after.step
    };
    let by_gap = search(true, false);
    assert_eq!(step(by_gap, RequestState::Read(at), 0), 4, "nothing");
    assert_eq!(step(by_gap, RequestState::Answered(at), 99), 4, "too few");
    assert_eq!(step(by_gap, RequestState::Answered(at), 100), 3, "some");
    assert_eq!(step(by_gap, RequestState::Answered(at), 999), 3, "some");
    assert_eq!(step(by_gap, RequestState::Answered(at), 1_000), 2, "a page");
    assert_eq!(step(by_gap, RequestState::Failed(at), 0), 3, "a failure");
    let longest = search(true, true);
    assert_eq!(step(longest, RequestState::Answered(at), 5), 3, "too few");
    let by_time = search(false, true);
    assert_eq!(step(by_time, RequestState::Answered(at), 5), 0, "any");
    let elsewhere = Request {
        held: vec![got(false), got(true)],
        ..answer(RequestState::Answered(at), 5_000)
    };
    assert_eq!(by_gap.after(&elsewhere).step, 4, "on other outputs alone");
    let ended = longest.after(&answer(RequestState::Read(at), 0));
    let expected = Search {
        ended: Some(at),
        ..longest
    };
    assert_eq!(ended, expected, "the longest brought nothing");
}

/// A request to a source whose outputs held `firsts`, ten rows each.
fn request(firsts: &[Option<i64>]) -> Request {
    let mut graph = achart_core::Graph::new();
    let node = testing::rows(&mut graph, vec![0]).unwrap();
    Request {
        port: node.output(0),
        shown: shown(node, -100),
        held: held(firsts, 10),
        came: 0,
        state: RequestState::Sent,
    }
}

fn held(firsts: &[Option<i64>], rows: usize) -> Vec<Held> {
    let first = |&first: &Option<i64>| Held {
        first: first.map(Timestamp),
        rows,
        got_older: false,
    };
    firsts.iter().map(first).collect()
}

#[test]
fn rows_on_any_output_answer_a_request() {
    // Charts read the first two outputs of three.
    let mut request = request(&[Some(50), Some(80), Some(90)]);
    let node = request.port.node;
    request.shown.starts.insert(node.output(1), Timestamp(0));
    // Whether the source got older rows, and whether it lost some.
    let cases = [
        ([Some(50), Some(80), Some(90)], (false, false)),
        ([Some(50), Some(79), Some(90)], (true, false)),
        ([Some(50), Some(80), Some(89)], (true, false)),
        ([Some(49), Some(81), Some(90)], (true, true)),
        ([Some(50), None, Some(90)], (false, true)),
        ([Some(50), Some(80), Some(91)], (false, false)),
        ([Some(50), Some(80), None], (false, false)),
    ];
    for (now, expected) in cases {
        let now = held(&now, 10);
        let found = (request.got_older(&now), request.lost_rows(&now));
        assert_eq!(found, expected, "{now:?}");
    }
}

#[test]
fn only_rows_on_other_outputs_alone_limit_the_next_span() {
    let mut host = host(&empty_folder("older-others"));
    let node = testing::rows(host.graph_mut(), vec![0, 10, 20]).unwrap();
    host.step(Timestamp(0)).unwrap();
    let mut latest = request(&[Some(20)]);
    latest.port = node.output(0);
    latest.note_rows(&held(&[Some(0)], 12));
    assert_eq!(host.gap_of_others(&latest, node.output(0)), None, "its own");
    latest.port = node.output(1);
    assert_eq!(host.gap_of_others(&latest, node.output(1)), Some(10));
    assert_eq!(host.gap_of_others(&latest, node.output(0)), None);
}

#[test]
fn an_answer_in_parts_counts_as_one() {
    let mut request = request(&[Some(50), Some(80)]);
    let mut part = held(&[Some(40), Some(80)], 14);
    part[1].rows = 10;
    request.note_rows(&part);
    assert_eq!((request.came, request.found()), (4, true));
    assert!(!request.got_older(&part));
    request.note_rows(&held(&[Some(30), Some(80)], 25));
    assert_eq!(request.came, 15, "since the request");
    assert!(request.found());
    let mut other = self::request(&[Some(50), Some(80)]);
    other.note_rows(&held(&[Some(50), Some(70)], 14));
    assert_eq!(
        (other.came, other.found()),
        (4, false),
        "on the other output"
    );
}

#[test]
fn a_chart_pans_on_when_it_shows_earlier_times_in_another_range() {
    let request = request(&[Some(0)]);
    let node = request.port.node;
    let shown_in_range = |from| Shown {
        ranges: BTreeMap::from([(
            ChartId(0),
            ChartRange::Latest(Latest::new(1.0, 0.0).unwrap()),
        )]),
        ..shown(node, from)
    };
    assert!(request.was_panned_on(&shown_in_range(-101)));
    assert!(!request.was_panned_on(&shown_in_range(-100)), "as early");
    assert!(!request.was_panned_on(&shown(node, -101)), "the same range");
}

#[test]
fn the_longest_output_a_chart_starts_before_is_searched_first() {
    let mut host = host(&empty_folder("older-order"));
    let mut add = |times| testing::rows(host.graph_mut(), times).unwrap().output(0);
    let ports: [OutputPort; 4] = [
        add(vec![10, 20]),
        add(vec![10, 20, 30]),
        add(vec![0, 10, 20, 30]),
        add(vec![]),
    ];
    host.step(Timestamp(0)).unwrap();
    let shown = Shown {
        starts: ports.map(|port| (port, Timestamp(0))).into(),
        ranges: BTreeMap::new(),
    };
    assert_eq!(host.ports_to_search(&shown), [ports[1], ports[0]]);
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
fn a_panel_that_shows_a_source_limits_its_room() {
    let (mut host, source, sma) = with_sma("older-viewed", 2_000, 20);
    make_heavy(&mut host, sma);
    // The indicator's node becomes a panel, which spends what the indicator did.
    let panel = sma;
    let graph = host.graph_mut();
    let bars = graph.output_schema(source.output(0)).unwrap().clone();
    let mut build = |_: &NodeDescription| Ok(viewer(vec![bars.clone()]));
    graph.replace(panel, native("viewer"), &mut build).unwrap();
    graph.disconnect(panel.input(0)).unwrap();
    assert_eq!(host.room_for_rows(source), 18_000, "it feeds nothing");
    host.graph_mut()
        .connect_view(source.output(0), panel.input(0))
        .unwrap();
    assert_eq!(host.room_for_rows(source), 1_000, "fuel for 3,000 rows");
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
