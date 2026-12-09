use super::{base64_decode, encode, is_unreserved, percent_encode};
use achart_abi::SignatureEncoding;
use alloc::vec::Vec;

/// The test vectors of RFC 4648 §10: the base64 of each prefix of `foobar`, from the empty one
/// to the whole word.
const BASE64_OF_FOOBAR: [&str; 7] = [
    "", "Zg==", "Zm8=", "Zm9v", "Zm9vYg==", "Zm9vYmE=", "Zm9vYmFy",
];

#[test]
fn base64_matches_rfc_4648() {
    for (len, text) in BASE64_OF_FOOBAR.into_iter().enumerate() {
        let bytes = &b"foobar"[..len];
        assert_eq!(
            encode(bytes, SignatureEncoding::Base64),
            text,
            "{len} bytes of foobar"
        );
        assert_eq!(base64_decode(text).as_deref(), Some(bytes), "{text:?}");
    }
}

#[test]
fn base64_uses_the_whole_alphabet_and_reads_back_every_byte() {
    let every_byte: Vec<u8> = (0..=u8::MAX).collect();
    let text = encode(&every_byte, SignatureEncoding::Base64);
    assert!(text.starts_with("AAECAwQF"), "{text}");
    assert!(text.ends_with("+/w=="), "{text}");
    assert_eq!(base64_decode(&text), Some(every_byte));
    assert_eq!(
        encode(&[0xfb, 0xff, 0xbf], SignatureEncoding::Base64),
        "+/+/",
        "the last two letters of the alphabet"
    );
}

#[test]
fn base64_refuses_what_isnt_padded_base64() {
    for text in [
        "Zg",       // no padding
        "Zg=",      // a length that isn't a multiple of 4
        "Z===",     // three padding characters
        "====",     // nothing but padding
        "Zg==Zg==", // padding before the end
        "Zm9v!A==", // a character outside the alphabet
        "Zm9-",     // the URL-safe alphabet
        "Zm 9",     // a space
        "Zm=v",     // padding inside a group
    ] {
        assert_eq!(base64_decode(text), None, "{text:?}");
    }
}

#[test]
fn hex_writes_two_digits_a_byte_in_either_case() {
    let bytes = [0x00, 0x0f, 0xab, 0xff];
    assert_eq!(encode(&bytes, SignatureEncoding::LowerHex), "000fabff");
    assert_eq!(encode(&bytes, SignatureEncoding::UpperHex), "000FABFF");
    assert_eq!(encode(&[], SignatureEncoding::LowerHex), "");
}

#[test]
fn percent_encoding_keeps_only_unreserved_characters() {
    assert_eq!(percent_encode("aZ09-._~"), "aZ09-._~");
    assert_eq!(percent_encode("a b+/=&?%#"), "a%20b%2B%2F%3D%26%3F%25%23");
    assert_eq!(percent_encode("é"), "%C3%A9", "each UTF-8 byte");
    let unreserved: Vec<u8> = (0..=u8::MAX).filter(|&byte| is_unreserved(byte)).collect();
    assert_eq!(
        unreserved.len(),
        66,
        "letters, digits and -._~ (RFC 3986 §2.3)"
    );
}
