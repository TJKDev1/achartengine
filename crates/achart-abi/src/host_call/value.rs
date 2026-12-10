//! The values that pending host calls' results carry (ADR 0021).

use alloc::string::String;
use alloc::vec::Vec;

use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// A value a pending host call returns, which travels encoded in its [`CallResult`]'s `bin`.
/// Each call that answers [`HostResponse::Pending`] says which type its value is.
///
/// | Type | Encoding | Calls |
/// |------|----------|-------|
/// | `()` | `nil` | storage set and delete |
/// | `Option<Vec<u8>>` | `nil`, or the bytes as a `bin` | storage get |
/// | `Vec<String>` | `[str, ...]` | storage keys |
/// | `Vec<u8>` | the bytes as a `bin` | subscribe, once per message, and a service call |
/// | [`ServiceRequest`] | `[id, request: bin]` | serve, once per request |
/// | [`Invocation`] | `[command: str, point: [time, price: f64] or nil]` | handle commands, once per invocation |
/// | [`HttpResponse`] | `[status, headers: [[name: str, value: str], ...], body: bin]` | HTTP |
/// | [`SocketEvent`] | `[0, protocol: str]` opened, `[1, text: str]`, `[2, bytes: bin]`, or `[3, code, reason: str]` closed, or `[4, event: str, data: str, id: str]` a server event | connect and event stream, once per event |
///
/// [`CallResult`]: crate::CallResult
/// [`HostResponse::Pending`]: crate::HostResponse::Pending
/// [`HttpResponse`]: crate::HttpResponse
/// [`SocketEvent`]: crate::SocketEvent
/// [`ServiceRequest`]: crate::ServiceRequest
/// [`Invocation`]: crate::commands::Invocation
pub trait CallValue: Sized {
    /// Encodes the value.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    fn encode(&self) -> Result<Vec<u8>, TooLarge>;

    /// Decodes a value.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one value of this type.
    fn decode(bytes: &[u8]) -> Result<Self, DecodeError>;
}

impl CallValue for () {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.nil();
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        if !reader.nil() {
            return Err(reader.malformed("nothing: nil"));
        }
        reader.end()
    }
}

impl CallValue for Option<Vec<u8>> {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Some(bytes) => {
                writer.bin_len(bytes.len());
                writer.raw(bytes);
            }
            None => writer.nil(),
        }
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let value = if reader.nil() {
            None
        } else {
            Some(reader.bin("a stored value: a bin or nil")?.to_vec())
        };
        reader.end()?;
        Ok(value)
    }
}

impl CallValue for Vec<u8> {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.bin_len(self.len());
        writer.raw(self);
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let value = reader.bin("a message: a bin")?.to_vec();
        reader.end()?;
        Ok(value)
    }
}

impl CallValue for Vec<String> {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.array(self.len());
        for item in self {
            writer.str(item);
        }
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let len = reader.array("a list of strings: an array")?;
        let mut items = reader.vec_for(len);
        for _ in 0..len {
            items.push(reader.str("a string in a list: a str")?.into());
        }
        reader.end()?;
        Ok(items)
    }
}

#[cfg(test)]
mod tests;
