//! The last value of each series: a line across the pane at the main series' value, and a tag
//! on the value axis for every series (#827).

use achart_core::{Dataset, Series, SeriesId};
use achart_draw::text::Metrics;
use achart_draw::theme::{ColorToken, LengthToken, Theme};
use achart_draw::{Command, Dash, DashPattern, Length, Paint, Point, Rect, Stroke};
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
/// The line widths the last-price line draws and skips.
const PRICE_LINE_DASH: [f32; 2] = [2.0, 3.0];
/// Pixels between a tag's edge and its text, above and below.
pub(super) const TAG_PADDING: f64 = 2.0;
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
    /// The line across the pane at the main series' last value, starting right of the legend where
    /// it would cross it.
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
    /// Those that fit, from the topmost down.
    pub(super) tags: Vec<ValueTag>,
}

/// The line at the main series' last value.
pub(super) struct LastPriceLine {
    pub(super) series: SeriesId,
    pub(super) y: f64,
    color: Paint,
}

impl LastPriceLine {
    /// The line across `plot`, or from the pixel `after_legend` if it would run through the legend.
    /// `None` if the legend leaves it no room.
    pub(super) fn command(&self, plot: &Plot, after_legend: Option<f64>) -> Option<Command> {
        let start = plot.x.min().max(after_legend.unwrap_or(f64::MIN));
        (start < plot.x.max()).then(|| Command::Segments {
            stroke: Stroke {
                color: self.color,
                width: Length::Token(LengthToken::ThinLineWidth),
                // `DOTTED` would draw a round dot every 2 pixels, about a thousand across a wide
                // chart, which more than doubles the cost of a crosshair move.
                dash: DashPattern::new(&PRICE_LINE_DASH).map_or(Dash::SOLID, Dash::Pattern),
            },
            segments: vec![[point(start, self.y), point(plot.x.max(), self.y)]],
        })
    }
}

/// A tag on a value axis.
pub(super) struct ValueTag {
    pub(super) series: SeriesId,
    pub(super) side: AxisSide,
    pub(super) fill: Paint,
    /// Whether it is the main series' tag, which the others move away from. It moves only when
    /// they would leave the pane otherwise.
    pub(super) is_main: bool,
    pub(super) value: TagLine,
    /// The time left in the bar, under the value.
    pub(super) time_left: Option<TagLine>,
    /// The pixel its upper edge is on.
    pub(super) top: f64,
}

/// A line of a tag's text.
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

/// The widths in pixels of the value labels' columns left and right of the plot.
pub(super) struct AxisColumns {
    pub(super) left: f64,
    pub(super) right: f64,
}

impl ValueTag {
    pub(super) fn height(&self) -> f64 {
        let time_left = self.time_left.as_ref().map_or(0.0, TagLine::height);
        TAG_PADDING + self.value.height() + time_left + TAG_PADDING
    }

    /// Whether the tag lies over an axis label on `side` centred on pixel `y`.
    pub(super) fn covers(&self, side: AxisSide, y: f64, metrics: Option<&Metrics>) -> bool {
        let half = line_height(metrics) / 2.0;
        self.side == side && y + half > self.top && y - half < self.top + self.height()
    }

    /// Adds the filled tag beside the plot to `commands`, with its text in a colour that reads
    /// on the fill.
    pub(super) fn draw(
        self,
        plot: &Plot,
        columns: &AxisColumns,
        theme: Option<&Theme>,
        commands: &mut Vec<Command>,
    ) {
        let (x, width) = match self.side {
            AxisSide::Left => (plot.x.min() - columns.left, columns.left),
            AxisSide::Right | AxisSide::Hidden => (plot.x.max(), columns.right),
        };
        let corner = point(x, self.top);
        let far = point(x + width, self.top + self.height());
        commands.push(Command::FillRects {
            color: self.fill,
            rects: vec![Rect {
                x: corner.x,
                y: corner.y,
                width: far.x - corner.x,
                height: far.y - corner.y,
            }],
        });
        // Without a theme there is no colour to measure, and the background is what the fill
        // was picked to stand out from.
        let ink = theme.map_or(Paint::Token(ColorToken::Background), |theme| {
            theme.ink_on(self.fill, Theme::BACKGROUND_STEP)
        });
        let mut line_top = self.top + TAG_PADDING;
        let mut next = Some(self.value);
        let mut time_left = self.time_left;
        while let Some(line) = next {
            let metrics = line.metrics.as_ref();
            let line_bottom = line_top + line.height();
            let middle = point(x, f64::midpoint(line_top, line_bottom)).y;
            let text_x = value_label_x(self.side, plot.x, columns.left, metrics);
            let origin = Point::new(text_x, middle + label_drop(metrics));
            commands.push(chart_text(origin, line.content, ink));
            line_top = line_bottom;
            next = time_left.take();
        }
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

    /// The marks of the last values of the series in `pane`, whose pixels are `span`, with `main`
    /// as the main series. A series whose last value is missing, or outside what its axis shows,
    /// has none.
    ///
    /// Tags that would overlap move apart. If they don't all fit, each that still does is kept,
    /// in the order the series are drawn. The main series' comes first, since the series before
    /// it have no value, and gives up its time left if that doesn't fit.
    pub(super) fn pane_marks(
        &self,
        (reading, main): (Reading<'_>, Option<SeriesId>),
        (pane, span): (&Pane, Span),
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
        // On the main series' second axis the value alone is enough.
        let mut time_left = self.bar_time_left.as_ref();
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
            if is_main && shown.line && marks.price_line.is_none() {
                marks.price_line = Some(LastPriceLine {
                    series: id,
                    y: last.y,
                    color,
                });
            }
            let side = pane.axes.iter().find(|axis| axis.id == on);
            let side = side.map_or(AxisSide::Hidden, |axis| axis.side);
            if !shown.tags || side == AxisSide::Hidden {
                continue;
            }
            let decimals = self.axis_decimals(pane.id, on);
            let text = self.value_text(last.dataset, &last.legend.column, (None, decimals));
            let value = TagLine::new(text, labels);
            let time_left = if is_main { time_left.take() } else { None };
            insert_if_fits(
                &mut marks.tags,
                ValueTag {
                    series: id,
                    side,
                    fill: color,
                    is_main,
                    // The middle of the value's text is on its pixel.
                    top: last.y - value.height() / 2.0 - TAG_PADDING,
                    value,
                    time_left: time_left.map(|left| TagLine::new(left.clone(), labels)),
                },
                span.max() - span.min(),
            );
        }
        separate(&mut marks.tags, AxisSide::Left, span);
        separate(&mut marks.tags, AxisSide::Right, span);
        marks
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

/// Adds `tag` to `tags`, in the order of their tops, if `room` pixels hold it with the others on
/// its side.
pub(super) fn insert_if_fits(tags: &mut Vec<ValueTag>, mut tag: ValueTag, room: f64) {
    if tag.height() > room {
        tag.time_left = None;
    }
    let mut used = tag.height();
    let mut at = 0;
    for other in &*tags {
        if other.side == tag.side {
            used += other.height();
        }
        if other.top <= tag.top {
            at += 1;
        }
    }
    if used <= room {
        tags.insert(at, tag);
    }
}

/// Moves the tags on `side`, which are in the order of their tops, until none overlap and all
/// are inside `span`. They move up or down away from the main series' tag. Without one, they move
/// down from the topmost.
pub(super) fn separate(tags: &mut [ValueTag], side: AxisSide, span: Span) {
    let is_main = |tag: &ValueTag| tag.is_main && tag.side == side;
    if let Some(main) = tags.iter().position(is_main) {
        let (above, rest) = tags.split_at_mut(main);
        if let Some(main) = rest.first() {
            push_up(above, side, main.top);
        }
    }
    // Those under the main series' tag move down from it here.
    push_down(tags, side, span.min());
    push_up(tags, side, span.max());
}

/// Moves each tag on `side` down as far as it takes to start under `edge` and under the tag
/// above it.
fn push_down(tags: &mut [ValueTag], side: AxisSide, mut edge: f64) {
    for tag in tags {
        if tag.side == side {
            tag.top = tag.top.max(edge);
            edge = tag.top + tag.height();
        }
    }
}

/// Moves each tag on `side` up as far as it takes to end above `edge` and above the tag below
/// it.
fn push_up(tags: &mut [ValueTag], side: AxisSide, mut edge: f64) {
    for tag in tags.iter_mut().rev() {
        if tag.side == side {
            tag.top = tag.top.min(edge - tag.height());
            edge = tag.top;
        }
    }
}

/// The height of a line of text, measured or [`LINE_HEIGHT`].
pub(super) fn line_height(metrics: Option<&Metrics>) -> f64 {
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
