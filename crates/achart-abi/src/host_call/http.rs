//! The types of an HTTP request a plugin sends through the host, and of its response
//! (ADR 0022).

use alloc::string::String;
use alloc::vec::Vec;

use super::CallValue;
use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// The method of an HTTP request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HttpMethod {
    /// `GET`, which has no body.
    Get,
    /// `HEAD`, which has no body.
    Head,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
    /// `PATCH`.
    Patch,
    /// `DELETE`.
    Delete,
}

impl HttpMethod {
    /// Every method, so a number read off the wire can be matched back to one.
    pub(crate) const ALL: [Self; 6] = [
        Self::Get,
        Self::Head,
        Self::Post,
        Self::Put,
        Self::Patch,
        Self::Delete,
    ];

    /// The method's name, as HTTP spells it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    /// Whether a request with this method may carry a body. `GET` and `HEAD` can't, since
    /// servers and proxies may drop or reject one.
    #[must_use]
    pub fn takes_body(self) -> bool {
        match self {
            Self::Get | Self::Head => false,
            Self::Post | Self::Put | Self::Patch | Self::Delete => true,
        }
    }

    /// The method's number on the wire.
    pub(crate) fn tag(self) -> u64 {
        match self {
            Self::Get => 0,
            Self::Head => 1,
            Self::Post => 2,
            Self::Put => 3,
            Self::Patch => 4,
            Self::Delete => 5,
        }
    }

    fn from_tag(tag: u64) -> Option<Self> {
        Self::ALL.into_iter().find(|method| method.tag() == tag)
    }
}

/// An HTTP response, the value of an HTTP request's result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HttpResponse {
    /// The status code, from 100 to 599.
    pub status: u16,
    /// The headers, as name and value, in the order the server sent them. Names are in lower
    /// case, and a name the server sent twice appears twice.
    pub headers: Vec<(String, String)>,
    /// The body, after the host undid any transfer or content encoding. Empty for `HEAD`.
    pub body: Vec<u8>,
}

impl CallValue for HttpResponse {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.array(3);
        writer.uint(self.status.into());
        writer.array(self.headers.len());
        for (name, value) in &self.headers {
            write_header(&mut writer, name, value);
        }
        writer.bin_len(self.body.len());
        writer.raw(&self.body);
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(3, "an HTTP response: an array of 3")?;
        let status = read_status(&mut reader)?;
        let len = reader.array("HTTP headers: an array")?;
        let mut headers = reader.vec_for(len);
        for _ in 0..len {
            let (name, value) = read_header(&mut reader)?;
            headers.push((name.into(), value.into()));
        }
        let body = reader.bin("an HTTP body: a bin")?.to_vec();
        reader.end()?;
        Ok(Self {
            status,
            headers,
            body,
        })
    }
}

fn read_status(reader: &mut Reader<'_>) -> Result<u16, DecodeError> {
    const EXPECTED: &str = "an HTTP status: 100 to 599";
    let at = reader.at();
    u16::try_from(reader.uint(EXPECTED)?)
        .ok()
        .filter(|status| (100..=599).contains(status))
        .ok_or(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        })
}

/// Writes a header as `[name: str, value: str]`.
pub(crate) fn write_header(writer: &mut Writer, name: &str, value: &str) {
    writer.array(2);
    writer.str(name);
    writer.str(value);
}

/// Reads a header [`write_header`] wrote.
pub(crate) fn read_header<'a>(reader: &mut Reader<'a>) -> Result<(&'a str, &'a str), DecodeError> {
    reader.fields(2, "an HTTP header: an array of 2")?;
    let name = reader.str("an HTTP header's name: a str")?;
    let value = reader.str("an HTTP header's value: a str")?;
    Ok((name, value))
}

pub(crate) fn read_method(reader: &mut Reader<'_>) -> Result<HttpMethod, DecodeError> {
    const EXPECTED: &str = "an HTTP method: 0 to 5";
    let at = reader.at();
    HttpMethod::from_tag(reader.uint(EXPECTED)?).ok_or(DecodeError::Malformed {
        expected: EXPECTED,
        at,
    })
}

#[cfg(test)]
mod tests;
