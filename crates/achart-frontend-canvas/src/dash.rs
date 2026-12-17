//! The maths around dashed lines, so a dashed line on Canvas2D looks as it does in the wgpu
//! frontend (ADR 0061).
//!
//! The canvas lays the dashes out itself from the pattern `set_line_dash` gives it. The mapping
//! adds what the wgpu frontend does around its dashes: a pattern whose repeat is shorter than
//! [`MIN_PERIOD`] draws solid, and only the part of a line near the clip is drawn, so a line that
//! starts a hundred million pixels off the surface doesn't have the browser lay out a hundred
//! million dashes. The part drawn starts at a whole repeat of the pattern, so its dashes lie where
//! they would on the whole line. The maths is in `f64`, as in the wgpu frontend: an `f32` is 8
//! pixels apart at 100,000,000 pixels, too coarse to place dashes that far along a line.

use alloc::vec::Vec;

use achart_draw::DashPattern;

/// The shortest repeat of a dash pattern drawn dashed, in pixels, as in the wgpu frontend. Finer
/// dashes blur into a solid line anyway.
const MIN_PERIOD: f64 = 2.0;

/// The most repeats of a dash pattern one line draws from where it comes near the clip, as in
/// the wgpu frontend.
const MAX_REPEATS: f64 = 65_536.0;

/// A dash pattern in pixels for a line of a given width.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Dashes {
    /// The lengths drawn and skipped in turn: the pattern's lengths times the line's width.
    pub(crate) lengths: Vec<f64>,
    /// The pixels one repeat covers, the sum of `lengths`.
    pub(crate) period: f64,
    /// The pattern's round dots, if it has drawn lengths of 0.
    pub(crate) dots: Option<Dots>,
}

/// The pattern that strokes a dash pattern's dots, its drawn lengths of 0, on their own. Dots
/// need round caps and dashes butt ones, so the two are stroked apart.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Dots {
    /// The lengths drawn and skipped in turn, starting with the first dot.
    pub(crate) lengths: Vec<f64>,
    /// How far into the other pattern the first dot lies, in pixels.
    pub(crate) start: f64,
}

impl Dashes {
    /// The dashes of `pattern` on a line `width` pixels wide, or `None` if the line is solid or
    /// its repeat is shorter than [`MIN_PERIOD`].
    pub(crate) fn new(pattern: DashPattern, width: f64) -> Option<Self> {
        let raw = pattern.lengths();
        let mut lengths = Vec::with_capacity(raw.len());
        let mut period = 0.0;
        for &length in raw {
            let scaled = f64::from(length) * width;
            period += scaled;
            lengths.push(scaled);
        }
        // Written as `!(a >= b)` so a period that isn't a number counts as too fine.
        if !(period >= MIN_PERIOD && period.is_finite()) {
            return None;
        }
        let dots = Dots::of(&lengths, period);
        Some(Self {
            lengths,
            period,
            dots,
        })
    }

    /// The part of a run to draw so that it covers `near`, a part from [`visible`], when the run
    /// starts `phase` pixels into the pattern. In pixels from the run's start.
    ///
    /// The part begins where the repeat that `near` starts in begins, and ends at `near`'s end
    /// or [`MAX_REPEATS`] repeats on, whichever is first. Its beginning lies before the run's
    /// start only if `near` doesn't start at the run's start, which happens only where the run
    /// starts outside the clip, so the part before it is outside too.
    pub(crate) fn cut(&self, phase: f64, (start, end): (f64, f64)) -> (f64, f64) {
        let first = start - wrap(start + phase, self.period);
        (first, end.min(first + MAX_REPEATS * self.period))
    }
}

impl Dots {
    /// The dots of `lengths`, which cover `period` pixels, or `None` if no drawn length is 0.
    fn of(lengths: &[f64], period: f64) -> Option<Self> {
        let mut dots = Vec::new();
        let mut position = 0.0;
        for (index, &length) in lengths.iter().enumerate() {
            if index % 2 == 0 && length == 0.0 {
                dots.push(position);
            }
            position += length;
        }
        let (&start, rest) = dots.split_first()?;
        let mut lengths = Vec::new();
        let mut previous = start;
        // The last gap runs on to the first dot of the next repeat.
        for &dot in rest {
            lengths.extend([0.0, dot - previous]);
            previous = dot;
        }
        lengths.extend([0.0, start + period - previous]);
        Some(Self { lengths, start })
    }
}

/// A straight piece of a line, in the canvas's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Run {
    pub(crate) from: (f64, f64),
    pub(crate) to: (f64, f64),
    /// The unit vector from `from` toward `to`.
    direction: (f64, f64),
    pub(crate) length: f64,
}

impl Run {
    /// The run from `from` to `to`, or `None` if it has no length, or one too long to be a
    /// number, and so no direction to lay dashes along.
    pub(crate) fn new(from: (f64, f64), to: (f64, f64)) -> Option<Self> {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = libm::sqrt(dx * dx + dy * dy);
        let has_direction = length > 0.0 && length.is_finite();
        has_direction.then_some(Self {
            from,
            to,
            direction: (dx / length, dy / length),
            length,
        })
    }

    /// The point `distance` pixels along the run. At its length or past it, that is `to`
    /// exactly, so the next piece of a line carries on from the point it starts at.
    pub(crate) fn at(&self, distance: f64) -> (f64, f64) {
        if distance >= self.length {
            return self.to;
        }
        (
            self.from.0 + self.direction.0 * distance,
            self.from.1 + self.direction.1 * distance,
        )
    }
}

/// A rectangle on the surface given by its edges, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bounds {
    pub(crate) left: f64,
    pub(crate) top: f64,
    pub(crate) right: f64,
    pub(crate) bottom: f64,
}

impl Bounds {
    /// The part of the surface both cover. It has no area if they don't overlap.
    pub(crate) fn intersect(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
}

/// The part of `run`, which lands at `origin` plus its own pixels on the surface, that lies
/// inside `clip` or within `margin` pixels of it, in pixels from the run's start. `None` if none
/// of it does, or if the clip has no area.
pub(crate) fn visible(
    run: &Run,
    origin: (f64, f64),
    clip: Bounds,
    margin: f64,
) -> Option<(f64, f64)> {
    if !(clip.left < clip.right && clip.top < clip.bottom) {
        return None;
    }
    let (mut start, mut end) = (0.0_f64, run.length);
    let axes = [
        (
            run.from.0 + origin.0,
            run.direction.0,
            (clip.left, clip.right),
        ),
        (
            run.from.1 + origin.1,
            run.direction.1,
            (clip.top, clip.bottom),
        ),
    ];
    for (position, direction, (near, far)) in axes {
        // Where the run crosses each edge, in pixels from its start. A run along an axis
        // crosses neither, and the division gives infinities whose signs keep it whole or drop
        // it.
        let crossing = |edge: f64| (edge - position) / direction;
        let (low, high) = (crossing(near - margin), crossing(far + margin));
        start = start.max(low.min(high));
        end = end.min(low.max(high));
    }
    (start < end).then_some((start, end))
}

/// `value` wrapped into one repeat, from 0 up to `period`.
///
/// Requires a finite normal positive `period` (`>= f64::MIN_POSITIVE`; [`Dashes::new`] enforces
/// `period >= MIN_PERIOD`). Returns `NaN` if `value` isn't finite or `period` violates that
/// invariant.
pub(crate) fn wrap(value: f64, period: f64) -> f64 {
    let rem = rem_pos(value, period);
    if value.is_sign_negative() && rem > 0.0 {
        period - rem
    } else {
        rem
    }
}

/// Exact IEEE-754 remainder `|value| mod period` for finite `value` and normal positive finite
/// `period` (`>= f64::MIN_POSITIVE`), avoiding `compiler_builtins::fmod` +
/// `linear_mul_reduction` in the lite `.wasm` (#527).
fn rem_pos(value: f64, period: f64) -> f64 {
    let mag = value.abs();
    if !mag.is_finite() || !period.is_finite() || period < f64::MIN_POSITIVE {
        return f64::NAN;
    }
    if mag < period {
        return mag;
    }
    let (mut rem, exp_x) = unpack_normal(mag);
    let (den, exp_y) = unpack_normal(period);
    for _ in 0..(exp_x - exp_y) {
        if rem >= den {
            rem -= den;
        }
        rem <<= 1;
    }
    if rem >= den {
        rem -= den;
    }
    // `rem` is an integer in `0..den < 2^53`, so `rem as f64` is exact, and splitting
    // `2^exp_y = 2^half * 2^rest` keeps both scale factors normal across all `exp_y >= -1074`.
    let half = exp_y / 2;
    let rest = exp_y - half;
    let pow2 = |exp: i32| f64::from_bits(u64::try_from(exp + 1023).unwrap_or(0) << 52);
    #[expect(
        clippy::cast_precision_loss,
        reason = "rem < den < 2^53 converts to f64 without loss"
    )]
    let rem_f = rem as f64;
    (rem_f * pow2(half)) * pow2(rest)
}

/// Decomposes a finite normal positive `f64` into normalized `(significand, exp2)` with bit 52
/// set, such that `value == significand * 2^exp2`.
fn unpack_normal(value: f64) -> (u64, i32) {
    let bits = value.to_bits();
    let biased = i32::try_from((bits >> 52) & 0x7ff).unwrap_or(0);
    ((bits & ((1_u64 << 52) - 1)) + (1_u64 << 52), biased - 1075)
}

#[cfg(test)]
mod tests;
