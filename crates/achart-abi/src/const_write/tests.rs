use alloc::vec::Vec;
use rmp::encode;

use super::ConstWriter;
use crate::read::Reader;

#[test]
fn the_const_writer_writes_uints_as_rmp_does() {
    for value in [
        0,
        0x7f,
        0x80,
        0xff,
        0x100,
        0xffff,
        0x1_0000,
        0xffff_ffff,
        0x1_0000_0000,
        u64::MAX,
    ] {
        let mut writer = ConstWriter::<16>::new();
        writer.uint(value);
        let mut expected = Vec::new();
        encode::write_uint(&mut expected, value).unwrap();
        assert_eq!(&writer.bytes[..writer.len], expected, "uint {value:#x}");
    }
}

#[test]
fn the_const_writer_writes_strs_as_rmp_does() {
    for len in [0, 31, 32, 0xff, 0x100, 0xffff, 0x1_0000] {
        let value = "x".repeat(len);
        let mut writer = ConstWriter::<0x1_0010>::new();
        writer.str(&value);
        let mut expected = Vec::new();
        encode::write_str(&mut expected, &value).unwrap();
        assert_eq!(writer.len, expected.len(), "str of {len}");
        assert_eq!(&writer.bytes[..writer.len], expected, "str of {len}");
    }
}

#[test]
fn the_const_writer_writes_array_lengths_as_rmp_does() {
    for len in [0, 15, 16, 0xffff, 0x1_0000] {
        let mut writer = ConstWriter::<8>::new();
        writer.array(len);
        let mut expected = Vec::new();
        encode::write_array_len(&mut expected, u32::try_from(len).unwrap()).unwrap();
        assert_eq!(&writer.bytes[..writer.len], expected, "array of {len}");
    }
}

#[test]
fn the_const_writer_writes_bools_as_rmp_does() {
    for value in [false, true] {
        let mut writer = ConstWriter::<1>::new();
        writer.bool(value);
        let mut expected = Vec::new();
        encode::write_bool(&mut expected, value).unwrap();
        assert_eq!(&writer.bytes[..writer.len], expected, "{value}");
    }
}

#[test]
fn a_writer_too_short_for_its_message_still_counts_every_byte() {
    let mut writer = ConstWriter::<2>::new();
    writer.str("abc");
    assert_eq!(writer.len, 4);
    assert_eq!(writer.bytes, [0xa3, b'a']);
}

#[test]
fn the_const_writer_writes_ints_that_read_back() {
    for value in [0, 1, 0x7f, 0x80, i64::MAX, -1, -32, -33, -0x8000, i64::MIN] {
        let mut writer = ConstWriter::<16>::new();
        writer.int(value);
        let mut reader = Reader::new(&writer.bytes[..writer.len]);
        assert_eq!(reader.int("an integer"), Ok(value), "int {value}");
        assert_eq!(reader.end(), Ok(()), "int {value} is one value");
    }
}

#[test]
fn the_const_writer_writes_f64s_as_rmp_does() {
    for value in [0.0, -0.0, 1.5, -1e300, f64::INFINITY, f64::MIN_POSITIVE] {
        let mut writer = ConstWriter::<16>::new();
        writer.f64(value);
        let mut expected = Vec::new();
        encode::write_f64(&mut expected, value).unwrap();
        assert_eq!(&writer.bytes[..writer.len], expected, "f64 {value}");
    }
    let other_nan = f64::from_bits(f64::NAN.to_bits() ^ 1);
    assert!(other_nan.is_nan(), "still a NaN");
    let mut writer = ConstWriter::<16>::new();
    writer.f64(other_nan);
    let mut expected = Vec::new();
    encode::write_f64(&mut expected, f64::NAN).unwrap();
    assert_eq!(
        &writer.bytes[..writer.len],
        expected,
        "non-canonical NaN writes as canonical NaN"
    );
}

#[test]
fn the_const_writer_writes_map_lengths_as_rmp_does() {
    for len in [0, 15, 16, 0xffff, 0x1_0000, 0xffff_ffff] {
        let Ok(len_usize) = usize::try_from(len) else {
            continue;
        };
        let mut writer = ConstWriter::<8>::new();
        writer.map(len_usize);
        assert!(!writer.too_large, "map of {len} fits u32");
        let mut expected = Vec::new();
        encode::write_map_len(&mut expected, len).unwrap();
        assert_eq!(&writer.bytes[..writer.len], expected, "map of {len}");
    }
    if let Ok(over) = usize::try_from(u64::from(u32::MAX) + 1) {
        let mut writer = ConstWriter::<8>::new();
        writer.map(over);
        assert!(writer.too_large, "map past u32::MAX sets too_large");
    }
}
