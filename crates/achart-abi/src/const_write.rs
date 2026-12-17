//! Writes MessagePack in `const`, for the sections the SDK writes into a plugin's module at
//! compile time: the manifest (ADR 0012), the settings schema (ADR 0040) and the services
//! (ADR 0046).

/// Writes MessagePack into an array of `N` bytes in `const`, where `rmp`'s writer can't run.
///
/// It counts every byte, and stores the ones that fit, so a writer with `N` = 0 measures how
/// long the message is.
///
/// The hex bytes below are MessagePack's markers, from its spec. A marker such as `0xcd`
/// ("uint 16") is followed by the value in that many big-endian bytes. The short forms keep a
/// small value or length in the marker's own byte: `0x00..=0x7f` for a uint, `0xa0 + len` for a
/// str and `0x90 + len` for an array.
pub(crate) struct ConstWriter<const N: usize> {
    pub(crate) bytes: [u8; N],
    pub(crate) len: usize,
    pub(crate) too_large: bool,
}

impl<const N: usize> ConstWriter<N> {
    pub(crate) const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
            too_large: false,
        }
    }

    const fn byte(&mut self, byte: u8) {
        if let Some((_, [slot, ..])) = self.bytes.split_at_mut_checked(self.len) {
            *slot = byte;
        }
        self.len += 1;
    }

    const fn raw(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while let [byte, tail @ ..] = rest {
            self.byte(*byte);
            rest = tail;
        }
    }

    pub(crate) const fn uint(&mut self, value: u64) {
        if value < 0x80 {
            self.byte(low_byte(value));
        } else if value <= 0xff {
            self.byte(0xcc);
            self.big_endian(value, 1);
        } else if value <= 0xffff {
            self.byte(0xcd);
            self.big_endian(value, 2);
        } else if value <= 0xffff_ffff {
            self.byte(0xce);
            self.big_endian(value, 4);
        } else {
            self.byte(0xcf);
            self.big_endian(value, 8);
        }
    }

    /// Writes a signed integer: one that isn't negative as a uint, and a negative one always in
    /// the 9-byte form, which readers take whatever the value.
    pub(crate) const fn int(&mut self, value: i64) {
        if value >= 0 {
            self.uint(value.unsigned_abs());
        } else {
            self.byte(0xd3);
            self.raw(&value.to_be_bytes());
        }
    }

    /// Writes an `f64` as its 8 big-endian bytes after the "float 64" marker, with every NaN
    /// turned into the same NaN.
    pub(crate) const fn f64(&mut self, value: f64) {
        let value = crate::data::canonical(value);
        self.byte(0xcb);
        self.raw(&value.to_bits().to_be_bytes());
    }

    pub(crate) const fn nil(&mut self) {
        self.byte(0xc0);
    }

    pub(crate) const fn bool(&mut self, value: bool) {
        self.byte(if value { 0xc3 } else { 0xc2 });
    }

    pub(crate) const fn str(&mut self, value: &str) {
        let len = value.len() as u64;
        if len < 32 {
            self.byte(0xa0 + low_byte(len));
        } else if len <= 0xff {
            self.byte(0xd9);
            self.big_endian(len, 1);
        } else if len <= 0xffff {
            self.byte(0xda);
            self.big_endian(len, 2);
        } else if len <= 0xffff_ffff {
            self.byte(0xdb);
            self.big_endian(len, 4);
        } else {
            self.too_large = true;
        }
        self.raw(value.as_bytes());
    }

    pub(crate) const fn array(&mut self, len: usize) {
        let len = len as u64;
        if len < 16 {
            self.byte(0x90 + low_byte(len));
        } else if len <= 0xffff {
            self.byte(0xdc);
            self.big_endian(len, 2);
        } else if len <= 0xffff_ffff {
            self.byte(0xdd);
            self.big_endian(len, 4);
        } else {
            self.too_large = true;
        }
    }

    pub(crate) const fn map(&mut self, len: usize) {
        let len = len as u64;
        if len < 16 {
            self.byte(0x80 + low_byte(len));
        } else if len <= 0xffff {
            self.byte(0xde);
            self.big_endian(len, 2);
        } else if len <= 0xffff_ffff {
            self.byte(0xdf);
            self.big_endian(len, 4);
        } else {
            self.too_large = true;
        }
    }

    /// Writes `value` as `count` big-endian bytes, dropping the higher ones, which are zero.
    const fn big_endian(&mut self, value: u64, count: usize) {
        let bytes = value.to_be_bytes();
        if let Some((_, last)) = bytes.split_at_checked(bytes.len().saturating_sub(count)) {
            self.raw(last);
        }
    }
}

/// The lowest byte of `value`, for the short forms that keep a value in the marker's byte.
const fn low_byte(value: u64) -> u8 {
    let [.., low] = value.to_be_bytes();
    low
}

/// `a == b`, which a `const fn` can't write for strs.
pub(crate) const fn same_str(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a, b) {
            ([], []) => return true,
            ([x, a_tail @ ..], [y, b_tail @ ..]) if *x == *y => {
                a = a_tail;
                b = b_tail;
            }
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests;
