use achart_sdk::Settings;
use achart_sdk::core::{Column, ColumnValues, Dataset, Timestamp};
use achart_sdk::series::{Histogram, Series, SeriesError};
use achart_sdk::view::{Frame, LinearScale, Span, TimeScale, XScale, YScale};

use crate::HalfHistogram;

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
fn settings_and_bind_match_histogram() {
    assert_eq!(HalfHistogram.settings(), Histogram.settings());
    let defaults = Histogram.settings().defaults();
    assert_eq!(HalfHistogram.bind(&defaults), Histogram.bind(&defaults));
}

#[test]
fn it_draws_bars_half_as_wide_as_the_setting_asks() {
    let bars = sample_bars();
    let frame = sample_frame();
    for (given, half) in [(None, 0.35), (Some(0.5), 0.25)] {
        let mut settings = Histogram.settings().defaults();
        if let Some(fraction) = given {
            settings = settings.with("bar_fraction", fraction);
        }
        let drawn = HalfHistogram.draw(&settings, &[&bars], &frame).unwrap();
        let expected = Histogram
            .draw(&settings.with("bar_fraction", half), &[&bars], &frame)
            .unwrap();
        assert!(!drawn.shapes.is_empty(), "draws bars");
        assert_eq!(
            format!("{drawn:?}"),
            format!("{expected:?}"),
            "bar_fraction {given:?} draws as {half}"
        );
    }
}

#[test]
fn without_a_bar_fraction_it_fails_as_the_histogram_does() {
    let bars = sample_bars();
    let frame = sample_frame();
    let mut settings = Settings::new();
    for (name, value) in Histogram.settings().defaults().iter() {
        if name != "bar_fraction" {
            settings = settings.with(name, value.clone());
        }
    }
    let drawn = HalfHistogram.draw(&settings, &[&bars], &frame);
    assert!(matches!(drawn, Err(SeriesError::Setting(_))), "{drawn:?}");
}
