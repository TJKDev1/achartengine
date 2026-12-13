//! Frames for a series plugin's tests, which draw the plugin and its native series on the same
//! frames and compare them to the bit (ADR 0065).

use core::fmt::Debug;
use core::ops::Range;

use achart_core::Timestamp;
use achart_view::{Frame, Session, SessionScale, Sessions, Span, TimeScale, XScale, YScale};

/// An hour, in the nanoseconds of a [`Timestamp`].
pub const HOUR: i64 = 3_600_000_000_000;

/// A day, in the nanoseconds of a [`Timestamp`].
pub const DAY: i64 = 24 * HOUR;

/// The origin of the session list [`frames`] cuts its sessions from: a thousand days before the
/// epoch, well before the first open, as it is once older history extends a chart's list back.
const ORIGIN: i64 = -1_000 * DAY;

/// A session from 09:30 to 16:00 on each of `days`, counted in days from the epoch.
#[must_use]
pub fn sessions_on(days: Range<i64>) -> Vec<Session> {
    days.map(|day| Session {
        open: Timestamp(day * DAY + 19 * HOUR / 2),
        close: Timestamp(day * DAY + 16 * HOUR),
    })
    .collect()
}

/// Frames from day 2 to day 12, for each width in `widths` and each y scale in `ys`, on a time
/// scale and on a session-time scale over [`sessions_on`] days 0 to 39.
///
/// They come by width, then time before session time, then in the order of `ys`. The
/// session-time frames cut their sessions from a list whose origin isn't its first open, as a
/// host cuts them from the list it keeps for a chart.
///
/// # Errors
///
/// If a width makes no scale, as an infinite one doesn't.
pub fn frames(widths: &[f64], ys: &[YScale]) -> Result<Vec<Frame>, String> {
    let (start, end) = (Timestamp(2 * DAY), Timestamp(12 * DAY));
    let chart = Sessions::with_origin(sessions_on(0..40), ORIGIN).map_err(|e| e.to_string())?;
    let mut frames = Vec::new();
    for &width in widths {
        let pixels = Span::new(0.0, width);
        let time = TimeScale::new(start, end, pixels).map_err(|e| e.to_string())?;
        let session_time = SessionScale::new(chart.between(start, end), start, end, pixels)
            .map_err(|e| e.to_string())?;
        for x in [XScale::Time(time), XScale::Session(session_time)] {
            frames.extend(ys.iter().map(|&y| Frame { x: x.clone(), y }));
        }
    }
    Ok(frames)
}

/// `drawn` as text, which writes each float in full and tells 0.0 from -0.0, as `==` doesn't.
/// Two draws that give the same text are the same to the bit.
pub fn exact_text(drawn: &impl Debug) -> String {
    format!("{drawn:?}")
}

#[cfg(test)]
mod tests;
