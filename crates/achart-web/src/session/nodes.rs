//! What the page adds to a session's chart and takes away: feeds and their rows, indicators,
//! series and panes.

use std::rc::Rc;

use achart_chart::SeriesInstance;

use achart_core::{Change, NodeDescription, NodeId, PaneId, Placement, Series, SeriesId, Settings};

use super::{FeedState, Session, encode};
use crate::WebError;
use crate::event::Event;
use crate::feed::{
    self, Edit, FEED_KIND, FEED_SETTINGS_VERSION, FeedNode, FeedSchema, Queue, Rows,
};

impl Session {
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
        let first = feed::dataset_of(schema, rows)?;
        let settings = encode(&Settings::new().with("schema", schema.name()))?;
        let queue = Queue::default();
        queue.borrow_mut().push(Change::Reset(first));
        let node = FeedNode::new(schema, Rc::clone(&queue));
        let description = NodeDescription {
            kind: FEED_KIND.into(),
            settings,
            settings_version: FEED_SETTINGS_VERSION,
        };
        let id = self.graph.add_node(Box::new(node), description);
        let feed = FeedState {
            schema,
            queue,
            older_asked: None,
        };
        self.feeds.push((id, feed));
        let mut events = self.step(now);
        events.extend(self.older_events());
        Ok((id, events))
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
    /// no row, or the row is dated before the second-to-last row of the feed.
    pub fn update_last(
        &mut self,
        feed: NodeId,
        row: &Rows<'_>,
        now: f64,
    ) -> Result<Vec<Event>, WebError> {
        self.edit(feed, Edit::UpdateLast, row, now)
    }

    /// Adds `rows` before the rows of `feed`, as older rows a source loads late (ADR 0036,
    /// ADR 0050), and steps the graph at `now`. Only the rows dated before the feed's first row
    /// are added: rows the feed already has, at or after that time, stay as they are.
    ///
    /// # Errors
    ///
    /// As [`append`](Self::append), without the check against the feed's last row.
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
    /// (ADR 0040) and the schema's defaults for the rest, and steps the graph at `now`. Returns
    /// its id and the events of the step.
    ///
    /// # Errors
    ///
    /// [`WebError::UnknownKind`] if the package's factory has no settings version or schema for
    /// `kind`, [`WebError::Settings`] if the settings don't fit the schema,
    /// [`WebError::NoSuchNode`] if the graph has no node `input`, [`WebError::Node`] if the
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
        let (settings, _) = self.checked_settings(kind, settings)?;
        self.check_input(input)?;
        let description = NodeDescription {
            kind: kind.to_owned(),
            settings: encode(&settings)?,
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

    /// Takes the feed or indicator `node` out of the graph, as a feed's `remove` does, and steps
    /// the graph at `now`. The indicators that read it wait for an input, and the series that
    /// read it draw nothing, until the page removes them too.
    ///
    /// # Errors
    ///
    /// [`WebError::NoSuchNode`] if the graph has no such node.
    pub fn remove_node(&mut self, node: NodeId, now: f64) -> Result<Vec<Event>, WebError> {
        if !self.graph.remove(node) {
            return Err(WebError::NoSuchNode(node));
        }
        self.feeds.retain(|(id, _)| *id != node);
        Ok(self.step(now))
    }

    /// Adds a series of `kind`, such as `chart.candles`, of the first output of `input`, with
    /// `settings` (ADR 0065) and the schema's defaults for the rest, on the first axis of `pane`.
    ///
    /// The series binds with the settings and is checked against `input`'s output now, so a
    /// line of a column the output lacks is refused here rather than failing when drawn.
    ///
    /// # Errors
    ///
    /// [`WebError::UnknownKind`] if the package has no series of `kind`,
    /// [`WebError::Settings`] if the settings don't fit its schema, [`WebError::NoSuchNode`],
    /// [`WebError::Unfit`] if it can't read `input`'s output, [`WebError::NoSuchPane`],
    /// [`WebError::SettingsTooLarge`], and [`WebError::Graph`] if the graph refuses the series.
    /// Nothing is added.
    pub fn add_series(
        &mut self,
        kind: &str,
        input: NodeId,
        pane: PaneId,
        settings: &Settings,
    ) -> Result<SeriesId, WebError> {
        // `SeriesKinds` tells whether it has a kind only by starting an instance of it. The
        // instance binds here to check the input, and is dropped: the next frame starts the
        // series' own. An instance that fails to start is of a kind the package has, and the
        // frame reports why.
        let Some(instance) = self.kinds.start(kind) else {
            return Err(WebError::UnknownKind(kind.to_owned()));
        };
        let (settings, version) = self.checked_settings(kind, settings)?;
        let settings = encode(&settings)?;
        self.check_input(input)?;
        if let Ok(instance) = instance {
            self.check_series(kind, instance, &settings, input)?;
        }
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
            settings_version: Some(version),
            settings,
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

    /// Takes series `id` off the chart, as a series' `remove` does.
    ///
    /// # Errors
    ///
    /// [`WebError::NoSuchSeries`] if the graph has no such series.
    pub fn remove_series(&mut self, id: SeriesId) -> Result<(), WebError> {
        match self.graph.remove_series(id) {
            Some(_) => Ok(()),
            None => Err(WebError::NoSuchSeries(id)),
        }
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

    /// Queues `edit` with `rows` for `feed` once they keep its rows in order, steps, and returns
    /// the step's events and older if the view now reaches the feed's first row, as after older
    /// rows that didn't fill it.
    fn edit(
        &mut self,
        feed: NodeId,
        edit: Edit,
        rows: &Rows<'_>,
        now: f64,
    ) -> Result<Vec<Event>, WebError> {
        let Some(state) = self.feed(feed) else {
            return Err(WebError::NoSuchFeed(feed));
        };
        let given = feed::dataset_of(state.schema, rows)?;
        let change = feed::checked_change(edit, self.graph.output(feed.output(0)), given)?;
        state.queue.borrow_mut().push(change);
        self.graph.wake(feed);
        let mut events = self.step(now);
        events.extend(self.older_events());
        Ok(events)
    }

    /// The names of the columns of the first output of `node`, the key first, such as `time` and
    /// `sma` for an SMA, so a page can pick the column a series draws. Empty while the output has
    /// no schema.
    ///
    /// # Errors
    ///
    /// [`WebError::NoSuchNode`] if the graph has no such node.
    pub fn output_columns(&self, node: NodeId) -> Result<Vec<String>, WebError> {
        self.check_input(node)?;
        let schema = self.graph.output_schema(node.output(0));
        let columns = schema.map(|schema| &schema.columns[..]).unwrap_or_default();
        let mut names = Vec::with_capacity(columns.len());
        for column in columns {
            names.push(column.name.clone());
        }
        Ok(names)
    }

    /// `settings` with the defaults of `kind`'s schema for the settings they lack, checked
    /// against the schema.
    fn checked_settings(
        &self,
        kind: &str,
        settings: &Settings,
    ) -> Result<(Settings, u32), WebError> {
        let Some(schema) = self.schemas.settings_schema(kind) else {
            return Err(WebError::UnknownKind(kind.to_owned()));
        };
        let filled = schema.fill_defaults(settings.clone());
        // Native lite series and indicators do not have plugin-owned theme tokens.
        schema
            .check_for(&filled, None)
            .map_err(|invalid| WebError::Settings {
                kind: kind.to_owned(),
                invalid,
            })?;
        Ok((filled, schema.version))
    }

    /// Binds `instance`, a series of `kind`, with `settings` and checks it can read `input`'s
    /// first output, if that output has a schema yet.
    fn check_series(
        &self,
        kind: &str,
        mut instance: Box<dyn SeriesInstance>,
        settings: &[u8],
        input: NodeId,
    ) -> Result<(), WebError> {
        let Some(schema) = self.graph.output_schema(input.output(0)) else {
            return Ok(());
        };
        let outputs = [schema.clone()];
        let unfit = |reason: String| WebError::Unfit {
            kind: kind.to_owned(),
            reason,
        };
        let bound = instance.bind(settings, &outputs).map_err(unfit)?;
        bound
            .check(&outputs)
            .map_err(|mismatch| unfit(mismatch.to_string()))
    }

    /// Fails if the graph has no node `input`.
    fn check_input(&self, input: NodeId) -> Result<(), WebError> {
        match self.graph.description(input) {
            Some(_) => Ok(()),
            None => Err(WebError::NoSuchNode(input)),
        }
    }
}
