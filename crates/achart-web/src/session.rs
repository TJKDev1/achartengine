//! A chart on a web page as plain Rust: the graph with its feeds and indicators, the chart that
//! shows their series, the theme, and the events of the JS API (ADR 0068).

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use achart_abi::SettingsCodec as _;
use achart_chart::{ChartView, SeriesInstances, SeriesKinds};
use achart_core::{
    Change, ChartId, ChartState, Graph, NodeDescription, NodeFactory, NodeId, PaneId, Placement,
    Series, SeriesId, Settings, Timestamp, WindowId,
};
use achart_draw::theme::{Mode, Theme};
use achart_view::{Area, Chart, Locale, PaneLayout, Span, ZoneOffsets};

use crate::WebError;
use crate::event::{Event, Redraw};
use crate::feed::{self, Edit, FEED_KIND, FeedNode, FeedSchema, Queue, Rows};
use crate::theme::{ThemeLayers, ThemeText, ThemeWarning};
use crate::time::step_time;

mod input;

/// A chart on a web page: a graph whose rows come from feeds, the chart that shows the graph's
/// series in its panes, and the theme it is drawn in (ADR 0068).
///
/// The page hands rows to feeds, adds indicators and series by kind, and passes the size, input,
/// locale and time zone. The session gives back draw lists in CSS pixels and the events each call
/// caused, and calls nothing in the page.
///
/// The package that compiles the session in hands it the kinds of node and series it has, so the
/// session itself has none but the feed. The graph keeps no undo history and no journal, since a
/// page has neither. It steps after each call that changes rows or nodes, at the time the page's
/// clock gives, and never goes back in time (ADR 0053).
pub struct Session {
    graph: Graph,
    /// Builds the package's nodes, such as `achart.sma`.
    nodes: Box<dyn NodeFactory>,
    /// Starts the package's series, such as `chart.candles`.
    kinds: Box<dyn SeriesKinds>,
    series: SeriesInstances,
    view: ChartView,
    /// The graph's chart the session shows.
    chart_id: ChartId,
    chart: Chart,
    feeds: BTreeMap<NodeId, Feed>,
    /// The time of the latest step, which the next must come after.
    last_step: Option<Timestamp>,
    /// The canvas, in CSS pixels.
    area: Area,
    theme_layers: ThemeLayers,
    mode: Mode,
    reduced_motion: bool,
    theme: Theme,
    /// The crosshair's time when it was last reported, so a move on the same row reports none.
    crosshair: Option<Timestamp>,
    /// Where the primary button went down, while it is down and the pointer hasn't moved from
    /// there: releasing it is a click.
    pressed: Option<achart_draw::Point>,
}

/// A feed the session added.
struct Feed {
    schema: FeedSchema,
    /// What the session queued for the feed's node. Every call steps the graph, which empties it,
    /// so the node's output holds every row the page gave.
    queue: Queue,
    /// The feed's first row when the session last told the page the view reached it.
    older_asked: Option<Timestamp>,
}

impl Session {
    /// The pane at the top of the chart, which a new session's chart has. Panes are added under
    /// it.
    pub const TOP_PANE: PaneId = PaneId(0);

    /// A session whose indicators `nodes` builds and whose series `kinds` starts, with no rows, a
    /// chart of one pane, a size of 0, the engine's base theme in dark mode, the default locale
    /// and UTC.
    ///
    /// `nodes` gives the settings version of each kind it builds
    /// ([`NodeFactory::settings_version`]), which a saved graph records (ADR 0062); a kind
    /// without one is a kind the package doesn't compile in.
    ///
    /// # Errors
    ///
    /// [`WebError::Graph`] if the graph refuses the chart, which a new graph doesn't.
    pub fn new(nodes: Box<dyn NodeFactory>, kinds: Box<dyn SeriesKinds>) -> Result<Self, WebError> {
        let mut graph = Graph::new();
        graph.set_undo_limit(0);
        let window = WindowId(1);
        graph.add_window(window);
        let chart_id = graph
            .add_chart(ChartState {
                symbol: String::new(),
                timeframe: String::new(),
                window,
            })
            .map_err(|error| WebError::Graph(error.to_string()))?;
        let theme_layers = ThemeLayers::default();
        let mode = Mode::default();
        let theme = theme_layers.theme(mode, false);
        Ok(Self {
            graph,
            nodes,
            kinds,
            series: SeriesInstances::new(),
            view: ChartView::new(),
            chart_id,
            chart: Chart {
                viewport: None,
                panes: PaneLayout::default(),
                link: None,
            },
            feeds: BTreeMap::new(),
            last_step: None,
            area: area(0.0, 0.0),
            theme_layers,
            mode,
            reduced_motion: false,
            theme,
            crosshair: None,
            pressed: None,
        })
    }

    /// Adds a feed of `schema` that starts with `rows`, steps the graph at `now`, milliseconds
    /// since the Unix epoch, and returns the feed's id and the events of the step.
    ///
    /// # Errors
    ///
    /// [`WebError::Feed`] if the rows aren't rows of `schema` in time order. Nothing is added.
    pub fn add_feed(
        &mut self,
        schema: FeedSchema,
        rows: &Rows<'_>,
        now: f64,
    ) -> Result<(NodeId, Vec<Event>), WebError> {
        let first = feed::rows(schema, rows)?;
        let settings = encode(&Settings::new().with("schema", schema.name()))?;
        let queue = Queue::default();
        queue.borrow_mut().push(Change::Reset(first));
        let node = FeedNode::new(schema, Rc::clone(&queue));
        let description = NodeDescription {
            kind: FEED_KIND.into(),
            settings,
            settings_version: 1,
        };
        let id = self.graph.add_node(Box::new(node), description);
        let feed = Feed {
            schema,
            queue,
            older_asked: None,
        };
        self.feeds.insert(id, feed);
        Ok((id, self.step(now)))
    }

    /// Replaces the rows of `feed` with `rows`, as `setData` does, and steps the graph at `now`.
    ///
    /// # Errors
    ///
    /// As [`append`](Self::append), without the check against the rows the feed has.
    pub fn set_data(
        &mut self,
        feed: NodeId,
        rows: &Rows<'_>,
        now: f64,
    ) -> Result<Vec<Event>, WebError> {
        self.edit(feed, Edit::SetData, rows, now)
    }

    /// Adds `rows` after the rows of `feed`, and steps the graph at `now`.
    ///
    /// # Errors
    ///
    /// [`WebError::NoSuchFeed`] if the session has no such feed, and [`WebError::Feed`] if the
    /// rows aren't rows of its schema in time order, or the first is dated before the feed's last
    /// row; the error names the first bad row. The feed and the graph are unchanged.
    pub fn append(
        &mut self,
        feed: NodeId,
        rows: &Rows<'_>,
        now: f64,
    ) -> Result<Vec<Event>, WebError> {
        self.edit(feed, Edit::Append, rows, now)
    }

    /// Replaces the last row of `feed` with `row`, one row, as for a bar that is still forming,
    /// and steps the graph at `now`.
    ///
    /// # Errors
    ///
    /// As [`append`](Self::append), and [`WebError::Feed`] if `row` isn't one row, the feed has
    /// no row, or the row is dated before the feed's row before its last.
    pub fn update_last(
        &mut self,
        feed: NodeId,
        row: &Rows<'_>,
        now: f64,
    ) -> Result<Vec<Event>, WebError> {
        self.edit(feed, Edit::UpdateLast, row, now)
    }

    /// Adds `rows` before the rows of `feed`, as older rows a source loads late (ADR 0036,
    /// ADR 0050), and steps the graph at `now`.
    ///
    /// # Errors
    ///
    /// As [`append`](Self::append), and [`WebError::Feed`] if a row is dated after the feed's
    /// first row.
    pub fn prepend(
        &mut self,
        feed: NodeId,
        rows: &Rows<'_>,
        now: f64,
    ) -> Result<Vec<Event>, WebError> {
        self.edit(feed, Edit::Prepend, rows, now)
    }

    /// Adds an indicator of `kind`, such as `achart.sma`, which reads the first output of
    /// `input`, a feed or another indicator, with `settings` under the names its schema gives
    /// (ADR 0040), and steps the graph at `now`. Returns its id and the events of the step.
    ///
    /// # Errors
    ///
    /// [`WebError::UnknownKind`] if the package's factory has no settings version for `kind`,
    /// [`WebError::NoSuchInput`] if the graph has no node `input`, [`WebError::Node`] if the
    /// factory refuses the settings, [`WebError::Connect`] if the indicator can't read `input`'s
    /// output, and [`WebError::SettingsTooLarge`]. Nothing is added.
    pub fn add_indicator(
        &mut self,
        kind: &str,
        input: NodeId,
        settings: &Settings,
        now: f64,
    ) -> Result<(NodeId, Vec<Event>), WebError> {
        let Some(settings_version) = self.nodes.settings_version(kind) else {
            return Err(WebError::UnknownKind(kind.to_owned()));
        };
        self.check_input(input)?;
        let description = NodeDescription {
            kind: kind.to_owned(),
            settings: encode(settings)?,
            settings_version,
        };
        let node = self
            .graph
            .add_described(description, self.nodes.as_mut())
            .map_err(WebError::Node)?;
        if let Err(error) = self.graph.connect(input.output(0), node.input(0)) {
            self.graph.remove(node);
            return Err(WebError::Connect(error));
        }
        Ok((node, self.step(now)))
    }

    /// Adds a series of `kind`, such as `chart.candles`, of the first output of `input`, with
    /// `settings` (ADR 0065), on the first axis of `pane`. A kind the package doesn't compile in
    /// is kept and drawn as nothing, and the next [`draw`](Self::draw) reports it.
    ///
    /// # Errors
    ///
    /// [`WebError::NoSuchInput`], [`WebError::NoSuchPane`], [`WebError::SettingsTooLarge`], and
    /// [`WebError::Graph`] if the graph refuses the series. Nothing is added.
    pub fn add_series(
        &mut self,
        kind: &str,
        input: NodeId,
        pane: PaneId,
        settings: &Settings,
    ) -> Result<SeriesId, WebError> {
        self.check_input(input)?;
        let Some(axis) = self
            .chart
            .panes
            .pane(pane)
            .and_then(|found| found.axes.first())
        else {
            return Err(WebError::NoSuchPane(pane));
        };
        let series = Series {
            kind: kind.to_owned(),
            settings: encode(settings)?,
            inputs: vec![input.output(0)],
            owner: None,
            placements: vec![Placement {
                chart: self.chart_id,
                pane,
                axis: axis.id,
            }],
        };
        self.graph
            .add_series(series)
            .map_err(|error| WebError::Graph(error.to_string()))
    }

    /// Adds a pane of `height`, its share of the chart's height, under the others, and returns
    /// its id. A new chart's one pane has a height of 1.
    ///
    /// # Errors
    ///
    /// [`WebError::Layout`] if `height` isn't finite and above 0.
    pub fn add_pane(&mut self, height: f64) -> Result<PaneId, WebError> {
        self.chart
            .panes
            .add_pane(usize::MAX, height)
            .map(|(pane, _)| pane)
            .map_err(WebError::Layout)
    }

    /// Sets the canvas's size in CSS pixels.
    ///
    /// # Errors
    ///
    /// [`WebError::BadSize`] if a side isn't finite or is below 0. The size is unchanged.
    pub fn set_size(&mut self, width: f64, height: f64) -> Result<(), WebError> {
        let fits = |side: f64| side.is_finite() && side >= 0.0;
        if !(fits(width) && fits(height)) {
            return Err(WebError::BadSize { width, height });
        }
        self.area = area(width, height);
        Ok(())
    }

    /// Writes labels in `locale` from now on, which the page fills from `Intl`, and says whether
    /// it changed.
    pub fn set_locale(&mut self, locale: Locale) -> bool {
        self.view.set_locale(locale)
    }

    /// Shows times in `zone` from now on, which the page works out for the data's span, and says
    /// whether it changed.
    pub fn set_zone(&mut self, zone: ZoneOffsets) -> bool {
        self.view.set_zone(zone)
    }

    /// Draws with `layers`, theme files bottom first, from now on, and returns the new theme's
    /// warnings.
    ///
    /// # Errors
    ///
    /// [`WebError::Theme`] if a layer isn't a theme file or its `base` names neither the
    /// built-in theme the stack lies on nor a layer below it. The theme is unchanged.
    pub fn set_theme(&mut self, layers: &[ThemeText<'_>]) -> Result<Vec<ThemeWarning>, WebError> {
        self.theme_layers = ThemeLayers::read(layers)?;
        Ok(self.restyle())
    }

    /// Draws in `mode` from now on, unless the layers fix one, and returns the theme's warnings,
    /// since contrast differs by mode.
    pub fn set_mode(&mut self, mode: Mode) -> Vec<ThemeWarning> {
        self.mode = mode;
        self.restyle()
    }

    /// Sets every duration to 0 from now on while `reduced` is true, as the page's
    /// `prefers-reduced-motion` asks (ADR 0060), and returns the theme's warnings.
    pub fn set_reduced_motion(&mut self, reduced: bool) -> Vec<ThemeWarning> {
        self.reduced_motion = reduced;
        self.restyle()
    }

    /// The theme to draw with, which resolves the tokens of the draw lists.
    #[must_use]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Gets the series ready and draws the chart, filling the canvas. A series that failed or a
    /// kind the package lacks comes back as an [`Event::Error`], once.
    pub fn draw(&mut self) -> Redraw {
        let charts = [self.chart_id];
        self.series
            .before_frame(&mut self.graph, self.kinds.as_mut(), &charts);
        let mut events = Vec::new();
        let chart = (self.chart_id, &self.chart);
        let commands = self
            .view
            .draw_in(&self.graph, &mut self.series, chart, self.area)
            .unwrap_or_else(|error| {
                events.push(Event::Error(error.to_string()));
                Vec::new()
            });
        let problems = self.series.take_problems().into_iter();
        events.extend(
            problems.map(|problem| Event::Error(format!("{}: {}", problem.series, problem.kind))),
        );
        Redraw { commands, events }
    }

    /// Queues `edit` with `rows` for `feed` once they keep its rows in order, and steps.
    fn edit(
        &mut self,
        feed: NodeId,
        edit: Edit,
        rows: &Rows<'_>,
        now: f64,
    ) -> Result<Vec<Event>, WebError> {
        let Some(state) = self.feeds.get(&feed) else {
            return Err(WebError::NoSuchFeed(feed));
        };
        let given = feed::rows(state.schema, rows)?;
        let change = feed::change(edit, self.graph.output(feed.output(0)), given)?;
        state.queue.borrow_mut().push(change);
        self.graph.wake(feed);
        Ok(self.step(now))
    }

    /// Steps the graph at the page's time `now`, or a nanosecond after the last step if that
    /// isn't later, drops the journal, and returns an error event for each node that failed.
    fn step(&mut self, now: f64) -> Vec<Event> {
        let now = step_time(now, self.last_step);
        self.last_step = Some(now);
        let failed = self.graph.step(now).err().unwrap_or_default();
        drop(self.graph.take_journal());
        failed
            .into_iter()
            .map(|error| Event::Error(error.to_string()))
            .collect()
    }

    /// Fails if the graph has no node `input`.
    fn check_input(&self, input: NodeId) -> Result<(), WebError> {
        match self.graph.description(input) {
            Some(_) => Ok(()),
            None => Err(WebError::NoSuchInput(input)),
        }
    }

    /// Builds the theme again from the layers, mode and motion, and returns its warnings.
    fn restyle(&mut self) -> Vec<ThemeWarning> {
        self.theme = self.theme_layers.theme(self.mode, self.reduced_motion);
        self.theme_layers.warnings(&self.theme)
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("chart", &self.chart)
            .field("feeds", &self.feeds.keys().collect::<Vec<_>>())
            .field("last_step", &self.last_step)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// `settings` encoded as the graph holds them, a MessagePack map.
fn encode(settings: &Settings) -> Result<Vec<u8>, WebError> {
    settings
        .encode()
        .map_err(|_too_large| WebError::SettingsTooLarge)
}

/// A canvas `width` by `height` CSS pixels, from its top-left corner.
fn area(width: f64, height: f64) -> Area {
    Area {
        x: Span::new(0.0, width),
        y: Span::new(0.0, height),
    }
}

#[cfg(test)]
mod tests;
