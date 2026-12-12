//! The fingers on a chart, and the pan or pinch each touch event makes of them.

use achart_draw::Point;
use achart_draw::input::{TouchEvent, TouchPhase};
use alloc::vec::Vec;

/// The fingers on a chart, which [`touch`](Self::touch) turns into gestures.
#[derive(Clone, Debug, Default)]
pub(super) struct Fingers {
    // Invariant: at most two fingers, with different ids. A third finger is ignored until it
    // lifts, even if one of the first two lifts before it.
    /// Each finger down and where its latest event was, in the order they touched.
    down: Vec<(u64, Point)>,
}

/// What the latest touch did to the chart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Gesture {
    /// The only finger down moved from the first point to the second.
    Pan([Point; 2]),
    /// One of two fingers moved, so the pair moved from `from` to `to`.
    Pinch { from: [Point; 2], to: [Point; 2] },
}

impl Fingers {
    /// Follows `event`, and returns the gesture it makes, or `None` if it moves nothing.
    ///
    /// A finger that touches or lifts doesn't move the chart: the fingers still down carry on
    /// from where they are, so a second finger turns a pan into a pinch, and a lifted one
    /// turns a pinch back into a pan, without a jump.
    pub(super) fn touch(&mut self, event: &TouchEvent) -> Option<Gesture> {
        match event.phase {
            TouchPhase::Started => {
                self.start(event.finger, event.point);
                None
            }
            TouchPhase::Moved => self.move_to(event.finger, event.point),
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.down.retain(|&(finger, _)| finger != event.finger);
                None
            }
        }
    }

    /// Whether a finger is down.
    pub(super) fn any(&self) -> bool {
        !self.down.is_empty()
    }

    /// Lifts every finger.
    pub(super) fn clear(&mut self) {
        self.down.clear();
    }

    fn start(&mut self, finger: u64, at: Point) {
        if let Some(down) = self.down.iter_mut().find(|(id, _)| *id == finger) {
            down.1 = at;
        } else if self.down.len() < 2 {
            self.down.push((finger, at));
        }
    }

    fn move_to(&mut self, finger: u64, to: Point) -> Option<Gesture> {
        let moved = self.down.iter_mut().find(|(id, _)| *id == finger)?;
        let from = core::mem::replace(&mut moved.1, to);
        match *self.down.as_slice() {
            [_] => Some(Gesture::Pan([from, to])),
            [(first, first_at), (_, second_at)] => {
                let before = if first == finger {
                    [from, second_at]
                } else {
                    [first_at, from]
                };
                Some(Gesture::Pinch {
                    from: before,
                    to: [first_at, second_at],
                })
            }
            [] | [_, _, _, ..] => None,
        }
    }
}
