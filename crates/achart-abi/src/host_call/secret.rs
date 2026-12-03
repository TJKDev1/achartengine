//! The uses of secrets a plugin attaches to a request, a connect, a send or an event stream, so
//! the host authenticates the call without the plugin seeing a key (ADR 0026).

use alloc::vec::Vec;

use crate::DecodeError;
use crate::read::Reader;
use crate::write::Writer;

/// What the host does with one of the user's secrets in a call. The uses of a call run in
/// order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretUse<'a> {
    /// Puts the token named `secret`, as it is, at `place`. A signing key can't be inserted.
    Insert {
        /// The secret's name, as the plugin's `secrets` permission lists it.
        secret: &'a str,
        /// Where its value goes.
        place: SecretPlace<'a>,
    },
    /// Signs a message with an HMAC and puts the signature at its place.
    Sign(Signature<'a>),
}

/// A signature the host computes with a signing key, for [`SecretUse::Sign`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature<'a> {
    /// The name of the signing key. A token can't sign.
    pub key: &'a str,
    /// How to turn the key's value into the HMAC's key bytes.
    pub key_form: KeyForm,
    /// The HMAC's hash.
    pub algorithm: MacAlgorithm,
    /// The message to sign: its parts, joined with nothing between them.
    pub message: Vec<MessagePart<'a>>,
    /// How the signature is written at its place.
    pub encoding: SignatureEncoding,
    /// Where the signature goes.
    pub place: SecretPlace<'a>,
}

/// Where a secret's value or a signature goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretPlace<'a> {
    /// A header with this name, after the plugin's headers.
    Header(&'a str),
    /// A query parameter with this name, appended to the URL's query. The value is
    /// percent-encoded.
    Query(&'a str),
    /// In place of this marker, which must occur once in the body or message.
    Marker(&'a str),
}

/// A part of a message to sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessagePart<'a> {
    /// Bytes the plugin gives, such as a time, a path or a body.
    Bytes(&'a [u8]),
    /// The value of the token with this name, such as an API key the signature covers.
    Token(&'a str),
}

/// How to turn a signing key's value into the bytes of the HMAC's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyForm {
    /// The value's UTF-8 bytes, as most exchanges use them.
    Utf8,
    /// The value decoded from base64 with padding, as Kraken gives its keys.
    Base64,
}

/// The hash of an HMAC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MacAlgorithm {
    /// HMAC-SHA256.
    HmacSha256,
    /// HMAC-SHA512.
    HmacSha512,
}

/// How a signature's bytes are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignatureEncoding {
    /// Hex digits in lower case.
    LowerHex,
    /// Hex digits in upper case.
    UpperHex,
    /// Base64 with padding, in the standard alphabet.
    Base64,
}

// The tags of a `SecretUse`.
const INSERT: u64 = 0;
const SIGN: u64 = 1;

// The tags of a `SecretPlace`.
const HEADER: u64 = 0;
const QUERY: u64 = 1;
const MARKER: u64 = 2;

// The tags of a `MessagePart`.
const BYTES: u64 = 0;
const TOKEN: u64 = 1;

impl KeyForm {
    const ALL: [Self; 2] = [Self::Utf8, Self::Base64];

    fn tag(self) -> u64 {
        match self {
            Self::Utf8 => 0,
            Self::Base64 => 1,
        }
    }
}

impl MacAlgorithm {
    const ALL: [Self; 2] = [Self::HmacSha256, Self::HmacSha512];

    fn tag(self) -> u64 {
        match self {
            Self::HmacSha256 => 0,
            Self::HmacSha512 => 1,
        }
    }
}

impl SignatureEncoding {
    const ALL: [Self; 3] = [Self::LowerHex, Self::UpperHex, Self::Base64];

    fn tag(self) -> u64 {
        match self {
            Self::LowerHex => 0,
            Self::UpperHex => 1,
            Self::Base64 => 2,
        }
    }
}

/// Writes the uses as `[use, ...]`.
pub(crate) fn write_uses(writer: &mut Writer, uses: &[SecretUse<'_>]) {
    writer.array(uses.len());
    for secret_use in uses {
        match secret_use {
            SecretUse::Insert { secret, place } => {
                writer.array(3);
                writer.uint(INSERT);
                writer.str(secret);
                write_place(writer, *place);
            }
            SecretUse::Sign(signature) => write_signature(writer, signature),
        }
    }
}

fn write_signature(writer: &mut Writer, signature: &Signature<'_>) {
    writer.array(7);
    writer.uint(SIGN);
    writer.str(signature.key);
    writer.uint(signature.key_form.tag());
    writer.uint(signature.algorithm.tag());
    writer.array(signature.message.len());
    for &part in &signature.message {
        write_part(writer, part);
    }
    writer.uint(signature.encoding.tag());
    write_place(writer, signature.place);
}

fn write_part(writer: &mut Writer, part: MessagePart<'_>) {
    writer.array(2);
    match part {
        MessagePart::Bytes(bytes) => {
            writer.uint(BYTES);
            writer.bin_len(bytes.len());
            writer.raw(bytes);
        }
        MessagePart::Token(name) => {
            writer.uint(TOKEN);
            writer.str(name);
        }
    }
}

fn write_place(writer: &mut Writer, place: SecretPlace<'_>) {
    writer.array(2);
    let (tag, name) = match place {
        SecretPlace::Header(name) => (HEADER, name),
        SecretPlace::Query(name) => (QUERY, name),
        SecretPlace::Marker(marker) => (MARKER, marker),
    };
    writer.uint(tag);
    writer.str(name);
}

/// Reads the uses [`write_uses`] wrote.
pub(crate) fn read_uses<'a>(reader: &mut Reader<'a>) -> Result<Vec<SecretUse<'a>>, DecodeError> {
    const EXPECTED: &str = "a secret use: [0, secret, place] or [1, key, form, algorithm, \
                            message, encoding, place]";
    let len = reader.array("secret uses: an array")?;
    let mut uses = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let fields = reader.array(EXPECTED)?;
        let wrong = DecodeError::Malformed {
            expected: EXPECTED,
            at,
        };
        uses.push(match (reader.uint(EXPECTED)?, fields) {
            (INSERT, 3) => SecretUse::Insert {
                secret: reader.str("a secret's name: a str")?,
                place: read_place(reader)?,
            },
            (SIGN, 7) => SecretUse::Sign(read_signature(reader)?),
            _ => return Err(wrong),
        });
    }
    Ok(uses)
}

fn read_signature<'a>(reader: &mut Reader<'a>) -> Result<Signature<'a>, DecodeError> {
    let key = reader.str("a signing key's name: a str")?;
    let key_form = read_tag(reader, &KeyForm::ALL, KeyForm::tag, "a key form: 0 or 1")?;
    let algorithm = read_tag(
        reader,
        &MacAlgorithm::ALL,
        MacAlgorithm::tag,
        "an HMAC algorithm: 0 or 1",
    )?;
    let len = reader.array("a message to sign: an array")?;
    let mut message = reader.vec_for(len);
    for _ in 0..len {
        message.push(read_part(reader)?);
    }
    let encoding = read_tag(
        reader,
        &SignatureEncoding::ALL,
        SignatureEncoding::tag,
        "a signature encoding: 0 to 2",
    )?;
    let place = read_place(reader)?;
    Ok(Signature {
        key,
        key_form,
        algorithm,
        message,
        encoding,
        place,
    })
}

fn read_part<'a>(reader: &mut Reader<'a>) -> Result<MessagePart<'a>, DecodeError> {
    const EXPECTED: &str = "a message part: [0, bin] or [1, str]";
    reader.fields(2, EXPECTED)?;
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        BYTES => Ok(MessagePart::Bytes(reader.bin("a message's bytes: a bin")?)),
        TOKEN => Ok(MessagePart::Token(reader.str("a token's name: a str")?)),
        _ => Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        }),
    }
}

fn read_place<'a>(reader: &mut Reader<'a>) -> Result<SecretPlace<'a>, DecodeError> {
    const EXPECTED: &str = "a secret's place: [0 to 2, str]";
    reader.fields(2, EXPECTED)?;
    let at = reader.at();
    let tag = reader.uint(EXPECTED)?;
    let name = reader.str("a place's name: a str")?;
    match tag {
        HEADER => Ok(SecretPlace::Header(name)),
        QUERY => Ok(SecretPlace::Query(name)),
        MARKER => Ok(SecretPlace::Marker(name)),
        _ => Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        }),
    }
}

/// Reads a number and finds the value of `all` whose `tag` it is.
fn read_tag<T: Copy>(
    reader: &mut Reader<'_>,
    all: &[T],
    tag: fn(T) -> u64,
    expected: &'static str,
) -> Result<T, DecodeError> {
    let at = reader.at();
    let number = reader.uint(expected)?;
    all.iter()
        .copied()
        .find(|&value| tag(value) == number)
        .ok_or(DecodeError::Malformed { expected, at })
}

#[cfg(test)]
mod tests;
