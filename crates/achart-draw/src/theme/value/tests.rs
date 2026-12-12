use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{FontPart, Form, Term, Value, ValueError};
use crate::theme::Kind;
use crate::{Color, Oklch};

fn color(color: Color) -> Term {
    Term::Color(color.to_oklab())
}

/// The term for a colour written in OKLCH: in sRGB, but not rounded.
fn oklch(lightness: f64, chroma: f64, hue: f64, alpha: f64) -> Term {
    let color = Oklch {
        lightness,
        chroma,
        hue,
        alpha,
    };
    Term::Color(color.in_srgb())
}

fn terms(text: &str) -> Vec<Term> {
    match Value::parse(text).unwrap().form {
        Form::Product(terms) => terms,
        form @ (Form::Font(_) | Form::Dash(_)) => panic!("{text} parsed as {form:?}"),
    }
}

fn reference(name: &str) -> Term {
    Term::Reference(name.to_owned())
}

fn call(function: &str, arguments: Vec<Vec<Term>>) -> Term {
    Term::Call {
        function: function.to_owned(),
        arguments,
    }
}

#[test]
fn values_parse_into_their_terms() {
    let cases = [
        ("2", vec![Term::Number(2.0)], "a number"),
        ("-0.5", vec![Term::Number(-0.5)], "a negative fraction"),
        ("+1e-3", vec![Term::Number(0.001)], "an exponent"),
        ("1.5E2", vec![Term::Number(150.0)], "a capital exponent"),
        ("#0A0b0c", vec![color(Color::rgb(10, 11, 12))], "hex"),
        (
            "#0a0b0c80",
            vec![color(Color {
                r: 10,
                g: 11,
                b: 12,
                a: 128,
            })],
            "hex with opacity",
        ),
        (
            "oklch(0.6 0.1 200)",
            vec![oklch(0.6, 0.1, 200.0, 1.0)],
            "oklch",
        ),
        (
            "OKLCH(60% 25% 200deg / 30%)",
            vec![oklch(0.6, 0.1, 200.0, 0.3)],
            "oklch in capitals with units, its opacity unrounded",
        ),
        (
            "oklch(0.7 0.4 150)",
            vec![oklch(0.7, 0.4, 150.0, 1.0)],
            "outside sRGB",
        ),
    ];
    for (text, expected, case) in cases {
        assert_eq!(terms(text), expected, "{case}: {text}");
    }
}

#[test]
fn references_and_calls_parse_into_their_terms() {
    let cases = [
        ("{color.up}", vec![reference("color.up")], "a reference"),
        (
            "below({color.down})",
            vec![Term::Below("color.down".to_owned())],
            "below",
        ),
        (
            " below( {color.down} ) ",
            vec![Term::Below("color.down".to_owned())],
            "below with spaces",
        ),
        (
            "2*{knob.roundness}",
            vec![Term::Number(2.0), reference("knob.roundness")],
            "a product",
        ),
        (
            "2 * 3 * {a}",
            vec![Term::Number(2.0), Term::Number(3.0), reference("a")],
            "three terms",
        ),
    ];
    for (text, expected, case) in cases {
        assert_eq!(terms(text), expected, "{case}: {text}");
    }
}

#[test]
fn calls_parse_into_their_terms() {
    let cases = [
        (
            "mix({knob.canvas}, {knob.ink}, 0.06 * {knob.contrast})",
            vec![call(
                "mix",
                vec![
                    vec![reference("knob.canvas")],
                    vec![reference("knob.ink")],
                    vec![Term::Number(0.06), reference("knob.contrast")],
                ],
            )],
            "a call",
        ),
        (
            "alpha(mix(#000000,#ffffff,0.5),0.25)",
            vec![call(
                "alpha",
                vec![
                    vec![call(
                        "mix",
                        vec![
                            vec![color(Color::rgb(0, 0, 0))],
                            vec![color(Color::rgb(255, 255, 255))],
                            vec![Term::Number(0.5)],
                        ],
                    )],
                    vec![Term::Number(0.25)],
                ],
            )],
            "nested calls without spaces",
        ),
        (
            "lighten_2-x({a})",
            vec![call("lighten_2-x", vec![vec![reference("a")]])],
            "any function name parses",
        ),
        (
            "{surface + 1}",
            vec![reference("surface + 1")],
            "a reference keeps its spaces",
        ),
        ("{é}", vec![reference("é")], "a name beyond ASCII"),
    ];
    for (text, expected, case) in cases {
        assert_eq!(terms(text), expected, "{case}: {text}");
    }
}

#[test]
fn values_write_as_they_were_read() {
    for text in [
        "oklch(0.62 0.15 160)",
        "#FFFFFF",
        "2  *  {a}",
        "mix({a},{b},1)",
    ] {
        let value = Value::parse(text).unwrap();
        assert_eq!(value.to_string(), text, "{text}");
    }
    assert_eq!(
        Value::parse("  2 ").unwrap().to_string(),
        "2",
        "without the spaces around"
    );
    let color = Color {
        a: 0x40,
        ..Color::rgb(0x26, 0xa6, 0x9a)
    };
    assert_eq!(Value::from(color).to_string(), "#26a69a40", "a colour");
    assert_eq!(
        Value::from(Color::rgb(0, 10, 255)).to_string(),
        "#000aff",
        "an opaque colour"
    );
    let number = |n: f64| Value::try_from(n).unwrap();
    assert_eq!(number(1.5).to_string(), "1.5", "a number");
    assert_eq!(number(8.0).to_string(), "8", "a whole number");
    for value in [
        Value::from(color),
        number(0.1),
        number(-3.0),
        number(f64::MAX),
    ] {
        assert_eq!(
            Value::parse(&value.to_string()),
            Ok(value.clone()),
            "{value}"
        );
    }
}

#[test]
fn bad_values_are_refused() {
    let bad_color = |text: &str| ValueError::BadColor(text.to_owned());
    let bad_number = |text: &str| ValueError::BadNumber(text.to_owned());
    let bad_reference = |text: &str| ValueError::BadReference(text.to_owned());
    let cases = [
        ("", ValueError::UnexpectedEnd),
        ("   ", ValueError::UnexpectedEnd),
        ("2 *", ValueError::UnexpectedEnd),
        ("mix(", ValueError::UnexpectedEnd),
        ("mix({a}", ValueError::UnexpectedEnd),
        ("mix({a},", ValueError::UnexpectedEnd),
        ("below(", ValueError::UnexpectedEnd),
        ("below({a}", ValueError::UnexpectedEnd),
        ("2 3", ValueError::Unexpected(2)),
        ("2 + 3", ValueError::Unexpected(2)),
        ("1-2", ValueError::Unexpected(1)),
        ("mix {a}", ValueError::Unexpected(4)),
        ("mix({a} {b})", ValueError::Unexpected(8)),
        ("below(a)", ValueError::Unexpected(6)),
        ("below({a}, {b})", ValueError::Unexpected(9)),
        ("()", ValueError::Unexpected(0)),
        ("\"#000000\"", ValueError::Unexpected(0)),
        ("#000", bad_color("#000")),
        ("#00000g", bad_color("#00000g")),
        ("#0000000", bad_color("#0000000")),
        ("#", bad_color("#")),
        ("oklch(0.5 0.1)", bad_color("oklch(0.5 0.1)")),
        ("oklch(0.5, 0.1, 20)", bad_color("oklch(0.5, 0.1, 20)")),
        ("oklch(0.5 0.1 20 0.5)", bad_color("oklch(0.5 0.1 20 0.5)")),
        ("oklch(0.5 0.1 20 /)", bad_color("oklch(0.5 0.1 20 /)")),
        ("oklch(0.5 0.1 20", ValueError::UnexpectedEnd),
        ("oklch(inf 0 0)", bad_color("oklch(inf 0 0)")),
        ("oklch(0.5 NaN 0)", bad_color("oklch(0.5 NaN 0)")),
        ("oklch(0.5 0 x%)", bad_color("oklch(0.5 0 x%)")),
        ("oklch(none% 0 0)", bad_color("oklch(none% 0 0)")),
        ("oklch(0.5 0 nonedeg)", bad_color("oklch(0.5 0 nonedeg)")),
        ("oklch(0.5 0 20de)", bad_color("oklch(0.5 0 20de)")),
        ("oklch(0.5 0 deg)", bad_color("oklch(0.5 0 deg)")),
        ("oklch(0.5 0 20dég)", bad_color("oklch(0.5 0 20dég)")),
        ("1e999", bad_number("1e999")),
        ("1.2.3", bad_number("1.2.3")),
        ("-", bad_number("-")),
        ("1e", bad_number("1e")),
        ("2e*3", bad_number("2e")),
        ("{}", bad_reference("{}")),
        ("{color.up", bad_reference("{color.up")),
        ("{a{b}}", bad_reference("{a")),
        ("below({})", bad_reference("{}")),
    ];
    for (text, error) in cases {
        assert_eq!(Value::parse(text), Err(error), "{text}");
    }
}

#[test]
fn value_errors_explain_themselves() {
    let cases = [
        (ValueError::UnexpectedEnd, "the value ends early"),
        (ValueError::Unexpected(2), "unexpected text at byte 3"),
        (
            ValueError::BadNumber("1e".to_owned()),
            "`1e` isn't a number",
        ),
        (
            ValueError::BadColor("#000".to_owned()),
            "`#000` isn't a colour such as \"#131722\"",
        ),
        (
            ValueError::BadReference("{}".to_owned()),
            "`{}` isn't a reference such as {color.up}",
        ),
        (ValueError::TooDeep, "functions nest more than 32 deep"),
        (
            ValueError::BadFamily("{a".to_owned()),
            "`{a` isn't a font family such as Inter or ui",
        ),
        (
            ValueError::BadDash("4 x".to_owned()),
            "`4 x` isn't a dash such as \"4 3\" or \"none\"",
        ),
        (
            ValueError::TooLong(1025),
            "the value is 1025 bytes long, more than 1024",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}

#[test]
fn numbers_are_finite_decimals() {
    let read = super::read_number;
    assert_eq!(read("1.25"), Some(1.25), "a decimal");
    assert_eq!(read("-2e2"), Some(-200.0), "an exponent");
    for text in [
        "inf", "-inf", "NaN", "infinity", "1e400", "", "0x10", "1_000",
    ] {
        assert_eq!(read(text), None, "{text}");
    }
    let text = "9".repeat(400);
    assert_eq!(read(&text), None, "too large for f64");
}

#[test]
fn numbers_that_are_not_finite_make_no_value() {
    for number in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            Value::try_from(number),
            Err(ValueError::BadNumber(number.to_string())),
            "{number}"
        );
    }
}

/// `alpha(` nested `depth` times around `{a}`.
fn nested(depth: usize) -> String {
    let mut text = "alpha(".repeat(depth);
    text.push_str("{a}");
    text.push_str(&", 1)".repeat(depth));
    text
}

#[test]
fn calls_nest_at_most_32_deep() {
    assert_eq!(Value::MAX_DEPTH, 32, "the limit");
    assert!(Value::parse(&nested(32)).is_ok(), "32 deep");
    assert_eq!(
        Value::parse(&nested(33)),
        Err(ValueError::TooDeep),
        "33 deep"
    );
    let siblings = alloc::format!("mix({}, {}, 0.5)", nested(31), nested(31));
    assert!(
        Value::parse(&siblings).is_ok(),
        "depth isn't a count of calls"
    );
    let below = alloc::format!("{} * below({{a}})", nested(32));
    assert!(Value::parse(&below).is_ok(), "below and oklch don't nest");
    // Far more than a stack could take, refused by its length before the parser recurses.
    let deep = nested(2_000);
    assert_eq!(
        Value::parse(&deep),
        Err(ValueError::TooLong(deep.len())),
        "2,000 deep"
    );
}

#[test]
fn values_are_at_most_1_kib() {
    assert_eq!(Value::MAX_LENGTH, 1024, "the limit");
    let longest = alloc::format!("{{{}}}", "a".repeat(1022));
    assert_eq!(longest.len(), 1024, "the longest");
    assert!(Value::parse(&longest).is_ok(), "1,024 bytes");
    let longer = alloc::format!("{{{}}}", "a".repeat(1023));
    assert_eq!(
        Value::parse(&longer),
        Err(ValueError::TooLong(1025)),
        "1,025 bytes"
    );
    let padded = alloc::format!("  {longest}  ");
    assert!(Value::parse(&padded).is_ok(), "spaces around don't count");
}

fn font(text: &str) -> Result<Vec<FontPart>, ValueError> {
    match Value::parse_for(Kind::Font, text)?.form {
        Form::Font(parts) => Ok(parts),
        form @ (Form::Product(_) | Form::Dash(_)) => panic!("{text} parsed as {form:?}"),
    }
}

fn family(name: &str) -> FontPart {
    FontPart::Family(name.to_owned())
}

#[test]
fn fonts_parse_into_families_and_fonts() {
    assert_eq!(
        font("  Source Serif 4 ,{font.ui},below( {font.ui} ) ,mono "),
        Ok(vec![
            family("Source Serif 4"),
            FontPart::Font(reference("font.ui")),
            FontPart::Font(Term::Below("font.ui".to_owned())),
            family("mono"),
        ]),
    );
    let written = "Charter,  {font.ui}";
    assert_eq!(
        Value::parse_for(Kind::Font, written).unwrap().to_string(),
        written,
        "a font writes as it was read"
    );
}

#[test]
fn bad_fonts_are_refused() {
    let bad_family = |text: &str| ValueError::BadFamily(text.to_owned());
    let cases = [
        ("", bad_family("")),
        ("Inter,", bad_family("")),
        ("Inter, , ui", bad_family("")),
        ("\"Inter\"", bad_family("\"Inter\"")),
        ("In}ter", bad_family("In}ter")),
        ("In'ter", bad_family("In'ter")),
        ("Inter)", bad_family("Inter)")),
        ("In\tter", bad_family("In\tter")),
        ("mix(#000000, #ffffff, 0.5)", bad_family("mix(#000000")),
        ("Inter, mix(#000000)", bad_family("mix(#000000)")),
        (
            "Inter, {font.ui",
            ValueError::BadReference("{font.ui".to_owned()),
        ),
        ("Inter,  {font.ui} x", ValueError::Unexpected(18)),
        ("Inter, below({font.ui}) x", ValueError::Unexpected(24)),
        ("Inter, below(", ValueError::UnexpectedEnd),
    ];
    for (text, error) in cases {
        assert_eq!(font(text), Err(error), "{text}");
    }
    let long = "a".repeat(Value::MAX_LENGTH + 1);
    assert_eq!(font(&long), Err(ValueError::TooLong(1025)), "too long");
}

fn dash(text: &str) -> Result<Form, ValueError> {
    Value::parse_for(Kind::Dash, text).map(|value| value.form)
}

#[test]
fn dashes_parse_into_lengths_or_references() {
    let cases = [
        ("none", Form::Dash(vec![])),
        (" 4  3 ", Form::Dash(vec![4.0, 3.0])),
        ("-1 0.5 1e1", Form::Dash(vec![-1.0, 0.5, 10.0])),
        ("{dash.grid}", Form::Product(vec![reference("dash.grid")])),
        (
            "below({dash.grid})",
            Form::Product(vec![Term::Below("dash.grid".to_owned())]),
        ),
    ];
    for (text, form) in cases {
        assert_eq!(dash(text), Ok(form), "{text}");
    }
    assert_eq!(
        Value::parse_for(Kind::Dash, " 4  3 ").unwrap().to_string(),
        "4  3",
        "a dash writes as it was read, trimmed"
    );
}

#[test]
fn bad_dashes_are_refused() {
    let cases = [
        ("", ValueError::UnexpectedEnd),
        ("4 x", ValueError::BadDash("4 x".to_owned())),
        ("4,3", ValueError::BadDash("4,3".to_owned())),
        ("None", ValueError::BadDash("None".to_owned())),
        (
            "{dash.grid",
            ValueError::BadReference("{dash.grid".to_owned()),
        ),
        ("below({dash.grid}) 2", ValueError::Unexpected(19)),
    ];
    for (text, error) in cases {
        assert_eq!(dash(text), Err(error), "{text}");
    }
    let long = "1 ".repeat(Value::MAX_LENGTH);
    assert_eq!(
        dash(&long),
        Err(ValueError::TooLong(2 * Value::MAX_LENGTH - 1)),
        "too long"
    );
}

#[test]
fn other_kinds_parse_as_products() {
    for kind in [
        Kind::Color,
        Kind::Length,
        Kind::Duration,
        Kind::Number,
        Kind::Weight,
    ] {
        assert_eq!(
            Value::parse_for(kind, " 2 * {knob.weight} "),
            Value::parse("2 * {knob.weight}"),
            "{kind:?}"
        );
    }
}
