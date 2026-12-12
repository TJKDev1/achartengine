//! Tests of the theme layers of windows and charts, which version 6 adds (ADR 0060).

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};

use achart_view::ChartId;

use super::{strings, with};
use crate::{ReadError, SavedTheme, SavedWindow, WindowsError, Workspace, check_windows};

/// The end of [`BASE`](super::BASE)'s first window, after its panels.
const FIRST_WINDOW_END: &str = r#""panels": [0, 7]},"#;
/// The end of the second chart of the first window's split.
const SPLIT_CHART_END: &str = r#""link": null, "symbol": null}}]},"#;

/// [`BASE`](super::BASE) with `window`'s theme in its first window and `chart`'s in the second
/// chart of that window's split, in format version `version`.
fn themed(version: u64, window: &str, chart: &str) -> String {
    with(
        FIRST_WINDOW_END,
        &alloc::format!(r#""panels": [0, 7], "theme": {window}}},"#),
    )
    .replacen(
        SPLIT_CHART_END,
        &alloc::format!(r#""link": null, "symbol": null, "theme": {chart}}}}}]}},"#),
        1,
    )
    .replacen(
        r#""version": 6"#,
        &alloc::format!(r#""version": {version}"#),
        1,
    )
}

#[test]
fn version_6_reads_the_themes_of_windows_and_charts() {
    let text = themed(
        6,
        r#"{"values": {"knob.weight": "2"}, "light": {}}"#,
        r##"{"dark": {"color.up": "#000000", "color.down": "{color.up}"}}"##,
    );
    let read = Workspace::from_json(&text).unwrap();
    let [first, second] = read.windows.as_slice() else {
        panic!("two windows: {:?}", read.windows);
    };
    assert_eq!(
        first.theme,
        SavedTheme {
            values: strings(&[("knob.weight", "2")]),
            ..SavedTheme::new()
        },
        "the window's"
    );
    assert_eq!(
        first.chart_themes,
        BTreeMap::from([(
            ChartId(2),
            SavedTheme {
                dark: strings(&[("color.up", "#000000"), ("color.down", "{color.up}")]),
                ..SavedTheme::new()
            }
        )]),
        "a chart's, inside a split"
    );
    assert_eq!(second.theme, SavedTheme::new(), "none");
    assert_eq!(second.chart_themes, BTreeMap::new());

    let old = themed(5, r#"{"values": {"a": "1"}}"#, r#"{"light": {"b": "2"}}"#);
    let old = Workspace::from_json(&old).unwrap();
    let first = old.windows.first().unwrap();
    assert!(first.theme.is_empty(), "version 5 has no themes");
    assert!(first.chart_themes.is_empty());

    let empty = Workspace::from_json(&themed(6, "{}", r#"{"values": {}}"#)).unwrap();
    let first = empty.windows.first().unwrap();
    assert!(first.theme.is_empty(), "an empty theme");
    assert!(
        first.chart_themes.is_empty(),
        "no entry for a chart's empty theme"
    );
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
        let text = themed(6, window, chart);
        assert_eq!(Workspace::from_json(&text), Err(error), "{text}");
    }
}

#[test]
fn a_theme_is_for_a_chart_of_its_window() {
    let (_, workspace) = super::saved_chart();
    let mut windows = workspace.windows;
    assert_eq!(check_windows(&windows), Ok(()));
    let first = windows.first_mut().unwrap();
    first.chart_themes.insert(ChartId(9), SavedTheme::new());
    let missing = WindowsError::NoSuchChart {
        window: 0,
        chart: ChartId(9),
    };
    assert_eq!(check_windows(&windows), Err(missing));
    assert_eq!(
        missing.to_string(),
        "window 0 has a theme for chart 9, which it doesn't have"
    );
    let mut alone = SavedWindow::new(4, None, alloc::vec![achart_core::NodeId::from_index(1)]);
    assert_eq!(
        check_windows(core::slice::from_ref(&alone)),
        Ok(()),
        "panels alone"
    );
    alone.chart_themes.insert(ChartId(0), SavedTheme::new());
    assert_eq!(
        check_windows(&[alone]),
        Err(WindowsError::NoSuchChart {
            window: 4,
            chart: ChartId(0),
        }),
        "a window without charts"
    );
}

#[test]
fn a_new_window_and_a_new_theme_set_nothing() {
    let window = SavedWindow::new(3, None, alloc::vec::Vec::new());
    assert_eq!(window.key, 3);
    assert!(window.theme.is_empty());
    assert!(window.chart_themes.is_empty());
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
