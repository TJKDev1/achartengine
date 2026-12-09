use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{Setting, SettingError, Settings};
use crate::DecodeError;

fn sma() -> Settings {
    Settings::new()
        .with("period", 20_i64)
        .with("column", "close")
}

#[test]
fn settings_survive_a_round_trip() {
    let settings = Settings::new()
        .with("on", true)
        .with("period", -3_i64)
        .with("big", i64::MAX)
        .with("start", 1.5)
        .with("column", String::from("close"));
    assert_eq!(
        Settings::decode(&settings.encode().unwrap()),
        Ok(settings),
        "every type comes back as it went in"
    );
}

#[test]
fn names_are_encoded_in_byte_order() {
    // {"column": "close", "period": 20}, in that order although `period` was set first.
    let mut expected = vec![0x82, 0xa6];
    expected.extend_from_slice(b"column");
    expected.push(0xa5);
    expected.extend_from_slice(b"close");
    expected.push(0xa6);
    expected.extend_from_slice(b"period");
    expected.push(20);
    assert_eq!(sma().encode().unwrap(), expected);
}

#[test]
fn decoding_takes_names_in_any_order() {
    let mut bytes = vec![0x82, 0xa6];
    bytes.extend_from_slice(b"period");
    bytes.push(20);
    bytes.push(0xa6);
    bytes.extend_from_slice(b"column");
    bytes.push(0xa5);
    bytes.extend_from_slice(b"close");
    assert_eq!(Settings::decode(&bytes), Ok(sma()));
}

#[test]
fn decoding_makes_every_nan_the_same() {
    // {"x": NaN} with a payload in the low bits.
    let mut bytes = vec![0x81, 0xa1, b'x', 0xcb];
    bytes.extend_from_slice(&0x7ff8_0000_0000_0001_u64.to_be_bytes());
    let Ok(settings) = Settings::decode(&bytes) else {
        panic!("a NaN decodes");
    };
    let Some(&Setting::F64(nan)) = settings.get("x") else {
        panic!("`x` is an f64");
    };
    assert_eq!(nan.to_bits(), f64::NAN.to_bits());
}

#[test]
fn decoding_refuses_what_isnt_a_map_of_settings() {
    let malformed = |expected, at| Err(DecodeError::Malformed { expected, at });
    let value = "a setting's value: a bool, an integer, an f64 or a str";
    let cases: [(&str, Vec<u8>, Result<Settings, DecodeError>); 7] = [
        ("an array", vec![0x90], malformed("settings: a map", 0)),
        (
            "a name that isn't a str",
            vec![0x81, 0x01, 0x01],
            malformed("a setting's name: a str", 1),
        ),
        (
            "a name used twice",
            vec![0x82, 0xa1, b'a', 0x01, 0xa1, b'a', 0x02],
            malformed("a setting's name: a str not used before", 4),
        ),
        ("nil", vec![0x81, 0xa1, b'a', 0xc0], malformed(value, 3)),
        (
            "an f32",
            vec![0x81, 0xa1, b'a', 0xca, 0, 0, 0, 0],
            malformed(value, 3),
        ),
        (
            "an integer past i64::MAX",
            vec![0x81, 0xa1, b'a', 0xcf, 0xff, 0, 0, 0, 0, 0, 0, 0],
            malformed(value, 3),
        ),
        ("no value", vec![0x81, 0xa1, b'a'], malformed(value, 3)),
    ];
    for (case, bytes, expected) in cases {
        assert_eq!(Settings::decode(&bytes), expected, "{case}");
    }
    assert_eq!(
        Settings::decode(&[0x80, 0x00]),
        Err(DecodeError::TrailingBytes { at: 1 }),
        "bytes after the map"
    );
}

#[test]
fn getters_return_values_of_their_type() {
    let settings = Settings::new()
        .with("on", true)
        .with("period", 20_i64)
        .with("start", 1.5)
        .with("column", "close");
    assert_eq!(settings.bool("on"), Ok(true));
    assert_eq!(settings.int("period"), Ok(20));
    assert_eq!(settings.f64("start"), Ok(1.5));
    assert_eq!(settings.str("column"), Ok("close"));
}

#[test]
fn getters_name_the_setting_that_is_missing_or_of_another_type() {
    let settings = Settings::new().with("x", "text").with("y", 1_i64);
    let message = |error: SettingError| error.to_string();
    let cases = [
        (
            settings.int("period").map(drop),
            "the setting `period` is missing",
        ),
        (
            settings.bool("x").map(drop),
            "the setting `x` must be a bool",
        ),
        (
            settings.int("x").map(drop),
            "the setting `x` must be an integer",
        ),
        (
            settings.f64("y").map(drop),
            "the setting `y` must be an f64",
        ),
        (settings.str("y").map(drop), "the setting `y` must be a str"),
    ];
    for (result, expected) in cases {
        assert_eq!(result.map_err(message), Err(expected.into()));
    }
}

#[test]
fn a_setting_error_becomes_a_plugins_error_string() {
    fn period(settings: &Settings) -> Result<i64, String> {
        Ok(settings.int("period")?)
    }
    assert_eq!(
        period(&Settings::new()),
        Err("the setting `period` is missing".into())
    );
}

#[test]
fn with_replaces_a_value() {
    let settings = Settings::new().with("a", 1_i64).with("a", 2_i64);
    assert_eq!(settings.get("a"), Some(&Setting::Int(2)));
    assert_eq!(Settings::new().get("a"), None, "nothing is set at first");
}

#[test]
fn encoding_writes_every_nan_the_same() {
    let odd_nan = f64::from_bits(0x7ff8_0000_0000_0001);
    assert_eq!(
        Settings::new().with("x", odd_nan).encode(),
        Settings::new().with("x", f64::NAN).encode(),
        "a NaN's payload doesn't reach the bytes"
    );
}

#[test]
fn iter_gives_every_setting_by_name() {
    let settings = sma();
    let names: Vec<(&str, &Setting)> = settings.iter().collect();
    assert_eq!(
        names,
        vec![
            ("column", &Setting::Str(String::from("close"))),
            ("period", &Setting::Int(20)),
        ],
        "every setting, in byte order of the names"
    );
}
