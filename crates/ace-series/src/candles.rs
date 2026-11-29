//! The candlestick series: a body from open to close and a wick from high to low for each bar.

use ace_core::{Dataset, TimeScale, Timestamp};
use ace_draw::{Color, Command, Point, Rect, Stroke};
use alloc::vec::Vec;

use crate::rows::{f64_column, pixel, times, visible};
use crate::{SeriesError, ValueScale};

/// How candles look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CandleStyle {
    /// The colour of bars that close at or above their open.
    pub up: Color,
    /// The colour of bars that close below their open.
    pub down: Color,
    /// How much of the space between neighbouring bars a body fills, from 0 to 1.
    pub body_fraction: f32,
    /// The width of the wicks, in pixels.
    pub wick_width: f32,
}

impl Default for CandleStyle {
    /// Green and red candles whose bodies fill 70% of the space between bars, with 1-pixel
    /// wicks.
    fn default() -> Self {
        Self {
            up: Color::rgb(38, 166, 154),
            down: Color::rgb(239, 83, 80),
            body_fraction: 0.7,
            wick_width: 1.0,
        }
    }
}

/// Draws the bars of `bars` as candlesticks.
///
/// `bars` needs a time key and `f64` columns called `open`, `high`, `low` and `close`. Each
/// body is at least one pixel wide and one pixel tall, so a bar that opens and closes at the
/// same price still shows. A bar is left out when a price or its pixel position is NaN or
/// infinite, as a price of 0 is on a log scale.
///
/// Bodies fill `style.body_fraction` of the smallest gap between neighbouring bars, so one
/// pair of bars much closer than the rest narrows every body. With fewer than two bars to
/// measure, the gap is the width of the whole time scale. A `body_fraction` outside 0 to 1 is
/// clamped to that range.
///
/// The draw list has the up wicks, the down wicks, the up bodies and the down bodies, in that
/// order, leaving out any that would be empty, so bodies cover wicks.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] or [`SeriesError::MissingColumn`] when `bars` lacks the key or a
/// price column.
pub fn candles(
    bars: &Dataset,
    x: &TimeScale,
    y: &impl ValueScale,
    style: &CandleStyle,
) -> Result<Vec<Command>, SeriesError> {
    let times = times(bars)?;
    let [open, high, low, close] =
        ["open", "high", "low", "close"].map(|name| f64_column(bars, name));
    let (open, high, low, close) = (open?, high?, low?, close?);

    let rows = visible(times, x);
    let body_width = (spacing(times.get(rows.clone()).unwrap_or_default(), x)
        * style.body_fraction.clamp(0.0, 1.0))
    .max(1.0);
    let (mut up, mut down) = (Marks::default(), Marks::default());
    for row in rows {
        let (Some(&time), Some(&open), Some(&high), Some(&low), Some(&close)) = (
            times.get(row),
            open.get(row),
            high.get(row),
            low.get(row),
            close.get(row),
        ) else {
            continue;
        };
        let center = pixel(x.pixel_of(time));
        let ohlc = [open, high, low, close].map(|price| pixel(y.pixel_of(price)));
        if !center.is_finite() || !ohlc.iter().all(|y| y.is_finite()) {
            continue;
        }
        let marks = if close >= open { &mut up } else { &mut down };
        marks.add(center, body_width, ohlc);
    }
    Ok(commands(&up, &down, style))
}

/// The wicks and bodies of the candles of one colour.
#[derive(Default)]
struct Marks {
    wicks: Vec<[Point; 2]>,
    bodies: Vec<Rect>,
}

impl Marks {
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

/// The draw list for the `up` and `down` candles, without empty commands.
fn commands(up: &Marks, down: &Marks, style: &CandleStyle) -> Vec<Command> {
    let wicks = |marks: &Marks, color| Command::Segments {
        stroke: Stroke {
            color,
            width: style.wick_width,
        },
        segments: marks.wicks.clone(),
    };
    let bodies = |marks: &Marks, color| Command::FillRects {
        color,
        rects: marks.bodies.clone(),
    };
    [
        (up.wicks.is_empty(), wicks(up, style.up)),
        (down.wicks.is_empty(), wicks(down, style.down)),
        (up.bodies.is_empty(), bodies(up, style.up)),
        (down.bodies.is_empty(), bodies(down, style.down)),
    ]
    .into_iter()
    .filter_map(|(empty, command)| (!empty).then_some(command))
    .collect()
}

/// The smallest distance in pixels between neighbouring bars in `times`, ignoring bars that
/// share a time. With fewer than two distinct times it is the width of the whole scale.
fn spacing(times: &[Timestamp], x: &TimeScale) -> f32 {
    let gaps = times.windows(2).filter_map(|pair| match pair {
        [a, b] if a != b => Some(pixel((x.pixel_of(*b) - x.pixel_of(*a)).abs())),
        _ => None,
    });
    gaps.reduce(f32::min)
        .unwrap_or_else(|| pixel(x.pixels().max() - x.pixels().min()))
}

#[cfg(test)]
#[expect(
    clippy::float_cmp,
    reason = "the expected pixel positions are exact in f32"
)]
mod tests {
    use super::{CandleStyle, candles};
    use crate::SeriesError;
    use crate::test_support::{bars, price_scale, time_scale};
    use ace_core::{Dataset, LogScale, Span};
    use ace_draw::{Color, Command, Point, Rect, Stroke};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const STYLE: CandleStyle = CandleStyle {
        up: Color::rgb(0, 255, 0),
        down: Color::rgb(255, 0, 0),
        body_fraction: 0.5,
        wick_width: 1.0,
    };

    fn wicks(color: Color, segments: &[[(f32, f32); 2]]) -> Command {
        Command::Segments {
            stroke: Stroke { color, width: 1.0 },
            segments: segments
                .iter()
                .map(|[a, b]| [Point::new(a.0, a.1), Point::new(b.0, b.1)])
                .collect(),
        }
    }

    fn bodies(color: Color, rects: &[[f32; 4]]) -> Command {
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
        let drawn = candles(
            &bars,
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            &STYLE,
        );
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
        // Bars 0.1 pixels apart, and a bar that closes where it opens.
        let bars = bars(&[(1, [50.0, 50.0, 50.0, 50.0]), (2, [50.0, 50.0, 50.0, 50.0])]);
        let drawn = candles(
            &bars,
            &time_scale(0, 1000, 0.0, 100.0),
            &price_scale(),
            &STYLE,
        )
        .unwrap();
        let Some(Command::FillRects { rects, .. }) = drawn.last() else {
            panic!("expected bodies last, got {drawn:?}");
        };
        assert_eq!(
            rects.first().map(|r| (r.width, r.height)),
            Some((1.0, 1.0)),
            "bodies are at least one pixel each way"
        );
        assert_eq!(drawn.len(), 2, "only up candles, so no down commands");
    }

    #[test]
    fn spacing_comes_from_the_closest_bars() {
        // Times 1, 2 and 4 (twice): the closest distinct pair is 10 pixels apart.
        let spaced = bars(&[
            (1, [1.0, 1.0, 1.0, 1.0]),
            (2, [1.0, 1.0, 1.0, 1.0]),
            (4, [1.0, 1.0, 1.0, 1.0]),
            (4, [1.0, 1.0, 1.0, 1.0]),
        ]);
        let drawn = candles(
            &spaced,
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            &STYLE,
        )
        .unwrap();
        let Some(Command::FillRects { rects, .. }) = drawn.last() else {
            panic!("expected bodies last, got {drawn:?}");
        };
        assert!(
            rects.iter().all(|r| r.width == 5.0),
            "bodies are half of 10 pixels: {rects:?}"
        );
        let lone = bars(&[(5, [1.0, 1.0, 1.0, 1.0])]);
        let drawn = candles(
            &lone,
            &time_scale(0, 10, 20.0, 120.0),
            &price_scale(),
            &STYLE,
        )
        .unwrap();
        let Some(Command::FillRects { rects, .. }) = drawn.last() else {
            panic!("expected bodies last, got {drawn:?}");
        };
        assert_eq!(
            rects.first().map(|r| r.width),
            Some(50.0),
            "a lone bar spaces by the whole 100-pixel scale, from 20 to 120"
        );
    }

    #[test]
    fn only_bars_in_view_and_with_finite_prices_are_drawn() {
        let bars = bars(&[
            (1, [10.0, 10.0, 10.0, 10.0]),
            (2, [10.0, 10.0, 10.0, 10.0]),
            (3, [f64::NAN, 10.0, 10.0, 10.0]),
            (4, [10.0, f64::INFINITY, 10.0, 10.0]),
            (5, [10.0, 10.0, 10.0, 10.0]),
            (6, [10.0, 10.0, 10.0, 10.0]),
            (7, [10.0, 10.0, 10.0, 10.0]),
        ]);
        let drawn = candles(&bars, &time_scale(3, 5, 0.0, 20.0), &price_scale(), &STYLE).unwrap();
        let Some(Command::Segments { segments, .. }) = drawn.first() else {
            panic!("expected wicks first, got {drawn:?}");
        };
        let centers: Vec<f32> = segments.iter().map(|[top, _]| top.x).collect();
        assert_eq!(
            centers,
            [-10.0, 20.0, 30.0],
            "bars 2, 5 and 6: one each side of the view, without the NaN and infinite ones"
        );
    }

    #[test]
    fn missing_columns_are_errors() {
        let mut columns = bars(&[(1, [1.0, 1.0, 1.0, 1.0])]).columns().to_vec();
        columns.retain(|column| column.name != "low");
        let without_low = Dataset::new(columns, Some("time")).unwrap();
        assert_eq!(
            candles(
                &without_low,
                &time_scale(0, 1, 0.0, 1.0),
                &price_scale(),
                &STYLE
            ),
            Err(SeriesError::MissingColumn(String::from("low"))),
            "no low column"
        );
    }

    #[test]
    fn prices_a_log_scale_cant_place_are_left_out() {
        let bars = bars(&[(1, [10.0, 20.0, 0.0, 15.0]), (2, [10.0, 20.0, 5.0, 15.0])]);
        let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
        let drawn = candles(&bars, &time_scale(0, 10, 0.0, 100.0), &log, &STYLE).unwrap();
        let Some(Command::Segments { segments, .. }) = drawn.first() else {
            panic!("expected wicks first, got {drawn:?}");
        };
        let centers: Vec<f32> = segments.iter().map(|[top, _]| top.x).collect();
        assert_eq!(centers, [20.0], "the bar with a low of 0 has no log pixel");
    }

    #[test]
    fn body_fraction_is_clamped() {
        let bars = bars(&[(1, [1.0, 1.0, 1.0, 1.0]), (2, [1.0, 1.0, 1.0, 1.0])]);
        let x = time_scale(0, 10, 0.0, 100.0);
        let widths = [3.0, -1.0].map(|body_fraction| {
            let style = CandleStyle {
                body_fraction,
                ..STYLE
            };
            let drawn = candles(&bars, &x, &price_scale(), &style).unwrap();
            match drawn.last() {
                Some(Command::FillRects { rects, .. }) => rects.first().map(|r| r.width),
                other => panic!("expected bodies last, got {other:?}"),
            }
        });
        assert_eq!(
            widths,
            [Some(10.0), Some(1.0)],
            "3 fills the 10-pixel gap, and -1 gives the 1-pixel minimum"
        );
    }
}
