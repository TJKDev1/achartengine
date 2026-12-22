//! The calls of the exported engine as plain Rust: a [`Session`] with the package's kinds, whose
//! arguments and results are numbers, strings, slices and [`Value`]s (ADR 0068).
//!
//! Every refusal is a message for the page, which `exports` throws as a `ChartError`.

use achart_core::{NodeId, PaneId, SeriesId};
use achart_web::input::{Input, Modifiers};
use achart_web::{
    Canvas2d, Event, FeedSchema, Mode, Point, Rows, Session, ThemeText, TimeRange, WebError,
};

use crate::kinds::Kinds;
use crate::settings::settings_for;
use crate::value::{self, Value, counted, id_from_js, js_id, js_node_id};
use crate::{input, locale};

/// A chart on a web page: the session, with the package's kinds compiled in.
#[derive(Debug)]
pub(crate) struct Chart {
    session: Session,
}

/// The events of a session's call as the wrapper decodes them, or its error's message.
fn events_or_message(events: Result<Vec<Event>, WebError>) -> Result<Value, String> {
    events
        .map(|events| value::events(&events))
        .map_err(|error| error.to_string())
}

/// Rows as the wrapper packs them: each row's time in milliseconds since the Unix epoch, and the
/// values of the schema's columns one column after the other, as many of each as there are
/// times. NaN is a missing value.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Packed<'a> {
    /// Each row's time.
    pub(crate) time: &'a [f64],
    /// Each column's values, the first column's first.
    pub(crate) values: &'a [f64],
}

/// What a feed call does with its rows: `setData`, `append`, `updateLast` or `prepend`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeedEdit {
    /// Replaces the feed's rows.
    SetData,
    /// Adds rows after the feed's.
    Append,
    /// Replaces the feed's last row.
    UpdateLast,
    /// Adds older rows before the feed's.
    Prepend,
}

impl Chart {
    /// A chart with no rows, as [`Session::new`] makes one.
    ///
    /// # Errors
    ///
    /// The session's message if it fails to start. A new session always starts.
    pub(crate) fn new() -> Result<Self, String> {
        let session = Session::new(Box::new(Kinds), Box::new(Kinds), Box::new(Kinds))
            .map_err(|error| error.to_string())?;
        Ok(Self { session })
    }

    /// Sets the canvas's size in CSS pixels.
    pub(crate) fn set_size(&mut self, width: f64, height: f64) -> Result<(), String> {
        self.session
            .set_size(width, height)
            .map_err(|error| error.to_string())
    }

    /// Adds a feed of `schema`, `"bars"` or `"points"`, with `rows`, and returns
    /// `[feed, events]`.
    pub(crate) fn add_feed(
        &mut self,
        schema: &str,
        rows: Packed<'_>,
        now: f64,
    ) -> Result<Value, String> {
        let schema = match schema {
            "bars" => FeedSchema::Bars,
            "points" => FeedSchema::Points,
            other => return Err(format!("a feed takes `bars` or `points`, not `{other}`")),
        };
        let columns = split(rows, schema.columns().len())?;
        let rows = Rows {
            time: rows.time,
            columns: &columns,
        };
        let (feed, events) = self
            .session
            .add_feed(schema, &rows, now)
            .map_err(|error| error.to_string())?;
        Ok(Value::List(vec![
            js_node_id(feed).into(),
            value::events(&events),
        ]))
    }

    /// Applies `edit` to `feed` with `rows`, and returns the events.
    pub(crate) fn edit_feed(
        &mut self,
        edit: FeedEdit,
        feed: f64,
        rows: Packed<'_>,
        now: f64,
    ) -> Result<Value, String> {
        let feed = node_id(feed)?;
        let Some(schema) = self.session.feed_schema(feed) else {
            return Err(WebError::NoSuchFeed(feed).to_string());
        };
        let columns = split(rows, schema.columns().len())?;
        let rows = Rows {
            time: rows.time,
            columns: &columns,
        };
        events_or_message(match edit {
            FeedEdit::SetData => self.session.set_data(feed, &rows, now),
            FeedEdit::Append => self.session.append(feed, &rows, now),
            FeedEdit::UpdateLast => self.session.update_last(feed, &rows, now),
            FeedEdit::Prepend => self.session.prepend(feed, &rows, now),
        })
    }

    /// Adds an indicator of `kind` reading `input`, with `settings`, which the session fills
    /// with the kind's defaults and checks against its schema, and returns `[indicator, events]`.
    pub(crate) fn add_indicator(
        &mut self,
        kind: &str,
        input: f64,
        settings: Vec<Value>,
        now: f64,
    ) -> Result<Value, String> {
        let input = node_id(input)?;
        let settings = settings_for(kind, settings)?;
        let (indicator, events) = self
            .session
            .add_indicator(kind, input, &settings, now)
            .map_err(|error| error.to_string())?;
        Ok(Value::List(vec![
            js_node_id(indicator).into(),
            value::events(&events),
        ]))
    }

    /// Adds a series of `kind` of `input` in `pane`, with `settings`, which the session fills
    /// with the kind's defaults and checks against its schema, and returns its id.
    pub(crate) fn add_series(
        &mut self,
        kind: &str,
        input: f64,
        pane: f64,
        settings: Vec<Value>,
    ) -> Result<f64, String> {
        let input = node_id(input)?;
        let pane = PaneId(parse_id("pane", pane)?);
        let settings = settings_for(kind, settings)?;
        let series = self
            .session
            .add_series(kind, input, pane, &settings)
            .map_err(|error| error.to_string())?;
        Ok(js_id(series.0))
    }

    /// The names of the columns of the first output of `node`, the key first.
    pub(crate) fn output_columns(&self, node: f64) -> Result<Vec<String>, String> {
        let node = node_id(node)?;
        self.session
            .output_columns(node)
            .map_err(|error| error.to_string())
    }

    /// Takes the feed or indicator `node` out, and returns the events.
    pub(crate) fn remove_node(&mut self, node: f64, now: f64) -> Result<Value, String> {
        let node = node_id(node)?;
        events_or_message(self.session.remove_node(node, now))
    }

    /// Takes series `series` off the chart.
    pub(crate) fn remove_series(&mut self, series: f64) -> Result<(), String> {
        let series = SeriesId(parse_id("series", series)?);
        self.session
            .remove_series(series)
            .map_err(|error| error.to_string())
    }

    /// Adds a pane of `height` under the others, and returns its id.
    pub(crate) fn add_pane(&mut self, height: f64) -> Result<f64, String> {
        let pane = self
            .session
            .add_pane(height)
            .map_err(|error| error.to_string())?;
        Ok(js_id(pane.0))
    }

    /// Shows the times from `from` to `to`, or every row with `None`, and returns the events.
    pub(crate) fn set_range(&mut self, range: Option<(f64, f64)>) -> Result<Value, String> {
        let range = range.map(|(from, to)| TimeRange { from, to });
        events_or_message(self.session.set_range(range))
    }

    /// Follows the newest rows, `bar_width` pixels apart with `room` bars of empty space, and
    /// returns the events.
    pub(crate) fn follow(&mut self, bar_width: f64, room: f64) -> Result<Value, String> {
        events_or_message(self.session.follow(bar_width, room))
    }

    /// Writes labels in the locale `fields` describe, as [`locale::locale`] reads them, and
    /// says whether it changed.
    pub(crate) fn set_locale(
        &mut self,
        fields: Vec<String>,
        pad_day_and_month: bool,
    ) -> Result<bool, String> {
        let locale = locale::locale(fields, pad_day_and_month)?;
        Ok(self.session.set_locale(locale))
    }

    /// Shows times in the zone [`locale::zone`] reads, and says whether it changed.
    pub(crate) fn set_zone(
        &mut self,
        initial_seconds: f64,
        times: &[f64],
        offsets: &[f64],
    ) -> Result<bool, String> {
        let zone = locale::zone(initial_seconds, times, offsets)?;
        Ok(self.session.set_zone(zone))
    }

    /// Draws with the theme files `texts`, bottom first, each called by the name at the same
    /// place in `names`, and returns the theme's warnings.
    pub(crate) fn set_theme(
        &mut self,
        names: &[String],
        texts: &[String],
    ) -> Result<Value, String> {
        if names.len() != texts.len() {
            return Err(format!(
                "a theme stack has a name for each layer, not {} for {}",
                counted(names.len(), "name"),
                counted(texts.len(), "layer")
            ));
        }
        let layers: Vec<ThemeText<'_>> = names
            .iter()
            .zip(texts)
            .map(|(name, text)| ThemeText { name, text })
            .collect();
        let warnings = self
            .session
            .set_theme(&layers)
            .map_err(|error| error.to_string())?;
        Ok(value::warnings(&warnings))
    }

    /// Draws in `mode`, `"light"` or `"dark"`, and returns the theme's warnings.
    pub(crate) fn set_mode(&mut self, mode: &str) -> Result<Value, String> {
        let mode = match mode {
            "light" => Mode::Light,
            "dark" => Mode::Dark,
            other => return Err(format!("a mode is `light` or `dark`, not `{other}`")),
        };
        Ok(value::warnings(&self.session.set_mode(mode)))
    }

    /// Sets every duration to 0 while `reduced`, and returns the theme's warnings.
    pub(crate) fn set_reduced_motion(&mut self, reduced: bool) -> Value {
        value::warnings(&self.session.set_reduced_motion(reduced))
    }

    /// Shows or hides each pane's top-left value legend.
    pub(crate) fn set_legend(&mut self, show: bool) {
        self.session.set_legend(show);
    }

    /// Acts on a pointer event, as [`input::pointer`] reads it, and returns
    /// `[redraw, events]`.
    pub(crate) fn pointer(
        &mut self,
        action: &str,
        button: i32,
        point: Point,
        modifiers: Modifiers,
    ) -> Result<Value, String> {
        Ok(self.input(&input::pointer(action, button, point, modifiers)?))
    }

    /// Acts on a finger's event, as [`input::touch`] reads it, and returns `[redraw, events]`.
    pub(crate) fn touch(
        &mut self,
        phase: &str,
        finger: u32,
        point: Point,
    ) -> Result<Value, String> {
        Ok(self.input(&input::touch(phase, finger, point)?))
    }

    /// Acts on a scroll, as [`input::wheel`] reads it, and returns `[redraw, events]`.
    pub(crate) fn wheel(
        &mut self,
        mode: u32,
        delta: (f64, f64),
        point: Point,
        modifiers: Modifiers,
    ) -> Result<Value, String> {
        Ok(self.input(&input::wheel(mode, delta, point, modifiers)?))
    }

    /// Acts on a key event, as [`input::key`] reads it, and returns `[redraw, events]`.
    pub(crate) fn key(
        &mut self,
        state: &str,
        key: &str,
        unmodified: &str,
        modifiers: Modifiers,
    ) -> Result<Value, String> {
        Ok(self.input(&input::key(state, key, unmodified, modifiers)?))
    }

    /// Forgets the text measurements kept from earlier frames, so the next [`draw`](Self::draw)
    /// measures labels on the canvas again.
    pub(crate) fn clear_measure_cache(&mut self) {
        self.session.clear_measure_cache();
    }

    /// Draws the chart onto `canvas` at `ratio` device pixels per CSS pixel, and returns the
    /// events drawing it caused.
    pub(crate) fn draw(&mut self, canvas: &mut impl Canvas2d, ratio: f64) -> Value {
        value::events(&self.session.paint(canvas, ratio))
    }

    /// Acts on `input`, and returns `[redraw, events]`.
    fn input(&mut self, input: &Input) -> Value {
        let reaction = self.session.input(input);
        Value::List(vec![
            Value::Bool(reaction.redraw),
            value::events(&reaction.events),
        ])
    }
}

/// The columns of `rows`, `count` of them, as slices.
fn split(rows: Packed<'_>, count: usize) -> Result<Vec<&[f64]>, String> {
    let wanted = rows.time.len() * count;
    if rows.values.len() != wanted {
        return Err(format!(
            "{} of {} need {wanted} values, not {}",
            counted(rows.time.len(), "row"),
            counted(count, "column"),
            rows.values.len()
        ));
    }
    if rows.time.is_empty() {
        return Ok(vec![&[]; count]);
    }
    Ok(rows.values.chunks(rows.time.len()).collect())
}

/// The node the page calls `number`.
fn node_id(number: f64) -> Result<NodeId, String> {
    let index = parse_id("node", number)?;
    usize::try_from(index)
        .map(NodeId::from_index)
        .map_err(|_too_large| format!("the chart has no node {index}"))
}

/// The id of a `what` the page calls `number`.
fn parse_id(what: &str, number: f64) -> Result<u64, String> {
    id_from_js(number)
        .ok_or_else(|| format!("`{}` isn't the id of a {what}", locale::js_number(number)))
}

#[cfg(test)]
mod tests;
