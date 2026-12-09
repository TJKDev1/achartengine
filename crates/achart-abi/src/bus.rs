//! The messages of the bus topics the engine defines (ADR 0029).
//!
//! A message on the bus is MessagePack bytes in the layout its topic defines. Plugins publish
//! and subscribe through [`HostRequest::Publish`](crate::HostRequest::Publish) and
//! [`HostRequest::Subscribe`](crate::HostRequest::Subscribe).
//!
//! | Topic | Message |
//! |-------|---------|
//! | [`ALERT`] | [`Alert`]: `[time, text: str]` |
//!
//! Topics have no versions: a plugin that needs a message in a layout it can rely on calls a
//! service, whose contract has one (ADR 0046).

use alloc::string::String;
use alloc::vec::Vec;

use achart_core::Timestamp;

use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// The topic alerts are published on, as [`Alert`]s.
pub const ALERT: &str = "alert";

/// Something a sink tells the user, such as "BTC crossed 100,000", published on [`ALERT`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    /// The time of the row that fired the alert.
    pub time: Timestamp,
    /// What to tell the user.
    pub text: String,
}

impl Alert {
    /// Encodes the alert as `[time, text: str]`.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if the text is longer than `u32::MAX` bytes.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.array(2);
        writer.int(self.time.0);
        writer.str(&self.text);
        writer.finish()
    }

    /// Decodes an alert.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one alert.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(2, "an alert: an array of 2")?;
        let time = Timestamp(reader.int("an alert's time: an integer")?);
        let text = reader.str("an alert's text: a str")?.into();
        reader.end()?;
        Ok(Self { time, text })
    }
}

#[cfg(test)]
mod tests;
