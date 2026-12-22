//! The user's input to a session's chart, and the events it causes: crosshair, click, range and
//! older.

use achart_core::{ColumnValues, Dataset, Series, SeriesId, Timestamp};
use achart_draw::Point;
use achart_draw::input::{Button, Input, PointerAction, TouchEvent, TouchPhase};
use achart_view::{ChartRange, Viewport};

use super::Session;
use crate::event::{Click, CrosshairAt, Event, Reaction, ShownRange, TimeRange};
use crate::time::{key_times, to_millis};

/// How far, in CSS pixels, a press or a finger may move before it lifts and still be a click.
///
/// A hand holding a mouse still moves it a pixel or two, and a finger more. 4 pixels is the
/// chart's hit tolerance: a click that lands that far off a candle still reads that candle.
const CLICK_SLOP: f32 = 4.0;

/// A press that becomes a click if it lifts within [`CLICK_SLOP`] of where it started.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ClickStart {
    /// The primary button went down here.
    Button(Point),
    /// This finger, the only one on the chart, touched here.
    Finger(u64, Point),
}

impl Session {
    /// Acts on `input`, in CSS pixels relative to the canvas, and returns whether the chart
    /// should be drawn again and the events it caused: a range when the view moved, older when
    /// it reached a feed's first row, a crosshair when it moved to another row or left the plot,
    /// and a click when the primary button or a lone finger lifted within a few pixels of where
    /// it went down.
    ///
    /// Dragging, one finger, and Left and Right pan; the wheel, two fingers, and `+` (or `=`) and
    /// `-` zoom; and Home shows every row again (`ChartView`). A crosshair's values come from what
    /// the series bound, so they are `None` until the chart has been drawn once.
    pub fn input(&mut self, input: &Input) -> Reaction {
        let before = self.chart.range;
        let click = self.track_click(input);
        let mut events = Vec::new();
        let chart = (self.chart_id, &mut self.chart);
        let redraw = self
            .view
            .input_in(&self.graph, chart, input, self.area)
            .unwrap_or_else(|error| {
                events.push(Event::Error(error.to_string()));
                false
            });
        if self.chart.range != before {
            events.extend(self.range_event());
            events.extend(self.older_events());
        }
        events.extend(self.crosshair_event());
        events.extend(click.and_then(|point| self.click_event(point)));
        Reaction { redraw, events }
    }

    /// The range of times the view shows, or `None` if it shows every row.
    pub(super) fn shown_range(&self) -> Option<Viewport> {
        if self.chart.range == ChartRange::All {
            return None;
        }
        self.view
            .viewport(&self.graph, (self.chart_id, &self.chart), self.area)
    }

    /// The range event for what the view shows now, or `None` while a view that follows has no
    /// rows or no size to tell its times from. The next draw that can then sends it.
    pub(super) fn range_event(&mut self) -> Option<Event> {
        let latest = match self.chart.range {
            ChartRange::All | ChartRange::Fixed(_) => None,
            ChartRange::Latest(latest) => Some(latest),
        };
        let shown = self.shown_range();
        self.range_unsent = latest.is_some() && (shown.is_none() || self.area.x.max() <= 0.0);
        if self.range_unsent {
            return None;
        }
        let range = shown.map(|shown| ShownRange {
            times: time_range(shown),
            latest,
        });
        Some(Event::Range(range))
    }

    /// Adds what only a draw can tell: the range event that couldn't be sent before, and the older
    /// events of a view that a resize or a new series changed.
    pub(super) fn collect_view_events(&mut self, events: &mut Vec<Event>) {
        if self.range_unsent {
            events.extend(self.range_event());
        }
        events.extend(self.older_events());
    }

    /// An older event for each feed whose first row the view now reaches, once for each first
    /// row.
    pub(super) fn older_events(&mut self) -> Vec<Event> {
        let Some(viewport) = self.shown_range() else {
            return Vec::new();
        };
        let mut events = Vec::new();
        for &mut (node, ref mut feed) in &mut self.feeds {
            let Some(dataset) = self.graph.output(node.output(0)) else {
                continue;
            };
            let times = key_times(dataset);
            let wanted = viewport.older_rows_wanted(times, feed.older_asked);
            if let (Some(_), Some(&first)) = (wanted, times.first()) {
                feed.older_asked = Some(first);
                events.push(Event::Older {
                    feed: node,
                    before: to_millis(first),
                });
            }
        }
        events
    }

    /// Follows the primary button and the fingers, and returns where a click started if this
    /// input ends one.
    fn track_click(&mut self, input: &Input) -> Option<Point> {
        match input {
            Input::Pointer(event) => match event.action {
                PointerAction::Pressed(Button::Primary) => {
                    self.click_start = Some(ClickStart::Button(event.point));
                    None
                }
                PointerAction::Released(Button::Primary) => match self.click_start.take() {
                    Some(ClickStart::Button(start)) => Some(start),
                    Some(ClickStart::Finger(..)) | None => None,
                },
                PointerAction::Moved => {
                    if let Some(ClickStart::Button(start)) = self.click_start {
                        self.keep_click_near(start, event.point);
                    }
                    None
                }
                PointerAction::Left => {
                    self.click_start = None;
                    None
                }
                PointerAction::Pressed(_) | PointerAction::Released(_) => None,
            },
            Input::Touch(event) => self.track_tap(event),
            Input::Wheel(_) | Input::Key(_) => None,
        }
    }

    /// Follows a finger, and returns where a tap started if this touch ends one. A tap is one
    /// finger on the chart, lifted near where it touched; a second finger makes a pinch.
    fn track_tap(&mut self, event: &TouchEvent) -> Option<Point> {
        let tapping = match self.click_start {
            Some(ClickStart::Finger(finger, start)) if finger == event.finger => Some(start),
            Some(ClickStart::Finger(..) | ClickStart::Button(_)) | None => None,
        };
        match event.phase {
            TouchPhase::Started => {
                // The view hasn't seen this touch yet, so a finger already down shows here.
                self.click_start = (!self.view.touched() && tapping.is_none())
                    .then_some(ClickStart::Finger(event.finger, event.point));
                None
            }
            TouchPhase::Moved => {
                if let Some(start) = tapping {
                    self.keep_click_near(start, event.point);
                }
                None
            }
            TouchPhase::Ended => {
                if tapping.is_some() {
                    self.click_start = None;
                }
                tapping
            }
            TouchPhase::Cancelled => {
                self.click_start = None;
                None
            }
        }
    }

    /// Forgets the click that started at `start` if the press has moved to `now`, more than
    /// [`CLICK_SLOP`] away.
    fn keep_click_near(&mut self, start: Point, now: Point) {
        let (dx, dy) = (now.x - start.x, now.y - start.y);
        // `<=` is false for NaN, so a point that isn't a number ends the click.
        let near = dx * dx + dy * dy <= CLICK_SLOP * CLICK_SLOP;
        if !near {
            self.click_start = None;
        }
    }

    /// The click at `point`, if it is on the plot.
    fn click_event(&self, point: Point) -> Option<Event> {
        let chart = (self.chart_id, &self.chart);
        match self
            .view
            .point_at((&self.graph, &self.series), chart, self.area, point)
        {
            Ok(found) => found.map(|found| {
                Event::Click(Click {
                    time: to_millis(found.time),
                    value: found.value,
                    pane: found.pane,
                })
            }),
            Err(error) => Some(Event::Error(error.to_string())),
        }
    }

    /// The crosshair, if it moved to another row or left the plot since it was last reported.
    fn crosshair_event(&mut self) -> Option<Event> {
        let chart = (self.chart_id, &self.chart);
        let time = match self.view.crosshair_time(&self.graph, chart, self.area) {
            Ok(time) => time,
            Err(error) => return Some(Event::Error(error.to_string())),
        };
        if time == self.reported_crosshair {
            return None;
        }
        self.reported_crosshair = time;
        let at = time.map(|time| CrosshairAt {
            time: to_millis(time),
            values: self.values_as_of(time),
        });
        Some(Event::Crosshair(at))
    }

    /// Each series on the chart, in the order the panes draw them, with its main value as
    /// of `time`.
    fn values_as_of(&self, time: Timestamp) -> Vec<(SeriesId, Option<f64>)> {
        let mut values = Vec::new();
        for (id, series) in self.graph.series_in_order() {
            if series
                .placements
                .iter()
                .any(|placement| placement.chart == self.chart_id)
            {
                values.push((id, self.main_value(id, series, time)));
            }
        }
        values
    }

    /// Series `id`'s main value (`achart_series::Bound::main_value`) as of `time`.
    fn main_value(&self, id: SeriesId, series: &Series, time: Timestamp) -> Option<f64> {
        let value = self.series.bound(id)?.main_value()?;
        let dataset = self.graph.output(*series.inputs.get(value.input)?)?;
        value_as_of(dataset, &value.column, time)
    }
}

/// The range `viewport` shows, in milliseconds.
pub(super) fn time_range(viewport: Viewport) -> TimeRange {
    TimeRange {
        from: to_millis(viewport.start()),
        to: to_millis(viewport.end()),
    }
}

/// `column` of `dataset` in its last row at or before `time`, or `None` if it has no such row,
/// the value is missing, or the column doesn't hold `f64`s.
fn value_as_of(dataset: &Dataset, column: &str, time: Timestamp) -> Option<f64> {
    let row = key_times(dataset)
        .partition_point(|&row_time| row_time <= time)
        .checked_sub(1)?;
    let column = dataset.column(column)?;
    if !column.is_valid(row) {
        return None;
    }
    match &column.values {
        ColumnValues::F64(values) => values.get(row).copied(),
        ColumnValues::I64(_)
        | ColumnValues::Timestamp(_)
        | ColumnValues::Str(_)
        | ColumnValues::Bool(_) => None,
    }
}
