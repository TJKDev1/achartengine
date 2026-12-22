//! The candlestick series: a body from open to close and a wick from high to low for each bar.

use achart_core::Dataset;
use achart_core::settings::{Setting, Settings, StaticField, StaticGroup, StaticSettingsSchema};
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Color, Command, Dash, Length, Paint, Point, Rect, Stroke};
use achart_view::{Frame, XScale};
use alloc::vec::Vec;

use crate::bars::{DrawableScale, Ohlc, bar_shape, bind_bars, merge_column};
use achart_series::rows::{Columns, bar_width, input, to_f32};
use achart_series::{Bound, Drawn, RowShape, Series, SeriesError, ValueScale, paint_setting};

/// The colours of one direction of candles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CandleColors {
    /// The body's fill. A see-through fill draws a hollow candle.
    pub body: Paint,
    /// The outline inside the body's edge.
    pub border: Paint,
    /// The wick above and below the body.
    pub wick: Paint,
}

/// How candles look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CandleStyle {
    /// The colours of bars that close at or above their open.
    pub up: CandleColors,
    /// The colours of bars that close below their open.
    pub down: CandleColors,
    /// How much of the space between neighbouring bars a body fills, from 0 to 1.
    pub body_fraction: f32,
    /// The width of the wicks and of the bodies' outlines.
    pub line_width: Length,
}

impl Default for CandleStyle {
    /// Candles in the theme's candle colours, [`ColorToken::CandleUpBody`] and the rest, whose
    /// bodies fill 70% of the space between bars, with wicks and outlines
    /// [`LengthToken::ThinLineWidth`] wide.
    fn default() -> Self {
        Self {
            up: CandleColors {
                body: ColorToken::CandleUpBody.into(),
                border: ColorToken::CandleUpBorder.into(),
                wick: ColorToken::CandleUpWick.into(),
            },
            down: CandleColors {
                body: ColorToken::CandleDownBody.into(),
                border: ColorToken::CandleDownBorder.into(),
                wick: ColorToken::CandleDownWick.into(),
            },
            body_fraction: 0.7,
            line_width: LengthToken::ThinLineWidth.into(),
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
/// A wick is drawn in two parts, from the high to the body and from the body to the low, so a
/// see-through body shows no wick through it. Each body's outline lies inside its edge, so a
/// thick outline doesn't make the body look wider (ADR 0061). The commands come in this order: up
/// wicks, down wicks, up bodies, down bodies, then the outlines of the up bodies and of the down
/// bodies, as one [`Command::StrokeRects`] each. Empty commands are left out.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] or [`SeriesError::MissingColumn`] when `bars` lacks the key or a
/// price column.
pub fn candles(
    bars: &Dataset,
    x: &XScale,
    y: &impl ValueScale,
    style: CandleStyle,
) -> Result<Vec<Command>, SeriesError> {
    candles_drawn(bars, x, &DrawableScale::new(y), style, None)
}

/// The candle series as a [`Series`]: [`candles()`] of its one input, in the theme's candle
/// colours unless overridden by settings.
///
/// Its settings are `body_fraction` (0.7 unless set), `hollow` (off unless set), `up_body`,
/// `up_border`, `up_wick`, `down_body`, `down_border` and `down_wick` (the theme's candle colour
/// tokens unless set). With `hollow` on, up bodies are unfilled whatever `up_body` is. The
/// axis fits the highs and lows, and the legend shows the open, high, low and close. Each candle
/// is a hit shape from its high to its low, as wide as its body, naming the last bar it merges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Candles;

impl Candles {
    /// The candles' settings.
    pub const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[
            StaticField::f64("body_fraction", "Body width", 0.7, 0.0..=1.0, 0.05),
            StaticField::bool("hollow", "Hollow up candles", false)
                .with_keywords(&["filled", "body"]),
            StaticField::colour("up_body", "Up body", "{color.candle-up-body}").primary(),
            StaticField::colour("up_border", "Up border", "{color.candle-up-border}"),
            StaticField::colour("up_wick", "Up wick", "{color.candle-up-wick}"),
            StaticField::colour("down_body", "Down body", "{color.candle-down-body}").primary(),
            StaticField::colour("down_border", "Down border", "{color.candle-down-border}"),
            StaticField::colour("down_wick", "Down wick", "{color.candle-down-wick}"),
        ],
    )]);
}

/// The body paint of a hollow candle.
const NO_FILL: Paint = Paint::Color(Color {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
});

impl Series for Candles {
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
        // A workspace saved before this setting may hold series without it, which must still draw.
        let hollow = settings.get("hollow") == Some(&Setting::Bool(true));
        let style = CandleStyle {
            up: CandleColors {
                body: if hollow {
                    NO_FILL
                } else {
                    paint_setting(settings, "up_body")?
                },
                border: paint_setting(settings, "up_border")?,
                wick: paint_setting(settings, "up_wick")?,
            },
            down: CandleColors {
                body: paint_setting(settings, "down_body")?,
                border: paint_setting(settings, "down_border")?,
                wick: paint_setting(settings, "down_wick")?,
            },
            body_fraction: to_f32(settings.f64("body_fraction")?),
            ..CandleStyle::default()
        };
        let mut shapes = Vec::new();
        let data = input(inputs, 0)?;
        let y = DrawableScale::for_y(&frame.y);
        let commands = candles_drawn(data, &frame.x, &y, style, Some(&mut shapes))?;
        Ok(Drawn { commands, shapes })
    }
}

/// [`candles()`]' commands. With `shapes`, it adds the hit shape of each candle; the plain
/// function passes none, so it builds no shapes.
pub(crate) fn candles_drawn<S: ValueScale>(
    bars: &Dataset,
    x: &XScale,
    y: &DrawableScale<'_, S>,
    style: CandleStyle,
    mut shapes: Option<&mut Vec<RowShape>>,
) -> Result<Vec<Command>, SeriesError> {
    let ohlc = Ohlc::read(bars)?;
    let columns = Columns::in_view(ohlc.times, x);
    let (mut up, mut down) = (CandleGroup::default(), CandleGroup::default());
    if let Some(shapes) = shapes.as_deref_mut() {
        shapes.reserve(columns.rows().len());
    }
    let body_width = bar_width(columns.spacing(), style.body_fraction);
    for column in columns.rows() {
        let Some(bar) = merge_column(&ohlc, column.clone(), x, y) else {
            continue;
        };
        let group = if bar.up { &mut up } else { &mut down };
        group.add(bar.center, body_width, bar.pixels);
        if let Some(shapes) = shapes.as_deref_mut() {
            shapes.push(bar_shape(&bar, body_width));
        }
    }
    Ok(draw_list(up, down, style))
}

/// The wicks and bodies of the candles of one direction.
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
        let body = Rect {
            x: center - body_width / 2.0,
            y: open.min(close),
            width: body_width,
            height: (open - close).abs().max(1.0),
        };
        let bottom = body.y + body.height;
        // Pixel rows grow downward, so the high lies above the body's top.
        if high < body.y {
            self.wicks
                .push([Point::new(center, high), Point::new(center, body.y)]);
        }
        if low > bottom {
            self.wicks
                .push([Point::new(center, bottom), Point::new(center, low)]);
        }
        self.bodies.push(body);
    }
}

/// The commands for the `up` and `down` candles, in the order [`candles`] documents.
fn draw_list(up: CandleGroup, down: CandleGroup, style: CandleStyle) -> Vec<Command> {
    let stroke_in = |color| Stroke {
        color,
        width: style.line_width,
        dash: Dash::SOLID,
    };
    let mut commands = Vec::new();
    for (segments, wick) in [(up.wicks, style.up.wick), (down.wicks, style.down.wick)] {
        if !segments.is_empty() {
            let stroke = stroke_in(wick);
            commands.push(Command::Segments { stroke, segments });
        }
    }
    for (rects, body) in [(&up.bodies, style.up.body), (&down.bodies, style.down.body)] {
        if !rects.is_empty() {
            commands.push(Command::FillRects {
                color: body,
                rects: rects.clone(),
            });
        }
    }
    for (rects, border) in [
        (up.bodies, style.up.border),
        (down.bodies, style.down.border),
    ] {
        if !rects.is_empty() {
            let stroke = stroke_in(border);
            commands.push(Command::StrokeRects { stroke, rects });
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
    use super::{CandleColors, CandleStyle, candles};
    use crate::test_support::{bars, price_scale, time_scale};
    use achart_core::Dataset;
    use achart_draw::{Color, Command, Dash, Length, Paint, Point, Rect, Stroke};
    use achart_series::SeriesError;
    use achart_view::{LogScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const STYLE: CandleStyle = CandleStyle {
        up: CandleColors {
            body: Paint::Color(Color::rgb(0, 255, 0)),
            border: Paint::Color(Color::rgb(0, 128, 0)),
            wick: Paint::Color(Color::rgb(0, 64, 0)),
        },
        down: CandleColors {
            body: Paint::Color(Color::rgb(255, 0, 0)),
            border: Paint::Color(Color::rgb(128, 0, 0)),
            wick: Paint::Color(Color::rgb(64, 0, 0)),
        },
        body_fraction: 0.5,
        line_width: Length::Pixels(1.0),
    };

    /// A bar at `time` that opens, closes and ranges at one `price`.
    fn flat(time: i64, price: f64) -> (i64, [f64; 4]) {
        (time, [price; 4])
    }

    /// The bodies of the last fill, which [`candles`] makes the down or up bodies.
    fn last_bodies(drawn: &[Command]) -> &[Rect] {
        match drawn
            .iter()
            .rev()
            .find(|command| matches!(command, Command::FillRects { .. }))
        {
            Some(Command::FillRects { rects, .. }) => rects,
            other => panic!("expected bodies, got {other:?}"),
        }
    }

    /// The outlines of bodies at `x` and `y`, `width` by `height`.
    fn outlines(color: Paint, rects: &[[f32; 4]]) -> Command {
        Command::StrokeRects {
            stroke: Stroke {
                color,
                width: Length::Pixels(1.0),
                dash: Dash::SOLID,
            },
            rects: to_rects(rects),
        }
    }

    /// The centre of each body in the first fill, which [`candles`] makes the up or down bodies.
    fn first_body_centers(drawn: &[Command]) -> Vec<f32> {
        match drawn
            .iter()
            .find(|command| matches!(command, Command::FillRects { .. }))
        {
            Some(Command::FillRects { rects, .. }) => {
                rects.iter().map(|rect| rect.x + rect.width / 2.0).collect()
            }
            other => panic!("expected bodies, got {other:?}"),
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
            rects: to_rects(rects),
        }
    }

    fn to_rects(rects: &[[f32; 4]]) -> Vec<Rect> {
        rects
            .iter()
            .map(|&[x, y, width, height]| Rect {
                x,
                y,
                width,
                height,
            })
            .collect()
    }

    #[test]
    fn up_and_down_candles() {
        // Bars 10 pixels apart, so bodies are 5 wide. Prices map to 100 minus the price.
        let bars = bars(&[(1, [40.0, 60.0, 30.0, 50.0]), (2, [50.0, 55.0, 20.0, 25.0])]);
        let drawn = candles(&bars, &time_scale(0, 10, 0.0, 100.0), &price_scale(), STYLE);
        assert_eq!(
            drawn,
            Ok(vec![
                wicks(
                    STYLE.up.wick,
                    &[[(10.0, 40.0), (10.0, 50.0)], [(10.0, 60.0), (10.0, 70.0)]]
                ),
                wicks(
                    STYLE.down.wick,
                    &[[(20.0, 45.0), (20.0, 50.0)], [(20.0, 75.0), (20.0, 80.0)]]
                ),
                bodies(STYLE.up.body, &[[7.5, 50.0, 5.0, 10.0]]),
                bodies(STYLE.down.body, &[[17.5, 50.0, 5.0, 25.0]]),
                outlines(STYLE.up.border, &[[7.5, 50.0, 5.0, 10.0]]),
                outlines(STYLE.down.border, &[[17.5, 50.0, 5.0, 25.0]]),
            ]),
            "one up candle and one down candle, the wicks above and below the bodies"
        );
    }

    #[test]
    fn a_wick_ending_at_the_body_is_left_out() {
        // The up bar's low is its open and the down bar's high is its open.
        let bars = bars(&[(1, [40.0, 60.0, 40.0, 50.0]), (2, [50.0, 50.0, 20.0, 25.0])]);
        let drawn = candles(&bars, &time_scale(0, 10, 0.0, 100.0), &price_scale(), STYLE);
        assert_eq!(
            drawn.map(|drawn| drawn.into_iter().take(2).collect::<Vec<_>>()),
            Ok(vec![
                wicks(STYLE.up.wick, &[[(10.0, 40.0), (10.0, 50.0)]]),
                wicks(STYLE.down.wick, &[[(20.0, 75.0), (20.0, 80.0)]]),
            ]),
            "only the wick above the up body and the one below the down body"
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
        assert_eq!(
            drawn.len(),
            2,
            "one merged up candle without wicks: its body and its outline"
        );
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
            first_body_centers(&drawn),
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
            first_body_centers(&drawn),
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
                wicks(
                    STYLE.up.wick,
                    &[[(1.25, 80.0), (1.25, 85.0)], [(1.25, 90.0), (1.25, 95.0)]]
                ),
                wicks(
                    STYLE.down.wick,
                    &[[(0.5, 30.0), (0.5, 60.0)], [(0.5, 65.0), (0.5, 80.0)]]
                ),
                bodies(STYLE.up.body, &[[0.75, 85.0, 1.0, 5.0]]),
                bodies(STYLE.down.body, &[[0.0, 60.0, 1.0, 5.0]]),
                outlines(STYLE.up.border, &[[0.75, 85.0, 1.0, 5.0]]),
                outlines(STYLE.down.border, &[[0.0, 60.0, 1.0, 5.0]]),
            ]),
            "the first open, highest high, lowest low and last close, halfway between the first \
             and last bar; bars with a NaN price take no part, and a column of them draws nothing"
        );
    }
}
