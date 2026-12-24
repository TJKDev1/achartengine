//! A chart of the graph's series in its panes, which the user pans, zooms and reads with a
//! crosshair (ADR 0065).

use achart_core::{
    ChartId, Dataset, Graph, NodeId, OutputVersion, Precision, Series, SeriesId, Timestamp,
};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, NamedKey, PointerAction, PointerEvent, TouchEvent,
    WheelDelta, WheelEvent,
};
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, DashToken, FontToken, LengthToken, Theme, WeightToken};
use achart_draw::{Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};
use achart_series::rows::time_key;
use achart_series::{Bound, Drawn, LegendValue};
use achart_view::{
    Area, AxisId, AxisScale, AxisSide, ChangeSince, Chart, ChartRange, Crosshair, Frame, Hit,
    HitShape, Latest, LinearScale, Locale, LogScale, NumberFormat, Pane, PaneId, Readout,
    ScaleError, SeriesFit, Session, SessionError, Sessions, Snap, Span, Target, Tick, Viewport,
    XScale, YAxis, YRange, YScale, ZoneOffsets, hit_test,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::mem;

use crate::series::{LegendTitle, SeriesInstances, SeriesVersion};
use crate::{ChartError, Size};
use fingers::{Fingers, Gesture};
pub use grid::GridLines;
use grid::KeptGrid;
use inspect::DrawList;
pub use inspect::{Inspected, Part, naming_settings};
pub use last_values::LastValues;
use last_values::{AxisColumns, PaneMarks, ValueTag, line_height};
use legend_room::{LegendRoom, legend_backing};

mod fingers;
mod grid;
mod inspect;
mod last_values;
mod legend_room;

/// Pixels left free above and below the plot, and beside it on a side without axis labels.
const MARGIN: f64 = 24.0;
/// Pixels beside the plot on a side with axis labels when labels aren't measured.
const AXIS_WIDTH: f64 = 56.0;
/// Width step, in pixels, that measured y-axis gutters round up to so small glyph differences
/// don't nudge the plot. Divides [`MARGIN`] (24 px) and [`AXIS_WIDTH`] (56 px) evenly.
const GUTTER_STEP: f64 = 8.0;
/// Consecutive narrower measured frames before a y-axis gutter shrinks: half a second at 60 Hz,
/// so panning past shorter labels keeps the plot steady.
const GUTTER_SHRINK_FRAMES: u32 = 30;
/// How often a measured draw lays its panes out to settle the gutters. A gutter grows at once, so
/// the second pass settles most draws. The third is for one that shrinks, which brings wider
/// labels into view and makes it grow back.
const MAX_LAYOUT_PASSES: usize = 3;
/// Base pixel size of [`LABEL_SIZE`] (`size.text-xs`), used to scale [`AXIS_WIDTH`] when a
/// measured draw has no positive label measurements yet.
const BASE_LABEL_SIZE: f64 = 10.0;
/// How much one notch of the wheel, or `+`/`=`/`-`, widens or narrows the visible range. Less
/// one, it must stay a power of two; `wheel` relies on that.
const ZOOM_STEP: f64 = 1.25;
/// The share of the visible range that Left and Right pan by: one tenth, matching how much
/// each edge moves on a zoom in by [`ZOOM_STEP`].
const PAN_STEP_DIVISOR: i128 = 10;
/// The pixels of a touchpad's scroll that zoom as much as one notch of a wheel. A browser
/// scrolls about 100 pixels a notch.
const PIXELS_PER_NOTCH: f64 = 100.0;
/// The least horizontal distance between two fingers that zooms. Fingers above one another
/// have almost none, and a change of a pixel or two there would zoom by a large factor.
const MIN_PINCH_SPREAD: f32 = 16.0;
/// How far from a shape, in pixels, the pointer still hits it.
const HIT_TOLERANCE: f64 = 4.0;
/// How far into a pane's plot its legend starts by default, at the plot's top.
/// [`ChartView::set_legend_origin`] moves it.
const LEGEND_INSET: f32 = 4.0;
/// How far apart the legend's lines are when labels aren't measured, which `size.text-xs` and
/// `space.small` add up to in the base theme.
const LEGEND_LINE: f32 = 14.0;
/// How much of a legend line is above its text's baseline.
const LEGEND_ASCENT: f32 = 13.0 / 14.0;
/// How far a legend title starts from its row's left end, as a share of a legend line. The colour
/// mark before it is a line long.
const LEGEND_TITLE_INDENT: f32 = 1.4;
/// What separates neighbouring values on one legend line.
const LEGEND_SEPARATOR: &str = " ";
const LABEL_SIZE: Length = Length::Token(LengthToken::TextXs);
const LABEL_FONT: FontToken = FontToken::Ui;
const LABEL_WEIGHT: Weight = Weight::Token(WeightToken::Text);
/// The weight of the name in a legend title.
const NAME_WEIGHT: Weight = Weight::Token(WeightToken::Label);
const LABEL_COLOR: Paint = Paint::Token(ColorToken::AxisText);
/// How far a y-axis label sits from the plot's edge, and below its tick, in pixels.
const LABEL_GAP: f32 = 6.0;
const LABEL_DROP: f32 = 4.0;
/// How far below the plot the time labels' baseline sits.
const TIME_LABEL_DROP: f32 = 16.0;
/// About how many pixels apart the ticks of the time axis and of a y-axis are.
const TIME_TICK_SPACING: f64 = 100.0;
const VALUE_TICK_SPACING: f64 = 40.0;
const CROSSHAIR_STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Crosshair),
    width: Length::Token(LengthToken::ThinLineWidth),
    dash: Dash::Token(DashToken::Crosshair),
};
const DIVIDER_STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Divider),
    width: Length::Token(LengthToken::ThinLineWidth),
    dash: Dash::SOLID,
};

/// A chart of the series the graph places in its panes, native or plugin, which share a time
/// axis, each pane's axes fitted to what their series declared (ADR 0065).
///
/// It shows the graph's chart it was made for, in the range of a layout's [`Chart`], which the
/// methods take. A new chart shows every row. It can also show a fixed range of times, or the
/// newest rows at a fixed bar width, whose times are worked out from the rows and the plot's width
/// at each draw (ADR 0066).
///
/// Dragging with the primary button or one
/// finger pans, the wheel zooms around the pointer, two fingers zoom around their midpoint,
/// Left and Right pan, `+` (or `=`) and `-` zoom around the middle, and Home shows every row
/// again. A chart the user moves follows new rows while the newest one is in view, and stays on
/// its range of times otherwise.
///
/// The [grid](GridLines) lies behind the series. Each pane draws its series in the graph's
/// order, each in a clip to the pane, then the [last values](LastValues), the axes' labels, the
/// crosshair and each pane's legend. A series is drawn again only when its frame, rows or
/// settings changed; otherwise the chart draws its last list, kept for each placement.
/// Auto-scaled axes also keep their fitted value spans across frames while the viewport, axis
/// scale, placed series and input datasets stay unchanged. So the crosshair, a locale or a zone
/// change redraws the labels and calls no series or axis refit, and the pointer hit-tests the
/// shapes of the last lists.
///
/// The crosshair follows the pointer, snapped to the nearest row of the main input of the
/// series the app [picks](Self::snap_to), the first series of the top pane unless it picks
/// one. Each legend shows the values its series declared at that row, other inputs as of its
/// time, or their last values while the pointer is outside the chart.
///
/// With [sessions](Self::set_sessions) the time axis leaves out the closed time between them.
///
/// The view is app state the journal doesn't record (DESIGN §4.1): it reads the graph and
/// never changes it.
#[derive(Clone, Debug)]
pub struct ChartView {
    /// The series whose main input the crosshair snaps to, if the app picked one.
    snap: Option<SeriesId>,
    /// The last nonempty drawing area, kept while the chart is hidden or the window has zero size.
    last_area: Option<Area>,
    /// The chart's sessions, kept with one origin for the chart's life.
    sessions: Option<Sessions>,
    locale: Locale,
    zone: ZoneOffsets,
    /// Whether to draw each pane's top-left value legend.
    show_legend: bool,
    /// Where the legend starts, if the app moved it from [`LEGEND_INSET`].
    legend_origin: Option<Point>,
    /// The width of the header, which is what an app draws above the legend.
    header_width: Option<f32>,
    grid_lines: GridLines,
    /// The grid of the last draw.
    kept_grid: Option<KeptGrid>,
    /// How often this view built its grid, for cache hit tests.
    #[cfg(test)]
    grids_built: usize,
    /// What each pane's legend covered on the last measured draw.
    legend_rooms: Vec<LegendRoom>,
    last_values: LastValues,
    /// The time left in the forming bar as the main series' tag writes it, if the app gave it.
    bar_time_left: Option<String>,
    /// Where the pointer is, while it's over the window.
    pointer: Option<Point>,
    /// Where the latest drag event was, while the primary button is down.
    dragged_to: Option<Point>,
    fingers: Fingers,
    /// The time of the crosshair of a chart this one is linked to, which it shows while the
    /// pointer isn't over it.
    followed: Option<Timestamp>,
    /// The last draw of each placement, in draw order.
    kept: Vec<Kept>,
    /// Fitted value extents of auto-scaled axes from the last frame, reused while the viewport,
    /// axis scale, placed series, bound fits and input datasets stay unchanged.
    axis_fits: Vec<KeptAxisFit>,
    /// How many auto-scaled axes ran `YAxis::y_span` on this view, for cache hit tests.
    #[cfg(test)]
    axis_fits_computed: usize,
    /// What the pointer is over, from the shapes of the last draw.
    hovered: Option<Hit>,
    /// The y-axis widths measured on the last measured draw, so input and hit-testing line up
    /// with the plot that was drawn.
    axis_widths: AxisWidths,
    /// The decimals of each visible axis's tick labels on the last draw, which the legend and
    /// the readout show at least of.
    axis_decimals: Vec<(PaneId, AxisId, u8)>,
    /// Whether the last draw recorded its parts, so tests can check that a normal draw doesn't.
    #[cfg(test)]
    recorded_parts: bool,
}

/// What lies under a point of a chart's plot, from [`ChartView::point_at`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlotPoint {
    /// The time of the row the crosshair snaps to at the point, or the time under the point
    /// while the chart has no series to snap to.
    pub time: Timestamp,
    /// The pane under the point.
    pub pane: PaneId,
    /// The value at the point on the first axis of the pane that has a scale, which it gets
    /// once a series on it has rows. `None` in a pane without one, or where the value is past
    /// the largest `f64`.
    pub value: Option<f64>,
}

/// A placement of a series on a chart: which series, in which pane, on which axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Placed {
    series: SeriesId,
    pane: PaneId,
    axis: AxisId,
}

/// What a placement drew last, and what it drew from.
#[derive(Clone, Debug)]
struct Kept {
    placement: Placed,
    /// The series' version at the draw: it changes with its settings, outputs and rows.
    version: SeriesVersion,
    frame: Frame,
    /// What it drew, or `None` if the Draw failed.
    drawn: Option<Drawn>,
}

/// One bound series recorded in a [`KeptAxisFit`]: its id, its version at fit time, and how many
/// input ports it contributed to `KeptAxisFit::inputs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FittedSeries {
    id: SeriesId,
    version: SeriesVersion,
    inputs: usize,
}

/// The values one auto-scaled axis fitted over one time range on the last frame, and what they were
/// fitted from. An axis has a second one for the bars under the legend.
#[derive(Clone, Debug)]
struct KeptAxisFit {
    pane: PaneId,
    axis: AxisId,
    scale: AxisScale,
    start: Timestamp,
    end: Timestamp,
    /// Each bound series on the axis, in draw order.
    series: Vec<FittedSeries>,
    /// Output dataset versions of every bound series' inputs, flattened in `series` order.
    inputs: Vec<Option<OutputVersion>>,
    /// The lowest to the highest value, which are equal when there is one.
    extent: Option<Span>,
}

impl KeptAxisFit {
    /// Fits auto-scaled `axis` in `pane` over `viewport`.
    fn fit(reading: Reading<'_>, pane: PaneId, axis: &YAxis, viewport: &Viewport) -> Self {
        let mut kept = Self {
            pane,
            axis: axis.id,
            scale: AxisScale::Linear,
            start: Timestamp(0),
            end: Timestamp(0),
            series: Vec::new(),
            inputs: Vec::new(),
            extent: None,
        };
        kept.refit(reading, axis, viewport);
        kept
    }

    /// Whether this entry belongs to `axis` of `pane`.
    fn is_axis(&self, pane: PaneId, axis: AxisId) -> bool {
        self.pane == pane && self.axis == axis
    }

    /// Refits auto-scaled `axis` over `viewport`, reusing `self`'s buffers across frames.
    fn refit(&mut self, reading: Reading<'_>, axis: &YAxis, viewport: &Viewport) {
        let Reading {
            graph,
            series,
            chart,
        } = reading;
        self.scale = axis.scale;
        self.start = viewport.start();
        self.end = viewport.end();
        self.series.clear();
        self.inputs.clear();
        let mut placed: Vec<(&Bound, Vec<Option<&Dataset>>)> = Vec::new();
        for (id, on, item) in graph.series_in_pane(chart, self.pane) {
            if on == self.axis
                && let Some((bound, version)) = series.bound_with_version(id)
            {
                self.series.push(FittedSeries {
                    id,
                    version,
                    inputs: item.inputs.len(),
                });
                let mut datasets = Vec::with_capacity(item.inputs.len());
                for &port in &item.inputs {
                    self.inputs.push(graph.output_version(port));
                    datasets.push(graph.output(port));
                }
                placed.push((bound, datasets));
            }
        }
        let mut fits: Vec<SeriesFit<'_>> = Vec::with_capacity(placed.len());
        for (bound, inputs) in &placed {
            fits.push(SeriesFit {
                fit: &bound.fit,
                inputs,
            });
        }
        self.extent = axis.y_extent(viewport, &fits);
    }

    /// Whether this kept extent was fitted from the same axis scale, viewport range, bound series
    /// versions and input dataset versions.
    fn matches(&self, reading: Reading<'_>, axis: &YAxis, viewport: &Viewport) -> bool {
        if self.scale != axis.scale || self.start != viewport.start() || self.end != viewport.end()
        {
            return false;
        }
        let mut expected_series = self.series.iter();
        let mut expected_inputs = self.inputs.iter();
        for (id, on, item) in reading.graph.series_in_pane(reading.chart, self.pane) {
            if on != self.axis {
                continue;
            }
            let Some((_, version)) = reading.series.bound_with_version(id) else {
                continue;
            };
            let expected = FittedSeries {
                id,
                version,
                inputs: item.inputs.len(),
            };
            if expected_series.next() != Some(&expected) {
                return false;
            }
            for &port in &item.inputs {
                if expected_inputs.next() != Some(&reading.graph.output_version(port)) {
                    return false;
                }
            }
        }
        expected_series.next().is_none()
    }
}

/// What changes how a measured draw sizes axis labels: the measurer's generation (which moves on
/// when fonts or display scale change) and the theme's label size, font and weight.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MeasureContext {
    generation: u64,
    label_size_bits: u32,
    font: Font,
    weight: u16,
}

impl MeasureContext {
    fn of(labels: LabelMeasure<'_>) -> Self {
        Self {
            generation: labels.measure.generation(),
            label_size_bits: labels.theme.pixels(LABEL_SIZE).to_bits(),
            font: labels.theme.font(LABEL_FONT),
            weight: labels.theme.weight(LABEL_WEIGHT),
        }
    }
}

/// What one measured frame observed for all visible axes on a side.
#[derive(Clone, Copy)]
enum SideMeasure {
    /// At least one tick measured positively; value is the stepped gutter width needed.
    Measured(f64),
    /// At least one tick was formatted, but none measured positively.
    Unmeasured,
    /// A visible axis exists on this side, but it produced no ticks on this frame (such as when
    /// panned past the data).
    NoTicks,
    /// No pane has a visible axis on this side.
    NoAxis,
}

/// Stabilized measured width of one y-axis side.
///
/// The gutter grows as soon as a wider label appears and waits [`GUTTER_SHRINK_FRAMES`] narrower
/// frames before shrinking to the widest width needed during that wait, so panning past shorter
/// labels doesn't jump the plot.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct AxisGutter {
    width: Option<f64>,
    narrower_frames: u32,
    pending_max: f64,
}

impl AxisGutter {
    /// Updates the gutter for one measured frame's observation on this side.
    fn update(&mut self, observed: SideMeasure) {
        let needed = match observed {
            SideMeasure::Measured(width) => width,
            SideMeasure::NoAxis | SideMeasure::Unmeasured => {
                *self = Self::default();
                return;
            }
            SideMeasure::NoTicks => return,
        };
        let Some(current) = self.width else {
            self.width = Some(needed);
            return;
        };
        if needed >= current {
            self.width = Some(needed);
            self.narrower_frames = 0;
            self.pending_max = 0.0;
            return;
        }
        self.narrower_frames += 1;
        self.pending_max = self.pending_max.max(needed);
        if self.narrower_frames == GUTTER_SHRINK_FRAMES {
            self.width = Some(self.pending_max);
            self.narrower_frames = 0;
            self.pending_max = 0.0;
        }
    }
}

/// Stabilized y-axis widths from the last measured draw, with the context they were measured in
/// and the theme-scaled fallback width for sides without positive label measurements.
#[derive(Clone, Debug, PartialEq)]
struct AxisWidths {
    context: Option<MeasureContext>,
    fallback: f64,
    left: AxisGutter,
    right: AxisGutter,
}

impl Default for AxisWidths {
    fn default() -> Self {
        Self {
            context: None,
            fallback: AXIS_WIDTH,
            left: AxisGutter::default(),
            right: AxisGutter::default(),
        }
    }
}

impl AxisWidths {
    /// Resets kept gutters and updates the fallback width when the measurer generation
    /// or label metrics change.
    fn sync_context(&mut self, labels: LabelMeasure<'_>) {
        let context = MeasureContext::of(labels);
        if self.context.as_ref() != Some(&context) {
            *self = Self {
                context: Some(context),
                fallback: fallback_axis_width(labels.theme.pixels(LABEL_SIZE)),
                left: AxisGutter::default(),
                right: AxisGutter::default(),
            };
        }
    }

    /// Clears stabilized side gutters while keeping the current measure context and fallback.
    fn clear_gutters(&mut self) {
        self.left = AxisGutter::default();
        self.right = AxisGutter::default();
    }
}

/// How a measured draw measures chart labels: `theme` resolves the label size and `measure` gives
/// each label's width and line metrics.
#[derive(Clone, Copy)]
struct LabelMeasure<'a> {
    theme: &'a Theme,
    measure: &'a dyn Measure,
    /// The labels this draw has measured. Leaving room for the legend can lay the same labels out
    /// twice, and shaping them is much of a draw's work.
    kept: &'a RefCell<Vec<(String, Weight, Metrics)>>,
}

impl LabelMeasure<'_> {
    /// Measures a label in the chart's label font, weight and resolved pixel size.
    fn measure(self, content: &str) -> Metrics {
        self.measure_in(content, LABEL_WEIGHT)
    }

    /// Measures a label as [`measure`](Self::measure) does, but in `weight`.
    fn measure_in(self, content: &str, weight: Weight) -> Metrics {
        let mut kept = self.kept.borrow_mut();
        if let Some((.., metrics)) = kept
            .iter()
            .find(|(known, in_weight, _)| known == content && *in_weight == weight)
        {
            return metrics.clone();
        }
        let metrics = self.measure.measure(&Run {
            content,
            size: self.theme.pixels(LABEL_SIZE),
            font: self.theme.font(LABEL_FONT),
            weight: Weight::Number(self.theme.weight(weight)),
        });
        kept.push((content.into(), weight, metrics.clone()));
        metrics
    }
}

/// One series' row in a pane's legend.
struct LegendRow {
    series: SeriesId,
    /// Whether the row has a [title](SeriesInstances::set_legend_titles), and so starts with a
    /// mark in the series' colour.
    is_titled: bool,
    /// The title's texts and then the values'.
    pieces: Vec<LegendPiece>,
    /// The paint of the mark, and of the whole row when the pieces can't be placed apart.
    paint: Paint,
}

/// One text of a legend row: the name or the detail of its title, or a value.
struct LegendPiece {
    content: String,
    paint: Paint,
    weight: Weight,
}

/// A pane's plot and axis frames in window pixels, for drawing and hit testing.
#[derive(Clone, Debug)]
pub struct DrawingPane {
    /// The pane in the chart.
    pub pane: PaneId,
    /// The clip around its plot.
    pub area: Area,
    /// The axes with a scale, in layout order. The first places new drawings.
    pub axes: Vec<(AxisId, Frame)>,
}

type Overlay<'a> =
    dyn FnMut(&ChartView, &PaneScales<'_>, &mut DrawList) -> Result<(), ChartError> + 'a;

/// What [`ChartView::draw_plot`] produced inside the plot.
struct DrawnPlot {
    kept: Vec<Kept>,
    crosshair: Option<Crosshair>,
}

/// What [`ChartView::draw_plot`] needs inside the plot: its geometry, any precomputed pane
/// scales and measured ticks, and the label measurer.
struct PlotDraw<'a> {
    plot: &'a Plot,
    prepared: Option<Vec<PreparedPane<'a>>>,
    labels: Option<LabelMeasure<'a>>,
}

/// One visible y-axis's scale and formatted ticks, with measured metrics on a measured draw.
struct AxisTicks {
    axis: AxisId,
    side: AxisSide,
    scale: YScale,
    ticks: Vec<(Tick<f64>, Option<Metrics>)>,
    /// The decimals of the labels, from [`YScale::tick_decimals`].
    decimals: u8,
}

/// One pane's y scales and value-axis ticks, computed before `plot.x` is chosen so measured label
/// widths can size the y-axes.
struct PreparedPane<'a> {
    pane: &'a Pane,
    span: Span,
    scales: Vec<(AxisId, YScale)>,
    axis_ticks: Vec<AxisTicks>,
    marks: PaneMarks,
}

/// A pane being drawn: the pane, its pixels down the plot, the plot, and the y scale of each
/// of its axes that fits something.
struct PaneScales<'a> {
    pane: &'a Pane,
    span: Span,
    plot: &'a Plot,
    scales: Vec<(AxisId, YScale)>,
}

impl PaneScales<'_> {
    fn drawing_pane(&self, x: &XScale) -> DrawingPane {
        DrawingPane {
            pane: self.pane.id,
            area: Area {
                x: self.plot.x,
                y: self.span,
            },
            axes: self
                .scales
                .iter()
                .map(|&(id, y)| (id, Frame { x: x.clone(), y }))
                .collect(),
        }
    }
}

/// What a chart reads while it draws: the graph and what its series bound.
#[derive(Clone, Copy)]
struct Reading<'a> {
    graph: &'a Graph,
    series: &'a SeriesInstances,
    /// The graph's chart being drawn.
    chart: ChartId,
}

impl<'a> Reading<'a> {
    const fn of(graph: &'a Graph, series: &'a SeriesInstances, chart: ChartId) -> Self {
        Self {
            graph,
            series,
            chart,
        }
    }
}

/// The graph and the graph's chart a view shows, for the input and the plot, which need no
/// series.
#[derive(Clone, Copy)]
struct GraphChart<'a> {
    graph: &'a Graph,
    chart: ChartId,
}

/// What [`ChartView::legend`] needs for each pane: the crosshair row to read, and the label
/// measurer when placing each legend value in its own paint.
#[derive(Clone, Copy)]
struct LegendDraw<'a> {
    crosshair: Option<Crosshair>,
    labels: Option<LabelMeasure<'a>>,
}

/// The geometry of a chart in an area: its plot's pixels, and the time scale of the range it
/// shows.
struct Plot {
    x: Span,
    y: Span,
    viewport: Viewport,
    scale: XScale,
}

/// Which way an arrow key pans the chart.
#[derive(Clone, Copy)]
enum Pan {
    Earlier,
    Later,
}

/// What a key event asks the chart to do.
#[derive(Clone, Copy)]
enum KeyAction {
    /// Show every row again (`Home`).
    Reset,
    /// Pan by one step (`ArrowLeft`, `ArrowRight`).
    Pan(Pan),
    /// Zoom around the middle (`+`, `=`, `-`) by this factor.
    Zoom(f64),
}

impl Default for ChartView {
    fn default() -> Self {
        Self::new()
    }
}

impl ChartView {
    /// A view of a chart, showing the series placed on the graph's chart that the methods that
    /// draw it name.
    #[must_use]
    pub fn new() -> Self {
        Self {
            snap: None,
            last_area: None,
            sessions: None,
            locale: Locale::default(),
            zone: ZoneOffsets::UTC,
            show_legend: true,
            legend_origin: None,
            header_width: None,
            grid_lines: GridLines::default(),
            kept_grid: None,
            #[cfg(test)]
            grids_built: 0,
            legend_rooms: Vec::new(),
            last_values: LastValues::default(),
            bar_time_left: None,
            pointer: None,
            dragged_to: None,
            fingers: Fingers::default(),
            followed: None,
            kept: Vec::new(),
            axis_fits: Vec::new(),
            #[cfg(test)]
            axis_fits_computed: 0,
            hovered: None,
            axis_widths: AxisWidths::default(),
            axis_decimals: Vec::new(),
            #[cfg(test)]
            recorded_parts: false,
        }
    }

    /// Clones the view for drawing at (0, 0), translating its pointer from window
    /// coordinates. Returns the last nonempty drawing area, if known.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "pointer coordinates are f32 pixels"
    )]
    pub fn snapshot(&self) -> (Self, Option<Area>) {
        let mut view = self.clone();
        if let (Some(area), Some(pointer)) = (self.last_area, &mut view.pointer) {
            pointer.x -= area.x.min() as f32;
            pointer.y -= area.y.min() as f32;
        }
        view.last_area = None;
        (view, self.last_area)
    }

    /// Snaps the crosshair to the main input of `series`, or with `None` to the first series
    /// of the top pane, and says whether that changed anything. While `series` isn't placed on
    /// the chart, the crosshair snaps to the first series of the top pane.
    pub fn snap_to(&mut self, series: Option<SeriesId>) -> bool {
        let changed = self.snap != series;
        self.snap = series;
        changed
    }

    /// Writes the labels in `locale` from now on, and says whether it changed. The next draw
    /// writes the axes and legends again and calls no series.
    pub fn set_locale(&mut self, locale: Locale) -> bool {
        let changed = self.locale != locale;
        self.locale = locale;
        changed
    }

    /// Shows times in `zone` from now on, and says whether it changed. The next draw writes the
    /// axes again and calls no series.
    pub fn set_zone(&mut self, zone: ZoneOffsets) -> bool {
        let changed = self.zone != zone;
        self.zone = zone;
        changed
    }

    /// Whether the chart draws each pane's top-left value legend. Defaults to `true`.
    #[must_use]
    pub const fn show_legend(&self) -> bool {
        self.show_legend
    }

    /// Shows or hides each pane's top-left value legend from now on, and says whether it changed.
    ///
    /// The next draw updates the legends and calls no series. Hiding the legend leaves
    /// [`readout`](Self::readout) and crosshair tracking unchanged.
    pub fn set_show_legend(&mut self, show: bool) -> bool {
        let changed = self.show_legend != show;
        self.show_legend = show;
        changed
    }

    /// Where the legend starts, from the top-left of the chart's area, or `None` where the
    /// chart puts it: 4 pixels into each pane's plot, at its top.
    #[must_use]
    pub const fn legend_origin(&self) -> Option<Point> {
        self.legend_origin
    }

    /// Moves the legend from now on, and says whether it changed. `origin` is measured from
    /// the top-left of the area the chart is drawn in, which the plot sits inside of: its `x`
    /// is the left edge of the legend's lines in every pane, and its `y` the top of the first
    /// line in the top pane. Lines are `size.text-xs` plus `space.small` apart, 14 pixels in the
    /// base theme. Lower panes keep their legend at the top of their plot. `None` puts it back
    /// where the chart puts it.
    ///
    /// A shell that draws over the chart's corner, such as a large price, moves the legend
    /// below what it draws (ADR 0064), and gives the width of that with
    /// [`set_header_width`](Self::set_header_width). The next draw writes the legends again and
    /// calls no series.
    pub fn set_legend_origin(&mut self, origin: Option<Point>) -> bool {
        let changed = self.legend_origin != origin;
        self.legend_origin = origin;
        changed
    }

    /// The width of the header, or `None` if the app set none.
    #[must_use]
    pub const fn header_width(&self) -> Option<f32> {
        self.header_width
    }

    /// Sets the width of the header, which is what an app draws above the legend, from the legend's
    /// left edge, and says whether it changed. `None`, the default, is for no header. So is a width
    /// that isn't finite and above 0.
    ///
    /// The last-price line starts right of the header or the legend, whichever is wider, where it
    /// would cross them; with `None`, of the legend alone. The header ends where the legend starts,
    /// and counts only while that has an [origin](Self::set_legend_origin).
    pub fn set_header_width(&mut self, width: Option<f32>) -> bool {
        let width = width.filter(|width| width.is_finite() && *width > 0.0);
        let changed = self.header_width != width;
        self.header_width = width;
        changed
    }

    /// Shows the chart on a session-time scale over `sessions`, in time order, which a calendar
    /// gives for the rows the chart has, or on a time scale again with none.
    ///
    /// Session time keeps one origin for the chart's life, so the rows a series merges into a
    /// pixel column stay together while the view pans (DESIGN §5). The first list starts at
    /// session time 0, which leaves room for older sessions in front. A later list, such as
    /// one with the older sessions of history that just loaded, keeps the session time of the
    /// first session the chart had: its origin moves back by the open time of the sessions
    /// added in front ([`Sessions::with_origin`]).
    ///
    /// # Errors
    ///
    /// A [`SessionError`] if the list isn't in time order or a session doesn't close after it
    /// opens. The chart keeps its sessions.
    pub fn set_sessions(&mut self, sessions: Vec<Session>) -> Result<(), SessionError> {
        let origin = self
            .sessions
            .as_ref()
            .and_then(|kept| origin_keeping(kept, &sessions))
            .unwrap_or(0);
        self.sessions = Some(Sessions::with_origin(sessions, origin)?);
        Ok(())
    }

    /// The chart's sessions, if it has any.
    #[must_use]
    pub fn sessions(&self) -> Option<&Sessions> {
        self.sessions
            .as_ref()
            .filter(|sessions| sessions.origin().is_some())
    }

    /// What the pointer is over, from the shapes of the last draw: a row of a series.
    #[must_use]
    pub const fn hovered(&self) -> Option<Hit> {
        self.hovered
    }

    /// The row of a series under `point`, from the shapes of the last draw, which calls no
    /// series.
    #[must_use]
    ///
    /// The nearest shape wins, and of shapes as near, the one drawn last.
    pub fn hit(&self, point: Point) -> Option<Hit> {
        let mut nearest: Option<Hit> = None;
        for kept in &self.kept {
            let series = kept.placement.series;
            for shape in kept.drawn.iter().flat_map(|drawn| &drawn.shapes) {
                let one = HitShape {
                    target: Target::Series {
                        series,
                        row: shape.row,
                    },
                    shape: shape.shape,
                };
                let Some(hit) = hit_test(&[one], point, HIT_TOLERANCE) else {
                    continue;
                };
                if nearest.is_none_or(|nearest| hit.distance <= nearest.distance) {
                    nearest = Some(hit);
                }
            }
        }
        nearest
    }

    /// Acts on `input` in a window of `size` that the chart fills, and says whether the chart
    /// changed, so the window should draw it again. `chart` is the graph's chart's id with its
    /// state in the layout, as [`ChartLayout::charts`](achart_view::ChartLayout::charts) gives
    /// them, and a pan, a zoom or Home sets its range.
    ///
    /// # Errors
    ///
    /// [`ChartError::Scale`] if the visible range can't be mapped onto the window.
    pub fn input(
        &mut self,
        graph: &Graph,
        chart: (ChartId, &mut Chart),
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
        (id, chart): (ChartId, &mut Chart),
        input: &Input,
        area: Area,
    ) -> Result<bool, ChartError> {
        let plot = self.plot_pixels(area, chart.panes.panes());
        let shown = self.shown(graph, (id, chart), plot.0);
        let mut moved = shown;
        let redraw = match input {
            Input::Pointer(event) => self.pointer_event(&mut moved, event, plot)?,
            Input::Wheel(event) => self.wheel(&mut moved, event, plot)?,
            Input::Touch(event) => self.touch(&mut moved, event, plot)?,
            Input::Key(event) => match key_action(event) {
                None => false,
                Some(KeyAction::Reset) => {
                    let before = mem::take(&mut chart.range);
                    return Ok(before != ChartRange::All);
                }
                Some(KeyAction::Pan(direction)) => self.pan_by_step(&mut moved, direction),
                Some(KeyAction::Zoom(factor)) => self.zoom_centered(&mut moved, factor),
            },
        };
        // A click moves nothing, so a chart that shows every row keeps doing so.
        if moved != shown
            && let Some(moved) = moved
        {
            chart.range = match self.following(graph, (id, chart), &moved, plot.0) {
                Some(latest) => ChartRange::Latest(latest),
                None => ChartRange::Fixed(moved),
            };
        }
        Ok(redraw)
    }

    /// The range of times `chart`, the graph's chart's id with its state in the layout, shows
    /// when it is drawn in `area`, or `None` if it has no rows. A host reads it to
    /// [load older rows](Viewport::older_rows_wanted).
    #[must_use]
    pub fn viewport(
        &self,
        graph: &Graph,
        chart: (ChartId, &Chart),
        area: Area,
    ) -> Option<Viewport> {
        let (x, _) = self.plot_pixels(area, chart.1.panes.panes());
        self.shown(graph, chart, x)
    }

    /// The area the chart was last drawn in, or `None` before its first draw. An area with no
    /// width or height doesn't count.
    #[must_use]
    pub const fn last_area(&self) -> Option<Area> {
        self.last_area
    }

    /// The range of times `chart` shows on a plot across `x`. A chart of the newest rows shows
    /// every row until the series it measures its bars by has two rows.
    fn shown(&self, graph: &Graph, (id, chart): (ChartId, &Chart), x: Span) -> Option<Viewport> {
        let graph_chart = GraphChart { graph, chart: id };
        let latest = match chart.range {
            ChartRange::All => None,
            ChartRange::Fixed(viewport) => return Some(viewport),
            ChartRange::Latest(latest) => self
                .bar_times(graph_chart, chart)
                .and_then(|times| latest.viewport(times, x.end - x.start, self.sessions())),
        };
        latest.or_else(|| every_row(graph_chart))
    }

    /// The range that keeps showing `viewport` and follows new rows, or `None` if the newest row
    /// is outside it.
    fn following(
        &self,
        graph: &Graph,
        (id, chart): (ChartId, &Chart),
        viewport: &Viewport,
        x: Span,
    ) -> Option<Latest> {
        let times = self.bar_times(GraphChart { graph, chart: id }, chart)?;
        Latest::showing(viewport, times, x.end - x.start, self.sessions())
    }

    /// The rows that say which is the newest and how wide a bar is: those of the series the
    /// crosshair snaps to.
    fn bar_times<'g>(&self, graph_chart: GraphChart<'g>, chart: &Chart) -> Option<&'g [Timestamp]> {
        let (_, series) = self.snapped(graph_chart, chart)?;
        main_times(graph_chart.graph, series)
    }

    /// The draw list for `chart`, the graph's chart's id with its state in the layout, in a
    /// window of `size` that it fills: the background, the grid, each pane's series in a clip to
    /// the pane, the line and the tags of the last values, the lines between panes, the axes'
    /// labels, the crosshair and each pane's legend.
    ///
    /// The background lets a host draw a chart in a theme of
    /// its own, whose background differs from the window's (ADR 0060).
    ///
    /// `series` runs the graph's series; the host calls its
    /// [`before_frame`](SeriesInstances::before_frame) first. A series is drawn only when its
    /// frame, rows or settings changed since this view last drew it, and its last list is
    /// drawn otherwise. A series that isn't bound, whose outputs don't fit, or one of whose
    /// inputs has no rows, draws nothing. A window too small for the margins, or with no
    /// visible rows, gets only the background, plus the legends when
    /// [`show_legend`](Self::show_legend) is true.
    ///
    /// # Errors
    ///
    /// [`ChartError::Scale`] if the visible range can't be mapped onto the window.
    pub fn draw(
        &mut self,
        graph: &Graph,
        series: &mut SeriesInstances,
        chart: (ChartId, &Chart),
        size: Size,
    ) -> Result<Vec<Command>, ChartError> {
        self.draw_in(graph, series, chart, size.area())
    }

    /// The draw list for `chart` in `area` of a window, as [`draw`](Self::draw) gives it.
    ///
    /// While the pointer is elsewhere and the chart [follows](Self::follow) a time, it draws
    /// a vertical line on its last row at or before that time, and its legends read that row.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn draw_in(
        &mut self,
        graph: &Graph,
        series: &mut SeriesInstances,
        chart: (ChartId, &Chart),
        area: Area,
    ) -> Result<Vec<Command>, ChartError> {
        let mut out = DrawList::drawing();
        self.draw_frame((graph, series), chart, (area, None), (None, &mut out))?;
        Ok(out.commands)
    }

    /// As [`draw`](Self::draw), measuring axis and legend text through `measure` in `theme`'s
    /// label size so y-axis widths, label positions and per-value legend paints follow the
    /// frontend's fonts (ADR 0068).
    ///
    /// Each y-axis gutter rounds up to an 8-pixel step, grows at once when a wider label appears,
    /// and waits 30 consecutive narrower frames before shrinking so panning doesn't jump the plot.
    /// Changing label size, font, weight or `measure.generation()` re-fits the gutters at once.
    /// Without measurable labels on a side, the gutter falls back to 56 pixels scaled with the
    /// theme's `size.text-xs` (at least 24 pixels).
    ///
    /// The view remembers the stabilized axis widths so subsequent [`input`](Self::input),
    /// [`crosshair_time`](Self::crosshair_time) and [`point_at`](Self::point_at) calls line up
    /// with the plot that was drawn.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn draw_measured(
        &mut self,
        (graph, series): (&Graph, &mut SeriesInstances),
        chart: (ChartId, &Chart),
        size: Size,
        (theme, measure): (&Theme, &dyn Measure),
    ) -> Result<Vec<Command>, ChartError> {
        self.draw_in_measured((graph, series), chart, size.area(), (theme, measure))
    }

    /// As [`draw_measured`](Self::draw_measured), drawing in `area` of a window instead of filling
    /// it.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn draw_in_measured(
        &mut self,
        (graph, series): (&Graph, &mut SeriesInstances),
        chart: (ChartId, &Chart),
        area: Area,
        (theme, measure): (&Theme, &dyn Measure),
    ) -> Result<Vec<Command>, ChartError> {
        let kept = RefCell::default();
        let labels = LabelMeasure {
            theme,
            measure,
            kept: &kept,
        };
        let mut out = DrawList::drawing();
        self.draw_frame(
            (graph, series),
            chart,
            (area, Some(labels)),
            (None, &mut out),
        )?;
        Ok(out.commands)
    }

    /// As [`draw_in_measured`](Self::draw_in_measured), clipping each pane's overlay above
    /// its series and below the crosshair and legends. Session frames cover the loaded rows
    /// so a tool can map anchors outside the visible range.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn draw_with_overlays(
        &mut self,
        sources: (&Graph, &mut SeriesInstances),
        (id, chart, area): (ChartId, &Chart, Area),
        (theme, measure): (&Theme, &dyn Measure),
        overlay: &mut dyn FnMut(DrawingPane) -> Vec<Command>,
    ) -> Result<Vec<Command>, ChartError> {
        let kept = RefCell::default();
        let labels = LabelMeasure {
            theme,
            measure,
            kept: &kept,
        };
        let mut out = DrawList::drawing();
        // Keep frame construction in the callback so hosts without drawing tools, including
        // the lite web build, don't link it. All panes share the same horizontal scale.
        let graph_chart = GraphChart {
            graph: sources.0,
            chart: id,
        };
        let mut scale = None;
        let mut draw = |view: &ChartView, pane: &PaneScales<'_>, out: &mut DrawList| {
            let x = match &scale {
                Some(x) => x,
                None => scale.insert(view.drawing_scale(graph_chart, pane.plot)?),
            };
            let commands = overlay(pane.drawing_pane(x));
            if !commands.is_empty() {
                out.commands.push(clip(pane.plot.x, pane.span, commands));
            }
            Ok(())
        };
        self.draw_frame(
            sources,
            (id, chart),
            (area, Some(labels)),
            (Some(&mut draw), &mut out),
        )?;
        Ok(out.commands)
    }

    /// Builds the draw list for `chart` in `area` into `list`, optionally measuring axis labels
    /// through `labels`, and marks each part in it if `list` records parts.
    fn draw_frame(
        &mut self,
        (graph, series): (&Graph, &mut SeriesInstances),
        (id, chart): (ChartId, &Chart),
        (area, labels): (Area, Option<LabelMeasure<'_>>),
        (overlay, out): (Option<&mut Overlay<'_>>, &mut DrawList),
    ) -> Result<(), ChartError> {
        let panes = chart.panes.panes();
        if area.x.max() > area.x.min() && area.y.max() > area.y.min() {
            self.last_area = Some(area);
        }
        // Laying out the axes fills it again, if there is a plot.
        self.axis_decimals.clear();
        let prepared = self.prepare_measured(Reading::of(graph, series, id), chart, area, labels);
        let pixels = self.plot_pixels(area, panes);
        #[cfg(test)]
        {
            self.recorded_parts = out.records_parts();
        }
        out.mark(Part::Background);
        out.commands.push(background(area));
        let mut last = mem::take(&mut self.kept);
        let plot = self.plot(graph, (id, chart), pixels)?;
        let (kept, crosshair) = if let Some(plot) = &plot {
            let plot_draw = PlotDraw {
                plot,
                prepared,
                labels,
            };
            let drawn = self.draw_plot(
                (graph, series),
                (id, chart),
                plot_draw,
                (&mut last, overlay, out),
            )?;
            (drawn.kept, drawn.crosshair)
        } else {
            (Vec::new(), None)
        };
        self.kept = kept;
        if !self.show_legend {
            return Ok(());
        }
        let legend = LegendDraw { crosshair, labels };
        let reading = Reading::of(graph, series, id);
        let spans = chart.panes.pane_spans(pixels.1);
        for (index, (pane, span)) in panes.iter().zip(spans).enumerate() {
            let corner = point(pixels.0.start, span.min());
            let first = self.legend_start(area, corner, index);
            self.legend(reading, (pane.id, first), legend, out);
        }
        Ok(())
    }

    /// Where the legend of the pane at `index`, whose plot starts at `corner`, starts in `area`.
    fn legend_start(&self, area: Area, corner: Point, index: usize) -> Point {
        match self.legend_origin {
            None => Point::new(corner.x + LEGEND_INSET, corner.y),
            // Only the top pane's legend moves down: what a shell draws over the corner sits in
            // the top pane.
            Some(origin) => {
                let area_corner = point(area.x.min(), area.y.min());
                let top = if index == 0 {
                    area_corner.y + origin.y
                } else {
                    corner.y
                };
                Point::new(area_corner.x + origin.x, top)
            }
        }
    }

    /// Computes pane y-scales and measures y-axis tick labels before `plot.x` is laid out,
    /// updating `self.axis_widths` from the widest labels or resetting them when unmeasured or
    /// without rows.
    fn prepare_measured<'a>(
        &mut self,
        reading: Reading<'_>,
        chart: &'a Chart,
        area: Area,
        labels: Option<LabelMeasure<'_>>,
    ) -> Option<Vec<PreparedPane<'a>>> {
        let Some(labels) = labels else {
            self.axis_widths = AxisWidths::default();
            return None;
        };
        self.axis_widths.sync_context(labels);
        let panes = chart.panes.panes();
        let mut prepared = None;
        // Under `ChartRange::Latest` the plot's width sets which bars show, their labels set the
        // gutters, and the gutters set the plot's width. So lay out again until the width holds.
        for _ in 0..MAX_LAYOUT_PASSES {
            let (x, y) = self.plot_pixels(area, panes);
            let Some(viewport) = self.shown(reading.graph, (reading.chart, chart), x) else {
                self.axis_widths.clear_gutters();
                return None;
            };
            if y.end <= y.start {
                return None;
            }
            let measured = Some((labels, area));
            let laid_out = self.prepare_panes(reading, chart, (y, &viewport), measured);
            let (left, right) = side_measures(&laid_out);
            self.axis_widths.left.update(left);
            self.axis_widths.right.update(right);
            prepared = Some(laid_out);
            let settled = self.plot_pixels(area, panes).0 == x;
            if settled || !matches!(chart.range, ChartRange::Latest(_)) {
                break;
            }
        }
        prepared
    }

    /// Draws the grid, panes, value labels, dividers, time labels and crosshair inside `draw.plot`.
    fn draw_plot(
        &mut self,
        (graph, series): (&Graph, &mut SeriesInstances),
        (id, chart): (ChartId, &Chart),
        draw: PlotDraw<'_>,
        (last, mut overlay, out): (&mut Vec<Kept>, Option<&mut Overlay<'_>>, &mut DrawList),
    ) -> Result<DrawnPlot, ChartError> {
        let PlotDraw {
            plot,
            prepared,
            labels,
        } = draw;
        let graph_chart = GraphChart { graph, chart: id };
        let panes = chart.panes.panes();
        let mut prepared = prepared.unwrap_or_else(|| {
            let reading = Reading::of(graph, series, id);
            self.prepare_panes(reading, chart, (plot.y, &plot.viewport), None)
        });
        let columns = AxisColumns {
            left: self.axis_side_width(panes, AxisSide::Left),
            right: self.axis_side_width(panes, AxisSide::Right),
        };
        let theme = labels.map(|labels| labels.theme);
        let time_ticks = self.time_ticks(plot);
        out.mark(Part::Grid);
        out.commands.extend(self.grid(plot, &time_ticks, &prepared));
        let mut kept = Vec::new();
        let mut tags = Vec::new();
        for pane in &mut prepared {
            let shown = PaneScales {
                pane: pane.pane,
                span: pane.span,
                plot,
                scales: mem::take(&mut pane.scales),
            };
            kept.extend(self.draw_pane(graph_chart, series, (last, out), &shown)?);
            if let Some(line) = &pane.marks.price_line {
                out.mark(Part::LastPriceLine(line.series));
                let after_legend =
                    labels.and_then(|labels| self.right_of_legend(pane.pane.id, line.y, labels));
                out.commands.extend(line.command(plot, after_legend));
            }
            if let Some(draw) = overlay.as_deref_mut() {
                draw(self, &shown, out)?;
            }
            tags.append(&mut pane.marks.tags);
        }
        let spans = chart.panes.pane_spans(plot.y);
        labels_and_tags((prepared, tags), (plot, &columns, &spans), theme, out);
        out.mark(Part::PaneDividers);
        out.commands.extend(pane_dividers(
            (plot.x.min() - columns.left, plot.x.max() + columns.right),
            &spans,
        ));
        out.mark(Part::TimeLabels);
        out.commands.extend(time_labels(time_ticks, plot, labels));
        let crosshair = self.crosshair(graph_chart, chart, plot);
        // The crosshair follows the pointer, so it lies under every point a user inspects and
        // would hide what they point at. An inspect draw leaves it out.
        if let Some(crosshair) = crosshair.filter(|_| !out.records_parts()) {
            out.commands
                .push(crosshair_lines(plot, crosshair.time, self.pointer));
        }
        Ok(DrawnPlot { kept, crosshair })
    }

    fn drawing_scale(&self, chart: GraphChart<'_>, plot: &Plot) -> Result<XScale, ChartError> {
        if let Some(sessions) = self.sessions()
            && let Some(rows) = every_row(chart)
        {
            let from = rows.start().min(plot.viewport.start());
            let to = rows.end().max(plot.viewport.end());
            return Ok(XScale::Session(
                plot.viewport
                    .session_scale(sessions.between(from, to), plot.x)?,
            ));
        }
        Ok(plot.scale.clone())
    }

    /// Computes each pane's y scales and formatted value-axis ticks. With a measurer and the
    /// chart's area it measures each label and leaves room for the legend.
    fn prepare_panes<'a>(
        &mut self,
        reading: Reading<'_>,
        chart: &'a Chart,
        (plot_y, viewport): (Span, &Viewport),
        measured: Option<(LabelMeasure<'_>, Area)>,
    ) -> Vec<PreparedPane<'a>> {
        let labels = measured.map(|(labels, _)| labels);
        let panes = chart.panes.panes();
        let spans = chart.panes.pane_spans(plot_y);
        // The main series is main in the top pane alone, which the loop starts with.
        let mut main = main_series(reading, panes).map(|main| main.id);
        let top_main = main;
        let mut used = 0;
        let mut prepared = Vec::with_capacity(panes.len());
        self.axis_decimals.clear();
        self.legend_rooms.clear();
        for (pane, span) in panes.iter().zip(spans) {
            let scales = self.pane_y_scales(reading, (pane, span), viewport, &mut used);
            let axis_ticks = self.pane_axis_ticks(reading, pane, &scales, labels);
            self.keep_decimals(pane.id, &axis_ticks);
            let marks = self.pane_marks((reading, main.take()), (pane, span), &scales, labels);
            prepared.push(PreparedPane {
                pane,
                span,
                scales,
                axis_ticks,
                marks,
            });
        }
        if let Some((labels, area)) = measured {
            self.leave_legend_room(
                (reading, top_main),
                (area, plot_y, viewport),
                labels,
                (&mut prepared, &mut used),
            );
        }
        self.axis_fits.truncate(used);
        prepared
    }

    /// The y scale of each axis of `pane` that fits something in `viewport`, across vertical
    /// pixel span `span`, reusing matching auto-fitted spans in `self.axis_fits` and compacting
    /// active entries into `self.axis_fits[..*used]`.
    fn pane_y_scales(
        &mut self,
        reading: Reading<'_>,
        (pane, span): (&Pane, Span),
        viewport: &Viewport,
        used: &mut usize,
    ) -> Vec<(AxisId, YScale)> {
        let mut scales = Vec::with_capacity(pane.axes.len());
        for axis in &pane.axes {
            let values = match axis.y {
                YRange::Fixed(fixed) => Some(fixed),
                YRange::Auto => self
                    .auto_axis_extent(reading, (pane.id, axis), viewport, used)
                    .map(Span::widened),
            };
            if let Some(scale) =
                values.and_then(|values| scale_for_span(axis.scale, values, axis.pixels(span)))
            {
                scales.push((axis.id, scale));
            }
        }
        scales
    }

    /// Reuses a matching kept auto-fit extent for `axis` in `self.axis_fits[*used..]`, or refits it
    /// in place and advances `*used`.
    fn auto_axis_extent(
        &mut self,
        reading: Reading<'_>,
        (pane, axis): (PaneId, &YAxis),
        viewport: &Viewport,
        used: &mut usize,
    ) -> Option<Span> {
        let slot = *used;
        *used += 1;
        let extent = if let Some(offset) = self
            .axis_fits
            .get(slot..)
            .and_then(|rest| rest.iter().position(|kept| kept.is_axis(pane, axis.id)))
        {
            if offset != 0 {
                self.axis_fits.swap(slot, slot + offset);
            }
            let kept = self.axis_fits.get_mut(slot)?;
            if kept.matches(reading, axis, viewport) {
                return kept.extent;
            }
            kept.refit(reading, axis, viewport);
            kept.extent
        } else {
            let kept = KeptAxisFit::fit(reading, pane, axis, viewport);
            let extent = kept.extent;
            let last = self.axis_fits.len();
            self.axis_fits.push(kept);
            // Move any unvisited entry at `slot` past `*used` so later panes can still match
            // it without per-frame allocation.
            if slot != last {
                self.axis_fits.swap(slot, last);
            }
            extent
        };
        #[cfg(test)]
        {
            self.axis_fits_computed += 1;
        }
        extent
    }

    /// The kept auto-fit for `axis` if it still matches `reading` and `viewport`.
    fn cached_axis_fit(
        &self,
        reading: Reading<'_>,
        pane: PaneId,
        axis: &YAxis,
        viewport: &Viewport,
    ) -> Option<&KeptAxisFit> {
        self.axis_fits
            .iter()
            .find(|kept| kept.is_axis(pane, axis.id) && kept.matches(reading, axis, viewport))
    }

    /// The y scale for `axis` in `pane`, reusing a cached auto-fit span when valid.
    ///
    /// `span` is the whole pane's pixels; the axis's margins are taken off here.
    fn axis_y_scale(
        &self,
        reading: Reading<'_>,
        (pane, axis): (PaneId, &YAxis),
        (span, viewport): (Span, &Viewport),
    ) -> Option<YScale> {
        let values = match axis.y {
            YRange::Fixed(fixed) => Some(fixed),
            YRange::Auto => {
                let fitted = self.fitted_extent(reading, (pane, axis), viewport)?;
                let highest = self
                    .under_legend(pane, viewport)
                    .and_then(|under| self.fitted_extent(reading, (pane, axis), &under))
                    .map(|extent| extent.end);
                let values = fitted.widened();
                Some(self.with_legend_room((pane, axis), (values, highest), axis.pixels(span)))
            }
        }?;
        scale_for_span(axis.scale, values, axis.pixels(span))
    }

    /// The lowest to the highest value `axis` of `pane` fits over `viewport`, from the last draw's
    /// fits if they have it.
    fn fitted_extent(
        &self,
        reading: Reading<'_>,
        (pane, axis): (PaneId, &YAxis),
        viewport: &Viewport,
    ) -> Option<Span> {
        match self.cached_axis_fit(reading, pane, axis, viewport) {
            Some(kept) => kept.extent,
            None => KeptAxisFit::fit(reading, pane, axis, viewport).extent,
        }
    }

    /// Keeps the decimals of the labels of `pane`'s axes, for [`axis_decimals`](Self::axis_decimals).
    fn keep_decimals(&mut self, pane: PaneId, axis_ticks: &[AxisTicks]) {
        self.axis_decimals.retain(|&(on_pane, ..)| on_pane != pane);
        for ticks in axis_ticks {
            self.axis_decimals.push((pane, ticks.axis, ticks.decimals));
        }
    }

    /// The decimals of the tick labels of `axis` in `pane` on the last draw, or 0 if the axis
    /// was hidden or fitted nothing. A legend or readout value from a series on the axis shows
    /// at least this many, so it never reads coarser than the axis.
    fn axis_decimals(&self, pane: PaneId, axis: AxisId) -> u8 {
        self.axis_decimals
            .iter()
            .find(|&&(on_pane, on_axis, _)| on_pane == pane && on_axis == axis)
            .map_or(0, |&(_, _, decimals)| decimals)
    }

    /// Formatted value-axis ticks for each visible axis of `pane`, measured when `labels` is
    /// given.
    fn pane_axis_ticks(
        &self,
        reading: Reading<'_>,
        pane: &Pane,
        scales: &[(AxisId, YScale)],
        labels: Option<LabelMeasure<'_>>,
    ) -> Vec<AxisTicks> {
        let mut out = Vec::new();
        for axis in &pane.axes {
            if axis.side == AxisSide::Hidden {
                continue;
            }
            let Some(scale) = scale_of(scales, axis.id) else {
                continue;
            };
            let target = value_tick_target(scale.pixels());
            let format = Self::axis_format(reading, pane.id, axis.id);
            let raw = scale.ticks(target, &self.locale, &format);
            let mut ticks = Vec::with_capacity(raw.len());
            for tick in raw {
                ticks.push(measure_tick(tick, labels));
            }
            out.push(AxisTicks {
                axis: axis.id,
                side: axis.side,
                scale,
                ticks,
                decimals: scale.tick_decimals(target, &format),
            });
        }
        out
    }

    /// The width reserved on `wanted` side of the plot: [`MARGIN`] without a visible axis on that
    /// side, or the stabilized measured width (falling back to the theme-scaled [`AXIS_WIDTH`])
    /// with one.
    fn axis_side_width(&self, panes: &[Pane], wanted: AxisSide) -> f64 {
        if !has_axis(panes, wanted) {
            return MARGIN;
        }
        let measured = match wanted {
            AxisSide::Left => self.axis_widths.left.width,
            AxisSide::Right => self.axis_widths.right.width,
            AxisSide::Hidden => None,
        };
        measured.unwrap_or(self.axis_widths.fallback)
    }

    /// The plot's pixels across and down in `area`: inside the margins, and the room for the
    /// labels of the axes on each side.
    fn plot_pixels(&self, area: Area, panes: &[Pane]) -> (Span, Span) {
        (
            Span::new(
                area.x.min() + self.axis_side_width(panes, AxisSide::Left),
                area.x.max() - self.axis_side_width(panes, AxisSide::Right),
            ),
            Span::new(area.y.min() + MARGIN, area.y.max() - MARGIN),
        )
    }

    /// The time of the crosshair under the pointer, when `chart`, the graph's chart's id with its
    /// state in the layout, is drawn in `area`, or `None`
    /// while the pointer is off the plot. Charts linked to this one [follow](Self::follow) it.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn crosshair_time(
        &self,
        graph: &Graph,
        (id, chart): (ChartId, &Chart),
        area: Area,
    ) -> Result<Option<Timestamp>, ChartError> {
        if self.pointer.is_none() {
            return Ok(None);
        }
        let graph_chart = GraphChart { graph, chart: id };
        let pixels = self.plot_pixels(area, chart.panes.panes());
        let Some(plot) = self.plot(graph, (id, chart), pixels)? else {
            return Ok(None);
        };
        Ok(self
            .crosshair(graph_chart, chart, &plot)
            .map(|crosshair| crosshair.time))
    }

    /// What lies under `point` on the chart drawn in `area`: the time the crosshair snaps to, the
    /// pane, and the value on that pane's first axis that has a scale. `None` when the point is
    /// off the plot or the chart has no rows. A host reads it for a click.
    ///
    /// `chart` is the graph's chart's id with its state in the layout. The axes fit what the
    /// series bound, so `series` must have run
    /// [`before_frame`](SeriesInstances::before_frame) for the graph as it is.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn point_at(
        &self,
        (graph, series): (&Graph, &SeriesInstances),
        (id, chart): (ChartId, &Chart),
        area: Area,
        point: Point,
    ) -> Result<Option<PlotPoint>, ChartError> {
        let graph_chart = GraphChart { graph, chart: id };
        let pixels = self.plot_pixels(area, chart.panes.panes());
        let Some(plot) = self.plot(graph, (id, chart), pixels)? else {
            return Ok(None);
        };
        let (px, py) = (f64::from(point.x), f64::from(point.y));
        // `contains` is false for NaN.
        if !(plot.x.min()..=plot.x.max()).contains(&px) {
            return Ok(None);
        }
        let Some((pane, span)) = pane_under(chart, py, plot.y) else {
            return Ok(None);
        };
        let reading = Reading::of(graph, series, id);
        let value = pane
            .axes
            .iter()
            .find_map(|axis| self.axis_y_scale(reading, (pane.id, axis), (span, &plot.viewport)))
            .map(|scale| scale.value_at(py))
            // Far into a margin, a wide log axis has values past the largest `f64`.
            .filter(|value| value.is_finite());
        let under = plot.scale.time_at(px);
        let time = self
            .snapped(graph_chart, chart)
            .and_then(|(_, snapped)| main_times(graph, snapped))
            .and_then(|times| {
                let x = plot.viewport.x_scale(plot.x).ok()?;
                Crosshair::at_time(&x, under, times, Snap::ToRow)
            })
            .map_or(under, |crosshair| crosshair.time);
        Ok(Some(PlotPoint {
            time,
            pane: pane.id,
            value,
        }))
    }

    /// What a shell's corner readout shows for `chart`: the first series' value and its change
    /// since a reference: the previous session's close, a day before or the row before.
    ///
    /// The value is the [`Bound::main_value`] of the first series of the first pane that has a
    /// legend, such as a candle's close. It is read at the crosshair, or at the last row without
    /// one. It is written as the legend writes it, with the column's decimals (ADR 0076) and at
    /// least the decimals its axis showed on the last draw; the change's amount takes the same
    /// format.
    ///
    /// `chart` is the graph's chart's id with its state in the layout, drawn in `area`
    /// (ADR 0064). `None` if no series of the first pane has a legend.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn readout(
        &self,
        (graph, series): (&Graph, &SeriesInstances),
        (id, chart): (ChartId, &Chart),
        area: Area,
    ) -> Result<Option<Readout>, ChartError> {
        let graph_chart = GraphChart { graph, chart: id };
        let panes = chart.panes.panes();
        let reading = Reading::of(graph, series, id);
        let Some(main) = main_series(reading, panes) else {
            return Ok(None);
        };
        let plot = self.plot(graph, (id, chart), self.plot_pixels(area, panes))?;
        let crosshair = plot
            .as_ref()
            .and_then(|plot| self.crosshair(graph_chart, chart, plot));
        let min_decimals = self.axis_decimals(main.pane, main.axis);
        let readout = main
            .placed
            .inputs
            .get(main.value.input)
            .and_then(|&port| graph.output(port))
            .map_or_else(
                || {
                    Readout::new(
                        &self.locale,
                        (None, None),
                        ChangeSince::Bar,
                        &NumberFormat::default(),
                    )
                },
                |dataset| self.readout_of(dataset, &main.value.column, (crosshair, min_decimals)),
            );
        Ok(Some(readout))
    }

    /// `column` of `dataset` at the crosshair's row, or at the last row without a crosshair,
    /// with its change since the reference [`change_reference`](Self::change_reference) picks,
    /// written as [`value_text`](Self::value_text) writes the value.
    fn readout_of(
        &self,
        dataset: &Dataset,
        column: &str,
        (crosshair, min_decimals): (Option<Crosshair>, u8),
    ) -> Readout {
        let times = time_key(dataset).unwrap_or_default();
        // The crosshair's row in this dataset, as `Crosshair::values_as_of` finds it.
        let row = match crosshair {
            Some(crosshair) => crosshair
                .row_time
                .and_then(|time| times.partition_point(|&key| key <= time).checked_sub(1)),
            None => times.len().checked_sub(1),
        };
        let value_at = |row: Option<usize>| {
            // `values` reads only the row; the line's time doesn't matter here.
            let at = Crosshair {
                time: Timestamp(0),
                row,
                row_time: row.and_then(|row| times.get(row)).copied(),
            };
            at.values(dataset, &[column]).first().copied().flatten()
        };
        let (reference, since) = row
            .and_then(|row| times.get(row))
            .map_or((None, ChangeSince::Bar), |&time| {
                self.change_reference(times, time)
            });
        let format = value_format(dataset, column, min_decimals);
        Readout::new(
            &self.locale,
            (value_at(row), value_at(reference)),
            since,
            &format,
        )
    }

    /// The row of `times` a readout at `time` measures its change from, and which kind of
    /// reference it is (ADR 0064).
    ///
    /// With sessions it is the last row before the open of the session `time` is in, labelled
    /// [`SessionClose`](ChangeSince::SessionClose) only when that row is in the session before
    /// or the gap after it. Without, it is the last row at or before 24 hours before `time`,
    /// labelled [`Day`](ChangeSince::Day) only when it is under two days older than `time`.
    /// Otherwise, as on weekly bars, across a gap in the data, after a session with no rows, in
    /// the first session of the data or after the last session the chart was given, it is the
    /// row before `time`, or `None`, labelled [`Bar`](ChangeSince::Bar).
    fn change_reference(
        &self,
        times: &[Timestamp],
        time: Timestamp,
    ) -> (Option<usize>, ChangeSince) {
        // The last row keyed before `before`, so a second row of the same time, as a revised
        // bar can leave, doesn't count.
        let last_before = |before: i64| times.partition_point(|&key| key.0 < before).checked_sub(1);
        let row_time = |row: usize| times.get(row).map(|key| key.0);
        let reference = match self.sessions() {
            Some(sessions) => session_reference(sessions, time, last_before, row_time),
            None => day_reference(time, last_before, row_time),
        };
        reference.unwrap_or((last_before(time.0), ChangeSince::Bar))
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
        self.hovered = None;
    }

    /// Adds the clipped draw list of each series in `pane` to `list`, and returns what each
    /// placement drew, taking from `last` what each drew last.
    fn draw_pane(
        &self,
        graph_chart: GraphChart<'_>,
        series: &mut SeriesInstances,
        (last, out): (&mut Vec<Kept>, &mut DrawList),
        pane: &PaneScales<'_>,
    ) -> Result<Vec<Kept>, ChartError> {
        let GraphChart { graph, chart } = graph_chart;
        let mut kept = Vec::new();
        for (id, axis, placed) in graph.series_in_pane(chart, pane.pane.id) {
            let Some(y) = scale_of(&pane.scales, axis) else {
                continue;
            };
            let Some(frame) = self.frame(graph, placed, pane.plot, y)? else {
                continue;
            };
            let placement = Placed {
                series: id,
                pane: pane.pane.id,
                axis,
            };
            let Some(one) = draw_placement(graph, series, last, placement, frame) else {
                continue;
            };
            if let Some(drawn) = &one.drawn {
                out.mark(Part::Series(id));
                out.commands
                    .push(clip(pane.plot.x, pane.span, drawn.commands.clone()));
            }
            kept.push(one);
        }
        Ok(kept)
    }

    /// The frame `placed` draws on with the y scale `y`: the chart's time scale, or a
    /// session-time scale with the sessions from its main input's last row before the visible
    /// range to its first row after it (ADR 0065). `None` if it shows no open time.
    fn frame(
        &self,
        graph: &Graph,
        placed: &Series,
        plot: &Plot,
        y: YScale,
    ) -> Result<Option<Frame>, ChartError> {
        let Some(sessions) = self.sessions() else {
            return Ok(Some(Frame {
                x: plot.scale.clone(),
                y,
            }));
        };
        let viewport = &plot.viewport;
        let (mut from, mut to) = (viewport.start(), viewport.end());
        if let Some(times) = main_times(graph, placed) {
            let rows = viewport.visible_rows(times);
            let before = rows.start.checked_sub(1).and_then(|row| times.get(row));
            from = before.copied().unwrap_or(from).min(from);
            to = times.get(rows.end).copied().unwrap_or(to).max(to);
        }
        let x = session_scale(viewport, sessions.between(from, to), plot.x)?;
        Ok(x.map(|x| Frame { x, y }))
    }

    /// The format of the first column the first series on `axis` fits, so a price axis shows
    /// the price's tick size.
    fn axis_format(reading: Reading<'_>, pane: PaneId, axis: AxisId) -> NumberFormat {
        let Reading {
            graph,
            series,
            chart,
        } = reading;
        for (id, on, placed) in graph.series_in_pane(chart, pane) {
            if on != axis {
                continue;
            }
            let Some(bound) = series.bound(id) else {
                continue;
            };
            let Some(column) = bound.fit.columns.first() else {
                continue;
            };
            let Some(&port) = placed.inputs.get(column.input) else {
                continue;
            };
            let Some(dataset) = graph.output(port) else {
                continue;
            };
            if let Some(meta) = dataset.column(&column.column) {
                return NumberFormat::of(&meta.meta);
            }
        }
        NumberFormat::default()
    }

    /// The ticks of the time axis, which the labels and the grid's vertical lines share.
    fn time_ticks(&self, plot: &Plot) -> Vec<Tick<Timestamp>> {
        let target = ticks_for(plot.x.max() - plot.x.min(), TIME_TICK_SPACING);
        match &plot.scale {
            XScale::Time(scale) => scale.ticks(target, &self.zone, &self.locale),
            XScale::Session(scale) => scale.ticks(target, &self.zone, &self.locale),
        }
    }

    /// One line of legend for each series in the pane, the first with its top-left corner at
    /// `first`: the values its Bind declared, at the crosshair, or their last values without one.
    ///
    /// A series with a [title](SeriesInstances::set_legend_titles) has a mark in its colour, then
    /// the name and the detail, before its values. On a measured draw each of these pieces has its
    /// own paint, with the name in `weight.label`, and they are spaced by the measured width of
    /// [`LEGEND_SEPARATOR`]. Without a measurer, or when the measurer gives no positive finite
    /// width, the pieces are one text in the paint of the first value, or of the main one after a
    /// title.
    ///
    /// Each row has a see-through backing where an axis can't keep its bars from under the legend.
    fn legend(
        &self,
        reading: Reading<'_>,
        (pane, first): (PaneId, Point),
        draw: LegendDraw<'_>,
        out: &mut DrawList,
    ) {
        let line = legend_line(draw.labels);
        let backing = draw.labels.zip(self.backing_width(pane));
        let mut origin = Point::new(first.x, first.y + line * LEGEND_ASCENT);
        for row in self.legend_rows(reading, pane, (draw.crosshair, 0)) {
            out.mark(Part::Legend(row.series));
            if let Some((labels, width)) = backing {
                let top = origin.y - line * LEGEND_ASCENT;
                let fill = legend_backing(labels.theme, (origin.x, width), (top, line));
                out.commands.push(fill);
            }
            let mut text = origin;
            if row.is_titled {
                // The mark is in the middle of the text.
                let rise = draw.labels.map_or(LABEL_DROP, |labels| {
                    label_drop(Some(&labels.measure(LEGEND_SEPARATOR)))
                });
                let mark = Point::new(origin.x, origin.y - rise);
                out.commands.push(legend_mark(mark, line, row.paint));
                text.x += line * LEGEND_TITLE_INDENT;
            }
            push_legend_line(&mut out.commands, text, row, draw.labels);
            origin.y += line;
        }
    }

    /// The rows of `pane`'s legend from top to bottom, with the values at `crosshair`, or the last
    /// ones without it. Values of a column without a precision of its own have at least
    /// `least_decimals` decimals.
    fn legend_rows(
        &self,
        reading: Reading<'_>,
        pane: PaneId,
        (crosshair, least_decimals): (Option<Crosshair>, u8),
    ) -> Vec<LegendRow> {
        let Reading {
            graph,
            series,
            chart,
        } = reading;
        let mut rows: Vec<LegendRow> = Vec::new();
        for (id, on, placed) in graph.series_in_pane(chart, pane) {
            // A series placed on two axes of the pane gets one row, with the decimals of the
            // first.
            if rows.iter().any(|row| row.series == id) {
                continue;
            }
            // A series without values, such as markers, has no row.
            let Some((bound, main)) = series
                .bound(id)
                .and_then(|bound| Some((bound, bound.main_value()?)))
            else {
                continue;
            };
            let at = (crosshair, self.axis_decimals(pane, on), least_decimals);
            let mut pieces = self.legend_pieces(reading, (id, placed), &bound.legend, at);
            let Some(mut paint) = pieces.first().map(|piece| piece.paint) else {
                continue;
            };
            let title = series.legend_title(id);
            if let Some(title) = title {
                paint = main.paint;
                let mut titled = title_pieces(title);
                titled.append(&mut pieces);
                pieces = titled;
            }
            rows.push(LegendRow {
                series: id,
                is_titled: title.is_some(),
                pieces,
                paint,
            });
        }
        rows
    }

    /// The pieces of the values in `legend`, leaving out any whose label and formatted value are
    /// both empty.
    ///
    /// A single value after a title has no label, because the title already names it: `EMA 20
    /// 95,414.3`. The lines of one indicator keep theirs, since they share a title.
    fn legend_pieces(
        &self,
        reading: Reading<'_>,
        (id, placed): (SeriesId, &Series),
        legend: &[LegendValue],
        at: (Option<Crosshair>, u8, u8),
    ) -> Vec<LegendPiece> {
        let title_replaces_label = match legend {
            [value] => title_names_value(reading, (id, placed), &value.label),
            _ => false,
        };
        let mut pieces = Vec::with_capacity(legend.len());
        for value in legend {
            let formatted = self.legend_value_text(reading.graph, placed, value, at);
            let label = if title_replaces_label {
                ""
            } else {
                &value.label
            };
            let content = format_legend_piece(label, &formatted);
            if !content.is_empty() {
                pieces.push(LegendPiece {
                    content,
                    paint: value.paint,
                    weight: LABEL_WEIGHT,
                });
            }
        }
        pieces
    }

    /// Formats `value`'s column of `placed` at the crosshair (or at the last row without one)
    /// with at least `min_decimals` decimals, or at least `least_decimals` too if its column has no
    /// precision of its own. It is the locale's missing-value text when the input has no dataset yet.
    fn legend_value_text(
        &self,
        graph: &Graph,
        placed: &Series,
        value: &LegendValue,
        (crosshair, min_decimals, least_decimals): (Option<Crosshair>, u8, u8),
    ) -> String {
        placed
            .inputs
            .get(value.input)
            .and_then(|&port| graph.output(port))
            .map_or_else(
                || self.locale.number(None, &NumberFormat::default()),
                |dataset| {
                    let column = dataset.column(&value.column);
                    let is_auto =
                        column.is_none_or(|column| column.meta.precision == Precision::Auto);
                    let least = if is_auto { least_decimals } else { 0 };
                    let decimals = min_decimals.max(least);
                    self.value_text(dataset, &value.column, (crosshair, decimals))
                },
            )
    }

    /// `column` of `dataset` at the crosshair's row, written with at least `min_decimals`
    /// decimals. The input the crosshair snapped to has that row, and every other dataset uses
    /// its last row at or before it. Without a crosshair it is the last row.
    fn value_text(
        &self,
        dataset: &Dataset,
        column: &str,
        (crosshair, min_decimals): (Option<Crosshair>, u8),
    ) -> String {
        let columns = [column];
        let values = match crosshair {
            Some(crosshair) => crosshair.values_as_of(dataset, &columns),
            None => last_row(dataset).values(dataset, &columns),
        };
        let format = value_format(dataset, column, min_decimals);
        self.locale
            .number(values.first().copied().flatten(), &format)
    }

    fn pointer_event(
        &mut self,
        viewport: &mut Option<Viewport>,
        event: &PointerEvent,
        plot: (Span, Span),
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
                self.hovered = self.hit(event.point);
                if let Some(from) = self.dragged_to {
                    self.dragged_to = Some(event.point);
                    self.pan(viewport, [from, event.point], plot)?;
                }
                Ok(true)
            }
            PointerAction::Left => {
                self.pointer = None;
                self.dragged_to = None;
                self.hovered = None;
                Ok(true)
            }
            PointerAction::Pressed(_) | PointerAction::Released(_) => Ok(false),
        }
    }

    /// Moves `viewport` so the time under the first point is under the second. A move that
    /// lands on the same time leaves it as it was. A point that isn't finite moves nothing, since the
    /// scale would read it as the range's start and jump there.
    fn pan(
        &self,
        viewport: &mut Option<Viewport>,
        [from, to]: [Point; 2],
        plot: (Span, Span),
    ) -> Result<(), ChartError> {
        if !(from.x.is_finite() && to.x.is_finite()) {
            return Ok(());
        }
        let Some(mut moved) = *viewport else {
            return Ok(());
        };
        let Some(x) = self.x_scale(&moved, plot)? else {
            return Ok(());
        };
        let (from, to) = (x.time_at(f64::from(from.x)), x.time_at(f64::from(to.x)));
        if let Some(sessions) = self.sessions() {
            let by = sessions.session_time(from) - sessions.session_time(to);
            if by == 0 {
                return Ok(());
            }
            moved.pan_sessions(by, sessions);
        } else {
            let by = from.0 - to.0;
            if by == 0 {
                return Ok(());
            }
            moved.pan(by);
        }
        *viewport = Some(moved);
        Ok(())
    }

    /// Pans with one finger as a drag does, and zooms with two, and says whether the viewport
    /// moved. Touches don't move the crosshair.
    fn touch(
        &mut self,
        viewport: &mut Option<Viewport>,
        event: &TouchEvent,
        plot: (Span, Span),
    ) -> Result<bool, ChartError> {
        let before = *viewport;
        match self.fingers.touch(event) {
            None => return Ok(false),
            Some(Gesture::Pan(points)) => self.pan(viewport, points, plot)?,
            Some(Gesture::Pinch { from, to }) => {
                self.pinch(viewport, [from, to], plot)?;
            }
        }
        Ok(*viewport != before)
    }

    /// Zooms `viewport` by how far the fingers moved apart or together, and pans it by how
    /// far their midpoint moved, so the times under the fingers stay under them.
    ///
    /// The chart zooms its time axis alone, so the factor is the ratio of the horizontal
    /// distances between the fingers; the straight distance would let the times drift on a
    /// slanted pinch. A zoom that leaves the range as it was doesn't set the viewport.
    fn pinch(
        &self,
        viewport: &mut Option<Viewport>,
        [from, to]: [[Point; 2]; 2],
        plot: (Span, Span),
    ) -> Result<(), ChartError> {
        let (spread_from, spread_to) = (spread(from), spread(to));
        let (middle_from, middle_to) = (midpoint(from), midpoint(to));
        if spread_from >= MIN_PINCH_SPREAD
            && spread_to >= MIN_PINCH_SPREAD
            && let Some(current) = *viewport
        {
            let factor = f64::from(spread_from) / f64::from(spread_to);
            if let Some(zoomed) = self.zoomed(current, factor, middle_from, plot)?
                && zoomed != current
            {
                *viewport = Some(zoomed);
            }
        }
        self.pan(viewport, [middle_from, middle_to], plot)
    }

    fn wheel(
        &self,
        viewport: &mut Option<Viewport>,
        event: &WheelEvent,
        plot: (Span, Span),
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
        let Some(current) = *viewport else {
            return Ok(false);
        };
        let Some(zoomed) = self.zoomed(current, factor, event.point, plot)? else {
            return Ok(false);
        };
        *viewport = Some(zoomed);
        Ok(true)
    }

    /// Pans `viewport` by a tenth of its visible range (of open time on a session-time scale),
    /// at least 1 ns, in `direction`, and says whether it moved.
    fn pan_by_step(&self, viewport: &mut Option<Viewport>, direction: Pan) -> bool {
        let Some(current) = *viewport else {
            return false;
        };
        let mut moved = current;
        if let Some(sessions) = self.sessions() {
            let start = i128::from(sessions.session_time(current.start()));
            let end = i128::from(sessions.session_time(current.end()));
            moved.pan_sessions(pan_delta(end - start, direction), sessions);
        } else {
            let span = i128::from(current.end().0) - i128::from(current.start().0);
            moved.pan(pan_delta(span, direction));
        }
        if moved == current {
            return false;
        }
        *viewport = Some(moved);
        true
    }

    /// Zooms `viewport` by `factor` around the middle of its visible range (of open time on a
    /// session-time scale), and says whether it changed.
    fn zoom_centered(&self, viewport: &mut Option<Viewport>, factor: f64) -> bool {
        let Some(current) = *viewport else {
            return false;
        };
        let anchor = match self.sessions() {
            Some(sessions) => {
                let start = sessions.session_time(current.start());
                let end = sessions.session_time(current.end());
                sessions.time_at(i64::midpoint(start, end))
            }
            None => Timestamp(i64::midpoint(current.start().0, current.end().0)),
        };
        let Some(zoomed) = self
            .zoom_around(current, factor, anchor)
            .filter(|&zoomed| zoomed != current)
        else {
            return false;
        };
        *viewport = Some(zoomed);
        true
    }

    /// `viewport` with its range `factor` times as wide, in open time on a session-time scale,
    /// keeping the time under `point` where it is, or `None` if the plot has no room or the
    /// factor isn't finite.
    fn zoomed(
        &self,
        viewport: Viewport,
        factor: f64,
        point: Point,
        plot: (Span, Span),
    ) -> Result<Option<Viewport>, ChartError> {
        let Some(x) = self.x_scale(&viewport, plot)? else {
            return Ok(None);
        };
        Ok(self.zoom_around(viewport, factor, x.time_at(f64::from(point.x))))
    }

    /// `viewport` with its range `factor` times as wide, in open time on a session-time scale,
    /// keeping `anchor` where it is, or `None` if `factor` isn't finite and positive.
    fn zoom_around(
        &self,
        mut viewport: Viewport,
        factor: f64,
        anchor: Timestamp,
    ) -> Option<Viewport> {
        // A factor that isn't finite, as a huge scroll gives, leaves the range as it was.
        let zoomed = match self.sessions() {
            Some(sessions) => viewport.zoom_sessions(factor, anchor, sessions),
            None => viewport.zoom(factor, anchor),
        };
        zoomed.ok().map(|()| viewport)
    }

    /// The geometry of `chart`'s plot in `pixels`, or `None` if it has no room or nothing is
    /// visible.
    fn plot(
        &self,
        graph: &Graph,
        chart: (ChartId, &Chart),
        pixels: (Span, Span),
    ) -> Result<Option<Plot>, ChartError> {
        let Some(viewport) = self.shown(graph, chart, pixels.0) else {
            return Ok(None);
        };
        let Some(scale) = self.x_scale(&viewport, pixels)? else {
            return Ok(None);
        };
        Ok(Some(Plot {
            x: pixels.0,
            y: pixels.1,
            viewport,
            scale,
        }))
    }

    /// The x scale of `viewport` across the plot, or `None` if the plot has no room or, on a
    /// session-time scale, the range shows no open time.
    fn x_scale(
        &self,
        viewport: &Viewport,
        (x, y): (Span, Span),
    ) -> Result<Option<XScale>, ChartError> {
        // The margins leave no room when the ends of a span cross.
        if x.end <= x.start || y.end <= y.start {
            return Ok(None);
        }
        match self.sessions() {
            Some(sessions) => {
                let shown = sessions.between(viewport.start(), viewport.end());
                session_scale(viewport, shown, x)
            }
            None => Ok(Some(XScale::Time(viewport.x_scale(x)?))),
        }
    }

    /// The series the crosshair snaps to and its main input's dataset: the one the app picked
    /// if it is placed on the chart, or the first series of the top pane with one.
    fn snapped<'g>(
        &self,
        graph_chart: GraphChart<'g>,
        chart: &Chart,
    ) -> Option<(SeriesId, &'g Series)> {
        let GraphChart { graph, chart: id } = graph_chart;
        let mut first: Option<(SeriesId, &'g Series)> = None;
        for pane in chart.panes.panes() {
            for (series_id, _, series) in graph.series_in_pane(id, pane.id) {
                if self.snap.is_none() || self.snap == Some(series_id) {
                    return Some((series_id, series));
                }
                first.get_or_insert((series_id, series));
            }
        }
        first
    }

    /// The crosshair under the pointer, on the nearest row of the main input it snaps to, or
    /// `None` while the pointer is over a margin. Without a pointer it's the crosshair the
    /// chart [follows](Self::follow), if that time is in view.
    fn crosshair(
        &self,
        graph_chart: GraphChart<'_>,
        chart: &Chart,
        plot: &Plot,
    ) -> Option<Crosshair> {
        let graph = graph_chart.graph;
        let (_, series) = self.snapped(graph_chart, chart)?;
        let times = main_times(graph, series)?;
        // The crosshair picks rows by time, which the time scale of the range holds.
        let x = plot.viewport.x_scale(plot.x).ok()?;
        let Some(pointer) = self.pointer else {
            return self
                .followed
                .and_then(|time| Crosshair::linked(&x, time, times, Snap::ToRow));
        };
        let (px, py) = (f64::from(pointer.x), f64::from(pointer.y));
        // `contains` is false for NaN.
        let inside = (plot.x.min()..=plot.x.max()).contains(&px)
            && (plot.y.min()..=plot.y.max()).contains(&py);
        if !inside {
            return None;
        }
        Crosshair::at_time(&x, plot.scale.time_at(px), times, Snap::ToRow)
    }
}

/// The range from the first row of any series' main input on the chart to the last, or `None` if
/// none has a row.
fn every_row(graph_chart: GraphChart<'_>) -> Option<Viewport> {
    let GraphChart { graph, chart } = graph_chart;
    let mut range: Option<(Timestamp, Timestamp)> = None;
    for (_, series) in graph.series_in_order() {
        if !series
            .placements
            .iter()
            .any(|placement| placement.chart == chart)
        {
            continue;
        }
        let Some(times) = main_times(graph, series) else {
            continue;
        };
        let (Some(&first), Some(&last)) = (times.first(), times.last()) else {
            continue;
        };
        range = Some(match range {
            Some((start, end)) => (start.min(first), end.max(last)),
            None => (first, last),
        });
    }
    let (start, end) = range?;
    // One row has no width to show, so it gets a nanosecond.
    let end = if end > start {
        end
    } else {
        Timestamp(start.0.saturating_add(1))
    };
    Viewport::new(start, end).ok()
}

/// The labels of the time axis' `ticks`, under the plot.
///
/// On a measured draw each label is centred on its tick, spaced down by its ascent, and
/// skipped if it would overlap the previous label.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn time_labels(
    ticks: Vec<Tick<Timestamp>>,
    plot: &Plot,
    measure: Option<LabelMeasure<'_>>,
) -> Vec<Command> {
    let Some(measure) = measure else {
        let y = plot.y.max() as f32 + TIME_LABEL_DROP;
        let mut labels = Vec::with_capacity(ticks.len());
        for tick in ticks {
            let x = plot.scale.pixel_of(tick.value) as f32;
            labels.push(label(Point::new(x, y), tick.label));
        }
        return labels;
    };
    let mut labels = Vec::new();
    let mut last_right: Option<f32> = None;
    for tick in ticks {
        let metrics = measure.measure(&tick.label);
        let tick_x = plot.scale.pixel_of(tick.value) as f32;
        let y = plot.y.max() as f32 + time_label_drop(&metrics);
        let Some(width) = positive_finite(metrics.advance) else {
            labels.push(label(Point::new(tick_x, y), tick.label));
            continue;
        };
        let x = tick_x - width / 2.0;
        if let Some(previous) = last_right
            && x < previous + LABEL_GAP
        {
            continue;
        }
        last_right = Some(x + width);
        labels.push(label(Point::new(x, y), tick.label));
    }
    labels
}

/// Draws `placement` on `frame`, or takes what it drew last out of `last` if its version and
/// frame are the same. `None` if the series isn't drawn.
fn draw_placement(
    graph: &Graph,
    series: &mut SeriesInstances,
    last: &mut Vec<Kept>,
    placement: Placed,
    frame: Frame,
) -> Option<Kept> {
    let version = series.version(placement.series)?;
    if let Some(at) = last.iter().position(|kept| {
        kept.placement == placement && kept.version == version && kept.frame == frame
    }) {
        return Some(last.swap_remove(at));
    }
    let drawn = series.draw(graph, placement.series, &frame)?.ok();
    Some(Kept {
        placement,
        version,
        frame,
        drawn,
    })
}

/// The origin that keeps the session times of `kept` in `sessions`, a list that shares the
/// sessions they both cover. A list that starts later takes the session time `kept` gives its
/// first open. One that starts earlier takes the kept origin less the open time of its
/// sessions before the kept first one. `None` if `kept` has no sessions, or the origin is out
/// of range.
fn origin_keeping(kept: &Sessions, sessions: &[Session]) -> Option<i64> {
    let first = kept.iter().next()?;
    let new_first = sessions.first()?;
    if new_first.open >= first.open {
        return Some(kept.session_time(new_first.open));
    }
    let origin = i128::from(kept.origin()?);
    // A session that opens at or after the kept first one adds nothing.
    let before: i128 = sessions
        .iter()
        .map(|session| {
            let open = i128::from(session.close.min(first.open).0) - i128::from(session.open.0);
            open.max(0)
        })
        .sum();
    i64::try_from(origin - before).ok()
}

/// The session-time scale of `viewport` over `sessions` across `x`, or `None` if the range
/// shows no open time.
fn session_scale(
    viewport: &Viewport,
    sessions: Sessions,
    x: Span,
) -> Result<Option<XScale>, ChartError> {
    match viewport.session_scale(sessions, x) {
        Ok(scale) => Ok(Some(XScale::Session(scale))),
        Err(ScaleError::EmptyDomain) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The pane of `chart` under pixel `y` of a plot down `pixels`, and its span there. As
/// `PaneLayout::pane_at`, an edge two panes share belongs to the one listed first.
fn pane_under(chart: &Chart, y: f64, pixels: Span) -> Option<(&Pane, Span)> {
    chart
        .panes
        .panes()
        .iter()
        .zip(chart.panes.pane_spans(pixels))
        .find(|(_, span)| (span.min()..=span.max()).contains(&y))
}

/// The y scale of `axis` among `scales`.
fn scale_of(scales: &[(AxisId, YScale)], axis: AxisId) -> Option<YScale> {
    scales
        .iter()
        .find(|&&(id, _)| id == axis)
        .map(|&(_, scale)| scale)
}

/// The series whose value the corner readout and the last-price line show, and where it is.
struct MainSeries<'a> {
    id: SeriesId,
    pane: PaneId,
    axis: AxisId,
    placed: &'a Series,
    value: &'a LegendValue,
}

/// The first series of the top one of `panes` that has a [`Bound::main_value`].
fn main_series<'a>(reading: Reading<'a>, panes: &[Pane]) -> Option<MainSeries<'a>> {
    let pane = panes.first()?.id;
    reading
        .graph
        .series_in_pane(reading.chart, pane)
        .find_map(|(id, axis, placed)| {
            Some(MainSeries {
                id,
                pane,
                axis,
                placed,
                value: reading.series.bound(id)?.main_value()?,
            })
        })
}

/// The time key of `series`' main input, if it has a dataset keyed by time.
fn main_times<'g>(graph: &'g Graph, series: &Series) -> Option<&'g [Timestamp]> {
    let dataset = graph.output(*series.inputs.first()?)?;
    time_key(dataset).ok()
}

/// A day in nanoseconds, how far back an always-open market's readout measures its change.
const DAY_NANOS: i64 = 24 * 60 * 60 * 1_000_000_000;

/// The previous session's close for a readout at `time` on `sessions`, as
/// [`ChartView::change_reference`] picks it, or `None` when there is no such row: `time` is
/// at or after the last session's close, its session is the first, or the last row before its
/// open is older than the session before it.
fn session_reference(
    sessions: &Sessions,
    time: Timestamp,
    last_before: impl Fn(i64) -> Option<usize>,
    row_time: impl Fn(usize) -> Option<i64>,
) -> Option<(Option<usize>, ChangeSince)> {
    // A calendar that lags the feed mustn't call yesterday's session today's.
    if sessions.last().is_some_and(|last| time >= last.close) {
        return None;
    }
    let (current, previous) = sessions.opened_by(time)?;
    let row = last_before(current.open.0)?;
    (row_time(row)? >= previous?.open.0).then_some((Some(row), ChangeSince::SessionClose))
}

/// The row a day before `time`, as [`ChartView::change_reference`] picks it, or `None` when
/// there is none or it is two days or more older than `time`.
fn day_reference(
    time: Timestamp,
    last_before: impl Fn(i64) -> Option<usize>,
    row_time: impl Fn(usize) -> Option<i64>,
) -> Option<(Option<usize>, ChangeSince)> {
    // `last_before` is strict, so stopping a nanosecond short of a day makes the day mark
    // itself count.
    let row = last_before(time.0.checked_sub(DAY_NANOS - 1)?)?;
    let age = time.0.checked_sub(row_time(row)?)?;
    (age < 2 * DAY_NANOS).then_some((Some(row), ChangeSince::Day))
}

/// How a legend writes `column` of `dataset`: as its metadata says, with at least
/// `min_decimals` decimals.
fn value_format(dataset: &Dataset, column: &str, min_decimals: u8) -> NumberFormat {
    let format = dataset
        .column(column)
        .map_or_else(NumberFormat::default, |found| NumberFormat::of(&found.meta));
    NumberFormat {
        min_decimals,
        ..format
    }
}

/// A crosshair on the last row of `dataset`, for a legend without a pointer.
fn last_row(dataset: &Dataset) -> Crosshair {
    let times = time_key(dataset).unwrap_or_default();
    let row = times.len().checked_sub(1);
    let row_time = row.and_then(|row| times.get(row)).copied();
    Crosshair {
        time: row_time.unwrap_or(Timestamp(0)),
        row,
        row_time,
    }
}

/// About how many value-axis ticks fit an axis across vertical pixel span `span`.
fn value_tick_target(span: Span) -> usize {
    ticks_for(span.max() - span.min(), VALUE_TICK_SPACING)
}

/// About how many ticks fit `pixels` with ticks `spacing` apart, at least 2.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a count of ticks across a window fits a usize"
)]
fn ticks_for(pixels: f64, spacing: f64) -> usize {
    let count = (pixels / spacing) as usize;
    count.max(2)
}

/// The chart action `event` asks for, if any.
///
/// Shortcut modifiers (Control, Alt and Meta) are ignored, as is Shift on the named keys; Shift
/// is allowed on the characters so `+` works on layouts where it is shifted. Only Home requires
/// an initial press; panning and zooming repeat while held.
fn key_action(event: &KeyEvent) -> Option<KeyAction> {
    if event.state == KeyState::Released
        || event.modifiers.control
        || event.modifiers.alt
        || event.modifiers.meta
    {
        return None;
    }
    match &event.key {
        Key::Named(named) if !event.modifiers.shift => named_key_action(*named, event.state),
        Key::Named(_) | Key::Other => None,
        Key::Character(text) => match text.as_str() {
            "+" | "=" => Some(KeyAction::Zoom(1.0 / ZOOM_STEP)),
            "-" => Some(KeyAction::Zoom(ZOOM_STEP)),
            _ => None,
        },
    }
}

/// The chart action for a named key pressed or repeated with no modifiers.
fn named_key_action(named: NamedKey, state: KeyState) -> Option<KeyAction> {
    match named {
        NamedKey::Home if state == KeyState::Pressed => Some(KeyAction::Reset),
        NamedKey::ArrowLeft => Some(KeyAction::Pan(Pan::Earlier)),
        NamedKey::ArrowRight => Some(KeyAction::Pan(Pan::Later)),
        NamedKey::Home
        | NamedKey::Enter
        | NamedKey::Escape
        | NamedKey::Tab
        | NamedKey::Space
        | NamedKey::Backspace
        | NamedKey::Delete
        | NamedKey::ArrowUp
        | NamedKey::ArrowDown
        | NamedKey::End
        | NamedKey::PageUp
        | NamedKey::PageDown
        | NamedKey::Shift
        | NamedKey::Control
        | NamedKey::Alt
        | NamedKey::Meta
        | NamedKey::F1
        | NamedKey::F2
        | NamedKey::F3
        | NamedKey::F4
        | NamedKey::F5
        | NamedKey::F6
        | NamedKey::F7
        | NamedKey::F8
        | NamedKey::F9
        | NamedKey::F10
        | NamedKey::F11
        | NamedKey::F12
        | NamedKey::ContextMenu => None,
    }
}

/// How many nanoseconds to pan a range of `span` nanoseconds in `direction`: a tenth of the
/// span, at least 1 ns, negative for earlier.
fn pan_delta(span: i128, direction: Pan) -> i64 {
    // `span` is at most `i64::MAX - i64::MIN`, so a tenth fits an `i64` with room to spare.
    let step = i64::try_from((span / PAN_STEP_DIVISOR).max(1)).unwrap_or(i64::MAX);
    match direction {
        Pan::Earlier => -step,
        Pan::Later => step,
    }
}

/// Maps value span `values` onto pixel span `pixels` on `scale`, matching [`YAxis::y_scale`].
fn scale_for_span(scale: AxisScale, values: Span, pixels: Span) -> Option<YScale> {
    match scale {
        AxisScale::Linear => LinearScale::new(values, pixels).ok().map(YScale::Linear),
        AxisScale::Log => LogScale::new(values, pixels).ok().map(YScale::Log),
    }
}

/// Measures `tick`'s label when `labels` is given.
fn measure_tick(tick: Tick<f64>, labels: Option<LabelMeasure<'_>>) -> (Tick<f64>, Option<Metrics>) {
    let metrics = labels.map(|measure| measure.measure(&tick.label));
    (tick, metrics)
}

/// Accumulates tick measurements across all panes on one side of the plot.
struct SideAcc {
    has_axis: bool,
    saw_ticks: bool,
    widest: f64,
}

impl SideAcc {
    const fn new(has_axis: bool) -> Self {
        Self {
            has_axis,
            saw_ticks: false,
            widest: 0.0,
        }
    }

    fn observe(&mut self, metrics: Option<&Metrics>) {
        self.saw_ticks = true;
        if let Some(advance) = metrics.and_then(|metrics| positive_finite(metrics.advance)) {
            self.widest = self.widest.max(f64::from(advance));
        }
    }

    fn finish(self) -> SideMeasure {
        if !self.has_axis {
            SideMeasure::NoAxis
        } else if self.widest > 0.0 {
            SideMeasure::Measured(stepped_gutter(self.widest))
        } else if self.saw_ticks {
            SideMeasure::Unmeasured
        } else {
            SideMeasure::NoTicks
        }
    }
}

/// Whether any pane in `panes` has a visible axis on `wanted` side.
fn has_axis(panes: &[Pane], wanted: AxisSide) -> bool {
    panes
        .iter()
        .flat_map(|pane| &pane.axes)
        .any(|axis| axis.side == wanted)
}

/// Summarizes the widest measured width of a label or a tag on each side across all panes.
fn side_measures(prepared: &[PreparedPane<'_>]) -> (SideMeasure, SideMeasure) {
    let has = |side| {
        let mut axes = prepared.iter().flat_map(|shown| &shown.pane.axes);
        axes.any(|axis| axis.side == side)
    };
    let mut left = SideAcc::new(has(AxisSide::Left));
    let mut right = SideAcc::new(has(AxisSide::Right));
    for pane in prepared {
        for axis in &pane.axis_ticks {
            let acc = match axis.side {
                AxisSide::Left => &mut left,
                AxisSide::Right => &mut right,
                AxisSide::Hidden => continue,
            };
            for (_, metrics) in &axis.ticks {
                acc.observe(metrics.as_ref());
            }
        }
        for tag in &pane.marks.tags {
            let acc = match tag.side {
                AxisSide::Left => &mut left,
                AxisSide::Right => &mut right,
                AxisSide::Hidden => continue,
            };
            acc.observe(tag.value.metrics.as_ref());
            if let Some(time_left) = &tag.time_left {
                acc.observe(time_left.metrics.as_ref());
            }
        }
    }
    (left.finish(), right.finish())
}

/// The stepped axis gutter width for a widest measured label of `widest` pixels: at least
/// [`MARGIN`], rounded up to [`GUTTER_STEP`].
fn stepped_gutter(widest: f64) -> f64 {
    round_up_step(MARGIN.max(widest + 2.0 * f64::from(LABEL_GAP)), GUTTER_STEP)
}

/// Fallback y-axis gutter width when a measured draw has no positive label measurements yet:
/// [`AXIS_WIDTH`] scaled with `label_size` relative to [`BASE_LABEL_SIZE`], at least [`MARGIN`],
/// rounded up to [`GUTTER_STEP`].
fn fallback_axis_width(label_size: f32) -> f64 {
    let Some(size) = positive_finite(label_size) else {
        return AXIS_WIDTH;
    };
    round_up_step(
        MARGIN.max(AXIS_WIDTH * (f64::from(size) / BASE_LABEL_SIZE)),
        GUTTER_STEP,
    )
}

/// Rounds a positive finite pixel width up to a multiple of `step`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "capped at u32::MAX steps; wider gutters exceed any chart area"
)]
fn round_up_step(width: f64, step: f64) -> f64 {
    let steps = width / step;
    let whole = steps as u32;
    let rounded = if steps > f64::from(whole) {
        whole.saturating_add(1)
    } else {
        whole
    };
    f64::from(rounded) * step
}

/// Draws the value-axis labels of each pane and then the `tags` of all of them into `out`.
fn labels_and_tags(
    (panes, tags): (Vec<PreparedPane<'_>>, Vec<ValueTag>),
    (plot, columns, spans): (&Plot, &AxisColumns, &[Span]),
    theme: Option<&Theme>,
    out: &mut DrawList,
) {
    for pane in panes {
        out.mark(Part::ValueLabels(pane.pane.id));
        let labels = value_labels_of(pane.axis_ticks, plot, columns.left, (&tags, spans));
        out.commands.extend(labels);
    }
    for tag in tags {
        out.mark(Part::ValueTag(tag.series));
        tag.draw(plot, columns, theme, &mut out.commands);
    }
}

/// The draw commands for a pane's value-axis labels, placed using `plot` and each label's measured
/// metrics when present. A label under one of the `tags` is left out, and so is one that a line
/// between two panes, which are at `spans` down the plot, would strike through.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn value_labels_of(
    axis_ticks: Vec<AxisTicks>,
    plot: &Plot,
    left_width: f64,
    (tags, spans): (&[ValueTag], &[Span]),
) -> Vec<Command> {
    let mut labels = Vec::new();
    for axis in axis_ticks {
        for (tick, metrics) in axis.ticks {
            let metrics = metrics.as_ref();
            let tick_y = axis.scale.pixel_of(tick.value);
            let is_tagged = tags
                .iter()
                .any(|tag| tag.covers(axis.side, tick_y, metrics));
            let is_struck = spans
                .iter()
                .skip(1)
                .any(|span| (span.min() - tick_y).abs() < line_height(metrics) / 2.0);
            if is_tagged || is_struck {
                continue;
            }
            let x = value_label_x(axis.side, plot.x, left_width, metrics);
            let y = tick_y as f32 + label_drop(metrics);
            labels.push(label(Point::new(x, y), tick.label));
        }
    }
    labels
}

/// Where a value-axis label's left end sits: right-aligned against the plot on the left axis when
/// measured, or `LABEL_GAP` outside the plot on the right axis.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn value_label_x(side: AxisSide, plot_x: Span, left_width: f64, metrics: Option<&Metrics>) -> f32 {
    match side {
        AxisSide::Left => {
            if let Some(width) = metrics.and_then(|metrics| positive_finite(metrics.advance)) {
                plot_x.min() as f32 - LABEL_GAP - width
            } else {
                plot_x.min() as f32 - left_width as f32 + LABEL_GAP
            }
        }
        AxisSide::Right | AxisSide::Hidden => plot_x.max() as f32 + LABEL_GAP,
    }
}

/// How far below a tick's y a value-axis label's baseline sits to centre the line on the tick.
fn label_drop(metrics: Option<&Metrics>) -> f32 {
    match metrics {
        Some(metrics)
            if metrics.ascent.is_finite()
                && metrics.descent.is_finite()
                && metrics.height() > 0.0 =>
        {
            (metrics.ascent - metrics.descent) / 2.0
        }
        Some(_) | None => LABEL_DROP,
    }
}

/// How far below the plot's bottom edge a time-axis label's baseline sits.
fn time_label_drop(metrics: &Metrics) -> f32 {
    positive_finite(metrics.ascent).map_or(TIME_LABEL_DROP, |ascent| LABEL_GAP + ascent)
}

/// `value` if it is a finite number above 0.
fn positive_finite(value: f32) -> Option<f32> {
    (value.is_finite() && value > 0.0).then_some(value)
}

/// `commands` in a clip to the pane across `x` and down `y`, so a series can't draw over the
/// margins, another pane or another chart (ADR 0065). The series draws in the window's pixels,
/// so the clip doesn't move it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn clip(x: Span, y: Span, commands: Vec<Command>) -> Command {
    Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect: Rect {
            x: x.min() as f32,
            y: y.min() as f32,
            width: (x.max() - x.min()) as f32,
            height: (y.max() - y.min()) as f32,
        },
        commands,
    }
}

/// A line along each edge two panes share, from `left` to `right`: across the plot and the value
/// labels beside it.
fn pane_dividers((left, right): (f64, f64), spans: &[Span]) -> Option<Command> {
    let (_, rest) = spans.split_first()?;
    if rest.is_empty() {
        return None;
    }
    let mut segments = Vec::with_capacity(rest.len());
    for span in rest {
        segments.push([point(left, span.min()), point(right, span.min())]);
    }
    Some(Command::Segments {
        stroke: DIVIDER_STROKE,
        segments,
    })
}

/// The point at `x` and `y` in `f64` pixels.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn point(x: f64, y: f64) -> Point {
    Point::new(x as f32, y as f32)
}

/// An axis label at `origin`.
fn label(origin: Point, content: String) -> Command {
    chart_text(origin, content, LABEL_COLOR)
}

/// Text at `origin` in the chart's label font, weight and size.
fn chart_text(origin: Point, content: String, color: Paint) -> Command {
    weighted_text(origin, content, (color, LABEL_WEIGHT))
}

/// Text as [`chart_text`] gives, but in `weight`.
fn weighted_text(origin: Point, content: String, (color, weight): (Paint, Weight)) -> Command {
    Command::Text {
        origin,
        content,
        size: LABEL_SIZE,
        color,
        font: LABEL_FONT.into(),
        weight,
    }
}

/// Joins a legend entry's `label` and formatted `value` with a space, or keeps whichever is
/// non-empty when the other is empty.
fn format_legend_piece(label: &str, value: &str) -> String {
    if label.is_empty() {
        return String::from(value);
    }
    if value.is_empty() {
        return String::from(label);
    }
    let mut piece = String::new();
    piece.push_str(label);
    piece.push(' ');
    piece.push_str(value);
    piece
}

/// Whether the title of `series` names its one value, so the value needs no `label`.
///
/// It doesn't when another row of the same node has the same title and another label, as the lines
/// of one indicator do. Rows of other nodes don't count: a second indicator with the same title has
/// the same labels too, so they wouldn't tell the two apart.
fn title_names_value(reading: Reading<'_>, (id, series): (SeriesId, &Series), label: &str) -> bool {
    let Some(title) = reading.series.legend_title(id) else {
        return false;
    };
    let node = main_node(series);
    !reading.graph.series_in_order().any(|(other, sibling)| {
        let mut placements = sibling.placements.iter();
        other != id
            && main_node(sibling) == node
            && placements.any(|placement| placement.chart == reading.chart)
            && reading.series.legend_title(other) == Some(title)
            && has_another_label(reading.series.bound(other), label)
    })
}

/// The node whose output the main input of `series` reads.
fn main_node(series: &Series) -> Option<NodeId> {
    series.inputs.first().map(|port| port.node)
}

/// Whether the legend of `bound` has a value with a label other than `label`.
fn has_another_label(bound: Option<&Bound>, label: &str) -> bool {
    bound.is_some_and(|bound| bound.legend.iter().any(|value| value.label != label))
}

/// The height of a legend line, in pixels.
fn legend_line(labels: Option<LabelMeasure<'_>>) -> f32 {
    labels.map_or(LEGEND_LINE, |labels| {
        labels.theme.pixels(LABEL_SIZE) + labels.theme.length(LengthToken::SmallSpace)
    })
}

/// The name and the detail of `title`, leaving out an empty one.
fn title_pieces(title: &LegendTitle) -> Vec<LegendPiece> {
    let mut pieces = Vec::new();
    for (part, color, weight) in [
        (&title.name, ColorToken::Text, NAME_WEIGHT),
        (&title.detail, ColorToken::TextMuted, LABEL_WEIGHT),
    ] {
        if !part.is_empty() {
            pieces.push(LegendPiece {
                content: part.clone(),
                paint: color.into(),
                weight,
            });
        }
    }
    pieces
}

/// The line in a series' colour before its legend title, from `start` to `length` pixels right
/// of it.
fn legend_mark(start: Point, length: f32, color: Paint) -> Command {
    Command::Segments {
        stroke: Stroke {
            color,
            width: Length::Token(LengthToken::LineWidth),
            dash: Dash::SOLID,
        },
        segments: vec![[start, Point::new(start.x + length, start.y)]],
    }
}

/// Appends the text commands for one series' legend `row` at `origin`.
///
/// With `labels` and more than one piece, each piece is emitted in its own paint and weight, spaced
/// by the measured width of [`LEGEND_SEPARATOR`]. Without `labels`, or when the measurer gives no
/// positive finite width for the separator or any piece before the last, all pieces join into one
/// command in the row's paint.
fn push_legend_line(
    commands: &mut Vec<Command>,
    origin: Point,
    row: LegendRow,
    labels: Option<LabelMeasure<'_>>,
) {
    let multiple = row
        .pieces
        .split_first()
        .is_some_and(|(_, rest)| !rest.is_empty());
    if multiple
        && let Some(labels) = labels
        && let Some(placed) = place_legend_pieces(origin, &row.pieces, labels)
    {
        for (piece, at) in row.pieces.into_iter().zip(placed) {
            let look = (piece.paint, piece.weight);
            commands.push(weighted_text(at, piece.content, look));
        }
        return;
    }
    let mut iter = row.pieces.into_iter();
    let Some(LegendPiece { mut content, .. }) = iter.next() else {
        return;
    };
    for piece in iter {
        content.push_str(LEGEND_SEPARATOR);
        content.push_str(&piece.content);
    }
    commands.push(chart_text(origin, content, row.paint));
}

/// How wide `row` is drawn, from its left edge to the end of its last piece, or `None` if a piece has
/// no finite width.
fn legend_row_width(row: &LegendRow, labels: LabelMeasure<'_>) -> Option<f32> {
    let mut width = if row.is_titled {
        legend_line(Some(labels)) * LEGEND_TITLE_INDENT
    } else {
        0.0
    };
    let gap = labels.measure(LEGEND_SEPARATOR).advance;
    for (index, piece) in row.pieces.iter().enumerate() {
        if index > 0 {
            width += gap;
        }
        width += labels.measure_in(&piece.content, piece.weight).advance;
    }
    width.is_finite().then_some(width)
}

/// The origin of each piece in `pieces` along one legend line starting at `origin`, measured with
/// `labels`. Returns `None` if the separator or any piece before the last has no positive finite
/// advance, so the caller falls back to a single unmeasured text.
fn place_legend_pieces(
    origin: Point,
    pieces: &[LegendPiece],
    labels: LabelMeasure<'_>,
) -> Option<Vec<Point>> {
    let (_, before) = pieces.split_last()?;
    let gap = positive_finite(labels.measure(LEGEND_SEPARATOR).advance)?;
    let mut origins = Vec::with_capacity(pieces.len());
    let mut x = origin.x;
    for piece in before {
        origins.push(Point::new(x, origin.y));
        let width = positive_finite(labels.measure_in(&piece.content, piece.weight).advance)?;
        x += width + gap;
    }
    origins.push(Point::new(x, origin.y));
    Some(origins)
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

/// A vertical line at `time` across the plot, and a horizontal one through `pointer` if the
/// pointer is over the chart.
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
