//! Tests of the theme layers of windows and charts (ADR 0060), which the graph keeps as settings
//! layers, and the `theme` members older files hold them in (ADR 0066, #458).

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{LayerScope, SettingsLayer, WindowId};
use achart_view::ChartId;

mod history;

use super::{strings, with};
use crate::{
    MAX_THEME_LAYER_BYTES, ReadError, SavedTheme, SavedWindow, THEME_LAYER_VERSION, THEME_PLUGIN,
    ThemeScope, Workspace,
};

/// The end of [`BASE`](super::BASE)'s first window, after its panels.
const FIRST_WINDOW_END: &str = r#""panels": [0, 7]},"#;
/// The end of the second chart of the first window's split.
const SPLIT_CHART_END: &str = r#""link": null, "symbol": null}}]},"#;

/// [`BASE`](super::BASE) with `window`'s theme in its first window and `chart`'s in the second
/// chart of that window's split.
fn themed(window: &str, chart: &str) -> String {
    with(
        FIRST_WINDOW_END,
        &alloc::format!(r#""panels": [0, 7], "theme": {window}}},"#),
    )
    .replacen(
        SPLIT_CHART_END,
        &alloc::format!(r#""link": null, "symbol": null, "theme": {chart}}}}}]}},"#),
        1,
    )
}

#[test]
fn a_version_5_file_opens_with_its_themes_as_layers() {
    let text = themed(
        r#"{"values": {"knob.weight": "2"}, "light": {}}"#,
        r##"{"dark": {"color.up": "#000000", "color.down": "{color.up}"}}"##,
    );
    let read = Workspace::from_json(&text).unwrap();
    let window = SavedTheme {
        values: strings(&[("knob.weight", "2")]),
        ..SavedTheme::new()
    };
    let chart = SavedTheme {
        dark: strings(&[("color.up", "#000000"), ("color.down", "{color.up}")]),
        ..SavedTheme::new()
    };
    assert_eq!(
        read.graph.layers,
        BTreeMap::from([
            layer(ThemeScope::Window(WindowId(2)), &window),
            // Inside a split, under the chart's new id.
            layer(ThemeScope::Chart(ChartId(1)), &chart),
        ]),
        "window 5 has no theme, so it has no layer"
    );
    assert_eq!(
        Workspace::from_json(&read.to_json()),
        Ok(read),
        "the layers read back"
    );

    let empty = Workspace::from_json(&themed("{}", r#"{"values": {}}"#)).unwrap();
    assert_eq!(
        empty.graph.layers,
        BTreeMap::new(),
        "a theme that sets nothing adds no layer"
    );
}

/// `theme` as the layer for `scope`, with its key.
fn layer(scope: ThemeScope, theme: &SavedTheme) -> (Vec<u8>, SettingsLayer) {
    (scope.key(), theme.layer(scope).unwrap())
}

/// The layer `fixtures/version-<version>.json` gets in front of its others: window 4's theme
/// layer, which sets `color.up` alone.
fn with_window_layer(fixture: &str) -> String {
    let layers = "\"layers\": [";
    assert!(fixture.contains(layers), "{fixture}");
    fixture.replacen(
        layers,
        r##""layers": [{"key": "12:achart.theme,6:window,1:4,3:all,", "scope": {"window": 4},
            "settings_version": 1, "values": {"values/color.up": "#123456"}},"##,
        1,
    )
}

#[test]
fn a_layer_beats_a_theme_member() {
    let up = SavedTheme {
        values: strings(&[("color.up", "#123456")]),
        ..SavedTheme::new()
    };
    let window = ThemeScope::Window(WindowId(4));
    let chart = ThemeScope::Chart(ChartId(3));
    for fixture in [
        include_str!("../../fixtures/version-6.json"),
        include_str!("../../fixtures/version-7.json"),
    ] {
        let read = Workspace::from_json(&with_window_layer(fixture)).unwrap();
        let layers = &read.graph.layers;
        let theme =
            |scope: ThemeScope| SavedTheme::from_layer(layers.get(&scope.key()).unwrap(), scope);
        assert_eq!(theme(window), Some(up.clone()), "the layer, not the member");
        assert_eq!(
            theme(chart).unwrap().light,
            strings(&[("color.text", "mix(#000000, #ffffff, 0.1)")]),
            "the chart's member, which no layer beats"
        );
    }
}

#[test]
fn a_theme_layer_holds_a_string_for_each_token_by_part() {
    let theme = SavedTheme {
        values: strings(&[
            ("color.up", "#7ed3bc"),
            ("plugin/achart.rsi/overbought", "1"),
        ]),
        light: strings(&[("color.up", "#000000")]),
        dark: strings(&[("knob.weight", "2")]),
    };
    let layer = theme.layer(ThemeScope::Chart(ChartId(12))).unwrap();
    assert_eq!(layer.scope, LayerScope::Chart(ChartId(12)));
    assert_eq!(layer.version, THEME_LAYER_VERSION);
    assert_eq!(THEME_LAYER_VERSION, 1);
    let values = Settings::new()
        .with("dark/knob.weight", "2")
        .with("light/color.up", "#000000")
        .with("values/color.up", "#7ed3bc")
        .with("values/plugin/achart.rsi/overbought", "1");
    assert_eq!(Settings::decode(&layer.values), Ok(values));
    assert_eq!(
        SavedTheme::from_layer(&layer, ThemeScope::Chart(ChartId(12))),
        Some(theme),
        "a plugin token's name reads back whole"
    );
    let empty = SavedTheme::new()
        .layer(ThemeScope::Window(WindowId(0)))
        .unwrap();
    assert_eq!(empty.scope, LayerScope::Window(WindowId(0)));
    assert_eq!(
        SavedTheme::from_layer(&empty, ThemeScope::Window(WindowId(0))),
        Some(SavedTheme::new())
    );
}

#[test]
fn a_theme_layer_this_engine_cant_read_is_none() {
    let encoded = |settings: Settings| settings.encode().unwrap();
    let read_scoped = |scope, version, values| {
        SavedTheme::from_layer(
            &SettingsLayer {
                scope,
                version,
                values,
            },
            ThemeScope::Window(WindowId(0)),
        )
    };
    let read = |version, values| read_scoped(LayerScope::Window(WindowId(0)), version, values);
    let one = || Settings::new().with("values/color.up", "#000000");
    assert!(read(1, encoded(one())).is_some(), "a layer it reads");
    assert_eq!(read(2, encoded(one())), None, "a newer version");
    assert_eq!(read(0, encoded(one())), None, "an older version");
    assert_eq!(read(1, vec![0xc1]), None, "values that don't decode");
    for scope in [
        LayerScope::Workspace,
        LayerScope::Window(WindowId(1)),
        LayerScope::Chart(ChartId(0)),
    ] {
        assert_eq!(
            read_scoped(scope, 1, encoded(one())),
            None,
            "{scope:?}: another scope than its key's"
        );
    }
    // One long value, shortened by what its longer string header takes, fills 64 KiB.
    let long =
        |len: usize| encoded(Settings::new().with("values/color.up", "x".repeat(len).as_str()));
    let guess = MAX_THEME_LAYER_BYTES - long(0).len();
    let fits = long(guess - (long(guess).len() - MAX_THEME_LAYER_BYTES));
    assert_eq!(fits.len(), MAX_THEME_LAYER_BYTES);
    assert!(read(1, fits.clone()).is_some(), "values of 64 KiB");
    let mut past = fits;
    past.push(0);
    assert_eq!(read(1, past), None, "values past 64 KiB");
    for (name, value) in [
        ("contrast/color.up", Setting::from("#000000")),
        ("color.up", Setting::from("#000000")),
        ("values/knob.weight", Setting::Int(2)),
    ] {
        assert_eq!(
            read(1, encoded(one().with(name, value))),
            None,
            "{name}: a part it doesn't know, no part, or a value that isn't a string"
        );
    }
}

#[test]
fn a_theme_layer_s_key_is_made_as_adr_0062_makes_keys() {
    assert_eq!(THEME_PLUGIN, "achart.theme");
    assert_eq!(
        ThemeScope::Window(WindowId(3)).key(),
        b"12:achart.theme,6:window,1:3,3:all,"
    );
    assert_eq!(
        ThemeScope::Chart(ChartId(1234)).key(),
        b"12:achart.theme,5:chart,4:1234,3:all,"
    );
    assert_eq!(
        ThemeScope::Window(WindowId(7)).layer_scope(),
        LayerScope::Window(WindowId(7))
    );
    assert_eq!(
        ThemeScope::Chart(ChartId(7)).layer_scope(),
        LayerScope::Chart(ChartId(7))
    );
    assert_eq!(ThemeScope::Window(WindowId(3)).to_string(), "window 3");
    assert_eq!(ThemeScope::Chart(ChartId(1234)).to_string(), "chart 1234");
}

#[test]
fn a_bad_theme_is_reported_with_its_path() {
    let field = |path: &str, expected| ReadError::Field {
        path: path.to_owned(),
        expected,
    };
    let cases = [
        ("1", "{}", field("windows[0].theme", "an object")),
        (
            r#"{"values": []}"#,
            "{}",
            field("windows[0].theme.values", "an object"),
        ),
        (
            r#"{"light": {"color.up": 1}}"#,
            "{}",
            field("windows[0].theme.light.color.up", "a string"),
        ),
        (
            "{}",
            r#"{"dark": {"color.up": null}}"#,
            field(
                "windows[0].layout.children[1].node.theme.dark.color.up",
                "a string",
            ),
        ),
        (
            "{}",
            "[]",
            field("windows[0].layout.children[1].node.theme", "an object"),
        ),
    ];
    for (window, chart, error) in cases {
        let text = themed(window, chart);
        assert_eq!(Workspace::from_json(&text), Err(error), "{text}");
    }
}

#[test]
fn a_new_window_and_a_new_theme_set_nothing() {
    let window = SavedWindow::new(3, None, Vec::new());
    assert_eq!(window.key, 3);
    assert_eq!(window.layout, None);
    assert!(window.panels.is_empty());
    assert!(SavedTheme::new().is_empty());
    assert_eq!(SavedTheme::new(), SavedTheme::default());
    for theme in [
        SavedTheme {
            values: strings(&[("a", "1")]),
            ..SavedTheme::new()
        },
        SavedTheme {
            light: strings(&[("a", "1")]),
            ..SavedTheme::new()
        },
        SavedTheme {
            dark: strings(&[("a", "1")]),
            ..SavedTheme::new()
        },
    ] {
        assert!(!theme.is_empty(), "{theme:?}");
    }
}

#[test]
fn a_theme_member_past_64_kib_as_a_layer_is_refused() {
    let scope = ThemeScope::Window(WindowId(2));
    let size = |len: usize| {
        let theme = SavedTheme {
            values: strings(&[("color.up", &"x".repeat(len))]),
            ..SavedTheme::new()
        };
        theme.layer(scope).unwrap().values.len()
    };
    assert_eq!(MAX_THEME_LAYER_BYTES, 65_536, "64 KiB");
    let guess = MAX_THEME_LAYER_BYTES - size(0);
    let fits = guess - (size(guess) - MAX_THEME_LAYER_BYTES);
    assert_eq!(size(fits), MAX_THEME_LAYER_BYTES);
    let member = |len: usize| {
        let value = "x".repeat(len);
        themed(
            &alloc::format!(r#"{{"values": {{"color.up": "{value}"}}}}"#),
            "{}",
        )
    };
    let read = Workspace::from_json(&member(fits)).unwrap();
    assert_eq!(read.graph.layers.len(), 1, "a layer of 64 KiB");
    assert_eq!(
        Workspace::from_json(&member(fits + 1)),
        Err(ReadError::Field {
            path: "windows".into(),
            expected: "themes that take at most 64 KiB as a settings layer",
        })
    );
}
