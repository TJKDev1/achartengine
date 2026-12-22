//! Asking sources for the rows before their first one (ADR 0036, ADR 0100).

use std::collections::{BTreeMap, BTreeSet};

use achart_core::{
    ColumnValues, Dataset, Edge, NodeDescription, NodeId, OutputPort, RunError, SeriesId, Timestamp,
};
use achart_host::Meter;
use achart_view::{ChartId, ChartRange};

use super::factory::Linked;
use super::{FUEL_PER_REQUEST, Host};

/// How many rows a source may hold before the host stops asking it for more. The bundled SMA
/// can work out averages over 200 rows for this many with half its fuel to spare, so a user can
/// still add an indicator to a chart they panned far back.
pub const MAX_LOADED_ROWS: usize = 20_000;

/// About how many rows the host first asks a source for.
const PAGE_ROWS: usize = 1_000;

/// The fewest rows worth asking for. A source with less room than this is full.
const MIN_PAGE_ROWS: usize = 100;

/// The most fuel a plugin the source feeds may need after rows arrive: three quarters of what
/// it gets. Rows at the front make an indicator work its whole output out again in one update,
/// and one that runs out of fuel stops until the user restarts it.
const FUEL_AFTER_LOADING: u64 = FUEL_PER_REQUEST / 4 * 3;

/// How long the host gives a source to answer after it read a request, in nanoseconds between
/// the times of the steps. A source that waits out its feed's rate limit has no host call in
/// flight that would show it is still busy.
const ANSWER_WAIT: i64 = 2_000_000_000;

/// How long the host waits before it asks again a source that seemed to have no more rows, in
/// nanoseconds between the times of the steps. The source may only have been offline.
const RETRY_WAIT: i64 = 60_000_000_000;

/// What the charts that read from a source show, to ask it for older rows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shown {
    /// The earliest time one of the charts shows.
    pub(crate) from: Timestamp,
    /// The range of each chart.
    pub(crate) ranges: BTreeMap<ChartId, ChartRange>,
}

/// The host's latest request to a source for older rows.
#[derive(Clone, Debug)]
struct Request {
    source: Source,
    /// The output whose rows the request went by.
    port: OutputPort,
    /// The time of the source's first row when the host asked, or once the older rows came.
    first: Timestamp,
    /// What the charts showed at the request. `from` is the latest time they have shown rows from
    /// since, if they moved right.
    shown: Shown,
    /// How many times the time asked for was doubled.
    lengthened: u32,
    /// How many rows the output had when the host asked.
    rows: usize,
    /// Whether the time was worked out from the usual gap between the rows.
    by_gap: bool,
    /// Whether the host can't ask for a longer time, for lack of room or because this one
    /// reached the charts' start.
    longest: bool,
    state: RequestState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestState {
    /// The source hasn't updated since the request.
    Sent,
    /// The source updated in the step at this time, and may still have an answer to send.
    Read(Timestamp),
    /// Older rows came in the step at this time.
    Answered(Timestamp),
    /// The source failed in the step at this time.
    Failed(Timestamp),
}

impl Request {
    /// Whether the user moved a chart further left since the request.
    ///
    /// A chart that follows its newest rows can start earlier without that, as when its plot gets
    /// wider or it measures a bar differently, so one of the ranges must have changed too. If it
    /// didn't have to, rows that come and go with a failure could move the start, and the host
    /// would ask by itself again and again.
    fn was_panned_on(&self, shown: &Shown) -> bool {
        shown.from < self.shown.from && shown.ranges != self.shown.ranges
    }

    /// Whether the next request starts afresh, for a source whose first row is at `first`: the
    /// older rows came and are still there.
    fn is_settled(&self, first: Timestamp) -> bool {
        matches!(self.state, RequestState::Answered(_)) && first <= self.first
    }

    /// How many times to double the time that the next request asks for.
    fn next_lengthened(&self) -> u32 {
        match self.state {
            RequestState::Read(_) if !self.longest => self.lengthened + 1,
            RequestState::Sent
            | RequestState::Read(_)
            | RequestState::Answered(_)
            | RequestState::Failed(_) => self.lengthened,
        }
    }
}

/// A source as it was built. One built again, or with other settings, has other rows.
#[derive(Clone, Debug)]
struct Source {
    description: NodeDescription,
    /// Its meter, which each build of a plugin node has its own of. `None` for a native node.
    meter: Option<Meter>,
}

/// The time to ask a source for: from `from` to its first row.
#[derive(Clone, Copy, Debug)]
struct Span {
    from: Timestamp,
    /// Whether it can't be longer, for lack of room or because it reaches the charts' start.
    longest: bool,
}

/// The time that [`PAGE_ROWS`] rows before the first of `times` would take at their
/// [usual spacing](usual_gap), doubled `lengthened` times, up to that of `room` rows. The source
/// answers with every row in it, so this limits how many come. `None` if the spacing isn't known.
fn span_of_rows(times: &[Timestamp], lengthened: u32, room: usize) -> Option<Span> {
    let first = times.first()?;
    let rows = PAGE_ROWS.saturating_mul(1 << lengthened.min(16)).min(room);
    Some(Span {
        from: earlier(*first, usual_gap(times)? * as_i128(rows)),
        longest: rows == room,
    })
}

/// The time to ask for before `first` when nothing says how far apart rows are: a 1024th of the
/// time back to `shown_from`, four times that for each time it was `lengthened`, up to all of it.
fn span_without_spacing(first: Timestamp, lengthened: u32, shown_from: Timestamp) -> Span {
    /// How often a 1024th is taken four times to make the whole.
    const STEPS: u32 = 5;
    let back = i128::from(first.0) - i128::from(shown_from.0);
    let left = STEPS.saturating_sub(lengthened);
    Span {
        from: earlier(first, back >> (2 * left)),
        longest: left == 0,
    }
}

/// How far apart `times` usually are, in nanoseconds, or `None` if they are all the same.
///
/// It is the mean gap without the longest twentieth of them. Those are mostly the times a market
/// was closed. With them, a request could bring far more rows than meant.
fn usual_gap(times: &[Timestamp]) -> Option<i128> {
    let mut gaps: Vec<i128> = times
        .iter()
        .zip(times.iter().skip(1))
        .map(|(before, after)| i128::from(after.0) - i128::from(before.0))
        .collect();
    let mean = |gaps: &[i128]| gaps.iter().sum::<i128>().checked_div(as_i128(gaps.len()));
    gaps.sort_unstable();
    let usual = gaps.get(..gaps.len() - gaps.len().div_ceil(20))?;
    // Most rows of a burst can share a time, and a single gap leaves nothing without the longest.
    [mean(usual), mean(&gaps)]
        .into_iter()
        .flatten()
        .find(|&gap| gap > 0)
}

/// `time` less `length` nanoseconds, at least 1.
fn earlier(time: Timestamp, length: i128) -> Timestamp {
    let earlier = i128::from(time.0) - length.max(1);
    Timestamp(i64::try_from(earlier).unwrap_or(i64::MIN))
}

/// The update a plugin node spent the most fuel in.
#[derive(Clone, Debug)]
struct HeaviestUpdate {
    /// The node's meter. A node built again has another, and other costs.
    meter: Meter,
    fuel: u64,
    /// How many rows its longest input had.
    rows: usize,
    /// Whether the node failed in its latest update. More rows can't hurt it then.
    failed: bool,
}

impl HeaviestUpdate {
    /// About how many rows the node can take in one update, if each costs as much as in this
    /// one.
    fn rows_it_can_take(&self) -> usize {
        let rows = as_i128(self.rows) * i128::from(FUEL_AFTER_LOADING);
        usize::try_from(rows / i128::from(self.fuel.max(1))).unwrap_or(usize::MAX)
    }
}

/// What the host remembers to decide when to ask for older rows, and for how many.
#[derive(Debug, Default)]
pub(super) struct OlderRows {
    /// The latest request to each source.
    requests: BTreeMap<NodeId, Request>,
    heaviest: BTreeMap<NodeId, HeaviestUpdate>,
}

fn as_i128(rows: usize) -> i128 {
    i128::try_from(rows).unwrap_or(i128::MAX)
}

impl Host {
    /// The nodes that `series`' rows come from in the end, once each: sources, and nodes whose
    /// inputs aren't connected. A feedback edge leads back down the graph (ADR 0042), so it isn't
    /// followed.
    pub(crate) fn sources_of(&self, series: SeriesId) -> Vec<NodeId> {
        let mut sources = Vec::new();
        let mut seen = BTreeSet::new();
        let mut waiting: Vec<NodeId> = self
            .graph
            .series(series)
            .into_iter()
            .flat_map(|series| series.inputs.iter().map(|port| port.node))
            .collect();
        while let Some(node) = waiting.pop() {
            if !seen.insert(node) {
                continue;
            }
            let inputs: Vec<NodeId> = self
                .graph
                .connections(node)
                .into_iter()
                .filter(|wire| wire.to.node == node && wire.edge == Edge::Forward)
                .map(|wire| wire.from.node)
                .collect();
            if inputs.is_empty() {
                sources.push(node);
            } else {
                waiting.extend(inputs);
            }
        }
        sources
    }

    /// Asks source `node` for older rows with
    /// [`Graph::load_older`](achart_core::Graph::load_older), if the charts
    /// that read from it, which show `shown`, start before its rows. Returns whether it asked.
    ///
    /// It makes one request at a time, and stops when the source has no more rows or fails, when
    /// it holds [`MAX_LOADED_ROWS`], and when more rows would take a plugin that it feeds past
    /// its fuel (ADR 0100).
    pub(crate) fn ask_for_older(&mut self, node: NodeId, shown: Shown) -> bool {
        if let Some(request) = self.older.requests.get_mut(&node) {
            request.shown.from = request.shown.from.max(shown.from);
        }
        let previous = self
            .older
            .requests
            .get(&node)
            .filter(|previous| self.is_still(node, &previous.source));
        // A request that isn't settled goes on by the output it went by, since the first rows of
        // two outputs can't be compared.
        let unsettled = previous.filter(|previous| {
            let first = self.times(previous.port).first();
            first.is_some_and(|&first| !previous.is_settled(first))
        });
        let Some(port) = unsettled
            .map(|previous| previous.port)
            .or_else(|| self.longest_output(node))
        else {
            return false;
        };
        let times = self.times(port);
        let Some(&first) = times.first() else {
            return false;
        };
        if shown.from >= first {
            return false;
        }
        if unsettled.is_some_and(|previous| !self.may_ask_again(node, previous, &shown)) {
            return false;
        }
        let room = self.room_for_rows(node);
        if room < MIN_PAGE_ROWS {
            return false;
        }
        let lengthened = previous.map_or(0, Request::next_lengthened);
        let by_gap = span_of_rows(times, lengthened, room);
        let span = by_gap.unwrap_or_else(|| span_without_spacing(first, lengthened, shown.from));
        let Some(source) = self.source(node) else {
            return false;
        };
        let request = Request {
            source,
            port,
            first,
            shown,
            lengthened,
            rows: times.len(),
            by_gap: by_gap.is_some(),
            longest: span.longest,
            state: RequestState::Sent,
        };
        self.older.requests.insert(node, request);
        self.graph.load_older(node, span.from)
    }

    /// Whether to ask `node` again after a `previous` request that isn't settled.
    fn may_ask_again(&self, node: NodeId, previous: &Request, shown: &Shown) -> bool {
        let passed = |since: Timestamp, wait: i64| {
            self.stepped_at
                .is_some_and(|now| now.0.saturating_sub(since.0) >= wait)
        };
        let panned_on = previous.was_panned_on(shown);
        let may_ask = match previous.state {
            RequestState::Sent => false,
            RequestState::Read(at) if previous.longest => panned_on && passed(at, RETRY_WAIT),
            RequestState::Read(at) => passed(at, ANSWER_WAIT),
            // The source failed, or lost the older rows again. If the host asked by itself, it
            // could go on like that forever, so it waits for the user to pan on.
            RequestState::Failed(at) | RequestState::Answered(at) => {
                panned_on && passed(at, ANSWER_WAIT)
            }
        };
        let fetching = self
            .links
            .get(&node)
            .is_some_and(|linked| linked.link.awaits_results());
        may_ask && !fetching
    }

    /// Source `node` as it is built now, or `None` if the graph doesn't have it.
    fn source(&self, node: NodeId) -> Option<Source> {
        Some(Source {
            description: self.graph.description(node)?.clone(),
            meter: self.links.get(&node).map(|linked| linked.link.meter()),
        })
    }

    /// Whether `node` is still the build `source` says.
    fn is_still(&self, node: NodeId, source: &Source) -> bool {
        let meter = self.links.get(&node).map(|linked| linked.link.meter());
        let same_meter = match (&meter, &source.meter) {
            (Some(meter), Some(other)) => meter.shares_with(other),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        };
        same_meter && self.graph.description(node) == Some(&source.description)
    }

    /// The output of `node` with the most rows that have a time.
    ///
    /// A request goes to the whole node, so its span is worked out from this output, which is
    /// usually the one with the least time between rows.
    fn longest_output(&self, node: NodeId) -> Option<OutputPort> {
        let outputs = self.graph.outputs(node)?.len();
        (0..outputs)
            .map(|port| node.output(port))
            .max_by_key(|&port| self.times(port).len())
    }

    /// The times of the rows of `port`, or none if it has no rows or they have no time.
    fn times(&self, port: OutputPort) -> &[Timestamp] {
        let key = self.graph.output(port).and_then(Dataset::key);
        match key.map(|key| &key.values) {
            Some(ColumnValues::Timestamp(times)) => times,
            Some(
                ColumnValues::F64(_)
                | ColumnValues::I64(_)
                | ColumnValues::Bool(_)
                | ColumnValues::Str(_),
            )
            | None => &[],
        }
    }

    /// How many more rows `source` may load. Its longest output counts, which may be another one
    /// than the output a request goes by.
    fn room_for_rows(&self, source: NodeId) -> usize {
        let held = self
            .longest_output(source)
            .map_or(0, |port| self.times(port).len());
        let mut room = MAX_LOADED_ROWS.saturating_sub(held);
        let mut seen = BTreeSet::from([source]);
        let mut waiting = vec![source];
        while let Some(node) = waiting.pop() {
            for wire in self.graph.connections(node) {
                let fed = wire.to.node;
                if wire.from.node != node || wire.edge != Edge::Forward || !seen.insert(fed) {
                    continue;
                }
                waiting.push(fed);
                if let Some(update) = self.heaviest_update(fed).filter(|update| !update.failed) {
                    let more = update
                        .rows_it_can_take()
                        .saturating_sub(self.input_rows(fed));
                    room = room.min(more);
                }
            }
        }
        room
    }

    /// The heaviest update of plugin node `node` since it was built.
    fn heaviest_update(&self, node: NodeId) -> Option<&HeaviestUpdate> {
        let meter = self.links.get(&node)?.link.meter();
        self.older
            .heaviest
            .get(&node)
            .filter(|update| update.meter.shares_with(&meter))
    }

    /// How many rows the longest input of `node` has.
    fn input_rows(&self, node: NodeId) -> usize {
        self.graph
            .connections(node)
            .into_iter()
            .filter(|wire| wire.to.node == node)
            .filter_map(|wire| self.graph.output(wire.from))
            .map(Dataset::row_count)
            .max()
            .unwrap_or(0)
    }

    /// Notes what became of the requests in the step at `now`, in which the nodes of `failed`
    /// failed.
    pub(super) fn note_answers(&mut self, now: Timestamp, failed: &BTreeSet<NodeId>) {
        let mut requests = std::mem::take(&mut self.older.requests);
        requests.retain(|&node, _| self.graph.description(node).is_some());
        for (node, request) in &mut requests {
            let times = self.times(request.port);
            let first = times.first();
            if failed.contains(node) {
                request.state = RequestState::Failed(now);
            } else if let Some(&first) = first.filter(|&&first| first < request.first) {
                request.first = first;
                let came = times.len().saturating_sub(request.rows);
                request.lengthened = if !request.by_gap {
                    // Now that there are rows to go by, start from one page.
                    0
                } else if came >= PAGE_ROWS {
                    request.lengthened.saturating_sub(1)
                } else {
                    // The rows have gaps about as long as this time, such as nights.
                    request.lengthened
                };
                request.state = RequestState::Answered(now);
            } else if request.state == RequestState::Sent {
                request.state = RequestState::Read(now);
            }
        }
        self.older.requests = requests;
    }

    /// Notes the fuel each plugin node spent in the step at `now`, if it's the most so far, and
    /// whether it is one of those that `failed`.
    pub(super) fn note_fuel(&mut self, now: Timestamp, failed: &BTreeSet<NodeId>) {
        let updates: Vec<(NodeId, HeaviestUpdate)> = self
            .links
            .iter()
            .filter_map(|(&node, linked)| {
                let update = self.update_at(node, linked, now, failed.contains(&node))?;
                Some((node, update))
            })
            .collect();
        for (node, update) in updates {
            match self.older.heaviest.get_mut(&node) {
                Some(known)
                    if known.meter.shares_with(&update.meter) && update.fuel <= known.fuel =>
                {
                    known.failed = update.failed;
                }
                Some(_) | None => {
                    self.older.heaviest.insert(node, update);
                }
            }
        }
        let links = &self.links;
        self.older
            .heaviest
            .retain(|node, _| links.contains_key(node));
    }

    /// What `node` spent in the step at `now`, or `None` if it didn't update then or has no rows.
    fn update_at(
        &self,
        node: NodeId,
        linked: &Linked,
        now: Timestamp,
        failed: bool,
    ) -> Option<HeaviestUpdate> {
        let meter = linked.link.meter();
        let fuel = meter.latest().filter(|usage| usage.now == now)?.fuel?;
        let rows = self.input_rows(node);
        (rows > 0).then_some(HeaviestUpdate {
            meter,
            fuel,
            rows,
            failed,
        })
    }
}

/// The nodes that `errors` are about.
pub(super) fn failed_nodes(errors: &[RunError]) -> BTreeSet<NodeId> {
    errors.iter().map(failed_node).collect()
}

/// The node that `error` is about.
fn failed_node(error: &RunError) -> NodeId {
    match error {
        RunError::Node { node, .. } | RunError::WrongOutputCount { node, .. } => *node,
        RunError::OutputMismatch { output, .. }
        | RunError::MissingReset { output }
        | RunError::UnansweredReset { output }
        | RunError::Edit { output, .. } => output.node,
    }
}

#[cfg(test)]
mod tests;
