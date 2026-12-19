//! The volume profile series: one horizontal bar per row of prices, as long as its volume.

use achart_core::settings::{
    Settings, StaticChoice, StaticField, StaticGroup, StaticSettingsSchema,
};
use achart_core::{ColumnSpec, ColumnType, Dataset, Schema};
use achart_draw::theme::ColorToken;
use achart_draw::{Command, Paint, Rect};
use achart_view::{Frame, LinearScale, Span};
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use achart_series::rows::{f64_column, fit, input, time_keyed, to_f32};
use achart_series::{Bound, Drawn, Series, SeriesError, ValueScale, paint_setting};

/// How a volume profile looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileStyle {
    /// The colour of the bars.
    pub color: Paint,
    /// How much of its row a bar fills, from 0 to 1, leaving the rest as a gap between bars.
    pub row_fraction: f32,
}

impl Default for ProfileStyle {
    /// Bars in the theme's [`ColorToken::NeutralFill`], see-through so candles show through,
    /// that fill 80% of their rows.
    fn default() -> Self {
        Self {
            color: ColorToken::NeutralFill.into(),
            row_fraction: 0.8,
        }
    }
}

/// Draws a volume profile, such as the output of `achart_transforms::VolumeProfile`.
///
/// `profile` needs `f64` columns `low`, `high` and `volume`, one dataset row per row of
/// prices. Each dataset row becomes a bar that spans its prices on `y` and runs from the pixel
/// of volume 0 on `volume_scale` to the pixel of its volume. If `volume_scale` runs from right
/// to left, the bars grow leftward from the right edge, which suits a profile beside a
/// right-hand price axis.
///
/// Each bar is at least one pixel tall. A row whose prices or volume give a NaN or infinite
/// pixel, or whose volume is 0, is left out. A `row_fraction` outside 0 to 1 is clamped to
/// that range. The bars come as one [`Command::FillRects`], or none if there are no bars.
///
/// # Errors
///
/// [`SeriesError::MissingColumn`] when `profile` lacks a column.
pub fn volume_profile(
    profile: &Dataset,
    y: &impl ValueScale,
    volume_scale: &LinearScale,
    style: ProfileStyle,
) -> Result<Vec<Command>, SeriesError> {
    let lows = f64_column(profile, "low")?;
    let highs = f64_column(profile, "high")?;
    let volumes = f64_column(profile, "volume")?;
    let fraction = style.row_fraction.max(0.0).min(1.0);
    let rects: Vec<Rect> = lows
        .iter()
        .zip(highs.iter())
        .zip(volumes.iter())
        .filter(|&(_, traded)| traded != 0.0)
        .filter_map(|((low, high), traded)| bar(low..high, traded, y, volume_scale))
        .map(|row| shrink_row(row, fraction))
        .collect();
    if rects.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![Command::FillRects {
        color: style.color,
        rects,
    }])
}

/// The volume profile series as a [`Series`]: [`volume_profile()`] of its second input, against
/// the edge of the plot, in the theme's [`ColorToken::NeutralFill`] unless overridden by
/// settings.
///
/// The main input is the bars the profile was made from, keyed by time, which the series reads
/// nothing from but the rows; the second needs `f64` columns `low`, `high` and `volume`, and
/// may be keyed by anything, such as price. The axis fits the profile's lows and highs, and the
/// legend shows nothing. It draws no hit shapes: its bars stand for rows of the profile, not of
/// the main input.
///
/// # Settings
///
/// - `row_fraction`: how much of its row a bar fills, 0.8 unless set.
/// - `width_fraction`: how much of the plot's width the longest bar takes, 0.25 unless set.
/// - `side`: `right` or `left`, the edge the bars grow from, `right` unless set.
/// - `color`: the bar colour, `{color.neutral-fill}` unless set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VolumeProfile;

impl VolumeProfile {
    /// The volume profile's settings.
    pub const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[
            StaticField::f64("row_fraction", "Row height", 0.8, 0.0..=1.0, 0.05),
            StaticField::f64("width_fraction", "Width", 0.25, 0.05..=1.0, 0.05),
            StaticField::choice("side", "Side", "right", SIDES),
            StaticField::colour("color", "Colour", "{color.neutral-fill}").primary(),
        ],
    )]);
}

/// The options of the volume profile's `side` setting.
const SIDES: &[StaticChoice] = &[
    StaticChoice {
        value: "right",
        label: "Right",
    },
    StaticChoice {
        value: "left",
        label: "Left",
    },
];

impl Series for VolumeProfile {
    fn settings(&self) -> StaticSettingsSchema {
        Self::SETTINGS
    }

    fn bind(&self, _settings: &Settings) -> Result<Bound, SeriesError> {
        let profile = Schema {
            columns: ["low", "high", "volume"]
                .map(|name| ColumnSpec::new(name, ColumnType::F64))
                .to_vec(),
            key: None,
            tags: Vec::new(),
        };
        Ok(Bound {
            inputs: vec![time_keyed(&[]), profile],
            fit: fit(1, &["low", "high"], &[]),
            legend: Vec::new(),
        })
    }

    fn draw(
        &self,
        settings: &Settings,
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        let style = ProfileStyle {
            color: paint_setting(settings, "color")?,
            row_fraction: to_f32(settings.f64("row_fraction")?),
        };
        let profile = input(inputs, 1)?;
        // Read every column first, so a profile without one is an error even when it draws
        // nothing.
        f64_column(profile, "low")?;
        f64_column(profile, "high")?;
        let longest = f64_column(profile, "volume")?
            .iter()
            .filter(|volume| volume.is_finite())
            .fold(0.0, f64::max);
        let plot = frame.x.pixels();
        let width = (plot.max() - plot.min()) * settings.f64("width_fraction")?;
        let pixels = match settings.str("side")? {
            "left" => Span::new(plot.min(), plot.min() + width),
            // `right`, and a value the schema doesn't list, which the host refuses before a draw.
            _ => Span::new(plot.max(), plot.max() - width),
        };
        // A profile with no volume, or a plot with no width, has no scale and no bars.
        let Ok(volume_scale) = LinearScale::new(Span::new(0.0, longest), pixels) else {
            return Ok(Drawn::default());
        };
        Ok(Drawn {
            commands: volume_profile(profile, &frame.y, &volume_scale, style)?,
            shapes: Vec::new(),
        })
    }
}

/// The bar for a row of `prices` where `traded` volume traded, filling the row's height, or
/// `None` if a scale gives it a NaN or infinite pixel.
fn bar(
    prices: Range<f64>,
    traded: f64,
    y: &impl ValueScale,
    volume_scale: &LinearScale,
) -> Option<Rect> {
    let [low_px, high_px] = [prices.start, prices.end].map(|price| to_f32(y.pixel_of(price)));
    let [zero_px, end_px] = [0.0, traded].map(|volume| to_f32(volume_scale.pixel_of(volume)));
    let row = Rect {
        x: zero_px.min(end_px),
        y: low_px.min(high_px),
        width: (end_px - zero_px).abs(),
        height: (high_px - low_px).abs(),
    };
    is_finite(row).then_some(row)
}

/// Whether every part of `rect` is a finite number.
fn is_finite(rect: Rect) -> bool {
    [rect.x, rect.y, rect.width, rect.height]
        .iter()
        .all(|part| part.is_finite())
}

/// `row` shrunk to `fraction` of its height around its centre, but never under one pixel.
fn shrink_row(row: Rect, fraction: f32) -> Rect {
    let height = (row.height * fraction).max(1.0);
    Rect {
        y: row.y + (row.height - height) / 2.0,
        height,
        ..row
    }
}

#[cfg(test)]
mod tests {
    use super::{ProfileStyle, volume_profile};
    use crate::test_support::price_scale;
    use achart_core::{Column, ColumnValues, Dataset};
    use achart_draw::{Color, Command, Paint, Rect};
    use achart_series::SeriesError;
    use achart_view::{LinearScale, LogScale, Span};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const STYLE: ProfileStyle = ProfileStyle {
        color: Paint::Color(Color::rgb(0, 0, 255)),
        row_fraction: 0.5,
    };

    /// A profile keyed by `low`, from rows of `(low, high, volume)`.
    fn profile(rows: &[(f64, f64, f64)]) -> Dataset {
        let column =
            |pick: fn(&(f64, f64, f64)) -> f64| ColumnValues::F64(rows.iter().map(pick).collect());
        Dataset::new(
            vec![
                Column::new("low", column(|row| row.0)),
                Column::new("high", column(|row| row.1)),
                Column::new("volume", column(|row| row.2)),
            ],
            Some("low"),
        )
        .unwrap()
    }

    /// A volume scale that maps volume 0 to pixel `zero` and 10 to pixel `ten`.
    fn volume_scale(zero: f64, ten: f64) -> LinearScale {
        LinearScale::new(Span::new(0.0, 10.0), Span::new(zero, ten)).unwrap()
    }

    /// The rectangles of a draw list of one `FillRects`, or none if it is empty.
    fn rects(drawn: &[Command]) -> Vec<[f32; 4]> {
        match drawn {
            [] => Vec::new(),
            [Command::FillRects { rects, .. }] => rects
                .iter()
                .map(|r| [r.x, r.y, r.width, r.height])
                .collect(),
            other => panic!("expected one FillRects, got {other:?}"),
        }
    }

    #[test]
    fn each_row_is_a_bar_as_long_as_its_volume() {
        // Prices are 100 minus their pixel, so the row from 10 to 20 spans pixels 80 to 90.
        let rows = profile(&[(10.0, 20.0, 5.0), (20.0, 30.0, 10.0)]);
        let drawn = volume_profile(&rows, &price_scale(), &volume_scale(0.0, 100.0), STYLE);
        assert_eq!(
            drawn,
            Ok(vec![Command::FillRects {
                color: STYLE.color,
                rects: vec![
                    Rect {
                        x: 0.0,
                        y: 82.5,
                        width: 50.0,
                        height: 5.0
                    },
                    Rect {
                        x: 0.0,
                        y: 72.5,
                        width: 100.0,
                        height: 5.0
                    },
                ],
            }]),
            "half-height bars in the middle of their rows"
        );
    }

    #[test]
    fn a_reversed_volume_scale_draws_from_the_right() {
        let rows = profile(&[(10.0, 20.0, 5.0)]);
        let drawn = volume_profile(&rows, &price_scale(), &volume_scale(200.0, 100.0), STYLE);
        assert_eq!(
            rects(&drawn.unwrap()),
            [[150.0, 82.5, 50.0, 5.0]],
            "from pixel 200 back to 150"
        );
    }

    #[test]
    fn rows_it_cant_draw_are_left_out() {
        let rows = profile(&[
            (10.0, 20.0, 0.0),
            (20.0, 30.0, f64::NAN),
            (30.0, 40.0, f64::INFINITY),
            (40.0, 50.0, 2.0),
        ]);
        let drawn = volume_profile(&rows, &price_scale(), &volume_scale(0.0, 100.0), STYLE);
        assert_eq!(
            rects(&drawn.unwrap()),
            [[0.0, 52.5, 20.0, 5.0]],
            "only the row from 40 to 50"
        );
        let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
        let below_zero = profile(&[(-1.0, 0.0, 2.0)]);
        let drawn = volume_profile(&below_zero, &log, &volume_scale(0.0, 100.0), STYLE);
        assert_eq!(drawn, Ok(vec![]), "no logarithm for prices of 0 and below");
    }

    #[test]
    fn thin_rows_still_show_and_the_fraction_is_clamped() {
        // Rows 4 pixels and a quarter pixel tall.
        let rows = profile(&[(10.0, 14.0, 10.0), (20.0, 20.25, 10.0)]);
        let heights = [0.5, 3.0, -1.0].map(|row_fraction| {
            let style = ProfileStyle {
                row_fraction,
                ..STYLE
            };
            let drawn = volume_profile(&rows, &price_scale(), &volume_scale(0.0, 10.0), style);
            rects(&drawn.unwrap())
                .iter()
                .map(|rect| rect[3])
                .collect::<Vec<f32>>()
        });
        assert_eq!(
            heights,
            [vec![2.0, 1.0], vec![4.0, 1.0], vec![1.0, 1.0]],
            "3 fills the rows, -1 leaves nothing, and a bar is never under a pixel tall"
        );
    }

    #[test]
    fn a_missing_column_is_an_error() {
        let mut columns = profile(&[(1.0, 2.0, 3.0)]).columns().to_vec();
        columns.retain(|column| column.name != "volume");
        let without_volume = Dataset::new(columns, Some("low")).unwrap();
        assert_eq!(
            volume_profile(
                &without_volume,
                &price_scale(),
                &volume_scale(0.0, 1.0),
                STYLE
            ),
            Err(SeriesError::MissingColumn(String::from("volume"))),
            "no volume column"
        );
    }
}
