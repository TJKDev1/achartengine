use achart_draw::Color;
use achart_draw::theme::{ColorToken, Mode, Theme};
use achart_render_cpu::{Image, RenderError, Size};
use achart_sources::CsvError;

use super::{Chart, ChartError};
use crate::tests::bars_csv;

const SIZE: Size = Size::new(320, 200);

/// How many pixels of `image` are exactly `color`.
fn count(image: &Image, color: Color) -> usize {
    (0..image.height())
        .flat_map(|y| (0..image.width()).map(move |x| (x, y)))
        .filter(|&(x, y)| image.pixel(x, y) == Some(color))
        .count()
}

fn chart() -> Chart {
    Chart::from_csv(&bars_csv(40)).unwrap()
}

#[test]
fn bars_draw_as_candles_on_the_themes_background() {
    let image = chart().render(SIZE, Mode::Dark).unwrap();
    assert_eq!((image.width(), image.height()), (320, 200));
    let theme = Theme::new(Mode::Dark);
    assert_eq!(image.pixel(0, 0), Some(theme.color(ColorToken::Background)));
    let up = count(&image, theme.color(ColorToken::CandleUpBody));
    let down = count(&image, theme.color(ColorToken::CandleDownBody));
    assert!(up > 100, "rising candles: {up} pixels");
    assert!(down > 100, "falling candles: {down} pixels");
}

#[test]
fn an_sma_draws_a_line_over_the_candles() {
    let line = Theme::new(Mode::Dark).color(ColorToken::Line);
    let mut chart = chart();
    let before = count(&chart.render(SIZE, Mode::Dark).unwrap(), line);
    chart.add_sma(5).unwrap();
    let after = count(&chart.render(SIZE, Mode::Dark).unwrap(), line);
    assert!(
        after > before + 100,
        "the line: {before} pixels before, {after} after"
    );
}

#[test]
fn the_light_mode_draws_in_the_light_theme() {
    let image = chart().render(SIZE, Mode::Light).unwrap();
    let light = Theme::new(Mode::Light).color(ColorToken::Background);
    assert_eq!(image.pixel(0, 0), Some(light));
    assert_ne!(light, Theme::new(Mode::Dark).color(ColorToken::Background));
}

#[test]
fn the_same_bars_and_indicators_give_the_same_png() {
    let png = || {
        let mut chart = chart();
        chart.add_sma(10).unwrap();
        chart.render(SIZE, Mode::Dark).unwrap().to_png().unwrap()
    };
    assert_eq!(png(), png());
}

#[test]
fn bad_input_is_refused() {
    assert_eq!(
        Chart::from_csv("").unwrap_err(),
        ChartError::Csv(CsvError::NoHeader),
        "no bars"
    );
    assert_eq!(chart().add_sma(0), Err(ChartError::Period), "a period of 0");
    assert_eq!(
        chart().add_sma(10_001),
        Err(ChartError::Period),
        "a period past the cap"
    );
    let empty = Size::new(0, 10);
    assert_eq!(
        chart().render(empty, Mode::Dark).unwrap_err(),
        ChartError::Render(RenderError::Size {
            width: 0,
            height: 10
        }),
        "an empty image"
    );
    let unscaled = Size { scale: 0.0, ..SIZE };
    assert_eq!(
        chart().render(unscaled, Mode::Dark).unwrap_err(),
        ChartError::Render(RenderError::Scale),
        "no scale"
    );
}

#[test]
fn errors_explain_themselves() {
    let cases = [
        (
            ChartError::Csv(CsvError::NoHeader),
            format!("can't read the bars: {}", CsvError::NoHeader),
        ),
        (
            ChartError::Period,
            "an average needs a period from 1 to 10000 bars".to_owned(),
        ),
        (
            ChartError::Graph("no window".into()),
            "can't build the chart: no window".to_owned(),
        ),
        (
            ChartError::Draw("too small".into()),
            "can't draw the chart: too small".to_owned(),
        ),
        (
            ChartError::Series("bad column".into()),
            "can't draw the chart: bad column".to_owned(),
        ),
        (
            ChartError::Render(RenderError::Scale),
            format!("can't render the chart: {}", RenderError::Scale),
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}
