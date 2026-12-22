//! Tests of the windows' and charts' theme layers (ADR 0060).

use achart_draw::theme::{FontToken, Kind, Layer, LengthToken, Mode, Theme, Value};
use achart_draw::{Color, Font, Length};

use achart_chart::LastValues;
use achart_core::SettingsLayer;
use achart_draw::text::{Measure, Metrics, Run};
use achart_host::MAX_LAYER_BYTES;

use super::*;
use crate::tests::empty_folder;
use crate::{
    Appearance, LayerTarget, ModeSetting, THEME_PLUGIN, TargetScope, ThemeFiles, ThemeOptions,
    ThemeScope, ThemeStack, Variant,
};

/// The base alone in `mode`, as a stack with no theme files.
fn stack(test: &str, mode: ModeSetting) -> ThemeStack {
    let folder = empty_folder(test);
    let files = ThemeFiles::beside(&folder.join("preferences.toml"), None);
    let appearance = Appearance {
        mode,
        ..Appearance::default()
    };
    ThemeStack::build(&appearance, &files, ThemeOptions::default())
}

/// A layer that sets the colour of the line series, which their legends write in, to `color`.
fn text_in(name: &str, color: Color) -> Layer {
    let mut layer = Layer::new(name);
    layer.set(ColorToken::Line, color);
    layer
}

/// The legends' lines of the draw list: the text that starts with the name of the column a
/// chart's line draws.
fn legend_lines(commands: &[Command]) -> impl Iterator<Item = (&Paint, &Length, &Font)> {
    commands.iter().filter_map(|command| match command {
        Command::Text {
            content,
            color,
            size,
            font,
            ..
        } if content.starts_with("close ") => Some((color, size, font)),
        Command::Text { .. }
        | Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Shadow { .. }
        | Command::Clip { .. } => None,
    })
}

/// The colours of the legends' lines.
fn text_colors(commands: &[Command]) -> Vec<Paint> {
    legend_lines(commands).map(|(color, _, _)| *color).collect()
}

const DARK_TEXT: Color = Color::rgb(1, 1, 1);
const LIGHT_TEXT: Color = Color::rgb(2, 2, 2);

#[test]
fn export_theme_prefers_the_chart_then_the_window_then_the_fallback() {
    let mut app = App::new("export-theme", true);
    let id = app.two_charts(None);
    let windows = &mut app.windows;
    let [one, two] = charts(windows, id)[..] else {
        panic!("two charts");
    };
    windows.set_theme(stack("export-stack", ModeSetting::Dark));
    let fallback = Theme::default();
    let window = windows.window(id).unwrap();
    assert!(std::ptr::eq(
        window.export_theme(one, &fallback),
        &raw const fallback
    ));

    windows
        .set_window_theme(&mut app.host, id, text_in("w", DARK_TEXT))
        .unwrap();
    windows
        .set_chart_theme(&mut app.host, id, two, text_in("c", LIGHT_TEXT))
        .unwrap();
    let window = windows.window(id).unwrap();
    assert_eq!(
        window.export_theme(one, &fallback).color(ColorToken::Line),
        DARK_TEXT
    );
    assert_eq!(
        window.export_theme(two, &fallback).color(ColorToken::Line),
        LIGHT_TEXT
    );
}

#[test]
fn a_window_and_its_charts_draw_with_their_layers_on_the_stack() {
    let mut app = App::new("theme-a-window-and-its-charts-draw-with-their-", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    let [one, two] = charts(windows, left)[..] else {
        panic!("two charts");
    };
    windows
        .set_window_theme(&mut app.host, left, text_in("w", DARK_TEXT))
        .unwrap();
    assert_eq!(windows.theme(left), None, "no stack yet");
    let text = Paint::Token(ColorToken::Line);
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(text_colors(&commands), [text, text], "tokens");

    windows.set_theme(stack("windows-theme", ModeSetting::Dark));
    let theme = windows.theme(left).unwrap();
    assert_eq!(theme.color(ColorToken::Line), DARK_TEXT, "the window's");
    assert_eq!(theme.mode(), Mode::Dark);

    windows
        .set_chart_theme(&mut app.host, left, two, text_in("c", LIGHT_TEXT))
        .unwrap();
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(
        text_colors(&commands),
        [text, Paint::Color(LIGHT_TEXT)],
        "the chart with a layer is resolved, the other left to the window's theme"
    );
    assert_eq!(
        windows.window(left).unwrap().chart_theme(two),
        Some(&text_in("This chart", LIGHT_TEXT)),
        "named as the chart's"
    );
    assert_eq!(windows.window(left).unwrap().chart_theme(one), None);

    windows
        .set_window_theme(&mut app.host, left, Layer::new("w"))
        .unwrap();
    assert_eq!(windows.theme(left), None, "an empty layer is none");
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(
        text_colors(&commands),
        [text, Paint::Color(LIGHT_TEXT)],
        "the chart's still"
    );
    windows
        .set_chart_theme(&mut app.host, left, two, Layer::new("c"))
        .unwrap();
    assert_eq!(windows.window(left).unwrap().chart_theme(two), None);
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(text_colors(&commands), [text, text], "both gone");
}

#[cfg(feature = "system-fonts")]
#[test]
fn a_family_used_only_by_a_chart_prepares_a_new_registry() {
    let mut app = App::new("chart-only-font", true);
    let key = app.two_charts(None);
    let windows = &mut app.windows;
    let chart = charts(windows, key)[1];
    windows.set_theme(stack("chart-only-font-stack", ModeSetting::Light));
    let base = Theme::default();
    let original = std::sync::Arc::clone(app.host.follow_fonts([&base].into_iter()).unwrap());
    let mut layer = Layer::new("chart");
    layer.set(
        FontToken::Ui,
        Value::parse_for(Kind::Font, "Menlo, Consolas, DejaVu Sans Mono, ui").unwrap(),
    );
    windows
        .set_chart_theme(&mut app.host, key, chart, layer)
        .unwrap();
    let themes = core::iter::once(&base).chain(windows.chart_themes());
    let prepared = app.host.follow_fonts(themes.clone()).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&original, prepared));
    assert!(app.host.follow_fonts(themes).is_none());
}

#[test]
fn a_chart_takes_the_window_layer_under_its_own() {
    let mut app = App::new("theme-a-chart-takes-the-window-layer-under-its", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    let two = charts(windows, left)[1];
    let mut window = text_in("w", DARK_TEXT);
    window.set(
        FontToken::Ui,
        Value::parse_for(Kind::Font, "Window, ui").unwrap(),
    );
    window.set(LengthToken::TextXs, Value::try_from(30.0).unwrap());
    windows
        .set_window_theme(&mut app.host, left, window)
        .unwrap();
    let mut chart = Layer::new("c");
    chart.set(ColorToken::Up, Color::rgb(3, 3, 3));
    chart.set(
        FontToken::Ui,
        Value::parse_for(Kind::Font, "Chart, below({font.ui})").unwrap(),
    );
    windows
        .set_chart_theme(&mut app.host, left, two, chart)
        .unwrap();
    windows.set_theme(stack("windows-under", ModeSetting::Light));
    let commands = draw(windows, &mut app.host, left, TWO);
    let theme = windows.theme(left).unwrap();
    let fonts: Vec<_> = legend_lines(&commands).map(|(_, _, font)| font).collect();
    let [first, second] = fonts.as_slice() else {
        panic!("two legends")
    };
    assert_eq!(**first, Font::Token(FontToken::Ui));
    assert_eq!(theme.families(first), ["Window", "ui"]);
    assert_eq!(theme.families(second), ["Chart", "Window", "ui"]);
    let sizes: Vec<Length> = legend_lines(&commands).map(|(_, size, _)| *size).collect();
    assert_eq!(
        sizes,
        [Length::Token(LengthToken::TextXs), Length::Pixels(30.0)]
    );
    assert_eq!(
        text_colors(&commands).last(),
        Some(&Paint::Color(DARK_TEXT)),
        "the window's text colour"
    );
    assert_eq!(windows.theme(left).map(Theme::mode), Some(Mode::Light));

    windows.set_theme(stack("windows-under-dark", ModeSetting::Dark));
    assert_eq!(
        windows.theme(left).map(Theme::mode),
        Some(Mode::Dark),
        "a new stack resolves them again"
    );
}

/// The colours of the draw list's rectangles.
fn fills(commands: &[Command]) -> Vec<Paint> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::FillRects { color, .. } => Some(*color),
            Command::Text { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

#[test]
fn a_chart_with_a_layer_fills_its_area_with_its_background() {
    let mut app = App::new("theme-a-chart-with-a-layer-fills-its-area-with", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    let two = charts(windows, left)[1];
    // The tags of the last values are fills too.
    for chart in charts(windows, left) {
        let view = windows.view_mut(left, chart).unwrap();
        view.set_last_values(LastValues {
            line: false,
            tags: false,
        });
    }
    windows.set_theme(stack("windows-background", ModeSetting::Dark));
    let token = Paint::Token(ColorToken::Background);
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(fills(&commands), [token, token], "each chart's background");
    let mut layer = Layer::new("c");
    layer.set(ColorToken::Background, Color::rgb(5, 5, 5));
    windows
        .set_chart_theme(&mut app.host, left, two, layer)
        .unwrap();
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(
        fills(&commands),
        [token, Paint::Color(Color::rgb(5, 5, 5))],
        "the chart's own"
    );
}

/// The theme the graph of `host` holds for `scope`, if it holds one this engine reads.
fn graph_theme(host: &Host, scope: ThemeScope) -> Option<SavedTheme> {
    SavedTheme::from_layer(host.graph().layer(&scope.key())?, scope)
}

/// Sets `scope`'s layer in the graph of `host` to `theme` directly, as a file could hold it.
fn put_theme(host: &mut Host, scope: ThemeScope, theme: &SavedTheme) {
    host.graph_mut()
        .set_layer(scope.key(), theme.layer(scope).unwrap())
        .unwrap();
}

#[test]
fn what_a_saved_layer_couldnt_read_is_saved_again() {
    let mut app = App::new("theme-unread", true);
    let left = app.two_charts(None);
    app.windows
        .set_theme(stack("windows-unread", ModeSetting::Dark));
    let two = app.charts(left)[1];
    let future = SavedTheme {
        values: BTreeMap::from([
            ("color.future".into(), "#000000".into()),
            ("color.up".into(), "#00".into()),
        ]),
        ..SavedTheme::new()
    };
    let window_scope = ThemeScope::Window(WindowId(left.0));
    put_theme(&mut app.host, window_scope, &future);
    put_theme(&mut app.host, ThemeScope::Chart(two), &future);
    let saved = app.windows.saved();
    app.windows
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();
    let windows = &mut app.windows;
    let text = Paint::Token(ColorToken::Line);
    assert_eq!(
        text_colors(&draw(windows, &mut app.host, left, TWO)),
        [text, text],
        "layers that set nothing draw with the stack's theme"
    );
    let window = windows.window(left).unwrap();
    assert_eq!(window.theme().skipped, ["color.future"]);
    assert_eq!(
        window.chart_theme(two).map(|layer| layer.bad_values.len()),
        Some(1)
    );

    windows
        .set_window_theme(&mut app.host, left, text_in("w", DARK_TEXT))
        .unwrap();
    assert_eq!(
        graph_theme(&app.host, window_scope).unwrap().values,
        BTreeMap::from([
            ("color.future".to_owned(), "#000000".to_owned()),
            ("color.line".to_owned(), "#010101".to_owned()),
            ("color.up".to_owned(), "#00".to_owned()),
        ]),
        "a new layer keeps what the old one couldn't read, for the tokens it doesn't set"
    );
    windows
        .set_window_theme(&mut app.host, left, Layer::new("w"))
        .unwrap();
    windows
        .set_chart_theme(&mut app.host, left, two, Layer::new("c"))
        .unwrap();
    assert_eq!(
        app.host.graph().layer(&window_scope.key()),
        None,
        "taken away"
    );
    assert_eq!(app.host.graph().layer(&ThemeScope::Chart(two).key()), None);
}

#[test]
fn a_layer_this_engine_cant_read_is_kept_and_only_removed() {
    let mut app = App::new("theme-unreadable", true);
    let left = app.two_charts(None);
    app.windows
        .set_theme(stack("windows-unreadable", ModeSetting::Dark));
    let two = app.charts(left)[1];
    let scope = ThemeScope::Chart(two);
    let newer = SettingsLayer {
        scope: scope.layer_scope(),
        version: 2,
        values: SavedTheme {
            values: BTreeMap::from([("color.line".into(), "#020202".into())]),
            ..SavedTheme::new()
        }
        .layer(scope)
        .unwrap()
        .values,
    };
    app.host
        .graph_mut()
        .set_layer(scope.key(), newer.clone())
        .unwrap();
    let saved = app.windows.saved();
    app.windows
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();
    let text = Paint::Token(ColorToken::Line);
    assert_eq!(
        text_colors(&app.draw(left, TWO)),
        [text, text],
        "it draws as a layer that sets nothing"
    );
    assert_eq!(app.windows.window(left).unwrap().chart_theme(two), None);
    assert_eq!(
        app.windows
            .set_chart_theme(&mut app.host, left, two, text_in("c", DARK_TEXT)),
        Err(WindowError::Unwritable(scope))
    );
    assert_eq!(
        WindowError::Unwritable(scope).to_string(),
        format!(
            "the theme layer of chart {} is from a newer version or doesn't read, so an edit \
             would lose it",
            two.0
        )
    );
    assert_eq!(
        WindowError::Unwritable(ThemeScope::Window(WindowId(7))).to_string(),
        "the theme layer of window 7 is from a newer version or doesn't read, so an edit would \
         lose it"
    );
    assert_eq!(
        app.host.graph().layer(&scope.key()),
        Some(&newer),
        "kept as it was"
    );
    app.windows
        .set_chart_theme(&mut app.host, left, two, Layer::new("c"))
        .unwrap();
    assert_eq!(app.host.graph().layer(&scope.key()), None, "removed");
}

#[test]
fn a_theme_layer_under_another_scope_than_its_key_s_is_unwritable() {
    let mut app = App::new("theme-scope", true);
    let left = app.two_charts(None);
    let two = app.charts(left)[1];
    let scope = ThemeScope::Chart(two);
    let theme = SavedTheme {
        values: BTreeMap::from([("color.line".into(), "#020202".into())]),
        ..SavedTheme::new()
    };
    let mut misplaced = theme.layer(scope).unwrap();
    misplaced.scope = ThemeScope::Window(WindowId(left.0)).layer_scope();
    app.host
        .graph_mut()
        .set_layer(scope.key(), misplaced.clone())
        .unwrap();
    let saved = app.windows.saved();
    app.windows
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();
    assert_eq!(app.windows.window(left).unwrap().chart_theme(two), None);
    assert_eq!(
        app.windows
            .set_chart_theme(&mut app.host, left, two, text_in("c", DARK_TEXT)),
        Err(WindowError::Unwritable(scope))
    );
    assert_eq!(app.host.graph().layer(&scope.key()), Some(&misplaced));
}

/// A theme that sets a token of a newer engine alone, to a value that makes its layer for
/// `scope` take `len` bytes.
fn theme_of_size(scope: ThemeScope, len: usize) -> SavedTheme {
    let theme = |value_len: usize| SavedTheme {
        values: BTreeMap::from([("color.future".into(), "x".repeat(value_len))]),
        ..SavedTheme::new()
    };
    let size = |value_len| theme(value_len).layer(scope).unwrap().values.len();
    let guess = len - size(0);
    let fits = theme(guess - (size(guess) - len));
    assert_eq!(fits.layer(scope).unwrap().values.len(), len);
    fits
}

#[test]
fn a_theme_layer_past_64_kib_is_refused() {
    assert_eq!(achart_workspace::MAX_THEME_LAYER_BYTES, MAX_LAYER_BYTES);
    let mut app = App::new("theme-large", true);
    let left = app.two_charts(None);
    let scope = ThemeScope::Window(WindowId(left.0));
    // Setting `color.line` adds 26 bytes to what the old layer couldn't read.
    let reread = |app: &mut App| {
        let saved = app.windows.saved();
        app.windows
            .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
            .unwrap();
    };
    let full = theme_of_size(scope, MAX_LAYER_BYTES - 26);
    put_theme(&mut app.host, scope, &full);
    reread(&mut app);
    app.windows
        .set_window_theme(&mut app.host, left, text_in("w", DARK_TEXT))
        .unwrap();
    let layer = app.host.graph().layer(&scope.key()).unwrap();
    assert_eq!(layer.values.len(), MAX_LAYER_BYTES, "64 KiB fits");

    let over = theme_of_size(scope, MAX_LAYER_BYTES - 25);
    put_theme(&mut app.host, scope, &over);
    reread(&mut app);
    let before = app.host.graph().layer(&scope.key()).cloned();
    assert_eq!(
        app.windows
            .set_window_theme(&mut app.host, left, text_in("w", DARK_TEXT)),
        Err(WindowError::Edit(StackError::TooLarge {
            len: MAX_LAYER_BYTES + 1
        }))
    );
    assert_eq!(app.host.graph().layer(&scope.key()).cloned(), before);
}

#[test]
fn layers_are_refused_for_a_window_or_chart_that_isnt_there() {
    let mut app = App::new("theme-refused", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    assert_eq!(
        windows.set_window_theme(&mut app.host, WindowKey(9), Layer::new("w")),
        Err(WindowError::NoSuchWindow(WindowKey(9)))
    );
    assert_eq!(
        windows.set_chart_theme(&mut app.host, WindowKey(9), ChartId(0), Layer::new("c")),
        Err(WindowError::NoSuchWindow(WindowKey(9)))
    );
    assert_eq!(
        windows.set_chart_theme(&mut app.host, left, ChartId(99), text_in("c", DARK_TEXT)),
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(
            99
        ))))
    );
    assert_eq!(windows.window(left).unwrap().chart_theme(ChartId(99)), None);
    assert_eq!(windows.theme(WindowKey(9)), None);
}

#[test]
fn a_moved_chart_takes_its_layer_along() {
    let mut app = App::new("theme-moved", true);
    let left = app.two_charts(None);
    let two = app.charts(left)[1];
    app.windows
        .set_theme(stack("windows-move", ModeSetting::Dark));
    app.windows
        .set_chart_theme(&mut app.host, left, two, text_in("c", LIGHT_TEXT))
        .unwrap();
    let other = app.open(None);
    let to = right_of(app.first(other));
    app.move_chart(two, other, to).unwrap();
    let windows = &mut app.windows;
    assert_eq!(windows.window(left).unwrap().chart_theme(two), None, "gone");
    assert_eq!(
        windows.window(other).unwrap().chart_theme(two),
        Some(&text_in("This chart", LIGHT_TEXT)),
        "here"
    );
    let text = Paint::Token(ColorToken::Line);
    let commands = draw(windows, &mut app.host, other, TWO);
    assert_eq!(text_colors(&commands), [text, Paint::Color(LIGHT_TEXT)]);
    let commands = draw(windows, &mut app.host, left, ONE);
    assert_eq!(text_colors(&commands), [text], "the one left behind");
}

#[test]
fn layers_are_the_graph_s_and_open_again_from_it() {
    let mut app = App::new("theme-save", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    let two = charts(windows, left)[1];
    let mut window = Layer::new("w");
    window.set_for(Mode::Dark, ColorToken::Down, Color::rgb(4, 4, 4));
    windows
        .set_window_theme(&mut app.host, left, window)
        .unwrap();
    windows
        .set_chart_theme(&mut app.host, left, two, text_in("c", LIGHT_TEXT))
        .unwrap();
    assert_eq!(
        graph_theme(&app.host, ThemeScope::Window(WindowId(left.0))),
        Some(SavedTheme {
            dark: BTreeMap::from([("color.down".into(), "#040404".into())]),
            ..SavedTheme::new()
        })
    );
    assert_eq!(
        graph_theme(&app.host, ThemeScope::Chart(two)),
        Some(SavedTheme {
            values: BTreeMap::from([("color.line".into(), "#020202".into())]),
            ..SavedTheme::new()
        })
    );
    let saved = windows.saved();

    let mut restored = Windows::new(&Bus::new());
    restored.set_theme(stack("windows-restore", ModeSetting::Dark));
    restored
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();
    let window = restored.window(left).unwrap();
    assert_eq!(window.theme().name, "This window");
    assert_eq!(
        window.chart_theme(two).map(|layer| layer.name.as_str()),
        Some("This chart")
    );
    assert_eq!(
        window.chart_theme(two).map(|layer| layer.values.len()),
        Some(1)
    );
    assert_eq!(
        restored
            .theme(left)
            .map(|theme| theme.color(ColorToken::Down)),
        Some(Color::rgb(4, 4, 4)),
        "resolved on the stack already"
    );
    assert_eq!(restored.saved(), saved, "saved again the same");
}

#[test]
fn setting_a_layer_is_an_undo_step() {
    let mut app = App::new("theme-undo-set", true);
    let left = app.two_charts(None);
    app.windows
        .set_theme(stack("windows-undo-set", ModeSetting::Dark));
    app.windows
        .set_window_theme(&mut app.host, left, text_in("w", DARK_TEXT))
        .unwrap();
    assert_eq!(app.undo(), Vec::<Vec<u8>>::new(), "no app edit");
    assert_eq!(app.windows.theme(left), None, "undone");
    assert_eq!(
        app.windows.window(left).unwrap().theme(),
        &Layer::new("This window")
    );
    app.redo();
    assert_eq!(
        app.windows
            .theme(left)
            .map(|theme| theme.color(ColorToken::Line)),
        Some(DARK_TEXT),
        "made again"
    );
}

/// An app of two charts in window `left`, with a theme layer for the window and one for its
/// second chart, `two`, and the graph's two layers.
fn themed_window(test: &str) -> (App, WindowKey, ChartId, [SettingsLayer; 2]) {
    let mut app = App::new(test, true);
    let left = app.two_charts(None);
    let windows = format!("windows-{test}");
    app.windows.set_theme(stack(&windows, ModeSetting::Dark));
    let two = app.charts(left)[1];
    app.windows
        .set_window_theme(&mut app.host, left, text_in("w", DARK_TEXT))
        .unwrap();
    app.windows
        .set_chart_theme(&mut app.host, left, two, text_in("c", LIGHT_TEXT))
        .unwrap();
    let layers = [ThemeScope::Window(WindowId(left.0)), ThemeScope::Chart(two)]
        .map(|scope| graph_layer(&app, scope).unwrap());
    (app, left, two, layers)
}

/// The layer the graph of `app` holds for `scope`.
fn graph_layer(app: &App, scope: ThemeScope) -> Option<SettingsLayer> {
    app.host.graph().layer(&scope.key()).cloned()
}

#[test]
fn closing_a_chart_takes_its_layer_and_an_undo_brings_it_back() {
    let (mut app, left, two, [_, chart_layer]) = themed_window("theme-undo-close-chart");
    let chart = ThemeScope::Chart(two);

    app.windows.close_chart(&mut app.host, left, two).unwrap();
    assert_eq!(graph_layer(&app, chart), None, "the chart's went");
    assert_eq!(app.windows.window(left).unwrap().chart_theme(two), None);
    app.undo();
    assert_eq!(
        graph_layer(&app, chart),
        Some(chart_layer.clone()),
        "the same bytes back"
    );
    app.redo();
    assert_eq!(graph_layer(&app, chart), None, "closed again");
    assert_eq!(app.windows.window(left).unwrap().chart_theme(two), None);
    app.undo();
    assert_eq!(graph_layer(&app, chart), Some(chart_layer));
    assert_eq!(
        app.windows.window(left).unwrap().chart_theme(two),
        Some(&text_in("This chart", LIGHT_TEXT)),
        "the chart's is back"
    );
    let text = Paint::Token(ColorToken::Line);
    assert_eq!(
        text_colors(&app.draw(left, TWO)),
        [text, Paint::Color(LIGHT_TEXT)]
    );
}

#[test]
fn closing_a_window_takes_its_layers_and_an_undo_brings_them_back() {
    let (mut app, left, two, layers) = themed_window("theme-undo-close-window");
    let scopes = [ThemeScope::Window(WindowId(left.0)), ThemeScope::Chart(two)];
    let graph_layers = |app: &App| scopes.map(|scope| graph_layer(app, scope));
    let saved = layers.map(Some);

    assert!(app.windows.close(&mut app.host, left));
    assert_eq!(
        graph_layers(&app),
        [None, None],
        "the window's and its chart's went"
    );
    app.undo();
    assert_eq!(graph_layers(&app), saved, "the same bytes back");
    app.redo();
    assert_eq!(graph_layers(&app), [None, None], "closed again");
    app.undo();
    assert_eq!(graph_layers(&app), saved);
    assert_eq!(
        app.windows
            .theme(left)
            .map(|theme| theme.color(ColorToken::Line)),
        Some(DARK_TEXT),
        "the window's theme is back"
    );
    assert_eq!(
        app.windows.window(left).unwrap().chart_theme(two),
        Some(&text_in("This chart", LIGHT_TEXT)),
        "and its chart's"
    );
}

#[test]
fn a_theme_layer_s_key_is_the_one_the_settings_stack_makes() {
    for (target, theme) in [
        (
            TargetScope::Window(WindowId(5)),
            ThemeScope::Window(WindowId(5)),
        ),
        (
            TargetScope::Chart(ChartId(12)),
            ThemeScope::Chart(ChartId(12)),
        ),
    ] {
        let target = LayerTarget {
            plugin: THEME_PLUGIN.into(),
            scope: target,
            variant: Variant::All,
        };
        assert_eq!(target.key(), theme.key());
        assert_eq!(target.graph_scope(), theme.layer_scope());
    }
}

/// Measures each character as `run.size` pixels wide so tests see the chart's effective `TextXs`.
struct EmSquare;

impl Measure for EmSquare {
    #[expect(
        clippy::cast_precision_loss,
        reason = "test label lengths are tiny and fit an f32 exactly"
    )]
    fn measure(&self, run: &Run<'_>) -> Metrics {
        Metrics {
            advance: run.content.chars().count() as f32 * run.size,
            ascent: run.size * 0.75,
            descent: run.size * 0.25,
            boundaries: Vec::new(),
        }
    }
}

/// A layer setting `size.text-xs` to `pixels`.
fn text_xs_layer(name: &str, pixels: &str) -> Layer {
    let mut layer = Layer::new(name);
    layer.set(LengthToken::TextXs, Value::parse(pixels).unwrap());
    layer
}

/// The widths of all series clips in `commands`, in draw order.
fn clip_widths(commands: &[Command]) -> Vec<f32> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Clip { rect, .. } => Some(rect.width),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Text { .. } => None,
        })
        .collect()
}

#[test]
fn draw_measured_sizes_each_chart_with_its_effective_theme() {
    let mut app = App::new("theme-draw-measured-gutters", true);
    let key = app.two_charts(None);
    let two = app.charts(key)[1];
    app.windows
        .set_theme(stack("windows-measured-gutters", ModeSetting::Dark));
    let app_theme = Theme::new(Mode::Dark);
    let draw_measured = |app: &mut App| {
        let mut series = SeriesInstances::new();
        series.before_frame(
            app.host.graph_mut(),
            &mut Kinds,
            &app.windows.shown_charts(key),
        );
        app.windows
            .draw_measured(
                (app.host.graph(), &mut series),
                key,
                TWO,
                (&app_theme, &EmSquare),
            )
            .unwrap()
    };

    // Each chart is 248px wide; "10" (2 chars) at TextXs = 10 -> 32px -> plot width 192px.
    assert_eq!(
        clip_widths(&draw_measured(&mut app)),
        [192.0, 192.0],
        "both charts measure with the app theme"
    );

    // Window layer sets TextXs = 20 -> "10" is 40 + 12 = 52 -> stepped 56px -> plot width 168px.
    app.windows
        .set_window_theme(&mut app.host, key, text_xs_layer("w", "20"))
        .unwrap();
    assert_eq!(
        clip_widths(&draw_measured(&mut app)),
        [168.0, 168.0],
        "both charts measure with the window theme layer"
    );

    // Chart layer on `two` sets TextXs = 30 -> "10" is 60 + 12 = 72px -> plot width 152px.
    app.windows
        .set_chart_theme(&mut app.host, key, two, text_xs_layer("c", "30"))
        .unwrap();
    assert_eq!(
        clip_widths(&draw_measured(&mut app)),
        [168.0, 152.0],
        "the second chart measures with its own theme layer over the window's"
    );
}

#[test]
fn draw_window_measures_chart_axis_gutters_with_the_hosts_measurer() {
    use achart_abi::SettingsCodec as _;
    use achart_chart::testing::{AXIS, PANE};
    use achart_core::{Placement, Series};

    let mut app = App::new("theme-draw-window-measured", true);
    app.host
        .add_native_series("native.line", || Box::new(achart_series::Line))
        .unwrap();
    let (key, chart_id) = app.windows.open(&mut app.host, new_chart(None)).unwrap();
    let settings = achart_series::Line::SETTINGS
        .defaults()
        .with("column", "close")
        .encode()
        .unwrap();
    app.host
        .graph_mut()
        .add_series(Series {
            kind: "native.line".into(),
            settings_version: None,
            settings,
            inputs: vec![app.rows.output(0)],
            owner: None,
            placements: vec![Placement {
                chart: chart_id,
                pane: PANE,
                axis: AXIS,
            }],
        })
        .unwrap();

    let base_theme = Theme::new(Mode::Dark);
    let compact = app
        .windows
        .draw_window(&mut app.host, key, ONE, &base_theme)
        .unwrap();
    let compact_width = clip_widths(&compact)[0];
    // ONE is 248px wide (unmeasured width = 168). Short labels ("5", "10") narrow the gutter.
    assert!(
        compact_width > 168.0,
        "draw_window narrows the gutter for short labels: width={compact_width}"
    );

    let large_theme = Theme::new(Mode::Dark).with(text_xs_layer("large", "60"));
    let widened = app
        .windows
        .draw_window(&mut app.host, key, ONE, &large_theme)
        .unwrap();
    let widened_width = clip_widths(&widened)[0];
    assert!(
        widened_width < 168.0,
        "draw_window widens the gutter past 56px for large labels: width={widened_width}"
    );
}
