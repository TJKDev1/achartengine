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
    /// The earliest time a chart shows each of the source's outputs from.
    pub(crate) starts: BTreeMap<OutputPort, Timestamp>,
    /// The range of each chart.
    pub(crate) ranges: BTreeMap<ChartId, ChartRange>,
}

impl Shown {
    fn earliest(&self) -> Option<Timestamp> {
        self.starts.values().copied().min()
    }
}

/// What the host remembers to decide when to ask for older rows, and for how many.
#[derive(Debug, Default)]
pub(super) struct OlderRows {
    /// The latest request to each source.
    requests: BTreeMap<NodeId, Request>,
    costs: BTreeMap<NodeId, PluginCost>,
}

impl Host {
    /// The outputs that `series`' rows come from in the end, once each: those of sources, and of
    /// nodes whose inputs aren't connected. A feedback edge leads back down the graph (ADR 0042),
    /// so it isn't followed.
    pub(crate) fn sources_of(&self, series: SeriesId) -> Vec<OutputPort> {
        let mut sources = Vec::new();
        let mut seen = BTreeSet::new();
        let mut waiting: Vec<OutputPort> = self
            .graph
            .series(series)
            .map(|series| series.inputs.clone())
            .unwrap_or_default();
        while let Some(port) = waiting.pop() {
            if !seen.insert(port) {
                continue;
            }
            let inputs: Vec<OutputPort> = self
                .graph
                .connections(port.node)
                .into_iter()
                .filter(|wire| wire.to.node == port.node && wire.edge == Edge::Forward)
                .map(|wire| wire.from)
                .collect();
            if inputs.is_empty() {
                sources.push(port);
            } else {
                waiting.extend(inputs);
            }
        }
        sources
    }

    /// Asks source `node` for older rows with
    /// [`Graph::load_older`](achart_core::Graph::load_older), if a chart in `shown` starts before
    /// the first row of the output it reads. Returns whether it asked.
    ///
    /// It makes one request at a time, and stops when the source has no more rows or fails, when
    /// it holds [`MAX_LOADED_ROWS`], and when more rows would take a plugin that it feeds past
    /// its fuel (ADR 0100).
    pub(crate) fn ask_for_older(&mut self, node: NodeId, shown: Shown) -> bool {
        // If the charts moved right, a later move left counts from there.
        if let Some(request) = self.older.requests.get_mut(&node)
            && shown.earliest() > request.shown.earliest()
        {
            request.shown = shown.clone();
        }
        let Some((request, from)) = self.next_request(node, shown) else {
            return false;
        };
        self.older.requests.insert(node, request);
        self.graph.load_older(node, from)
    }

    /// The request to make to `node` now and the time it asks for rows from, or `None` if there
    /// is nothing to ask for or it is too early to ask again.
    fn next_request(&self, node: NodeId, shown: Shown) -> Option<(Request, Timestamp)> {
        let previous = self
            .older
            .requests
            .get(&node)
            .filter(|previous| self.is_same_build(node, &previous.source));
        let unsettled = previous.filter(|previous| !self.is_settled(previous));
        let port = self.port_to_ask_by(unsettled, &shown)?;
        let gap = self.densest_gap(node);
        if unsettled.is_some_and(|previous| !self.may_ask_again(node, previous, &shown, gap)) {
            return None;
        }
        let room = self.room_for_rows(node);
        if room < MIN_PAGE_ROWS {
            return None;
        }
        let times = self.times(port);
        let first = *times.first()?;
        let span_step = previous.map_or(0, |previous| previous.next_span_step(gap));
        let span = match gap {
            Some(gap) => span_of_rows(first, gap, span_step, room),
            None => span_without_gap(first, span_step, *shown.starts.get(&port)?),
        };
        let request = Request {
            source: self.source(node)?,
            port,
            first,
            shown,
            span_step,
            rows: times.len(),
            by_gap: gap.is_some(),
            at_limit: span.at_limit,
            state: RequestState::Sent,
        };
        Some((request, span.from))
    }

    /// The output whose first row the next request goes back from: the longest of those a chart
    /// starts before. After an `unsettled` request it stays the same one while a chart does, since
    /// the first rows of two outputs can't be compared.
    fn port_to_ask_by(&self, unsettled: Option<&Request>, shown: &Shown) -> Option<OutputPort> {
        let wants_rows = |port: OutputPort| {
            let (first, start) = (self.times(port).first(), shown.starts.get(&port));
            first.zip(start).is_some_and(|(first, start)| start < first)
        };
        unsettled
            .map(|previous| previous.port)
            .filter(|&port| wants_rows(port))
            .or_else(|| {
                let wanting = shown
                    .starts
                    .keys()
                    .copied()
                    .filter(|&port| wants_rows(port));
                wanting.max_by_key(|&port| self.times(port).len())
            })
    }

    /// Whether the rows `request` asked for came and are still there. The next request then needs
    /// no wait, and may go by another output.
    fn is_settled(&self, request: &Request) -> bool {
        let first = self.times(request.port).first();
        matches!(request.state, RequestState::Answered(_))
            && first.is_some_and(|&first| first <= request.first)
    }

    /// Whether to ask `node` again after a `previous` request that isn't settled. `gap` is the
    /// usual one between its rows now.
    fn may_ask_again(
        &self,
        node: NodeId,
        previous: &Request,
        shown: &Shown,
        gap: Option<i128>,
    ) -> bool {
        let passed = |since: Timestamp, wait: i64| {
            self.stepped_at
                .is_some_and(|now| now.0.saturating_sub(since.0) >= wait)
        };
        let panned_on = previous.was_panned_on(shown);
        let may_ask = match previous.state {
            RequestState::Sent => false,
            RequestState::Read(at) if previous.at_limit && !previous.gap_is_new(gap) => {
                panned_on && passed(at, RETRY_WAIT)
            }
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

    /// Notes what became of the requests in the step at `now`, in which the nodes of `failed`
    /// failed.
    pub(super) fn note_answers(&mut self, now: Timestamp, failed: &BTreeSet<NodeId>) {
        let mut requests = std::mem::take(&mut self.older.requests);
        requests.retain(|&node, _| self.graph.description(node).is_some());
        for (node, request) in &mut requests {
            let times = self.times(request.port);
            let older_first = times.first().filter(|&&first| first < request.first);
            if failed.contains(node) {
                request.state = RequestState::Failed(now);
            } else if let Some(&older_first) = older_first {
                let came = times.len().saturating_sub(request.rows);
                request.span_step = request.step_after_answer(came);
                request.first = older_first;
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
        let updates: Vec<(NodeId, PluginCost)> = self
            .links
            .iter()
            .filter_map(|(&node, linked)| {
                let update = self.update_at(node, linked, now, failed.contains(&node))?;
                Some((node, update))
            })
            .collect();
        for (node, update) in updates {
            match self.older.costs.get_mut(&node) {
                Some(known)
                    if known.meter.shares_with(&update.meter) && update.fuel <= known.fuel =>
                {
                    known.failed_latest = update.failed_latest;
                }
                Some(_) | None => {
                    self.older.costs.insert(node, update);
                }
            }
        }
        let links = &self.links;
        self.older.costs.retain(|node, _| links.contains_key(node));
    }

    /// What `node` spent in the step at `now`, or `None` if it didn't update then or has no rows.
    fn update_at(
        &self,
        node: NodeId,
        linked: &Linked,
        now: Timestamp,
        failed_latest: bool,
    ) -> Option<PluginCost> {
        let meter = linked.link.meter();
        let fuel = meter.latest().filter(|usage| usage.now == now)?.fuel?;
        let rows = self.input_rows(node);
        (rows > 0).then_some(PluginCost {
            meter,
            fuel,
            rows,
            failed_latest,
        })
    }

    /// How many more rows `source` may load on its longest output.
    fn room_for_rows(&self, source: NodeId) -> usize {
        let outputs = self.outputs_of(source);
        let held = outputs.map(|port| self.times(port).len()).max();
        let mut room = MAX_LOADED_ROWS.saturating_sub(held.unwrap_or(0));
        let mut seen = BTreeSet::from([source]);
        let mut waiting = vec![source];
        while let Some(node) = waiting.pop() {
            for wire in self.graph.connections(node) {
                let fed = wire.to.node;
                if wire.from.node != node || wire.edge != Edge::Forward || !seen.insert(fed) {
                    continue;
                }
                waiting.push(fed);
                if let Some(cost) = self.cost_of(fed).filter(|cost| !cost.failed_latest) {
                    let more = cost.rows_it_can_take().saturating_sub(self.input_rows(fed));
                    room = room.min(more);
                }
            }
        }
        room
    }

    /// What plugin node `node` spent since it was built.
    fn cost_of(&self, node: NodeId) -> Option<&PluginCost> {
        let meter = self.links.get(&node)?.link.meter();
        self.older
            .costs
            .get(&node)
            .filter(|cost| cost.meter.shares_with(&meter))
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

    /// The smallest [usual gap](usual_gap) of the outputs of `node`. A request goes to the whole
    /// node and brings rows on each, so its span is worked out from the densest.
    fn densest_gap(&self, node: NodeId) -> Option<i128> {
        self.outputs_of(node)
            .filter_map(|port| usual_gap(self.times(port)))
            .min()
    }

    fn outputs_of(&self, node: NodeId) -> impl Iterator<Item = OutputPort> {
        let outputs = self.graph.outputs(node).map_or(0, <[_]>::len);
        (0..outputs).map(move |port| node.output(port))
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

    /// Source `node` as it is built now, or `None` if the graph doesn't have it.
    fn source(&self, node: NodeId) -> Option<Source> {
        Some(Source {
            description: self.graph.description(node)?.clone(),
            meter: self.links.get(&node).map(|linked| linked.link.meter()),
        })
    }

    /// Whether `node` is still the build that `source` is.
    fn is_same_build(&self, node: NodeId, source: &Source) -> bool {
        let meter = self.links.get(&node).map(|linked| linked.link.meter());
        let same_meter = match (&meter, &source.meter) {
            (Some(meter), Some(other)) => meter.shares_with(other),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        };
        same_meter && self.graph.description(node) == Some(&source.description)
    }
}

/// The host's latest request to a source for older rows.
#[derive(Clone, Debug)]
struct Request {
    source: Source,
    /// The output the request went back from the first row of.
    port: OutputPort,
    /// The time of that first row when the host asked, or once the older rows came.
    first: Timestamp,
    /// What the charts showed at the request, or later if they have shown later times since.
    shown: Shown,
    /// How many steps longer its span was than the shortest one. A step doubles a span worked out
    /// from the usual gap, and makes one without a gap four times as long.
    span_step: u32,
    /// How many rows the output had when the host asked.
    rows: usize,
    /// Whether the span was worked out from the usual gap between the rows.
    by_gap: bool,
    /// Whether the span couldn't be longer.
    at_limit: bool,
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
    /// A chart that follows its newest rows can start earlier without that, as when its window
    /// gets wider, so one of the ranges must have changed too. Without that rule, rows that come
    /// and go with a failure could make the host ask by itself again and again.
    fn was_panned_on(&self, shown: &Shown) -> bool {
        shown.earliest() < self.shown.earliest() && shown.ranges != self.shown.ranges
    }

    /// Whether the usual gap, now `gap`, wasn't known at the request. Spans start from the
    /// shortest again then.
    fn gap_is_new(&self, gap: Option<i128>) -> bool {
        !self.by_gap && gap.is_some()
    }

    /// The step of the next request's span, with a usual gap of `gap`: one longer if this one
    /// brought nothing.
    fn next_span_step(&self, gap: Option<i128>) -> u32 {
        if self.gap_is_new(gap) {
            return 0;
        }
        match self.state {
            RequestState::Read(_) if !self.at_limit => self.span_step + 1,
            RequestState::Sent
            | RequestState::Read(_)
            | RequestState::Answered(_)
            | RequestState::Failed(_) => self.span_step,
        }
    }

    /// The span step to go on from, after `came` older rows arrived.
    fn step_after_answer(&self, came: usize) -> u32 {
        if !self.by_gap {
            0
        } else if came >= PAGE_ROWS {
            self.span_step.saturating_sub(1)
        } else {
            // The rows have gaps about as long as this span, such as nights.
            self.span_step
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    from: Timestamp,
    /// Whether it can't be longer, for lack of room or because it reaches the charts' start.
    at_limit: bool,
}

/// The span that [`PAGE_ROWS`] rows before `first` would take, `gap` apart, doubled `step` times,
/// up to that of `room` rows. The source answers with every row in it, so this limits how many
/// come.
fn span_of_rows(first: Timestamp, gap: i128, step: u32, room: usize) -> Span {
    let rows = PAGE_ROWS.saturating_mul(1 << step.min(16)).min(room);
    Span {
        from: earlier(first, gap * as_i128(rows)),
        at_limit: rows == room,
    }
}

/// The span before `first` when nothing says how far apart rows are: a 1024th of the time back to
/// `start`, where the charts start, and four times as long for each `step`, up to all of it.
fn span_without_gap(first: Timestamp, step: u32, start: Timestamp) -> Span {
    /// How often a 1024th is taken four times to make the whole.
    const STEPS: u32 = 5;
    let back = i128::from(first.0) - i128::from(start.0);
    let left = STEPS.saturating_sub(step);
    Span {
        from: earlier(first, back >> (2 * left)),
        at_limit: left == 0,
    }
}

/// How far apart `times` usually are, in nanoseconds, or `None` if they don't say.
///
/// It is the mean gap in the half of them, one after another, that took the least time. A single
/// weekend in any place leaves a half without it, so it doesn't count. The pauses between bursts of
/// trades do, since each half has some. `None` if one gap is all there is, which may be a weekend,
/// or if half of the rows share about one time.
fn usual_gap(times: &[Timestamp]) -> Option<i128> {
    let half = times.len().saturating_sub(1) / 2;
    if half == 0 {
        return None;
    }
    let shortest = times
        .iter()
        .zip(times.iter().skip(half))
        .map(|(start, end)| i128::from(end.0) - i128::from(start.0))
        .min()?;
    let gap = shortest / as_i128(half);
    (gap > 0).then_some(gap)
}

/// `time` less `length` nanoseconds, at least 1.
fn earlier(time: Timestamp, length: i128) -> Timestamp {
    let earlier = i128::from(time.0) - length.max(1);
    Timestamp(i64::try_from(earlier).unwrap_or(i64::MIN))
}

/// What the host knows of a plugin node's fuel use: the update it spent the most in, and whether
/// it still works.
#[derive(Clone, Debug)]
struct PluginCost {
    /// The node's meter. A node built again has another, and other costs.
    meter: Meter,
    fuel: u64,
    /// How many rows its longest input had.
    rows: usize,
    /// Whether the node failed in its latest update. More rows can't hurt it then.
    failed_latest: bool,
}

impl PluginCost {
    /// About how many rows the node can take in one update, if each costs as much as in this
    /// one.
    fn rows_it_can_take(&self) -> usize {
        let rows = as_i128(self.rows) * i128::from(FUEL_AFTER_LOADING);
        usize::try_from(rows / i128::from(self.fuel.max(1))).unwrap_or(usize::MAX)
    }
}

fn as_i128(rows: usize) -> i128 {
    i128::try_from(rows).unwrap_or(i128::MAX)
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
