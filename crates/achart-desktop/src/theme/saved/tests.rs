use achart_draw::Color;
use achart_draw::theme::{ColorToken, Knob, Theme, ThemeFile, Warning};

use super::*;

fn strings(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|&(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

#[test]
fn a_saved_layer_reads_into_a_layer_and_back() {
    let saved_layer = SavedTheme {
        values: strings(&[("knob.weight", "2"), ("color.up", "{color.down}")]),
        light: strings(&[("color.down", "#ff0000")]),
        dark: strings(&[("color.down", "mix(#000000, #ffffff, 0.5)")]),
    };
    let read = ThemeLayer::read("This chart", &saved_layer);
    let mut expected = Layer::new("This chart");
    expected.set(Knob::Weight, Value::parse("2").unwrap());
    expected.set(ColorToken::Up, Value::parse("{color.down}").unwrap());
    expected.set_for(
        Mode::Light,
        ColorToken::Down,
        Value::parse("#ff0000").unwrap(),
    );
    expected.set_for(
        Mode::Dark,
        ColorToken::Down,
        Value::parse("mix(#000000, #ffffff, 0.5)").unwrap(),
    );
    assert_eq!(read.layer, expected);
    assert!(!read.is_empty());
    assert_eq!(read.saved(), saved_layer, "back as it was written");
}

#[test]
fn plugin_values_survive_chart_edits_until_the_layer_is_reset() {
    let name = "plugin/a/x";
    let mut saved = SavedTheme {
        values: strings(&[(name, "1")]),
        light: strings(&[(name, "2")]),
        dark: strings(&[(name, "3")]),
    };
    let mut read = ThemeLayer::read("chart", &saved);
    assert!(!read.is_empty());
    assert_eq!(read.saved(), saved);
    let edit = ThemeFile::parse("edit", "knob.weight = 2\n[dark]\n\"plugin/a/x\" = 4").unwrap();
    read.set(edit.layer);
    saved.values.insert("knob.weight".into(), "2".into());
    saved.dark.insert(name.into(), "4".into());
    assert_eq!(read.saved(), saved);
    read.set(Layer::default());
    assert!(read.saved().is_empty());
}

#[test]
fn correcting_a_plugin_override_clears_its_warning_after_the_last_bad_section() {
    let name = "plugin/a/x";
    let saved = SavedTheme {
        values: strings(&[(name, "nope("), ("color.future", "1")]),
        light: strings(&[(name, "mix(")]),
        dark: strings(&[(name, "#012345")]),
    };
    let mut read = ThemeLayer::read("chart", &saved);
    let first = ThemeFile::parse("edit", "\"plugin/a/x\" = \"{color.surface}\"").unwrap();
    read.set(first.layer);
    assert_eq!(read.layer.skipped, ["color.future", name]);
    assert_eq!(read.layer.renamed, ["color.surface"]);
    assert_eq!(read.saved().light, saved.light);
    let mut second = read.layer.clone();
    second
        .plugin_values
        .insert((name.into(), Some(Mode::Light)), Value::parse("1").unwrap());
    read.set(second);
    assert_eq!(read.layer.skipped, ["color.future"]);
    assert_eq!(read.unread.values, strings(&[("color.future", "1")]));
    assert!(read.unread.light.is_empty());
    assert_eq!(read.saved().dark, saved.dark);
    let again = ThemeLayer::read("chart", &read.saved());
    assert_eq!(again.layer.renamed, ["color.surface"]);
    assert_eq!(again, read);
}

#[test]
fn what_doesnt_read_is_skipped_with_a_warning_and_saved_again() {
    let saved_layer = SavedTheme {
        values: strings(&[
            ("colour.up", "#000000"),
            ("color.up", "#00"),
            ("plugin/achart.rsi/overbought", "#ff0000"),
        ]),
        light: strings(&[("color.up", "#010101"), ("colour.up", "#000000")]),
        dark: strings(&[("knob.nope", "1"), ("color.up", "nope(")]),
    };
    let read = ThemeLayer::read("x", &saved_layer);
    assert_eq!(
        read.layer.skipped,
        ["colour.up", "knob.nope"],
        "names that aren't tokens, once each"
    );
    assert_eq!(
        read.layer.bad_values,
        [(Token::Color(ColorToken::Up), "#00".to_owned())],
        "a token's bad value, once"
    );
    assert!(read.layer.values.is_empty(), "both refused");
    assert_eq!(
        read.layer.light.get(&Token::Color(ColorToken::Up)),
        Some(&Value::parse("#010101").unwrap()),
        "the good one kept"
    );
    assert_eq!(
        read.saved(),
        saved_layer,
        "everything saved again as it was"
    );

    let theme = Theme::from_layers(Mode::Dark, vec![read.layer]);
    assert!(theme.warnings().contains(&Warning::Unused {
        layer: 0,
        name: "plugin/achart.rsi/overbought".into(),
    }));
    let bad: Vec<&Warning> = theme
        .warnings()
        .iter()
        .filter(|warning| matches!(warning, Warning::BadValue { .. }))
        .collect();
    assert_eq!(
        bad,
        [&Warning::BadValue {
            layer: 0,
            token: Token::Color(ColorToken::Up),
            value: "#00".to_owned(),
        }],
        "its own warning"
    );

    let unknown = ThemeLayer::read(
        "x",
        &SavedTheme {
            dark: strings(&[("color.future", "#000000")]),
            ..SavedTheme::new()
        },
    );
    assert!(unknown.layer.is_empty());
    assert!(!unknown.is_empty(), "something to save");
}

#[test]
fn at_most_100_unknown_names_are_listed() {
    let many: BTreeMap<String, String> = (0..=ThemeFile::MAX_NOTED)
        .map(|n| (format!("unknown.n{n:03}"), "1".to_owned()))
        .collect();
    let read = ThemeLayer::read(
        "x",
        &SavedTheme {
            values: many.clone(),
            ..SavedTheme::new()
        },
    );
    assert_eq!(
        read.layer.skipped.len(),
        ThemeFile::MAX_NOTED,
        "at most 100"
    );
    assert_eq!(
        read.layer.skipped.last().map(String::as_str),
        Some("unknown.n099")
    );
    assert_eq!(read.saved().values, many, "all of them saved");
}

#[test]
fn a_new_layer_takes_the_old_ones_name_and_keeps_what_it_couldnt_read() {
    let saved_layer = SavedTheme {
        values: strings(&[("color.future", "#000000"), ("color.up", "#00")]),
        ..SavedTheme::new()
    };
    let mut read = ThemeLayer::read("This window", &saved_layer);
    let mut layer = Layer::new("picked");
    layer.set(ColorToken::Up, Color::rgb(1, 1, 1));
    read.set(layer);
    assert_eq!(read.layer.name, "This window");
    assert_eq!(
        read.saved().values,
        strings(&[("color.future", "#000000"), ("color.up", "#010101")]),
        "the new value wins over the bad one"
    );
    assert_eq!(read.layer.skipped, ["color.future"], "its warning stays");
    assert_eq!(read.layer.bad_values, [], "the bad value is gone");

    let mut reset = Layer::new("picked");
    reset.set(Knob::Weight, Value::parse("2").unwrap());
    read.set(reset);
    assert_eq!(
        read.saved().values,
        strings(&[("color.future", "#000000"), ("knob.weight", "2")]),
        "a reset token stays reset, without the old bad value"
    );
    assert_eq!(read.layer.skipped, ["color.future"]);

    let mut again = ThemeLayer::read("This window", &saved_layer);
    let mut other = Layer::new("picked");
    other.set(Knob::Weight, Value::parse("2").unwrap());
    other.skipped.push("color.past".to_owned());
    again.set(other);
    assert_eq!(
        again.layer.bad_values,
        [(Token::Color(ColorToken::Up), "#00".to_owned())],
        "a token the new layer doesn't set keeps its warning"
    );
    assert_eq!(again.layer.skipped, ["color.future", "color.past"]);
    assert_eq!(
        again.saved().values.get("color.up").map(String::as_str),
        Some("#00"),
        "and its saved value"
    );

    read.set(Layer::new("none"));
    assert!(read.is_empty(), "a layer that sets nothing takes it all");
    assert_eq!(read.layer.name, "This window");
}

#[test]
fn old_names_and_every_kind_of_value_read() {
    let saved_layer = SavedTheme {
        values: strings(&[
            ("color.surface", "#102030"),
            ("color.grid", "{color.surface}"),
            ("dash.grid", "4 2"),
            ("font.ui", "Charter, ui"),
        ]),
        ..SavedTheme::new()
    };
    let read = ThemeLayer::read("x", &saved_layer);
    assert_eq!(read.layer.renamed, ["color.surface"], "the old name, once");
    assert_eq!(read.layer.skipped, Vec::<String>::new());
    assert_eq!(read.layer.bad_values, []);
    let theme = Theme::from_layers(Mode::Dark, vec![read.layer.clone()]);
    assert_eq!(
        theme.color(ColorToken::Surface1),
        Color::rgb(0x10, 0x20, 0x30)
    );
    assert!(theme.warnings().contains(&Warning::Renamed {
        layer: 0,
        old: "color.surface".to_owned(),
        new: Token::Color(ColorToken::Surface1),
    }));
    assert_eq!(
        read.saved()
            .values
            .get("color.surface-1")
            .map(String::as_str),
        Some("#102030"),
        "saved under the new name"
    );

    let mut set = read.clone();
    let mut picked = Layer::new("picked");
    picked.set(Knob::Weight, Value::parse("2").unwrap());
    set.set(picked);
    assert_eq!(set.layer.renamed, ["color.surface"], "the warning stays");
}

#[test]
fn an_old_name_in_a_value_is_noted() {
    let saved_layer = SavedTheme {
        values: strings(&[("color.grid", "mix({color.surface}, #000000, 0.5)")]),
        ..SavedTheme::new()
    };
    let read = ThemeLayer::read("x", &saved_layer);
    assert_eq!(read.layer.renamed, ["color.surface"]);
}
