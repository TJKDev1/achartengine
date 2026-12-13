//! Tests of the windows' and charts' theme layers (ADR 0060).

use achart_draw::theme::{Layer, LengthToken, Mode, Theme, Value};
use achart_draw::{Color, Length};

use super::*;
use crate::tests::empty_folder;
use crate::{Appearance, ModeSetting, ThemeFiles, ThemeOptions, ThemeStack};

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
fn legend_lines(commands: &[Command]) -> impl Iterator<Item = (&Paint, &Length)> {
    commands.iter().filter_map(|command| match command {
        Command::Text {
            content,
            color,
            size,
            ..
        } if content.starts_with("close ") => Some((color, size)),
        Command::Text { .. }
        | Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Clip { .. } => None,
    })
}

/// The colours of the legends' lines.
fn text_colors(commands: &[Command]) -> Vec<Paint> {
    legend_lines(commands).map(|(color, _)| *color).collect()
}

const DARK_TEXT: Color = Color::rgb(1, 1, 1);
const LIGHT_TEXT: Color = Color::rgb(2, 2, 2);

#[test]
fn a_window_and_its_charts_draw_with_their_layers_on_the_stack() {
    let mut app = App::new("theme-a-window-and-its-charts-draw-with-their-", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    let [one, two] = charts(windows, left)[..] else {
        panic!("two charts");
    };
    windows
        .set_window_theme(left, text_in("w", DARK_TEXT))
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
        .set_chart_theme(left, two, text_in("c", LIGHT_TEXT))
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

    windows.set_window_theme(left, Layer::new("w")).unwrap();
    assert_eq!(windows.theme(left), None, "an empty layer is none");
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(
        text_colors(&commands),
        [text, Paint::Color(LIGHT_TEXT)],
        "the chart's still"
    );
    windows.set_chart_theme(left, two, Layer::new("c")).unwrap();
    assert_eq!(windows.window(left).unwrap().chart_theme(two), None);
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(text_colors(&commands), [text, text], "both gone");
}

#[test]
fn a_chart_takes_the_window_layer_under_its_own() {
    let mut app = App::new("theme-a-chart-takes-the-window-layer-under-its", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    let two = charts(windows, left)[1];
    let mut window = text_in("w", DARK_TEXT);
    window.set(LengthToken::TextXs, Value::try_from(30.0).unwrap());
    windows.set_window_theme(left, window).unwrap();
    let mut chart = Layer::new("c");
    chart.set(ColorToken::Up, Color::rgb(3, 3, 3));
    windows.set_chart_theme(left, two, chart).unwrap();
    windows.set_theme(stack("windows-under", ModeSetting::Light));
    let commands = draw(windows, &mut app.host, left, TWO);
    let sizes: Vec<Length> = legend_lines(&commands).map(|(_, size)| *size).collect();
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
    windows.set_theme(stack("windows-background", ModeSetting::Dark));
    let token = Paint::Token(ColorToken::Background);
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(fills(&commands), [token, token], "each chart's background");
    let mut layer = Layer::new("c");
    layer.set(ColorToken::Background, Color::rgb(5, 5, 5));
    windows.set_chart_theme(left, two, layer).unwrap();
    let commands = draw(windows, &mut app.host, left, TWO);
    assert_eq!(
        fills(&commands),
        [token, Paint::Color(Color::rgb(5, 5, 5))],
        "the chart's own"
    );
}

#[test]
fn what_a_saved_layer_couldnt_read_is_saved_again() {
    let mut app = App::new("theme-unread", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    windows.set_theme(stack("windows-unread", ModeSetting::Dark));
    let two = charts(windows, left)[1];
    let mut saved = windows.saved();
    let future = SavedTheme {
        values: BTreeMap::from([
            ("color.future".into(), "#000000".into()),
            ("color.up".into(), "#00".into()),
        ]),
        ..SavedTheme::new()
    };
    let first_saved = saved.first_mut().unwrap();
    first_saved.theme = future.clone();
    first_saved.chart_themes.insert(two, future.clone());
    windows
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();
    assert_eq!(windows.saved(), saved, "kept as it was");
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
        .set_window_theme(left, text_in("w", DARK_TEXT))
        .unwrap();
    let theme = windows.saved().first().unwrap().theme.clone();
    assert_eq!(
        theme.values,
        BTreeMap::from([
            ("color.future".to_owned(), "#000000".to_owned()),
            ("color.line".to_owned(), "#010101".to_owned()),
            ("color.up".to_owned(), "#00".to_owned()),
        ]),
        "a new layer keeps what the old one couldn't read, for the tokens it doesn't set"
    );
    windows.set_window_theme(left, Layer::new("w")).unwrap();
    windows.set_chart_theme(left, two, Layer::new("c")).unwrap();
    let cleared = windows.saved();
    let first_saved = cleared.first().unwrap();
    assert!(first_saved.theme.is_empty(), "taken away");
    assert!(first_saved.chart_themes.is_empty());
}

#[test]
fn layers_are_refused_for_a_window_or_chart_that_isnt_there() {
    let mut app = App::new("theme-refused", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    assert_eq!(
        windows.set_window_theme(WindowKey(9), Layer::new("w")),
        Err(WindowError::NoSuchWindow(WindowKey(9)))
    );
    assert_eq!(
        windows.set_chart_theme(WindowKey(9), ChartId(0), Layer::new("c")),
        Err(WindowError::NoSuchWindow(WindowKey(9)))
    );
    assert_eq!(
        windows.set_chart_theme(left, ChartId(99), text_in("c", DARK_TEXT)),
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
        .set_chart_theme(left, two, text_in("c", LIGHT_TEXT))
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
fn layers_save_and_open_again() {
    let mut app = App::new("theme-save", true);
    let left = app.two_charts(None);
    let windows = &mut app.windows;
    let two = charts(windows, left)[1];
    let mut window = Layer::new("w");
    window.set_for(Mode::Dark, ColorToken::Down, Color::rgb(4, 4, 4));
    windows.set_window_theme(left, window).unwrap();
    windows
        .set_chart_theme(left, two, text_in("c", LIGHT_TEXT))
        .unwrap();
    let saved = windows.saved();
    let first_saved = saved.first().unwrap();
    assert_eq!(
        first_saved.theme,
        SavedTheme {
            dark: BTreeMap::from([("color.down".into(), "#040404".into())]),
            ..SavedTheme::new()
        }
    );
    assert_eq!(
        first_saved.chart_themes,
        BTreeMap::from([(
            two,
            SavedTheme {
                values: BTreeMap::from([("color.line".into(), "#020202".into())]),
                ..SavedTheme::new()
            }
        )])
    );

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
        restored
            .theme(left)
            .map(|theme| theme.color(ColorToken::Down)),
        Some(Color::rgb(4, 4, 4)),
        "resolved on the stack already"
    );
    assert_eq!(restored.saved(), saved, "saved again the same");
}
