//! The candlestick series: a body from open to close and a wick from high to low for each bar.

use achart_core::Dataset;
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke};
use achart_view::TimeScale;
use alloc::vec::Vec;

use crate::bars::{Ohlc, merged_bars};
use achart_series::rows::{Columns, bar_width};
use achart_series::{SeriesError, ValueScale};

/// How candles look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CandleStyle {
    /// The colour of bars that close at or above their open.
    pub up: Paint,
    /// The colour of bars that close below their open.
    pub down: Paint,
    /// How much of the space between neighbouring bars a body fills, from 0 to 1.
    pub body_fraction: f32,
    /// The width of the wicks.
    pub wick_width: Length,
}

impl Default for CandleStyle {
    /// Candles in the theme's [`ColorToken::Up`] and [`ColorToken::Down`] whose bodies fill
    /// 70% of the space between bars, with wicks [`LengthToken::ThinLineWidth`] wide.
    fn default() -> Self {
        Self {
            up: ColorToken::Up.into(),
            down: ColorToken::Down.into(),
            body_fraction: 0.7,
            wick_width: LengthToken::ThinLineWidth.into(),
        }
    }
}

/// Draws the bars of `bars` as candlesticks.
///
/// `bars` needs a time key and `f64` columns called `open`, `high`, `low` and `close`. Each
/// body is at least one pixel wide and one pixel tall, so a bar that opens and closes at the
/// same price still shows. A bar is left out when a price, or the pixel a scale gives it, is NaN
/// or infinite. A price of 0 on a log scale is one such case.
///
/// Bars that fall in one pixel column of `x` merge into one candle, as resampling would merge
/// them: the first open, the highest high, the lowest low and the last close, halfway between
/// the first bar and the last. Zoomed out on a million bars, a chart 2,000 pixels wide draws
/// about 2,000 candles. Bars left out take no part in a merge.
///
/// Bodies fill `style.body_fraction` of the smallest gap between neighbouring columns of bars,
/// or of a pixel column when bars merge, so one pair of bars much closer than the rest narrows
/// every body. With fewer than two bars to measure, the gap is the width of the whole time
/// scale. A `body_fraction` outside 0 to 1 is clamped to that range.
///
/// Wicks come first so bodies draw over them: up wicks, down wicks, up bodies, down bodies.
/// Empty commands are left out.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] or [`SeriesError::MissingColumn`] when `bars` lacks the key or a
/// price column.
pub fn candles(
    bars: &Dataset,
    x: &TimeScale,
    y: &impl ValueScale,
    style: CandleStyle,
) -> Result<Vec<Command>, SeriesError> {
    let ohlc = Ohlc::read(bars)?;
    let columns = Columns::in_view(ohlc.times, x);
    let (mut up, mut down) = (CandleGroup::default(), CandleGroup::default());
    let body_width = bar_width(columns.spacing(), style.body_fraction);
    for bar in merged_bars(&ohlc, &columns, x, y) {
        let group = if bar.up { &mut up } else { &mut down };
        group.add(bar.center, body_width, bar.pixels);
    }
    Ok(draw_list(up, down, style))
}

/// The wicks and bodies of the candles of one colour.
#[derive(Default)]
struct CandleGroup {
    wicks: Vec<[Point; 2]>,
    bodies: Vec<Rect>,
}

impl CandleGroup {
    /// Adds a candle centred on `center` with its open, high, low and close at the pixel rows
    /// in `ohlc`.
    fn add(&mut self, center: f32, body_width: f32, ohlc: [f32; 4]) {
        let [open, high, low, close] = ohlc;
        self.wicks
            .push([Point::new(center, high), Point::new(center, low)]);
        self.bodies.push(Rect {
            x: center - body_width / 2.0,
            y: open.min(close),
            width: body_width,
            height: (open - close).abs().max(1.0),
        });
    }
}

/// The commands for the `up` and `down` candles, in the order [`candles`] documents.
fn draw_list(up: CandleGroup, down: CandleGroup, style: CandleStyle) -> Vec<Command> {
    let mut commands = Vec::new();
    for (segments, color) in [(up.wicks, style.up), (down.wicks, style.down)] {
        if !segments.is_empty() {
            let stroke = Stroke {
                color,
                width: style.wick_width,
                dash: Dash::SOLID,
            };
            commands.push(Command::Segments { stroke, segments });
        }
    }
    for (rects, color) in [(up.bodies, style.up), (down.bodies, style.down)] {
        if !rects.is_empty() {
            commands.push(Command::FillRects { color, rects });
        }
    }
    commands
}

#[cfg(test)]
#[expect(
    clippy::float_cmp,
    reason = "the expected pixel positions are exact in f32"
)]
mod tests {
    use super::{CandleStyle, candles};
    use crate::test_support::{bars, price_scale, time_scale};
    use achart_core::Dataset;
    use achart_draw::{Color, Command, Dash, Length, Paint, Point, Rect, Stroke};
    use achart_series::SeriesError;
    use achart_view::{LogScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const STYLE: CandleStyle = CandleStyle {
        up: Paint::Color(Color::rgb(0, 255, 0)),
        down: Paint::Color(Color::rgb(255, 0, 0)),
        body_fraction: 0.5,
        wick_width: Length::Pixels(1.0),
    };

    /// A bar at `time` that opens, closes and ranges at one `price`.
    fn flat(time: i64, price: f64) -> (i64, [f64; 4]) {
        (time, [price; 4])
    }

    /// The bodies of the last command, which [`candles`] makes the down or up bodies.
    fn last_bodies(drawn: &[Command]) -> &[Rect] {
        match drawn.last() {
            Some(Command::FillRects { rects, .. }) => rects,
            other => panic!("expected bodies last, got {other:?}"),
        }
    }

    /// The x of each wick in the first command, which [`candles`] makes the up or down wicks.
    fn first_wick_centers(drawn: &[Command]) -> Vec<f32> {
        match drawn.first() {
            Some(Command::Segments { segments, .. }) => {
                segments.iter().map(|[top, _]| top.x).collect()
            }
            other => panic!("expected wicks first, got {other:?}"),
        }
    }

    fn wicks(color: Paint, segments: &[[(f32, f32); 2]]) -> Command {
        Command::Segments {
            stroke: Stroke {
                color,
                width: Length::Pixels(1.0),
                dash: Dash::SOLID,
            },
            segments: segments
                .iter()
                .map(|[a, b]| [Point::new(a.0, a.1), Point::new(b.0, b.1)])
                .collect(),
        }
    }

    fn bodies(color: Paint, rects: &[[f32; 4]]) -> Command {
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

    #[test]
    fn up_and_down_candles() {
        // Bars 10 pixels apart, so bodies are 5 wide. Prices map to 100 minus the price.
        let bars = bars(&[(1, [40.0, 60.0, 30.0, 50.0]), (2, [50.0, 55.0, 20.0, 25.0])]);
        let drawn = candles(&bars, &time_scale(0, 10, 0.0, 100.0), &price_scale(), STYLE);
        assert_eq!(
            drawn,
            Ok(vec![
                wicks(STYLE.up, &[[(10.0, 40.0), (10.0, 70.0)]]),
                wicks(STYLE.down, &[[(20.0, 45.0), (20.0, 80.0)]]),
                bodies(STYLE.up, &[[7.5, 50.0, 5.0, 10.0]]),
                bodies(STYLE.down, &[[17.5, 50.0, 5.0, 25.0]]),
            ]),
            "one up candle and one down candle"
        );
    }

    #[test]
    fn small_candles_still_show() {
        // Bars 0.1 pixels apart, and each closes where it opens.
        let bars = bars(&[flat(1, 50.0), flat(2, 50.0)]);
        let drawn = candles(
            &bars,
            &time_scale(0, 1000, 0.0, 100.0),
            &price_scale(),
            STYLE,
        )
        .unwrap();
        assert_eq!(
            last_bodies(&drawn).first().map(|r| (r.width, r.height)),
            Some((1.0, 1.0)),
            "bodies are at least one pixel each way"
        );
        assert_eq!(drawn.len(), 2, "only up candles, so no down commands");
    }

    #[test]
    fn spacing_comes_from_the_closest_bars() {
        // Times 1, 2 and 4 (twice): the closest distinct pair is 10 pixels apart.
        let bars = bars(&[flat(1, 1.0), flat(2, 1.0), flat(4, 1.0), flat(4, 1.0)]);
        let drawn = candles(&bars, &time_scale(0, 10, 0.0, 100.0), &price_scale(), STYLE).unwrap();
        let rects = last_bodies(&drawn);
        assert!(
            rects.iter().all(|r| r.width == 5.0),
            "bodies are half of 10 pixels: {rects:?}"
        );
    }

    #[test]
    fn a_lone_bar_spaces_by_the_whole_scale() {
        let bars = bars(&[flat(5, 1.0)]);
        let drawn = candles(
            &bars,
            &time_scale(0, 10, 20.0, 120.0),
            &price_scale(),
            STYLE,
        )
        .unwrap();
        assert_eq!(
            last_bodies(&drawn).first().map(|r| r.width),
            Some(50.0),
            "half of the 100 pixels from 20 to 120"
        );
    }

    #[test]
    fn only_bars_in_view_and_with_finite_prices_are_drawn() {
        let bars = bars(&[
            flat(1, 10.0),
            flat(2, 10.0),
            (3, [f64::NAN, 10.0, 10.0, 10.0]),
            (4, [10.0, f64::INFINITY, 10.0, 10.0]),
            flat(5, 10.0),
            flat(6, 10.0),
            flat(7, 10.0),
        ]);
        let drawn = candles(&bars, &time_scale(3, 5, 0.0, 20.0), &price_scale(), STYLE).unwrap();
        assert_eq!(
            first_wick_centers(&drawn),
            [-10.0, 20.0, 30.0],
            "bars 2, 5 and 6: one each side of the view, without the NaN and infinite ones"
        );
    }

    #[test]
    fn prices_a_log_scale_cant_place_are_left_out() {
        let bars = bars(&[(1, [10.0, 20.0, 0.0, 15.0]), (2, [10.0, 20.0, 5.0, 15.0])]);
        let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
        let drawn = candles(&bars, &time_scale(0, 10, 0.0, 100.0), &log, STYLE).unwrap();
        assert_eq!(
            first_wick_centers(&drawn),
            [20.0],
            "the bar with a low of 0 has no log pixel"
        );
    }

    #[test]
    fn body_fraction_is_clamped() {
        let bars = bars(&[flat(1, 1.0), flat(2, 1.0)]);
        let x = time_scale(0, 10, 0.0, 100.0);
        let widths = [3.0, -1.0].map(|body_fraction| {
            let style = CandleStyle {
                body_fraction,
                ..STYLE
            };
            let drawn = candles(&bars, &x, &price_scale(), style).unwrap();
            last_bodies(&drawn).first().map(|r| r.width)
        });
        assert_eq!(
            widths,
            [Some(10.0), Some(1.0)],
            "3 fills the 10-pixel gap, and -1 gives the 1-pixel minimum"
        );
    }

    #[test]
    fn missing_columns_are_errors() {
        let mut columns = bars(&[flat(1, 1.0)]).columns().to_vec();
        columns.retain(|column| column.name != "low");
        let without_low = Dataset::new(columns, Some("time")).unwrap();
        assert_eq!(
            candles(
                &without_low,
                &time_scale(0, 1, 0.0, 1.0),
                &price_scale(),
                STYLE
            ),
            Err(SeriesError::MissingColumn(String::from("low"))),
            "no low column"
        );
    }

    #[test]
    fn bars_in_one_pixel_column_merge_into_one_candle() {
        // 4 ns per pixel: times 1 to 3 share column 0, and 4 to 7 column 1.
        let bars = bars(&[
            (1, [40.0, 60.0, 30.0, 50.0]),
            (2, [50.0, 70.0, 45.0, 48.0]),
            (3, [48.0, 55.0, 20.0, 35.0]),
            (4, [f64::NAN, 20.0, 5.0, 15.0]),
            (5, [10.0, 20.0, 5.0, 15.0]),
            (9, [f64::NAN; 4]),
        ]);
        let drawn = candles(&bars, &time_scale(0, 40, 0.0, 10.0), &price_scale(), STYLE);
        assert_eq!(
            drawn,
            Ok(vec![
                wicks(STYLE.up, &[[(1.25, 80.0), (1.25, 95.0)]]),
                wicks(STYLE.down, &[[(0.5, 30.0), (0.5, 80.0)]]),
                bodies(STYLE.up, &[[0.75, 85.0, 1.0, 5.0]]),
                bodies(STYLE.down, &[[0.0, 60.0, 1.0, 5.0]]),
            ]),
            "the first open, highest high, lowest low and last close, halfway between the first \
             and last bar; bars with a NaN price take no part, and a column of them draws nothing"
        );
    }
}
