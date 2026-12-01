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
    let times = time_key(dataset)?;
    let values = f64_column(dataset, column)?;
    let rows = visible(times, x);
    let mut commands = Vec::new();
    let mut run = Vec::new();
    for (&time, &value) in times.iter().zip(values).take(rows.end).skip(rows.start) {
        let point = Point::new(to_f32(x.pixel_of(time)), to_f32(y.pixel_of(value)));
        if point.x.is_finite() && point.y.is_finite() {
            run.push(point);
        } else {
            end_run(&mut commands, &mut run, stroke);
        }
    }
    end_run(&mut commands, &mut run, stroke);
    Ok(commands)
}

/// Adds `run` to `commands` as a polyline if it has at least two points, and empties it.
fn end_run(commands: &mut Vec<Command>, run: &mut Vec<Point>, stroke: Stroke) {
    let points = core::mem::take(run);
    if points.len() >= 2 {
        commands.push(Command::Polyline { stroke, points });
    }
}

#[cfg(test)]
mod tests {
    use super::line;
    use crate::SeriesError;
    use crate::test_support::{bars, price_scale, time_scale};
    use achart_draw::{Color, Command, Point, Stroke};
    use achart_view::{LogScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const STYLE: Stroke = Stroke {
        color: Color::rgb(0, 0, 255),
        width: 2.0,
    };

    /// Bars whose closes are `closes`, at times 1, 2, 3 and so on.
    fn closes(closes: &[f64]) -> achart_core::Dataset {
        let rows: Vec<(i64, [f64; 4])> = (1..)
            .zip(closes)
            .map(|(t, &close)| (t, [close; 4]))
            .collect();
        bars(&rows)
    }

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
