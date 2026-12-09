use super::{
    KeyForm, MacAlgorithm, MessagePart, SecretPlace, SecretUse, Signature, SignatureEncoding,
    read_uses, write_uses,
};
use crate::DecodeError;
use crate::read::Reader;
use crate::write::Writer;
use alloc::vec::Vec;

fn encode(uses: &[SecretUse<'_>]) -> Vec<u8> {
    let mut writer = Writer::new();
    write_uses(&mut writer, uses);
    writer.finish().unwrap()
}

fn decode(bytes: &[u8]) -> Result<Vec<SecretUse<'_>>, DecodeError> {
    let mut reader = Reader::new(bytes);
    let uses = read_uses(&mut reader)?;
    reader.end()?;
    Ok(uses)
}

fn signature(
    key_form: KeyForm,
    algorithm: MacAlgorithm,
    encoding: SignatureEncoding,
) -> SecretUse<'static> {
    SecretUse::Sign(Signature {
        key: "api-secret",
        key_form,
        algorithm,
        message: alloc::vec![MessagePart::Bytes(b"GET/v1"), MessagePart::Token("api-key")],
        encoding,
        place: SecretPlace::Header("x-sign"),
    })
}

/// A use of each place, key form, algorithm and encoding.
fn uses() -> Vec<SecretUse<'static>> {
    let places = [
        SecretPlace::Header("x-api-key"),
        SecretPlace::Query("apikey"),
        SecretPlace::Marker("$KEY"),
    ];
    places
        .map(|place| SecretUse::Insert {
            secret: "api-key",
            place,
        })
        .into_iter()
        .chain(
            KeyForm::ALL
                .map(|form| signature(form, MacAlgorithm::HmacSha256, SignatureEncoding::Base64)),
        )
        .chain(
            MacAlgorithm::ALL
                .map(|algorithm| signature(KeyForm::Utf8, algorithm, SignatureEncoding::LowerHex)),
        )
        .chain(
            SignatureEncoding::ALL
                .map(|encoding| signature(KeyForm::Utf8, MacAlgorithm::HmacSha512, encoding)),
        )
        .chain([SecretUse::Sign(Signature {
            key: "",
            key_form: KeyForm::Utf8,
            algorithm: MacAlgorithm::HmacSha256,
            message: Vec::new(),
            encoding: SignatureEncoding::UpperHex,
            place: SecretPlace::Marker(""),
        })])
        .collect()
}

#[test]
fn uses_round_trip() {
    for secret_use in uses() {
        let one = [secret_use];
        assert_eq!(decode(&encode(&one)), Ok(one.to_vec()), "{one:?}");
    }
    let all = uses();
    assert_eq!(decode(&encode(&all)), Ok(all), "every use in one list");
    assert_eq!(decode(&encode(&[])), Ok(Vec::new()), "no uses");
}

#[test]
fn every_truncated_list_is_an_error() {
    let bytes = encode(&uses());
    for len in 0..bytes.len() {
        assert!(decode(&bytes[..len]).is_err(), "{len} bytes");
    }
}

#[test]
fn the_layout_is_fixed() {
    let insert = SecretUse::Insert {
        secret: "k",
        place: SecretPlace::Query("q"),
    };
    assert_eq!(
        encode(&[insert]),
        [0x91, 0x93, 0, 0xa1, b'k', 0x92, 1, 0xa1, b'q'],
        "a list of one insert: tag, secret, place"
    );
    let sign = SecretUse::Sign(Signature {
        key: "s",
        key_form: KeyForm::Base64,
        algorithm: MacAlgorithm::HmacSha512,
        message: alloc::vec![MessagePart::Bytes(&[7]), MessagePart::Token("t")],
        encoding: SignatureEncoding::Base64,
        place: SecretPlace::Marker("m"),
    });
    assert_eq!(
        encode(&[sign]),
        [
            0x91, 0x97, 1, 0xa1, b's', 1, 1, 0x92, 0x92, 0, 0xc4, 1, 7, 0x92, 1, 0xa1, b't', 2,
            0x92, 2, 0xa1, b'm'
        ],
        "a list of one signature: tag, key, form, algorithm, message, encoding, place"
    );
    let places = [
        (SecretPlace::Header("h"), 0),
        (SecretPlace::Query("h"), 1),
        (SecretPlace::Marker("h"), 2),
    ];
    for (place, tag) in places {
        let bytes = encode(&[SecretUse::Insert { secret: "", place }]);
        assert_eq!(bytes[5], tag, "{place:?}");
    }
}

#[test]
fn the_tags_of_forms_algorithms_and_encodings_are_fixed() {
    // In a list of one signature with an empty key, the key form is byte 4, the algorithm
    // byte 5, and with an empty message the encoding is byte 7.
    let byte_of = |secret_use: SecretUse<'_>, at: usize| encode(&[secret_use])[at];
    let empty = |key_form, algorithm, encoding| {
        SecretUse::Sign(Signature {
            key: "",
            key_form,
            algorithm,
            message: Vec::new(),
            encoding,
            place: SecretPlace::Header(""),
        })
    };
    let (sha256, sha512) = (MacAlgorithm::HmacSha256, MacAlgorithm::HmacSha512);
    let hex = SignatureEncoding::LowerHex;
    assert_eq!(
        KeyForm::ALL.map(|form| byte_of(empty(form, sha256, hex), 4)),
        [0, 1],
        "UTF-8, base64"
    );
    assert_eq!(
        MacAlgorithm::ALL.map(|algorithm| byte_of(empty(KeyForm::Utf8, algorithm, hex), 5)),
        [0, 1],
        "HMAC-SHA256, HMAC-SHA512"
    );
    assert_eq!(
        SignatureEncoding::ALL.map(|encoding| byte_of(empty(KeyForm::Utf8, sha512, encoding), 7)),
        [0, 1, 2],
        "lower-case hex, upper-case hex, base64"
    );
}

#[test]
fn a_malformed_insert_is_refused_where_it_is() {
    const USE: &str = "a secret use: [0, secret, place] or [1, key, form, algorithm, message, \
                       encoding, place]";
    for (bytes, expected, at) in [
        (&[0xa0][..], "secret uses: an array", 0),
        (&[0x91, 0x92, 0, 0xa0], USE, 1),
        (&[0x91, 0x93, 2, 0xa0, 0x92, 0, 0xa0], USE, 1),
        (&[0x91, 0x93, 1, 0xa0, 0x92, 0, 0xa0], USE, 1),
        (
            &[0x91, 0x93, 0, 0, 0x92, 0, 0xa0],
            "a secret's name: a str",
            3,
        ),
        (
            &[0x91, 0x93, 0, 0xa0, 0x92, 3, 0xa0],
            "a secret's place: [0 to 2, str]",
            5,
        ),
        (
            &[0x91, 0x93, 0, 0xa0, 0x93, 0, 0xa0, 0],
            "a secret's place: [0 to 2, str]",
            4,
        ),
        (
            &[0x91, 0x93, 0, 0xa0, 0x92, 0, 0],
            "a place's name: a str",
            6,
        ),
    ] {
        assert_eq!(
            decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{bytes:x?}"
        );
    }
}

#[test]
fn a_malformed_signature_is_refused_where_it_is() {
    for (bytes, expected, at) in [
        (
            &[0x91, 0x97, 1, 0, 0, 0, 0x90, 0, 0x92, 0, 0xa0][..],
            "a signing key's name: a str",
            3,
        ),
        (
            &[0x91, 0x97, 1, 0xa0, 2, 0, 0x90, 0, 0x92, 0, 0xa0],
            "a key form: 0 or 1",
            4,
        ),
        (
            &[0x91, 0x97, 1, 0xa0, 0, 2, 0x90, 0, 0x92, 0, 0xa0],
            "an HMAC algorithm: 0 or 1",
            5,
        ),
        (
            &[0x91, 0x97, 1, 0xa0, 0, 0, 0xa0, 0, 0x92, 0, 0xa0],
            "a message to sign: an array",
            6,
        ),
        (
            &[
                0x91, 0x97, 1, 0xa0, 0, 0, 0x91, 0x92, 2, 0xa0, 0, 0x92, 0, 0xa0,
            ],
            "a message part: [0, bin] or [1, str]",
            8,
        ),
        (
            &[0x91, 0x97, 1, 0xa0, 0, 0, 0x91, 0x91, 0, 0, 0x92, 0, 0xa0],
            "a message part: [0, bin] or [1, str]",
            7,
        ),
        (
            &[
                0x91, 0x97, 1, 0xa0, 0, 0, 0x91, 0x92, 0, 0xa0, 0, 0x92, 0, 0xa0,
            ],
            "a message's bytes: a bin",
            9,
        ),
        (
            &[
                0x91, 0x97, 1, 0xa0, 0, 0, 0x91, 0x92, 1, 0xc4, 0, 0, 0x92, 0, 0xa0,
            ],
            "a token's name: a str",
            9,
        ),
        (
            &[0x91, 0x97, 1, 0xa0, 0, 0, 0x90, 3, 0x92, 0, 0xa0],
            "a signature encoding: 0 to 2",
            7,
        ),
    ] {
        assert_eq!(
            decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{bytes:x?}"
        );
    }
}
