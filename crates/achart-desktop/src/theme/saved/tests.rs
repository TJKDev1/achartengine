use achart_draw::theme::{ColorToken, Knob};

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
    let read = layer("This chart", &saved_layer);
    assert_eq!(read.name, "This chart");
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
    assert_eq!(read, expected);
    assert_eq!(saved(&read), saved_layer, "back as it was written");
}

#[test]
fn names_and_values_that_dont_read_are_skipped() {
    let saved_layer = SavedTheme {
        values: strings(&[("colour.up", "#000000"), ("color.up", "#00")]),
        light: strings(&[("color.up", "#010101"), ("colour.up", "#000000")]),
        dark: strings(&[("knob.nope", "1")]),
    };
    let read = layer("x", &saved_layer);
    assert_eq!(read.skipped, ["color.up", "colour.up", "knob.nope"]);
    assert!(read.values.is_empty(), "both refused");
    assert_eq!(
        read.light.get(&Token::Color(ColorToken::Up)),
        Some(&Value::parse("#010101").unwrap()),
        "the good one kept"
    );
    assert_eq!(
        saved(&read),
        SavedTheme {
            light: strings(&[("color.up", "#010101")]),
            ..SavedTheme::new()
        },
        "the skipped names have no value"
    );

    let many: BTreeMap<String, String> = (0..=ThemeFile::MAX_SKIPPED)
        .map(|n| (format!("unknown.n{n:03}"), "1".to_owned()))
        .collect();
    let read = layer(
        "x",
        &SavedTheme {
            values: many,
            ..SavedTheme::new()
        },
    );
    assert_eq!(read.skipped.len(), ThemeFile::MAX_SKIPPED, "at most 100");
    assert_eq!(
        read.skipped.last().map(String::as_str),
        Some("unknown.n099")
    );
}
