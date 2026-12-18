use alloc::vec;
use alloc::vec::Vec;

use achart_abi::Setting;

use super::{
    KeySegment, LineEvent, MAX_ARRAY_DEPTH, MAX_ARRAY_ITEMS, MAX_KEY_SEGMENTS, TomlLine, TomlValue,
    format_float, format_key, format_setting, format_string, format_value, parse_bytes, parse_line,
};

fn non_blank(text: &str) -> Vec<(usize, LineEvent)> {
    parse_bytes(text.as_bytes())
        .filter_map(|(line, event)| match event {
            LineEvent::Blank => None,
            event @ (LineEvent::NotUtf8
            | LineEvent::InvalidSection
            | LineEvent::InvalidEntry
            | LineEvent::Line(_)) => Some((line, event)),
        })
        .collect()
}

#[test]
fn parses_sections_dotted_keys_and_scalars() {
    let text = concat!(
        "\u{feff}# header\r\n\r\n",
        "about.format = 1 # comment\r\n",
        "about.kind = \"preset\"\n",
        "[ needs . \"achart.rsi\" ]\n",
        "flag = true\n",
        "off = false\n",
        "signed = +4\n",
        "neg = -7\n",
        "float = 1.5e3\n",
        "inf_val = inf\n",
        "neg_inf = -inf\n",
        "nan_val = nan\n",
    );
    let lines = non_blank(text);
    assert_eq!(lines.len(), 11, "non-blank line count");
    assert_eq!(
        lines[0],
        (
            3,
            LineEvent::Line(TomlLine::Entry {
                key: vec![KeySegment::bare("about"), KeySegment::bare("format")],
                value: TomlValue::Int(1),
            })
        ),
        "dotted key after BOM and CRLF"
    );
    assert_eq!(
        lines[2],
        (
            5,
            LineEvent::Line(TomlLine::Section(vec![
                KeySegment::bare("needs"),
                KeySegment::quoted("achart.rsi"),
            ]))
        ),
        "quoted segment in section preserves quoted flag"
    );
    assert_eq!(
        lines[6],
        (
            9,
            LineEvent::Line(TomlLine::Entry {
                key: vec![KeySegment::bare("neg")],
                value: TomlValue::Int(-7),
            })
        ),
        "negative int"
    );
    let LineEvent::Line(TomlLine::Entry {
        value: TomlValue::F64(nan),
        ..
    }) = &lines[10].1
    else {
        panic!("expected F64 nan");
    };
    assert!(nan.is_nan(), "nan parsed as NaN");
}

#[test]
fn parses_inline_arrays_and_accessor_methods() {
    let lines = non_blank("overlays = [\"a.toml\", \"b.toml\",]\nempty = []\nn = 42\ns = \"hi\"\n");
    assert_eq!(lines.len(), 4);
    assert_eq!(
        lines[0].1,
        LineEvent::Line(TomlLine::Entry {
            key: vec![KeySegment::bare("overlays")],
            value: TomlValue::Array(vec![
                TomlValue::Str("a.toml".into()),
                TomlValue::Str("b.toml".into()),
            ]),
        }),
        "array with trailing comma"
    );
    assert_eq!(
        lines[1].1,
        LineEvent::Line(TomlLine::Entry {
            key: vec![KeySegment::bare("empty")],
            value: TomlValue::Array(Vec::new()),
        }),
        "empty array"
    );
    let LineEvent::Line(TomlLine::Entry { value: arr, .. }) = &lines[0].1 else {
        panic!("expected array");
    };
    assert_eq!(arr.as_array().map(<[TomlValue]>::len), Some(2));
    assert_eq!(arr.as_str(), None);
    assert_eq!(arr.as_int(), None);
    assert_eq!(TomlValue::Int(42).as_int(), Some(42));
    assert_eq!(TomlValue::Int(42).as_str(), None);
    assert_eq!(TomlValue::Int(42).as_array(), None);
    assert_eq!(TomlValue::Str("hi".into()).as_str(), Some("hi"));
    assert_eq!(TomlValue::Str("hi".into()).as_int(), None);
    assert_eq!(TomlValue::Bool(true).as_str(), None);
    assert_eq!(TomlValue::F64(1.0).as_int(), None);
}

#[test]
fn handles_invalid_utf8_on_single_line() {
    let raw = b"ok = 1\nbad = \"\xff\"\nafter = 2\n";
    let events: Vec<_> = parse_bytes(raw).collect();
    assert_eq!(
        events[1],
        (2, LineEvent::NotUtf8),
        "only bad line fails utf8"
    );
    assert_eq!(
        events[2],
        (
            3,
            LineEvent::Line(TomlLine::Entry {
                key: vec![KeySegment::bare("after")],
                value: TomlValue::Int(2),
            })
        ),
        "following line still parses"
    );
}

#[test]
fn rejects_malformed_lines_and_enforces_bounds() {
    let deep = alloc::format!(
        "x = {}1{}",
        "[".repeat(MAX_ARRAY_DEPTH + 1),
        "]".repeat(MAX_ARRAY_DEPTH + 1)
    );
    let long_key = alloc::format!(
        "{} = 1",
        (0..=MAX_KEY_SEGMENTS)
            .map(|i| alloc::format!("k{i}"))
            .collect::<Vec<_>>()
            .join(".")
    );
    let long_array = alloc::format!(
        "a = [{}]",
        (0..=MAX_ARRAY_ITEMS)
            .map(|_| "1")
            .collect::<Vec<_>>()
            .join(",")
    );
    let bad_sections = ["[unclosed", "[]", "[a.]", "[a] trailing"];
    for case in bad_sections {
        assert_eq!(
            parse_line(case),
            LineEvent::InvalidSection,
            "case: {case:?}"
        );
    }
    let bad_entries = [
        "= 1",
        "a. = 1",
        "x 1",
        "x = ",
        "x = yes",
        "x = 1 2",
        "x = 1, 2",
        "x = 1.2.3",
        "x = infinity",
        "x = ++1",
        "x = 99999999999999999999",
        "x = -99999999999999999999",
        "x = \"unclosed",
        "x = \"a\u{0}b\"",
        "x = \"a\u{7}b\"",
        "x = \"a\u{7f}b\"",
        "x = \"\\q\"",
        "x = \"\\u00zz\"",
        "x = \"\\ud800\"",
        "x = \"\\U00110000\"",
        "x = [1 2]",
        "x = [,]",
        "x = [1,,2]",
        &deep,
        &long_key,
        &long_array,
    ];
    for case in bad_entries {
        assert_eq!(parse_line(case), LineEvent::InvalidEntry, "case: {case:?}");
    }
}

#[test]
fn formats_keys_strings_floats_and_values() {
    assert_eq!(format_key("plain_1-a"), "plain_1-a", "bare key");
    assert_eq!(
        format_key("dotted.key"),
        "\"dotted.key\"",
        "dotted key quoted"
    );
    assert_eq!(format_key(""), "\"\"", "empty key quoted");
    assert_eq!(
        format_string("a\"b\\c\n\t\r\u{1}"),
        "\"a\\\"b\\\\c\\n\\t\\r\\u0001\"",
        "escaped string"
    );
    assert_eq!(format_float(f64::NAN), "nan");
    assert_eq!(format_float(f64::INFINITY), "inf");
    assert_eq!(format_float(f64::NEG_INFINITY), "-inf");
    assert_eq!(format_float(3.0), "3.0");
    assert_eq!(format_setting(&Setting::Bool(true)), "true");
    assert_eq!(format_setting(&Setting::Int(-5)), "-5");
    assert_eq!(format_setting(&Setting::F64(0.5)), "0.5");
    assert_eq!(format_setting(&Setting::Str("hi".into())), "\"hi\"");

    let arr = TomlValue::Array(vec![
        TomlValue::Bool(false),
        TomlValue::Int(1),
        TomlValue::F64(2.5),
        TomlValue::Str("a".into()),
    ]);
    assert_eq!(format_value(&arr), "[false, 1, 2.5, \"a\"]");
    assert_eq!(arr.to_setting(), None, "arrays are not scalar settings");
    for setting in [
        Setting::Bool(true),
        Setting::Int(9),
        Setting::F64(1.25),
        Setting::Str("ok".into()),
    ] {
        assert_eq!(
            TomlValue::from_setting(&setting).to_setting(),
            Some(setting),
            "scalar round-trip"
        );
    }
}

#[test]
fn parses_false_and_every_toml_string_escape() {
    assert_eq!(
        parse_line("flag = false"),
        LineEvent::Line(TomlLine::Entry {
            key: vec![KeySegment::bare("flag")],
            value: TomlValue::Bool(false),
        })
    );
    let escaped = r#"s = "\"\\\n\t\r\b\f\u0041\U0001F600""#;
    assert_eq!(
        parse_line(escaped),
        LineEvent::Line(TomlLine::Entry {
            key: vec![KeySegment::bare("s")],
            value: TomlValue::Str("\"\\\n\t\r\u{8}\u{c}A\u{1f600}".into()),
        })
    );
}
