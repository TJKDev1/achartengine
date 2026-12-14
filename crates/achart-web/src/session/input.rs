//! The user's input to a session's chart, and the events it causes: crosshair, click, range and
//! older.

use achart_core::{ColumnValues, Dataset, Series, SeriesId, Timestamp};
use achart_draw::Point;
use achart_draw::input::{Button, Input, PointerAction};
use achart_view::Viewport;

use super::Session;
use crate::event::{Click, CrosshairAt, Event, Reaction, TimeRange};
use crate::feed;
use crate::time::to_millis;

impl Session {
    /// Acts on `input`, in CSS pixels relative to the canvas, and returns whether the chart
    /// should be drawn again and the events it caused: a range when the view moved, older when
    /// it reached a feed's first row, a crosshair when it moved to another row or left the plot,
    /// and a click when the primary button was pressed and released without the pointer moving.
    ///
    /// Dragging and one finger pan, the wheel and two fingers zoom, and Home shows every row
    /// again (`ChartView`). A crosshair's values come from what the series bound, so they are
    /// `None` until the chart has been drawn once.
    pub fn input(&mut self, input: &Input) -> Reaction {
        let before = self.chart.viewport;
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
        if self.chart.viewport != before {
            events.push(Event::Range(self.chart.viewport.map(time_range)));
            events.extend(self.older_events());
        }
        events.extend(self.crosshair_event());
        events.extend(click.and_then(|point| self.click_event(point)));
        Reaction { redraw, events }
    }

    /// Follows the primary button, and returns where it went down if this input releases it
    /// there.
    fn track_click(&mut self, input: &Input) -> Option<Point> {
        let Input::Pointer(event) = input else {
            return None;
        };
        match event.action {
            PointerAction::Pressed(Button::Primary) => {
                self.pressed = Some(event.point);
                None
            }
            PointerAction::Released(Button::Primary) => self.pressed.take(),
            PointerAction::Moved => {
                // A browser can report a move to where the button went down.
                if self.pressed != Some(event.point) {
                    self.pressed = None;
                }
                None
            }
            PointerAction::Left => {
                self.pressed = None;
                None
            }
            PointerAction::Pressed(_) | PointerAction::Released(_) => None,
        }
    }

    /// The click at `point`, if it is on the plot.
    fn click_event(&self, point: Point) -> Option<Event> {
        let chart = (self.chart_id, &self.chart);
        let reading = (&self.graph, &self.series);
        match self.view.point_at(reading, chart, self.area, point) {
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
        if time == self.crosshair {
            return None;
        }
        self.crosshair = time;
        let at = time.map(|time| CrosshairAt {
            time: to_millis(time),
            values: self.values_as_of(time),
        });
        Some(Event::Crosshair(at))
    }

    /// Each series on the chart, in the order the panes draw them, with the last value of its
    /// legend as of `time`.
    fn values_as_of(&self, time: Timestamp) -> Vec<(SeriesId, Option<f64>)> {
        self.graph
            .series_in_order()
            .filter(|(_, series)| {
                series
                    .placements
                    .iter()
                    .any(|placement| placement.chart == self.chart_id)
            })
            .map(|(id, series)| (id, self.legend_value(id, series, time)))
            .collect()
    }

    /// The last value series `id`'s legend shows, as of `time`.
    fn legend_value(&self, id: SeriesId, series: &Series, time: Timestamp) -> Option<f64> {
        let value = self.series.bound(id)?.legend.last()?;
        let dataset = self.graph.output(*series.inputs.get(value.input)?)?;
        value_as_of(dataset, &value.column, time)
    }

    /// An older event for each feed whose first row the view now reaches, once for each first
    /// row.
    fn older_events(&mut self) -> Vec<Event> {
        let Some(viewport) = self.chart.viewport else {
            return Vec::new();
        };
        let mut events = Vec::new();
        for (&node, feed) in &mut self.feeds {
            let Some(dataset) = self.graph.output(node.output(0)) else {
                continue;
            };
            let times = feed::times(dataset);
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
}

/// The range `viewport` shows, in milliseconds.
fn time_range(viewport: Viewport) -> TimeRange {
    TimeRange {
        from: to_millis(viewport.start()),
        to: to_millis(viewport.end()),
    }
}

/// `column` of `dataset` in its last row at or before `time`, or `None` if it has no such row,
/// the value is missing, or the column doesn't hold `f64`s.
fn value_as_of(dataset: &Dataset, column: &str, time: Timestamp) -> Option<f64> {
    let row = feed::times(dataset)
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
