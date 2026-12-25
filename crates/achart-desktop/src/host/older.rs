//! Asking sources for the rows before their first one (ADR 0036, ADR 0100).

use std::cmp::Reverse;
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

/// The fewest rows worth asking for. A source with less room than this is full, and an answer of
/// fewer means that the request was too short.
const MIN_PAGE_ROWS: usize = 100;

/// How often [`PAGE_ROWS`] is doubled to get past [`MAX_LOADED_ROWS`].
const PAGE_DOUBLINGS: u32 = 5;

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
    asked: BTreeMap<NodeId, AskedSource>,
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
        if let Some(asked) = self.older.asked.get_mut(&node)
            && shown.earliest() >= asked.latest.shown.earliest()
        {
            asked.latest.shown = shown.clone();
        }
        let Some((asked, from)) = self.next_request(node, shown) else {
            return false;
        };
        self.older.asked.insert(node, asked);
        self.graph.load_older(node, from)
    }

    /// What to remember of `node` with the next request to it, and the time that asks for rows
    /// from. `None` if there is nothing to ask for or it is too early to ask again.
    fn next_request(&self, node: NodeId, shown: Shown) -> Option<(AskedSource, Timestamp)> {
        let asked = self
            .older
            .asked
            .get(&node)
            .filter(|asked| self.is_same_build(node, &asked.source));
        let latest = asked.map(|asked| &asked.latest);
        if latest.is_some_and(|latest| !self.may_ask_again(node, latest, &shown)) {
            return None;
        }
        let room = self.room_for_rows(node);
        if room < MIN_PAGE_ROWS {
            return None;
        }
        let mut searches = asked.map(AskedSource::searches_now).unwrap_or_default();
        let panned_on = latest.is_some_and(|latest| latest.was_panned_on(&shown));
        let (port, own_gap, step) = self.ports_to_search(&shown).into_iter().find_map(|port| {
            let own_gap = gaps_in(self.times(port)).is_some();
            // Once its rows say how far apart they are, the search starts over.
            let search = searches
                .get(&port)
                .filter(|search| search.own_gap || !own_gap);
            let ended = search.and_then(|search| search.ended);
            let is_over = ended.is_some_and(|at| !panned_on || !self.has_passed(at, RETRY_WAIT));
            (!is_over).then_some((port, own_gap, search.map_or(0, |search| search.step)))
        })?;
        let first = *self.times(port).first()?;
        let mut gaps = self.gaps_to_ask_by(port);
        let mut back = i128::from(first.0) - i128::from(shown.starts.get(&port)?.0);
        if own_gap {
            back = 0;
        }
        // Rows still come on another output alone, so a longer span would bring far too many there.
        if let Some(gap) = latest.and_then(|latest| self.gap_of_others(latest, port)) {
            gaps.retain(|&other| other <= gap);
            back = 0;
        }
        let span = span_at(first, step, &span_lengths(&gaps, room, back));
        let search = Search {
            step,
            own_gap,
            at_limit: span.at_limit,
            ended: None,
        };
        searches.insert(port, search);
        let latest = Request {
            port,
            shown,
            held: self.held_by(node),
            came: 0,
            state: RequestState::Sent,
        };
        let asked = AskedSource {
            source: self.source(node)?,
            latest,
            searches,
        };
        Some((asked, span.from))
    }

    /// The smallest usual gap of the outputs that got rows by the `latest` request, if that was
    /// one for `port` and brought none there.
    fn gap_of_others(&self, latest: &Request, port: OutputPort) -> Option<i128> {
        if latest.port != port || latest.found() {
            return None;
        }
        let outputs = self.outputs_of(port.node).zip(&latest.held);
        outputs
            .filter(|(_, held)| held.got_older)
            .filter_map(|(port, _)| gaps_in(self.times(port)))
            .map(|gaps| gaps.usual)
            .min()
    }

    /// The outputs that a chart starts before the first row of, the longest first.
    fn ports_to_search(&self, shown: &Shown) -> Vec<OutputPort> {
        let mut ports: Vec<OutputPort> = shown
            .starts
            .iter()
            .filter(|&(&port, start)| self.times(port).first().is_some_and(|first| start < first))
            .map(|(&port, _)| port)
            .collect();
        ports.sort_by_key(|&port| Reverse(self.times(port).len()));
        ports
    }

    /// Whether to ask `node` again after its `latest` request.
    fn may_ask_again(&self, node: NodeId, latest: &Request, shown: &Shown) -> bool {
        let may_ask = match latest.state {
            RequestState::Sent => false,
            RequestState::Read(at) => self.has_passed(at, ANSWER_WAIT),
            RequestState::Answered(_) if !latest.lost_rows(&self.held_by(node)) => return true,
            // The source failed, or lost the older rows again. If the host asked by itself, it
            // could go on like that forever, so it waits for the user to pan on.
            RequestState::Failed(at) | RequestState::Answered(at) => {
                latest.was_panned_on(shown) && self.has_passed(at, ANSWER_WAIT)
            }
        };
        let fetching = self
            .links
            .get(&node)
            .is_some_and(|linked| linked.link.awaits_results());
        may_ask && !fetching
    }

    /// Whether the latest step was at least `wait` nanoseconds after `since`.
    fn has_passed(&self, since: Timestamp, wait: i64) -> bool {
        self.stepped_at
            .is_some_and(|now| now.0.saturating_sub(since.0) >= wait)
    }

    /// Notes what became of the requests in the step at `now`, in which the nodes of `failed`
    /// failed.
    pub(super) fn note_answers(&mut self, now: Timestamp, failed: &BTreeSet<NodeId>) {
        let mut asked = std::mem::take(&mut self.older.asked);
        asked.retain(|&node, _| self.graph.description(node).is_some());
        for (&node, source) in &mut asked {
            let latest = &mut source.latest;
            let held = self.held_by(node);
            if failed.contains(&node) {
                latest.state = RequestState::Failed(now);
            } else if latest.got_older(&held) {
                latest.note_rows(&held);
                latest.state = RequestState::Answered(now);
                source.go_on_from_new_rows();
            } else if latest.state == RequestState::Sent {
                latest.state = RequestState::Read(now);
            }
        }
        self.older.asked = asked;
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
                if wire.from.node != node || wire.edge == Edge::Feedback || !seen.insert(fed) {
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

    /// The gaps to work out the spans of requests from to find the rows before those of `port`,
    /// ascending: those of each output of its node, up to the output's own. Empty if no output's
    /// rows say how far apart they are.
    ///
    /// A request brings rows on every output, so the densest one's gap comes first.
    fn gaps_to_ask_by(&self, port: OutputPort) -> Vec<i128> {
        let outputs = self.outputs_of(port.node);
        let gaps: Vec<Gaps> = outputs
            .filter_map(|port| gaps_in(self.times(port)))
            .collect();
        let densest = gaps.iter().copied().min_by_key(|gaps| gaps.usual);
        let Some(own) = gaps_in(self.times(port)).or(densest) else {
            return Vec::new();
        };
        let lengths: BTreeSet<i128> = gaps
            .iter()
            .flat_map(|gaps| [gaps.usual, gaps.wide])
            .filter(|&gap| gap <= own.wide)
            .collect();
        lengths.into_iter().collect()
    }

    /// The first row and the number of rows of each output of `node`.
    fn held_by(&self, node: NodeId) -> Vec<Held> {
        self.outputs_of(node)
            .map(|port| {
                let times = self.times(port);
                Held {
                    first: times.first().copied(),
                    rows: times.len(),
                    got_older: false,
                }
            })
            .collect()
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

/// What the host asked a source for.
#[derive(Clone, Debug)]
struct AskedSource {
    source: Source,
    latest: Request,
    /// The search for the rows before those of each output, as the latest request for that output
    /// left it.
    searches: BTreeMap<OutputPort, Search>,
}

/// A request for the rows before those of one output.
#[derive(Clone, Debug)]
struct Request {
    port: OutputPort,
    /// What the charts showed at the request, or later if they have shown later times since.
    shown: Shown,
    /// What each output of the source held when the host asked. Its first row moves with the
    /// older rows that come.
    held: Vec<Held>,
    /// How many rows came since, on the output that got the most.
    came: usize,
    state: RequestState,
}

/// What an output holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    first: Option<Timestamp>,
    rows: usize,
    /// Whether older rows came since the request.
    got_older: bool,
}

/// How far the search for the rows before those of an output got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Search {
    /// Which span the latest request had, counted from the shortest.
    step: usize,
    /// Whether the output's rows said how far apart they are.
    own_gap: bool,
    /// Whether it was the longest.
    at_limit: bool,
    /// When the source read a request with the longest span that brought nothing.
    ended: Option<Timestamp>,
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

impl AskedSource {
    /// Takes up the searches that had ended for the outputs that got older rows by the latest
    /// request, which may have been for another output.
    fn go_on_from_new_rows(&mut self) {
        for (port, search) in &mut self.searches {
            let held = self.latest.held.get(port.port);
            if held.is_some_and(|held| held.got_older) {
                search.ended = None;
            }
        }
    }

    /// The searches, with what became of the latest request.
    fn searches_now(&self) -> BTreeMap<OutputPort, Search> {
        let mut searches = self.searches.clone();
        if let Some(search) = searches.get_mut(&self.latest.port) {
            *search = search.after(&self.latest);
        }
        searches
    }
}

impl Search {
    /// The search after what became of its `request` so far.
    fn after(self, request: &Request) -> Self {
        let longer = Self {
            step: self.step + usize::from(!self.at_limit),
            ..self
        };
        match request.state {
            RequestState::Read(at) if self.at_limit => Self {
                ended: Some(at),
                ..self
            },
            RequestState::Read(_) => longer,
            RequestState::Answered(_) if !self.own_gap => Self { step: 0, ..self },
            // Asking for as long again would only bring the other outputs' rows again.
            RequestState::Answered(_) if !request.found() => longer,
            RequestState::Answered(_) if request.came >= PAGE_ROWS => Self {
                step: self.step.saturating_sub(1),
                ..self
            },
            RequestState::Answered(_) if request.came < MIN_PAGE_ROWS => longer,
            // After an answer, the rows have gaps about as long as this span, such as nights.
            RequestState::Sent | RequestState::Failed(_) | RequestState::Answered(_) => self,
        }
    }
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

    /// Whether older rows came on `port`.
    fn found(&self) -> bool {
        self.held
            .get(self.port.port)
            .is_some_and(|held| held.got_older)
    }

    /// Whether an output has older rows in `now` than the source had.
    fn got_older(&self, now: &[Held]) -> bool {
        let firsts = self.held.iter().zip(now);
        firsts
            .filter_map(|(then, now)| then.first.zip(now.first))
            .any(|(then, now)| now < then)
    }

    /// Whether an output that a chart reads lost its first rows in `now`. Another one may keep
    /// only its newest rows.
    fn lost_rows(&self, now: &[Held]) -> bool {
        self.shown.starts.keys().any(|port| {
            let first = |held: &[Held]| held.get(port.port).and_then(|held| held.first);
            first(&self.held).is_some_and(|then| first(now).is_none_or(|now| now > then))
        })
    }

    /// Notes the older rows in `now`.
    fn note_rows(&mut self, now: &[Held]) {
        let came = self.held.iter().zip(now);
        self.came = came
            .map(|(then, now)| now.rows.saturating_sub(then.rows))
            .max()
            .unwrap_or(0);
        for (then, now) in self.held.iter_mut().zip(now) {
            then.got_older |= now
                .first
                .zip(then.first)
                .is_some_and(|(now, then)| now < then);
            then.first = now.first;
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

/// The lengths of the spans to try one after another, in nanoseconds, ascending.
///
/// For each of `gaps`, which ascend, there is the time that [`PAGE_ROWS`] rows that far apart would
/// take, then twice as long each time, up to that of `room` rows. The source answers with every row
/// in the span, so this limits how many come. After those, or if there are none, come a 1024th of
/// `back`, the time back to where the charts start, and four times as long each time, up to all of
/// it. Lengths no longer than the ones before are left out.
fn span_lengths(gaps: &[i128], room: usize, back: i128) -> Vec<i128> {
    let by_gap = gaps.iter().flat_map(|gap| {
        let rows = (0..=PAGE_DOUBLINGS).map(|doublings| PAGE_ROWS << doublings);
        rows.map(move |rows| gap * as_i128(rows.min(room)))
    });
    let by_time = [10, 8, 6, 4, 2, 0].map(|shift| back >> shift);
    let mut lengths: Vec<i128> = Vec::new();
    for length in by_gap.chain(by_time) {
        if length > lengths.last().copied().unwrap_or(0) {
            lengths.push(length);
        }
    }
    lengths
}

/// The span before `first` with the length at `step` of `lengths`, or the last one.
fn span_at(first: Timestamp, step: usize, lengths: &[i128]) -> Span {
    let longest = lengths.len().saturating_sub(1);
    let length = lengths.get(step.min(longest)).copied();
    Span {
        from: earlier(first, length.unwrap_or(1)),
        at_limit: step >= longest,
    }
}

/// How far apart rows are, in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Gaps {
    /// The mean gap in the half of the rows, one after another, that took the least time.
    ///
    /// A single weekend in any place leaves a half without it, so it doesn't count. The pauses
    /// between short bursts of trades do, since each half has some.
    usual: i128,
    /// The mean without the longest twentieth of the gaps, or `usual` if that's longer. It counts
    /// the rows around one long burst of trades that holds more than half of them.
    wide: i128,
}

/// The gaps between `times`, or `None` if they don't say how far apart rows are: if there is only
/// one gap, which may be a weekend, or if almost all of the rows share one time.
fn gaps_in(times: &[Timestamp]) -> Option<Gaps> {
    let half = times.len().saturating_sub(1) / 2;
    if half == 0 {
        return None;
    }
    let between = |(start, end): (&Timestamp, &Timestamp)| i128::from(end.0) - i128::from(start.0);
    let halves = times.iter().zip(times.iter().skip(half)).map(between);
    let densest = halves.min()? / as_i128(half);
    let mut gaps: Vec<i128> = times
        .iter()
        .zip(times.iter().skip(1))
        .map(between)
        .collect();
    let kept = gaps.len() - gaps.len().div_ceil(20);
    gaps.select_nth_unstable(kept);
    let trimmed = gaps.iter().take(kept).sum::<i128>() / as_i128(kept);
    let wide = densest.max(trimmed);
    let usual = if densest > 0 { densest } else { wide };
    (wide > 0).then_some(Gaps { usual, wide })
}

/// `time` less `length` nanoseconds.
fn earlier(time: Timestamp, length: i128) -> Timestamp {
    let earlier = i128::from(time.0) - length;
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
