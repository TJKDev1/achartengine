//! The graph's series as a host runs them, native or plugin: bound with their settings, fed
//! the changes of the outputs they read, and drawn on a frame (ADR 0065).

use achart_core::{Change, ChartId, Dataset, Graph, OutputPort, Schema, SeriesId, Settings};
use achart_series::{Bound, Drawn, Series, Unfit};
use achart_view::Frame;
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use core::{fmt, mem};

/// How many frames running a series' Draw may go over its budget before the host reports it
/// (ADR 0065).
pub const FRAMES_OVER_BUDGET: u32 = 60;

/// The time one series' Draw may take, 2 ms, in nanoseconds: an app whose clock counts
/// nanoseconds passes it to [`SeriesInstances::set_clock`] (ADR 0065, ADR 0070).
pub const DRAW_BUDGET_NANOS: u64 = 2_000_000;

/// One running series: a native series, or a series plugin's instance, which answers Bind,
/// Feed and Draw (ADR 0065).
///
/// Errors are the instance's own words, which the host reports to the user.
pub trait SeriesInstance {
    /// Binds the series with `settings`, encoded as the graph holds them, and returns what it
    /// reads. `outputs` are the schemas of the outputs bound to its inputs, or none while one
    /// of them has no schema; a plugin checks them as [`check`](Self::check) does.
    ///
    /// # Errors
    ///
    /// Why the series couldn't bind, such as a setting it doesn't understand.
    fn bind(&mut self, settings: &[u8], outputs: &[Schema]) -> Result<Bound, String>;

    /// The outputs bound to the series, or their schemas, changed to `outputs`, which give
    /// what it reads. A plugin instance that refuses to draw outputs that don't fit checks
    /// them again here. The default does nothing.
    fn check(&mut self, _outputs: &[Schema]) {}

    /// Whether the instance keeps its own copy of its inputs, which Feeds keep up, as a plugin
    /// does. A native series reads the graph's datasets, so the host drops its changes.
    fn keeps_rows(&self) -> bool;

    /// Applies `changes`, one list for each input since the last Feed, to the instance's copy.
    ///
    /// # Errors
    ///
    /// Why the Feed failed. The host then doesn't know what the copy holds, and asks the graph
    /// for a reset of every input.
    fn feed(&mut self, changes: &[Vec<Change>]) -> Result<(), String>;

    /// Draws the series on `frame` with `settings`. `inputs` are the graph's datasets of the
    /// outputs bound to it, which a native series reads and a plugin ignores for its copy.
    ///
    /// # Errors
    ///
    /// Why the Draw failed. The series is left undrawn until something it draws from changes.
    fn draw(
        &mut self,
        settings: &[u8],
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, String>;
}

/// Starts the instance of a series of a kind, for [`SeriesInstances::before_frame`].
pub trait SeriesKinds {
    /// A new instance of a series of `kind`, such as `chart.candles`, or `None` if the app has
    /// no such kind. The host binds it before anything else.
    ///
    /// # Errors
    ///
    /// Why the instance couldn't start, such as a plugin whose module doesn't instantiate.
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>>;
}

/// Turns the settings bytes the graph holds into [`Settings`], which a native series reads.
/// Hosts decode with `achart-abi`'s settings codec, which this crate doesn't depend on.
pub type DecodeSettings = fn(&[u8]) -> Result<Settings, String>;

/// A native [`Series`] as a [`SeriesInstance`]: it reads the graph's datasets, so Feeds have
/// nothing to do.
pub struct NativeSeries {
    series: Box<dyn Series>,
    decode: DecodeSettings,
}

impl NativeSeries {
    /// `series`, whose settings `decode` reads from the graph's bytes.
    #[must_use]
    pub fn new(series: Box<dyn Series>, decode: DecodeSettings) -> Self {
        Self { series, decode }
    }
}

impl fmt::Debug for NativeSeries {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeSeries").finish_non_exhaustive()
    }
}

impl SeriesInstance for NativeSeries {
    fn bind(&mut self, settings: &[u8], _outputs: &[Schema]) -> Result<Bound, String> {
        let settings = (self.decode)(settings)?;
        self.series
            .bind(&settings)
            .map_err(|error| error.to_string())
    }

    fn keeps_rows(&self) -> bool {
        false
    }

    fn feed(&mut self, _changes: &[Vec<Change>]) -> Result<(), String> {
        Ok(())
    }

    fn draw(
        &mut self,
        settings: &[u8],
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, String> {
        let settings = (self.decode)(settings)?;
        self.series
            .draw(&settings, inputs, frame)
            .map_err(|error| error.to_string())
    }
}

/// A series the host couldn't run as it should, from [`SeriesInstances::take_problems`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesProblem {
    /// The series.
    pub series: SeriesId,
    /// What went wrong.
    pub kind: Problem,
}

/// What went wrong with a series. Each is reported once, when it happens; a Draw that fails
/// again with the same message isn't reported again until a Draw works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The app has no series of this kind, so it isn't drawn. The graph keeps it.
    UnknownKind(String),
    /// The series' instance couldn't start, so it isn't drawn until its kind changes.
    Start(String),
    /// Bind failed, so the series isn't drawn until its settings change.
    Bind(String),
    /// The outputs bound to the series don't give what it reads, so it isn't drawn until they
    /// do.
    Unfit(Unfit),
    /// A Feed failed, and the next one is a reset of every input.
    Feed(String),
    /// A Draw failed, and the series stays undrawn until something it draws from changes.
    Draw(String),
    /// The series' slowest Draw in each of [`FRAMES_OVER_BUDGET`] frames running took longer
    /// than its budget, the last of them `ticks` of the app's clock. A frame ends at each
    /// [`SeriesInstances::end_frame`], and one in which the series didn't draw doesn't count.
    OverBudget {
        /// How long the last of those Draws took.
        ticks: u64,
    },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKind(kind) => write!(f, "the app has no series of kind `{kind}`"),
            Self::Start(message) => write!(f, "couldn't start: {message}"),
            Self::Bind(message) => write!(f, "couldn't bind: {message}"),
            Self::Unfit(unfit) => write!(f, "{unfit}"),
            Self::Feed(message) => write!(f, "couldn't feed: {message}"),
            Self::Draw(message) => write!(f, "couldn't draw: {message}"),
            Self::OverBudget { ticks } => write!(
                f,
                "drawing took over its budget {FRAMES_OVER_BUDGET} frames running, the last \
                 {ticks} ticks"
            ),
        }
    }
}

/// A wall clock in ticks of the app's choosing, which must not go back. Only the budget reads
/// it, so no draw list depends on it. It has the form of `achart-host`'s meter clock, so an app
/// can share one clock between them.
pub type Clock = Rc<dyn Fn() -> u64>;

/// The series of a graph as the host runs them: an instance of each, native or plugin, bound
/// with its settings, fed the changes of its outputs before each frame, and drawn by the
/// [`ChartView`](crate::ChartView)s it is placed in (ADR 0065).
///
/// A host keeps one for its graph and calls [`before_frame`](Self::before_frame) before it
/// draws. That starts an instance for each new series, binds again a series whose settings
/// changed, checks the bound outputs against what each series reads after a Bind and after an
/// edit that changes them, and feeds the series on screen. The changes of a native series are
/// taken and dropped, on screen or not, since it reads the graph's datasets.
///
/// While the user drags a setting, such as a colour picker held down, the series binds and
/// draws with the [draft](Self::drag) settings, and the release makes one
/// [`Graph::set_series`] (ADR 0038).
///
/// With a [clock](Self::set_clock), each Draw is timed, outside the journal, and a series over
/// its budget in [`FRAMES_OVER_BUDGET`] frames running is reported. The host marks the end of
/// each frame, after every window drew, with [`end_frame`](Self::end_frame).
#[derive(Default)]
pub struct SeriesInstances {
    /// Running series kept sorted by id. A workspace has at most a few dozen series, so a sorted
    /// list stays O(log n) without a `BTreeMap` instantiation in the lite `.wasm` (#527).
    running: RunningMap,
    clock: Option<Clock>,
    /// How many ticks of the clock a Draw may take.
    budget: u64,
    problems: Vec<SeriesProblem>,
    legend_titles: Vec<(SeriesId, LegendTitle)>,
}

/// What a legend row calls its series, such as an indicator's name with its length: `EMA` and
/// `20`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LegendTitle {
    /// The name, in `color.text`.
    pub name: String,
    /// What tells apart series with the same name, such as an average's length, in
    /// `color.text-muted`. It may be empty.
    pub detail: String,
}

/// A replacement instance bound against the graph without touching the running series
/// or its queue of changes. Drop it if another replacement or the graph edit fails.
pub struct PreparedSeries {
    id: SeriesId,
    running: Running,
}

impl fmt::Debug for PreparedSeries {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedSeries")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl PreparedSeries {
    /// Binds a replacement with its proposed settings and the series' current inputs.
    /// As at a frame, outputs without a schema wait for one before the first Feed.
    ///
    /// # Errors
    ///
    /// The series is missing, Bind failed or the available outputs don't fit.
    pub fn bind(
        graph: &Graph,
        id: SeriesId,
        settings: &[u8],
        instance: Box<dyn SeriesInstance>,
    ) -> Result<Self, Problem> {
        let series = graph
            .series(id)
            .ok_or_else(|| Problem::Bind("series removed".into()))?;
        let mut running = Running::new(series.kind.clone(), Some(instance));
        let mut problems = Vec::new();
        running.rebind_and_check(graph, &series.inputs, settings, &mut problems);
        if let Some(problem) = problems.pop() {
            return Err(problem);
        }
        Ok(Self { id, running })
    }

    /// Installs the bound instance after the graph accepts its settings. The first
    /// Feed needs all rows, even if the old instance had consumed every change.
    pub fn install(self, graph: &mut Graph, instances: &mut SeriesInstances) {
        graph.reset_series(self.id);
        instances.running.insert(self.id, self.running);
    }
}

/// Opaque version of a running series, unique across all [`SeriesInstances`], so a kept draw list
/// or axis fit never matches a removed series or another [`SeriesInstances`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SeriesVersion(u64);

static NEXT_SERIES_VERSION: AtomicU64 = AtomicU64::new(1);

impl SeriesVersion {
    fn next() -> Self {
        Self(NEXT_SERIES_VERSION.fetch_add(1, Ordering::Relaxed))
    }
}

impl fmt::Debug for SeriesVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SeriesVersion(..)")
    }
}

/// A series' instance and what the host knows of it.
struct Running {
    kind: String,
    /// `None` if the app has no such kind or it didn't start.
    instance: Option<Box<dyn SeriesInstance>>,
    /// The settings of the latest Bind, or `None` before one.
    bound_with: Option<Vec<u8>>,
    /// What the latest Bind returned, or `None` if it failed.
    bound: Option<Bound>,
    /// The outputs the series read at the latest check, or `None` before one or after a Bind.
    checked: Option<Outputs>,
    /// Whether the outputs give what the series reads.
    fits: bool,
    /// The settings being dragged, which it binds and draws with until the release.
    draft: Option<Vec<u8>>,
    /// Changes each time the series' settings, outputs or rows do.
    version: SeriesVersion,
    /// The message of the latest Draw if it failed, so the same failure is reported once.
    draw_failed: Option<String>,
    /// The longest Draw this frame, in ticks.
    slowest: Option<u64>,
    /// The frames running whose slowest Draw went over the budget.
    frames_over: u32,
}

impl SeriesInstances {
    /// No series yet and no clock.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Times each Draw with `clock` from now on, and reports a series whose Draw takes more
    /// than `budget` ticks of it in [`FRAMES_OVER_BUDGET`] frames running. With a clock in
    /// nanoseconds the budget is [`DRAW_BUDGET_NANOS`].
    pub fn set_clock(&mut self, clock: Clock, budget: u64) {
        self.clock = Some(clock);
        self.budget = budget;
    }

    /// Drops the running instance of every series whose kind is `kind`, without changing the
    /// graph.
    ///
    /// A host calls this when it unloads or reloads a series plugin so instances from the old
    /// module are dropped immediately and any series of `kind` left in the graph starts from
    /// [`SeriesKinds`] again on the next [`before_frame`](Self::before_frame).
    pub fn drop_kind(&mut self, kind: &str) {
        self.running
            .entries
            .retain(|(_, running)| running.kind != kind);
    }

    /// Gets the series ready for a frame that shows `charts`, before any chart draws.
    ///
    /// It starts an instance from `kinds` for each series the graph added or gave another kind,
    /// and drops those of series the graph no longer holds. It binds a series again when its
    /// settings changed, and asks the graph for a reset of its inputs when the Bind reads other
    /// inputs than before. It checks the outputs bound to each series against what it reads
    /// after each Bind and each change to them, and draws no series whose outputs don't fit.
    /// Then it takes the changes queued for each series placed on `charts` and feeds them, and
    /// takes and drops the changes of every native series. A failed Feed asks the graph for a
    /// reset, so the next one sends every row.
    pub fn before_frame(
        &mut self,
        graph: &mut Graph,
        kinds: &mut dyn SeriesKinds,
        charts: &[ChartId],
    ) {
        let ids: Vec<SeriesId> = graph.series_in_order().map(|(id, _)| id).collect();
        self.running.entries.retain(|(id, _)| ids.contains(id));
        for &id in &ids {
            self.sync(graph, kinds, id);
            self.feed(graph, charts, id);
        }
    }

    /// Sets the legend titles, replacing all earlier ones. A series that isn't in `titles` has
    /// none. Call it again when a setting that a title is made from changes; the desktop host
    /// does so before each frame.
    ///
    /// A titled row starts with a mark in the series' colour, the name and the detail. It leaves out
    /// the label of a single value, unless another series on the chart reads the same node and has
    /// the same title and another label, as the lines of one indicator do. An untitled row has only
    /// the labels and values its Bind gave.
    pub fn set_legend_titles(&mut self, titles: Vec<(SeriesId, LegendTitle)>) {
        self.legend_titles = titles;
    }

    /// The title of series `id`'s legend row, if the host gave one.
    #[must_use]
    pub fn legend_title(&self, id: SeriesId) -> Option<&LegendTitle> {
        self.legend_titles
            .iter()
            .find(|(titled, _)| *titled == id)
            .map(|(_, title)| title)
    }

    /// Draws series `id` with `settings` while the user drags a setting, until
    /// [`release`](Self::release) or [`cancel_drag`](Self::cancel_drag). The next
    /// [`before_frame`](Self::before_frame) binds it with them.
    pub fn drag(&mut self, id: SeriesId, settings: Vec<u8>) {
        if let Some(running) = self.running.get_mut(id) {
            running.draft = Some(settings);
        }
    }

    /// Ends a settings drag of series `id` with one [`Graph::set_series`] that gives it the
    /// dragged settings, and returns whether there was a drag to end.
    /// The draft's schema version is unknown. Hosts that know it use
    /// [`release_with_version`](Self::release_with_version).
    ///
    /// # Errors
    ///
    /// The graph's error if it refuses the edit. The drag ends either way.
    pub fn release(
        &mut self,
        graph: &mut Graph,
        id: SeriesId,
    ) -> Result<bool, achart_core::SeriesError> {
        self.release_with_version(graph, id, None)
    }

    /// Like [`release`](Self::release), recording the schema version of the dragged settings
    /// in the same edit. A draft for a kind the series no longer uses is discarded.
    ///
    /// # Errors
    ///
    /// The graph's error if it refuses the edit. The drag ends either way.
    pub fn release_with_version(
        &mut self,
        graph: &mut Graph,
        id: SeriesId,
        settings_version: Option<u32>,
    ) -> Result<bool, achart_core::SeriesError> {
        let draft = self
            .running
            .get_mut(id)
            .and_then(|running| Some((running.draft.take()?, &running.kind)));
        let (Some((settings, kind)), Some(series)) = (draft, graph.series(id)) else {
            return Ok(false);
        };
        if kind != &series.kind {
            return Ok(false);
        }
        let mut series = series.clone();
        series.settings = settings;
        series.settings_version = settings_version;
        graph.set_series(id, series)?;
        Ok(true)
    }

    /// Ends a settings drag of series `id` without changing the graph, so it draws with its own
    /// settings again.
    pub fn cancel_drag(&mut self, id: SeriesId) {
        if let Some(running) = self.running.get_mut(id) {
            running.draft = None;
        }
    }

    /// What series `id` reads, if its latest Bind worked and its outputs fit.
    #[must_use]
    pub fn bound(&self, id: SeriesId) -> Option<&Bound> {
        let running = self.running.get(id)?;
        running.fits.then_some(running.bound.as_ref()).flatten()
    }

    /// The problems since the last take, in the order they happened.
    pub fn take_problems(&mut self) -> Vec<SeriesProblem> {
        mem::take(&mut self.problems)
    }

    /// An opaque version that changes whenever series `id`'s settings, outputs or rows do, so a
    /// chart draws it again only then. `None` if the host doesn't run it.
    pub(crate) fn version(&self, id: SeriesId) -> Option<SeriesVersion> {
        self.running.get(id).map(|running| running.version)
    }

    /// What series `id` reads, with its version, if its latest Bind worked and its outputs fit.
    pub(crate) fn bound_with_version(&self, id: SeriesId) -> Option<(&Bound, SeriesVersion)> {
        let running = self.running.get(id)?;
        let bound = running.fits.then_some(running.bound.as_ref()).flatten()?;
        Some((bound, running.version))
    }

    /// Draws series `id` on `frame` from the graph's datasets, timed with the clock. `None` if
    /// it isn't drawn: it isn't bound, its outputs don't fit, or an input has no rows.
    pub(crate) fn draw(
        &mut self,
        graph: &Graph,
        id: SeriesId,
        frame: &Frame,
    ) -> Option<Result<Drawn, String>> {
        let running = self.running.get_mut(id)?;
        if !running.fits || running.bound.is_none() {
            return None;
        }
        let ports = &running.checked.as_ref()?.ports;
        let mut inputs = Vec::with_capacity(ports.len());
        for &port in ports {
            let dataset = graph
                .output(port)
                .filter(|dataset| dataset.row_count() > 0)?;
            inputs.push(dataset);
        }
        let settings = running.draft.as_ref().or(running.bound_with.as_ref())?;
        let instance = running.instance.as_mut()?;
        let started = self.clock.as_ref().map(|clock| clock());
        let drawn = instance.draw(settings, &inputs, frame);
        if let (Some(clock), Some(started)) = (&self.clock, started) {
            let ticks = clock().saturating_sub(started);
            running.slowest = Some(running.slowest.map_or(ticks, |slowest| slowest.max(ticks)));
        }
        match &drawn {
            Ok(_) => running.draw_failed = None,
            Err(message) if running.draw_failed.as_ref() != Some(message) => {
                running.draw_failed = Some(message.clone());
                self.problems.push(SeriesProblem {
                    series: id,
                    kind: Problem::Draw(message.clone()),
                });
            }
            Err(_) => {}
        }
        Some(drawn)
    }

    /// Ends a frame, once every window that draws in it drew: counts the frame for each series
    /// that drew in it, and reports a series that has now been over its budget for
    /// [`FRAMES_OVER_BUDGET`] frames running.
    pub fn end_frame(&mut self) {
        for &mut (id, ref mut running) in &mut self.running.entries {
            let Some(ticks) = running.slowest.take() else {
                continue;
            };
            if ticks <= self.budget {
                running.frames_over = 0;
                continue;
            }
            running.frames_over = running.frames_over.saturating_add(1);
            if running.frames_over == FRAMES_OVER_BUDGET {
                self.problems.push(SeriesProblem {
                    series: id,
                    kind: Problem::OverBudget { ticks },
                });
            }
        }
    }

    /// Starts, binds and checks series `id` as the graph now has it.
    fn sync(&mut self, graph: &mut Graph, kinds: &mut dyn SeriesKinds, id: SeriesId) {
        self.restart_if_kind_changed(graph, kinds, id);
        let Some(series) = graph.series(id) else {
            return;
        };
        let Some(running) = self.running.get_mut(id) else {
            return;
        };
        let mut problems = Vec::new();
        let (changed, new_inputs) =
            running.rebind_and_check(graph, &series.inputs, &series.settings, &mut problems);
        if changed {
            running.version = SeriesVersion::next();
        }
        if new_inputs {
            graph.reset_series(id);
        }
        for kind in problems {
            self.problems.push(SeriesProblem { series: id, kind });
        }
    }

    /// Starts an instance of series `id` if the host runs none yet, or runs one of another kind
    /// than the graph's.
    fn restart_if_kind_changed(
        &mut self,
        graph: &Graph,
        kinds: &mut dyn SeriesKinds,
        id: SeriesId,
    ) {
        let Some(series) = graph.series(id) else {
            return;
        };
        let same = self
            .running
            .get(id)
            .is_some_and(|running| running.kind == series.kind);
        if same {
            return;
        }
        let instance = match kinds.start(&series.kind) {
            Some(Ok(instance)) => Some(instance),
            Some(Err(message)) => {
                self.problems.push(SeriesProblem {
                    series: id,
                    kind: Problem::Start(message),
                });
                None
            }
            None => {
                self.problems.push(SeriesProblem {
                    series: id,
                    kind: Problem::UnknownKind(series.kind.clone()),
                });
                None
            }
        };
        self.running
            .insert(id, Running::new(series.kind.clone(), instance));
    }

    /// Takes series `id`'s changes and feeds them, if it is placed on one of `charts` and
    /// ready to be drawn, or drops them if it is native.
    fn feed(&mut self, graph: &mut Graph, charts: &[ChartId], id: SeriesId) {
        let Some(running) = self.running.get_mut(id) else {
            return;
        };
        let Some(instance) = running.instance.as_mut() else {
            return;
        };
        let keeps_rows = instance.keeps_rows();
        if keeps_rows {
            let on_screen = graph.series(id).is_some_and(|series| {
                series
                    .placements
                    .iter()
                    .any(|placement| charts.contains(&placement.chart))
            });
            // A series that isn't drawn keeps its queue, which turns into a reset once it holds
            // more rows than its outputs.
            if !(on_screen && running.fits) {
                return;
            }
        }
        let Some(changes) = graph.take_series_changes(id) else {
            return;
        };
        if changes.iter().all(Vec::is_empty) {
            return;
        }
        running.version = SeriesVersion::next();
        if !keeps_rows {
            return;
        }
        if let Err(message) = instance.feed(&changes) {
            graph.reset_series(id);
            self.problems.push(SeriesProblem {
                series: id,
                kind: Problem::Feed(message),
            });
        }
    }
}

/// Running series indexed by [`SeriesId`], kept in id order in a sorted `Vec`.
#[derive(Default)]
struct RunningMap {
    entries: Vec<(SeriesId, Running)>,
}

impl RunningMap {
    fn get(&self, id: SeriesId) -> Option<&Running> {
        let index = self
            .entries
            .binary_search_by_key(&id, |&(key, _)| key)
            .ok()?;
        self.entries.get(index).map(|(_, running)| running)
    }

    fn get_mut(&mut self, id: SeriesId) -> Option<&mut Running> {
        let index = self
            .entries
            .binary_search_by_key(&id, |&(key, _)| key)
            .ok()?;
        self.entries.get_mut(index).map(|(_, running)| running)
    }

    fn insert(&mut self, id: SeriesId, running: Running) {
        match self.entries.binary_search_by_key(&id, |&(key, _)| key) {
            Ok(index) => {
                if let Some((_, slot)) = self.entries.get_mut(index) {
                    *slot = running;
                }
            }
            Err(index) => self.entries.insert(index, (id, running)),
        }
    }
}

/// The outputs bound to a series, and their schemas, or `None` while one of them has none.
#[derive(Clone, Debug, PartialEq)]
struct Outputs {
    ports: Vec<OutputPort>,
    schemas: Option<Vec<Schema>>,
}

impl Outputs {
    /// Whether these are `ports` with the schemas `graph` gives them, without copying them.
    fn are(&self, graph: &Graph, ports: &[OutputPort]) -> bool {
        self.ports == ports
            && match &self.schemas {
                // The schemas were read for these ports, so there is one for each.
                Some(schemas) => ports
                    .iter()
                    .zip(schemas)
                    .all(|(&port, schema)| graph.output_schema(port) == Some(schema)),
                None => ports
                    .iter()
                    .any(|&port| graph.output_schema(port).is_none()),
            }
    }

    /// `ports` with the schemas `graph` gives them.
    fn of(graph: &Graph, ports: &[OutputPort]) -> Self {
        Self {
            ports: ports.to_vec(),
            schemas: output_schemas(graph, ports),
        }
    }
}

fn output_schemas(graph: &Graph, ports: &[OutputPort]) -> Option<Vec<Schema>> {
    let mut schemas = Vec::with_capacity(ports.len());
    for &port in ports {
        schemas.push(graph.output_schema(port)?.clone());
    }
    Some(schemas)
}

impl Running {
    /// Binds the instance again if the settings it draws with, the draft's or the graph's, changed,
    /// and checks the bound outputs if they or their schemas changed since the last check or
    /// that Bind. Returns whether either happened, and whether the Bind reads other inputs than
    /// before, so the graph resets them.
    fn rebind_and_check(
        &mut self,
        graph: &Graph,
        inputs: &[OutputPort],
        settings: &[u8],
        problems: &mut Vec<Problem>,
    ) -> (bool, bool) {
        let Some(instance) = self.instance.as_mut() else {
            return (false, false);
        };
        let settings = self.draft.as_deref().unwrap_or(settings);
        let mut new_inputs = false;
        if self.bound_with.as_deref() != Some(settings) {
            let schemas = output_schemas(graph, inputs);
            let bound = instance
                .bind(settings, schemas.as_deref().unwrap_or_default())
                .map_err(|message| problems.push(Problem::Bind(message)))
                .ok();
            new_inputs = match (&self.bound, &bound) {
                (Some(before), Some(now)) => before.inputs != now.inputs,
                (None, _) | (_, None) => true,
            };
            self.bound = bound;
            self.bound_with = Some(settings.to_vec());
            // A new Bind may read other schemas, so the outputs are checked again.
            self.checked = None;
        }
        if self
            .checked
            .as_ref()
            .is_some_and(|checked| checked.are(graph, inputs))
        {
            return (false, new_inputs);
        }
        let outputs = Outputs::of(graph, inputs);
        self.fits = false;
        if let (Some(bound), Some(schemas)) = (&self.bound, &outputs.schemas) {
            match bound.check(schemas) {
                Ok(()) => {
                    instance.check(schemas);
                    self.fits = true;
                }
                Err(unfit) => problems.push(Problem::Unfit(unfit)),
            }
        }
        self.checked = Some(outputs);
        (true, new_inputs)
    }

    fn new(kind: String, instance: Option<Box<dyn SeriesInstance>>) -> Self {
        Self {
            kind,
            instance,
            bound_with: None,
            bound: None,
            checked: None,
            fits: false,
            draft: None,
            version: SeriesVersion::next(),
            draw_failed: None,
            slowest: None,
            frames_over: 0,
        }
    }
}

impl fmt::Debug for SeriesInstances {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct Kinds<'a>(&'a [(SeriesId, Running)]);

        impl fmt::Debug for Kinds<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_map()
                    .entries(
                        self.0
                            .iter()
                            .map(|(id, running)| (id, running.kind.as_str())),
                    )
                    .finish()
            }
        }

        f.debug_struct("SeriesInstances")
            .field("series", &Kinds(&self.running.entries))
            .field("budget", &self.budget)
            .field("problems", &self.problems)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
pub(crate) mod tests;
