//! The marker series: a triangle over or under a bar for each row of an event dataset, such as
//! a signal, a fill or an earnings date, with an optional label.

use achart_core::{Dataset, Timestamp};
use achart_draw::{Color, Command, Point};
use achart_view::TimeScale;
use alloc::string::String;
use alloc::vec::Vec;

use crate::rows::{F64Column, StrColumn, f64_column, str_column, time_key, to_f32};
use crate::{SeriesError, ValueScale};

/// How markers look.
///
/// `size`, `gap` and `text_size` must be finite: they go into pixel positions unchecked.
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

/// Draws a marker for each row of `events` at a bar of `bars`: a triangle past the bar's high
/// pointing back at it, or past its low.
///
/// `events` needs a time key and a string column `position` whose values are `above` or
/// `below`; a row with any other value, or none, is left out. If `events` has a string column
/// `text`, each row's text is drawn as a label next to its marker, and an empty or missing text
/// draws no label. `bars` needs a time key and `f64` columns `high` and `low`; a missing price
/// counts as NaN.
///
/// An event belongs to the last bar at or before its time: a bar's time is when it opens, so an
/// event between two bars happened during the earlier one. Among bars that share a time it takes
/// the last, as the crosshair does. The last bar has no next bar to end it, so it is taken to
/// run as long as the gap between its time and the time of the bar before it; an event at or
/// after that end has no bar. With a single bar there is no gap to measure, and every event
/// from its time on belongs to it. An event without a bar is left out, and so is one whose bar
/// is outside the time scale's domain, or whose bar's price, or the pixel a scale gives it, is
/// NaN or infinite.
///
/// A marker above the bar goes on the side of its high away from its low, and one below on the
/// side of its low away from its high, so markers stay outside the bar on a price scale that
/// puts higher prices lower down. When the high and low are at the same pixel, or either pixel
/// isn't finite, markers above go up the screen and markers below go down it.
///
/// The tip of each triangle sits `style.gap` pixels from the bar. A label starts at the left
/// corner of its triangle, `style.gap` pixels past the triangle's flat side, taking the font size
/// as the text's height. For a marker up the screen from its bar, the label's baseline is that
/// far above the triangle. For one down the screen, the label's top is that far below it. Labels
/// aren't measured, so they can overlap each other or other marks.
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
    for (row, &time) in events.times.iter().enumerate() {
        let Some(position) = events.position(row) else {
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
    positions: StrColumn<'a>,
    texts: Option<StrColumn<'a>>,
}

impl<'a> Events<'a> {
    fn read(events: &'a Dataset) -> Result<Self, SeriesError> {
        let times = time_key(events)?;
        let positions = str_column(events, "position")?;
        let texts = match events.column("text") {
            Some(_) => Some(str_column(events, "text")?),
            None => None,
        };
        Ok(Self {
            times,
            positions,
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
    highs: F64Column<'a>,
    lows: F64Column<'a>,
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
        if self.last_bar_ends_by(time) {
            return None;
        }
        // The first bar after `time`; the one before it is the last at or before `time`.
        let row = self
            .times
            .partition_point(|&bar| bar <= time)
            .checked_sub(1)?;
        let bar_time = *self.times.get(row)?;
        if bar_time < x.start().min(x.end()) || bar_time > x.start().max(x.end()) {
            return None;
        }
        let high = to_f32(y.pixel_of(self.highs.get(row)?));
        let low = to_f32(y.pixel_of(self.lows.get(row)?));
        // Price scales usually put higher prices up the screen, but a reversed one puts them down.
        let away_from_low = if high > low {
            Direction::Down
        } else {
            Direction::Up
        };
        let (edge, direction) = match position {
            Position::Above => (high, away_from_low),
            Position::Below => (low, away_from_low.opposite()),
        };
        let center = to_f32(x.pixel_of(bar_time));
        if !edge.is_finite() || !center.is_finite() {
            return None;
        }
        Some(Marker {
            center,
            edge,
            position,
            direction,
        })
    }

    /// Whether the last bar has ended by `time`. With no next bar to end it, the last bar runs
    /// for as long as the gap since the bar before it, so an event long after the data isn't
    /// pinned to it. A single bar never ends.
    fn last_bar_ends_by(&self, time: Timestamp) -> bool {
        let Some(&last) = self.times.last() else {
            return false;
        };
        let Some(&previous) = self
            .times
            .partition_point(|&bar| bar < last)
            .checked_sub(1)
            .and_then(|row| self.times.get(row))
        else {
            return false;
        };
        let interval = last.0.saturating_sub(previous.0);
        time.0 >= last.0.saturating_add(interval)
    }
}

/// Where a marker goes: the x of its bar, the y of the bar's high or low, which side of the bar
/// it is on, and which way that is on screen.
struct Marker {
    center: f32,
    edge: f32,
    position: Position,
    direction: Direction,
}

/// Which way on screen a marker lies from its bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Up,
    Down,
}

impl Direction {
    fn opposite(self) -> Self {
        match self {
            Self::Up => Self::Down,
            Self::Down => Self::Up,
        }
    }

    /// The sign of a step this way, in pixels: pixel rows grow downwards.
    fn sign(self) -> f32 {
        match self {
            Self::Up => -1.0,
            Self::Down => 1.0,
        }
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
        let (triangles, color) = match marker.position {
            Position::Above => (&mut self.above, style.above),
            Position::Below => (&mut self.below, style.below),
        };
        let toward_marker = marker.direction.sign();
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
        let baseline = match marker.direction {
            Direction::Up => flat_side - style.gap,
            Direction::Down => flat_side + style.gap + style.text_size,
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
    use crate::test_support::{bars, price_scale, time_scale, without};
    use achart_core::{Column, ColumnValues, Dataset, StrValues, Timestamp};
    use achart_draw::{Color, Command, Point};
    use achart_view::{LinearScale, Span};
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
            &[
                (5, "above"),
                (10, "above"),
                (25, "above"),
                (35, "above"),
                (40, "above"),
                (99, "above"),
            ],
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
             at 20 for an event at 25, the last bar for an event within one bar interval after \
             it, and nothing from 40 on, where the last bar's interval ends"
        );
    }

    #[test]
    fn a_single_bar_takes_every_event_from_its_time_on() {
        let drawn = markers(
            &events(&[(5, "above"), (10, "above"), (99, "above")], None),
            &bars(&[(10, [5.0, 60.0, 40.0, 5.0])]),
            &time_scale(0, 100, 0.0, 100.0),
            &price_scale(),
            STYLE,
        )
        .unwrap();
        assert_eq!(
            tips(&drawn),
            [10.0, 10.0],
            "with no bar before it to give an interval, the bar has no end"
        );
    }

    #[test]
    fn markers_stay_outside_the_bar_on_a_reversed_price_scale() {
        let upside_down = LinearScale::new(Span::new(0.0, 100.0), Span::new(0.0, 100.0)).unwrap();
        let drawn = markers(
            &events(&[(2, "above"), (3, "below")], Some(&["sell", "buy"])),
            &five_bars(),
            &time_scale(0, 10, 0.0, 100.0),
            &upside_down,
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![
                triangles(STYLE.above, &[[(20.0, 62.0), (18.0, 66.0), (22.0, 66.0)]]),
                triangles(STYLE.below, &[[(30.0, 38.0), (28.0, 34.0), (32.0, 34.0)]]),
                label("sell", (18.0, 78.0), STYLE.above),
                label("buy", (28.0, 32.0), STYLE.below),
            ]),
            "the high at pixel 60 and the low at pixel 40, so markers above go down the screen \
             and markers below go up it, each with its label past it"
        );
        let flat = markers(
            &events(&[(1, "above"), (1, "below")], None),
            &bars(&[(1, [50.0, 50.0, 50.0, 50.0])]),
            &time_scale(0, 10, 0.0, 100.0),
            &upside_down,
            STYLE,
        );
        assert_eq!(
            flat,
            Ok(vec![
                triangles(STYLE.above, &[[(10.0, 48.0), (8.0, 44.0), (12.0, 44.0)]]),
                triangles(STYLE.below, &[[(10.0, 52.0), (8.0, 56.0), (12.0, 56.0)]]),
            ]),
            "a bar whose high and low share a pixel, with markers above going up the screen and \
             markers below going down it"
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
    fn missing_values_draw_no_marker_or_label() {
        let events = events(
            &[(1, "above"), (2, "above"), (3, "below")],
            Some(&["sell", "lost", "hidden"]),
        );
        let events = without(&without(&events, "position", &[1]), "text", &[2]);
        let bars = without(&five_bars(), "high", &[0]);
        let drawn = markers(
            &events,
            &bars,
            &time_scale(0, 10, 0.0, 100.0),
            &price_scale(),
            STYLE,
        );
        assert_eq!(
            drawn,
            Ok(vec![triangles(
                STYLE.below,
                &[[(30.0, 62.0), (28.0, 66.0), (32.0, 66.0)]]
            )]),
            "no marker above a bar without a high or for an event without a position, and no \
             label for an event without text"
        );
    }

    #[test]
    fn datasets_without_the_needed_columns_are_errors() {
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
            vec![Column::new("text", ColumnValues::F64(vec![1.0]))],
            None,
        )
        .unwrap();
        assert_eq!(
            draw(&unkeyed),
            Err(SeriesError::NoTimeKey),
            "unkeyed events, reported before their missing position and numeric text"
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
