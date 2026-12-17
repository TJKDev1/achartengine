use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{Json, MAX_DEPTH, SyntaxError, parse, write, write_compact};

fn text(value: &str) -> Json {
    Json::Str(String::from(value))
}

fn number(value: &str) -> Json {
    Json::Number(String::from(value))
}

#[test]
fn parses_each_kind_of_value() {
    let cases = [
        ("null", Json::Null),
        ("true", Json::Bool(true)),
        ("false", Json::Bool(false)),
        ("-0", number("-0")),
        ("12.5e-3", number("12.5e-3")),
        ("1E+2", number("1E+2")),
        ("1e2", number("1e2")),
        ("18446744073709551615", number("18446744073709551615")),
        (r#""a\"\\\/\b\f\n\r\t""#, text("a\"\\/\u{8}\u{c}\n\r\t")),
        (
            r#""\u00e9\ud83d\ude00 \u0041\uFFFF""#,
            text("é😀 A\u{ffff}"),
        ),
        ("\"é\"", text("é")),
        (
            " [1, [], {}] ",
            Json::Array(vec![
                number("1"),
                Json::Array(Vec::new()),
                Json::Object(Vec::new()),
            ]),
        ),
        (
            r#"{"b": 1, "a": null}"#,
            Json::Object(vec![
                (String::from("b"), number("1")),
                (String::from("a"), Json::Null),
            ]),
        ),
        (
            "{\t\"a\"\r\n :\t1 ,\r\"b\" : [ 2 , 3 ]\n}",
            Json::Object(vec![
                (String::from("a"), number("1")),
                (
                    String::from("b"),
                    Json::Array(vec![number("2"), number("3")]),
                ),
            ]),
        ),
        ("{ \t\r\n }", Json::Object(Vec::new())),
        ("[ \t\r\n ]", Json::Array(Vec::new())),
    ];
    for (input, expected) in cases {
        assert_eq!(parse(input), Ok(expected), "{input}");
    }
}

#[test]
fn refuses_what_isnt_json() {
    let cases = [
        ("", 0, "a value"),
        ("nul", 0, "null"),
        ("01", 1, "the end of the text"),
        ("-", 1, "a digit"),
        ("1.", 2, "a digit after '.'"),
        ("1e", 2, "a digit in the exponent"),
        ("1e+", 3, "a digit in the exponent"),
        ("1e+-2", 3, "a digit in the exponent"),
        ("[1 2]", 3, "',' or ']'"),
        ("[1,]", 3, "a value"),
        ("{1: 2}", 1, "a member's name"),
        (r#"{"a" 2}"#, 5, "':'"),
        (r#"{"a": 1 "b"}"#, 8, "',' or '}'"),
        (
            r#"{"a": 1, "a": 2}"#,
            9,
            "a name not used before in the object",
        ),
        ("\"abc", 4, "'\"' to end the string"),
        ("\"a\nb\"", 2, "'\"' to end the string"),
        ("\"\u{1f}\"", 1, "'\"' to end the string"),
        (r#""\x""#, 2, "an escape"),
        (r#""\"#, 2, "an escape"),
        (r#""\u12g4""#, 5, "four hex digits"),
        (r#""\ud800x""#, 7, "a low surrogate's '\\u' escape"),
        (r#""\ud800\n""#, 8, "a low surrogate's '\\u' escape"),
        (
            r#""\ud800\u0041""#,
            3,
            "a high surrogate followed by a low one",
        ),
        (
            r#""\ud800\ue000""#,
            3,
            "a high surrogate followed by a low one",
        ),
        (r#""\udc00""#, 3, "a Unicode scalar value"),
        ("true false", 5, "the end of the text"),
    ];
    for (input, at, expected) in cases {
        assert_eq!(parse(input), Err(SyntaxError { at, expected }), "{input:?}");
    }
}

#[test]
fn refuses_nesting_past_the_limit() {
    let deep = |levels: usize| format!("{}{}", "[".repeat(levels), "]".repeat(levels));
    assert!(
        parse(&deep(MAX_DEPTH + 1)).is_ok(),
        "65 arrays: depths 0 to 64"
    );
    assert_eq!(
        parse(&deep(MAX_DEPTH + 2)),
        Err(SyntaxError {
            at: MAX_DEPTH + 1,
            expected: "arrays and objects nested at most 64 deep"
        }),
        "one more"
    );
}

#[test]
fn objects_count_toward_the_nesting_limit() {
    let deep = |levels: usize| format!("{}1{}", "{\"a\":".repeat(levels), "}".repeat(levels));
    assert!(
        parse(&deep(MAX_DEPTH)).is_ok(),
        "64 objects around a number at depth 64"
    );
    assert_eq!(
        parse(&deep(MAX_DEPTH + 1)),
        Err(SyntaxError {
            at: (MAX_DEPTH + 1) * 5,
            expected: "arrays and objects nested at most 64 deep"
        }),
        "one more"
    );
}

#[test]
fn writes_indented_text_that_parses_back() {
    let value = Json::Object(vec![
        (
            String::from("flat"),
            Json::Array(vec![number("1"), Json::Bool(false), Json::Null]),
        ),
        (
            String::from("nested"),
            Json::Array(vec![Json::Object(vec![(
                String::from("s"),
                text("q\"\\\n\r\t\u{1}\u{1f} \u{7f}é"),
            )])]),
        ),
        (String::from("empty"), Json::Object(Vec::new())),
        (String::from("none"), Json::Array(Vec::new())),
        (String::from("yes"), Json::Bool(true)),
    ]);
    let written = write(&value);
    let expected = "{\n  \"flat\": [1, false, null],\n  \"nested\": [\n    {\n      \"s\": \"q\\\"\\\\\\n\\r\\t\\u0001\\u001f \u{7f}é\"\n    }\n  ],\n  \"empty\": {},\n  \"none\": [],\n  \"yes\": true\n}\n";
    assert_eq!(written, expected, "indented output");
    assert_eq!(parse(&written), Ok(value), "it reads back");
}

#[test]
fn writes_nested_arrays_across_lines() {
    let value = Json::Array(vec![
        Json::Array(vec![number("1"), number("2")]),
        Json::Array(vec![number("3")]),
    ]);
    let written = write(&value);
    let expected = "[\n  [1, 2],\n  [3]\n]\n";
    assert_eq!(written, expected, "nested arrays break across lines");
    assert_eq!(parse(&written), Ok(value), "nested arrays read back");
}

#[test]
fn writes_compact_values_on_one_line() {
    let cases = [
        (Json::Null, "null"),
        (Json::Bool(true), "true"),
        (Json::Bool(false), "false"),
        (number("-42.5e+3"), "-42.5e+3"),
        (number("18446744073709551615"), "18446744073709551615"),
        (text(""), r#""""#),
        (text("hello"), r#""hello""#),
        (Json::Array(Vec::new()), "[]"),
        (Json::Array(vec![number("1")]), "[1]"),
        (
            Json::Array(vec![number("1"), Json::Bool(false), Json::Null]),
            "[1,false,null]",
        ),
        (
            Json::Array(vec![
                Json::Array(vec![number("1"), number("2")]),
                Json::Object(vec![(String::from("k"), text("v"))]),
            ]),
            r#"[[1,2],{"k":"v"}]"#,
        ),
        (Json::Object(Vec::new()), "{}"),
        (
            Json::Object(vec![(String::from("only"), number("7"))]),
            r#"{"only":7}"#,
        ),
        (
            Json::Object(vec![
                (String::from("z"), number("1")),
                (String::from("a"), number("2")),
                (String::from("m"), number("3")),
            ]),
            r#"{"z":1,"a":2,"m":3}"#,
        ),
    ];
    for (value, expected) in cases {
        let written = write_compact(&value);
        assert_eq!(written, expected, "compact output for {expected}");
        assert!(
            !written.contains('\n') && !written.contains('\r'),
            "compact output holds no line breaks for {expected}"
        );
        assert_eq!(parse(&written), Ok(value), "round-trip for {expected}");
    }
}

#[test]
fn writes_compact_nested_escapes_without_line_breaks() {
    let all_controls: String = (0u32..0x20).filter_map(char::from_u32).collect();
    let value = Json::Object(vec![
        (
            String::from("line\nbreak\r\"key\\"),
            text("q\"\\\n\r\t\u{0}\u{1}\u{1f} \u{7f}é😀"),
        ),
        (
            String::from("nested"),
            Json::Array(vec![
                Json::Object(vec![
                    (String::from("controls"), Json::Str(all_controls)),
                    (String::from("empty_obj"), Json::Object(Vec::new())),
                    (String::from("empty_arr"), Json::Array(Vec::new())),
                ]),
                Json::Array(vec![Json::Bool(true), Json::Bool(false), Json::Null]),
            ]),
        ),
    ]);
    let written = write_compact(&value);
    assert!(
        !written.contains('\n') && !written.contains('\r'),
        "compact output holds no raw line breaks: {written}"
    );
    assert!(
        written.starts_with(r#"{"line\nbreak\r\"key\\":"q\"\\\n\r\t\u0000\u0001\u001f "#),
        "member names and string values escape control chars and quotes: {written}"
    );
    assert_eq!(parse(&written), Ok(value), "nested escapes read back");
}

#[test]
fn a_syntax_error_says_where() {
    let error = SyntaxError {
        at: 3,
        expected: "a value",
    };
    assert_eq!(
        alloc::format!("{error}"),
        "expected a value at byte 3",
        "display format"
    );
}

#[test]
fn a_hostile_depth_is_refused_without_overflowing_the_stack() {
    let deep = "[".repeat(1_000_000);
    assert_eq!(
        parse(&deep).map_err(|error| error.expected),
        Err("arrays and objects nested at most 64 deep"),
        "deep input is refused"
    );
}

#[test]
fn skips_a_leading_byte_order_mark() {
    assert_eq!(
        parse("\u{feff}[1]"),
        Ok(Json::Array(vec![number("1")])),
        "leading BOM is skipped"
    );
    assert_eq!(
        parse("[1]\u{feff}"),
        Err(SyntaxError {
            at: 3,
            expected: "the end of the text"
        }),
        "only at the start"
    );
    assert_eq!(
        parse("\u{feff}"),
        Err(SyntaxError {
            at: 3,
            expected: "a value"
        }),
        "a mark alone holds no value"
    );
}

#[test]
fn an_object_with_many_members_parses_quickly() {
    // Checking each name against every earlier one would take minutes here.
    let members = 200_000;
    let text = format!(
        "{{{}}}",
        (0..members)
            .map(|i| format!("\"{i}\":{i}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let parsed = parse(&text);
    assert!(
        matches!(&parsed, Ok(Json::Object(found)) if found.len() == members),
        "{parsed:?}"
    );
    let duplicate = format!("{},\"7\":0}}", text.trim_end_matches('}'));
    assert_eq!(
        parse(&duplicate).map_err(|error| error.expected),
        Err("a name not used before in the object"),
        "duplicate key in large object"
    );
}
