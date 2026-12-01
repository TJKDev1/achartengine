//! The candlestick series: a body from open to close and a wick from high to low for each bar.

use achart_core::{Dataset, Timestamp};
use achart_draw::{Color, Command, Point, Rect, Stroke};
use achart_view::TimeScale;
use alloc::vec::Vec;

use crate::rows::{f64_column, time_key, to_f32, visible};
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
/// same price still shows. A bar is left out when a price, or the pixel a scale gives it, is NaN
/// or infinite. A price of 0 on a log scale is one such case.
///
/// Bodies fill `style.body_fraction` of the smallest gap between neighbouring bars, so one
/// pair of bars much closer than the rest narrows every body. With fewer than two bars to
/// measure, the gap is the width of the whole time scale. A `body_fraction` outside 0 to 1 is
/// clamped to that range.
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
    let times = time_key(bars)?;
    let [opens, highs, lows, closes] =
        ["open", "high", "low", "close"].map(|name| f64_column(bars, name));
    let (opens, highs, lows, closes) = (opens?, highs?, lows?, closes?);
    let bar_at = |row| {
        let ohlc = [opens, highs, lows, closes].map(|prices| prices.get(row).copied());
        let [Some(open), Some(high), Some(low), Some(close)] = ohlc else {
            return None;
        };
        Some((*times.get(row)?, [open, high, low, close]))
    };

    let rows = visible(times, x);
    let gap = spacing(times.iter().take(rows.end).skip(rows.start), x);
    let body_width = (gap * style.body_fraction.clamp(0.0, 1.0)).max(1.0);
    let (mut up, mut down) = (CandleGroup::default(), CandleGroup::default());
    for (time, ohlc) in rows.filter_map(bar_at) {
        let center = to_f32(x.pixel_of(time));
        let pixels = ohlc.map(|price| to_f32(y.pixel_of(price)));
        if !center.is_finite() || !pixels.iter().all(|pixel| pixel.is_finite()) {
            continue;
        }
        let [open, _, _, close] = ohlc;
        let group = if close >= open { &mut up } else { &mut down };
        group.add(center, body_width, pixels);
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

/// The smallest distance in pixels between neighbouring bars in `times`, ignoring bars that
/// share a time. With fewer than two distinct times it is the width of the whole scale.
fn spacing<'a>(times: impl Iterator<Item = &'a Timestamp> + Clone, x: &TimeScale) -> f32 {
    times
        .clone()
        .zip(times.skip(1))
        .filter(|(a, b)| a != b)
        .map(|(&a, &b)| to_f32((x.pixel_of(b) - x.pixel_of(a)).abs()))
        .reduce(f32::min)
        .unwrap_or_else(|| to_f32(x.pixels().max() - x.pixels().min()))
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
    use achart_core::Dataset;
    use achart_draw::{Color, Command, Point, Rect, Stroke};
    use achart_view::{LogScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const STYLE: CandleStyle = CandleStyle {
        up: Color::rgb(0, 255, 0),
        down: Color::rgb(255, 0, 0),
        body_fraction: 0.5,
        wick_width: 1.0,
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
}
