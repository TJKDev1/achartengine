//! Keeping the legend readable: an axis that fits its series leaves the bars under the legend
//! below its last row, and the legend has a backing where an axis can't (#874).

use achart_core::{SeriesId, Timestamp};
use achart_draw::theme::{ColorToken, LengthToken, Theme};
use achart_draw::{Color, Command, Paint, Point, Rect};
use achart_view::{Area, AxisId, PaneId, Span, Viewport, XScale, YAxis, YRange};
use alloc::vec;

use super::{
    ChartView, LEGEND_TITLE_INDENT, LabelMeasure, LegendRow, MARGIN, PreparedPane, Reading,
    SideMeasure, legend_line, legend_row_width, main_times, point, positive_finite, round_up_step,
    scale_for_span, side_measures,
};

/// Pixels the legend's width is rounded up to, so that a digit more in a value doesn't move the
/// scale.
const WIDTH_STEP: f64 = 32.0;
/// Pixels the width of what the last-price line starts beside is rounded up to, so that a small
/// change in a price doesn't move the line's start.
const LINE_STEP: f64 = 4.0;
/// The decimals a legend's values without a precision of their own have at least when its width is
/// worked out, so that a last value that ends in a zero moves neither the scale nor the last-price
/// line's start.
const LEAST_DECIMALS: u8 = 2;
/// The most of an axis's height that the legend may cover for the axis to keep its bars below it.
/// A legend that covers more gets a backing.
const MOST_COVERED: f64 = 0.5;
/// How opaque the backing is, of 255: the bars behind it show through.
const BACKING_ALPHA: u8 = 200;
/// Pixels the backing reaches past the text on either side.
const BACKING_PADDING: f32 = 3.0;

/// The part of a pane its legend covers, from the last measured draw.
#[derive(Clone, Debug)]
pub(super) struct LegendRoom {
    pane: PaneId,
    /// Bars up to this time are under the legend: its right end, plus a gap and half a bar.
    until: Timestamp,
    /// The pixel the bars under the legend stay below: the end of its last row, plus a gap.
    bottom: f64,
    /// The pixel the legend's rows start at.
    left: f64,
    /// The legend's estimated width ([`legend_size`]), usually wider than its rows are drawn.
    width: f64,
    /// The width of its widest row as drawn with the last values, measured only if the last-price
    /// line is beside the legend.
    drawn: Option<f64>,
    /// The width of the legend's backing, if an axis of the pane can't keep its bars from under the
    /// legend.
    backing_width: Option<f32>,
}

/// The header: what an app draws above the top pane's legend.
#[derive(Clone, Copy)]
struct Header {
    left: f64,
    width: f64,
    /// The pixel a line below it stays under: its end, plus a gap.
    bottom: f64,
}

impl ChartView {
    /// Works out what the legend of each pane covers, and raises the upper ends of the axes in
    /// `prepared` to keep the bars under it below its last row.
    ///
    /// The panes come fitted to their bars alone, so the room follows from the bars and the last
    /// values, and neither the crosshair nor the draw before moves the scale.
    pub(super) fn leave_legend_room(
        &mut self,
        (reading, main): (Reading<'_>, Option<SeriesId>),
        (area, y, viewport): (Area, Span, &Viewport),
        labels: LabelMeasure<'_>,
        (prepared, used): (&mut [PreparedPane<'_>], &mut usize),
    ) {
        if !self.show_legend {
            return;
        }
        let (left, right) = side_measures(prepared);
        let x = Span::new(
            area.x.min() + self.fitted_width(left),
            area.x.max() - self.fitted_width(right),
        );
        let Ok(Some(scale)) = self.x_scale(viewport, (x, y)) else {
            return;
        };
        for (index, shown) in prepared.iter_mut().enumerate() {
            let corner = point(x.start, shown.span.min());
            let first = self.legend_start(area, corner, index);
            let Some(room) = self.legend_room(reading, shown, (first, &scale), labels) else {
                continue;
            };
            self.legend_rooms.push(room);
            let is_raised = self.raise_axes(reading, shown, viewport, used);
            if is_raised {
                shown.axis_ticks =
                    self.pane_axis_ticks(reading, shown.pane, &shown.scales, Some(labels));
                self.keep_decimals(shown.pane.id, &shown.axis_ticks);
                let main = main.filter(|_| index == 0);
                let on = (shown.pane, shown.span);
                shown.marks = self.pane_marks((reading, main), on, &shown.scales, Some(labels));
            }
        }
    }

    /// What the legend of `shown` covers, whose first row starts at `first`, or `None` if it has
    /// no rows.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a legend's width in pixels fits an f32 exactly"
    )]
    fn legend_room(
        &self,
        reading: Reading<'_>,
        shown: &PreparedPane<'_>,
        (first, scale): (Point, &XScale),
        labels: LabelMeasure<'_>,
    ) -> Option<LegendRoom> {
        let pane = shown.pane;
        let rows = self.legend_rows(reading, pane.id, (None, LEAST_DECIMALS));
        let (width, height) = legend_size(&rows, labels);
        if height == 0.0 {
            return None;
        }
        let gap = f64::from(labels.theme.length(LengthToken::MediumSpace));
        let bottom = f64::from(first.y) + height + gap;
        let end = f64::from(first.x) + width + gap;
        let needs_backing = pane.axes.iter().any(|axis| {
            let covered = covered_share(axis.pixels(shown.span), bottom);
            let is_covered =
                covered > MOST_COVERED || (covered > 0.0 && matches!(axis.y, YRange::Fixed(_)));
            is_covered && has_series(reading, pane.id, axis.id)
        });
        // Making room for the legend moves the line down, if at all.
        let line = shown.marks.price_line.as_ref();
        let is_beside = line.is_some_and(|line| is_above(line.y, bottom));
        Some(LegendRoom {
            pane: pane.id,
            until: scale.time_at(end + half_bar(reading, pane.id, scale, end)),
            bottom,
            left: f64::from(first.x),
            width,
            drawn: is_beside.then(|| drawn_width(&rows, labels)).flatten(),
            backing_width: needs_backing.then_some(width as f32),
        })
    }

    /// Raises the upper ends of the fitted axes of `shown` as [`with_legend_room`] says, and returns
    /// whether that changed a scale.
    ///
    /// [`with_legend_room`]: Self::with_legend_room
    fn raise_axes(
        &mut self,
        reading: Reading<'_>,
        shown: &mut PreparedPane<'_>,
        viewport: &Viewport,
        used: &mut usize,
    ) -> bool {
        let pane = shown.pane;
        let Some(under) = self.under_legend(pane.id, viewport) else {
            return false;
        };
        let mut is_raised = false;
        for axis in &pane.axes {
            if matches!(axis.y, YRange::Fixed(_)) {
                continue;
            }
            // Keeps the fit, which `axis_y_scale` then reads.
            let _extent = self.auto_axis_extent(reading, (pane.id, axis), &under, used);
            let raised = self.axis_y_scale(reading, (pane.id, axis), (shown.span, viewport));
            let fitted = shown.scales.iter_mut().find(|(id, _)| *id == axis.id);
            if let (Some((_, scale)), Some(raised)) = (fitted, raised)
                && *scale != raised
            {
                *scale = raised;
                is_raised = true;
            }
        }
        is_raised
    }

    /// The width beside the plot for the labels `measured` on one side.
    const fn fitted_width(&self, measured: SideMeasure) -> f64 {
        match measured {
            SideMeasure::Measured(width) => width,
            SideMeasure::Unmeasured | SideMeasure::NoTicks => self.axis_widths.fallback,
            SideMeasure::NoAxis => MARGIN,
        }
    }

    /// The part of `viewport` under `pane`'s legend, or `None` if the legend covers no bars.
    pub(super) fn under_legend(&self, pane: PaneId, viewport: &Viewport) -> Option<Viewport> {
        let room = self.legend_rooms.iter().find(|room| room.pane == pane)?;
        let start = viewport.start();
        // A bar on the first pixel is under a legend that ends before the next nanosecond.
        let end = room.until.max(Timestamp(start.0.saturating_add(1)));
        Viewport::new(start, end.min(viewport.end())).ok()
    }

    /// Raises the upper end of `values`, the range an axis of `pane` fits, until `highest`, the
    /// highest value under the legend, is drawn below it.
    ///
    /// Returns `values` unchanged if the legend covers more than [`MOST_COVERED`] of the axis.
    /// `pixels` run from the axis's lower end to its upper one.
    pub(super) fn with_legend_room(
        &self,
        (pane, axis): (PaneId, &YAxis),
        (values, highest): (Span, Option<f64>),
        pixels: Span,
    ) -> Span {
        let Some(room) = self.legend_rooms.iter().find(|room| room.pane == pane) else {
            return values;
        };
        let covered = covered_share(pixels, room.bottom);
        if covered <= 0.0 || covered > MOST_COVERED {
            return values;
        }
        // The scale that has that value right below the legend, read at the axis's upper end.
        let top = highest
            .and_then(|highest| {
                let bars = Span::new(values.start, highest);
                scale_for_span(axis.scale, bars, Span::new(pixels.start, room.bottom))
            })
            .map(|scale| scale.value_at(pixels.end))
            .filter(|top| top.is_finite());
        Span::new(
            values.start,
            top.map_or(values.end, |top| top.max(values.end)),
        )
    }

    /// Where a line across `pane`, the top one, at the pixel `y` starts to run clear of the legend and
    /// of the header an app draws above it: right of the wider of the two for a line above the end of
    /// the legend's last row, or `None` for any other.
    ///
    /// The legend's width is that of its last values, so the crosshair doesn't move the line as long
    /// as the header's width holds still.
    pub(super) fn right_of_legend(
        &self,
        pane: PaneId,
        y: f64,
        labels: LabelMeasure<'_>,
    ) -> Option<f64> {
        let gap = f64::from(labels.theme.length(LengthToken::MediumSpace));
        let room = self.legend_rooms.iter().find(|room| room.pane == pane);
        let header = self.header(gap);
        // The legend starts where the header ends, so it always ends below it.
        let (left, bottom) = room
            .map(|room| (room.left, room.bottom))
            .or(header.map(|header| (header.left, header.bottom)))?;
        if !is_above(y, bottom) {
            return None;
        }
        let legend = room.map_or(0.0, |room| match (room.backing_width, room.drawn) {
            (None, Some(drawn)) => drawn,
            // The line would show through a backing, which is as wide as the estimate.
            (Some(_), _) | (None, None) => room.width,
        });
        let width = header.map_or(legend, |header| legend.max(header.width));
        Some(left + round_up_step(width, LINE_STEP) + gap)
    }

    /// The header, if the app gave its width. It ends where the legend starts, with a gap of `gap`
    /// below it.
    fn header(&self, gap: f64) -> Option<Header> {
        let (origin, width) = self.legend_origin.zip(self.header_width)?;
        let area = self.last_area?;
        Some(Header {
            left: area.x.min() + f64::from(origin.x),
            width: width.into(),
            bottom: area.y.min() + f64::from(origin.y) + gap,
        })
    }

    /// The width of the backing of `pane`'s legend, or `None` if it needs none.
    pub(super) fn backing_width(&self, pane: PaneId) -> Option<f32> {
        let room = self.legend_rooms.iter().find(|room| room.pane == pane)?;
        room.backing_width
    }
}

/// The width of the widest of a legend's `rows`, rounded up to [`WIDTH_STEP`], and the height of them
/// all.
///
/// The width counts an ASCII character as wide as a digit and any other as two, such as a Chinese one.
/// Text is mostly a little narrower, and measuring every row would add a tenth to the work of a draw.
#[expect(
    clippy::cast_precision_loss,
    reason = "a legend row has far fewer characters than an f64 counts exactly"
)]
pub(super) fn legend_size(rows: &[LegendRow], labels: LabelMeasure<'_>) -> (f64, f64) {
    let line = f64::from(legend_line(Some(labels)));
    let digit = f64::from(positive_finite(labels.measure("0").advance).unwrap_or(0.0));
    let (mut widest, mut height) = (0.0_f64, 0.0);
    for row in rows {
        // One more for each separator, and one the last piece doesn't need.
        let digits: usize = row
            .pieces
            .iter()
            .flat_map(|piece| piece.content.chars().chain([' ']))
            .map(|character| if character.is_ascii() { 1 } else { 2 })
            .sum();
        let indent = if row.is_titled {
            line * f64::from(LEGEND_TITLE_INDENT)
        } else {
            0.0
        };
        widest = widest.max(indent + digit * digits.saturating_sub(1) as f64);
        height += line;
    }
    (round_up_step(widest, WIDTH_STEP), height)
}

/// The width of the widest of a legend's `rows` as drawn, or `None` if one has no finite width.
fn drawn_width(rows: &[LegendRow], labels: LabelMeasure<'_>) -> Option<f64> {
    let mut widest = 0.0_f32;
    for row in rows {
        widest = widest.max(legend_row_width(row, labels)?);
    }
    Some(widest.into())
}

/// Whether a line at the pixel `y` is above the end of a legend at `bottom`, and so beside it.
fn is_above(y: f64, bottom: f64) -> bool {
    y < bottom
}

/// The share of an axis's `pixels`, from its lower end to its upper one, that a legend down to the
/// pixel `bottom` covers. It is negative when the legend ends above the axis.
fn covered_share(pixels: Span, bottom: f64) -> f64 {
    (bottom - pixels.end) / (pixels.start - pixels.end)
}

/// Whether a series of `pane` is on `axis`.
fn has_series(reading: Reading<'_>, pane: PaneId, axis: AxisId) -> bool {
    let mut placed = reading.graph.series_in_pane(reading.chart, pane);
    placed.any(|(_, on, _)| on == axis)
}

/// Half the pixels between the bars of `pane` around the pixel `end`, since a bar is drawn around
/// its time and reaches up to that far to its left.
///
/// It goes by the closest of the four bars around `end`, so a gap in time there doesn't count as a
/// wide bar.
///
/// The bars are those of the pane's first series. Bars of another timeframe in the pane have another
/// width, so for them the legend counts as up to half a bar too wide or too narrow.
fn half_bar(reading: Reading<'_>, pane: PaneId, scale: &XScale, end: f64) -> f64 {
    let mut placed = reading.graph.series_in_pane(reading.chart, pane);
    let Some(times) = placed.find_map(|(_, _, series)| main_times(reading.graph, series)) else {
        return 0.0;
    };
    let until = scale.time_at(end);
    let next = times.partition_point(|&time| time <= until);
    let around = times.iter().skip(next.saturating_sub(2)).take(4);
    let (mut last, mut closest) = (None, f64::INFINITY);
    for &time in around {
        let pixel = scale.pixel_of(time);
        if let Some(last) = last {
            closest = closest.min(pixel - last);
        }
        last = Some(pixel);
    }
    if closest.is_finite() {
        closest / 2.0
    } else {
        0.0
    }
}

/// A see-through fill in the chart's background, drawn behind one legend row.
///
/// Positions and sizes are in pixels, and the fill reaches [`BACKING_PADDING`] past `x` and `width`
/// on both sides.
pub(super) fn legend_backing(
    theme: &Theme,
    (x, width): (f32, f32),
    (top, height): (f32, f32),
) -> Command {
    let background = theme.paint(ColorToken::Background.into(), Theme::BACKGROUND_STEP);
    Command::FillRects {
        color: Paint::Color(Color {
            a: BACKING_ALPHA,
            ..background
        }),
        rects: vec![Rect {
            x: x - BACKING_PADDING,
            y: top,
            width: width + 2.0 * BACKING_PADDING,
            height,
        }],
    }
}
