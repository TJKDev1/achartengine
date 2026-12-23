//! The triangles of a filled shape, faded along its outline.
//!
//! The triangles of one command make up one shape, such as a fan or the strip under a line. An
//! edge that two of them share lies inside the shape and stays as it is, so no seam shows there.
//! Along every other edge the triangles are drawn back by half a pixel, and a band one pixel wide
//! fades from there to half a pixel outside.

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
    let corners: Vec<Point> = shape.filter_map(wound).flatten().collect();
    let edges = Edges::new(&corners);
    let mut inner = corners.clone();
    let mut bands = vec![Band::UNPLACED; corners.len()];
    let mut overlaps = false;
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
struct Edges<'c> {
    corners: &'c [Point],
    /// For each edge, the edge of another triangle that runs between the same points the other
    /// way, or `None` for an edge on the outline.
    twins: Vec<Option<Index>>,
    /// How many slots of the table were looked at, which is what its speed depends on.
    #[cfg(test)]
    probes: core::cell::Cell<usize>,
}

impl<'c> Edges<'c> {
    /// Finds each edge's twin with a hash table, so the time grows with the number of edges, and a
    /// wide area has tens of thousands. Std's hash maps are ruled out: their order isn't
    /// deterministic.
    fn new(corners: &'c [Point]) -> Self {
        let mut edges = Self {
            corners,
            twins: vec![None; corners.len()],
            #[cfg(test)]
            probes: core::cell::Cell::new(0),
        };
        // At most half full, so a free slot is always near. A slot holds an edge's number plus 1
        // in 4 bytes, so that the table of a wide area stays in the processor's cache.
        let size = corners.len().saturating_mul(2).next_power_of_two();
        let mut table: Vec<Option<NonZeroU32>> = vec![None; size];
        for edge in 0..corners.len() {
            let Some((slot, found)) = edges.find(edge, &table) else {
                continue;
            };
            match found {
                Some(other) if edges.is_on_outline(other) => {
                    // The same edge again, of a triangle that lies over the other's, has no
                    // twin yet either.
                    if edges.start(other) != edges.start(edge) {
                        edges.pair(edge, other);
                    }
                }
                Some(_) | None => {
                    if let Some(entry) = table.get_mut(slot) {
                        *entry = u32::try_from(edge + 1).ok().and_then(NonZeroU32::new);
                    }
                }
            }
        }
        edges
    }

    /// The slot of `table` for `edge`: the one that holds an edge between the same points, with
    /// that edge, or else a free one. So edges between the same two points share one slot,
    /// however many there are.
    fn find(&self, edge: Index, table: &[Option<NonZeroU32>]) -> Option<(usize, Option<Index>)> {
        let [from, to] = self.ends(edge)?;
        let mut slot = first_slot(from, to, table.len());
        loop {
            #[cfg(test)]
            self.probes.set(self.probes.get() + 1);
            let Some(taken) = *table.get(slot)? else {
                return Some((slot, None));
            };
            let other = taken.get() as Index - 1;
            let ends = self.ends(other)?;
            if ends == [from, to] || ends == [to, from] {
                return Some((slot, Some(other)));
            }
            slot = (slot + 1) & (table.len() - 1);
        }
    }

    /// Whether no twin of `edge` is known.
    fn is_on_outline(&self, edge: Index) -> bool {
        self.twins.get(edge) == Some(&None)
    }

    fn start(&self, edge: Index) -> Option<&Point> {
        self.corners.get(edge)
    }

    fn pair(&mut self, edge: Index, other: Index) {
        for (edge, twin) in [(edge, other), (other, edge)] {
            if let Some(slot) = self.twins.get_mut(edge) {
                *slot = Some(twin);
            }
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
    /// side across from it, or `None` if it moves out of the triangle. A shape thinner than a
    /// pixel is drawn back to its middle this way, so it still shows.
    fn share_of_move(&self, corner: Index, by: Point) -> Option<f32> {
        let [point, after] = self.ends(corner)?;
        let before = *self.corners.get(previous(corner))?;
        let (left, right) = (to(point, after), to(point, before));
        let is_inside = cross(left, by) >= 0.0 && cross(by, right) >= 0.0;
        let to_side = cross(left, right) / cross(by, to(after, before));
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
    if index.is_multiple_of(3) {
        index + 2
    } else {
        index - 1
    }
}

/// Where to look for the edge between two points in a table of `size` slots, a power of two. It
/// is the same in both directions.
fn first_slot(from: Point, to: Point, size: usize) -> usize {
    // Each point is mixed on its own before the two are added. Points at even steps along a level
    // line would otherwise add up to the same few sums.
    let mixed = |point: Point| {
        // Adding 0 turns -0 into 0, which equals it.
        let [x, y] = [point.x, point.y].map(|value| u64::from((value + 0.0).to_bits()));
        let product = ((x << 32) | y).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (product ^ (product >> 32)).wrapping_mul(0xd6e8_feb8_6659_fd93)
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

    use super::{Edges, wound};

    /// How many slots the search looks at for each edge of `shape`, on average.
    fn probes_per_edge(shape: &[[(f32, f32); 3]]) -> f64 {
        let corners: Vec<Point> = shape
            .iter()
            .map(|corners| corners.map(|(x, y)| Point::new(x, y)))
            .filter_map(wound)
            .flatten()
            .collect();
        let probes = Edges::new(&corners).probes.get();
        f64::from(u32::try_from(probes).unwrap()) / f64::from(u32::try_from(corners.len()).unwrap())
    }

    /// The strip between `top` and y 900 over 8,000 points a quarter of a pixel apart.
    fn strip(top: impl Fn(u16) -> f32) -> Vec<[(f32, f32); 3]> {
        (0..7_999_u16)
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
            ("copies of a triangle", vec![corners; 16_000]),
            ("copies wound both ways", [corners, turned].repeat(8_000)),
        ];
        for (case, shape) in cases {
            let probes = probes_per_edge(&shape);
            assert!(probes < 2.0, "{case}: {probes} slots for each edge");
        }
    }
}
