//! The line series: one column drawn as a line through its values.

use achart_core::Dataset;
use achart_draw::{Command, Point, Stroke};
use achart_view::TimeScale;
use alloc::vec::Vec;

use crate::rows::{f64_column, time_key, to_f32, visible};
use crate::{SeriesError, ValueScale};

/// Draws the `f64` column `column` of `dataset` as a line, one point per row.
///
/// A value whose pixel position is NaN or infinite breaks the line, so each run of drawable
/// values becomes its own [`Command::Polyline`]. NaN and infinite values break it, and so do
/// values of 0 or below on a log scale. A run of one value has no line to draw and is left out.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] or [`SeriesError::MissingColumn`] when `dataset` lacks the key or
/// the column.
pub fn line(
    dataset: &Dataset,
    column: &str,
    x: &TimeScale,
    y: &impl ValueScale,
    stroke: Stroke,
) -> Result<Vec<Command>, SeriesError> {
    Ok(polylines(&runs(dataset, column, x, y)?, stroke))
}

/// A point of a line and the value it was placed from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LinePoint {
    pub(crate) point: Point,
    pub(crate) value: f64,
}

/// The rows of `column` in view, placed by `x` and `y`, split into runs wherever a value's pixel
/// position is NaN or infinite. Every run has at least one point.
pub(crate) fn runs(
    dataset: &Dataset,
    column: &str,
    x: &TimeScale,
    y: &impl ValueScale,
) -> Result<Vec<Vec<LinePoint>>, SeriesError> {
    let times = time_key(dataset)?;
    let values = f64_column(dataset, column)?;
    let rows = visible(times, x);
    let mut runs = Vec::new();
    let mut run = Vec::new();
    for row in rows {
        let (Some(&time), Some(value)) = (times.get(row), values.get(row)) else {
            continue;
        };
        let point = Point::new(to_f32(x.pixel_of(time)), to_f32(y.pixel_of(value)));
        if point.x.is_finite() && point.y.is_finite() {
            run.push(LinePoint { point, value });
        } else if !run.is_empty() {
            runs.push(core::mem::take(&mut run));
        }
    }
    if !run.is_empty() {
        runs.push(run);
    }
    Ok(runs)
}

/// One polyline per run of `runs` that has at least two points.
pub(crate) fn polylines(runs: &[Vec<LinePoint>], stroke: Stroke) -> Vec<Command> {
    runs.iter()
        .filter(|run| run.len() >= 2)
        .map(|run| Command::Polyline {
            stroke,
            points: run.iter().map(|point| point.point).collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::line;
    use crate::SeriesError;
    use crate::test_support::{closes, price_scale, time_scale, without};
    use achart_draw::{Color, Command, Point, Stroke};
    use achart_view::{LogScale, Span};
    use alloc::string::String;
    use alloc::vec;

    const STYLE: Stroke = Stroke {
        color: Color::rgb(0, 0, 255),
        width: 2.0,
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
}
