//! A plain chart of lines from the graph's outputs, which the user pans, zooms and reads with a
//! crosshair.

use achart_core::{Dataset, Graph, OutputPort, Timestamp};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, NamedKey, PointerAction, PointerEvent, TouchEvent,
    WheelDelta, WheelEvent,
};
use achart_draw::theme::{ColorToken, DashToken, FontToken, LengthToken, WeightToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke};
use achart_series::line;
use achart_series::rows::{f64_column, time_key};
use achart_view::{Area, Chart, Crosshair, LinearScale, Snap, Span, TimeScale, Viewport, XScale};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::{ChartError, Size};
use fingers::{Fingers, Gesture};

mod fingers;

/// Pixels left free around the plot, for the legend at the top.
const MARGIN: f64 = 24.0;
/// How much one notch of the wheel widens or narrows the visible range. Less one, it must stay
/// a power of two; `wheel` relies on that.
const ZOOM_STEP: f64 = 1.25;
/// The pixels of a touchpad's scroll that zoom as much as one notch of a wheel. A browser
/// scrolls about 100 pixels a notch.
const PIXELS_PER_NOTCH: f64 = 100.0;
/// The least horizontal distance between two fingers that zooms. Fingers above one another
/// have almost none, and a change of a pixel or two there would zoom by a large factor.
const MIN_PINCH_SPREAD: f32 = 16.0;
/// Where the legend's baseline starts, from the chart's top-left corner.
const LEGEND_ORIGIN: Point = Point::new(24.0, 17.0);
const LEGEND_SIZE: Length = Length::Token(LengthToken::TextXs);
const LEGEND_COLOR: Paint = Paint::Token(ColorToken::Text);
const CROSSHAIR_STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Crosshair),
    width: Length::Token(LengthToken::ThinLineWidth),
    dash: Dash::Token(DashToken::Crosshair),
};

/// One line on a [`ChartView`]: the `f64` column `column` of the dataset on output `port`,
/// which must be keyed by time.
#[derive(Clone, Debug, PartialEq)]
pub struct Plot {
    /// The output whose dataset the line draws.
    pub port: OutputPort,
    /// The column it draws.
    pub column: String,
    /// The line's colour and width.
    pub stroke: Stroke,
}

/// A chart of [`Plot`]s that share a time axis and a y-axis fitted to the visible values.
///
/// It draws the range of a layout's [`Chart`], which the methods take: every row while the
/// chart's viewport is `None`, as a new chart's is, and the viewport's range once the user
/// moves it (ADR 0066). Dragging with the primary button or one finger pans, the wheel zooms
/// around the pointer, two fingers zoom around their midpoint, and Home shows every row again,
/// each by setting the chart's viewport. A crosshair follows the pointer, snapped to the
/// nearest row of the first plot, and the legend shows each plot's value there, or its last
/// value while the pointer is outside the chart. It plots every line in one pane and doesn't
/// read the chart's panes yet (#292).
///
/// The view is app state the journal doesn't record (DESIGN §4.1): it reads the graph and
/// never changes it.
#[derive(Clone, Debug)]
pub struct ChartView {
    plots: Vec<Plot>,
    /// Where the pointer is, while it's over the window.
    pointer: Option<Point>,
    /// Where the latest drag event was, while the primary button is down.
    dragged_to: Option<Point>,
    fingers: Fingers,
    /// The time of the crosshair of a chart this one is linked to, which it shows while the
    /// pointer isn't over it.
    followed: Option<Timestamp>,
}

impl ChartView {
    /// A chart showing `plots`, the first one on top of the others.
    #[must_use]
    pub fn new(plots: Vec<Plot>) -> Self {
        Self {
            plots,
            pointer: None,
            dragged_to: None,
            fingers: Fingers::default(),
            followed: None,
        }
    }

    /// Acts on `input` in a window of `size` that the chart fills, and says whether the chart
    /// changed, so the window should draw it again. A pan, a zoom or Home sets `chart`'s
    /// viewport.
    ///
    /// # Errors
    ///
    /// [`ChartError::Series`] if a plotted dataset isn't keyed by time, and
    /// [`ChartError::Scale`] if the visible range can't be mapped onto the window.
    pub fn input(
        &mut self,
        graph: &Graph,
        chart: &mut Chart,
        input: &Input,
        size: Size,
    ) -> Result<bool, ChartError> {
        self.input_in(graph, chart, input, size.area())
    }

    /// Acts on `input` for the chart drawn in `area` of a window, as [`input`](Self::input)
    /// does. The input's points are in the window's pixels.
    ///
    /// # Errors
    ///
    /// As [`input`](Self::input).
    pub fn input_in(
        &mut self,
        graph: &Graph,
        chart: &mut Chart,
        input: &Input,
        area: Area,
    ) -> Result<bool, ChartError> {
        let viewport = &mut chart.viewport;
        match input {
            Input::Pointer(event) => self.pointer_event(graph, viewport, event, area),
            Input::Wheel(event) => self.wheel(graph, viewport, event, area),
            Input::Key(event) => Ok(key(viewport, event)),
            Input::Touch(event) => self.touch(graph, viewport, event, area),
        }
    }

    /// The draw list for `chart` in a window of `size` that it fills: the background, each plot's
    /// line in a clip to the plot's pane, then the crosshair and the legend. The background lets
    /// a host draw a chart in a theme of its own, whose background differs from the window's
    /// (ADR 0060).
    ///
    /// A plot whose output has no dataset yet draws nothing. A window too small for the margins,
    /// or with no visible values, gets the legend alone.
    ///
    /// # Errors
    ///
    /// [`ChartError::Series`] if a plotted dataset isn't keyed by time or lacks its column,
    /// and [`ChartError::Scale`] if the visible range can't be mapped onto the window.
    pub fn draw(
        &self,
        graph: &Graph,
        chart: &Chart,
        size: Size,
    ) -> Result<Vec<Command>, ChartError> {
        self.draw_in(graph, chart, size.area())
    }

    /// The draw list for `chart` in `area` of a window, as [`draw`](Self::draw) gives it.
    ///
    /// While the pointer is elsewhere and the chart [follows](Self::follow) a time, it draws
    /// a vertical line on its last row at or before that time, and its legend reads that row.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn draw_in(
        &self,
        graph: &Graph,
        chart: &Chart,
        area: Area,
    ) -> Result<Vec<Command>, ChartError> {
        let mut commands = vec![background(area)];
        let mut crosshair = None;
        if let Some((x, y)) = self.scales(graph, chart.viewport, area)? {
            for (plot, dataset) in self.datasets(graph) {
                let line = line(dataset, &plot.column, &XScale::Time(x), &y, plot.stroke)?;
                commands.push(pane_clip(area, line));
            }
            crosshair = self.crosshair(graph, &x, area)?;
            if let Some(crosshair) = crosshair {
                commands.push(crosshair_lines(&x, crosshair.time, self.pointer, area));
            }
        }
        commands.push(self.legend(graph, area, crosshair.map(|crosshair| crosshair.time))?);
        Ok(commands)
    }

    /// The time of the crosshair under the pointer, when `chart` is drawn in `area`, or `None`
    /// while the pointer is off the plot. Charts linked to this one [follow](Self::follow) it.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn crosshair_time(
        &self,
        graph: &Graph,
        chart: &Chart,
        area: Area,
    ) -> Result<Option<Timestamp>, ChartError> {
        if self.pointer.is_none() {
            return Ok(None);
        }
        let Some((x, _)) = self.scales(graph, chart.viewport, area)? else {
            return Ok(None);
        };
        Ok(self
            .crosshair(graph, &x, area)?
            .map(|crosshair| crosshair.time))
    }

    /// Follows the crosshair of a linked chart at `time`, or stops following with `None`, and
    /// says whether that changed anything.
    pub fn follow(&mut self, time: Option<Timestamp>) -> bool {
        let changed = self.followed != time;
        self.followed = time;
        changed
    }

    /// Whether a finger is on the chart, so a host sends the next touches here even if they
    /// start over another chart.
    #[must_use]
    pub fn touched(&self) -> bool {
        self.fingers.any()
    }

    /// Forgets where the pointer is, the fingers on the chart and the crosshair it follows, as
    /// when the chart moves to another window.
    pub fn forget_pointer(&mut self) {
        self.pointer = None;
        self.dragged_to = None;
        self.fingers.clear();
        self.followed = None;
    }

    fn pointer_event(
        &mut self,
        graph: &Graph,
        viewport: &mut Option<Viewport>,
        event: &PointerEvent,
        area: Area,
    ) -> Result<bool, ChartError> {
        match event.action {
            PointerAction::Pressed(Button::Primary) => {
                self.dragged_to = Some(event.point);
                Ok(false)
            }
            PointerAction::Released(Button::Primary) => {
                self.dragged_to = None;
                Ok(false)
            }
            PointerAction::Moved => {
                self.pointer = Some(event.point);
                if let Some(from) = self.dragged_to {
                    self.dragged_to = Some(event.point);
                    self.pan(graph, viewport, [from, event.point], area)?;
                }
                Ok(true)
            }
            PointerAction::Left => {
                self.pointer = None;
                self.dragged_to = None;
                Ok(true)
            }
            PointerAction::Pressed(_) | PointerAction::Released(_) => Ok(false),
        }
    }

    /// Moves `viewport` so the time under the first point is under the second. A move that
    /// lands on the same time leaves it as it was, so a click on a chart that shows every row
    /// doesn't stop it following new rows. A point that isn't finite moves nothing, since the
    /// scale would read it as the range's start and jump there.
    fn pan(
        &self,
        graph: &Graph,
        viewport: &mut Option<Viewport>,
        [from, to]: [Point; 2],
        area: Area,
    ) -> Result<(), ChartError> {
        if !(from.x.is_finite() && to.x.is_finite()) {
            return Ok(());
        }
        let Some(mut moved) = self.current_viewport(graph, *viewport)? else {
            return Ok(());
        };
        let Some(x) = x_scale(&moved, area)? else {
            return Ok(());
        };
        let by = x.time_at(f64::from(from.x)).0 - x.time_at(f64::from(to.x)).0;
        if by == 0 {
            return Ok(());
        }
        moved.pan(by);
        *viewport = Some(moved);
        Ok(())
    }

    /// Pans with one finger as a drag does, and zooms with two, and says whether the viewport
    /// moved. Touches don't move the crosshair.
    fn touch(
        &mut self,
        graph: &Graph,
        viewport: &mut Option<Viewport>,
        event: &TouchEvent,
        area: Area,
    ) -> Result<bool, ChartError> {
        let before = *viewport;
        match self.fingers.touch(event) {
            None => return Ok(false),
            Some(Gesture::Pan(points)) => self.pan(graph, viewport, points, area)?,
            Some(Gesture::Pinch { from, to }) => self.pinch(graph, viewport, [from, to], area)?,
        }
        Ok(*viewport != before)
    }

    /// Zooms `viewport` by how far the fingers moved apart or together, and pans it by how
    /// far their midpoint moved, so the times under the fingers stay under them.
    ///
    /// The chart zooms its time axis alone, so the factor is the ratio of the horizontal
    /// distances between the fingers; the straight distance would let the times drift on a
    /// slanted pinch. A zoom that leaves the range as it was doesn't set the viewport, so a
    /// finger sliding up or down doesn't stop the chart following new rows.
    fn pinch(
        &self,
        graph: &Graph,
        viewport: &mut Option<Viewport>,
        [from, to]: [[Point; 2]; 2],
        area: Area,
    ) -> Result<(), ChartError> {
        let (spread_from, spread_to) = (spread(from), spread(to));
        let (middle_from, middle_to) = (midpoint(from), midpoint(to));
        if spread_from >= MIN_PINCH_SPREAD
            && spread_to >= MIN_PINCH_SPREAD
            && let Some(current) = self.current_viewport(graph, *viewport)?
        {
            let factor = f64::from(spread_from) / f64::from(spread_to);
            if let Some(zoomed) = zoomed(current, factor, middle_from, area)?
                && zoomed != current
            {
                *viewport = Some(zoomed);
            }
        }
        self.pan(graph, viewport, [middle_from, middle_to], area)
    }

    fn wheel(
        &self,
        graph: &Graph,
        viewport: &mut Option<Viewport>,
        event: &WheelEvent,
        area: Area,
    ) -> Result<bool, ChartError> {
        // A touchpad reports many small scrolls in one gesture, so each zooms by its size.
        let notches = match event.delta {
            WheelDelta::Lines { y, .. } => f64::from(y),
            WheelDelta::Pixels { y, .. } => f64::from(y) / PIXELS_PER_NOTCH,
        };
        if notches == 0.0 || !notches.is_finite() {
            return Ok(false);
        }
        // `core` has no `mul_add`. `ZOOM_STEP - 1.0` is a power of two, so the product is exact
        // and the sum makes the one rounding `mul_add` would.
        let wider = (ZOOM_STEP - 1.0) * notches.abs() + 1.0;
        // Turning the wheel away from the user moves the content down, a positive `y`, and
        // zooms in, as maps and most charts do.
        let factor = if notches > 0.0 { 1.0 / wider } else { wider };
        let Some(current) = self.current_viewport(graph, *viewport)? else {
            return Ok(false);
        };
        let Some(zoomed) = zoomed(current, factor, event.point, area)? else {
            return Ok(false);
        };
        *viewport = Some(zoomed);
        Ok(true)
    }

    /// The scales for the chart in `area` showing `viewport`, or every row if it's `None`.
    /// `None` if the area is too small for the margins or nothing is visible.
    fn scales(
        &self,
        graph: &Graph,
        viewport: Option<Viewport>,
        area: Area,
    ) -> Result<Option<(TimeScale, LinearScale)>, ChartError> {
        let Some(viewport) = self.current_viewport(graph, viewport)? else {
            return Ok(None);
        };
        let Some(x) = x_scale(&viewport, area)? else {
            return Ok(None);
        };
        let Some(values) = self.visible_values(graph, &viewport)? else {
            return Ok(None);
        };
        let pixels = Span::new(area.y.max() - MARGIN, area.y.min() + MARGIN);
        // Values so far apart that their distance overflows can't be scaled. Only a broken
        // plugin makes them, and the window shows the legend alone instead of closing.
        Ok(LinearScale::new(values, pixels).ok().map(|y| (x, y)))
    }

    /// `viewport`, or if it's `None`, a range from the first row of any plot to the last.
    fn current_viewport(
        &self,
        graph: &Graph,
        viewport: Option<Viewport>,
    ) -> Result<Option<Viewport>, ChartError> {
        if viewport.is_some() {
            return Ok(viewport);
        }
        let mut range: Option<(Timestamp, Timestamp)> = None;
        for (_, dataset) in self.datasets(graph) {
            let times = time_key(dataset)?;
            let (Some(&first), Some(&last)) = (times.first(), times.last()) else {
                continue;
            };
            range = Some(range.map_or((first, last), |(start, end)| {
                (start.min(first), end.max(last))
            }));
        }
        Ok(range.and_then(|(start, end)| {
            // One row has no width to show, so it gets a nanosecond.
            let end = if end > start {
                end
            } else {
                Timestamp(start.0.saturating_add(1))
            };
            Viewport::new(start, end).ok()
        }))
    }

    /// The lowest to the highest value of every plot in `viewport`'s rows, or `None` if no
    /// plot has a finite value there.
    fn visible_values(
        &self,
        graph: &Graph,
        viewport: &Viewport,
    ) -> Result<Option<Span>, ChartError> {
        let mut values: Option<Span> = None;
        for (plot, dataset) in self.datasets(graph) {
            let times = time_key(dataset)?;
            // NaN where a row has no value, which `y_span` skips.
            let column: Vec<f64> = f64_column(dataset, &plot.column)?.iter().collect();
            let Some(span) = viewport.y_span(times, &[&column]) else {
                continue;
            };
            values = Some(values.map_or(span, |values| {
                Span::new(values.min().min(span.min()), values.max().max(span.max()))
            }));
        }
        Ok(values)
    }

    /// The crosshair under the pointer, on the nearest row of the first plot with data, or
    /// `None` while the pointer is over a margin. Without a pointer it's the crosshair the
    /// chart [follows](Self::follow), if that time is in view.
    fn crosshair(
        &self,
        graph: &Graph,
        x: &TimeScale,
        area: Area,
    ) -> Result<Option<Crosshair>, ChartError> {
        let Some((_, dataset)) = self.datasets(graph).next() else {
            return Ok(None);
        };
        let times = time_key(dataset)?;
        let Some(pointer) = self.pointer else {
            return Ok(self
                .followed
                .and_then(|time| Crosshair::linked(x, time, times, Snap::ToRow)));
        };
        let y = f64::from(pointer.y);
        if y < area.y.min() + MARGIN || y > area.y.max() - MARGIN {
            return Ok(None);
        }
        Ok(Crosshair::at(x, f64::from(pointer.x), times, Snap::ToRow))
    }

    /// Each plot's column name and its value at the crosshair's time, or its last value if
    /// there is no crosshair, on one line of text.
    fn legend(
        &self,
        graph: &Graph,
        area: Area,
        at: Option<Timestamp>,
    ) -> Result<Command, ChartError> {
        let mut parts = Vec::new();
        for plot in &self.plots {
            let value = match graph.output(plot.port) {
                Some(dataset) => value_at(dataset, &plot.column, at)?,
                None => None,
            };
            parts.push(match value {
                Some(value) => format!("{} {value:.2}", plot.column),
                None => format!("{} -", plot.column),
            });
        }
        Ok(Command::Text {
            origin: legend_origin(area),
            content: parts.join("    "),
            size: LEGEND_SIZE,
            color: LEGEND_COLOR,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        })
    }

    /// Each plot whose output has a dataset, with it.
    fn datasets<'a>(&'a self, graph: &'a Graph) -> impl Iterator<Item = (&'a Plot, &'a Dataset)> {
        self.plots
            .iter()
            .filter_map(|plot| Some((plot, graph.output(plot.port)?)))
    }
}

/// Home shows every row again: it sets `viewport` to `None`.
fn key(viewport: &mut Option<Viewport>, event: &KeyEvent) -> bool {
    let home = event.key == Key::Named(NamedKey::Home) && event.state == KeyState::Pressed;
    if home {
        *viewport = None;
    }
    home
}

/// The finite value of `column` in `dataset`'s last row at or before `at`, the as-of rule the
/// crosshair reads other datasets by, or in its last row if `at` is `None`.
fn value_at(
    dataset: &Dataset,
    column: &str,
    at: Option<Timestamp>,
) -> Result<Option<f64>, ChartError> {
    let times = time_key(dataset)?;
    let column = f64_column(dataset, column)?;
    let row = match at {
        Some(time) => times
            .partition_point(|&row_time| row_time <= time)
            .checked_sub(1),
        None => times.len().checked_sub(1),
    };
    Ok(row
        .and_then(|row| column.get(row))
        .filter(|value| value.is_finite()))
}

/// The time scale of `viewport` across the chart in `area`, or `None` if the area is too
/// small for the margins.
fn x_scale(viewport: &Viewport, area: Area) -> Result<Option<TimeScale>, ChartError> {
    let (left, right) = (area.x.min(), area.x.max());
    let (top, bottom) = (area.y.min(), area.y.max());
    if right - left <= 2.0 * MARGIN || bottom - top <= 2.0 * MARGIN {
        return Ok(None);
    }
    Ok(Some(
        viewport.x_scale(Span::new(left + MARGIN, right - MARGIN))?,
    ))
}

/// `commands` in a clip to the pane of the chart in `area`, the area inside the margins, so a
/// series can't draw over the margins or another chart (ADR 0065). The series draws in the
/// window's pixels, so the clip doesn't move it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn pane_clip(area: Area, commands: Vec<Command>) -> Command {
    let (left, top) = (area.x.min() + MARGIN, area.y.min() + MARGIN);
    let (right, bottom) = (area.x.max() - MARGIN, area.y.max() - MARGIN);
    Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect: Rect {
            x: left as f32,
            y: top as f32,
            width: (right - left) as f32,
            height: (bottom - top) as f32,
        },
        commands,
    }
}

/// `viewport` with its range `factor` times as wide, keeping the time under `point` of the
/// chart in `area` where it is, or `None` if the area is too small for the margins or the
/// factor isn't finite.
fn zoomed(
    mut viewport: Viewport,
    factor: f64,
    point: Point,
    area: Area,
) -> Result<Option<Viewport>, ChartError> {
    let Some(x) = x_scale(&viewport, area)? else {
        return Ok(None);
    };
    let anchor = x.time_at(f64::from(point.x));
    // A factor that isn't finite, as a huge scroll gives, leaves the range as it was.
    Ok(viewport.zoom(factor, anchor).ok().map(|()| viewport))
}

/// The horizontal distance between two fingers.
fn spread([first, second]: [Point; 2]) -> f32 {
    (first.x - second.x).abs()
}

/// The point halfway between two fingers.
fn midpoint([first, second]: [Point; 2]) -> Point {
    Point::new(
        f32::midpoint(first.x, second.x),
        f32::midpoint(first.y, second.y),
    )
}

/// Where the legend of the chart in `area` starts.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn legend_origin(area: Area) -> Point {
    Point::new(
        LEGEND_ORIGIN.x + area.x.min() as f32,
        LEGEND_ORIGIN.y + area.y.min() as f32,
    )
}

/// A vertical line at `time` across the plot in `area`, and a horizontal one through
/// `pointer` if the pointer is over the chart.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn crosshair_lines(x: &TimeScale, time: Timestamp, pointer: Option<Point>, area: Area) -> Command {
    let (left, right) = (
        (area.x.min() + MARGIN) as f32,
        (area.x.max() - MARGIN) as f32,
    );
    let (top, bottom) = (
        (area.y.min() + MARGIN) as f32,
        (area.y.max() - MARGIN) as f32,
    );
    let at = x.pixel_of(time) as f32;
    let mut segments = vec![[Point::new(at, top), Point::new(at, bottom)]];
    if let Some(pointer) = pointer {
        segments.push([Point::new(left, pointer.y), Point::new(right, pointer.y)]);
    }
    Command::Segments {
        stroke: CROSSHAIR_STROKE,
        segments,
    }
}

/// The fill of `area` with the background.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn background(area: Area) -> Command {
    Command::FillRects {
        color: Paint::Token(ColorToken::Background),
        rects: vec![Rect {
            x: area.x.min() as f32,
            y: area.y.min() as f32,
            width: (area.x.max() - area.x.min()) as f32,
            height: (area.y.max() - area.y.min()) as f32,
        }],
    }
}

#[cfg(test)]
mod tests;
