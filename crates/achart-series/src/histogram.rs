//! The histogram series: one column drawn as vertical bars from a base value, such as volume
//! from 0 or a MACD histogram around 0.

use achart_core::settings::{
    Settings, StaticChoice, StaticField, StaticGroup, StaticSettingsSchema, StaticValue,
};
use achart_core::{ColumnType, Dataset};
use achart_draw::theme::ColorToken;
use achart_draw::{Command, Paint, Rect};
use achart_view::{Frame, Shape, XScale};
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use crate::area::BASE;
use crate::line::DrawableScale;
use crate::rows::{
    Columns, F64Column, bar_width, f64_column, fit, input, time_key, time_keyed, to_f32,
};
use crate::{Bound, Drawn, LegendValue, RowShape, Series, SeriesError, ValueScale, paint_setting};

/// How a histogram looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HistogramStyle {
    /// How the bars are coloured.
    pub colors: HistogramColors,
    /// How much of the space between neighbouring bars a bar fills, from 0 to 1.
    pub bar_fraction: f32,
    /// The value the bars start from.
    pub base: f64,
}

/// How a histogram picks the colour of each bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HistogramColors {
    /// Every bar in one colour.
    One(Paint),
    /// `above` for values at or above the base, `below` for values under it.
    BySign {
        /// The colour of bars at or above the base.
        above: Paint,
        /// The colour of bars under the base.
        below: Paint,
    },
    /// `up` for rows that close at or above their open, `down` for the others, as candles are
    /// coloured. The dataset needs `f64` columns `open` and `close`.
    ByBar {
        /// The colour of rows that close at or above their open.
        up: Paint,
        /// The colour of rows that close below their open.
        down: Paint,
    },
}

impl Default for HistogramStyle {
    /// Bars in the theme's [`ColorToken::Neutral`] from 0 that fill 70% of the space between
    /// bars.
    fn default() -> Self {
        Self {
            colors: HistogramColors::One(ColorToken::Neutral.into()),
            bar_fraction: 0.7,
            base: 0.0,
        }
    }
}

/// Draws the `f64` column `column` of `dataset` as bars from `style.base` to each value.
///
/// Bars fill `style.bar_fraction` of the smallest gap between neighbouring rows, and are at
/// least one pixel wide, as candle bodies are. A value equal to the base gives a bar with no
/// height, which draws nothing. A row is left out when its value, or the pixel a scale gives it
/// or the base, is NaN or infinite, and with [`HistogramColors::ByBar`] when its open or close
/// is. On a log scale the base has to be above 0.
///
/// Of the rows in one pixel column of `x`, only the bar reaching furthest above the base and
/// the one reaching furthest under it are drawn, since they would hide the others. Bars are
/// spaced as candle bodies are.
///
/// The bars of each colour are one [`Command::FillRects`]: the `above` or `up` bars first, then
/// the `below` or `down` bars. An empty one is left out.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] or [`SeriesError::MissingColumn`] when `dataset` lacks the key,
/// the column, or the `open` and `close` columns [`HistogramColors::ByBar`] needs.
pub fn histogram(
    dataset: &Dataset,
    column: &str,
    x: &XScale,
    y: &impl ValueScale,
    style: HistogramStyle,
) -> Result<Vec<Command>, SeriesError> {
    histogram_drawn(dataset, column, x, &DrawableScale::new(y), style, None)
}

/// The histogram series as a [`Series`]: [`histogram()`] of one `f64` column of its one input.
///
/// The axis fits the column and the base, and the legend shows the column. Each bar is a hit
/// shape naming the row whose value it draws.
///
/// # Settings
///
/// - `column`: the column, `volume` unless set.
/// - `colors`: `one` for every bar in `color`, `by-sign` for `above` at or above the base and
///   `below` under it, or `by-bar` for `up` and `down` by whether the row closes at or above
///   its open, which reads the `open` and `close` columns too. `one` unless set.
/// - `base`: the value bars start from, 0 unless set.
/// - `bar_fraction`: how much of the space between bars a bar fills, 0.7 unless set.
/// - `color`: the bar colour when `colors` is `one`, `{color.neutral}` unless set.
/// - `above` and `below`: the colours when `colors` is `by-sign`, `{color.up}` and `{color.down}`
///   unless set.
/// - `up` and `down`: the colours when `colors` is `by-bar`, `{color.volume-up}` and
///   `{color.volume-down}` unless set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Histogram;

impl Histogram {
    /// The histogram's settings.
    pub const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[
        // `colors` decides which columns the series reads, so it is an input (ADR 0062).
        StaticGroup::inputs(
            "Inputs",
            &[
                StaticField::column("column", "Source", "volume", &[ColumnType::F64]),
                StaticField::choice("colors", "Colours", "one", COLORS),
            ],
        ),
        StaticGroup::style(
            "Style",
            &[
                BASE,
                StaticField::f64("bar_fraction", "Bar width", 0.7, 0.0..=1.0, 0.05),
                StaticField::colour("color", "Colour", "{color.neutral}")
                    .primary()
                    .with_when("colors", &[StaticValue::Str("one")]),
                StaticField::colour("above", "Above", "{color.up}")
                    .with_when("colors", &[StaticValue::Str("by-sign")]),
                StaticField::colour("below", "Below", "{color.down}")
                    .with_when("colors", &[StaticValue::Str("by-sign")]),
                StaticField::colour("up", "Up", "{color.volume-up}")
                    .with_when("colors", &[StaticValue::Str("by-bar")]),
                StaticField::colour("down", "Down", "{color.volume-down}")
                    .with_when("colors", &[StaticValue::Str("by-bar")]),
            ],
        ),
    ]);
}

/// The options of the histogram's `colors` setting.
const COLORS: &[StaticChoice] = &[
    StaticChoice {
        value: "one",
        label: "One colour",
    },
    StaticChoice {
        value: "by-sign",
        label: "Above and below the base",
    },
    StaticChoice {
        value: "by-bar",
        label: "Up and down bars",
    },
];

impl Series for Histogram {
    fn settings(&self) -> StaticSettingsSchema {
        Self::SETTINGS
    }

    fn bind(&self, settings: &Settings) -> Result<Bound, SeriesError> {
        let style = histogram_style(settings)?;
        let column = settings.str("column")?;
        let mut columns = vec![column];
        match style.colors {
            // A dataset holds each column once, so a histogram of `close` asks for it once.
            HistogramColors::ByBar { .. } => {
                for name in ["open", "close"] {
                    if name != column {
                        columns.push(name);
                    }
                }
            }
            HistogramColors::One(_) | HistogramColors::BySign { .. } => {}
        }
        let paint = match style.colors {
            HistogramColors::One(paint)
            | HistogramColors::BySign { above: paint, .. }
            | HistogramColors::ByBar { up: paint, .. } => paint,
        };
        Ok(Bound {
            inputs: vec![time_keyed(&columns)],
            fit: fit(0, &[column], &[style.base]),
            legend: vec![LegendValue {
                input: 0,
                column: column.into(),
                label: column.into(),
                paint,
            }],
        })
    }

    fn draw(
        &self,
        settings: &Settings,
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        let style = histogram_style(settings)?;
        let column = settings.str("column")?;
        let mut shapes = Vec::new();
        let data = input(inputs, 0)?;
        let y = DrawableScale::for_y(&frame.y);
        let commands = histogram_drawn(data, column, &frame.x, &y, style, Some(&mut shapes))?;
        Ok(Drawn { commands, shapes })
    }
}

/// The style the histogram series' settings give.
fn histogram_style(settings: &Settings) -> Result<HistogramStyle, SeriesError> {
    let colors = match settings.str("colors")? {
        "by-sign" => HistogramColors::BySign {
            above: paint_setting(settings, "above")?,
            below: paint_setting(settings, "below")?,
        },
        "by-bar" => HistogramColors::ByBar {
            up: paint_setting(settings, "up")?,
            down: paint_setting(settings, "down")?,
        },
        // `one`, and a value the schema doesn't list, which the host refuses before a draw.
        _ => HistogramColors::One(paint_setting(settings, "color")?),
    };
    Ok(HistogramStyle {
        colors,
        bar_fraction: to_f32(settings.f64("bar_fraction")?),
        base: settings.f64("base")?,
    })
}

/// [`histogram()`]'s commands. With `shapes`, it adds a hit shape for each bar naming its row;
/// the plain function passes none, so it builds no shapes.
#[expect(
    clippy::too_many_arguments,
    reason = "the plain function's five, and where to put the shapes"
)]
pub(crate) fn histogram_drawn<S: ValueScale>(
    dataset: &Dataset,
    column: &str,
    x: &XScale,
    y: &DrawableScale<'_, S>,
    style: HistogramStyle,
    mut shapes: Option<&mut Vec<RowShape>>,
) -> Result<Vec<Command>, SeriesError> {
    let times = time_key(dataset)?;
    let values = f64_column(dataset, column)?;
    let (sorting, colors) = Sorting::new(dataset, style)?;
    let base = to_f32(y.pixel_of(style.base));
    if !base.is_finite() {
        return Ok(Vec::new());
    }
    let columns = Columns::in_view(times, x);
    let width = bar_width(columns.spacing(), style.bar_fraction);
    let (mut above_or_up, mut below_or_down) = (Vec::new(), Vec::new());
    if let Some(shapes) = shapes.as_deref_mut() {
        shapes.reserve(columns.rows().len());
    }
    for column in columns.rows() {
        for bar in column_tallest(column.clone(), values, y, &sorting, style.base) {
            let Some(bar) = bar else {
                continue;
            };
            let Some(&time) = times.get(bar.row) else {
                continue;
            };
            let center = to_f32(x.pixel_of(time));
            if !center.is_finite() {
                continue;
            }
            let top = to_f32(y.pixel_of(bar.value));
            let rect = Rect {
                x: center - width / 2.0,
                y: top.min(base),
                width,
                height: (top - base).abs(),
            };
            if let Some(shapes) = shapes.as_deref_mut() {
                shapes.push(RowShape {
                    row: bar.row,
                    shape: Shape::Rect(rect),
                });
            }
            match bar.group {
                Group::AboveOrUp => above_or_up.push(rect),
                Group::BelowOrDown => below_or_down.push(rect),
            }
        }
    }
    Ok(fill_commands(above_or_up, below_or_down, &colors))
}

fn fill_commands(
    above_or_up: Vec<Rect>,
    below_or_down: Vec<Rect>,
    colors: &GroupColors,
) -> Vec<Command> {
    let mut commands = Vec::new();
    if !above_or_up.is_empty() {
        commands.push(Command::FillRects {
            color: colors.above_or_up,
            rects: above_or_up,
        });
    }
    if !below_or_down.is_empty() {
        commands.push(Command::FillRects {
            color: colors.below_or_down,
            rects: below_or_down,
        });
    }
    commands
}

/// A bar [`histogram`] can draw, with the row and value it came from.
#[derive(Clone, Copy)]
struct HistogramBar {
    row: usize,
    value: f64,
    group: Group,
}

/// Of the bars of one pixel column, the one reaching highest at or above `base` and the one
/// reaching lowest under it, in row order. Bars between them would be hidden behind them, so a
/// column draws at most two bars however many rows it holds. Of bars that tie, the first is
/// kept.
fn column_tallest<S: ValueScale>(
    rows: Range<usize>,
    values: F64Column<'_>,
    y: &DrawableScale<'_, S>,
    sorting: &Sorting<'_>,
    base: f64,
) -> [Option<HistogramBar>; 2] {
    let (low, high) = if let Some(safe) = y.safe_range()
        && sorting.blocks_all_finite(rows.clone())
        && let Some(ext) = values
            .blocks()
            .extremes_in_range(values.values(), rows.clone(), safe)
    {
        (Some((ext.min_row, ext.min)), Some((ext.max_row, ext.max)))
    } else {
        let mut low: Option<(usize, f64)> = None;
        let mut high: Option<(usize, f64)> = None;
        for row in rows {
            let Some(value) = values.get(row) else {
                continue;
            };
            if !y.is_drawable(value) || sorting.group(row, value).is_none() {
                continue;
            }
            if low.is_none_or(|(_, cur)| value < cur) {
                low = Some((row, value));
            }
            if high.is_none_or(|(_, cur)| value > cur) {
                high = Some((row, value));
            }
        }
        (low, high)
    };
    let low =
        match low {
            Some((row, value)) if value < base => sorting
                .group(row, value)
                .map(|group| HistogramBar { row, value, group }),
            _ => None,
        };
    let high = match high {
        Some((row, value)) if value >= base => sorting
            .group(row, value)
            .map(|group| HistogramBar { row, value, group }),
        _ => None,
    };
    // `low` has `value < base` and `high` has `value >= base`, so their rows are distinct.
    match (low, high) {
        (Some(a), Some(b)) if a.row >= b.row => [Some(b), Some(a)],
        pair => [pair.0, pair.1],
    }
}

/// The two groups [`histogram`] sorts bars into, each drawn in one colour.
#[derive(Clone, Copy)]
enum Group {
    /// Values at or above the base, rows that close at or above their open, or every bar when
    /// there is one colour.
    AboveOrUp,
    /// Values under the base, or rows that close below their open.
    BelowOrDown,
}

/// The colour of each [`Group`].
struct GroupColors {
    above_or_up: Paint,
    below_or_down: Paint,
}

/// How [`histogram`] sorts bars into [`Group`]s, with the columns it reads.
enum Sorting<'a> {
    AllAboveOrUp,
    AtOrAbove(f64),
    UpOrDown {
        opens: F64Column<'a>,
        closes: F64Column<'a>,
    },
}

impl<'a> Sorting<'a> {
    /// The sorting for `style` and the colour of each group, reading the columns the sorting
    /// needs from `dataset`.
    fn new(
        dataset: &'a Dataset,
        style: HistogramStyle,
    ) -> Result<(Self, GroupColors), SeriesError> {
        let both = |above_or_up, below_or_down| GroupColors {
            above_or_up,
            below_or_down,
        };
        Ok(match style.colors {
            HistogramColors::One(color) => (Self::AllAboveOrUp, both(color, color)),
            HistogramColors::BySign { above, below } => {
                (Self::AtOrAbove(style.base), both(above, below))
            }
            HistogramColors::ByBar { up, down } => (
                Self::UpOrDown {
                    opens: f64_column(dataset, "open")?,
                    closes: f64_column(dataset, "close")?,
                },
                both(up, down),
            ),
        })
    }

    /// Whether every precomputed block touching `rows` satisfies the sorting's auxiliary columns.
    fn blocks_all_finite(&self, rows: Range<usize>) -> bool {
        let finite = f64::NEG_INFINITY..f64::INFINITY;
        match *self {
            Self::AllAboveOrUp | Self::AtOrAbove(_) => true,
            Self::UpOrDown { opens, closes } => {
                opens.blocks().all_in_range(rows.clone(), &finite)
                    && closes.blocks().all_in_range(rows, &finite)
            }
        }
    }

    /// The group of the bar for `value` at `row`, or `None` if the row has no finite open and
    /// close to decide by, as candles leave such a row out.
    fn group(&self, row: usize, value: f64) -> Option<Group> {
        let above_or_up = match *self {
            Self::AllAboveOrUp => true,
            Self::AtOrAbove(base) => value >= base,
            Self::UpOrDown { opens, closes } => {
                let (open, close) = (opens.get(row)?, closes.get(row)?);
                if !(open.is_finite() && close.is_finite()) {
                    return None;
                }
                close >= open
            }
        };
        Some(if above_or_up {
            Group::AboveOrUp
        } else {
            Group::BelowOrDown
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{HistogramColors, HistogramStyle, histogram};
    use crate::SeriesError;
    use crate::test_support::{bars, price_scale, time_scale};
    use achart_core::{Column, ColumnValues, Dataset, Timestamp};
    use achart_draw::{Color, Command, Paint, Rect};
    use achart_view::{LogScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const GREY: Paint = Paint::Color(Color::rgb(128, 128, 128));
    const GREEN: Paint = Paint::Color(Color::rgb(0, 255, 0));
    const RED: Paint = Paint::Color(Color::rgb(255, 0, 0));

    const STYLE: HistogramStyle = HistogramStyle {
        colors: HistogramColors::One(GREY),
        bar_fraction: 0.5,
        base: 0.0,
    };

    /// Bars at times 1, 2, 3 and so on, each `(open, close, volume)`, with a `volume` column.
    fn volumes(rows: &[(f64, f64, f64)]) -> Dataset {
        let ohlc: Vec<(i64, [f64; 4])> = (1..)
            .zip(rows)
            .map(|(t, &(open, close, _))| (t, [open, open.max(close), open.min(close), close]))
            .collect();
        let mut columns = bars(&ohlc).columns().to_vec();
        let volume = rows.iter().map(|&(_, _, volume)| volume).collect();
        columns.push(Column::new("volume", ColumnValues::F64(volume)));
        Dataset::new(columns, Some("time")).unwrap()
    }

    /// The volumes of `dataset` on a scale with rows 10 pixels apart, where a value is 100
    /// minus its pixel.
    fn draw(dataset: &Dataset, style: HistogramStyle) -> Result<Vec<Command>, SeriesError> {
        histogram(
            dataset,
            "volume",
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            style,
        )
    }

    fn fill(color: Paint, rects: &[[f32; 4]]) -> Command {
        Command::FillRects {
            color,
            rects: rects
                .iter()
                .map(|&[x, y, width, height]| Rect {
                    x,
                    y,
                    width,
                    height,
                })
                .collect(),
        }
    }

    /// The left edges of the bars in `drawn`, which has to be one command.
    fn lefts(drawn: &[Command]) -> Vec<f32> {
        match drawn {
            [Command::FillRects { rects, .. }] => rects.iter().map(|r| r.x).collect(),
            other => panic!("expected one command of bars, got {other:?}"),
        }
    }

    #[test]
    fn bars_run_from_the_base_to_each_value() {
        let dataset = volumes(&[(1.0, 2.0, 30.0), (2.0, 1.0, 10.0), (1.0, 1.0, 0.0)]);
        assert_eq!(
            draw(&dataset, STYLE),
            Ok(vec![fill(
                GREY,
                &[
                    [7.5, 70.0, 5.0, 30.0],
                    [17.5, 90.0, 5.0, 10.0],
                    [27.5, 100.0, 5.0, 0.0],
                ]
            )]),
            "one colour for every bar, and a value at the base has no height"
        );
    }

    #[test]
    fn bars_under_the_base_hang_from_it() {
        let dataset = volumes(&[(1.0, 1.0, 60.0), (1.0, 1.0, 20.0), (1.0, 1.0, 50.0)]);
        let style = HistogramStyle {
            colors: HistogramColors::BySign {
                above: GREEN,
                below: RED,
            },
            base: 50.0,
            ..STYLE
        };
        assert_eq!(
            draw(&dataset, style),
            Ok(vec![
                fill(GREEN, &[[7.5, 40.0, 5.0, 10.0], [27.5, 50.0, 5.0, 0.0]]),
                fill(RED, &[[17.5, 50.0, 5.0, 30.0]]),
            ]),
            "60 and 50 are at or above the base of 50, and 20 is under it"
        );
    }

    #[test]
    fn bars_take_the_colour_of_their_candle() {
        let dataset = volumes(&[(1.0, 2.0, 10.0), (2.0, 1.0, 20.0), (3.0, 3.0, 30.0)]);
        let style = HistogramStyle {
            colors: HistogramColors::ByBar {
                up: GREEN,
                down: RED,
            },
            ..STYLE
        };
        assert_eq!(
            draw(&dataset, style),
            Ok(vec![
                fill(GREEN, &[[7.5, 90.0, 5.0, 10.0], [27.5, 70.0, 5.0, 30.0]]),
                fill(RED, &[[17.5, 80.0, 5.0, 20.0]]),
            ]),
            "a bar that closes at its open is up"
        );
        let unpriced = volumes(&[
            (f64::NAN, 1.0, 10.0),
            (1.0, f64::NAN, 20.0),
            (2.0, 1.0, 30.0),
        ]);
        assert_eq!(
            draw(&unpriced, style),
            Ok(vec![fill(RED, &[[27.5, 70.0, 5.0, 30.0]])]),
            "rows with a NaN open or close are left out, as candles leave them out"
        );
        assert_eq!(
            draw(&volumes(&[(2.0, 1.0, 10.0)]), style),
            Ok(vec![fill(RED, &[[-15.0, 90.0, 50.0, 10.0]])]),
            "no empty up command, and a lone bar spaces by the whole scale"
        );
    }

    #[test]
    fn bar_widths_follow_the_spacing_and_the_fraction() {
        let dataset = volumes(&[(1.0, 1.0, 10.0), (1.0, 1.0, 10.0)]);
        let widths = [0.5, 3.0, -1.0].map(|bar_fraction| {
            let drawn = draw(
                &dataset,
                HistogramStyle {
                    bar_fraction,
                    ..STYLE
                },
            )
            .unwrap();
            match drawn.first() {
                Some(Command::FillRects { rects, .. }) => rects.first().map(|r| r.width),
                other => panic!("expected bars, got {other:?}"),
            }
        });
        assert_eq!(
            widths,
            [Some(5.0), Some(10.0), Some(1.0)],
            "half the 10-pixel gap, 3 clamped to the whole gap, and -1 to the 1-pixel minimum"
        );
    }

    #[test]
    fn only_rows_in_view_that_can_be_placed_are_drawn() {
        let dataset = volumes(&[
            (1.0, 1.0, 10.0),
            (1.0, 1.0, 10.0),
            (1.0, 1.0, f64::NAN),
            (1.0, 1.0, f64::INFINITY),
            (1.0, 1.0, 10.0),
            (1.0, 1.0, 10.0),
            (1.0, 1.0, 10.0),
        ]);
        let drawn = histogram(
            &dataset,
            "volume",
            &time_scale(3, 5, 0.0, 20.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn.as_deref().map(lefts),
            Ok(vec![-12.5, 17.5, 27.5]),
            "rows 2, 5 and 6: one each side of the view, without the NaN and infinite ones"
        );
        let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
        let x = time_scale(0, 10, 0.0, 100.0);
        assert_eq!(
            histogram(&dataset, "volume", &x, &log, STYLE),
            Ok(vec![]),
            "a base of 0 has no place on a log scale"
        );
        let from_one = HistogramStyle { base: 1.0, ..STYLE };
        assert_eq!(
            histogram(&dataset, "volume", &x, &log, from_one)
                .as_deref()
                .map(lefts),
            Ok(vec![7.5, 17.5, 47.5, 57.5, 67.5]),
            "a base of 1 has one"
        );
    }

    #[test]
    fn missing_columns_are_errors() {
        let only_volume = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![Timestamp(1)])),
                Column::new("volume", ColumnValues::F64(vec![1.0])),
            ],
            Some("time"),
        )
        .unwrap();
        let by_bar = HistogramStyle {
            colors: HistogramColors::ByBar {
                up: GREEN,
                down: RED,
            },
            ..STYLE
        };
        let other_column = histogram(
            &only_volume,
            "macd",
            &time_scale(0, 1, 0.0, 1.0),
            &price_scale(),
            STYLE,
        );
        let cases = [
            (
                draw(&only_volume, STYLE).map(|drawn| drawn.len()),
                Ok(1),
                "one colour needs no prices",
            ),
            (
                draw(&only_volume, by_bar).map(|drawn| drawn.len()),
                Err(SeriesError::MissingColumn(String::from("open"))),
                "colouring by bar needs the open",
            ),
            (
                other_column.map(|drawn| drawn.len()),
                Err(SeriesError::MissingColumn(String::from("macd"))),
                "no macd column",
            ),
        ];
        for (actual, expected, case) in cases {
            assert_eq!(actual, expected, "{case}");
        }
    }

    #[test]
    fn a_pixel_column_keeps_its_tallest_bar_each_side_of_the_base() {
        // 4 ns per pixel, so a bar at time t is centred at t / 4 and 1 pixel wide.
        let dataset = volumes(&[
            (0.0, 0.0, 5.0),
            (0.0, 0.0, 8.0),
            (0.0, 0.0, 6.0), // column 0 keeps 8
            (0.0, 0.0, 3.0),
            (0.0, 0.0, -4.0),
            (0.0, 0.0, 9.0),
            (0.0, 0.0, -2.0), // column 1 keeps -4 and 9
            (0.0, 0.0, 7.0),
            (0.0, 0.0, -7.0),
            (0.0, 0.0, 7.0),
            (0.0, 0.0, -7.0), // column 2 keeps the first 7 and the first -7
            (0.0, 0.0, 0.0),
            (0.0, 0.0, 0.0), // column 3 keeps the first, at the base
        ]);
        let style = HistogramStyle {
            colors: HistogramColors::BySign {
                above: GREEN,
                below: RED,
            },
            ..STYLE
        };
        let drawn = histogram(
            &dataset,
            "volume",
            &time_scale(0, 40, 0.0, 10.0),
            &price_scale(),
            style,
        );
        assert_eq!(
            drawn,
            Ok(vec![
                fill(
                    GREEN,
                    &[
                        [0.0, 92.0, 1.0, 8.0],
                        [1.0, 91.0, 1.0, 9.0],
                        [1.5, 93.0, 1.0, 7.0],
                        [2.5, 100.0, 1.0, 0.0]
                    ]
                ),
                fill(RED, &[[0.75, 100.0, 1.0, 4.0], [1.75, 100.0, 1.0, 7.0]]),
            ]),
            "at most one bar each side of the base per column"
        );
    }

    #[test]
    fn a_pixel_column_keeps_above_and_below_bars_in_row_order() {
        // One-colour histogram puts above-base and below-base bars into the same batch, so
        // their row order inside each merged pixel column is directly observable.
        let ordered = volumes(&[
            (0.0, 0.0, 8.0),  // row 0, col 0 (above first)
            (0.0, 0.0, -4.0), // row 1, col 0 (below second)
            (0.0, 0.0, 0.0),  // filler to pad col 0
            (0.0, 0.0, 0.0),  // filler
            (0.0, 0.0, -6.0), // row 4, col 1 (below first)
            (0.0, 0.0, 9.0),  // row 5, col 1 (above second)
        ]);
        let one_color = histogram(
            &ordered,
            "volume",
            &time_scale(0, 40, 0.0, 10.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            one_color,
            Ok(vec![fill(
                GREY,
                &[
                    [-0.25, 92.0, 1.0, 8.0],
                    [0.0, 100.0, 1.0, 4.0],
                    [0.75, 100.0, 1.0, 6.0],
                    [1.0, 91.0, 1.0, 9.0],
                ]
            )]),
            "tallest above-base and below-base bars stay in row order"
        );
    }

    #[test]
    fn sorting_blocks_all_finite_checks_both_open_and_close_for_by_bar() {
        use super::Sorting;
        use achart_core::BLOCK_SIZE;

        let clean = volumes(&vec![(1.0, 2.0, 10.0); BLOCK_SIZE]);
        let mut open_bad_rows = vec![(1.0, 2.0, 10.0); BLOCK_SIZE];
        open_bad_rows[5].0 = f64::NAN;
        let open_bad = volumes(&open_bad_rows);
        let mut close_bad_rows = vec![(1.0, 2.0, 10.0); BLOCK_SIZE];
        close_bad_rows[5].1 = f64::NAN;
        let close_bad = volumes(&close_bad_rows);

        let by_bar = HistogramStyle {
            colors: HistogramColors::ByBar {
                up: GREEN,
                down: RED,
            },
            ..STYLE
        };
        let (s_one, _) = Sorting::new(&open_bad, STYLE).unwrap();
        assert!(
            s_one.blocks_all_finite(0..BLOCK_SIZE),
            "One ignores open/close"
        );
        let (s_clean, _) = Sorting::new(&clean, by_bar).unwrap();
        assert!(
            s_clean.blocks_all_finite(0..BLOCK_SIZE),
            "ByBar clean block is finite"
        );
        let (s_open_bad, _) = Sorting::new(&open_bad, by_bar).unwrap();
        assert!(
            !s_open_bad.blocks_all_finite(0..BLOCK_SIZE),
            "ByBar rejects NaN open"
        );
        let (s_close_bad, _) = Sorting::new(&close_bad, by_bar).unwrap();
        assert!(
            !s_close_bad.blocks_all_finite(0..BLOCK_SIZE),
            "ByBar rejects NaN close"
        );
    }
}
