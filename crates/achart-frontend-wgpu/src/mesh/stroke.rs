//! The triangles of a solid line through points, joined at its corners.
//!
//! Each piece of the line is one quad, half a pixel wider than the line on every side, and the
//! shader fades its edges from how far across the line a pixel lies ([`Corner::across`]). Where
//! two pieces turn gently, their quads share the corners of a miter join, so they meet without
//! overlapping. Where a piece is too short for that, as in a dense price line, both quads run up
//! to the turn, overlap on its inside and leave a gap on its outside, which a wedge fills.

use super::{Corner, FADE};

/// A point or a vector, in `f64` device pixels.
pub(super) type Vector = (f64, f64);

/// How sharply a line may turn and still get a pointed corner: up to 10 times as long as the
/// line is wide, as Canvas2D's default `miterLimit`. This is `1 + cos` of the turn at that limit.
const SHARPEST_MITER: f64 = 0.02;

/// How far the wedge that fills the outside of a turn reaches back over the pieces, in device
/// pixels. GPUs round corners to 1/256 of a pixel, which could open a gap between shapes that
/// only touch.
const WEDGE_OVERLAP: f64 = 1.0 / 64.0;

/// The shortest piece drawn, in device pixels. A shorter one has too little room to fade the end
/// of a line in, so the next piece starts where it would have.
const SHORTEST_PIECE: f64 = 1.0 / 16.0;

/// What a line does at its first and last point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ends {
    /// Both ends are cut square and fade over a pixel.
    Faded,
    /// As `Faded`, except that the end of a horizontal or vertical piece is sharp, as the dashes
    /// of a level line are.
    Dash,
    /// The last point is the first one again, and the line joins up there.
    Joined,
}

/// The straight part of a line between two of its points.
#[derive(Clone, Copy)]
struct Piece {
    from: Vector,
    to: Vector,
    /// The unit vector from `from` to `to`.
    direction: Vector,
    /// `direction` turned a quarter, towards the side where [`Corner::across`] is positive.
    normal: Vector,
    length: f64,
}

impl Piece {
    /// The piece from `from` to `to`, or `None` if it is shorter than [`SHORTEST_PIECE`] or its
    /// length isn't finite.
    fn new(from: Vector, to: Vector) -> Option<Self> {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = (dx * dx + dy * dy).sqrt();
        let direction = (dx / length, dy / length);
        (length >= SHORTEST_PIECE && length.is_finite()).then_some(Self {
            from,
            to,
            direction,
            normal: (-direction.1, direction.0),
            length,
        })
    }

    /// Whether the piece is horizontal or vertical.
    #[expect(
        clippy::float_cmp,
        reason = "snapping puts both ends of a level piece on the same coordinate"
    )]
    fn is_level(&self) -> bool {
        self.from.0 == self.to.0 || self.from.1 == self.to.1
    }
}

/// How one end of a piece looks.
#[derive(Clone, Copy)]
enum End {
    /// The line ends here, cut square, and fades over a pixel.
    Faded,
    /// The line ends here, cut square and sharp.
    Sharp,
    /// The quads of both pieces have their corners here, this far from the point either way.
    Miter(Vector),
    /// The quads of both pieces end square at the point.
    Overlap,
}

/// A cut across the line, where a quad starts or ends.
#[derive(Clone, Copy)]
struct Cut {
    /// On the middle of the line.
    point: Vector,
    /// From `point` to one corner. The other corner lies as far the opposite way.
    to_corner: Vector,
    opacity: f64,
}

/// Adds the triangles of a line `width` device pixels wide through `points` to `corners`, three
/// corners each.
pub(super) fn stroke(points: &[Vector], width: f64, ends: Ends, corners: &mut Vec<Corner>) {
    let [first_point, others @ ..] = points else {
        return;
    };
    let mut from = *first_point;
    let mut pieces = others.iter().filter_map(|&to| {
        let piece = Piece::new(from, to)?;
        from = to;
        Some(piece)
    });
    let Some(first) = pieces.next() else {
        return;
    };
    corners.reserve(points.len().saturating_add(1).saturating_mul(6));
    let mut stroke = Stroke {
        corners,
        reach: width / 2.0 + FADE,
    };
    let last = match ends {
        Ends::Faded | Ends::Dash => None,
        Ends::Joined => last_piece(points),
    };
    let start_of_line = last.map_or_else(
        || end_of_line(&first, ends),
        |last| stroke.turn(&last, &first),
    );
    let (mut piece, mut start) = (first, start_of_line);
    for next in pieces {
        let end = stroke.turn(&piece, &next);
        stroke.push_piece(&piece, [start, end]);
        stroke.push_turn(&piece, &next, end);
        (piece, start) = (next, end);
    }
    if last.is_some() {
        stroke.push_piece(&piece, [start, start_of_line]);
        stroke.push_turn(&piece, &first, start_of_line);
    } else {
        stroke.push_piece(&piece, [start, end_of_line(&piece, ends)]);
    }
}

/// The piece that ends at the last of `points`.
fn last_piece(points: &[Vector]) -> Option<Piece> {
    let (&to, before) = points.split_last()?;
    before.iter().rev().find_map(|&from| Piece::new(from, to))
}

/// How a line with `ends` ends at the free end of `piece`.
fn end_of_line(piece: &Piece, ends: Ends) -> End {
    if ends == Ends::Dash && piece.is_level() {
        End::Sharp
    } else {
        End::Faded
    }
}

/// A line whose triangles are being built.
struct Stroke<'c> {
    corners: &'c mut Vec<Corner>,
    /// Half the width of the quads, in device pixels: half the line's, and [`FADE`].
    reach: f64,
}

/// From a turn to the point where the lines `reach` to the side of both pieces cross.
fn miter(piece: &Piece, next: &Piece, reach: f64) -> Vector {
    let scale = reach / (1.0 + dot(piece.direction, next.direction));
    let (a, b) = (piece.normal, next.normal);
    ((a.0 + b.0) * scale, (a.1 + b.1) * scale)
}

impl Stroke<'_> {
    /// How `piece` meets `next`.
    fn turn(&self, piece: &Piece, next: &Piece) -> End {
        let cos = dot(piece.direction, next.direction);
        let sin = cross(piece.direction, next.direction).abs();
        // How far along the pieces the inner corner of a miter join lies from the turn. Each end
        // of a piece may take up half of it.
        let inner = self.reach * sin / (1.0 + cos);
        let is_gentle = 1.0 + cos >= SHARPEST_MITER;
        if is_gentle && inner <= piece.length.min(next.length) / 2.0 {
            End::Miter(miter(piece, next, self.reach))
        } else {
            End::Overlap
        }
    }

    /// Adds the quad of `piece`, and a band over which each of its `ends` that is faded fades.
    fn push_piece(&mut self, piece: &Piece, ends: [End; 2]) {
        // The opacity rises from 0 half a pixel before the line to `cover` in its middle and
        // falls again. For a line shorter than a pixel that adds up to cover * (length + 1) / 2,
        // which has to equal its length.
        let cover = (2.0 * piece.length / (piece.length + 1.0)).min(1.0);
        let inset = piece.length.min(2.0 * FADE) / 2.0;
        let square = scaled(piece.normal, self.reach);
        let cut = |end, point, inwards: f64| match end {
            End::Faded => Cut {
                point: along(point, piece.direction, inwards * inset),
                to_corner: square,
                opacity: cover,
            },
            End::Miter(to_corner) => Cut {
                point,
                to_corner,
                opacity: 1.0,
            },
            End::Sharp | End::Overlap => Cut {
                point,
                to_corner: square,
                opacity: 1.0,
            },
        };
        let past = |point, outwards: f64| Cut {
            point: along(point, piece.direction, outwards * FADE),
            to_corner: square,
            opacity: 0.0,
        };
        let [start, end] = ends;
        let from = cut(start, piece.from, 1.0);
        let to = cut(end, piece.to, -1.0);
        self.push_quad(from, to);
        if matches!(start, End::Faded) {
            self.push_quad(past(piece.from, -1.0), from);
        }
        if matches!(end, End::Faded) {
            self.push_quad(to, past(piece.to, 1.0));
        }
    }

    /// Fills the outside of the turn from `piece` to `next`, if their quads leave it open.
    fn push_turn(&mut self, piece: &Piece, next: &Piece, end: End) {
        if !matches!(end, End::Overlap) {
            return;
        }
        let point = piece.to;
        if 1.0 + dot(piece.direction, next.direction) < SHARPEST_MITER {
            // The line doubles back, too sharply for a point, so it ends in a square cut. An edge
            // through `point` covers half of it, and fades out half a pixel on.
            let to_corner = scaled(piece.normal, self.reach);
            let edge = Cut {
                point,
                to_corner,
                opacity: 0.5,
            };
            let past = Cut {
                point: along(point, piece.direction, FADE),
                to_corner,
                opacity: 0.0,
            };
            self.push_quad(edge, past);
            return;
        }
        let outer = if cross(piece.direction, next.direction) > 0.0 {
            -1.0
        } else {
            1.0
        };
        let reach = self.reach;
        let to_tip = scaled(miter(piece, next, reach), outer);
        let corner = |at, across| Corner::new(at, across, 1.0);
        // `to_tip` is `reach` long measured across either piece, so this goes back by
        // `WEDGE_OVERLAP` measured the same way.
        let back = corner(
            along(point, to_tip, -WEDGE_OVERLAP / reach),
            -outer * WEDGE_OVERLAP,
        );
        let tip = corner(along(point, to_tip, 1.0), outer * reach);
        for side in [piece, next] {
            let square = corner(along(point, side.normal, outer * reach), outer * reach);
            self.corners.extend([back, square, tip]);
        }
    }

    /// Adds the quad between two cuts across the line.
    fn push_quad(&mut self, from: Cut, to: Cut) {
        let corner = |cut: Cut, side: f64| {
            let at = along(cut.point, cut.to_corner, side);
            Corner::new(at, side * self.reach, cut.opacity)
        };
        let [a, b, c, d] = [
            corner(from, 1.0),
            corner(to, 1.0),
            corner(to, -1.0),
            corner(from, -1.0),
        ];
        self.corners.extend([a, b, c, a, c, d]);
    }
}

fn dot(a: Vector, b: Vector) -> f64 {
    a.0 * b.0 + a.1 * b.1
}

/// Above 0 if `b` lies on the side of `a` that a piece's normal points to.
fn cross(a: Vector, b: Vector) -> f64 {
    a.0 * b.1 - a.1 * b.0
}

fn scaled(vector: Vector, by: f64) -> Vector {
    (vector.0 * by, vector.1 * by)
}

/// `point` moved by `direction` times `distance`.
fn along(point: Vector, direction: Vector, distance: f64) -> Vector {
    (
        point.0 + direction.0 * distance,
        point.1 + direction.1 * distance,
    )
}
