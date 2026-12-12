use achart_series::SeriesError;
use achart_view::{ScaleError, Span};
use alloc::string::ToString;
use core::error::Error as _;

use crate::{ChartError, Size};

#[test]
fn a_size_is_the_area_from_the_top_left_corner() {
    let area = Size::new(248, 148).area();
    assert_eq!(area.x, Span::new(0.0, 248.0), "across");
    assert_eq!(area.y, Span::new(0.0, 148.0), "down");
}

#[test]
fn errors_explain_themselves() {
    let cases = [
        (
            ChartError::Series(SeriesError::NoTimeKey),
            "can't plot: the dataset isn't keyed by time",
        ),
        (
            ChartError::Scale(ScaleError::EmptyDomain),
            "can't scale the chart: the domain starts and ends at the same value",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
        assert!(error.source().is_some(), "source of {error:?}");
    }
}

#[test]
fn errors_convert_from_their_causes() {
    assert_eq!(
        ChartError::from(SeriesError::NoTimeKey),
        ChartError::Series(SeriesError::NoTimeKey)
    );
    assert_eq!(
        ChartError::from(ScaleError::NotFinite),
        ChartError::Scale(ScaleError::NotFinite)
    );
}
