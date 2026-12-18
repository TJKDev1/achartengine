//! The area series: a line with the space between it and a base value filled.

use achart_core::Dataset;
use achart_core::settings::{Settings, StaticField, StaticGroup, StaticSettingsSchema};
use achart_draw::theme::{ColorToken, DashToken, LengthToken};
use achart_draw::{Command, Paint, Point, Stroke};
use achart_view::{Frame, XScale};
use alloc::vec::Vec;

use crate::line::{COLUMN, LinePoint, bind_column, polylines, runs, runs_y, segment_shapes};
use crate::rows::{input, to_f32};
use crate::{Bound, Drawn, Series, SeriesError, ValueScale, dash_setting, paint_setting};

/// How an area looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AreaStyle {
    /// The line along the values.
    pub line: Stroke,
    /// The colour between the line and the base.
    pub fill: Paint,
    /// The value the fill reaches to. To fill to the bottom of a chart, pass the value at its
    /// bottom edge.
    pub base: f64,
}

impl Default for AreaStyle {
    /// The theme's line, [`ColorToken::Line`] at [`LengthToken::LineWidth`], over its
    /// [`ColorToken::AreaFill`], filled to 0.
    fn default() -> Self {
        Self {
            line: Stroke {
                color: ColorToken::Line.into(),
                width: LengthToken::LineWidth.into(),
                dash: DashToken::Series1.into(),
            },
            fill: ColorToken::AreaFill.into(),
            base: 0.0,
        }
    }
}

/// Draws the `f64` column `column` of `dataset` as a line, with the space between the line and
/// `style.base` filled.
///
/// The line breaks where [`line`](crate::line()) breaks, and each run of the line fills on its
/// own, so a gap stays empty. When `y` can't place the base, such as 0 on a log scale, only the
/// line is drawn.
///
/// The fill comes first as one [`Command::FillTriangles`], then the line as one
/// [`Command::Polyline`] per run. Empty commands are left out.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] or [`SeriesError::MissingColumn`] when `dataset` lacks the key or
/// the column.
pub fn area(
    dataset: &Dataset,
    column: &str,
    x: &XScale,
    y: &impl ValueScale,
    style: AreaStyle,
) -> Result<Vec<Command>, SeriesError> {
    Ok(area_commands(&runs(dataset, column, x, y)?, y, style))
}

/// The area series as a [`Series`]: [`area()`] through one `f64` column of its one input.
///
/// Its settings are `column` (`close` unless set), `base` (0 unless set), `color` (`{color.line}`
/// unless set), `line_style` (`{dash.series-1}` unless set) and `fill` (`{color.area-fill}`
/// unless set). The axis fits the column and the base, and the legend shows the column. Each
/// segment of the line is a hit shape naming the row it runs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area;

impl Area {
    /// The area's settings.
    pub const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[
        StaticGroup::inputs("Inputs", &[COLUMN]),
        StaticGroup::style(
            "Style",
            &[
                BASE,
                StaticField::colour("color", "Line colour", "{color.line}").primary(),
                StaticField::line_style_token("line_style", "Line style", "{dash.series-1}"),
                StaticField::colour("fill", "Fill", "{color.area-fill}"),
            ],
        ),
    ]);
}

/// The `base` setting of the area, baseline and histogram series: any finite value.
pub(crate) const BASE: StaticField =
    StaticField::f64("base", "Base", 0.0, f64::MIN..=f64::MAX, 1.0);

impl Series for Area {
    fn settings(&self) -> StaticSettingsSchema {
        Self::SETTINGS
    }

    fn bind(&self, settings: &Settings) -> Result<Bound, SeriesError> {
        let base = settings.f64("base")?;
        bind_column(settings, &[base])
    }

    fn draw(
        &self,
        settings: &Settings,
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        let default = AreaStyle::default();
        let style = AreaStyle {
            line: Stroke {
                color: paint_setting(settings, "color")?,
                dash: dash_setting(settings, "line_style")?,
                ..default.line
            },
            fill: paint_setting(settings, "fill")?,
            base: settings.f64("base")?,
        };
        let runs = runs_y(
            input(inputs, 0)?,
            settings.str("column")?,
            &frame.x,
            &frame.y,
        )?;
        Ok(Drawn {
            commands: area_commands(&runs, &frame.y, style),
            shapes: segment_shapes(&runs),
        })
    }
}

/// The commands of an area along `runs`, as [`area()`] documents them.
fn area_commands(runs: &[Vec<LinePoint>], y: &impl ValueScale, style: AreaStyle) -> Vec<Command> {
    let [mut triangles, below] = fill_between(runs, style.base, y);
    triangles.extend(below);
    let mut commands = Vec::new();
    if !triangles.is_empty() {
        commands.push(Command::FillTriangles {
            color: style.fill,
            triangles,
        });
    }
    commands.extend(polylines(runs, style.line));
    commands
}

/// The triangles that fill between each of `runs` and `base`: first those where the values are
/// at or above `base`, then those where they are under it. Both are empty when `y` can't place
/// `base`.
///
/// A segment that crosses the base is split where it crosses, so each part fills on its own
/// side.
pub(crate) fn fill_between(
    runs: &[Vec<LinePoint>],
    base: f64,
    y: &impl ValueScale,
) -> [Vec<[Point; 3]>; 2] {
    let mut sides = [Vec::new(), Vec::new()];
    let base_y = to_f32(y.pixel_of(base));
    if !base_y.is_finite() {
        return sides;
    }
    for run in runs {
        for pair in run.windows(2) {
            let [from, to] = pair else {
                continue;
            };
            let on_base = |point: Point| Point::new(point.x, base_y);
            let (a, b) = (from.point, to.point);
            let (from_side, to_side) = (from.value - base, to.value - base);
            if from_side == 0.0 && to_side == 0.0 {
                continue;
            }
            // A value on the base doesn't cross it: the segment fills on the side of the other
            // value. Values closer to the base than an f32 pixel step can straddle it while both
            // pixels sit on the base, and splitting those would divide 0 by 0.
            let rise = a.y - b.y;
            let crosses =
                from_side.min(to_side) < 0.0 && from_side.max(to_side) > 0.0 && rise != 0.0;
            if crosses {
                let t = (a.y - base_y) / rise;
                let crossing = Point::new(a.x + t * (b.x - a.x), base_y);
                Side::of(from_side)
                    .of_mut(&mut sides)
                    .push([a, crossing, on_base(a)]);
                Side::of(to_side)
                    .of_mut(&mut sides)
                    .push([crossing, b, on_base(b)]);
            } else {
                Side::of(from_side + to_side)
                    .of_mut(&mut sides)
                    .extend([[a, b, on_base(b)], [a, on_base(b), on_base(a)]]);
            }
        }
    }
    sides
}

/// Which side of the base a part of the fill is on.
#[derive(Clone, Copy)]
enum Side {
    AtOrAbove,
    Under,
}

impl Side {
    /// The side of a value `distance` from the base, positive above it.
    fn of(distance: f64) -> Self {
        if distance >= 0.0 {
            Self::AtOrAbove
        } else {
            Self::Under
        }
    }

    /// This side's triangles in `sides`, which holds those at or above the base, then those under.
    fn of_mut(self, sides: &mut [Vec<[Point; 3]>; 2]) -> &mut Vec<[Point; 3]> {
        let [at_or_above, under] = sides;
        match self {
            Self::AtOrAbove => at_or_above,
            Self::Under => under,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AreaStyle, area};
    use crate::SeriesError;
    use crate::test_support::{closes, price_scale, time_scale};
    use achart_draw::{Color, Command, Dash, Length, Paint, Point, Stroke};
    use achart_view::{LogScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const LINE: Stroke = Stroke {
        color: Paint::Color(Color::rgb(0, 0, 255)),
        width: Length::Pixels(2.0),
        dash: Dash::SOLID,
    };
    const FILL: Paint = Paint::Color(Color::rgb(0, 0, 128));
    const STYLE: AreaStyle = AreaStyle {
        line: LINE,
        fill: FILL,
        base: 0.0,
    };

    fn polyline(points: &[(f32, f32)]) -> Command {
        Command::Polyline {
            stroke: LINE,
            points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
        }
    }

    fn triangles(color: Paint, triangles: &[[(f32, f32); 3]]) -> Command {
        Command::FillTriangles {
            color,
            triangles: triangles
                .iter()
                .map(|corners| corners.map(|(x, y)| Point::new(x, y)))
                .collect(),
        }
    }

    #[test]
    fn the_fill_runs_from_the_line_to_the_base() {
        // Rows 10 pixels apart, and a value is 100 minus its pixel, so the base of 0 is at 100.
        let drawn = area(
            &closes(&[10.0, 20.0, -20.0]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![
                triangles(
                    FILL,
                    &[
                        [(10.0, 90.0), (20.0, 80.0), (20.0, 100.0)],
                        [(10.0, 90.0), (20.0, 100.0), (10.0, 100.0)],
                        [(20.0, 80.0), (25.0, 100.0), (20.0, 100.0)],
                        [(25.0, 100.0), (30.0, 120.0), (30.0, 100.0)],
                    ]
                ),
                polyline(&[(10.0, 90.0), (20.0, 80.0), (30.0, 120.0)]),
            ]),
            "a trapezoid under the first segment, and the second split where it crosses 0"
        );
    }

    #[test]
    fn touching_the_base_isnt_crossing_it() {
        let drawn = area(
            &closes(&[0.0, 0.0, 10.0, 0.0, -10.0]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![
                triangles(
                    FILL,
                    &[
                        [(20.0, 100.0), (30.0, 90.0), (30.0, 100.0)],
                        [(20.0, 100.0), (30.0, 100.0), (20.0, 100.0)],
                        [(30.0, 90.0), (40.0, 100.0), (40.0, 100.0)],
                        [(30.0, 90.0), (40.0, 100.0), (30.0, 100.0)],
                        [(40.0, 100.0), (50.0, 110.0), (50.0, 100.0)],
                        [(40.0, 100.0), (50.0, 100.0), (40.0, 100.0)],
                    ]
                ),
                polyline(&[
                    (10.0, 100.0),
                    (20.0, 100.0),
                    (30.0, 90.0),
                    (40.0, 100.0),
                    (50.0, 110.0)
                ]),
            ]),
            "nothing along 0, and a segment from or to 0 fills on the side of its other value"
        );
        let flat = area(
            &closes(&[0.0, 0.0]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            flat,
            Ok(vec![polyline(&[(10.0, 100.0), (20.0, 100.0)])]),
            "a line along the base fills nothing, so there is no empty fill command"
        );
    }

    #[test]
    fn values_a_hair_either_side_of_the_base_dont_split() {
        let drawn = area(
            &closes(&[50.0 + 1e-9, 50.0 - 1e-9, 50.0 + 1e-9]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            AreaStyle {
                base: 50.0,
                ..STYLE
            },
        );
        let Ok([Command::FillTriangles { triangles, .. }, _]) = drawn.as_deref() else {
            panic!("expected a fill and a line, got {drawn:?}");
        };
        let corners: Vec<Point> = triangles.iter().flatten().copied().collect();
        assert_eq!(
            corners.len(),
            12,
            "two triangles for each of the two segments"
        );
        assert!(
            corners.iter().all(|c| c.x.is_finite() && c.y.is_finite()),
            "the values cross 50 but their pixels don't, so nothing divides 0 by 0: {corners:?}"
        );
    }

    #[test]
    fn gaps_stay_empty() {
        let drawn = area(
            &closes(&[10.0, 20.0, f64::NAN, 30.0]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![
                triangles(
                    FILL,
                    &[
                        [(10.0, 90.0), (20.0, 80.0), (20.0, 100.0)],
                        [(10.0, 90.0), (20.0, 100.0), (10.0, 100.0)],
                    ]
                ),
                polyline(&[(10.0, 90.0), (20.0, 80.0)]),
            ]),
            "nothing across the NaN, and nothing for the lone 30"
        );
    }

    #[test]
    fn a_base_the_scale_cant_place_draws_only_the_line() {
        let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
        let drawn = area(
            &closes(&[1.0, 10.0]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &log,
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![polyline(&[(10.0, 100.0), (20.0, 50.0)])]),
            "0 has no logarithm"
        );
        let empty = area(
            &closes(&[]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(empty, Ok(vec![]), "no rows draw nothing");
    }

    #[test]
    fn a_missing_column_is_an_error() {
        assert_eq!(
            area(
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
}
