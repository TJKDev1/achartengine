#![expect(clippy::float_cmp, reason = "the values compared are exact in f32")]

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::{FontToken, Kind, Layer, Theme, Value, WeightToken};

use super::{CanvasMeasure, MAX_KEPT, MeasureCache};
use crate::Call::{MeasureText, SetFont};
use crate::{Call, Recorder, TextSize};

const UI: &str = "400 12px \"Inter\", system-ui, sans-serif";

/// A canvas on which each `char` is 7 pixels wide, on a line 9 above and 3 below the baseline.
fn measure() -> CanvasMeasure<Recorder> {
    let recorder = Recorder {
        char_size: TextSize {
            width: 7.0,
            ascent: 9.0,
            descent: 3.0,
        },
        ..Recorder::default()
    };
    CanvasMeasure::new(recorder, Theme::default())
}

fn run(content: &str) -> Run<'_> {
    Run {
        content,
        size: 12.0,
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
    }
}

/// The calls made since the last time this was called.
fn calls(measure: &mut CanvasMeasure<Recorder>) -> Vec<Call> {
    core::mem::take(&mut measure.canvas_mut().calls)
}

fn measure_text(text: &str) -> Call {
    MeasureText(String::from(text))
}

#[test]
fn a_run_measures_with_the_canvas() {
    let mut measure = measure();
    let metrics = measure.measure(&run("ab€"));
    let boundaries = [(0, 0.0), (1, 7.0), (2, 14.0), (5, 21.0)]
        .map(|(offset, x)| Boundary { offset, x })
        .to_vec();
    assert_eq!(
        metrics,
        Metrics {
            advance: 21.0,
            ascent: 9.0,
            descent: 3.0,
            boundaries,
        },
        "the width, the font's line, and a caret at each char"
    );
    assert_eq!(
        calls(&mut measure),
        [
            SetFont(String::from(UI)),
            measure_text("ab€"),
            measure_text("a"),
            measure_text("ab"),
        ],
        "the whole text, then the text before each boundary inside it"
    );
}

#[test]
fn a_resolved_run_uses_the_charts_families_even_for_cached_text() {
    let mut layer = Layer::new("chart");
    layer.set(
        FontToken::Ui,
        Value::parse_for(Kind::Font, "Charter, serif").unwrap(),
    );
    let mut measure = measure();
    let mut label = run("1");
    measure.measure(&label);
    calls(&mut measure);
    label.font = Theme::default().with(layer).font(FontToken::Ui);
    measure.measure(&label);
    assert_eq!(
        calls(&mut measure),
        [
            SetFont(String::from("400 12px \"Charter\", serif")),
            measure_text("1")
        ]
    );
}

#[test]
fn results_are_kept_by_font_and_text() {
    let mut measure = measure();
    let first = measure.measure(&run("ab"));
    calls(&mut measure);
    assert_eq!(measure.measure(&run("ab")), first, "the same result");
    assert_eq!(calls(&mut measure), [], "kept");

    let mono = Run {
        font: FontToken::Mono.into(),
        ..run("ab")
    };
    measure.measure(&mono);
    assert_eq!(
        calls(&mut measure),
        [
            SetFont(String::from("400 12px ui-monospace, monospace")),
            measure_text("ab"),
            measure_text("a"),
        ],
        "another font is measured"
    );
    measure.measure(&run("ac"));
    assert_eq!(calls(&mut measure).len(), 3, "another text is measured");

    measure.clear();
    measure.measure(&run("ab"));
    assert_eq!(calls(&mut measure).len(), 3, "measured again once cleared");
}

#[test]
fn the_results_kept_are_forgotten_once_there_are_too_many() {
    let measure = measure();
    for number in 0..MAX_KEPT {
        measure.measure(&run(&format!("{number}")));
    }
    assert_eq!(
        measure.cache.borrow().len(),
        MAX_KEPT,
        "all kept up to the limit"
    );
    measure.measure(&run("one more"));
    assert_eq!(
        measure.cache.borrow().len(),
        1,
        "only the newest kept past it"
    );
}

#[test]
fn a_new_theme_measures_in_its_fonts() {
    let mut measure = measure();
    let mut layer = Layer::new("serif");
    layer.set(
        FontToken::Ui,
        Value::parse_for(Kind::Font, "Charter, serif").unwrap(),
    );
    measure.set_theme(Theme::default().with(layer));
    measure.measure(&run(""));
    assert_eq!(
        calls(&mut measure),
        [
            SetFont(String::from("400 12px \"Charter\", serif")),
            measure_text(""),
        ]
    );
}

#[test]
fn an_empty_run_has_a_boundary_at_its_start() {
    let metrics = measure().measure(&run(""));
    assert_eq!(metrics.advance, 0.0, "no advance");
    assert_eq!(metrics.height(), 12.0, "the font's line");
    assert_eq!(
        metrics.boundaries,
        [Boundary { offset: 0, x: 0.0 }],
        "a caret before nothing"
    );
}

#[test]
fn a_size_that_isnt_drawn_measures_nothing() {
    for size in [0.0, -12.0, f32::NAN, f32::INFINITY] {
        let mut measure = measure();
        let sized = Run { size, ..run("ab") };
        assert_eq!(measure.measure(&sized), Metrics::default(), "{size}");
        assert_eq!(calls(&mut measure), [], "{size}: no calls");
    }
}

#[test]
fn a_line_never_reaches_less_than_0() {
    let recorder = Recorder {
        char_size: TextSize {
            width: 7.0,
            ascent: -1.0,
            descent: f64::NAN,
        },
        ..Recorder::default()
    };
    let metrics = CanvasMeasure::new(recorder, Theme::default()).measure(&run("a"));
    assert_eq!((metrics.ascent, metrics.descent), (0.0, 0.0));
}

#[test]
fn generation_advances_on_clear_and_theme_change() {
    let mut measure = measure();
    assert_eq!(measure.generation(), 0, "starts at 0");
    measure.clear();
    assert_eq!(measure.generation(), 1, "clear advances generation");
    measure.set_theme(Theme::default());
    assert_eq!(measure.generation(), 2, "set_theme advances generation");
}

/// A recorder whose characters are `width` pixels wide on a line of `ascent` and `descent`.
fn recorder_of(width: f64, ascent: f64, descent: f64) -> Recorder {
    Recorder {
        char_size: TextSize {
            width,
            ascent,
            descent,
        },
        ..Recorder::default()
    }
}

#[test]
fn a_measure_cache_reuses_results_across_borrowed_canvases_until_cleared() {
    let mut cache = MeasureCache::new();
    assert!(cache.is_empty(), "starts empty");
    assert_eq!(cache.len(), 0, "zero entries");
    assert_eq!(cache.generation(), 0, "starts at generation 0");

    let theme = Theme::default();
    let mut narrow = recorder_of(7.0, 9.0, 3.0);
    let first = {
        let measurer = cache.measurer(&mut narrow, &theme);
        assert_eq!(measurer.generation(), 0, "measurer starts at generation 0");
        measurer.measure(&run("100.00"))
    };
    assert_eq!(first.advance, 42.0, "6 chars at 7px each");
    assert_eq!((first.ascent, first.descent), (9.0, 3.0), "font line");
    assert!(!narrow.calls.is_empty(), "measured on the canvas");
    assert_eq!(cache.len(), 1, "one cached entry");
    assert!(!cache.is_empty(), "no longer empty");

    let mut wide = recorder_of(12.0, 14.0, 4.0);
    let cached = cache.measurer(&mut wide, &theme).measure(&run("100.00"));
    assert_eq!(cached, first, "reuses the cached metrics");
    assert_eq!(wide.calls, [], "cache hit makes no canvas calls");

    let mono = Run {
        font: FontToken::Mono.into(),
        ..run("100.00")
    };
    let mono_metrics = cache.measurer(&mut wide, &theme).measure(&mono);
    assert_eq!(mono_metrics.advance, 72.0, "other font measures freshly");
    assert_eq!(cache.len(), 2, "keyed by font and text");

    cache.clear();
    assert!(cache.is_empty(), "cleared");
    assert_eq!(cache.generation(), 1, "clear advances generation");
    wide.calls.clear();
    {
        let measurer = cache.measurer(&mut wide, &theme);
        assert_eq!(measurer.generation(), 1, "measurer reports generation");
        let after = measurer.measure(&run("100.00"));
        assert_eq!(after.advance, 72.0, "remeasured on the wider font");
        assert_eq!((after.ascent, after.descent), (14.0, 4.0), "new line");
    }
    assert!(
        !wide.calls.is_empty(),
        "remeasuring after clear calls the canvas"
    );
    assert_eq!(cache.len(), 1, "only the newly measured entry is kept");
}

#[test]
fn a_measure_cache_ignores_non_drawable_sizes() {
    let mut cache = MeasureCache::new();
    let theme = Theme::default();
    let mut recorder = recorder_of(7.0, 9.0, 3.0);
    for bad_size in [0.0, -10.0, f32::NAN, f32::INFINITY] {
        let bad = Run {
            size: bad_size,
            ..run("100.00")
        };
        assert_eq!(
            cache.measurer(&mut recorder, &theme).measure(&bad),
            Metrics::default(),
            "non-drawable size {bad_size}"
        );
    }
    assert_eq!(recorder.calls, [], "bad sizes make no canvas calls");
    assert!(cache.is_empty(), "bad sizes aren't cached");
}

#[test]
fn a_measure_cache_forgets_entries_past_the_limit() {
    let mut cache = MeasureCache::new();
    let theme = Theme::default();
    let mut recorder = Recorder {
        char_size: TextSize {
            width: 7.0,
            ascent: 9.0,
            descent: 3.0,
        },
        ..Recorder::default()
    };
    {
        let measurer = cache.measurer(&mut recorder, &theme);
        for number in 0..MAX_KEPT {
            let text = format!("{number}");
            measurer.measure(&run(&text));
        }
    }
    assert_eq!(cache.len(), MAX_KEPT, "kept up to the cap");
    let extra = cache.measurer(&mut recorder, &theme).measure(&run("extra"));
    assert_eq!(extra.advance, 35.0, "5 chars at 7px");
    assert_eq!(cache.len(), 1, "previous entries dropped past the cap");
}
