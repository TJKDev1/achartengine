//! The marker series: a triangle over or under a bar for each row of an event dataset, such as
//! a signal, a fill or an earnings date, with an optional label.

use achart_core::{Dataset, StrValues, Timestamp};
use achart_draw::{Color, Command, Point};
use achart_view::TimeScale;
use alloc::string::String;
use alloc::vec::Vec;

use crate::rows::{f64_column, str_column, time_key, to_f32};
use crate::{SeriesError, ValueScale};

/// How markers look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkerStyle {
    /// The colour of markers above their bar, and of their labels.
    pub above: Color,
    /// The colour of markers below their bar, and of their labels.
    pub below: Color,
    /// The width and height of each triangle, in pixels.
    pub size: f32,
    /// The space between a bar and its marker, and between a marker and its label, in pixels.
    pub gap: f32,
    /// The font size of labels, in pixels.
    pub text_size: f32,
}

impl Default for MarkerStyle {
    /// Red markers above bars and green ones below, 8 pixels across, 4 pixels from their bar,
    /// with 12-pixel labels.
    fn default() -> Self {
        Self {
            above: Color::rgb(239, 83, 80),
            below: Color::rgb(38, 166, 154),
            size: 8.0,
            gap: 4.0,
            text_size: 12.0,
        }
    }
}

/// Draws a marker for each row of `events` at a bar of `bars`: a triangle above the bar's high
/// pointing down at it, or below its low pointing up.
///
/// `events` needs a time key and a string column `position` whose values are `above` or
/// `below`; a row with any other value is left out. If `events` has a string column `text`,
/// each row's text is drawn as a label next to its marker, and an empty string draws no label.
/// `bars` needs a time key and `f64` columns `high` and `low`.
///
/// An event belongs to the last bar at or before its time: a bar's time is when it opens, so an
/// event between two bars happened during the earlier one. Among bars that share a time it takes
/// the last, as the crosshair does. An event before the first bar has no bar and is left out.
/// So is one whose bar is outside the time scale's domain, and one whose bar's price, or the
/// pixel a scale gives it, is NaN or infinite.
///
/// The tip of each triangle sits `style.gap` pixels from the bar. A label starts at the left
/// corner of its triangle, `style.gap` pixels past the triangle's flat side: its baseline is
/// that far above a marker above the bar, and its top is that far below a marker below the
/// bar, taking the font size as the text's height. Labels aren't measured, so they can overlap
/// each other or other marks.
///
/// The markers above bars come first as one [`Command::FillTriangles`], then those below as
/// another, then one [`Command::Text`] per label in the order of `events`. Empty triangle
/// commands are left out.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] when either dataset isn't keyed by time,
/// [`SeriesError::MissingStrColumn`] when `events` has no string column `position` or has a
/// `text` column of another type, and [`SeriesError::MissingColumn`] when `bars` lacks `high` or
/// `low`.
pub fn markers(
    events: &Dataset,
    bars: &Dataset,
    x: &TimeScale,
    y: &impl ValueScale,
    style: MarkerStyle,
) -> Result<Vec<Command>, SeriesError> {
    let events = Events::read(events)?;
    let bars = Bars::read(bars)?;
    let mut drawn = Drawn::default();
    for row in 0..events.times.len() {
        let (Some(&time), Some(position)) = (events.times.get(row), events.position(row)) else {
            continue;
        };
        let Some(marker) = bars.marker(time, position, x, y) else {
            continue;
        };
        let label = events.text(row).filter(|text| !text.is_empty());
        drawn.add(&marker, label, style);
    }
    Ok(drawn.into_commands(style))
}

/// Which side of its bar a marker is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Position {
    Above,
    Below,
}

/// The columns [`markers`] reads from the event dataset.
struct Events<'a> {
    times: &'a [Timestamp],
    positions: &'a StrValues,
    texts: Option<&'a StrValues>,
}

impl<'a> Events<'a> {
    fn read(events: &'a Dataset) -> Result<Self, SeriesError> {
        let texts = match events.column("text") {
            Some(_) => Some(str_column(events, "text")?),
            None => None,
        };
        Ok(Self {
            times: time_key(events)?,
            positions: str_column(events, "position")?,
            texts,
        })
    }

    /// The position of the event in `row`, or `None` if it is neither `above` nor `below`.
    fn position(&self, row: usize) -> Option<Position> {
        match self.positions.get(row)? {
            "above" => Some(Position::Above),
            "below" => Some(Position::Below),
            _ => None,
        }
    }

    fn text(&self, row: usize) -> Option<&'a str> {
        self.texts?.get(row)
    }
}

/// The columns [`markers`] reads from the bars the markers point at.
struct Bars<'a> {
    times: &'a [Timestamp],
    highs: &'a [f64],
    lows: &'a [f64],
}

/// Where a marker goes: the x of its bar, the y of the bar's high or low, and which side of the
/// bar it is on.
struct Marker {
    center: f32,
    edge: f32,
    position: Position,
}

impl<'a> Bars<'a> {
    fn read(bars: &'a Dataset) -> Result<Self, SeriesError> {
        Ok(Self {
            times: time_key(bars)?,
            highs: f64_column(bars, "high")?,
            lows: f64_column(bars, "low")?,
        })
    }

    /// The marker for an event at `time`, or `None` if it has no bar in view with a price the
    /// scales can place.
    fn marker(
        &self,
        time: Timestamp,
        position: Position,
        x: &TimeScale,
        y: &impl ValueScale,
    ) -> Option<Marker> {
        // The first bar after `time`; the one before it is the last at or before `time`.
        let row = self
            .times
            .partition_point(|&bar| bar <= time)
            .checked_sub(1)?;
        let bar_time = *self.times.get(row)?;
        if bar_time < x.start().min(x.end()) || bar_time > x.start().max(x.end()) {
            return None;
        }
        let prices = match position {
            Position::Above => self.highs,
            Position::Below => self.lows,
        };
        let edge = to_f32(y.pixel_of(*prices.get(row)?));
        let center = to_f32(x.pixel_of(bar_time));
        if !edge.is_finite() || !center.is_finite() {
            return None;
        }
        Some(Marker {
            center,
            edge,
            position,
        })
    }
}

/// The triangles and labels [`markers`] has placed so far.
#[derive(Default)]
struct Drawn {
    above: Vec<[Point; 3]>,
    below: Vec<[Point; 3]>,
    labels: Vec<Command>,
}

impl Drawn {
    fn add(&mut self, marker: &Marker, label: Option<&str>, style: MarkerStyle) {
        // Pixel rows grow downwards, so above the bar is towards smaller y.
        let (toward_marker, triangles, color) = match marker.position {
            Position::Above => (-1.0, &mut self.above, style.above),
            Position::Below => (1.0, &mut self.below, style.below),
        };
        let tip = marker.edge + toward_marker * style.gap;
        let flat_side = tip + toward_marker * style.size;
        let half = style.size / 2.0;
        let left = marker.center - half;
        triangles.push([
            Point::new(marker.center, tip),
            Point::new(left, flat_side),
            Point::new(marker.center + half, flat_side),
        ]);
        let Some(content) = label else {
            return;
        };
        let baseline = match marker.position {
            Position::Above => flat_side - style.gap,
            Position::Below => flat_side + style.gap + style.text_size,
        };
        self.labels.push(Command::Text {
            origin: Point::new(left, baseline),
            content: String::from(content),
            size: style.text_size,
            color,
        });
    }

    /// The commands in the order [`markers`] documents.
    fn into_commands(self, style: MarkerStyle) -> Vec<Command> {
        let triangles = [(self.above, style.above), (self.below, style.below)]
            .into_iter()
            .filter(|(triangles, _)| !triangles.is_empty())
            .map(|(triangles, color)| Command::FillTriangles { color, triangles });
        triangles.chain(self.labels).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{MarkerStyle, markers};
    use crate::SeriesError;
    use crate::test_support::{bars, price_scale, time_scale};
    use achart_core::{Column, ColumnValues, Dataset, StrValues, Timestamp};
    use achart_draw::{Color, Command, Point};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    const STYLE: MarkerStyle = MarkerStyle {
        above: Color::rgb(255, 0, 0),
        below: Color::rgb(0, 255, 0),
        size: 4.0,
        gap: 2.0,
        text_size: 10.0,
    };

    /// Events keyed by `time`, with a `position` column and, if `texts` is given, a `text`
    /// column.
    fn events(rows: &[(i64, &str)], texts: Option<&[&str]>) -> Dataset {
        let times = rows.iter().map(|&(t, _)| Timestamp(t)).collect();
        let positions = StrValues::from_strs(rows.iter().map(|&(_, p)| p)).unwrap();
        let mut columns = vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("position", ColumnValues::Str(positions)),
        ];
        if let Some(texts) = texts {
            let texts = StrValues::from_strs(texts.iter().copied()).unwrap();
            columns.push(Column::new("text", ColumnValues::Str(texts)));
        }
        Dataset::new(columns, Some("time")).unwrap()
    }

    /// Bars at times 1 to 5, 10 pixels apart, each with a high of 60 and a low of 40, so the high
    /// is at pixel 40 and the low at pixel 60.
    fn five_bars() -> Dataset {
        bars(&[1, 2, 3, 4, 5].map(|t| (t, [50.0, 60.0, 40.0, 50.0])))
    }

    fn draw(events: &Dataset) -> Result<Vec<Command>, SeriesError> {
        markers(
            events,
            &five_bars(),
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        )
    }

    fn triangles(color: Color, triangles: &[[(f32, f32); 3]]) -> Command {
        Command::FillTriangles {
            color,
            triangles: triangles
                .iter()
                .map(|corners| corners.map(|(x, y)| Point::new(x, y)))
                .collect(),
        }
    }

    fn label(content: &str, (x, y): (f32, f32), color: Color) -> Command {
        Command::Text {
            origin: Point::new(x, y),
            content: String::from(content),
            size: 10.0,
            color,
        }
    }

    /// The x of each triangle's tip, in the order drawn.
    fn tips(drawn: &[Command]) -> Vec<f32> {
        drawn
            .iter()
            .filter_map(|command| match command {
                Command::FillTriangles { triangles, .. } => Some(triangles),
                Command::FillRects { .. }
                | Command::Segments { .. }
                | Command::Polyline { .. }
                | Command::Text { .. } => None,
            })
            .flatten()
            .map(|[tip, _, _]| tip.x)
            .collect()
    }

    #[test]
    fn markers_point_at_the_high_or_the_low() {
        let drawn = draw(&events(
            &[(2, "above"), (3, "below")],
            Some(&["sell", "buy"]),
        ));
        assert_eq!(
            drawn,
            Ok(vec![
                triangles(STYLE.above, &[[(20.0, 38.0), (18.0, 34.0), (22.0, 34.0)]]),
                triangles(STYLE.below, &[[(30.0, 62.0), (28.0, 66.0), (32.0, 66.0)]]),
                label("sell", (18.0, 32.0), STYLE.above),
                label("buy", (28.0, 78.0), STYLE.below),
            ]),
            "a tip 2 pixels over the high at 40 and under the low at 60, each 4 pixels tall, \
             with its label 2 pixels past it"
        );
    }

    #[test]
    fn an_event_belongs_to_the_last_bar_at_or_before_it() {
        let bars = bars(&[
            (10, [5.0, 60.0, 40.0, 5.0]),
            (20, [5.0, 70.0, 40.0, 5.0]),
            (20, [5.0, 80.0, 40.0, 5.0]),
            (30, [5.0, 90.0, 40.0, 5.0]),
        ]);
        let events = events(
            &[(5, "above"), (10, "above"), (25, "above"), (99, "above")],
            None,
        );
        let drawn = markers(
            &events,
            &bars,
            &time_scale(0, 100, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        let tip = |x: f32, high: f32| {
            [
                (x, 98.0 - high),
                (x - 2.0, 94.0 - high),
                (x + 2.0, 94.0 - high),
            ]
        };
        assert_eq!(
            drawn,
            Ok(vec![triangles(
                STYLE.above,
                &[tip(10.0, 60.0), tip(20.0, 80.0), tip(30.0, 90.0)]
            )]),
            "nothing before the first bar, the bar at the event's time, the later of the two bars \
             at 20 for an event at 25, and the last bar for an event after it"
        );
    }

    #[test]
    fn markers_whose_bar_is_off_screen_are_left_out() {
        let events = events(
            &[(1, "above"), (2, "above"), (4, "below"), (5, "below")],
            None,
        );
        let drawn = markers(
            &events,
            &five_bars(),
            &time_scale(2, 4, 0.0, 100.0),
            &price_scale(),
            STYLE,
        )
        .unwrap();
        assert_eq!(
            tips(&drawn),
            [0.0, 100.0],
            "bars 2 and 4 are on the edges of the view, and bars 1 and 5 outside it"
        );
        let reversed = markers(
            &events,
            &five_bars(),
            &time_scale(4, 2, 0.0, 100.0),
            &price_scale(),
            STYLE,
        )
        .unwrap();
        assert_eq!(
            tips(&reversed),
            [100.0, 0.0],
            "a scale running right to left"
        );
    }

    #[test]
    fn markers_at_bars_without_a_finite_price_are_left_out() {
        let bars = bars(&[
            (1, [1.0, f64::NAN, 40.0, 1.0]),
            (2, [1.0, 60.0, f64::NAN, 1.0]),
            (3, [1.0, f64::INFINITY, 40.0, 1.0]),
            (4, [1.0, 60.0, 40.0, 1.0]),
        ]);
        let events = events(
            &[
                (1, "above"),
                (1, "below"),
                (2, "above"),
                (2, "below"),
                (3, "above"),
            ],
            None,
        );
        let drawn = markers(
            &events,
            &bars,
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        )
        .unwrap();
        assert_eq!(
            tips(&drawn),
            [20.0, 10.0],
            "only the side with a finite price: the high of bar 2 and the low of bar 1"
        );
    }

    #[test]
    fn empty_labels_and_unknown_positions_draw_nothing() {
        let drawn = draw(&events(
            &[(1, "above"), (2, "sideways"), (3, "below")],
            Some(&["", "lost", "kept"]),
        ));
        assert_eq!(
            drawn,
            Ok(vec![
                triangles(STYLE.above, &[[(10.0, 38.0), (8.0, 34.0), (12.0, 34.0)]]),
                triangles(STYLE.below, &[[(30.0, 62.0), (28.0, 66.0), (32.0, 66.0)]]),
                label("kept", (28.0, 78.0), STYLE.below),
            ]),
            "no label for the empty text, and no marker for a position that isn't above or below"
        );
        assert_eq!(
            draw(&events(&[], None)),
            Ok(vec![]),
            "no events draw nothing"
        );
    }

    #[test]
    fn missing_columns_are_errors() {
        let without_position = Dataset::new(
            vec![Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(1)]),
            )],
            Some("time"),
        )
        .unwrap();
        assert_eq!(
            draw(&without_position),
            Err(SeriesError::MissingStrColumn(String::from("position"))),
            "no position column"
        );
        let mut columns = events(&[(1, "above")], None).columns().to_vec();
        columns.push(Column::new("text", ColumnValues::F64(vec![1.0])));
        let numeric_text = Dataset::new(columns, Some("time")).unwrap();
        assert_eq!(
            draw(&numeric_text),
            Err(SeriesError::MissingStrColumn(String::from("text"))),
            "a text column of numbers"
        );
        let unkeyed = Dataset::new(
            vec![Column::new(
                "position",
                ColumnValues::Str(StrValues::from_strs(["above"]).unwrap()),
            )],
            None,
        )
        .unwrap();
        assert_eq!(
            draw(&unkeyed),
            Err(SeriesError::NoTimeKey),
            "unkeyed events"
        );
        let mut columns = five_bars().columns().to_vec();
        columns.retain(|column| column.name != "low");
        let without_low = Dataset::new(columns, Some("time")).unwrap();
        assert_eq!(
            markers(
                &events(&[(1, "below")], None),
                &without_low,
                &time_scale(0, 10, 0.0, 100.0),
                &price_scale(),
                STYLE
            ),
            Err(SeriesError::MissingColumn(String::from("low"))),
            "bars without a low"
        );
    }
}
