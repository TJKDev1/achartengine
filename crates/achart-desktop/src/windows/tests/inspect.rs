//! Tests of Inspect: from a window point to the part, its settings and its tokens (ADR 0093).

use achart_abi::{Settings, SettingsCodec};
use achart_chart::Part;
use achart_chart::testing::{AXIS, PANE, leaves};
use achart_core::{Placement, Series, SeriesId};
use achart_draw::Point;
use achart_draw::theme::{Layer, LengthToken, Mode, Origin, Theme, Token};
use achart_draw::{Color, Rect};
use achart_series::{Histogram, Line, Series as _};

use super::*;
use crate::host::tests::wasm;
use crate::tests::empty_folder;
use crate::{
    Appearance, InspectedObject, InspectedSetting, Inspection, LayerTarget, ModeSetting, Subject,
    TargetScope, ThemeFiles, ThemeOptions, ThemeStack, Variant,
};

/// The test plugin's kind: `achart-series`' histogram built as a series plugin.
const HISTOGRAM: &str = "test.histogram";

/// The kind `achart-series`' line runs as, natively.
const NATIVE_LINE: &str = "native.line";

/// A colour no token has, to tell a chart's layer from the base.
const PICKED: Color = Color::rgb(3, 4, 5);

/// An app with one window whose chart has two panes: a histogram of the rows' `close` in
/// the top one, coloured by sign, so its bars are `above`'s colour.
struct Bars {
    app: App,
    key: WindowKey,
    chart: ChartId,
    series: SeriesId,
    theme: Theme,
}

impl Bars {
    fn new(test: &str) -> Self {
        let mut app = App::new(test, true);
        let kind = app
            .host
            .load_series_plugin(&wasm("achart-test-plugin-histogram"))
            .unwrap();
        assert_eq!(kind, HISTOGRAM);
        let settings = Histogram
            .settings()
            .defaults()
            .with("column", "close")
            .with("colors", "by-sign")
            .encode()
            .unwrap();
        Self::with_series(app, HISTOGRAM, settings)
    }

    /// `app` with one window whose chart has two panes, and a series of `kind` with `settings`
    /// in the top one, owned by the chart.
    fn with_series(mut app: App, kind: &str, settings: Vec<u8>) -> Self {
        let mut panes = PaneLayout::default();
        panes.add_pane(1, 1.0).unwrap();
        let shown = NewChart {
            chart: Chart {
                panes,
                ..chart(None)
            },
            ..new_chart(None)
        };
        let (key, chart) = app.windows.open(&mut app.host, shown).unwrap();
        let series = app
            .host
            .graph_mut()
            .add_series(Series {
                kind: kind.into(),
                settings_version: None,
                settings,
                inputs: vec![app.rows.output(0)],
                owner: Some(Owner::Chart(chart)),
                placements: vec![Placement {
                    chart,
                    pane: PANE,
                    axis: AXIS,
                }],
            })
            .unwrap();
        Self {
            app,
            key,
            chart,
            series,
            theme: Theme::new(Mode::Dark),
        }
    }

    /// Draws the window as the app does each frame.
    fn draw(&mut self) -> Vec<Command> {
        let charts = self.app.windows.shown_charts(self.key);
        self.app.host.before_frame(&charts);
        let (graph, series, measure) = self.app.host.measured_draw_parts();
        self.app
            .windows
            .draw_measured((graph, series), self.key, ONE, (&self.theme, measure))
            .unwrap()
    }

    fn inspect(&mut self, point: Point) -> Option<Inspection> {
        self.app
            .windows
            .inspect(&mut self.app.host, (self.key, ONE), point, &self.theme)
            .unwrap()
    }

    /// The chart's `part` as Inspect names it.
    const fn part(&self, part: Part) -> InspectedObject {
        InspectedObject::Chart {
            chart: self.chart,
            part,
        }
    }

    /// The chart's layer of the histogram's settings.
    fn chart_layer(&self) -> LayerTarget {
        LayerTarget {
            plugin: HISTOGRAM.into(),
            scope: TargetScope::Chart(self.chart),
            variant: Variant::All,
        }
    }
}

/// The middle of the tallest bar of `commands`: the first fill of more than one rectangle.
fn on_a_bar(commands: &[Command]) -> Point {
    leaves(commands)
        .into_iter()
        .find_map(|command| match command {
            Command::FillRects { rects, .. } if rects.len() > 1 => rects
                .iter()
                .max_by(|a, b| a.height.abs().total_cmp(&b.height.abs())),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .map(
            |Rect {
                 x,
                 y,
                 width,
                 height,
             }| Point::new(x + width / 2.0, y + height / 2.0),
        )
        .unwrap()
}

/// A point halfway along the middle segment of the first line `commands` draw in `color`, away from
/// the pane's edges.
fn on_a_line(commands: &[Command], color: ColorToken) -> Point {
    leaves(commands)
        .into_iter()
        .find_map(|command| match command {
            Command::Polyline { stroke, points } if stroke.color == color.into() => {
                match points.get(points.len() / 2 - 1..).unwrap() {
                    [a, b, ..] => {
                        Some(Point::new(f32::midpoint(a.x, b.x), f32::midpoint(a.y, b.y)))
                    }
                    _ => None,
                }
            }
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .unwrap()
}

/// A point on the line between the chart's panes.
fn on_the_divider(commands: &[Command]) -> Point {
    commands
        .iter()
        .find_map(|command| match command {
            Command::Segments { stroke, segments }
                if stroke.color == ColorToken::Divider.into() =>
            {
                segments
                    .first()
                    .map(|[a, b]| Point::new(f32::midpoint(a.x, b.x), a.y))
            }
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .unwrap()
}

#[test]
fn a_bar_names_its_series_its_colour_setting_and_the_token_from_the_base() {
    let mut bars = Bars::new("inspect-a-bar");
    let bar = on_a_bar(&bars.draw());
    let found = bars.inspect(bar).unwrap();
    assert_eq!(
        found.object,
        bars.part(Part::Series(bars.series)),
        "the histogram"
    );
    let token = found.tokens.first().unwrap();
    assert_eq!(token.token, Token::Color(ColorToken::Up), "above's default");
    assert_eq!((token.origin, token.layer.as_deref()), (Origin::Base, None));
    assert_eq!(
        found.settings,
        [InspectedSetting {
            subject: Subject::Series(bars.series),
            field: "above".into(),
            source: None,
            setters: Vec::new(),
        }],
        "set nowhere: the kind's default"
    );
}

#[test]
fn a_bar_names_the_settings_layers_topmost_first() {
    let mut bars = Bars::new("inspect-settings-layers");
    let bar = on_a_bar(&bars.draw());
    let chart_layer = bars.chart_layer();
    let workspace = LayerTarget {
        scope: TargetScope::Workspace,
        ..chart_layer.clone()
    };
    let above = |token: &str| Settings::new().with("above", token);
    let host = &mut bars.app.host;
    host.set_settings_layer(&workspace, &above("{color.series-3}"))
        .unwrap();
    host.set_settings_layer(&chart_layer, &above("{color.series-2}"))
        .unwrap();
    bars.draw();
    let found = bars.inspect(bar).unwrap();
    let token = found.tokens.first().unwrap();
    assert_eq!(
        token.token,
        Token::Color(ColorToken::Series2),
        "the chart's value"
    );
    let [setting] = found.settings.as_slice() else {
        panic!("one setting: {:?}", found.settings);
    };
    assert_eq!(setting.field, "above");
    assert_eq!(
        setting.source.as_ref(),
        Some(&chart_layer),
        "the chart's layer won"
    );
    assert_eq!(setting.setters, [chart_layer, workspace], "topmost first");
}

#[test]
fn a_native_line_names_its_colour_setting_and_the_chart_layer_that_set_it() {
    let mut app = App::new("inspect-native-line", true);
    app.host
        .add_native_series(NATIVE_LINE, || Box::new(Line))
        .unwrap();
    let settings = Line
        .settings()
        .defaults()
        .with("column", "close")
        .encode()
        .unwrap();
    let mut lines = Bars::with_series(app, NATIVE_LINE, settings);
    let chart_layer = LayerTarget {
        plugin: NATIVE_LINE.into(),
        scope: TargetScope::Chart(lines.chart),
        variant: Variant::All,
    };
    lines
        .app
        .host
        .set_layer_value(&chart_layer, "color", Some("{color.series-2}".into()))
        .unwrap();
    let point = on_a_line(&lines.draw(), ColorToken::Series2);
    let found = lines.inspect(point).unwrap();
    assert_eq!(
        found.object,
        lines.part(Part::Series(lines.series)),
        "the native line"
    );
    assert_eq!(
        found.tokens.first().unwrap().token,
        Token::Color(ColorToken::Series2),
        "the chart layer's colour"
    );
    let setting = |field: &str, source: Option<&LayerTarget>| InspectedSetting {
        subject: Subject::Series(lines.series),
        field: field.into(),
        source: source.cloned(),
        setters: source.into_iter().cloned().collect(),
    };
    assert_eq!(
        found.settings,
        [
            setting("color", Some(&chart_layer)),
            setting("line_style", None),
        ],
        "the colour set by the chart's layer, and the line style its dash comes from"
    );
}

#[test]
fn tokens_name_the_window_and_chart_theme_layers_that_set_them() {
    let mut bars = Bars::new("inspect-theme-layers");
    let bar = on_a_bar(&bars.draw());
    let folder = empty_folder("inspect-theme-layers-stack");
    let files = ThemeFiles::beside(&folder.join("preferences.toml"), None);
    let appearance = Appearance {
        mode: ModeSetting::Dark,
        ..Appearance::default()
    };
    let stack = ThemeStack::build(&appearance, &files, ThemeOptions::default());
    bars.app.windows.set_theme(stack);
    let (key, chart) = (bars.key, bars.chart);
    let mut window = Layer::new("w");
    window.set(ColorToken::Background, PICKED);
    bars.app
        .windows
        .set_window_theme(&mut bars.app.host, key, window)
        .unwrap();
    bars.draw();
    let margin = Point::new(2.0, 2.0);
    let layer_of = |found: &Inspection| found.tokens.first().unwrap().layer.clone();
    let found = bars.inspect(margin).unwrap();
    assert_eq!(
        layer_of(&found).as_deref(),
        Some("This window"),
        "window alone"
    );
    let found = bars.inspect(bar).unwrap();
    assert_eq!(layer_of(&found), None, "the bar's token from the base");

    let mut theme = Layer::new("c");
    theme.set(ColorToken::Up, PICKED);
    bars.app
        .windows
        .set_chart_theme(&mut bars.app.host, key, chart, theme)
        .unwrap();
    bars.draw();
    let found = bars.inspect(bar).unwrap();
    let token = found.tokens.first().unwrap();
    assert_eq!(token.token, Token::Color(ColorToken::Up));
    assert!(
        matches!(token.origin, Origin::Layer { .. }),
        "{:?}",
        token.origin
    );
    assert_eq!(
        token.layer.as_deref(),
        Some("This chart"),
        "the chart's layer"
    );
    let found = bars.inspect(margin).unwrap();
    assert_eq!(
        layer_of(&found).as_deref(),
        Some("This window"),
        "the window's layer under the chart's"
    );
}

#[test]
fn the_background_and_the_divider_name_their_tokens_and_no_setting() {
    let mut bars = Bars::new("inspect-chart-parts");
    let commands = bars.draw();
    let divider = on_the_divider(&commands);
    let cases = [
        (
            Point::new(2.0, 2.0),
            Part::Background,
            vec![Token::Color(ColorToken::Background)],
            "the margin",
        ),
        (
            divider,
            Part::PaneDividers,
            vec![
                Token::Color(ColorToken::Divider),
                Token::Length(LengthToken::ThinLineWidth),
            ],
            "the line between the panes",
        ),
    ];
    for (point, part, tokens, case) in cases {
        let found = bars.inspect(point).unwrap();
        assert_eq!(found.object, bars.part(part), "{case}");
        let found_tokens: Vec<Token> = found.tokens.iter().map(|token| token.token).collect();
        assert_eq!(found_tokens, tokens, "{case}");
        assert!(found.settings.is_empty(), "{case}: no series, no setting");
    }
    let outside = Point::new(-10.0, 2.0);
    assert_eq!(bars.inspect(outside), None, "outside the window's charts");
    let closed = bars
        .app
        .windows
        .inspect(
            &mut bars.app.host,
            (WindowKey(99), ONE),
            outside,
            &bars.theme,
        )
        .unwrap();
    assert_eq!(closed, None, "a window that isn't open");
}
