//! The last value of each series: a line across the pane at the main series' value, and a tag
//! on the value axis for every series (#827).

use achart_core::{Dataset, Series, SeriesId};
use achart_draw::text::Metrics;
use achart_draw::theme::{ColorToken, LengthToken, Theme};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke};
use achart_series::LegendValue;
use achart_view::{AxisId, AxisSide, Pane, Span, YScale};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;

use super::{
    ChartView, LabelMeasure, Plot, Reading, chart_text, label_drop, last_row, point, scale_of,
    value_label_x,
};

/// The height of a line of text in a tag, and of an axis label, when labels aren't measured.
const LINE_HEIGHT: f64 = 14.0;
/// Pixels between a tag's edge and its text, above and below.
const TAG_PADDING: f64 = 2.0;
/// How many pixels outside its axis a value may lie and still count as shown. An axis fitted to
/// a value puts it on the axis's edge, where rounding can push it just outside; half a pixel
/// is far more than that error and too little to see.
const EDGE_ROUNDING: f64 = 0.5;

/// Which marks of its series' last values a chart draws. Both by default.
///
/// The main series is the one the corner readout shows: the first of the top pane with a value in
/// its legend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastValues {
    /// The line across the pane at the main series' last value.
    pub line: bool,
    /// The tag on the value axis with each series' last value.
    pub tags: bool,
}

impl Default for LastValues {
    fn default() -> Self {
        Self {
            line: true,
            tags: true,
        }
    }
}

/// The marks of the last values in one pane.
pub(super) struct PaneMarks {
    /// On the first axis of the pane the main series is on.
    pub(super) price_line: Option<LastPriceLine>,
    /// The main series' first, then in the order the series are drawn.
    pub(super) tags: Vec<ValueTag>,
}

/// The line at the main series' last value.
pub(super) struct LastPriceLine {
    pub(super) series: SeriesId,
    y: f64,
    color: Paint,
}

impl LastPriceLine {
    pub(super) fn command(&self, plot: &Plot) -> Command {
        Command::Segments {
            stroke: Stroke {
                color: self.color,
                width: Length::Token(LengthToken::ThinLineWidth),
                dash: Dash::DOTTED,
            },
            segments: vec![[point(plot.x.min(), self.y), point(plot.x.max(), self.y)]],
        }
    }
}

/// A tag before it has a place on its axis.
pub(super) struct ValueTag {
    pub(super) series: SeriesId,
    pub(super) side: AxisSide,
    pub(super) fill: Paint,
    /// Whether it is the main series' tag, which the others move away from. It moves only when
    /// they would leave the pane otherwise.
    pub(super) is_main: bool,
    /// The pixel of the value, which the middle of the first line sits on.
    pub(super) y: f64,
    /// The value, then the time left in the bar if the app gave one.
    pub(super) lines: Vec<TagLine>,
}

pub(super) struct TagLine {
    pub(super) content: String,
    pub(super) metrics: Option<Metrics>,
}

impl TagLine {
    fn new(content: String, labels: Option<LabelMeasure<'_>>) -> Self {
        let metrics = labels.map(|measure| measure.measure(&content));
        Self { content, metrics }
    }

    fn height(&self) -> f64 {
        line_height(self.metrics.as_ref())
    }
}

impl ValueTag {
    fn height(&self) -> f64 {
        self.lines.iter().map(TagLine::height).sum::<f64>() + 2.0 * TAG_PADDING
    }

    /// The top that puts the middle of the first line on the value.
    fn wanted_top(&self) -> f64 {
        let first = self.lines.first().map_or(LINE_HEIGHT, TagLine::height);
        self.y - first / 2.0 - TAG_PADDING
    }
}

/// The widths in pixels of the value labels' columns left and right of the plot.
pub(super) struct AxisColumns {
    pub(super) left: f64,
    pub(super) right: f64,
}

/// A tag and the pixels it fills down its axis.
pub(super) struct PlacedTag {
    pub(super) tag: ValueTag,
    pub(super) top: f64,
    height: f64,
}

impl PlacedTag {
    /// Whether the tag lies over an axis label on `side` centred on pixel `y`.
    pub(super) fn covers(&self, side: AxisSide, y: f64, metrics: Option<&Metrics>) -> bool {
        let half = line_height(metrics) / 2.0;
        self.tag.side == side && y + half > self.top && y - half < self.top + self.height
    }

    /// The filled tag beside the plot, with its text in a colour that reads on the fill.
    pub(super) fn commands(
        self,
        plot: &Plot,
        columns: &AxisColumns,
        theme: Option<&Theme>,
    ) -> Vec<Command> {
        let Self { tag, top, height } = self;
        let (x, width) = match tag.side {
            AxisSide::Left => (plot.x.min() - columns.left, columns.left),
            AxisSide::Right | AxisSide::Hidden => (plot.x.max(), columns.right),
        };
        // Without a theme there is no colour to measure, and the background is what the fill
        // was picked to stand out from.
        let ink = theme.map_or(Paint::Token(ColorToken::Background), |theme| {
            theme.ink_on(tag.fill, Theme::BACKGROUND_STEP)
        });
        let corner = point(x, top);
        let far = point(x + width, top + height);
        let mut commands = vec![Command::FillRects {
            color: tag.fill,
            rects: vec![Rect {
                x: corner.x,
                y: corner.y,
                width: far.x - corner.x,
                height: far.y - corner.y,
            }],
        }];
        let mut line_top = top + TAG_PADDING;
        for line in tag.lines {
            let metrics = line.metrics.as_ref();
            let line_bottom = line_top + line.height();
            let middle = point(x, f64::midpoint(line_top, line_bottom)).y;
            let text_x = value_label_x(tag.side, plot.x, columns.left, metrics);
            let origin = Point::new(text_x, middle + label_drop(metrics));
            commands.push(chart_text(origin, line.content, ink));
            line_top = line_bottom;
        }
        commands
    }
}

impl ChartView {
    /// Which marks of the series' last values the chart draws. Both by default.
    #[must_use]
    pub const fn last_values(&self) -> LastValues {
        self.last_values
    }

    /// Sets which marks of the series' last values the chart draws, and says whether that
    /// changed. The change alone makes no series draw again.
    pub fn set_last_values(&mut self, marks: LastValues) -> bool {
        let changed = self.last_values != marks;
        self.last_values = marks;
        changed
    }

    /// Sets the time until the forming bar closes, which the main series' tag shows under its
    /// value. `None` removes it. Returns whether the tag's text changed.
    ///
    /// The view has no clock, so the app calls it as time passes, such as before each frame,
    /// and draws again when it returns true, which is at most once a second. Part of a second
    /// counts as a whole one, so the tag reads `00:00` only once the bar closed. A day or more
    /// is written as `2d 4h`, an hour or more as `1:04:12`, and less as `04:12`.
    pub fn set_bar_time_left(&mut self, left: Option<Duration>) -> bool {
        let text = left.map(time_left_text);
        let changed = self.bar_time_left != text;
        self.bar_time_left = text;
        changed
    }

    /// The marks of the last values of the series in `pane`, with `main` as the main series. A
    /// series whose last value is missing, or outside what its axis shows, has none.
    pub(super) fn pane_marks(
        &self,
        (reading, main): (Reading<'_>, Option<SeriesId>),
        pane: &Pane,
        scales: &[(AxisId, YScale)],
        labels: Option<LabelMeasure<'_>>,
    ) -> PaneMarks {
        let mut marks = PaneMarks {
            price_line: None,
            tags: Vec::new(),
        };
        let shown = self.last_values;
        if !shown.line && !shown.tags {
            return marks;
        }
        let mut main_tags = 0;
        for (id, on, placed) in reading.graph.series_in_pane(reading.chart, pane.id) {
            let Some(last) =
                scale_of(scales, on).and_then(|scale| LastPoint::of(reading, (id, placed), scale))
            else {
                continue;
            };
            let is_main = main == Some(id);
            let color = if is_main {
                last.price_paint()
            } else {
                last.legend.paint
            };
            if is_main && shown.line {
                marks.price_line.get_or_insert(LastPriceLine {
                    series: id,
                    y: last.y,
                    color,
                });
            }
            if !shown.tags {
                continue;
            }
            let Some(mut tag) = self.value_tag(&last, (id, on), (pane, color), labels) else {
                continue;
            };
            if is_main {
                tag.is_main = true;
                // On a pane's second axis the value alone is enough.
                if main_tags == 0
                    && let Some(left) = &self.bar_time_left
                {
                    tag.lines.push(TagLine::new(left.clone(), labels));
                }
                marks.tags.insert(main_tags, tag);
                main_tags += 1;
            } else {
                marks.tags.push(tag);
            }
        }
        marks
    }

    /// The tag of series `id` with the value of `last` on its axis `on` of `pane`, filled with
    /// `fill`, or `None` if the axis is hidden.
    fn value_tag(
        &self,
        last: &LastPoint<'_>,
        (id, on): (SeriesId, AxisId),
        (pane, fill): (&Pane, Paint),
        labels: Option<LabelMeasure<'_>>,
    ) -> Option<ValueTag> {
        let side = pane.axes.iter().find(|axis| axis.id == on)?.side;
        if side == AxisSide::Hidden {
            return None;
        }
        let decimals = self.axis_decimals(pane.id, on);
        let text = self.value_text(last.dataset, &last.legend.column, (None, decimals));
        Some(ValueTag {
            series: id,
            side,
            fill,
            is_main: false,
            y: last.y,
            lines: vec![TagLine::new(text, labels)],
        })
    }
}

/// The last value of a series and where its axis puts it.
struct LastPoint<'a> {
    dataset: &'a Dataset,
    legend: &'a LegendValue,
    value: f64,
    y: f64,
}

impl<'a> LastPoint<'a> {
    /// The last row's [`main_value`](achart_series::Bound::main_value) of series `id`, which the
    /// corner readout shows too, or `None` if the series isn't bound, or the value is missing or
    /// outside what its axis shows.
    fn of(reading: Reading<'a>, (id, placed): (SeriesId, &Series), scale: YScale) -> Option<Self> {
        let legend = reading.series.bound(id)?.main_value()?;
        let port = *placed.inputs.get(legend.input)?;
        let dataset = reading.graph.output(port)?;
        let value = last_value(dataset, &legend.column)?;
        let y = scale.pixel_of(value);
        let pixels = scale.pixels();
        // A value a log axis can't show is at NaN, which no range contains.
        (pixels.min() - EDGE_ROUNDING..=pixels.max() + EDGE_ROUNDING)
            .contains(&y)
            .then_some(Self {
                dataset,
                legend,
                value,
                y,
            })
    }

    /// The last price's colour, by the direction of the last bar: up when it closed at or above
    /// its open, as candles are coloured. A value that isn't a close, or a row without an open,
    /// has no direction.
    fn price_paint(&self) -> Paint {
        let open = (self.legend.column == "close")
            .then(|| last_value(self.dataset, "open"))
            .flatten();
        let token = match open {
            Some(open) if self.value >= open => ColorToken::LastPriceUp,
            Some(_) => ColorToken::LastPriceDown,
            None => ColorToken::LastPrice,
        };
        Paint::Token(token)
    }
}

/// `column` in the last row of `dataset`, or `None` if it is missing there.
fn last_value(dataset: &Dataset, column: &str) -> Option<f64> {
    last_row(dataset)
        .values(dataset, &[column])
        .first()
        .copied()
        .flatten()
}

/// Places the tags of one pane on their axes within its pixels `span`, moving those that would
/// overlap apart. `tags` starts with the main series' tag. If they don't all fit, that one is
/// kept first, without the time left if need be, then each other tag that still fits, in order.
pub(super) fn place_tags(tags: Vec<ValueTag>, span: Span) -> Vec<PlacedTag> {
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let room = span.max() - span.min();
    for tag in tags {
        let side = if tag.side == AxisSide::Left {
            &mut left
        } else {
            &mut right
        };
        insert_if_fits(side, tag, room);
    }
    separate(&mut left, span);
    separate(&mut right, span);
    left.extend(right);
    left
}

/// Adds `tag` to `placed`, in the order of their tops, if `room` pixels hold them all.
/// The time left in the bar gives way first.
fn insert_if_fits(placed: &mut Vec<PlacedTag>, mut tag: ValueTag, room: f64) {
    if tag.height() > room {
        tag.lines.truncate(1);
    }
    let height = tag.height();
    let used: f64 = placed.iter().map(|placed| placed.height).sum();
    if used + height > room {
        return;
    }
    let top = tag.wanted_top();
    let at = placed.partition_point(|placed| placed.top <= top);
    placed.insert(at, PlacedTag { tag, top, height });
}

/// Moves tags on one side, in the order of their tops, until none overlap and all are inside
/// `span`. They move up or down away from the main series' tag. Without one, they move down
/// from the topmost.
fn separate(placed: &mut [PlacedTag], span: Span) {
    if let Some(main) = placed.iter().position(|placed| placed.tag.is_main) {
        let (above, rest) = placed.split_at_mut(main);
        if let Some((main, below)) = rest.split_first_mut() {
            push_up(above, main.top);
            push_down(below, main.top + main.height);
        }
    }
    push_down(placed, span.min());
    push_up(placed, span.max());
}

/// Moves each tag down as far as it takes to start under `edge` and under the tag above it.
fn push_down(placed: &mut [PlacedTag], mut edge: f64) {
    for placed in placed {
        placed.top = placed.top.max(edge);
        edge = placed.top + placed.height;
    }
}

/// Moves each tag up as far as it takes to end above `edge` and above the tag below it.
fn push_up(placed: &mut [PlacedTag], mut edge: f64) {
    for placed in placed.iter_mut().rev() {
        placed.top = placed.top.min(edge - placed.height);
        edge = placed.top;
    }
}

/// The height of a line of text, measured or [`LINE_HEIGHT`].
fn line_height(metrics: Option<&Metrics>) -> f64 {
    metrics
        .map(|metrics| f64::from(metrics.height()))
        .filter(|height| height.is_finite() && *height > 0.0)
        .unwrap_or(LINE_HEIGHT)
}

/// `left` as [`ChartView::set_bar_time_left`] writes it.
fn time_left_text(left: Duration) -> String {
    let seconds = left
        .as_secs()
        .saturating_add(u64::from(left.subsec_nanos() > 0));
    let (minutes, hours, days) = (seconds / 60, seconds / 3600, seconds / 86_400);
    if days > 0 {
        format!("{days}d {}h", hours % 24)
    } else if hours > 0 {
        format!("{hours}:{:02}:{:02}", minutes % 60, seconds % 60)
    } else {
        format!("{minutes:02}:{:02}", seconds % 60)
    }
}
