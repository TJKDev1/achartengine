//! A chart on a web page as plain Rust: the graph with its feeds and indicators, the chart that
//! shows their series, the theme, and the events of the JS API (ADR 0068).

use std::fmt;

use achart_abi::SettingsCodec as _;
use achart_abi::settings_schema::SettingsSchema;
use achart_chart::{ChartView, SeriesInstances, SeriesKinds};
use achart_core::{
    ChartId, ChartState, Graph, NodeFactory, NodeId, PaneId, Settings, Timestamp, WindowId,
};
use achart_draw::text::Measure;
use achart_draw::theme::{Layer, Mode, Theme};
use achart_frontend_canvas::{Canvas2d, MeasureCache, Surface};
use achart_view::{
    Area, Chart, ChartRange, Latest, Locale, PaneLayout, Span, Viewport, ZoneOffsets,
};

use crate::WebError;
use crate::event::{Event, Redraw, TimeRange};
use crate::feed::{FeedSchema, Queue};
use crate::theme::{ThemeLayers, ThemeText, ThemeWarning};
use crate::time::{from_millis, step_time};

mod input;
mod nodes;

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
    /// The settings of each of the package's kinds, which a page's settings are checked against.
    schemas: Box<dyn SettingsSchemas>,
    /// The running series instances, bound before each frame.
    series: SeriesInstances,
    /// Draws `chart` and turns input into changes to it.
    view: ChartView,
    /// The graph's chart the session shows.
    chart_id: ChartId,
    /// The panes and range, which the session owns.
    chart: Chart,
    /// Whether the view moved to a range whose times it couldn't tell yet, so a draw sends them.
    range_unsent: bool,
    /// Feeds added to the session, kept sorted by id. A chart has a handful, so a list avoids a
    /// `BTreeMap` instantiation in the lite `.wasm` (#527).
    feeds: Vec<(NodeId, FeedState)>,
    /// The time of the latest step, which the next must come after.
    last_step: Option<Timestamp>,
    /// The canvas, in CSS pixels.
    area: Area,
    builtin_layers: usize,
    fixed_mode: Option<Mode>,
    mode: Mode,
    reduced_motion: bool,
    theme: Theme,
    /// The crosshair's time when it was last reported, so a move on the same row reports none.
    reported_crosshair: Option<Timestamp>,
    /// Where a press that may become a click started, while it may.
    click_start: Option<input::ClickStart>,
    /// Cached canvas text measurements kept across frames until web fonts load.
    measure_cache: MeasureCache,
}

/// The settings each node and series kind a package compiles in takes (ADR 0040), which a
/// [`Session`] fills a page's settings with and checks them against before it adds the node or
/// the series, as the desktop host does a plugin's. The lite and the full build check the same
/// schemas, so they refuse the same settings.
pub trait SettingsSchemas {
    /// The settings `kind` takes, or `None` if the package has no node or series of `kind`.
    fn settings_schema(&self, kind: &str) -> Option<SettingsSchema>;
}

/// A feed the session added.
struct FeedState {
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

    /// A session whose indicators `nodes` builds and whose series `kinds` starts, with the
    /// settings `schemas` gives for each, with no rows, a chart of one pane, a size of 0, the
    /// engine's base theme in dark mode, the default locale and UTC.
    ///
    /// `nodes` gives the settings version of each kind it builds
    /// ([`NodeFactory::settings_version`]), which a saved graph records (ADR 0062); a kind
    /// without one is a kind the package doesn't compile in.
    ///
    /// # Errors
    ///
    /// [`WebError::Graph`] if the graph refuses the chart, which a new graph doesn't.
    pub fn new(
        nodes: Box<dyn NodeFactory>,
        kinds: Box<dyn SeriesKinds>,
        schemas: Box<dyn SettingsSchemas>,
    ) -> Result<Self, WebError> {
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
        let mode = Mode::default();
        let theme = Theme::new(mode);
        Ok(Self {
            graph,
            nodes,
            kinds,
            schemas,
            series: SeriesInstances::new(),
            view: ChartView::new(),
            chart_id,
            chart: Chart {
                range: ChartRange::All,
                panes: PaneLayout::default(),
                link: None,
            },
            range_unsent: false,
            feeds: Vec::new(),
            last_step: None,
            area: area(0.0, 0.0),
            builtin_layers: 0,
            fixed_mode: None,
            mode,
            reduced_motion: false,
            theme,
            reported_crosshair: None,
            click_start: None,
            measure_cache: MeasureCache::new(),
        })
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

    /// The schema of feed `feed`, which says what columns its rows have, or `None` if the
    /// session has no such feed.
    #[must_use]
    pub fn feed_schema(&self, feed: NodeId) -> Option<FeedSchema> {
        self.feed(feed).map(|state| state.schema)
    }

    fn feed(&self, id: NodeId) -> Option<&FeedState> {
        self.feeds
            .iter()
            .find(|(node, _)| *node == id)
            .map(|(_, state)| state)
    }

    /// Shows `range`, or every row with `None`, as `setRange` does, and returns the events it
    /// caused: the range if it changed, and older if the view now reaches a feed's first row.
    ///
    /// # Errors
    ///
    /// [`WebError::BadRange`] if a time isn't one the chart can show or `to` isn't after `from`.
    /// The range is unchanged.
    pub fn set_range(&mut self, range: Option<TimeRange>) -> Result<Vec<Event>, WebError> {
        let range = match range {
            None => ChartRange::All,
            Some(range) => ChartRange::Fixed(viewport_of(range)?),
        };
        Ok(self.move_to(range))
    }

    /// Shows the newest rows, `bar_width` pixels from one to the next with `room` bars of empty
    /// space to the right of the last, and follows new ones, as `setRange` does. Returns the
    /// events as [`set_range`](Self::set_range) does.
    ///
    /// # Errors
    ///
    /// [`WebError::BadLatest`] if `bar_width` isn't finite and above 0, or `room` isn't finite and
    /// at least 0. The range is unchanged.
    pub fn follow(&mut self, bar_width: f64, room: f64) -> Result<Vec<Event>, WebError> {
        let latest = Latest::new(bar_width, room).map_err(WebError::BadLatest)?;
        Ok(self.move_to(ChartRange::Latest(latest)))
    }

    fn move_to(&mut self, range: ChartRange) -> Vec<Event> {
        if range == self.chart.range {
            return Vec::new();
        }
        self.chart.range = range;
        let mut events = Vec::new();
        events.extend(self.range_event());
        events.extend(self.older_events());
        events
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
        let stack = ThemeLayers::read(layers)?;
        self.builtin_layers = stack.under;
        self.fixed_mode = stack.fixed;
        self.theme = stack.into_theme(self.mode, self.reduced_motion);
        Ok(self.theme_warnings())
    }

    /// Draws in `mode` from now on, unless the layers fix one, and returns the theme's warnings,
    /// since contrast differs by mode.
    pub fn set_mode(&mut self, mode: Mode) -> Vec<ThemeWarning> {
        self.mode = mode;
        self.theme.set_mode(self.fixed_mode.unwrap_or(mode));
        self.theme_warnings()
    }

    /// Sets every duration to 0 from now on while `reduced` is true, as the page's
    /// `prefers-reduced-motion` asks (ADR 0060), and returns the theme's warnings.
    pub fn set_reduced_motion(&mut self, reduced: bool) -> Vec<ThemeWarning> {
        if reduced != self.reduced_motion {
            if reduced {
                self.theme.push(Layer::reduced_motion());
            } else {
                // Only this method and set_theme put the motion layer on top.
                self.theme.pop();
            }
            self.reduced_motion = reduced;
        }
        self.theme_warnings()
    }

    /// Whether the chart draws each pane's top-left value legend. Defaults to `true`.
    #[must_use]
    pub const fn legend(&self) -> bool {
        self.view.show_legend()
    }

    /// Shows or hides each pane's top-left value legend from now on, and says whether it changed.
    ///
    /// Hiding the legend leaves crosshair events unchanged.
    pub fn set_legend(&mut self, show: bool) -> bool {
        self.view.set_show_legend(show)
    }

    /// The theme to draw with, which resolves the tokens of the draw lists.
    #[must_use]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Forgets the text measurements kept from earlier frames, so the next [`paint`](Self::paint)
    /// measures labels on the canvas again, as when a web font finishes loading (ADR 0068).
    pub fn clear_measure_cache(&mut self) {
        self.measure_cache.clear();
    }

    /// Gets the series ready and draws the chart, filling the canvas. A series that failed comes
    /// back as an [`Event::Error`], once.
    ///
    /// The events also have an [`Event::Older`] for each feed whose first row the view newly
    /// reaches, as after a resize or a new series, and the [`Event::Range`] of a view that began to
    /// follow before it had rows or a size.
    pub fn draw(&mut self) -> Redraw {
        self.draw_with(None)
    }

    /// As [`draw`](Self::draw), measuring axis labels through `measure` in the session's theme so
    /// y-axis widths and label positions follow the frontend's fonts (ADR 0068).
    pub fn draw_measured(&mut self, measure: &dyn Measure) -> Redraw {
        self.draw_with(Some(measure))
    }

    fn draw_with(&mut self, measure: Option<&dyn Measure>) -> Redraw {
        let charts = [self.chart_id];
        self.series
            .before_frame(&mut self.graph, self.kinds.as_mut(), &charts);
        let mut events = Vec::new();
        let chart = (self.chart_id, &self.chart);
        let drawn = match measure {
            Some(measure) => self.view.draw_in_measured(
                (&self.graph, &mut self.series),
                chart,
                self.area,
                (&self.theme, measure),
            ),
            None => self
                .view
                .draw_in(&self.graph, &mut self.series, chart, self.area),
        };
        let commands = drawn.unwrap_or_else(|error| {
            events.push(Event::Error(error.to_string()));
            Vec::new()
        });
        self.collect_series_errors(&mut events);
        self.collect_view_events(&mut events);
        Redraw { commands, events }
    }

    /// Measures axis labels on `canvas` through the session's cache, builds the frame, draws it
    /// onto `canvas` in the session's theme at `ratio` device pixels per CSS pixel, and returns
    /// the events drawing caused. A ratio that isn't a finite number above 0 draws nothing.
    pub fn paint(&mut self, canvas: &mut impl Canvas2d, ratio: f64) -> Vec<Event> {
        let charts = [self.chart_id];
        self.series
            .before_frame(&mut self.graph, self.kinds.as_mut(), &charts);
        let mut events = Vec::new();
        let chart = (self.chart_id, &self.chart);
        let commands = {
            let measure = self.measure_cache.measurer(canvas, &self.theme);
            self.view
                .draw_in_measured(
                    (&self.graph, &mut self.series),
                    chart,
                    self.area,
                    (&self.theme, &measure),
                )
                .unwrap_or_else(|error| {
                    events.push(Event::Error(error.to_string()));
                    Vec::new()
                })
        };
        self.collect_series_errors(&mut events);
        self.collect_view_events(&mut events);
        let surface = Surface {
            width: self.area.x.end,
            height: self.area.y.end,
            ratio,
        };
        achart_frontend_canvas::draw(&commands, &self.theme, surface, canvas);
        events
    }

    /// Appends any new series problems from the frame to `events`.
    fn collect_series_errors(&mut self, events: &mut Vec<Event>) {
        for problem in self.series.take_problems() {
            events.push(Event::Error(format!(
                "{}: {}",
                problem.series, problem.kind
            )));
        }
    }

    /// Steps the graph at the page's time `now`, or a nanosecond after the last step if that
    /// isn't later, drops the journal, and returns an error event for each node that failed.
    fn step(&mut self, now: f64) -> Vec<Event> {
        let now = step_time(now, self.last_step);
        self.last_step = Some(now);
        let failed = self.graph.step(now).err().unwrap_or_default();
        drop(self.graph.take_journal());
        let mut events = Vec::with_capacity(failed.len());
        for error in failed {
            events.push(Event::Error(error.to_string()));
        }
        events
    }

    fn theme_warnings(&self) -> Vec<ThemeWarning> {
        crate::theme::warnings(&self.theme, self.builtin_layers)
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("chart", &self.chart)
            .field(
                "feeds",
                &self.feeds.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            )
            .field("last_step", &self.last_step)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// The viewport that shows `range`.
fn viewport_of(range: TimeRange) -> Result<Viewport, WebError> {
    let bad = WebError::BadRange {
        from: range.from,
        to: range.to,
    };
    let (Some(from), Some(to)) = (from_millis(range.from), from_millis(range.to)) else {
        return Err(bad);
    };
    Viewport::new(from, to).map_err(|_empty| bad)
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
