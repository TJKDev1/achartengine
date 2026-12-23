//! The triangles of a filled shape, faded along its outline.
//!
//! The triangles of one command make up one shape, such as a fan or the strip under a line. An
//! edge that two of them share lies inside the shape and stays as it is, so no seam shows there.
//! Along every other edge the triangles are drawn back by half a pixel, and a band one pixel wide
//! fades from there to half a pixel outside.
//!
//! A triangle with no area covers nothing, but may join the ones beside it. Where two points of an
//! area share an x, such a triangle lies along the upright line below them, and the triangles to
//! its left and right share an edge with it and not with each other.

use core::num::NonZeroU32;

use achart_draw::Point;

use super::{Corner, FADE, to_f32};

/// The furthest from a shape's corner that the fading bands of its two sides meet, in device
/// pixels. Past it the corner is so sharp that they would meet in a long tail, so each band ends
/// beside the corner and a triangle joins them.
const MAX_TAIL: f32 = 1.0;

/// A shape's edges and corners are numbered alike: edge `n` starts at corner `n`, which is corner
/// `n % 3` of triangle `n / 3`.
type Index = usize;

/// A shape's triangles.
pub(super) struct Fill {
    /// Three corners a triangle.
    pub(super) corners: Vec<Corner>,
    /// Whether the shape, or a notch in it, is somewhere thinner than its fading bands, so that
    /// they overlap.
    pub(super) overlaps: bool,
}

/// The triangles that fill `shape`, whose corners are finite, in device pixels. A triangle with
/// no area draws nothing.
pub(super) fn fill(shape: impl Iterator<Item = [Point; 3]>) -> Fill {
    let edges = Edges::new(shape);
    let corners = &edges.corners;
    let mut inner = corners.clone();
    let mut bands = vec![Band::UNPLACED; corners.len()];
    // Fading moves the corners of a flat triangle apart, and it then lies over its neighbours.
    let mut overlaps = edges.joins_with_flat;
    for edge in edges.outline() {
        overlaps |= edges.fade_corner(edge, &mut inner, &mut bands) == Fit::Overlaps;
    }
    let mut filled = Vec::with_capacity(corners.len().saturating_mul(3));
    filled.extend(inner.iter().map(|&at| Corner::inside(at)));
    for edge in edges.outline() {
        let (Some(&from), Some(&end)) = (inner.get(edge), inner.get(next(edge))) else {
            continue;
        };
        let Some(band) = bands.get(edge) else {
            continue;
        };
        let (from, end) = (Corner::inside(from), Corner::inside(end));
        let [joined, start, stop] = [band.joined, band.start, band.stop].map(Corner::outside);
        filled.extend([from, end, stop, from, stop, start]);
        if joined != start {
            filled.extend([from, start, joined]);
        }
    }
    Fill {
        corners: filled,
        overlaps,
    }
}

/// The outer side of the band along one edge of the outline.
#[derive(Clone, Copy)]
struct Band {
    /// Where the band of the edge before this one stops: at `start`, except beside a sharp
    /// corner.
    joined: Point,
    start: Point,
    stop: Point,
}

/// Whether the bands on both sides of a shape have room.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    Apart,
    Overlaps,
}

impl Band {
    /// The band of an edge whose corners aren't placed yet.
    const UNPLACED: Self = Self {
        joined: Point::new(0.0, 0.0),
        start: Point::new(0.0, 0.0),
        stop: Point::new(0.0, 0.0),
    };
}

/// `triangle` with its corners in clockwise order on the screen, or `None` if it has no area.
fn wound([a, b, c]: [Point; 3]) -> Option<[Point; 3]> {
    let area = cross(to(a, b), to(a, c));
    if area > 0.0 {
        Some([a, b, c])
    } else if area < 0.0 {
        Some([a, c, b])
    } else {
        None
    }
}

/// The edges of a shape's triangles, and which of them meet.
struct Edges {
    /// The corners of each triangle, clockwise on the screen, three each. The triangles with no
    /// area come last.
    corners: Vec<Point>,
    /// For each edge, the edge of another triangle that runs between the same points the other
    /// way, or `None` for an edge on the outline.
    twins: Vec<Option<Index>>,
    /// A hash table of the edges by the points they run between. A slot holds an edge's number
    /// plus 1 in 4 bytes, so that the table of a wide area stays in the processor's cache.
    table: Vec<Option<NonZeroU32>>,
    /// Whether a triangle with no area joins others.
    joins_with_flat: bool,
    /// How many slots of the table were looked at, which is what its speed depends on.
    #[cfg(test)]
    probes: core::cell::Cell<usize>,
}

impl Edges {
    /// Finds each edge's twin with a hash table, so the time grows with the number of edges, and a
    /// wide area has tens of thousands. Std's hash maps are ruled out: their order isn't
    /// deterministic.
    fn new(shape: impl Iterator<Item = [Point; 3]>) -> Self {
        let (mut corners, mut flat) = (Vec::new(), Vec::new());
        for triangle in shape {
            match wound(triangle) {
                Some(triangle) => corners.extend(triangle),
                None => flat.push(triangle),
            }
        }
        let edge_count = corners.len() + 3 * flat.len();
        let mut edges = Self {
            twins: vec![None; corners.len()],
            // At most half full, so a free slot is always near.
            table: vec![None; edge_count.saturating_mul(2).next_power_of_two()],
            corners,
            joins_with_flat: false,
            #[cfg(test)]
            probes: core::cell::Cell::new(0),
        };
        for edge in 0..edges.corners.len() {
            edges.enter(edge);
        }
        edges.join_with_flat(flat);
        edges
    }

    /// Pairs `edge` with its twin if the table holds one that is still alone, and else puts it in
    /// the table to wait for one.
    fn enter(&mut self, edge: Index) {
        let Some(ends) = self.ends(edge) else {
            return;
        };
        let Some((slot, found)) = self.find(ends) else {
            return;
        };
        match found {
            Some(other) if self.is_on_outline(other) => {
                // The same edge again, of a triangle that lies over the other's, has no twin
                // yet either.
                if self.ends(other) != Some(ends) {
                    self.set_twin(edge, Some(other));
                    self.set_twin(other, Some(edge));
                }
            }
            Some(_) | None => {
                if let Some(entry) = self.table.get_mut(slot) {
                    *entry = u32::try_from(edge + 1).ok().and_then(NonZeroU32::new);
                }
            }
        }
    }

    /// Adds the triangles with no area that join others, so that an edge is no outline where one
    /// lies between two triangles. Several in a row join up if they are listed in order.
    fn join_with_flat(&mut self, flat: Vec<[Point; 3]>) {
        let first = self.corners.len();
        for triangle in flat {
            self.add_flat(triangle);
        }
        // One that meets a single triangle joins nothing. The last added hang on the ones before
        // them, so they go first.
        for corner in (first..self.corners.len()).step_by(3).rev() {
            let edges = corner..corner + 3;
            let met = edges.clone().filter(|&edge| !self.is_on_outline(edge));
            if met.count() > 1 {
                self.joins_with_flat = true;
                continue;
            }
            for edge in edges {
                if let Some(Some(twin)) = self.twins.get(edge).copied() {
                    self.set_twin(twin, None);
                }
                // Its own twin, so it isn't on the outline.
                self.set_twin(edge, Some(edge));
            }
        }
    }

    /// Adds `triangle`, which has no area, wound the way that fits its neighbours, or leaves it
    /// out if it meets none or two of its corners are the same.
    fn add_flat(&mut self, [a, b, c]: [Point; 3]) {
        let [met, met_turned] = [[a, b, c], [a, c, b]].map(|[a, b, c]| {
            let sides = [[a, b], [b, c], [c, a]];
            sides.into_iter().filter(|&side| self.meets(side)).count()
        });
        // An edge with no length has no direction to fade in.
        let has_length = a != b && b != c && c != a;
        if !has_length || met + met_turned == 0 {
            return;
        }
        let first = self.corners.len();
        let wound = if met >= met_turned {
            [a, b, c]
        } else {
            [a, c, b]
        };
        self.corners.extend(wound);
        self.twins.extend([None; 3]);
        for edge in first..self.corners.len() {
            self.enter(edge);
        }
    }

    /// Whether an edge that is still alone runs from the end of `side` to its start.
    fn meets(&self, [from, to]: [Point; 2]) -> bool {
        let Some((_, Some(other))) = self.find([from, to]) else {
            return false;
        };
        self.is_on_outline(other) && self.ends(other) == Some([to, from])
    }

    /// The slot of the table for an edge between two points: the one that holds an edge between
    /// them, either way, with that edge, or else a free one. So edges between the same two points
    /// share one slot, however many there are.
    fn find(&self, [from, to]: [Point; 2]) -> Option<(usize, Option<Index>)> {
        let size = self.table.len();
        let first = first_slot(from, to, size);
        for slot in (first..size).chain(0..first) {
            #[cfg(test)]
            self.probes.set(self.probes.get() + 1);
            let Some(taken) = *self.table.get(slot)? else {
                return Some((slot, None));
            };
            let other = taken.get() as Index - 1;
            let ends = self.ends(other)?;
            if ends == [from, to] || ends == [to, from] {
                return Some((slot, Some(other)));
            }
        }
        None
    }

    /// Whether no twin of `edge` is known.
    fn is_on_outline(&self, edge: Index) -> bool {
        self.twins.get(edge) == Some(&None)
    }

    fn set_twin(&mut self, edge: Index, twin: Option<Index>) {
        if let Some(place) = self.twins.get_mut(edge) {
            *place = twin;
        }
    }

    /// The edges on the shape's outline.
    fn outline(&self) -> impl Iterator<Item = Index> {
        let edges = self.twins.iter().enumerate();
        edges.filter_map(|(edge, twin)| twin.is_none().then_some(edge))
    }

    /// Where `edge` starts and ends.
    fn ends(&self, edge: Index) -> Option<[Point; 2]> {
        Some([*self.corners.get(edge)?, *self.corners.get(next(edge))?])
    }

    /// The corners that lie where the outline's `edge` starts and turn with it: one of each
    /// triangle from `edge`'s to the one whose edge comes in from the outline.
    fn around(&self, edge: Index) -> impl Iterator<Item = Index> {
        core::iter::successors(Some(edge), |&corner| {
            self.twins.get(previous(corner)).copied().flatten()
        })
        .take(self.corners.len())
    }

    /// Places the corner where the outline's `edge` starts: moved into the shape in `inner`, for
    /// every triangle that has it, so they still meet, and out of it in the `bands` of both edges.
    fn fade_corner(&self, edge: Index, inner: &mut [Point], bands: &mut [Band]) -> Fit {
        let Some(last) = self.around(edge).last() else {
            return Fit::Apart;
        };
        let incoming = previous(last);
        let (Some(before), Some(after)) = (self.side(incoming), self.side(edge)) else {
            return Fit::Apart;
        };
        let point = after.from;
        let outwards = miter(before, after);
        let inwards = scaled(outwards, -1.0);
        let share = self
            .around(edge)
            .filter_map(|corner| self.share_of_move(corner, inwards))
            .fold(1.0, f32::min);
        for corner in self.around(edge) {
            if let Some(place) = inner.get_mut(corner) {
                *place = moved(point, scaled(inwards, share));
            }
        }
        let (stop, start, fit) = outer_ends(before, after, outwards);
        if let Some(band) = bands.get_mut(incoming) {
            band.stop = moved(point, stop);
        }
        if let Some(band) = bands.get_mut(edge) {
            band.joined = moved(point, stop);
            band.start = moved(point, start);
        }
        if share < 1.0 { Fit::Overlaps } else { fit }
    }

    /// The side of the shape along the outline's `edge`.
    fn side(&self, edge: Index) -> Option<Side> {
        let [from, end] = self.ends(edge)?;
        let along = to(from, end);
        let length = length_of(along);
        let direction = scaled(along, 1.0 / length);
        Some(Side {
            from,
            length,
            direction,
            out: scaled(Point::new(direction.y, -direction.x), to_f32(FADE)),
        })
    }

    /// How much of the move `by` triangle corner `corner` can make without passing halfway to the
    /// side across from it, or `None` if it moves out of the triangle or that has no area. A shape
    /// thinner than a pixel is drawn back to its middle this way, so it still shows.
    fn share_of_move(&self, corner: Index, by: Point) -> Option<f32> {
        let [point, after] = self.ends(corner)?;
        let before = *self.corners.get(previous(corner))?;
        let (left, right) = (to(point, after), to(point, before));
        let area = cross(left, right);
        let is_inside = area > 0.0 && cross(left, by) >= 0.0 && cross(by, right) >= 0.0;
        let to_side = area / cross(by, to(after, before));
        is_inside.then_some(to_side / 2.0)
    }
}

/// A straight side of a shape, from one corner of its outline to the next.
#[derive(Clone, Copy)]
struct Side {
    from: Point,
    length: f32,
    /// The unit vector from `from` to the side's end. The shape lies to the right of it.
    direction: Point,
    /// Half a pixel straight out of the shape.
    out: Point,
}

/// From the corner between two sides to the point half a pixel outside both.
fn miter(before: Side, after: Side) -> Point {
    // The limit only matters to a point with no width, whose sides run back over each other.
    let scale = 1.0 / (1.0 + dot(before.direction, after.direction)).max(1e-4);
    scaled(moved(before.out, after.out), scale)
}

/// From the corner between two sides to where the band along the first stops, and to where the one
/// along the second starts, and whether they have room there. `miter` is where they would meet.
fn outer_ends(before: Side, after: Side, miter: Point) -> (Point, Point, Fit) {
    let distance = length_of(miter);
    let points_inwards = cross(before.direction, after.direction) < 0.0;
    if points_inwards {
        // The bands meet in the notch between the two sides, at most half the shorter side up.
        let longest = before.length.min(after.length) / 2.0;
        if distance > longest {
            let end = scaled(miter, longest / distance);
            return (end, end, Fit::Overlaps);
        }
    } else if distance > MAX_TAIL {
        return (before.out, after.out, Fit::Apart);
    }
    (miter, miter, Fit::Apart)
}

/// The next edge or corner of the same triangle.
const fn next(index: Index) -> Index {
    if index % 3 == 2 { index - 2 } else { index + 1 }
}

/// The edge or corner before `index` in the same triangle.
const fn previous(index: Index) -> Index {
    next(next(index))
}

/// Where to look for the edge between two points in a table of `size` slots, a power of two. It
/// is the same in both directions.
fn first_slot(from: Point, to: Point, size: usize) -> usize {
    // Each point is mixed on its own before the two are added. Points at even steps along a level
    // line would otherwise add up to the same few sums.
    let mixed = |point: Point| {
        // Adding 0 turns -0 into 0, which equals it.
        let [x, y] = [point.x, point.y].map(|value| u64::from((value + 0.0).to_bits()));
        let product = x
            .rotate_left(32)
            .wrapping_add(y)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15);
        product
            .wrapping_add(product >> 32)
            .wrapping_mul(0xd6e8_feb8_6659_fd93)
    };
    // The high bits, since a product's low bits don't depend on all of what was multiplied.
    let high = mixed(from).wrapping_add(mixed(to)) >> 32;
    high as usize & (size - 1)
}

fn to(from: Point, to: Point) -> Point {
    Point::new(to.x - from.x, to.y - from.y)
}

fn moved(point: Point, by: Point) -> Point {
    Point::new(point.x + by.x, point.y + by.y)
}

fn scaled(vector: Point, by: f32) -> Point {
    Point::new(vector.x * by, vector.y * by)
}

fn length_of(vector: Point) -> f32 {
    dot(vector, vector).sqrt()
}

fn dot(a: Point, b: Point) -> f32 {
    a.x * b.x + a.y * b.y
}

/// Above 0 if `b` lies clockwise of `a` on the screen.
fn cross(a: Point, b: Point) -> f32 {
    a.x * b.y - a.y * b.x
}

#[cfg(test)]
mod tests {
    use achart_draw::Point;

    use super::{Edges, Fit, Side, fill, outer_ends};

    /// How many slots the search looks at for each edge of `shape`, on average.
    fn probes_per_edge(shape: &[[(f32, f32); 3]]) -> f64 {
        let placed = shape
            .iter()
            .map(|corners| corners.map(|(x, y)| Point::new(x, y)));
        let probes = Edges::new(placed).probes.get();
        f64::from(u32::try_from(probes).unwrap())
            / f64::from(u32::try_from(3 * shape.len()).unwrap())
    }

    /// The strip between `top` and y 900 over 1,000 points a quarter of a pixel apart.
    fn strip(top: impl Fn(u16) -> f32) -> Vec<[(f32, f32); 3]> {
        (0..999_u16)
            .flat_map(|i| {
                let (from, to) = (f32::from(i) / 4.0, f32::from(i + 1) / 4.0);
                let (a, b) = ((from, top(i)), (to, top(i + 1)));
                [[a, b, (to, 900.0)], [a, (to, 900.0), (from, 900.0)]]
            })
            .collect()
    }

    #[test]
    fn the_search_looks_at_few_slots_whatever_the_shape() {
        let corners = [(10.0, 10.0), (50.0, 12.0), (30.0, 50.0)];
        let turned = [corners[0], corners[2], corners[1]];
        let cases = [
            ("a level area", strip(|_| 300.0)),
            (
                "an area at two levels",
                strip(|i| if i % 2 == 0 { 300.0 } else { 301.0 }),
            ),
            (
                "an uneven area",
                strip(|i| 300.0 + f32::from(i % 17 * 37 % 17)),
            ),
            ("copies of a triangle", vec![corners; 1_000]),
            ("copies wound both ways", [corners, turned].repeat(500)),
        ];
        for (case, shape) in cases {
            let probes = probes_per_edge(&shape);
            assert!(probes < 2.0, "{case}: {probes} slots for each edge");
        }
    }

    #[test]
    fn twins_belong_to_each_other() {
        let [a, b, c, d] = [(0.0, 10.0), (0.0, 50.0), (40.0, 30.0), (-40.0, 30.0)];
        // The upright side at x 0, which the first triangle has at -0.
        let right = [(-0.0, 10.0), c, (-0.0, 50.0)];
        let left = [a, b, d];
        for (case, shape, paired) in [
            ("two triangles", vec![right, left], 2),
            ("one of them again", vec![right, left, left], 2),
            ("and once more", vec![right, left, left, right], 4),
        ] {
            let placed = shape
                .iter()
                .map(|corners| corners.map(|(x, y)| Point::new(x, y)));
            let edges = Edges::new(placed);
            let twins = edges.twins.iter().enumerate();
            let pairs: Vec<_> = twins
                .filter_map(|(edge, twin)| Some((edge, (*twin)?)))
                .collect();
            assert_eq!(pairs.len(), paired, "{case}: {pairs:?}");
            for (edge, twin) in pairs {
                assert_eq!(edges.twins[twin], Some(edge), "{case}: {edge} and {twin}");
            }
        }
    }

    fn assert_at(point: Point, (x, y): (f32, f32), case: &str) {
        let is_there = (point.x - x).abs() < 1e-4 && (point.y - y).abs() < 1e-4;
        assert!(is_there, "{case}: {point:?}, not at {x}, {y}");
    }

    #[test]
    fn a_thin_shape_is_drawn_back_to_its_middle() {
        // 0.4 pixels high under its flat top corner, which moves straight down.
        let thin = [[
            Point::new(0.0, 0.4),
            Point::new(20.0, 0.0),
            Point::new(40.0, 0.4),
        ]];
        let thin = fill(thin.into_iter());
        assert_at(thin.corners[1].at, (20.0, 0.2), "halfway down");
        assert!(thin.overlaps, "its bands lie over each other");

        let thick = [[
            Point::new(0.0, 40.0),
            Point::new(40.0, 0.0),
            Point::new(80.0, 40.0),
        ]];
        let thick = fill(thick.into_iter());
        // Half a pixel inside both sides, which are square to each other.
        assert_at(
            thick.corners[1].at,
            (40.0, core::f32::consts::FRAC_1_SQRT_2),
            "under the tip",
        );
        assert!(!thick.overlaps, "there is room");
    }

    /// A side `length` long that runs along `direction`.
    fn side(direction: (f32, f32), length: f32) -> Side {
        Side {
            from: Point::new(0.0, 0.0),
            length,
            direction: Point::new(direction.0, direction.1),
            out: Point::new(direction.1 / 2.0, -direction.0 / 2.0),
        }
    }

    #[test]
    fn bands_meet_beside_a_corner_where_they_have_room() {
        let (right, up, down) = ((1.0, 0.0), (0.0, -1.0), (0.0, 1.0));
        let miter = Point::new(-3.0, -4.0);
        let cases = [
            // Turning up from running right leaves a notch, 5 pixels deep to `miter`.
            (
                "a wide notch",
                (right, up),
                10.0,
                (miter, miter),
                Fit::Apart,
            ),
            (
                "a notch between short sides",
                (right, up),
                4.0,
                (Point::new(-1.2, -1.6), Point::new(-1.2, -1.6)),
                Fit::Overlaps,
            ),
            (
                "a sharp corner",
                (right, down),
                4.0,
                (Point::new(0.0, -0.5), Point::new(0.5, 0.0)),
                Fit::Apart,
            ),
        ];
        for (case, (before, after), length, (stop, start), fit) in cases {
            let ends = outer_ends(side(before, length), side(after, 10.0), miter);
            assert_at(ends.0, (stop.x, stop.y), case);
            assert_at(ends.1, (start.x, start.y), case);
            assert!(ends.2 == fit, "{case}: room");
        }
        // Exactly as far out as the bands may still meet, and straight on between short sides.
        let near = Point::new(0.0, -1.0);
        for (case, after) in [("at the limit", down), ("straight on", right)] {
            let (stop, start, fit) = outer_ends(side(right, 1.0), side(after, 1.0), near);
            assert_at(stop, (0.0, -1.0), case);
            assert_at(start, (0.0, -1.0), case);
            assert!(fit == Fit::Apart, "{case}: room");
        }
    }
}
