//! The line series: one column drawn as a line through its values.

use achart_core::settings::{Settings, StaticField, StaticGroup, StaticSettingsSchema};
use achart_core::{ColumnType, Dataset, RowExtremes};
use achart_draw::theme::{ColorToken, DashToken, LengthToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Stroke};
use achart_view::{Frame, Shape, XScale, YScale, pixel_columns};
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use crate::rows::{
    F64Column, f64_column, fit, input, safe_y_range, time_key, time_keyed, to_f32, visible,
};
use crate::{
    Bound, Drawn, LegendValue, RowShape, Series, SeriesError, ValueScale, dash_setting,
    paint_setting,
};

/// Draws the `f64` column `column` of `dataset` as a line, one point per row.
///
/// A value whose pixel position is NaN or infinite breaks the line, so each run of drawable
/// values becomes its own [`Command::Polyline`]. NaN and infinite values break it, and so do
/// values of 0 or below on a log scale. A run of one value has no line to draw and is left out.
///
/// Between two breaks, each pixel column of `x` keeps four rows at most: its first and last,
/// and those with the lowest and highest values ([`Extremes`](achart_view::Extremes)). The line
/// covers the same pixels as one through every row, so a spike stays visible, and a million
/// rows on a chart 2,000 pixels wide draw as about 8,000 points at most.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] or [`SeriesError::MissingColumn`] when `dataset` lacks the key or
/// the column.
pub fn line(
    dataset: &Dataset,
    column: &str,
    x: &XScale,
    y: &impl ValueScale,
    stroke: Stroke,
) -> Result<Vec<Command>, SeriesError> {
    Ok(polylines(&runs(dataset, column, x, y)?, stroke))
}

/// The line series as a [`Series`]: [`line()`] through one `f64` column of its one input, in the
/// theme's [`ColorToken::Line`], [`LengthToken::LineWidth`] wide and dashed as
/// [`DashToken::Series1`] unless overridden by settings.
///
/// Its settings are `column` (`close` unless set), `color` (`{color.line}` unless set) and
/// `line_style` (`{dash.series-1}` unless set). The axis fits that column, and the legend shows it.
/// Each segment of the line is a hit shape naming the row it runs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Line;

impl Line {
    /// The line's settings.
    pub const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[
        StaticGroup::inputs("Inputs", &[COLUMN]),
        StaticGroup::style(
            "Style",
            &[
                StaticField::colour("color", "Colour", "{color.line}").primary(),
                StaticField::line_style_token("line_style", "Line style", "{dash.series-1}"),
            ],
        ),
    ]);

    /// How the line is drawn by default.
    pub const STROKE: Stroke = Stroke {
        color: Paint::Token(ColorToken::Line),
        width: Length::Token(LengthToken::LineWidth),
        dash: Dash::Token(DashToken::Series1),
    };
}

/// The `column` setting of the line, area and baseline series.
pub(crate) const COLUMN: StaticField =
    StaticField::column("column", "Source", "close", &[ColumnType::F64]);

impl Series for Line {
    fn settings(&self) -> StaticSettingsSchema {
        Self::SETTINGS
    }

    fn bind(&self, settings: &Settings) -> Result<Bound, SeriesError> {
        bind_column(settings, &[])
    }

    fn draw(
        &self,
        settings: &Settings,
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        let runs = runs_y(
            input(inputs, 0)?,
            settings.str("column")?,
            &frame.x,
            &frame.y,
        )?;
        let stroke = Stroke {
            color: paint_setting(settings, "color")?,
            dash: dash_setting(settings, "line_style")?,
            ..Self::STROKE
        };
        Ok(Drawn {
            commands: polylines(&runs, stroke),
            shapes: segment_shapes(&runs),
        })
    }
}

/// What a series through the `column` setting's column reads: that column of its one input,
/// which its axis fits with `include` and its legend shows in the `color` setting's paint.
pub(crate) fn bind_column(settings: &Settings, include: &[f64]) -> Result<Bound, SeriesError> {
    let column = settings.str("column")?;
    let paint = paint_setting(settings, "color")?;
    Ok(Bound {
        inputs: vec![time_keyed(&[column])],
        fit: fit(0, &[column], include),
        legend: vec![LegendValue {
            input: 0,
            column: column.into(),
            label: column.into(),
            paint,
        }],
    })
}

/// A point of a line, the value it was placed from and the row that holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LinePoint {
    pub(crate) point: Point,
    pub(crate) value: f64,
    pub(crate) row: usize,
}

/// A value scale paired with an optional conservative range whose values are guaranteed to map to
/// finite `f32` pixels, letting hot loops skip `pixel_of` on normal values.
pub(crate) struct DrawableScale<'a, S> {
    scale: &'a S,
    safe: Option<Range<f64>>,
}

impl<'a, S: ValueScale> DrawableScale<'a, S> {
    pub(crate) const fn new(scale: &'a S) -> Self {
        Self { scale, safe: None }
    }

    pub(crate) fn pixel_of(&self, value: f64) -> f64 {
        self.scale.pixel_of(value)
    }

    pub(crate) const fn safe_range(&self) -> Option<&Range<f64>> {
        self.safe.as_ref()
    }

    #[inline]
    pub(crate) fn is_drawable(&self, value: f64) -> bool {
        self.safe
            .as_ref()
            .is_some_and(|range| range.contains(&value))
            || self.is_drawable_slow(value)
    }

    #[cold]
    #[inline(never)]
    fn is_drawable_slow(&self, value: f64) -> bool {
        to_f32(self.scale.pixel_of(value)).is_finite()
    }
}

impl<'a> DrawableScale<'a, YScale> {
    pub(crate) fn for_y(scale: &'a YScale) -> Self {
        Self {
            scale,
            safe: safe_y_range(scale),
        }
    }
}

/// The rows of `column` in view, placed by `x` and `y`, split into runs wherever `y` places a
/// value at a NaN or infinite pixel. A row whose time `x` places at a NaN or infinite pixel is
/// left out without splitting its run. Every run has at least one point.
///
/// Each pixel column of `x` keeps only its [`Extremes`](achart_view::Extremes) between two breaks, so a line through
/// millions of rows has at most four points per column and still shows every spike.
pub(crate) fn runs(
    dataset: &Dataset,
    column: &str,
    x: &XScale,
    y: &impl ValueScale,
) -> Result<Vec<Vec<LinePoint>>, SeriesError> {
    runs_with_scale(dataset, column, x, &DrawableScale::new(y))
}

/// As [`runs`], using `y`'s precomputed finite-pixel range when available.
pub(crate) fn runs_y(
    dataset: &Dataset,
    column: &str,
    x: &XScale,
    y: &YScale,
) -> Result<Vec<Vec<LinePoint>>, SeriesError> {
    runs_with_scale(dataset, column, x, &DrawableScale::for_y(y))
}

fn runs_with_scale<S: ValueScale>(
    dataset: &Dataset,
    column: &str,
    x: &XScale,
    y: &DrawableScale<'_, S>,
) -> Result<Vec<Vec<LinePoint>>, SeriesError> {
    let times = time_key(dataset)?;
    let values = f64_column(dataset, column)?;
    let place = |row: usize| {
        let (&time, value) = (times.get(row)?, values.get(row)?);
        let point = Point::new(to_f32(x.pixel_of(time)), to_f32(y.pixel_of(value)));
        point
            .x
            .is_finite()
            .then_some(LinePoint { point, value, row })
    };
    let mut runs = Runs::default();
    for rows in pixel_columns(times, visible(times, x), x) {
        runs.add_column(rows, values, y, &place);
    }
    Ok(runs.finish())
}

/// The runs of a line as [`runs`] builds them, one pixel column at a time.
#[derive(Default)]
struct Runs {
    done: Vec<Vec<LinePoint>>,
    current: Vec<LinePoint>,
}

impl Runs {
    /// Adds the extremes of `rows`, one pixel column, placed by `place`. The run breaks at each
    /// row whose value is missing or maps to a non-finite pixel.
    fn add_column<S: ValueScale>(
        &mut self,
        rows: Range<usize>,
        column: F64Column<'_>,
        y: &DrawableScale<'_, S>,
        place: &impl Fn(usize) -> Option<LinePoint>,
    ) {
        if let Some(safe) = y.safe_range()
            && let Some(ext) =
                column
                    .blocks()
                    .extremes_in_range(column.values(), rows.clone(), safe)
        {
            self.push_extremes(rows.start, rows.end - 1, ext, place);
            return;
        }
        let mut kept: Option<(usize, usize, RowExtremes)> = None;
        for row in rows {
            if let Some(value) = column.get(row)
                && y.is_drawable(value)
            {
                record_row(&mut kept, row, value);
            } else {
                if let Some((first, last, ext)) = kept.take() {
                    self.push_extremes(first, last, ext, place);
                }
                self.break_run();
            }
        }
        if let Some((first, last, ext)) = kept {
            self.push_extremes(first, last, ext, place);
        }
    }

    fn push_extremes(
        &mut self,
        first: usize,
        last: usize,
        ext: RowExtremes,
        place: &impl Fn(usize) -> Option<LinePoint>,
    ) {
        let mut prev = None;
        for row in [
            first,
            ext.min_row.min(ext.max_row),
            ext.min_row.max(ext.max_row),
            last,
        ] {
            if prev.replace(row) != Some(row)
                && let Some(point) = place(row)
            {
                self.current.push(point);
            }
        }
    }

    fn break_run(&mut self) {
        if !self.current.is_empty() {
            self.done.push(core::mem::take(&mut self.current));
        }
    }

    fn finish(mut self) -> Vec<Vec<LinePoint>> {
        self.break_run();
        self.done
    }
}

fn record_row(kept: &mut Option<(usize, usize, RowExtremes)>, row: usize, value: f64) {
    match kept {
        Some((_, last, ext)) => {
            *last = row;
            if value < ext.min {
                ext.min = value;
                ext.min_row = row;
            }
            if value > ext.max {
                ext.max = value;
                ext.max_row = row;
            }
        }
        None => {
            *kept = Some((
                row,
                row,
                RowExtremes {
                    min: value,
                    min_row: row,
                    max: value,
                    max_row: row,
                },
            ));
        }
    }
}

/// The segments between neighbouring points of `runs`, each naming the row of its later point:
/// the last row its stretch of line shows (ADR 0065).
pub(crate) fn segment_shapes(runs: &[Vec<LinePoint>]) -> Vec<RowShape> {
    let count: usize = runs.iter().map(|run| run.len().saturating_sub(1)).sum();
    let mut shapes = Vec::with_capacity(count);
    for run in runs {
        for pair in run.windows(2) {
            if let [from, to] = pair {
                shapes.push(RowShape {
                    row: to.row,
                    shape: Shape::Segment([from.point, to.point]),
                });
            }
        }
    }
    shapes
}

/// One polyline per run of `runs` that has at least two points.
pub(crate) fn polylines(runs: &[Vec<LinePoint>], stroke: Stroke) -> Vec<Command> {
    let mut commands = Vec::new();
    for run in runs {
        if run.len() >= 2 {
            let mut points = Vec::with_capacity(run.len());
            for point in run {
                points.push(point.point);
            }
            commands.push(Command::Polyline { stroke, points });
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::line;
    use crate::SeriesError;
    use crate::test_support::{closes, price_scale, time_scale, without};
    use achart_draw::{Color, Command, Dash, Length, Paint, Point, Stroke};
    use achart_view::{LogScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const STYLE: Stroke = Stroke {
        color: Paint::Color(Color::rgb(0, 0, 255)),
        width: Length::Pixels(2.0),
        dash: Dash::SOLID,
    };

    fn polyline(points: &[(f32, f32)]) -> Command {
        Command::Polyline {
            stroke: STYLE,
            points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
        }
    }

    #[test]
    fn a_line_through_the_values() {
        let drawn = line(
            &closes(&[10.0, 20.0, 15.0]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![polyline(&[(10.0, 90.0), (20.0, 80.0), (30.0, 85.0)])]),
            "one point per row"
        );
    }

    #[test]
    fn gaps_break_the_line() {
        let drawn = line(
            &closes(&[10.0, 20.0, f64::NAN, 30.0, f64::INFINITY, 40.0, 50.0]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![
                polyline(&[(10.0, 90.0), (20.0, 80.0)]),
                polyline(&[(60.0, 60.0), (70.0, 50.0)]),
            ]),
            "the lone 30 between two gaps draws nothing"
        );
    }

    #[test]
    fn a_missing_value_breaks_the_line() {
        let drawn = line(
            &without(&closes(&[10.0, 20.0, 30.0, 40.0, 50.0]), "close", &[2]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![
                polyline(&[(10.0, 90.0), (20.0, 80.0)]),
                polyline(&[(40.0, 60.0), (50.0, 50.0)]),
            ]),
            "as NaN does: the placeholder 30 isn't drawn"
        );
    }

    #[test]
    fn the_line_reaches_past_the_view() {
        let drawn = line(
            &closes(&[10.0, 20.0, 30.0, 40.0, 50.0]),
            "close",
            &time_scale(2, 4, 0.0, 20.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![polyline(&[
                (-10.0, 90.0),
                (0.0, 80.0),
                (10.0, 70.0),
                (20.0, 60.0),
                (30.0, 50.0),
            ])]),
            "rows 1 and 5 are outside the view but keep the line going to its edges"
        );
        let far = line(
            &closes(&[10.0, 20.0]),
            "close",
            &time_scale(100, 200, 0.0, 20.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(far, Ok(vec![]), "one row in reach makes no line");
    }

    #[test]
    fn a_missing_column_is_an_error() {
        assert_eq!(
            line(
                &closes(&[1.0]),
                "sma",
                &time_scale(0, 1, 0.0, 1.0),
                &price_scale(),
                STYLE
            ),
            Err(SeriesError::MissingColumn(String::from("sma"))),
            "no sma column"
        );
    }

    #[test]
    fn values_a_log_scale_cant_place_break_the_line() {
        let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
        let drawn = line(
            &closes(&[1.0, 10.0, 0.0, -5.0, 10.0, 100.0]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &log,
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![
                polyline(&[(10.0, 100.0), (20.0, 50.0)]),
                polyline(&[(50.0, 50.0), (60.0, 0.0)]),
            ]),
            "0 and -5 have no logarithm"
        );
    }

    #[test]
    fn a_pixel_column_keeps_its_first_last_lowest_and_highest_rows() {
        // 4 ns per pixel, so a row at time t is at x = t / 4 and the columns hold times 0 to
        // 3, 4 to 7 and so on.
        let values = [
            50.0, 60.0, 40.0, // first, highest, and lowest and last
            50.0, 90.0, 10.0, 50.0, // all four kept
            50.0, 52.0, 51.0, 48.0, // 51 is neither, so it's dropped
            50.0,
        ];
        let drawn = line(
            &closes(&values),
            "close",
            &time_scale(0, 40, 0.0, 10.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![polyline(&[
                (0.25, 50.0),
                (0.5, 40.0),
                (0.75, 60.0),
                (1.0, 50.0),
                (1.25, 10.0),
                (1.5, 90.0),
                (1.75, 50.0),
                (2.0, 50.0),
                (2.25, 48.0),
                (2.75, 52.0),
                (3.0, 50.0),
            ])]),
            "every row but the one at time 10"
        );
    }

    #[test]
    fn a_gap_inside_a_pixel_column_still_breaks_the_line() {
        // 8 ns per pixel: times 1 to 7 share a column, and 8 starts the next.
        let values = [50.0, 55.0, 52.0, 53.0, f64::NAN, 60.0, 58.0, 40.0];
        let drawn = line(
            &closes(&values),
            "close",
            &time_scale(0, 80, 0.0, 10.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![
                polyline(&[(0.125, 50.0), (0.25, 45.0), (0.5, 47.0)]),
                polyline(&[(0.75, 40.0), (0.875, 42.0), (1.0, 60.0)]),
            ]),
            "each side of the gap keeps its own extremes, and 52 is dropped"
        );
    }

    #[test]
    fn points_whose_x_overflows_f32_are_dropped() {
        // 10^38 pixels per nanosecond: times 4 and 5 land past f32's largest value.
        let drawn = line(
            &closes(&[50.0, 60.0, 70.0, 80.0, 90.0]),
            "close",
            &time_scale(0, 10, 0.0, 1e39),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![polyline(&[(1e38, 50.0), (2e38, 40.0), (3e38, 30.0)])]),
            "only the points with a finite x"
        );
    }

    #[test]
    fn many_rows_draw_a_few_points_per_column_and_keep_their_spikes() {
        let mut values: Vec<f64> = (0..10_000).map(|i| f64::from(i % 7)).collect();
        values[6_543] = 99.0;
        let drawn = line(
            &closes(&values),
            "close",
            &time_scale(0, 10_000, 0.0, 10.0),
            &price_scale(),
            STYLE,
        )
        .unwrap();
        let [Command::Polyline { points, .. }] = drawn.as_slice() else {
            panic!("expected one line, got {drawn:?}");
        };
        assert!(
            points.len() <= 4 * 11,
            "at most four points in each of 11 columns, got {}",
            points.len()
        );
        assert!(
            points.contains(&Point::new(6.544, 1.0)),
            "the spike at time 6544 stays: {points:?}"
        );
    }

    #[test]
    fn safe_value_range_and_drawable_scale_cover_normal_and_degenerate_scales() {
        use super::DrawableScale;
        use crate::rows::safe_y_range;
        use achart_view::{LinearScale, YScale};

        let lin =
            YScale::Linear(LinearScale::new(Span::new(0.0, 100.0), Span::new(0.0, 100.0)).unwrap());
        let range = safe_y_range(&lin).expect("normal linear scale");
        assert!(
            range.contains(&50.0) && range.contains(&-50.0),
            "positive and negative values are in linear safe range"
        );
        let drawable = DrawableScale::for_y(&lin);
        assert_eq!(
            drawable.safe_range(),
            Some(&range),
            "for_y exposes the scale's precomputed safe range"
        );
        assert!(drawable.is_drawable(50.0), "normal value is drawable");
        assert!(
            drawable.is_drawable(1e35),
            "value beyond safe range with finite f32 pixel is still drawable"
        );
        assert!(!drawable.is_drawable(f64::NAN), "NaN is not drawable");

        let log = YScale::Log(LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap());
        let log_range = safe_y_range(&log).expect("normal log scale");
        assert!(log_range.contains(&10.0), "positive value in log range");
        assert!(!log_range.contains(&0.0), "zero outside log range");

        let huge_log =
            YScale::Log(LogScale::new(Span::new(1.0, 1.0 + 1e-10), Span::new(0.0, 1e38)).unwrap());
        assert_eq!(
            safe_y_range(&huge_log),
            None,
            "log endpoint f32 pixel overflow"
        );

        for (domain, msg) in [
            (
                Span::new(1e15, 1e15 + 1.0),
                "non-finite pixel_of(lo) with finite pixel_of(hi)",
            ),
            (
                Span::new(-1e15, -1e15 - 1.0),
                "non-finite pixel_of(hi) with finite pixel_of(lo)",
            ),
        ] {
            let scale = YScale::Linear(LinearScale::new(domain, Span::new(0.0, 1e24)).unwrap());
            assert_eq!(safe_y_range(&scale), None, "{msg}");
        }
    }
}
