//! The crosshair: its lines, and a tag on each axis with the value and the time under it (#1036).

use achart_core::{Precision, Timestamp, Unit};
use achart_draw::text::Metrics;
use achart_draw::theme::{ColorToken, DashToken, LengthToken, Theme};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke, shadow};
use achart_view::{AxisSide, Chart, ClockPrecision, Crosshair, NumberFormat, TimeParts};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::last_values::{AxisColumns, TAG_PADDING, line_height};
use super::{
    AxisTicks, ChartView, GraphChart, LABEL_GAP, LabelMeasure, Plot, PreparedPane, Reading,
    chart_text, label_drop, main_times, point, round_up_step, time_label_drop, value_label_x,
};

pub(super) const CROSSHAIR_STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Crosshair),
    width: Length::Token(LengthToken::ThinLineWidth),
    dash: Dash::Token(DashToken::Crosshair),
};
/// How far a value's tag stays from the plot and from the end of its axis's column.
const VALUE_TAG_INSET: f64 = 2.0;
/// The space around the time in its tag, above and below it.
const TIME_TAG_PADDING: f32 = 3.0;
/// Bars this far apart are days, whose tag needs no time of day. A day can be an hour short.
const DAY_BARS: i64 = 23 * 60 * MINUTE;
const MINUTE: i64 = 60 * SECOND;
const SECOND: i64 = 1_000_000_000;

/// The crosshair as drawn.
#[derive(Default)]
pub(super) struct CrosshairMarks {
    /// The lines, then each tag's fill and text.
    pub(super) commands: Vec<Command>,
    /// Where the tags are.
    tags: Vec<Rect>,
}

impl CrosshairMarks {
    /// Whether a tag lies over any of `label`, an axis label's box. Such a label isn't drawn, since
    /// part of it would show beside the tag.
    pub(super) fn cover(&self, label: Rect) -> bool {
        self.tags.iter().any(|&tag| overlap(tag, label))
    }

    /// Adds a tag: a fill from `corner` as wide and high as `size`, with corners of `radius.small`,
    /// and its text.
    fn add_tag(
        &mut self,
        theme: &Theme,
        (corner, size): (Point, Point),
        (origin, text): (Point, String),
    ) {
        let rect = Rect {
            x: corner.x,
            y: corner.y,
            width: size.x,
            height: size.y,
        };
        let middle = Point::new(corner.x + size.x / 2.0, corner.y + size.y / 2.0);
        let edge = shadow::rounded_outline(rect, theme.length(LengthToken::SmallRadius));
        self.commands.push(Command::FillTriangles {
            color: Paint::Token(ColorToken::Accent),
            triangles: shadow::fan(middle, &edge),
        });
        let ink = Paint::Token(ColorToken::OnAccent);
        self.commands.push(chart_text(origin, text, ink));
        self.tags.push(rect);
    }
}

impl ChartView {
    /// The lines of `crosshair` and, on a measured draw, its tags: the value under the pointer on
    /// each side with an axis of the pane it is in, and the time of the row under the plot.
    ///
    /// A chart that follows another's crosshair has no pointer, so it has the line down the plot
    /// and the time alone.
    pub(super) fn crosshair_marks(
        &self,
        (reading, chart): (Reading<'_>, &Chart),
        crosshair: Crosshair,
        (plot, columns, panes): (&Plot, &AxisColumns, &[PreparedPane<'_>]),
        labels: Option<LabelMeasure<'_>>,
    ) -> CrosshairMarks {
        let mut marks = CrosshairMarks {
            commands: vec![crosshair_lines(plot, crosshair.time, self.pointer)],
            tags: Vec::new(),
        };
        let Some(labels) = labels else {
            return marks;
        };
        if let Some(pointer) = self.pointer {
            let y = f64::from(pointer.y);
            let under = |pane: &&PreparedPane<'_>| (pane.span.min()..=pane.span.max()).contains(&y);
            if let Some(pane) = panes.iter().find(under) {
                self.value_tags((reading, pane), (y, plot, columns), labels, &mut marks);
            }
        }
        let graph_chart = GraphChart {
            graph: reading.graph,
            chart: reading.chart,
        };
        let snapped = self.snapped(graph_chart, chart);
        let times = snapped.and_then(|(_, series)| main_times(reading.graph, series));
        let parts = time_parts(times.unwrap_or_default(), crosshair.row);
        let text = self
            .locale
            .unambiguous_time(crosshair.time, &self.zone, parts);
        time_tag((crosshair.time, text), plot, labels, &mut marks);
        marks
    }

    /// Adds the tag of the value at pixel `y` on the first axis of each side of `pane` to `marks`.
    fn value_tags(
        &self,
        (reading, pane): (Reading<'_>, &PreparedPane<'_>),
        (y, plot, columns): (f64, &Plot, &AxisColumns),
        labels: LabelMeasure<'_>,
        marks: &mut CrosshairMarks,
    ) {
        for (side, x, width) in [
            (AxisSide::Left, plot.x.min() - columns.left, columns.left),
            (AxisSide::Right, plot.x.max(), columns.right),
        ] {
            let Some(axis) = pane.axis_ticks.iter().find(|axis| axis.side == side) else {
                continue;
            };
            let format = Self::axis_format(reading, pane.pane.id, axis.axis);
            let value = axis.scale.value_at(y);
            let room = width - f64::from(LABEL_GAP) - VALUE_TAG_INSET - VALUE_TAG_INSET;
            let Some((text, metrics)) = self.axis_value(value, (axis, format), room, labels) else {
                continue;
            };
            let height = TAG_PADDING + line_height(Some(&metrics)) + TAG_PADDING;
            let corner = point(x + VALUE_TAG_INSET, round_up_step(y - height / 2.0, 1.0));
            let size = point(width - VALUE_TAG_INSET - VALUE_TAG_INSET, height);
            let origin = Point::new(
                value_label_x(side, plot.x, columns.left, Some(&metrics)),
                point(x, y).y + label_drop(Some(&metrics)),
            );
            marks.add_tag(labels.theme, (corner, size), (origin, text));
        }
    }

    /// `value` written for a tag on `axis`, whose values have `format`, or `None` if it takes more
    /// than `room` pixels.
    ///
    /// A unit such as BTC is left out, as in the axis's labels. A format without decimals of its
    /// own gets one more than those labels have, which is about what a pixel can tell, or as many
    /// as they have where that doesn't fit.
    fn axis_value(
        &self,
        value: f64,
        (axis, mut format): (&AxisTicks, NumberFormat),
        room: f64,
        labels: LabelMeasure<'_>,
    ) -> Option<(String, Metrics)> {
        if matches!(format.unit, Unit::Label(_)) {
            format.unit = Unit::None;
        }
        format.min_decimals = axis.decimals;
        // Labels such as `1e-12` say nothing of decimals.
        let has_decimals = !axis.ticks.iter().any(|(tick, _)| tick.label.contains('e'));
        let is_auto = has_decimals && format.precision == Precision::Auto;
        [1, 0].into_iter().find_map(|more| {
            if is_auto {
                format.precision = Precision::Decimals(axis.decimals.saturating_add(more));
            }
            let text = self.locale.number(Some(value), &format);
            let metrics = labels.measure(&text);
            (f64::from(metrics.advance) <= room).then_some((text, metrics))
        })
    }
}

/// Whether `a` and `b` share any area.
pub(super) fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// How much of the time to show for the row at `row` of `times`: the date alone for bars of a day
/// or more, and the time of day as finely as shorter ones need it.
fn time_parts(times: &[Timestamp], row: Option<usize>) -> TimeParts {
    let at = |row: Option<usize>| Some(times.get(row?)?.0);
    let gap = |from: Option<i64>, to: Option<i64>| Some(to?.saturating_sub(from?));
    let here = at(row);
    let before = gap(at(row.and_then(|row| row.checked_sub(1))), here);
    let after = gap(here, at(row.map(|row| row.saturating_add(1))));
    // The bars beside it may be further apart than the rest, as over a weekend, so the nearer one
    // counts. A bar on its own could be of any length.
    let apart = match (before, after) {
        (Some(before), Some(after)) => before.min(after),
        (before, after) => before.or(after).unwrap_or(MINUTE),
    };
    match apart {
        DAY_BARS.. => TimeParts::Date,
        MINUTE.. => TimeParts::DateAndClock(ClockPrecision::Minute),
        SECOND.. => TimeParts::DateAndClock(ClockPrecision::Second),
        _ => TimeParts::DateAndClock(ClockPrecision::Millisecond),
    }
}

/// Adds the tag of `time`, written as `text`, to `marks`: under the plot, centred on the time but
/// inside the plot's width, with its text on the line of the time labels.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn time_tag(
    (time, text): (Timestamp, String),
    plot: &Plot,
    labels: LabelMeasure<'_>,
    marks: &mut CrosshairMarks,
) {
    let metrics = labels.measure(&text);
    let pad = f64::from(labels.theme.length(LengthToken::MediumSpace));
    let width = f64::from(metrics.advance) + 2.0 * pad;
    let left = plot.scale.pixel_of(time) - width / 2.0;
    let left = left.min(plot.x.max() - width).max(plot.x.min());
    let bottom = plot.y.max() as f32;
    let corner = Point::new(point(left, 0.0).x, bottom + LABEL_GAP - TIME_TAG_PADDING);
    let size = Point::new(
        point(width, 0.0).x,
        line_height(Some(&metrics)) as f32 + 2.0 * TIME_TAG_PADDING,
    );
    let origin = Point::new(point(left + pad, 0.0).x, bottom + time_label_drop(&metrics));
    marks.add_tag(labels.theme, (corner, size), (origin, text));
}

/// The crosshair's line down the plot at `time`, and the one across it at the pointer.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn crosshair_lines(plot: &Plot, time: Timestamp, pointer: Option<Point>) -> Command {
    let (left, right) = (plot.x.min() as f32, plot.x.max() as f32);
    let (top, bottom) = (plot.y.min() as f32, plot.y.max() as f32);
    let at = plot.scale.pixel_of(time) as f32;
    let mut segments = vec![[Point::new(at, top), Point::new(at, bottom)]];
    if let Some(pointer) = pointer {
        segments.push([Point::new(left, pointer.y), Point::new(right, pointer.y)]);
    }
    Command::Segments {
        stroke: CROSSHAIR_STROKE,
        segments,
    }
}
