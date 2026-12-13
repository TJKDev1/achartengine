use achart_core::Timestamp;
use achart_view::{LinearScale, LogScale, Session, Sessions, Span, XScale, YScale};

use super::{DAY, HOUR, exact_text, frames, sessions_on};

fn ys() -> [YScale; 2] {
    [
        YScale::Linear(LinearScale::new(Span::new(0.0, 10.0), Span::new(100.0, 0.0)).unwrap()),
        YScale::Log(LogScale::new(Span::new(1.0, 10.0), Span::new(100.0, 0.0)).unwrap()),
    ]
}

#[test]
fn a_session_runs_from_half_past_nine_to_four() {
    assert_eq!(HOUR, 3_600_000_000_000, "an hour in nanoseconds");
    assert_eq!(DAY, 86_400_000_000_000, "a day in nanoseconds");
    assert_eq!(
        sessions_on(3..5),
        [
            Session {
                open: Timestamp(3 * DAY + 9 * HOUR + HOUR / 2),
                close: Timestamp(3 * DAY + 16 * HOUR),
            },
            Session {
                open: Timestamp(4 * DAY + 9 * HOUR + HOUR / 2),
                close: Timestamp(4 * DAY + 16 * HOUR),
            },
        ]
    );
}

#[test]
fn frames_come_by_width_then_x_scale_then_y_scale() {
    let ys = ys();
    let frames = frames(&[800.0, 40.0], &ys).unwrap();
    assert_eq!(frames.len(), 8, "two widths, two x scales, two y scales");
    let (start, end) = (Timestamp(2 * DAY), Timestamp(12 * DAY));
    let chart = Sessions::with_origin(sessions_on(0..40), -1_000 * DAY).unwrap();
    for (index, frame) in frames.iter().enumerate() {
        let pixels = Span::new(0.0, if index < 4 { 800.0 } else { 40.0 });
        assert_eq!(frame.y, ys[index % 2], "frame {index}");
        match &frame.x {
            XScale::Time(time) => {
                assert!(index % 4 < 2, "frame {index} is on a time scale");
                assert_eq!(
                    (time.start(), time.end(), time.pixels()),
                    (start, end, pixels),
                    "frame {index}"
                );
            }
            XScale::Session(session) => {
                assert!(index % 4 >= 2, "frame {index} is on a session-time scale");
                assert_eq!(
                    (session.start(), session.end(), session.pixels()),
                    (start, end, pixels),
                    "frame {index}"
                );
                assert_eq!(
                    session.sessions(),
                    &chart.between(start, end),
                    "frame {index}"
                );
            }
        }
    }
}

#[test]
fn a_width_that_makes_no_scale_is_an_error() {
    assert_eq!(
        frames(&[f64::INFINITY], &ys()).map(|frames| frames.len()),
        Err("the scale's ends must be finite numbers".into())
    );
}

#[test]
fn exact_text_tells_zero_from_minus_zero() {
    assert_eq!(exact_text(&0.5_f32), "0.5");
    assert_ne!(exact_text(&0.0_f32), exact_text(&-0.0_f32));
}
