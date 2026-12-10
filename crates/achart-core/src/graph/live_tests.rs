//! Which changes carry history (ADR 0037, ADR 0044): a node's appends stay appends after a
//! revise of rows that arrived live, and go on as revises after anything else.

use super::replay_tests::describe;
use super::run::{Key, key_at};
use super::tests::{
    add_probe, bar, bars, bars_at, bars_output, close_column, needs_close, script, time_column,
};
use super::{Context, Graph, Input, Node, NodeDescription, NodeError};
use crate::change::Change;
use crate::column::{Column, ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::schema::Schema;
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// A node that answers each update with one new row, dated at its input's last row, as a
/// strategy adds an order on the bar it just saw, so what reaches its consumers shows whether
/// the graph kept it an append. A row is never dated before the one it sent last, which the
/// key's order rules out.
#[derive(Debug, Default)]
struct Tick {
    last_sent: i64,
}

impl Node for Tick {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            return Ok(vec![vec![Change::Reset(bars(&[]))]]);
        }
        let last = inputs
            .first()
            .and_then(|input| time_column(input.dataset).last())
            .map_or(0, |time| time.0);
        self.last_sent = self.last_sent.max(last);
        Ok(vec![vec![Change::Append(bar(self.last_sent, 0.0))]])
    }
}

/// A node with one input that sends what `answers` holds next on each update.
#[derive(Debug)]
struct Answers(VecDeque<Vec<Change>>);

impl Node for Answers {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![self.0.pop_front().unwrap_or_default()])
    }
}

/// Runs `chain`, a source and the nodes after it, each feeding the next, then a probe, for
/// `steps` steps, and returns what the probe got in each.
fn run_chain(chain: Vec<Box<dyn Node>>, steps: usize) -> Vec<Vec<Change>> {
    run_chain_at(chain, &vec![0; steps])
}

/// Runs `chain` as [`run_chain`] does, with one step at each of `times`.
fn run_chain_at(chain: Vec<Box<dyn Node>>, times: &[i64]) -> Vec<Vec<Change>> {
    let mut graph = Graph::with_seed(1);
    let ids: Vec<_> = chain
        .into_iter()
        .map(|node| graph.add_node(node, describe("node")))
        .collect();
    let (probe, seen) = add_probe(&mut graph);
    for pair in ids.windows(2) {
        if let [from, to] = pair {
            graph.connect(from.output(0), to.input(0)).unwrap();
        }
    }
    let (Some(&source), Some(last)) = (ids.first(), ids.last()) else {
        panic!("a chain needs a source");
    };
    graph.connect(last.output(0), probe.input(0)).unwrap();
    for &now in times {
        graph.wake(source);
        graph.step(Timestamp(now)).unwrap();
    }
    seen.seen()
}

/// Checks each of `steps`, a change a source sends after a reset to `history` and whether a
/// [`Tick`] after it then still appends, as `why` says.
fn check_ticks(history: Dataset, steps: &[(Change, bool, &str)]) {
    let batches = core::iter::once(vec![Change::Reset(history)])
        .chain(steps.iter().map(|(change, _, _)| vec![change.clone()]));
    let chain: Vec<Box<dyn Node>> = vec![script(batches), Box::<Tick>::default()];
    let seen = run_chain(chain, steps.len() + 1);
    // The first update is the reset.
    for ((_, appended, why), changes) in steps.iter().zip(seen.iter().skip(1)) {
        assert_eq!(
            matches!(changes.as_slice(), [Change::Append(_)]),
            *appended,
            "{why}: got {changes:?}"
        );
    }
    assert_eq!(
        seen.len(),
        steps.len() + 1,
        "the tick updated in every step"
    );
}

/// Bars at `times`, each with a close of 0.
fn bars_at_times(times: &[i64]) -> Dataset {
    let times: Vec<Timestamp> = times.iter().copied().map(Timestamp).collect();
    bars_at(&times, &vec![0.0; times.len()])
}

#[test]
fn a_revise_of_live_rows_keeps_appends_appends() {
    check_ticks(
        bars_at_times(&[1, 2]),
        &[
            (Change::Append(bars_at_times(&[5])), true, "a live row"),
            (
                Change::Revise {
                    rows: 2..3,
                    with: bars_at_times(&[5, 6]),
                },
                true,
                "rewrites the first live row and adds one, as `Align::new` does while a bar forms",
            ),
            (
                Change::Revise {
                    rows: 3..4,
                    with: bars_at_times(&[6, 7]),
                },
                true,
                "rewrites only rows after the first live one",
            ),
            (
                Change::UpdateLast(bars_at_times(&[7])),
                true,
                "updates the last row",
            ),
            (
                Change::Revise {
                    rows: 3..4,
                    with: bars_at_times(&[]),
                },
                true,
                "removes live rows, leaving the first",
            ),
        ],
    );
}

#[test]
fn a_revise_that_reaches_older_rows_carries_history() {
    check_ticks(
        bars_at_times(&[1, 2]),
        &[
            (Change::Append(bars_at_times(&[5])), true, "a live row"),
            (
                Change::Revise {
                    rows: 1..3,
                    with: bars_at_times(&[2, 5, 6]),
                },
                false,
                "starts at row 1, which came with the reset",
            ),
            (
                Change::Revise {
                    rows: 2..4,
                    with: bars_at_times(&[5, 6]),
                },
                false,
                "starts at the row that was live, but the last revise left no live rows",
            ),
            (
                Change::Append(bars_at_times(&[8])),
                true,
                "a live row again",
            ),
            (
                Change::Revise {
                    rows: 4..5,
                    with: bars_at_times(&[8, 9]),
                },
                true,
                "rewrites the rows from that append on",
            ),
        ],
    );
}

#[test]
fn rows_dated_before_the_first_live_row_carry_history() {
    let live = (Change::Append(bars_at_times(&[5])), true, "a live row");
    check_ticks(
        bars_at_times(&[]),
        &[
            live.clone(),
            (
                Change::Revise {
                    rows: 0..0,
                    with: bars_at_times(&[1, 2]),
                },
                false,
                "older rows loaded in front of an output whose every row arrived live",
            ),
        ],
    );
    check_ticks(
        bars_at_times(&[1]),
        &[
            live.clone(),
            (
                Change::Revise {
                    rows: 1..2,
                    with: bars_at_times(&[3, 5]),
                },
                false,
                "fills the gap before the first live row while rewriting it",
            ),
        ],
    );
    check_ticks(
        bars_at_times(&[1]),
        &[
            live,
            (
                Change::Revise {
                    rows: 1..2,
                    with: bars_at_times(&[]),
                },
                false,
                "removes every live row",
            ),
        ],
    );
}

#[test]
fn rows_added_at_the_end_of_history_carry_history() {
    let at_end = |row: usize, time| Change::Revise {
        rows: row..row,
        with: bars_at_times(&[time]),
    };
    let why = "added as bar replay adds the bars its clock reaches, to an output with no live row";
    check_ticks(
        bars_at_times(&[1, 2]),
        &[(at_end(2, 3), false, why), (at_end(3, 4), false, why)],
    );
}

#[test]
fn every_change_of_a_step_driven_by_history_carries_it() {
    let source = script([
        vec![Change::Reset(bars_at_times(&[1]))],
        vec![Change::Append(bars_at_times(&[5]))],
        vec![Change::Revise {
            rows: 0..0,
            with: bars_at_times(&[0]),
        }],
        vec![Change::Append(bars_at_times(&[6]))],
    ]);
    // Each of its changes would keep its live rows, but the third answers the source's older
    // rows, so only that step's row is held back.
    let middle = Answers(VecDeque::from([
        vec![Change::Reset(bars_at_times(&[1]))],
        vec![Change::Append(bars_at_times(&[5]))],
        vec![Change::UpdateLast(bars_at_times(&[5]))],
        vec![Change::Append(bars_at_times(&[6]))],
    ]));
    let chain: Vec<Box<dyn Node>> = vec![source, Box::new(middle), Box::<Tick>::default()];
    let appends: Vec<bool> = run_chain(chain, 4)
        .iter()
        .skip(1)
        .map(|changes| matches!(changes.as_slice(), [Change::Append(_)]))
        .collect();
    assert_eq!(appends, [true, false, true]);
}

#[test]
fn an_append_after_a_change_carrying_history_goes_on_as_a_revise() {
    let source = script([
        vec![Change::Reset(bars_at_times(&[1, 2]))],
        vec![Change::UpdateLast(bars_at_times(&[2]))],
    ]);
    // The second answer rewrites row 0, which came with the reset, then appends.
    let rewrite = Change::Revise {
        rows: 0..2,
        with: bars_at_times(&[1, 2]),
    };
    let middle = Answers(VecDeque::from([
        vec![Change::Reset(bars_at_times(&[1, 2]))],
        vec![rewrite.clone(), Change::Append(bars_at_times(&[3]))],
    ]));
    let chain: Vec<Box<dyn Node>> = vec![source, Box::new(middle)];
    let seen = run_chain(chain, 2);
    assert_eq!(
        seen.get(1),
        Some(&vec![
            rewrite,
            Change::Revise {
                rows: 2..2,
                with: bars_at_times(&[3]),
            },
        ]),
        "the append comes after rows that carry history, so it may be history too"
    );
}

#[test]
fn keys_compare_only_with_keys_of_their_type() {
    let cases = [
        (Key::F64(2.0), Key::F64(1.0), true),
        (Key::F64(1.0), Key::F64(1.0), true),
        (Key::F64(1.0), Key::F64(2.0), false),
        (Key::I64(2), Key::I64(1), true),
        (Key::I64(1), Key::I64(1), true),
        (Key::I64(1), Key::I64(2), false),
        (
            Key::Timestamp(Timestamp(2)),
            Key::Timestamp(Timestamp(1)),
            true,
        ),
        (
            Key::Timestamp(Timestamp(1)),
            Key::Timestamp(Timestamp(1)),
            true,
        ),
        (
            Key::Timestamp(Timestamp(1)),
            Key::Timestamp(Timestamp(2)),
            false,
        ),
        (Key::I64(2), Key::F64(1.0), false),
        (Key::F64(2.0), Key::Timestamp(Timestamp(1)), false),
    ];
    for (key, other, expected) in cases {
        assert_eq!(
            key.is_at_or_after(other),
            expected,
            "{key:?} is at or after {other:?}"
        );
    }
}

#[test]
fn key_at_reads_each_key_type() {
    let keyed = |values| Dataset::new(vec![Column::new("k", values)], Some("k")).unwrap();
    let floats = keyed(ColumnValues::F64(vec![1.0, 2.0]));
    assert_eq!(key_at(&floats, 1), Some(Key::F64(2.0)));
    assert_eq!(
        key_at(&keyed(ColumnValues::I64(vec![3, 4])), 1),
        Some(Key::I64(4))
    );
    assert_eq!(
        key_at(&keyed(ColumnValues::Timestamp(vec![Timestamp(5)])), 0),
        Some(Key::Timestamp(Timestamp(5)))
    );
    assert_eq!(key_at(&floats, 2), None, "no such row");
    let unkeyed = Dataset::new(vec![Column::new("k", ColumnValues::I64(vec![1]))], None).unwrap();
    assert_eq!(key_at(&unkeyed, 0), None, "no key");
}

/// A node with two inputs that reads the hour forming on input 1 itself, as a strategy that
/// looks up a higher timeframe does: once that hour's close is above 0, it adds a row for each
/// row of input 0 in the hour, the first time it sees it so.
#[derive(Debug, Default)]
struct HourLookup {
    fired: bool,
}

impl Node for HourLookup {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close(), needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            self.fired = false;
            return Ok(vec![vec![Change::Reset(bars(&[]))]]);
        }
        let (Some(minutes), Some(hours)) = (inputs.first(), inputs.get(1)) else {
            return Ok(vec![Vec::new()]);
        };
        let hours = hours.dataset;
        let last = hours.row_count().saturating_sub(1);
        let (Some(&hour), Some(&close)) =
            (time_column(hours).get(last), close_column(hours).get(last))
        else {
            return Ok(vec![Vec::new()]);
        };
        if self.fired || close <= 0.0 {
            return Ok(vec![Vec::new()]);
        }
        self.fired = true;
        let in_hour: Vec<i64> = time_column(minutes.dataset)
            .iter()
            .filter(|time| **time >= hour)
            .map(|time| time.0)
            .collect();
        Ok(vec![vec![Change::Append(bars_at_times(&in_hour))]])
    }
}

/// What a [`HourLookup`] fed by `minutes` and `hours`, two sources each running its batches,
/// sent in each step after its reset.
fn hour_lookup_sends(minutes: Vec<Vec<Change>>, hours: Vec<Vec<Change>>) -> Vec<Vec<Change>> {
    let steps = minutes.len().max(hours.len());
    let mut graph = Graph::with_seed(1);
    let minutes = graph.add_node(script(minutes), describe("node"));
    let hours = graph.add_node(script(hours), describe("node"));
    let lookup = graph.add_node(Box::<HourLookup>::default(), describe("node"));
    let (probe, seen) = add_probe(&mut graph);
    graph.connect(minutes.output(0), lookup.input(0)).unwrap();
    graph.connect(hours.output(0), lookup.input(1)).unwrap();
    graph.connect(lookup.output(0), probe.input(0)).unwrap();
    for _ in 0..steps {
        graph.wake(minutes);
        graph.wake(hours);
        graph.step(Timestamp(0)).unwrap();
    }
    seen.seen().into_iter().skip(1).collect()
}

#[test]
fn rows_a_node_dates_before_its_inputs_live_rows_carry_history() {
    // The session starts at minute 12, with minutes 10 to 12 and the hours from minutes 0 and
    // 10 as history. Minute 13 arrives live while the hour from 10, still forming, turns up.
    let minutes = vec![
        vec![Change::Reset(bars_at_times(&[10, 11, 12]))],
        vec![Change::Append(bars_at_times(&[13]))],
    ];
    let hour_turns_up = vec![
        vec![Change::Reset(bars_at(
            &[Timestamp(0), Timestamp(10)],
            &[0.0, 0.0],
        ))],
        vec![Change::UpdateLast(bars_at(&[Timestamp(10)], &[1.0]))],
    ];
    let sent = hour_lookup_sends(minutes.clone(), hour_turns_up);
    assert_eq!(
        sent,
        [vec![Change::Revise {
            rows: 0..0,
            with: bars_at_times(&[10, 11, 12, 13]),
        }]],
        "rows dated at minutes 10 to 12, which came as history, go on as a revise"
    );
    // The same hour, but it arrived live: the minutes in it before 13 are still history.
    let hour_live = vec![
        vec![Change::Reset(bars(&[]))],
        vec![Change::Append(bars_at(&[Timestamp(10)], &[1.0]))],
    ];
    let sent = hour_lookup_sends(minutes, hour_live.clone());
    assert!(
        is_one_revise(&sent),
        "an hour that arrived live doesn't make older minutes live: got {sent:?}"
    );
    // No minute arrived live, but minute 12 is forming: the live end starts there.
    let minute_forms = vec![
        vec![Change::Reset(bars_at_times(&[10, 11, 12]))],
        vec![Change::UpdateLast(bars_at_times(&[12]))],
    ];
    let sent = hour_lookup_sends(minute_forms, hour_live);
    assert!(
        is_one_revise(&sent),
        "minutes before the forming one are history: got {sent:?}"
    );
}

/// Whether `sent` is one step that sent one revise.
fn is_one_revise(sent: &[Vec<Change>]) -> bool {
    matches!(sent, [changes] if matches!(changes.as_slice(), [Change::Revise { .. }]))
}

#[test]
fn rows_a_node_dates_at_its_inputs_live_rows_stay_appends() {
    // As above, but the hour starts at minute 13, the first that arrived live.
    let minutes = vec![
        vec![Change::Reset(bars_at_times(&[10, 11, 12]))],
        vec![Change::Append(bars_at_times(&[13]))],
    ];
    let hours = vec![
        vec![Change::Reset(bars_at(&[Timestamp(13)], &[0.0]))],
        vec![Change::UpdateLast(bars_at(&[Timestamp(13)], &[1.0]))],
    ];
    assert_eq!(
        hour_lookup_sends(minutes, hours),
        [vec![Change::Append(bars_at_times(&[13]))]],
        "the row is dated at the first live minute"
    );
}

#[test]
fn rows_dated_after_the_end_of_history_stay_appends() {
    check_ticks(
        bars_at_times(&[1, 2]),
        &[(
            Change::UpdateLast(bars_at_times(&[2])),
            true,
            "a row on the bar forming at the start, the live end",
        )],
    );
    // History ends at 2 and the first live row is 12, as when a session starts after a market
    // was closed. `Resample` appends the bucket from 10, which no history reached.
    let source = script([
        vec![Change::Reset(bars_at_times(&[1, 2]))],
        vec![Change::Append(bars_at_times(&[12]))],
    ]);
    let bucket = Answers(VecDeque::from([
        vec![Change::Reset(bars_at_times(&[0]))],
        vec![Change::Append(bars_at_times(&[10]))],
    ]));
    let seen = run_chain(vec![source, Box::new(bucket)], 2);
    assert_eq!(
        seen.get(1),
        Some(&vec![Change::Append(bars_at_times(&[10]))]),
        "a row dated after the last history row"
    );
}

/// A source whose answers a replay feeds back from the journal instead of calling it.
#[derive(Debug)]
struct Recorded(Box<dyn Node>);

impl Node for Recorded {
    fn inputs(&self) -> Vec<Schema> {
        self.0.inputs()
    }
    fn outputs(&self) -> Vec<Schema> {
        self.0.outputs()
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.0.update(context, inputs)
    }
    fn journaled(&self) -> bool {
        true
    }
}

/// A sink that records the changes it gets.
#[derive(Debug)]
struct Sink(Rc<RefCell<Vec<Vec<Change>>>>);

impl Node for Sink {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let changes = inputs.first().map(|input| input.changes.to_vec());
        self.0.borrow_mut().push(changes.unwrap_or_default());
        Ok(Vec::new())
    }
}

/// Builds `minutes` and `hours` as [`Recorded`] sources sending the batches given, a
/// [`HourLookup`], and a [`Sink`] that records into `seen`.
fn lookup_factory(
    minutes: Vec<Vec<Change>>,
    hours: Vec<Vec<Change>>,
    seen: &Rc<RefCell<Vec<Vec<Change>>>>,
) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    let seen = Rc::clone(seen);
    move |description| {
        let node: Box<dyn Node> = match description.kind.as_str() {
            "minutes" => Box::new(Recorded(script(minutes.clone()))),
            "hours" => Box::new(Recorded(script(hours.clone()))),
            "lookup" => Box::<HourLookup>::default(),
            _ => Box::new(Sink(Rc::clone(&seen))),
        };
        Ok(node)
    }
}

#[test]
fn a_replay_holds_back_the_same_appends() {
    let minutes = vec![
        vec![Change::Reset(bars_at_times(&[10, 11, 12]))],
        vec![Change::Append(bars_at_times(&[13]))],
        vec![Change::Append(bars_at_times(&[14]))],
    ];
    let hours = vec![
        vec![Change::Reset(bars_at(&[Timestamp(10)], &[0.0]))],
        vec![Change::UpdateLast(bars_at(&[Timestamp(10)], &[1.0]))],
    ];
    let live_seen = Rc::default();
    let mut nodes = lookup_factory(minutes, hours, &live_seen);
    let mut recorded = Graph::with_seed(3);
    let [minutes, hours, lookup, sink] = ["minutes", "hours", "lookup", "sink"]
        .map(|kind| recorded.add_described(describe(kind), &mut nodes).unwrap());
    recorded
        .connect(minutes.output(0), lookup.input(0))
        .unwrap();
    recorded.connect(hours.output(0), lookup.input(1)).unwrap();
    recorded.connect(lookup.output(0), sink.input(0)).unwrap();
    for step in 0..3 {
        recorded.wake(minutes);
        recorded.wake(hours);
        recorded.step(Timestamp(step)).unwrap();
    }
    // Sources that would send nothing if the replay called them.
    let replay_seen = Rc::default();
    let mut decoys = lookup_factory(Vec::new(), Vec::new(), &replay_seen);
    let mut replayed = Graph::with_seed(recorded.journal().seed);
    for step in &recorded.journal().steps {
        replayed.replay(step, &mut decoys).unwrap();
    }
    let live = live_seen.borrow().clone();
    assert!(
        live.iter()
            .any(|changes| matches!(changes.as_slice(), [Change::Revise { .. }])),
        "the live run held rows back: {live:?}"
    );
    assert_eq!(
        *replay_seen.borrow(),
        live,
        "the replay sent the same changes"
    );
}

#[test]
fn an_append_is_held_to_every_bound_of_its_own_key_type() {
    use super::run::appends_history;
    let at_five = Change::Append(bar(5, 1.0));
    let cases: [(&[Key], bool, &str); 5] = [
        (&[], false, "no bound"),
        (
            &[Key::Timestamp(Timestamp(4))],
            false,
            "a bound before the row",
        ),
        (&[Key::Timestamp(Timestamp(5))], true, "a bound at the row"),
        (&[Key::I64(9)], false, "a bound of another type"),
        // A bound of another type after the time bound used to hide it (ADR 0047).
        (
            &[Key::Timestamp(Timestamp(6)), Key::I64(1)],
            true,
            "a time bound after the row, and one of another type",
        ),
    ];
    for (ends, expected, case) in cases {
        assert_eq!(appends_history(&at_five, ends), expected, "{case}");
    }
    assert!(
        !appends_history(
            &Change::UpdateLast(bar(5, 1.0)),
            &[Key::Timestamp(Timestamp(9))]
        ),
        "only an append is dated"
    );
}

#[test]
fn keys_sort_before_only_keys_of_their_type() {
    let cases = [
        (Key::F64(1.0), Key::F64(2.0), true),
        (Key::F64(1.0), Key::F64(1.0), false),
        (Key::I64(1), Key::I64(2), true),
        (Key::I64(1), Key::I64(1), false),
        (
            Key::Timestamp(Timestamp(1)),
            Key::Timestamp(Timestamp(2)),
            true,
        ),
        (
            Key::Timestamp(Timestamp(2)),
            Key::Timestamp(Timestamp(2)),
            false,
        ),
        (Key::I64(1), Key::Timestamp(Timestamp(2)), false),
        (Key::Timestamp(Timestamp(1)), Key::F64(2.0), false),
    ];
    for (key, other, expected) in cases {
        assert_eq!(
            key.is_before(other),
            expected,
            "{key:?} is before {other:?}"
        );
    }
}

#[test]
fn a_change_bringing_rows_older_than_a_sources_window_is_stale() {
    use super::run::brings_stale_rows;
    let oldest_live = Some(Key::Timestamp(Timestamp(5)));
    let in_time = Change::Append(bar(5, 1.0));
    let late = Change::Append(bars_at_times(&[4, 9]));
    let cases = [
        (&in_time, oldest_live, false, "an append dated at the bound"),
        (
            &late,
            oldest_live,
            true,
            "an append whose first row is older",
        ),
        (&late, None, false, "a node with inputs"),
        (
            &late,
            Some(Key::I64(9)),
            false,
            "a bound of another key type",
        ),
        (
            &Change::UpdateLast(bar(4, 1.0)),
            oldest_live,
            true,
            "an update of the last row dated before the bound",
        ),
        (
            &Change::Revise {
                rows: 1..1,
                with: bar(4, 1.0),
            },
            oldest_live,
            true,
            "a revise bringing an older row",
        ),
        (
            &Change::Revise {
                rows: 0..1,
                with: bars_at_times(&[]),
            },
            oldest_live,
            false,
            "a revise bringing no rows",
        ),
        (
            &Change::Reset(bar(4, 1.0)),
            oldest_live,
            false,
            "a reset, which carries history anyway",
        ),
    ];
    for (change, bound, expected, case) in cases {
        assert_eq!(brings_stale_rows(change, bound), expected, "{case}");
    }
}

/// What a [`Tick`] sends after a source that resets to bars at 1 to 3 in a step at 3 and sends
/// `change` in a step at `now`, with the default window of 0.
fn tick_after(change: Change, now: i64) -> Vec<Change> {
    let batches = [vec![Change::Reset(bars_at_times(&[1, 2, 3]))], vec![change]];
    let chain: Vec<Box<dyn Node>> = vec![script(batches), Box::<Tick>::default()];
    run_chain_at(chain, &[3, now])
        .get(1)
        .cloned()
        .unwrap_or_default()
}

#[test]
fn a_late_change_from_a_source_holds_back_the_tick_behind_it() {
    // Each change comes in a step at 20, and every row it brings is dated before then.
    let late: [(Change, &str); 4] = [
        (
            Change::UpdateLast(bar(3, 2.0)),
            "an update of a bar that closed long ago",
        ),
        (
            Change::Revise {
                rows: 3..3,
                with: bar(4, 1.0),
            },
            "a revise adding a late bar at the end",
        ),
        (Change::Append(bar(5, 1.0)), "an append of a late bar"),
        (
            Change::Append(bar(19, 1.0)),
            "an append dated 1 before its step, with the default window",
        ),
    ];
    for (change, case) in late {
        let sent = tick_after(change, 20);
        assert!(
            matches!(sent.as_slice(), [Change::Revise { .. }]),
            "{case}: the tick's append went on as {sent:?}"
        );
    }
    let sent = tick_after(Change::Append(bar(20, 1.0)), 20);
    assert!(
        matches!(sent.as_slice(), [Change::Append(_)]),
        "an append dated at its step stays live: {sent:?}"
    );
}

/// A source with two outputs that sends what `batches` holds next on each update, one list of
/// changes per output.
#[derive(Debug)]
struct TwoPorts(VecDeque<Vec<Vec<Change>>>);

impl Node for TwoPorts {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output(), bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(self.0.pop_front().unwrap_or_else(|| vec![Vec::new(); 2]))
    }
}

#[test]
fn a_late_row_on_one_port_of_a_source_holds_back_its_other_ports() {
    // At 20 the source appends a bar dated then on port 0 and a late one on port 1. The tick
    // reads only port 0, which comes first, so only the late row can hold its append back.
    let reset = || vec![Change::Reset(bars_at_times(&[1, 2, 3]))];
    let source = TwoPorts(VecDeque::from([
        vec![reset(), reset()],
        vec![
            vec![Change::Append(bar(20, 1.0))],
            vec![Change::Append(bar(5, 1.0))],
        ],
    ]));
    let mut graph = Graph::with_seed(1);
    let source = graph.add_node(Box::new(source), describe("node"));
    let tick = graph.add_node(Box::<Tick>::default(), describe("node"));
    let (probe, seen) = add_probe(&mut graph);
    graph.connect(source.output(0), tick.input(0)).unwrap();
    graph.connect(tick.output(0), probe.input(0)).unwrap();
    for now in [3, 20] {
        graph.wake(source);
        graph.step(Timestamp(now)).unwrap();
    }
    let seen = seen.seen();
    assert!(
        matches!(
            seen.get(1).map(Vec::as_slice),
            Some([Change::Revise { .. }])
        ),
        "the tick's append went on as {seen:?}"
    );
}
