//! The OHLC bar series: a line from high to low for each bar, with a tick to the left at the
//! open and a tick to the right at the close.

use achart_core::Dataset;
use achart_core::settings::{Settings, StaticField, StaticGroup, StaticSettingsSchema};
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Stroke};
use achart_view::{Frame, XScale};
use alloc::vec::Vec;

use crate::bars::{DrawableScale, Ohlc, bar_shape, bind_bars, merge_column};
use achart_series::rows::{Columns, bar_width, input, to_f32};
use achart_series::{Bound, Drawn, RowShape, Series, SeriesError, ValueScale, paint_setting};

/// How OHLC bars look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OhlcStyle {
    /// The colour of bars that close at or above their open.
    pub up: Paint,
    /// The colour of bars that close below their open.
    pub down: Paint,
    /// How much of the space between neighbouring bars the open and close ticks span together,
    /// from 0 to 1.
    pub tick_fraction: f32,
    /// The width of the lines.
    pub line_width: Length,
}

impl Default for OhlcStyle {
    /// The colours of [`CandleStyle::default`](crate::CandleStyle::default), with ticks that
    /// span 70% of the space between bars and lines [`LengthToken::ThinLineWidth`] wide.
    fn default() -> Self {
        Self {
            up: ColorToken::Up.into(),
            down: ColorToken::Down.into(),
            tick_fraction: 0.7,
            line_width: LengthToken::ThinLineWidth.into(),
        }
    }
}

/// Draws the bars of `bars` as OHLC bars.
///
/// `bars` needs a time key and `f64` columns called `open`, `high`, `low` and `close`. Each bar
/// is three segments: high to low at the bar's time, the open tick ending there from the left,
/// and the close tick starting there to the right. The two ticks together span
/// `style.tick_fraction` of the smallest gap between neighbouring bars, and at least one pixel,
/// as candle bodies do. A bar is left out when a price, or the pixel a scale gives it, is NaN or
/// infinite. Bars in one pixel column merge into one bar, as [`candles`](crate::candles()) merge.
///
/// The up bars come first as one [`Command::Segments`], then the down bars as another. An empty
/// one is left out.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] or [`SeriesError::MissingColumn`] when `bars` lacks the key or a
/// price column.
pub fn ohlc_bars(
    bars: &Dataset,
    x: &XScale,
    y: &impl ValueScale,
    style: OhlcStyle,
) -> Result<Vec<Command>, SeriesError> {
    ohlc_drawn(bars, x, &DrawableScale::new(y), style, None)
}

/// The OHLC bar series as a [`Series`]: [`ohlc_bars()`] of its one input, in the theme's up and
/// down colours unless overridden by settings.
///
/// Its settings are `tick_fraction` (0.7 unless set), `up` (`{color.up}` unless set) and `down`
/// (`{color.down}` unless set). The axis fits the highs and lows, and the legend shows the open,
/// high, low and close. Each bar is a hit shape from its high to its low, as wide as its ticks,
/// naming the last bar it merges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OhlcBars;

impl OhlcBars {
    /// The OHLC bars' settings.
    pub const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[
            StaticField::f64("tick_fraction", "Tick width", 0.7, 0.0..=1.0, 0.05),
            StaticField::colour("up", "Up", "{color.up}").primary(),
            StaticField::colour("down", "Down", "{color.down}").primary(),
        ],
    )]);
}

impl Series for OhlcBars {
    fn settings(&self) -> StaticSettingsSchema {
        Self::SETTINGS
    }

    fn bind(&self, _settings: &Settings) -> Result<Bound, SeriesError> {
        Ok(bind_bars())
    }

    fn draw(
        &self,
        settings: &Settings,
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        let style = OhlcStyle {
            up: paint_setting(settings, "up")?,
            down: paint_setting(settings, "down")?,
            tick_fraction: to_f32(settings.f64("tick_fraction")?),
            ..OhlcStyle::default()
        };
        let mut shapes = Vec::new();
        let data = input(inputs, 0)?;
        let y = DrawableScale::for_y(&frame.y);
        let commands = ohlc_drawn(data, &frame.x, &y, style, Some(&mut shapes))?;
        Ok(Drawn { commands, shapes })
    }
}

/// [`ohlc_bars()`]' commands. With `shapes`, it adds the hit shape of each bar; the plain
/// function passes none, so it builds no shapes.
pub(crate) fn ohlc_drawn<S: ValueScale>(
    bars: &Dataset,
    x: &XScale,
    y: &DrawableScale<'_, S>,
    style: OhlcStyle,
    mut shapes: Option<&mut Vec<RowShape>>,
) -> Result<Vec<Command>, SeriesError> {
    let ohlc = Ohlc::read(bars)?;
    let columns = Columns::in_view(ohlc.times, x);
    let (mut up, mut down) = (Vec::new(), Vec::new());
    if let Some(shapes) = shapes.as_deref_mut() {
        shapes.reserve(columns.rows().len());
    }
    let tick = bar_width(columns.spacing(), style.tick_fraction) / 2.0;
    for column in columns.rows() {
        let Some(bar) = merge_column(&ohlc, column.clone(), x, y) else {
            continue;
        };
        if let Some(shapes) = shapes.as_deref_mut() {
            shapes.push(bar_shape(&bar, 2.0 * tick));
        }
        let (center, [open_y, high_y, low_y, close_y]) = (bar.center, bar.pixels);
        let segments = if bar.up { &mut up } else { &mut down };
        segments.extend([
            [Point::new(center, high_y), Point::new(center, low_y)],
            [
                Point::new(center - tick, open_y),
                Point::new(center, open_y),
            ],
            [
                Point::new(center, close_y),
                Point::new(center + tick, close_y),
            ],
        ]);
    }
    let mut commands = Vec::new();
    for (segments, color) in [(up, style.up), (down, style.down)] {
        if !segments.is_empty() {
            commands.push(Command::Segments {
                stroke: Stroke {
                    color,
                    width: style.line_width,
                    dash: Dash::SOLID,
                },
                segments,
            });
        }
    }
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::{OhlcStyle, ohlc_bars};
    use crate::test_support::{bars, price_scale, time_scale};
    use achart_core::Dataset;
    use achart_draw::{Color, Command, Dash, Length, Paint, Point, Stroke};
    use achart_series::SeriesError;
    use achart_view::{LogScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const STYLE: OhlcStyle = OhlcStyle {
        up: Paint::Color(Color::rgb(0, 255, 0)),
        down: Paint::Color(Color::rgb(255, 0, 0)),
        tick_fraction: 0.5,
        line_width: Length::Pixels(2.0),
    };

    fn segments(color: Paint, segments: &[[(f32, f32); 2]]) -> Command {
        Command::Segments {
            stroke: Stroke {
                color,
                width: Length::Pixels(2.0),
                dash: Dash::SOLID,
            },
            segments: segments
                .iter()
                .map(|[a, b]| [Point::new(a.0, a.1), Point::new(b.0, b.1)])
                .collect(),
        }
    }

    /// The x of each bar's high-to-low line in the first command.
    fn first_centers(drawn: &[Command]) -> Vec<f32> {
        match drawn.first() {
            Some(Command::Segments { segments, .. }) => {
                segments.iter().step_by(3).map(|[top, _]| top.x).collect()
            }
            other => panic!("expected segments first, got {other:?}"),
        }
    }

    /// How far the open tick of the first bar reaches left of the bar.
    fn first_tick(drawn: &[Command]) -> Option<f32> {
        match drawn.first() {
            Some(Command::Segments { segments, .. }) => {
                segments.get(1).map(|[from, to]| to.x - from.x)
            }
            other => panic!("expected segments first, got {other:?}"),
        }
    }

    #[test]
    fn up_and_down_bars() {
        // Bars 10 pixels apart, so each tick is 2.5 long. Prices map to 100 minus the price.
        let bars = bars(&[(1, [40.0, 60.0, 30.0, 50.0]), (2, [50.0, 55.0, 20.0, 25.0])]);
        let drawn = ohlc_bars(&bars, &time_scale(0, 10, 0.0, 100.0), &price_scale(), STYLE);
        assert_eq!(
            drawn,
            Ok(vec![
                segments(
                    STYLE.up,
                    &[
                        [(10.0, 40.0), (10.0, 70.0)],
                        [(7.5, 60.0), (10.0, 60.0)],
                        [(10.0, 50.0), (12.5, 50.0)],
                    ]
                ),
                segments(
                    STYLE.down,
                    &[
                        [(20.0, 45.0), (20.0, 80.0)],
                        [(17.5, 50.0), (20.0, 50.0)],
                        [(20.0, 75.0), (22.5, 75.0)],
                    ]
                ),
            ]),
            "one up bar and one down bar"
        );
    }

    #[test]
    fn a_bar_that_closes_at_its_open_is_up() {
        let bars = bars(&[(1, [50.0, 60.0, 40.0, 50.0])]);
        let drawn =
            ohlc_bars(&bars, &time_scale(0, 10, 0.0, 100.0), &price_scale(), STYLE).unwrap();
        assert!(
            matches!(drawn.as_slice(), [Command::Segments { stroke, .. }] if stroke.color == STYLE.up),
            "one up command: {drawn:?}"
        );
    }

    #[test]
    fn ticks_follow_the_spacing_and_the_fraction() {
        let flat = |time| (time, [1.0; 4]);
        let x = time_scale(0, 10, 0.0, 100.0);
        let ticks = [0.5, 3.0, -1.0].map(|tick_fraction| {
            let style = OhlcStyle {
                tick_fraction,
                ..STYLE
            };
            let drawn = ohlc_bars(&bars(&[flat(1), flat(2)]), &x, &price_scale(), style).unwrap();
            first_tick(&drawn)
        });
        assert_eq!(
            ticks,
            [Some(2.5), Some(5.0), Some(0.5)],
            "half of 0.5 times 10 pixels, 3 clamped to 1, and -1 to the 1-pixel minimum"
        );
        let lone = ohlc_bars(
            &bars(&[flat(5)]),
            &time_scale(0, 10, 20.0, 120.0),
            &price_scale(),
            STYLE,
        )
        .unwrap();
        assert_eq!(
            first_tick(&lone),
            Some(25.0),
            "a lone bar spaces by the 100-pixel scale"
        );
    }

    #[test]
    fn only_bars_in_view_and_with_finite_prices_are_drawn() {
        let flat = |time| (time, [10.0; 4]);
        let bars = bars(&[
            flat(1),
            flat(2),
            (3, [10.0, 10.0, f64::NAN, 10.0]),
            (4, [10.0, 10.0, 10.0, f64::NEG_INFINITY]),
            flat(5),
            flat(6),
            flat(7),
        ]);
        let drawn = ohlc_bars(&bars, &time_scale(3, 5, 0.0, 20.0), &price_scale(), STYLE).unwrap();
        assert_eq!(
            first_centers(&drawn),
            [-10.0, 20.0, 30.0],
            "bars 2, 5 and 6: one each side of the view, without the NaN and infinite ones"
        );
        let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
        let on_log = ohlc_bars(
            &bars_with_low(0.0),
            &time_scale(0, 10, 0.0, 100.0),
            &log,
            STYLE,
        )
        .unwrap();
        assert_eq!(
            first_centers(&on_log),
            [20.0],
            "the bar with a low of 0 has no log pixel"
        );
    }

    /// Two bars, the first with a low of `low`.
    fn bars_with_low(low: f64) -> Dataset {
        bars(&[(1, [10.0, 20.0, low, 15.0]), (2, [10.0, 20.0, 5.0, 15.0])])
    }

    #[test]
    fn missing_columns_are_errors() {
        let mut columns = bars(&[(1, [1.0; 4])]).columns().to_vec();
        columns.retain(|column| column.name != "open");
        let without_open = Dataset::new(columns, Some("time")).unwrap();
        assert_eq!(
            ohlc_bars(
                &without_open,
                &time_scale(0, 1, 0.0, 1.0),
                &price_scale(),
                STYLE
            ),
            Err(SeriesError::MissingColumn(String::from("open"))),
            "no open column"
        );
    }

    #[test]
    fn bars_in_one_pixel_column_merge_into_one_bar() {
        // 4 ns per pixel, so times 1 and 3 share a column and merge into a down bar at x = 0.5.
        let bars = bars(&[(1, [40.0, 60.0, 30.0, 50.0]), (3, [48.0, 55.0, 20.0, 35.0])]);
        let drawn = ohlc_bars(&bars, &time_scale(0, 40, 0.0, 10.0), &price_scale(), STYLE);
        assert_eq!(
            drawn,
            Ok(vec![segments(
                STYLE.down,
                &[
                    [(0.5, 40.0), (0.5, 80.0)],
                    [(0.0, 60.0), (0.5, 60.0)],
                    [(0.5, 65.0), (1.0, 65.0)],
                ]
            )]),
            "open 40, high 60, low 20 and close 35"
        );
    }
}
