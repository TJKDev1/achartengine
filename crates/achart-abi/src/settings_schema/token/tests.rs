use achart_draw::Color;
use achart_draw::theme::{ColorToken, DashToken};
use alloc::format;
use alloc::string::String;
use alloc::vec;

use super::{OVERFLOW_HALFWAY, valid_colour, valid_colour_runtime, valid_line_style, valid_oklch};
use crate::settings_schema::{
    InvalidSetting, InvalidSettings, LineStyle, Problem, SettingsSchema, StaticField, StaticGroup,
    StaticPreset, StaticSettingsSchema, StaticValue, StyleGroups, ToSchema, check_plugin_settings,
    check_static, check_static_for, encode_static, encode_static_for, static_len,
};
use crate::{DecodeError, Settings};

const OKLCH_CASES: [(&str, bool, &str); 36] = [
    ("oklch(0.62 0.15 160)", true, "plain oklch"),
    ("oklch(0.62 0.15 160 / 0.5)", true, "with alpha"),
    ("OKLCH(62% 37.5% 160DEG / 50%)", true, "uppercase and units"),
    ("oklch(none none none / none)", true, "all none"),
    ("oklch(NONE .5 5. / +0.25)", true, "dots and sign"),
    ("oklch(\t0.5\n0.1\r180\x0C/\t0.5\n)", true, "ascii ws"),
    (
        "oklch(1e-350 -0.005 1.5e2 / 1e-1000000000000000)",
        true,
        "underflow and scientific",
    ),
    ("oklch(0.5 0.1 1.8e+2)", true, "positive exponent sign"),
    ("oklch(0e999999999 0.000e999999 0)", true, "zero big exp"),
    ("oklch(1.7976931348623157e308 0 0)", true, "f64::MAX"),
    ("oklch(1.7976931348623158e308 0 0)", true, "below halfway"),
    ("oklch(1.7976931348623159e308 0 0)", false, "above halfway"),
    ("oklch(1e309 0 0)", false, "overflow exponent 309"),
    ("oklch(0.01e311 0 0)", false, "leading zeros overflow"),
    ("oklch(1e+100000000000000000000 0 0)", false, "clamped exp"),
    ("oklch(0.5 0.1 180 / 1e309)", false, "alpha overflow"),
    ("oklch(0.5 0.1 1e309deg)", false, "hue overflow"),
    ("oklch(NaN 0 0)", false, "NaN"),
    ("oklch(inf 0 0)", false, "inf"),
    ("oklch(-inf 0 0)", false, "-inf"),
    ("oklch(0.5 0.1)", false, "too few components"),
    ("oklch(0.5 0.1 180 0.5)", false, "four components no slash"),
    ("oklch(0.5 0.1 180 /)", false, "empty alpha"),
    ("oklch(0.5 0.1 180 / 0.5 / 0.5)", false, "two slashes"),
    ("oklch(0.5 0.1 180 / 0.5 0.5)", false, "two alpha tokens"),
    ("oklch(0.5, 0.1, 180)", false, "commas"),
    ("oklch(none% 0 0)", false, "none with percent"),
    ("oklch(0 0 nonedeg)", false, "none with deg"),
    ("oklch(. 0 0)", false, "bare dot"),
    ("oklch(1e 0 0)", false, "empty exponent"),
    ("oklch(1e+ 0 0)", false, "sign-only exponent"),
    ("oklch(1.2.3 0 0)", false, "two dots"),
    ("oklch(0.5 0.1 180) ", false, "trailing space"),
    (" oklch(0.5 0.1 180)", false, "leading space"),
    ("oklch(0.5\u{00a0}0.1 180)", false, "non-ascii whitespace"),
    ("rgb(0 0 0)", false, "wrong function name"),
];

#[test]
fn valid_oklch_matches_draw_color_parse() {
    for (text, expected, case) in OKLCH_CASES {
        assert_eq!(valid_oklch(text), expected, "valid_oklch: {case}");
        assert_eq!(
            valid_colour_runtime(text, None),
            expected,
            "valid_colour_runtime: {case}"
        );
        assert_eq!(
            Color::parse(text).is_some(),
            expected,
            "Color::parse parity: {case}"
        );
    }
    assert!(
        !valid_oklch("oklch(0.5 0.1 180"),
        "missing closing parenthesis"
    );
}

#[test]
fn valid_oklch_matches_exact_f64_overflow_halfway_tie() {
    let halfway_str = core::str::from_utf8(OVERFLOW_HALFWAY).unwrap();
    let mut below_bytes = OVERFLOW_HALFWAY.to_vec();
    *below_bytes.last_mut().unwrap() = b'1';
    let below_str = core::str::from_utf8(&below_bytes).unwrap();
    let cases = [
        (format!("oklch({halfway_str} 0 0)"), false, "exact halfway"),
        (format!("oklch({below_str} 0 0)"), true, "one below halfway"),
        (
            format!("oklch({below_str}.999999999999 0 0)"),
            true,
            "below halfway with fractional 9s",
        ),
        (
            format!("oklch({halfway_str}.0000001 0 0)"),
            false,
            "above halfway with fraction",
        ),
        (format!("oklch(-{halfway_str} 0 0)"), false, "neg halfway"),
        (format!("oklch(-{below_str} 0 0)"), true, "neg below"),
    ];
    for (text, expected, case) in cases {
        assert_eq!(valid_oklch(&text), expected, "valid_oklch: {case}");
        assert_eq!(
            Color::parse(&text).is_some(),
            expected,
            "Color::parse parity: {case}"
        );
    }
}

#[test]
fn engine_colour_and_dash_tokens_keep_to_their_kind_and_refuse_host_only() {
    for token in ColorToken::ALL {
        let wrapped = format!("{{{}}}", token.name());
        assert_eq!(
            valid_colour(&wrapped, Some("acme.rsi")),
            !token.is_host_only(),
            "colour token {wrapped}"
        );
        assert_eq!(
            valid_colour_runtime(&wrapped, Some("acme.rsi")),
            !token.is_host_only(),
            "runtime colour token {wrapped}"
        );
        assert!(
            !valid_line_style(&wrapped, Some("acme.rsi")),
            "colour token refused in line style: {wrapped}"
        );
    }
    for token in DashToken::ALL {
        let wrapped = format!("{{{}}}", token.name());
        assert!(
            valid_line_style(&wrapped, Some("acme.rsi")),
            "dash token {wrapped}"
        );
        assert!(
            !valid_colour(&wrapped, Some("acme.rsi")),
            "dash token refused in colour: {wrapped}"
        );
        assert!(
            !valid_colour_runtime(&wrapped, Some("acme.rsi")),
            "runtime dash token refused in colour: {wrapped}"
        );
    }
}

const TOKEN_CASES: [(&str, Option<&str>, bool, bool, &str); 27] = [
    ("#ff8800", None, true, false, "hex6"),
    ("#ff880080", None, true, false, "hex8"),
    ("oklch(0.6 0.15 240)", None, true, false, "oklch"),
    ("solid", None, false, true, "solid"),
    ("dashed", None, false, true, "dashed"),
    ("dotted", None, false, true, "dotted"),
    ("{color.series-2}", None, true, false, "engine colour token"),
    ("{dash.series-2}", None, false, true, "engine dash token"),
    ("{color.live}", Some("acme.rsi"), false, false, "live"),
    ("{color.paper}", Some("acme.rsi"), false, false, "paper"),
    ("{color.surface}", Some("acme.rsi"), false, false, "renamed"),
    ("{color.unknown}", Some("acme.rsi"), false, false, "unknown"),
    ("{dash.series-9}", Some("acme.rsi"), false, false, "dash 9"),
    ("{size.line-width}", Some("acme.rsi"), false, false, "len"),
    ("{font.ui}", Some("acme.rsi"), false, false, "font"),
    ("{weight.text}", Some("acme.rsi"), false, false, "weight"),
    ("{motion.fast}", Some("acme.rsi"), false, false, "motion"),
    ("{knob.contrast}", Some("acme.rsi"), false, false, "knob"),
    ("{surface}", Some("acme.rsi"), false, false, "surface"),
    ("{surface+1}", Some("acme.rsi"), false, false, "surface+1"),
    (
        "{plugin/acme.rsi/overbought}",
        Some("acme.rsi"),
        true,
        true,
        "own plugin token",
    ),
    (
        "{plugin/acme.rsi/overbought}",
        None,
        false,
        false,
        "plugin token without plugin id",
    ),
    (
        "{plugin/other.rsi/overbought}",
        Some("acme.rsi"),
        false,
        false,
        "another plugin token",
    ),
    (
        "{plugin/acme.rsi.extra/tok}",
        Some("acme.rsi"),
        false,
        false,
        "prefix-spoofed plugin",
    ),
    (
        "{plugin/acme.rsi/}",
        Some("acme.rsi"),
        false,
        false,
        "empty plugin token name",
    ),
    (
        "{plugin/acme.rsi/UPPER}",
        Some("acme.rsi"),
        false,
        false,
        "uppercase plugin token",
    ),
    (
        "{plugin/acme.rsi/a/b}",
        Some("acme.rsi"),
        false,
        false,
        "extra slash in plugin token",
    ),
];

#[test]
fn token_rules_check_plugin_ownership_and_syntax() {
    for (value, plugin, colour_ok, style_ok, case) in TOKEN_CASES {
        assert_eq!(valid_colour(value, plugin), colour_ok, "colour: {case}");
        assert_eq!(
            valid_colour_runtime(value, plugin),
            colour_ok,
            "runtime colour: {case}"
        );
        assert_eq!(valid_line_style(value, plugin), style_ok, "style: {case}");
    }
    let long_token = format!("{{plugin/acme.rsi/{}}}", "a".repeat(65));
    let extras = [
        (long_token.as_str(), Some("acme.rsi"), "past 64 bytes"),
        ("{plugin/acme.rsi/tok}", Some("BAD"), "invalid plugin id"),
        ("{plugin//tok}", Some(""), "empty plugin id"),
        ("color.series-2", None, "unbraced engine token"),
        ("plugin/acme.rsi/tok", Some("acme.rsi"), "unbraced plugin"),
        ("{}", Some("acme.rsi"), "empty braces"),
    ];
    for (value, plugin, case) in extras {
        assert!(!valid_colour(value, plugin), "colour refused: {case}");
        assert!(
            !valid_colour_runtime(value, plugin),
            "runtime colour refused: {case}"
        );
        assert!(!valid_line_style(value, plugin), "style refused: {case}");
    }
}

const ENGINE_TOKEN_SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[
    StaticGroup::inputs(
        "Inputs",
        &[
            StaticField::colour("col", "Colour", "oklch(0.62 0.15 160 / 0.8)"),
            StaticField::line_style_token("dash", "Dash", "{dash.series-2}"),
        ],
    ),
    StaticGroup::style(
        "Style",
        &[
            StaticField::colour("line", "Line", "{color.series-2}"),
            StaticField::line_style("solid", "Solid", LineStyle::Solid),
        ],
    ),
])
.with_presets(&[StaticPreset::new(
    "themed",
    "Themed",
    &[
        ("col", StaticValue::Str("{color.up}")),
        ("dash", StaticValue::Str("{dash.series-5}")),
    ],
)]);

const PLUGIN_TOKEN_SCHEMA: StaticSettingsSchema =
    StaticSettingsSchema::new(&[StaticGroup::inputs(
        "Inputs",
        &[
            StaticField::colour("col", "Colour", "{plugin/acme.rsi/overbought}"),
            StaticField::line_style_token("dash", "Dash", "{plugin/acme.rsi/band-dash}"),
        ],
    )])
    .with_presets(&[StaticPreset::new(
        "alt",
        "Alt",
        &[
            ("col", StaticValue::Str("{plugin/acme.rsi/oversold}")),
            ("dash", StaticValue::Str("{plugin/acme.rsi/alt-dash}")),
        ],
    )]);

const BAD_PRESET_SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[StaticField::colour("col", "Colour", "{color.line}")],
)])
.with_presets(&[StaticPreset::new(
    "stolen",
    "Stolen",
    &[("col", StaticValue::Str("{plugin/other.rsi/overbought}"))],
)]);

const BAD_DASH_SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
    "Style",
    &[StaticField::line_style_token(
        "dash",
        "Dash",
        "{color.line}",
    )],
)]);

#[test]
fn engine_token_and_oklch_defaults_round_trip_and_check() {
    const LEN: usize = static_len(&ENGINE_TOKEN_SCHEMA);
    const BYTES: [u8; LEN] = match encode_static(&ENGINE_TOKEN_SCHEMA) {
        Ok(bytes) => bytes,
        Err(_) => panic!("valid engine token schema encodes"),
    };
    assert_eq!(check_static(&ENGINE_TOKEN_SCHEMA), Ok(()), "valid");
    let decoded = SettingsSchema::decode(&BYTES, StyleGroups::Allowed).unwrap();
    assert_eq!(
        decoded,
        ENGINE_TOKEN_SCHEMA.to_schema(),
        "round-trip matches"
    );
    assert_eq!(decoded.check(&decoded.defaults()), Ok(()), "defaults fit");
    assert_eq!(
        check_static(&BAD_DASH_SCHEMA),
        Err("a line style's default must be `solid`, `dashed`, `dotted` or a dash token"),
        "colour token in line style default is refused"
    );
}

#[test]
fn plugin_token_schemas_require_matching_plugin_id_at_compile_time() {
    let bad_colour = Err("a colour's default must be a colour or a colour token");
    assert_eq!(check_static(&PLUGIN_TOKEN_SCHEMA), bad_colour, "no plugin");
    assert_eq!(
        check_static_for(&PLUGIN_TOKEN_SCHEMA, "other.rsi"),
        bad_colour,
        "other plugin"
    );
    assert_eq!(
        check_static_for(&PLUGIN_TOKEN_SCHEMA, "acme.rsi"),
        Ok(()),
        "own plugin"
    );
    assert_eq!(
        check_plugin_settings(&PLUGIN_TOKEN_SCHEMA, "acme.rsi", StyleGroups::Allowed, &[]),
        Ok(()),
        "check_plugin_settings"
    );
    assert_eq!(
        check_static_for(&BAD_PRESET_SCHEMA, "acme.rsi"),
        Err("each preset value must fit its field"),
        "stolen plugin token in preset"
    );
}

#[test]
fn plugin_token_schemas_require_matching_plugin_id_at_runtime() {
    const LEN: usize = static_len(&PLUGIN_TOKEN_SCHEMA);
    const BYTES: [u8; LEN] = match encode_static_for(&PLUGIN_TOKEN_SCHEMA, Some("acme.rsi")) {
        Ok(bytes) => bytes,
        Err(_) => panic!("own plugin token schema encodes"),
    };
    assert!(
        matches!(
            SettingsSchema::decode(&BYTES, StyleGroups::Allowed),
            Err(DecodeError::Malformed { .. })
        ),
        "decode without plugin refuses plugin token"
    );
    assert!(
        matches!(
            SettingsSchema::decode_for(&BYTES, StyleGroups::Allowed, Some("other.rsi")),
            Err(DecodeError::Malformed { .. })
        ),
        "decode for other plugin refuses plugin token"
    );
    let decoded =
        SettingsSchema::decode_for(&BYTES, StyleGroups::Allowed, Some("acme.rsi")).unwrap();
    assert_eq!(decoded, PLUGIN_TOKEN_SCHEMA.to_schema(), "decoded matches");
    assert_eq!(
        decoded.check_for(&decoded.defaults(), Some("acme.rsi")),
        Ok(()),
        "own plugin accepts defaults"
    );
    let both_bad = Err(InvalidSettings {
        invalid: vec![
            InvalidSetting {
                name: String::from("col"),
                problem: Problem::NotAColour,
            },
            InvalidSetting {
                name: String::from("dash"),
                problem: Problem::NotALineStyle,
            },
        ],
    });
    assert_eq!(
        decoded.check(&decoded.defaults()),
        both_bad,
        "check without plugin refuses"
    );
    assert_eq!(
        decoded.check_for(&decoded.defaults(), Some("other.rsi")),
        both_bad,
        "check for other plugin refuses"
    );
    let bad_values = Settings::new()
        .with("col", "{color.live}")
        .with("dash", "{dash.series-9}");
    assert_eq!(
        decoded.check_for(&bad_values, Some("acme.rsi")),
        both_bad,
        "host-only colour and unknown dash refused"
    );
}
