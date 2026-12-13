//! SHA-256 and HMAC-SHA256, which name and sign the module cache's entries (ADR 0071).

use core::fmt;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Digest as _;

/// A SHA-256 hash fed in parts, for names where a collision would let one thing pass for
/// another, such as a compiled module's name in the module cache.
#[derive(Clone, Default)]
pub(crate) struct Sha256(sha2::Sha256);

impl Sha256 {
    /// A hash of nothing yet.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Feeds `bytes` to the hash.
    pub(crate) fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The hash of every part fed so far, in order.
    #[must_use]
    pub(crate) fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }

    /// The hash of `bytes`.
    #[must_use]
    pub(crate) fn of(bytes: &[u8]) -> [u8; 32] {
        let mut hash = Self::new();
        hash.update(bytes);
        hash.finish()
    }
}

impl fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sha256").finish_non_exhaustive()
    }
}

/// An HMAC-SHA256 fed in parts, which proves that whoever wrote a file held the key.
#[derive(Clone)]
pub(crate) struct HmacSha256(Hmac<sha2::Sha256>);

impl HmacSha256 {
    /// An HMAC under `key`, of nothing yet.
    #[must_use]
    pub(crate) fn new(key: &[u8; 32]) -> Self {
        // HMAC pads a key shorter than SHA-256's 64-byte block with zeros, so padding it here
        // gives the same HMAC through the constructor that can't fail.
        let mut block = [0; 64];
        let (start, _zeros) = block.split_at_mut(32);
        start.copy_from_slice(key);
        Self(Hmac::new(&block.into()))
    }

    /// Feeds `bytes` to the HMAC.
    pub(crate) fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The HMAC of every part fed so far, in order.
    #[must_use]
    pub(crate) fn finish(self) -> [u8; 32] {
        self.0.finalize().into_bytes().into()
    }

    /// Whether `tag` is the HMAC of every part fed so far. The comparison takes the same time
    /// wherever the first wrong byte is, so a caller can't find a tag byte by byte.
    #[must_use]
    pub(crate) fn verify(self, tag: &[u8; 32]) -> bool {
        self.0.verify_slice(tag).is_ok()
    }
}

impl fmt::Debug for HmacSha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HmacSha256").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::{HmacSha256, Sha256};

    /// The test vectors of FIPS 180-2, appendix B.1, and of the empty message.
    #[test]
    fn hashes_the_standard_vectors() {
        let abc = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        let empty = [
            0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f,
            0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b,
            0x78, 0x52, 0xb8, 0x55,
        ];
        assert_eq!(Sha256::of(b"abc"), abc, "\"abc\" in one part");
        assert_eq!(Sha256::of(b""), empty, "the empty message");
        let mut parts = Sha256::new();
        parts.update(b"a");
        parts.update(b"bc");
        assert_eq!(parts.finish(), abc, "\"abc\" in two parts");
    }

    /// The message of RFC 4231's first test case under a 32-byte key of `0x0b`s, since the
    /// type takes 32-byte keys only. The tag comes from Python's `hmac` module.
    #[test]
    fn signs_and_verifies() {
        let expected = [
            0x19, 0x8a, 0x60, 0x7e, 0xb4, 0x4b, 0xfb, 0xc6, 0x99, 0x03, 0xa0, 0xf1, 0xcf, 0x2b,
            0xbd, 0xc5, 0xba, 0x0a, 0xa3, 0xf3, 0xd9, 0xae, 0x3c, 0x1c, 0x7a, 0x3b, 0x16, 0x96,
            0xa0, 0xb6, 0x8c, 0xf7,
        ];
        let mut mac = HmacSha256::new(&[0x0b; 32]);
        mac.update(b"Hi ");
        mac.update(b"There");
        assert!(mac.clone().verify(&expected), "the right tag verifies");
        let mut wrong = expected;
        wrong[31] ^= 1;
        assert!(!mac.clone().verify(&wrong), "a changed tag doesn't");
        assert_eq!(mac.finish(), expected, "the tag");
    }

    #[test]
    fn debug_shows_no_state() {
        assert_eq!(format!("{:?}", Sha256::new()), "Sha256 { .. }", "the hash");
        assert_eq!(
            format!("{:?}", HmacSha256::new(&[0; 32])),
            "HmacSha256 { .. }",
            "the HMAC"
        );
    }
}
