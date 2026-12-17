use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{Setting, Settings, SettingsCodec};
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
fn encoding_writes_every_nan_the_same() {
    let odd_nan = f64::from_bits(0x7ff8_0000_0000_0001);
    assert_eq!(
        Settings::new().with("x", odd_nan).encode(),
        Settings::new().with("x", f64::NAN).encode(),
        "a NaN's payload doesn't reach the bytes"
    );
}

#[test]
fn settings_codec_matches_rmp_across_all_widths() {
    let mut settings = Settings::new().with("b0", false).with("b1", true);
    let ints = [
        i64::MIN,
        -2_147_483_649,
        -2_147_483_648,
        -32_769,
        -32_768,
        -129,
        -128,
        -33,
        -32,
        -1,
        0,
        127,
        128,
        255,
        256,
        65_535,
        65_536,
        4_294_967_295,
        4_294_967_296,
        i64::MAX,
    ];
    for (index, value) in ints.into_iter().enumerate() {
        settings = settings.with(alloc::format!("i{index:02}"), value);
    }
    settings = settings
        .with("s0", "")
        .with("s31", "a".repeat(31))
        .with("s32", "b".repeat(32))
        .with("s256", "c".repeat(256))
        .with("f", 3.25_f64);
    let direct = settings.encode().unwrap();
    let mut writer = crate::write::Writer::new();
    super::write_settings(&mut writer, &settings);
    let via_rmp = writer.finish().unwrap();
    assert_eq!(direct, via_rmp, "encoded bytes must match rmp exactly");
    assert_eq!(
        Settings::decode(&direct),
        Ok(settings),
        "decoded settings must round-trip"
    );
}

#[test]
fn decoding_accepts_32_bit_map_and_string_headers() {
    // map32 (0xdf) with 1 entry, str32 (0xdb) key "k", str32 (0xdb) value "ok".
    let bytes = [
        0xdf, 0, 0, 0, 1, 0xdb, 0, 0, 0, 1, b'k', 0xdb, 0, 0, 0, 2, b'o', b'k',
    ];
    assert_eq!(
        Settings::decode(&bytes),
        Ok(Settings::new().with("k", "ok")),
        "map32 and str32 headers decode"
    );
}
