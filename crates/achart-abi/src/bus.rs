//! The messages of the bus topics the engine defines (ADR 0029, ADR 0052).
//!
//! A message on the bus is MessagePack bytes in the layout its topic defines. Plugins publish
//! and subscribe through [`HostRequest::Publish`](crate::HostRequest::Publish) and
//! [`HostRequest::Subscribe`](crate::HostRequest::Subscribe).
//!
//! | Topic | Message |
//! |-------|---------|
//! | [`ALERT`] | [`Alert`]: `[time, text: str]` |
//! | [`CROSSHAIR`] | [`Crosshair`]: `[source: str, at]`; at `[time, price: f64 or nil]`, or nil when the pointer left |
//! | [`SELECTION`] | [`Selection`]: `[source: str, selected]`; selected `[0]` nothing, `[1, symbol: str]`, or `[2, from, to]` |
//!
//! A topic's name ends in the major version of its layout, as `crosshair.1` does. A layout that
//! a decoder of the old one can't read goes on a new topic, `crosshair.2`, so subscribers never
//! see two layouts on one topic. `alert` came before the rule, and its next layout goes on
//! `alert.2`. Each message type implements [`TopicMessage`], which names its topic.

use alloc::string::String;
use alloc::vec::Vec;

use achart_core::Timestamp;

use crate::data::canonical;
use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// A message of one of the engine's topics, which knows its topic and layout.
pub trait TopicMessage: Sized {
    /// The topic the message goes on.
    const TOPIC: &'static str;

    /// Encodes the message in its topic's layout.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a str in it is longer than `u32::MAX` bytes.
    fn encode(&self) -> Result<Vec<u8>, TooLarge>;

    /// Decodes a message of the topic.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one message in the topic's layout.
    fn decode(bytes: &[u8]) -> Result<Self, DecodeError>;
}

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

impl TopicMessage for Alert {
    const TOPIC: &'static str = ALERT;

    /// Encodes the alert as `[time, text: str]`.
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.array(2);
        writer.int(self.time.0);
        writer.str(&self.text);
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(2, "an alert: an array of 2")?;
        let time = Timestamp(reader.int("an alert's time: an integer")?);
        let text = reader.str("an alert's text: a str")?.into();
        reader.end()?;
        Ok(Self { time, text })
    }
}

/// The topic charts and panels share their crosshair on, as [`Crosshair`]s.
pub const CROSSHAIR: &str = "crosshair.1";

/// Where the crosshair is, published on [`CROSSHAIR`] whenever the pointer moves over a chart,
/// so other charts and panels can follow it (#60). Nothing journals it (ADR 0052).
#[derive(Clone, Debug, PartialEq)]
pub struct Crosshair {
    /// Who moved it, such as a pane's id or a plugin's, so a chart can skip its own.
    pub source: String,
    /// Where it is, or `None` when the pointer left the chart.
    pub at: Option<CrosshairAt>,
}

/// Where a [`Crosshair`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrosshairAt {
    /// The time under the pointer.
    pub time: Timestamp,
    /// The price under the pointer, or `None` where the plot has no price, such as over the
    /// time axis. A chart of another symbol shows the time alone.
    pub price: Option<f64>,
}

impl TopicMessage for Crosshair {
    const TOPIC: &'static str = CROSSHAIR;

    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.array(2);
        writer.str(&self.source);
        match self.at {
            Some(at) => {
                writer.array(2);
                writer.int(at.time.0);
                match at.price {
                    Some(price) => writer.f64(price),
                    None => writer.nil(),
                }
            }
            None => writer.nil(),
        }
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(2, "a crosshair: an array of 2")?;
        let source = reader.str("a crosshair's source: a str")?.into();
        let at = if reader.nil() {
            None
        } else {
            reader.fields(2, "a crosshair's place: nil or an array of 2")?;
            let time = Timestamp(reader.int("a crosshair's time: an integer")?);
            let price = if reader.nil() {
                None
            } else {
                Some(canonical(reader.f64("a crosshair's price: nil or an f64")?))
            };
            Some(CrosshairAt { time, price })
        };
        reader.end()?;
        Ok(Self { source, at })
    }
}

/// The topic charts and panels share what the user selected on, as [`Selection`]s.
pub const SELECTION: &str = "selection.1";

/// What the user selected, published on [`SELECTION`], so a chart follows a watchlist's
/// symbol, or a list of trades shows the rows a chart selected (#60).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// Who selected it, such as a pane's id or a plugin's, so a chart can skip its own.
    pub source: String,
    /// What is selected.
    pub selected: Selected,
}

/// What a [`Selection`] selects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selected {
    /// Nothing: the user cleared the selection.
    Nothing,
    /// A symbol, such as `BTCUSDT`, as the source names it.
    Symbol(String),
    /// The rows from `from` to `to`, both included. One bar is a range of one time.
    Rows {
        /// The time of the first row.
        from: Timestamp,
        /// The time of the last row, at or after `from`.
        to: Timestamp,
    },
}

impl TopicMessage for Selection {
    const TOPIC: &'static str = SELECTION;

    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.array(2);
        writer.str(&self.source);
        match &self.selected {
            Selected::Nothing => {
                writer.array(1);
                writer.uint(0);
            }
            Selected::Symbol(symbol) => {
                writer.array(2);
                writer.uint(1);
                writer.str(symbol);
            }
            Selected::Rows { from, to } => {
                writer.array(3);
                writer.uint(2);
                writer.int(from.0);
                writer.int(to.0);
            }
        }
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(2, "a selection: an array of 2")?;
        let source = reader.str("a selection's source: a str")?.into();
        let selected = read_selected(&mut reader)?;
        reader.end()?;
        Ok(Self { source, selected })
    }
}

fn read_selected(reader: &mut Reader<'_>) -> Result<Selected, DecodeError> {
    const EXPECTED: &str = "what is selected: [0], [1, symbol] or [2, from, to] with from <= to";
    let at = reader.at();
    let malformed = DecodeError::Malformed {
        expected: EXPECTED,
        at,
    };
    let fields = reader.array(EXPECTED)?;
    match (reader.uint(EXPECTED)?, fields) {
        (0, 1) => Ok(Selected::Nothing),
        (1, 2) => Ok(Selected::Symbol(reader.str(EXPECTED)?.into())),
        (2, 3) => {
            let from = Timestamp(reader.int(EXPECTED)?);
            let to = Timestamp(reader.int(EXPECTED)?);
            if from > to {
                return Err(malformed);
            }
            Ok(Selected::Rows { from, to })
        }
        _ => Err(malformed),
    }
}

#[cfg(test)]
mod tests;
