//! The baseline series: a line with the space between it and a base value filled in one colour
//! above the base and another under it, such as gains and losses against an entry price.

use achart_core::Dataset;
use achart_core::settings::{LineStyle, Settings, StaticField, StaticGroup, StaticSettingsSchema};
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Dash, Paint, Stroke};
use achart_view::{Frame, XScale};
use alloc::vec::Vec;

use crate::area::{BASE, fill_between};
use crate::line::{COLUMN, LinePoint, bind_column, polylines, runs, runs_y, segment_shapes};
use crate::rows::input;
use crate::{Bound, Drawn, Series, SeriesError, ValueScale, dash_setting, paint_setting};

/// How a baseline looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BaselineStyle {
    /// The value the fills meet at.
    pub base: f64,
    /// The colour between the line and the base where the values are at or above the base.
    pub above: Paint,
    /// The colour between the line and the base where the values are under it.
    pub below: Paint,
    /// The line along the values.
    pub line: Stroke,
}

impl Default for BaselineStyle {
    /// The theme's [`ColorToken::UpFill`] above 0 and [`ColorToken::DownFill`] under it, under
    /// a [`ColorToken::Neutral`] line [`LengthToken::LineWidth`] wide.
    fn default() -> Self {
        Self {
            base: 0.0,
            above: ColorToken::UpFill.into(),
            below: ColorToken::DownFill.into(),
            line: Stroke {
                color: ColorToken::Neutral.into(),
                width: LengthToken::LineWidth.into(),
                dash: Dash::SOLID,
            },
        }
    }
}

/// Draws the `f64` column `column` of `dataset` as a line, with the space between the line and
/// `style.base` filled in `style.above` where the values are at or above the base and in
/// `style.below` where they are under it.
///
/// Where the line crosses the base, the fill changes colour at the crossing. Gaps and a base
/// `y` can't place work as in [`area`](crate::area()).
///
/// The fill above comes first as one [`Command::FillTriangles`], then the fill under the base,
/// then the line as one [`Command::Polyline`] per run. Empty commands are left out.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] or [`SeriesError::MissingColumn`] when `dataset` lacks the key or
/// the column.
pub fn baseline(
    dataset: &Dataset,
    column: &str,
    x: &XScale,
    y: &impl ValueScale,
    style: BaselineStyle,
) -> Result<Vec<Command>, SeriesError> {
    Ok(baseline_commands(&runs(dataset, column, x, y)?, y, style))
}

/// The baseline series as a [`Series`]: [`baseline()`] through one `f64` column of its one input.
///
/// Its settings are `column` (`close` unless set), `base` (0 unless set), `color`
/// (`{color.neutral}` unless set), `line_style` (`solid` unless set), `above` (`{color.up-fill}`
/// unless set) and `below` (`{color.down-fill}` unless set). The axis fits the column and the
/// base, and the legend shows the column. Each segment of the line is a hit shape naming the row
/// it runs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Baseline;

impl Baseline {
    /// The baseline's settings.
    pub const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[
        StaticGroup::inputs("Inputs", &[COLUMN]),
        StaticGroup::style(
            "Style",
            &[
                BASE,
                StaticField::colour("color", "Line colour", "{color.neutral}").primary(),
                StaticField::line_style("line_style", "Line style", LineStyle::Solid),
                StaticField::colour("above", "Above", "{color.up-fill}"),
                StaticField::colour("below", "Below", "{color.down-fill}"),
            ],
        ),
    ]);
}

impl Series for Baseline {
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
        let default = BaselineStyle::default();
        let style = BaselineStyle {
            base: settings.f64("base")?,
            above: paint_setting(settings, "above")?,
            below: paint_setting(settings, "below")?,
            line: Stroke {
                color: paint_setting(settings, "color")?,
                dash: dash_setting(settings, "line_style")?,
                ..default.line
            },
        };
        let runs = runs_y(
            input(inputs, 0)?,
            settings.str("column")?,
            &frame.x,
            &frame.y,
        )?;
        Ok(Drawn {
            commands: baseline_commands(&runs, &frame.y, style),
            shapes: segment_shapes(&runs),
        })
    }
}

/// The commands of a baseline along `runs`, as [`baseline()`] documents them.
fn baseline_commands(
    runs: &[Vec<LinePoint>],
    y: &impl ValueScale,
    style: BaselineStyle,
) -> Vec<Command> {
    let [above, below] = fill_between(runs, style.base, y);
    let mut commands = Vec::new();
    if !above.is_empty() {
        commands.push(Command::FillTriangles {
            color: style.above,
            triangles: above,
        });
    }
    if !below.is_empty() {
        commands.push(Command::FillTriangles {
            color: style.below,
            triangles: below,
        });
    }
    commands.extend(polylines(runs, style.line));
    commands
}

#[cfg(test)]
mod tests {
    use super::{BaselineStyle, baseline};
    use crate::SeriesError;
    use crate::test_support::{closes, price_scale, time_scale};
    use achart_draw::{Color, Command, Dash, Length, Paint, Point, Stroke};
    use achart_view::{LinearScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const GREEN: Paint = Paint::Color(Color::rgb(0, 255, 0));
    const RED: Paint = Paint::Color(Color::rgb(255, 0, 0));
    const STYLE: BaselineStyle = BaselineStyle {
        base: 50.0,
        above: GREEN,
        below: RED,
        line: Stroke {
            color: Paint::Color(Color::rgb(0, 0, 255)),
            width: Length::Pixels(2.0),
            dash: Dash::SOLID,
        },
    };

    fn triangles(color: Paint, triangles: &[[(f32, f32); 3]]) -> Command {
        Command::FillTriangles {
            color,
            triangles: triangles
                .iter()
                .map(|corners| corners.map(|(x, y)| Point::new(x, y)))
                .collect(),
        }
    }

    /// The colour of each fill command in `drawn`, in order.
    fn fill_colors(drawn: &[Command]) -> Vec<Paint> {
        drawn
            .iter()
            .filter_map(|command| match command {
                Command::FillTriangles { color, .. } => Some(*color),
                Command::FillRects { .. }
                | Command::Segments { .. }
                | Command::Polyline { .. }
                | Command::StrokeRects { .. }
                | Command::Text { .. }
                | Command::Shadow { .. }
                | Command::Clip { .. } => None,
            })
            .collect()
    }

    /// `values` at rows 10 pixels apart, where a value is 100 minus its pixel, so the base of 50
    /// is at pixel 50.
    fn draw(values: &[f64]) -> Vec<Command> {
        baseline(
            &closes(values),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        )
        .unwrap()
    }

    #[test]
    fn each_side_of_the_base_has_its_colour() {
        assert_eq!(
            draw(&[60.0, 70.0, 30.0]),
            vec![
                triangles(
                    GREEN,
                    &[
                        [(10.0, 40.0), (20.0, 30.0), (20.0, 50.0)],
                        [(10.0, 40.0), (20.0, 50.0), (10.0, 50.0)],
                        [(20.0, 30.0), (25.0, 50.0), (20.0, 50.0)],
                    ]
                ),
                triangles(RED, &[[(25.0, 50.0), (30.0, 70.0), (30.0, 50.0)]]),
                Command::Polyline {
                    stroke: STYLE.line,
                    points: vec![
                        Point::new(10.0, 40.0),
                        Point::new(20.0, 30.0),
                        Point::new(30.0, 70.0),
                    ],
                },
            ],
            "the fall from 70 to 30 changes colour where it crosses 50"
        );
    }

    #[test]
    fn a_rise_through_the_base_splits_too() {
        assert_eq!(
            draw(&[40.0, 60.0]).get(..2),
            Some(
                &[
                    triangles(GREEN, &[[(15.0, 50.0), (20.0, 40.0), (20.0, 50.0)]]),
                    triangles(RED, &[[(10.0, 60.0), (15.0, 50.0), (10.0, 50.0)]]),
                ][..]
            ),
            "the rise from 40 to 60 is red until it crosses 50"
        );
    }

    #[test]
    fn values_on_the_base_take_the_side_of_their_neighbour() {
        let cases: [(&[f64], &[Paint], &str); 5] = [
            (&[50.0, 60.0], &[GREEN], "leaving the base upward"),
            (&[40.0, 50.0], &[RED], "reaching the base from below"),
            (&[50.0, 50.0], &[], "along the base fills nothing"),
            (&[60.0, 60.0, 40.0, 40.0], &[GREEN, RED], "both sides"),
            (&[30.0, 40.0], &[RED], "only below, so no empty green"),
        ];
        for (values, colors, case) in cases {
            assert_eq!(fill_colors(&draw(values)), colors, "{case}");
        }
    }

    #[test]
    fn sides_follow_the_values_on_a_reversed_scale() {
        // Values grow downward here, so 60 is drawn under the base of 50.
        let reversed = LinearScale::new(Span::new(0.0, 100.0), Span::new(0.0, 100.0)).unwrap();
        let drawn = baseline(
            &closes(&[60.0, 60.0]),
            "close",
            &time_scale(0, 10, 0.0, 100.0),
            &reversed,
            STYLE,
        )
        .unwrap();
        assert_eq!(fill_colors(&drawn), [GREEN], "60 is above 50 in value");
    }

    #[test]
    fn a_missing_column_is_an_error() {
        assert_eq!(
            baseline(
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
