use achart_sdk::core::{Column, ColumnValues, Dataset, Timestamp};
use achart_sdk::series::{Histogram, Series, SeriesError};
use achart_sdk::view::{Frame, LinearScale, Span, TimeScale, XScale, YScale};

use crate::TestHistogram;

fn sample_bars() -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(0), Timestamp(10), Timestamp(20)]),
            ),
            Column::new("volume", ColumnValues::F64(vec![10.0, 25.0, 15.0])),
        ],
        Some("time"),
    )
    .unwrap()
}

fn sample_frame() -> Frame {
    let x = TimeScale::new(Timestamp(0), Timestamp(30), Span::new(0.0, 300.0)).unwrap();
    let y = LinearScale::new(Span::new(0.0, 30.0), Span::new(200.0, 0.0)).unwrap();
    Frame {
        x: XScale::Time(x),
        y: YScale::Linear(y),
    }
}

#[test]
fn settings_and_bind_match_histogram_unless_call_host_is_set() {
    assert_eq!(
        TestHistogram.settings(),
        Histogram.settings(),
        "forwards Histogram's settings schema"
    );
    let defaults = Histogram.settings().defaults();
    assert_eq!(
        TestHistogram.bind(&defaults),
        Histogram.bind(&defaults),
        "forwards normal bind"
    );
    let with_host_call = defaults.with("call_host", true);
    let Err(SeriesError::MissingColumn(message)) = TestHistogram.bind(&with_host_call) else {
        panic!("call_host returns the host-call refusal as MissingColumn");
    };
    assert!(
        message.starts_with("the host refused:"),
        "unexpected refusal message: {message}"
    );
}

#[test]
fn draw_matches_histogram() {
    let settings = Histogram.settings().defaults();
    let bars = sample_bars();
    let frame = sample_frame();
    let drawn = TestHistogram.draw(&settings, &[&bars], &frame).unwrap();
    let expected = Histogram.draw(&settings, &[&bars], &frame).unwrap();
    assert!(!drawn.shapes.is_empty(), "draws histogram bars");
    assert_eq!(
        format!("{drawn:?}"),
        format!("{expected:?}"),
        "matches native Histogram::draw"
    );
}
