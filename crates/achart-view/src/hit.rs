//! Hit-testing: the series row, drawing or handle under a point (DESIGN §4.1).

use achart_core::DrawingId;
use achart_draw::{Point, Rect};

/// A series on a chart, by an id the app gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeriesId(pub u64);

/// The id of a control on screen, such as a button, which the screen that draws it chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ControlId(pub u64);

/// What a [`HitShape`] stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A row of a series, such as one candle.
    Series {
        /// The series.
        series: SeriesId,
        /// The row of the series' dataset.
        row: usize,
    },
    /// A drawing's body, such as a trendline's line.
    Drawing(DrawingId),
    /// One of a drawing's handles, which the user drags to change it.
    Handle {
        /// The drawing the handle belongs to.
        drawing: DrawingId,
        /// Which of the drawing's handles, in the order the drawing numbers them.
        handle: usize,
    },
    /// A control, such as a button on a dialog drawn over the chart.
    Control(ControlId),
}

/// A shape on screen, in the pixels of draw commands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// A disc, such as a handle or a marker. A `radius` of 0 is a single point.
    Disc {
        /// The centre.
        center: Point,
        /// The radius, in pixels.
        radius: f32,
    },
    /// A straight line between two points, such as part of a line series or a trendline.
    Segment([Point; 2]),
    /// A rectangle, such as a candle's body or a histogram bar. A negative width or height
    /// extends left or up from `x` and `y`.
    Rect(Rect),
}

/// A shape and what it stands for, one entry in the list [`hit_test`] searches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitShape {
    /// What a hit on the shape means.
    pub target: Target,
    /// Where it is.
    pub shape: Shape,
}

/// What [`hit_test`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// What is under the point.
    pub target: Target,
    /// Pixels from the point to the shape's edge, 0 inside it.
    pub distance: f64,
}

/// The target under `point`: the shape in `shapes` within `tolerance` pixels of it that the
/// user most likely means.
///
/// Controls come before handles, handles before drawings, and drawings before series rows,
/// whatever their distances. A control is drawn over the chart. A trendline's line runs through
/// its handles, so a press near a handle would otherwise grab the line. A drawing lies on top of
/// the series it was drawn on. Among targets of the same kind the nearest wins, and of equal
/// distances the later in `shapes`, which is drawn on top when `shapes` is in draw order.
///
/// A shape at exactly `tolerance` pixels is hit. Returns `None` when no shape is that close,
/// and when `point` or `tolerance` is NaN or `tolerance` is negative.
///
/// The search looks at every shape, so `shapes` should hold what is on screen: with level of
/// detail (§5) that is a few marks per pixel column.
///
/// A line series has one segment between each pair of neighbouring rows. For a hit on it to name
/// the nearer row, pass each segment as two halves, each tagged with the row at its outer end.
#[must_use]
pub fn hit_test(shapes: &[HitShape], point: Point, tolerance: f64) -> Option<Hit> {
    let mut best: Option<Hit> = None;
    for shape in shapes {
        let distance = shape.shape.distance_to(point);
        // False when `distance` or `tolerance` is NaN, which `distance > tolerance` wouldn't be.
        let within = distance <= tolerance;
        if !within {
            continue;
        }
        let candidate = Hit {
            target: shape.target,
            distance,
        };
        if best.is_none_or(|best| candidate.beats(&best)) {
            best = Some(candidate);
        }
    }
    best
}

impl Hit {
    /// Whether this hit, from a shape later in the list, wins over `earlier`.
    fn beats(&self, earlier: &Self) -> bool {
        match self.target.rank().cmp(&earlier.target.rank()) {
            core::cmp::Ordering::Greater => true,
            core::cmp::Ordering::Less => false,
            core::cmp::Ordering::Equal => self.distance <= earlier.distance,
        }
    }
}

impl Target {
    /// Which kinds of target win over others, as described on [`hit_test`]: higher wins.
    const fn rank(self) -> u8 {
        match self {
            Self::Series { .. } => 0,
            Self::Drawing(_) => 1,
            Self::Handle { .. } => 2,
            Self::Control(_) => 3,
        }
    }
}

impl Shape {
    /// Pixels from `point` to the nearest part of the shape, 0 inside it, or NaN when `point` or
    /// the shape has a NaN coordinate.
    fn distance_to(self, point: Point) -> f64 {
        // `f64::max` and `clamp` would turn a NaN into a number, so check first.
        if point.x.is_nan() || point.y.is_nan() || self.has_nan() {
            return f64::NAN;
        }
        let (x, y) = (f64::from(point.x), f64::from(point.y));
        match self {
            Self::Disc { center, radius } => {
                let to_center = length(x - f64::from(center.x), y - f64::from(center.y));
                (to_center - f64::from(radius)).max(0.0)
            }
            Self::Segment([start, end]) => distance_to_segment((x, y), start, end),
            Self::Rect(rect) => distance_to_rect((x, y), rect),
        }
    }

    /// Whether any of the shape's numbers is NaN. A segment's distance carries a NaN through
    /// to its result, so only discs and rectangles need the check.
    fn has_nan(self) -> bool {
        match self {
            Self::Disc { center, radius } => {
                center.x.is_nan() || center.y.is_nan() || radius.is_nan()
            }
            Self::Segment(_) => false,
            Self::Rect(rect) => [rect.x, rect.y, rect.width, rect.height]
                .iter()
                .any(|value| value.is_nan()),
        }
    }
}

/// Pixels from `point` to the nearest point between `start` and `end`.
fn distance_to_segment(point: (f64, f64), start: Point, end: Point) -> f64 {
    let (start_x, start_y) = (f64::from(start.x), f64::from(start.y));
    let (along_x, along_y) = (f64::from(end.x) - start_x, f64::from(end.y) - start_y);
    let (to_x, to_y) = (point.0 - start_x, point.1 - start_y);
    let squared_length = along_x * along_x + along_y * along_y;
    // How far along the segment the nearest point is, from 0 at `start` to 1 at `end`. A
    // segment with both ends in one place is that point.
    let fraction = if squared_length > 0.0 {
        ((to_x * along_x + to_y * along_y) / squared_length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    length(to_x - fraction * along_x, to_y - fraction * along_y)
}

/// Pixels from `point` to the nearest point of `rect`, 0 inside it or on its edge.
fn distance_to_rect(point: (f64, f64), rect: Rect) -> f64 {
    let (x, width) = (f64::from(rect.x), f64::from(rect.width));
    let (y, height) = (f64::from(rect.y), f64::from(rect.height));
    let outside_x = outside((x.min(x + width), x.max(x + width)), point.0);
    let outside_y = outside((y.min(y + height), y.max(y + height)), point.1);
    length(outside_x, outside_y)
}

/// How far `value` lies outside `low..=high`, 0 inside it.
fn outside((low, high): (f64, f64), value: f64) -> f64 {
    (low - value).max(value - high).max(0.0)
}

/// The length of the vector `(x, y)`.
fn length(x: f64, y: f64) -> f64 {
    libm::hypot(x, y)
}

#[cfg(test)]
mod tests {
    use super::{ControlId, DrawingId, Hit, HitShape, SeriesId, Shape, Target, hit_test};
    use achart_draw::{Point, Rect};

    const DRAWING: Target = Target::Drawing(DrawingId(1));
    const CONTROL: Target = Target::Control(ControlId(4));

    fn at(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    fn row(row: usize) -> Target {
        Target::Series {
            series: SeriesId(7),
            row,
        }
    }

    fn handle(handle: usize) -> Target {
        Target::Handle {
            drawing: DrawingId(1),
            handle,
        }
    }

    /// Checks the distance `hit_test` reports from each point to `shape` alone, with a
    /// tolerance that takes anything. A case is (point, distance, name).
    fn check_distances(shape: Shape, cases: &[((f32, f32), f64, &str)]) {
        let shapes = [HitShape {
            target: DRAWING,
            shape,
        }];
        for &((x, y), expected, case) in cases {
            let hit = hit_test(&shapes, at(x, y), f64::INFINITY);
            assert_eq!(hit.map(|hit| hit.distance), Some(expected), "{case}");
        }
    }

    #[test]
    fn distances_to_a_disc() {
        let disc = Shape::Disc {
            center: at(10.0, 10.0),
            radius: 2.0,
        };
        check_distances(
            disc,
            &[
                ((13.0, 14.0), 3.0, "from its edge"),
                ((11.0, 10.0), 0.0, "inside"),
                ((10.0, 10.0), 0.0, "the centre"),
            ],
        );
    }

    #[test]
    fn distances_to_a_segment() {
        let horizontal = Shape::Segment([at(0.0, 0.0), at(10.0, 0.0)]);
        check_distances(
            horizontal,
            &[
                ((4.0, 3.0), 3.0, "across it"),
                ((4.0, -3.0), 3.0, "from the other side"),
                ((-3.0, 4.0), 5.0, "past its start"),
                ((13.0, 4.0), 5.0, "past its end"),
                ((6.0, 0.0), 0.0, "on it"),
            ],
        );
        // 10 pixels long, along (0.6, 0.8), so its distances are whole numbers.
        let diagonal = Shape::Segment([at(0.0, 0.0), at(6.0, 8.0)]);
        check_distances(
            diagonal,
            &[
                ((7.0, 1.0), 5.0, "diagonal, across its middle"),
                ((9.0, 12.0), 5.0, "diagonal, past its end"),
                ((-3.0, -4.0), 5.0, "diagonal, before its start"),
            ],
        );
        let vertical = Shape::Segment([at(2.0, 0.0), at(2.0, 10.0)]);
        check_distances(vertical, &[((5.0, 4.0), 3.0, "vertical")]);
        let dot = Shape::Segment([at(1.0, 1.0), at(1.0, 1.0)]);
        check_distances(dot, &[((4.0, 5.0), 5.0, "both ends in one place")]);
    }

    #[test]
    fn distances_to_a_rectangle() {
        let rect = Shape::Rect(Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 4.0,
        });
        check_distances(
            rect,
            &[
                ((5.0, 2.0), 0.0, "inside"),
                ((10.0, 4.0), 0.0, "a corner"),
                ((5.0, 7.0), 3.0, "below"),
                ((5.0, -3.0), 3.0, "above"),
                ((-2.0, 2.0), 2.0, "left"),
                ((12.0, 2.0), 2.0, "right"),
                ((13.0, 8.0), 5.0, "past a corner"),
            ],
        );
        // The same rectangle, given from its bottom right corner.
        let flipped = Shape::Rect(Rect {
            x: 10.0,
            y: 4.0,
            width: -10.0,
            height: -4.0,
        });
        check_distances(
            flipped,
            &[
                ((5.0, 2.0), 0.0, "negative size, inside"),
                ((13.0, 8.0), 5.0, "negative size, past a corner"),
                ((-3.0, 2.0), 3.0, "negative size, left"),
                ((5.0, -3.0), 3.0, "negative size, above"),
            ],
        );
    }

    #[test]
    fn a_shape_is_hit_up_to_the_tolerance() {
        let shapes = [HitShape {
            target: DRAWING,
            shape: Shape::Segment([at(0.0, 0.0), at(10.0, 0.0)]),
        }];
        // (point, tolerance, hit, case)
        let cases = [
            (at(5.0, 3.0), 3.0, true, "exactly at the tolerance"),
            (at(5.0, 3.0), 2.999, false, "just past the tolerance"),
            (at(5.0, 2.0), 3.0, true, "inside the tolerance"),
            (at(5.0, 0.0), 0.0, true, "on the shape with no tolerance"),
            (at(5.0, 0.5), 0.0, false, "off the shape with no tolerance"),
            (at(5.0, 0.0), -1.0, false, "a negative tolerance"),
            (at(5.0, 0.0), f64::NAN, false, "a NaN tolerance"),
            (at(f32::NAN, 0.0), 3.0, false, "a NaN point"),
        ];
        for (point, tolerance, hit, case) in cases {
            assert_eq!(hit_test(&shapes, point, tolerance).is_some(), hit, "{case}");
        }
        assert_eq!(hit_test(&[], at(0.0, 0.0), 10.0), None, "no shapes");
    }

    #[test]
    fn nan_points_and_shapes_are_never_hit() {
        let nan = f32::NAN;
        let disc = |x, y, radius| Shape::Disc {
            center: at(x, y),
            radius,
        };
        let rect = |x, y, width, height| {
            Shape::Rect(Rect {
                x,
                y,
                width,
                height,
            })
        };
        let segment = |start_x, start_y, end_x, end_y| {
            Shape::Segment([at(start_x, start_y), at(end_x, end_y)])
        };
        let near = [
            disc(0.0, 0.0, 2.0),
            rect(-1.0, -1.0, 2.0, 2.0),
            segment(0.0, 0.0, 1.0, 0.0),
        ];
        // Each shape would hold (0, 0) or come within a pixel of it, but for its NaN.
        let with_nan = [
            disc(nan, 0.0, 2.0),
            disc(0.0, nan, 2.0),
            disc(0.0, 0.0, nan),
            rect(nan, -1.0, 2.0, 2.0),
            rect(-1.0, nan, 2.0, 2.0),
            rect(-1.0, -1.0, nan, 2.0),
            rect(-1.0, -1.0, 2.0, nan),
            segment(nan, 0.0, 1.0, 0.0),
            segment(0.0, nan, 1.0, 0.0),
            segment(0.0, 0.0, nan, 0.0),
            segment(0.0, 0.0, 1.0, nan),
        ];
        let cases = near
            .iter()
            .flat_map(|&shape| [(shape, at(nan, 0.0)), (shape, at(0.0, nan))])
            .chain(with_nan.iter().map(|&shape| (shape, at(0.0, 0.0))));
        for (shape, point) in cases {
            let shapes = [HitShape {
                target: DRAWING,
                shape,
            }];
            assert_eq!(
                hit_test(&shapes, point, 3.0),
                None,
                "{shape:?} at {point:?}"
            );
        }
    }

    /// The target `hit_test` picks among `shapes` at (0, 0) with a tolerance of 10 pixels.
    fn winner(shapes: &[(Target, f32)]) -> Option<Hit> {
        let shapes: alloc::vec::Vec<HitShape> = shapes
            .iter()
            .map(|&(target, y)| HitShape {
                target,
                shape: Shape::Disc {
                    center: at(0.0, y),
                    radius: 0.0,
                },
            })
            .collect();
        hit_test(&shapes, at(0.0, 0.0), 10.0)
    }

    #[test]
    fn controls_then_handles_then_drawings_then_series_win() {
        // (shapes as target and distance, winner, distance, case)
        let cases = [
            (
                &[(handle(0), 6.0), (DRAWING, 1.0), (row(3), 0.0)][..],
                handle(0),
                6.0,
                "a handle over a nearer drawing and row",
            ),
            (
                &[(row(3), 0.0), (DRAWING, 4.0), (handle(1), 6.0)][..],
                handle(1),
                6.0,
                "the same, in another order",
            ),
            (
                &[(DRAWING, 5.0), (row(3), 1.0)][..],
                DRAWING,
                5.0,
                "a drawing over a nearer row",
            ),
            (
                &[(row(3), 1.0), (DRAWING, 5.0)][..],
                DRAWING,
                5.0,
                "a drawing over an earlier, nearer row",
            ),
            (
                &[(handle(0), 11.0), (row(3), 2.0)][..],
                row(3),
                2.0,
                "a handle out of reach doesn't count",
            ),
            (
                &[(CONTROL, 7.0), (handle(0), 1.0), (DRAWING, 0.0)][..],
                CONTROL,
                7.0,
                "a control over a nearer handle and drawing",
            ),
            (
                &[(handle(0), 0.0), (CONTROL, 7.0)][..],
                CONTROL,
                7.0,
                "a control over an earlier, nearer handle",
            ),
        ];
        for (shapes, target, distance, case) in cases {
            assert_eq!(winner(shapes), Some(Hit { target, distance }), "{case}");
        }
    }

    #[test]
    fn of_one_kind_the_nearest_wins_and_ties_go_to_the_later() {
        let cases = [
            (&[(row(1), 2.0), (row(2), 1.0)][..], row(2), "nearer later"),
            (
                &[(row(1), 1.0), (row(2), 2.0)][..],
                row(1),
                "nearer earlier",
            ),
            (&[(row(1), 2.0), (row(2), 2.0)][..], row(2), "a tie"),
            (
                &[(handle(0), 3.0), (handle(1), 3.0), (handle(2), 4.0)][..],
                handle(1),
                "a tie between handles, then a farther one",
            ),
        ];
        for (shapes, target, case) in cases {
            assert_eq!(winner(shapes).map(|hit| hit.target), Some(target), "{case}");
        }
    }
}
