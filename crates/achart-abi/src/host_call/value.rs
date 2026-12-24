//! The values that pending host calls' results carry (ADR 0021).

use achart_draw::text::{Boundary, Metrics};
use alloc::string::String;
use alloc::vec::Vec;

use crate::read::{Reader, malformed};
use crate::tool::read_list;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// A value a host call returns, which travels encoded in its [`CallResult`]'s `bin`, or in a
/// [`HostResponse::Value`] for a call the host answers at once. Each call says which type its
/// value is.
///
/// | Type | Encoding | Calls |
/// |------|----------|-------|
/// | `()` | `nil` | storage set and delete |
/// | `Option<Vec<u8>>` | `nil`, or the bytes as a `bin` | storage get |
/// | `Vec<String>` | `[str, ...]` | storage keys |
/// | `bool` | `true` or `false` | storage claim, and can order, in a [`HostResponse::Value`] |
/// | `Vec<u8>` | the bytes as a `bin` | subscribe, once per message, and a service call |
/// | [`ServiceRequest`] | `[id, request: bin]` | serve, once per request |
/// | [`Invocation`] | `[command: str, point: [time, price: f64] or nil]`, or `[command: str, point, arguments: bin]` with arguments | handle commands, once per invocation |
/// | [`HttpResponse`] | `[status, headers: [[name: str, value: str], ...], body: bin]` | HTTP |
/// | [`SocketEvent`] | `[0, protocol: str]` opened, `[1, text: str]`, `[2, bytes: bin]`, or `[3, code, reason: str]` closed, or `[4, event: str, data: str, id: str]` a server event | connect and event stream, once per event |
/// | `u64` | an integer | the shell's open window, open panel and split chart, in a [`HostResponse::Value`] |
/// | [`OrderNews`](crate::orders::OrderNews) | see the type | request order, once per piece of news |
/// | [`Metrics`] | `[advance: f32, ascent: f32, descent: f32, boundaries: [[offset, x: f32], ...]]` | measure text, in a [`HostResponse::Value`] |
///
/// [`CallResult`]: crate::CallResult
/// [`HostResponse::Value`]: crate::HostResponse::Value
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

/// Yes or no, such as whether the node holds the name it claimed, or whether the user has connected
/// the panel to a broker.
impl CallValue for bool {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.bool(*self);
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let value = reader.bool("yes or no: a bool")?;
        reader.end()?;
        Ok(value)
    }
}

/// An id, such as the window, node or chart a shell's call added (ADR 0064).
impl CallValue for u64 {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.uint(*self);
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let value = reader.uint("an id: an integer")?;
        reader.end()?;
        Ok(value)
    }
}

/// The metrics of a run of text. The offsets of its boundaries must rise, so each is a place in
/// the run after the one before.
impl CallValue for Metrics {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.array(4);
        writer.f32(self.advance);
        writer.f32(self.ascent);
        writer.f32(self.descent);
        writer.array(self.boundaries.len());
        for boundary in &self.boundaries {
            writer.array(2);
            writer.uint(u64::try_from(boundary.offset).unwrap_or(u64::MAX));
            writer.f32(boundary.x);
        }
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        const EXPECTED_OFFSET: &str = "a boundary's offset: past the one before";
        let mut reader = Reader::new(bytes);
        reader.fields(4, "metrics: [advance, ascent, descent, boundaries]")?;
        let advance = reader.f32("an advance: an f32")?;
        let ascent = reader.f32("an ascent: an f32")?;
        let descent = reader.f32("a descent: an f32")?;
        let mut last: Option<usize> = None;
        let boundaries = read_list(&mut reader, "boundaries: an array", |reader| {
            reader.fields(2, "a boundary: [offset, x: f32]")?;
            let at = reader.at();
            let offset = usize::try_from(reader.uint(EXPECTED_OFFSET)?)
                .ok()
                .filter(|&offset| last.is_none_or(|last| offset > last))
                .ok_or(malformed(EXPECTED_OFFSET, at))?;
            last = Some(offset);
            Ok(Boundary {
                offset,
                x: reader.f32("a boundary's x: an f32")?,
            })
        })?;
        reader.end()?;
        Ok(Self {
            advance,
            ascent,
            descent,
            boundaries,
        })
    }
}

#[cfg(test)]
mod tests;
