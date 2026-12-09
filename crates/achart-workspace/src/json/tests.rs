use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{Json, SyntaxError, parse, write};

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
        (r#""\x""#, 2, "an escape"),
        (r#""\"#, 2, "an escape"),
        (r#""\u12g4""#, 5, "four hex digits"),
        (r#""\ud800x""#, 7, "a low surrogate's '\\u' escape"),
        (
            r#""\ud800\u0041""#,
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
    assert!(parse(&deep(65)).is_ok(), "65 arrays: depths 0 to 64");
    assert_eq!(
        parse(&deep(66)),
        Err(SyntaxError {
            at: 65,
            expected: "arrays and objects nested at most 64 deep"
        }),
        "one more"
    );
}

#[test]
fn objects_count_toward_the_nesting_limit() {
    let deep = |levels: usize| format!("{}1{}", "{\"a\":".repeat(levels), "}".repeat(levels));
    assert!(
        parse(&deep(64)).is_ok(),
        "64 objects around a number at depth 64"
    );
    assert_eq!(
        parse(&deep(65)),
        Err(SyntaxError {
            at: 65 * 5,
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
    assert_eq!(written, expected);
    assert_eq!(parse(&written), Ok(value), "it reads back");
}

#[test]
fn a_syntax_error_says_where() {
    let error = SyntaxError {
        at: 3,
        expected: "a value",
    };
    assert_eq!(alloc::format!("{error}"), "expected a value at byte 3");
}
