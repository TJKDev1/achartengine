use alloc::vec;

use super::Reader;
use crate::DecodeError;

#[test]
fn a_claimed_length_reserves_no_more_than_the_bytes_left() {
    let bytes = [0; 16];
    let reader = Reader::new(&bytes);
    // 16 bytes hold two u64s, whatever length the message claims.
    let capacity = reader.vec_for::<u64>(1_000_000).capacity();
    assert!((2..1_000_000).contains(&capacity), "{capacity}");
    assert!(reader.vec_for::<u64>(1).capacity() >= 1);
    // Sizing room for a zero-sized type mustn't divide by zero.
    assert_eq!(reader.vec_for::<()>(5).capacity(), usize::MAX);
    assert_eq!(
        reader.vec_for_min_bytes::<u8>(1_000_000, 0).capacity(),
        16,
        "min_bytes of 0 clamps to 1 and caps at remaining bytes"
    );
    let capped = Reader::new(&[0; 100])
        .vec_for_min_bytes::<[u8; 32]>(1_000_000, 20)
        .capacity();
    assert_eq!(capped, 5, "100 bytes at 20 bytes/item caps at 5 items");
}

#[test]
fn array_decodes_every_header_and_rejects_bad_bytes() {
    let cases: [(&[u8], Result<usize, DecodeError>, &str); 9] = [
        (&[0x90], Ok(0), "empty fixarray"),
        (&[0x9f], Ok(15), "max fixarray"),
        (&[0xdc, 0x00, 0x10], Ok(16), "array16"),
        (&[0xdd, 0x00, 0x01, 0x00, 0x00], Ok(65_536), "array32"),
        (
            &[],
            Err(DecodeError::Malformed {
                expected: "a",
                at: 0,
            }),
            "empty",
        ),
        (
            &[0xdc, 0x00],
            Err(DecodeError::Malformed {
                expected: "a",
                at: 0,
            }),
            "truncated array16",
        ),
        (
            &[0xdd, 0x00, 0x01, 0x00],
            Err(DecodeError::Malformed {
                expected: "a",
                at: 0,
            }),
            "truncated array32",
        ),
        (
            &[0x80],
            Err(DecodeError::Malformed {
                expected: "a",
                at: 0,
            }),
            "fixmap is not an array",
        ),
        (
            &[0xc0],
            Err(DecodeError::Malformed {
                expected: "a",
                at: 0,
            }),
            "nil is not an array",
        ),
    ];
    for (bytes, expected, case) in cases {
        let mut reader = Reader::new(bytes);
        assert_eq!(reader.array("a"), expected, "{case}");
        if expected.is_ok() {
            assert_eq!(reader.end(), Ok(()), "{case}: consumed all bytes");
        }
    }
}

#[test]
fn uint_decodes_every_integer_encoding_and_rejects_invalid() {
    let valid: [(&[u8], u64, &str); 8] = [
        (&[0x00], 0, "zero fixpos"),
        (&[0x7f], 127, "max fixpos"),
        (&[0xcc, 0x80], 128, "u8"),
        (&[0xcd, 0x01, 0x00], 256, "u16"),
        (&[0xce, 0x00, 0x01, 0x00, 0x00], 65_536, "u32"),
        (&[0xcf, 0, 0, 0, 1, 0, 0, 0, 0], 1 << 32, "u64"),
        (&[0xd0, 0x07], 7, "non-negative i8"),
        (&[0xd1, 0x01, 0x02], 0x0102, "non-negative i16"),
    ];
    for (bytes, expected, case) in valid {
        let mut reader = Reader::new(bytes);
        assert_eq!(reader.uint("u"), Ok(expected), "{case}");
        assert_eq!(reader.end(), Ok(()), "{case}: consumed all bytes");
    }
    let bad: [(&[u8], &str); 6] = [
        (&[0xd0, 0xff], "negative i8"),
        (&[0xe0], "negative fixint"),
        (&[], "empty"),
        (&[0xcc], "truncated u8"),
        (&[0xcd, 0x01], "truncated u16"),
        (&[0xc0], "nil is not uint"),
    ];
    for (bytes, case) in bad {
        let mut reader = Reader::new(bytes);
        assert_eq!(
            reader.uint("u"),
            Err(DecodeError::Malformed {
                expected: "u",
                at: 0,
            }),
            "{case}"
        );
    }
}

#[test]
fn f32_canonicalizes_nan_and_rejects_short_or_wrong_marker() {
    let mut good = Reader::new(&[0xca, 0x3f, 0x80, 0x00, 0x00]);
    assert_eq!(
        good.f32("f").map(f32::to_bits),
        Ok(1.0_f32.to_bits()),
        "finite f32"
    );
    let mut non_canonical_nan = Reader::new(&[0xca, 0xff, 0xc0, 0x00, 0x01]);
    assert_eq!(
        non_canonical_nan.f32("f").map(f32::to_bits),
        Ok(f32::NAN.to_bits()),
        "NaN is canonicalized"
    );
    let mut short = Reader::new(&[0xca, 0x00, 0x00]);
    assert_eq!(
        short.f32("f"),
        Err(DecodeError::Malformed {
            expected: "f",
            at: 0
        }),
        "truncated f32"
    );
    let mut wrong = Reader::new(&[0xcb, 0, 0, 0, 0]);
    assert_eq!(
        wrong.f32("f"),
        Err(DecodeError::Malformed {
            expected: "f",
            at: 0
        }),
        "f64 marker is not f32"
    );
}

fn encode_f32(value: f32) -> [u8; 5] {
    let [b0, b1, b2, b3] = value.to_be_bytes();
    [0xca, b0, b1, b2, b3]
}

#[test]
fn point_and_rect_readers_handle_canonical_non_minimal_and_malformed_bytes() {
    let nan = [0xca, 0xff, 0xc0, 0x00, 0x01];

    let mut point = vec![0xdc, 0x00, 0x02];
    point.extend_from_slice(&encode_f32(1.5));
    point.extend_from_slice(&nan);
    let mut reader = Reader::new(&point);
    assert_eq!(
        reader.point_f32s("p").unwrap().map(f32::to_bits),
        [1.5_f32, f32::NAN].map(f32::to_bits),
        "non-minimal point decodes and canonicalizes NaN"
    );
    assert_eq!(reader.end(), Ok(()), "non-minimal point consumed");

    for (header, case) in [
        (&[0x94][..], "canonical rect"),
        (&[0xdc, 0, 4], "array16 rect"),
    ] {
        let mut bytes = header.to_vec();
        bytes.extend_from_slice(&encode_f32(1.0));
        bytes.extend_from_slice(&nan);
        bytes.extend_from_slice(&encode_f32(3.0));
        bytes.extend_from_slice(&encode_f32(4.0));
        let mut reader = Reader::new(&bytes);
        assert_eq!(
            reader.rect_f32s("r").unwrap().map(f32::to_bits),
            [1.0_f32, f32::NAN, 3.0, 4.0].map(f32::to_bits),
            "{case}"
        );
        assert_eq!(reader.end(), Ok(()), "{case} consumed");
    }

    let mut bad_rect = Reader::new(&[0x94, 0xca, 0, 0, 0, 0, 0xc0]);
    assert_eq!(
        bad_rect.rect_f32s("r"),
        Err(DecodeError::Malformed {
            expected: "r",
            at: 6,
        }),
        "malformed second f32 reports exact offset"
    );
}

#[test]
fn segment_reader_handles_canonical_and_non_minimal_bytes() {
    let nan = [0xca, 0xff, 0xc0, 0x00, 0x01];
    for (header, case) in [
        (&[0x92][..], "canonical segment"),
        (&[0xdc, 0x00, 0x02], "array16 segment"),
    ] {
        let mut bytes = header.to_vec();
        bytes.push(0x92);
        bytes.extend_from_slice(&encode_f32(1.0));
        bytes.extend_from_slice(&encode_f32(2.0));
        bytes.push(0x92);
        bytes.extend_from_slice(&encode_f32(3.0));
        bytes.extend_from_slice(&nan);
        let mut reader = Reader::new(&bytes);
        let seg = reader.segment_f32s().unwrap();
        assert_eq!(
            [seg[0].map(f32::to_bits), seg[1].map(f32::to_bits)],
            [
                [1.0_f32.to_bits(), 2.0_f32.to_bits()],
                [3.0_f32.to_bits(), f32::NAN.to_bits()],
            ],
            "{case}"
        );
        assert_eq!(reader.end(), Ok(()), "{case} consumed");
    }
}
