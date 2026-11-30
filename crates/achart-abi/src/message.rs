//! The compute role's messages.

use achart_core::{Change, Schema, Timestamp};
use alloc::string::String;
use alloc::vec::Vec;

use crate::data::{read_changes, read_schema, write_changes, write_schema};
use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// The version of the messages, which Init carries so a plugin can refuse a host it wasn't
/// built for. It changes whenever the layout does, until the ABI is published (DESIGN §6.5).
pub const ABI_VERSION: u32 = 0;

/// A message from the host to a plugin.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Sets the plugin up as a node with these settings. The first message a plugin gets.
    Init {
        /// The [`ABI_VERSION`] of the host.
        abi_version: u32,
        /// The node's settings, in the encoding the plugin chose (ADR 0008).
        settings: Vec<u8>,
    },
    /// Asks the node to update, as [`Node::update`](achart_core::Node::update) does.
    Update {
        /// The step's time.
        now: Timestamp,
        /// Whether the node starts over, as [`Context::starting_over`](achart_core::Context)
        /// says.
        starting_over: bool,
        /// The changes on each input port since the last update.
        inputs: Vec<Vec<Change>>,
    },
}

impl Request {
    /// Encodes the request.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        match self {
            Self::Init {
                abi_version,
                settings,
            } => init(*abi_version, settings),
            Self::Update {
                now,
                starting_over,
                inputs,
            } => {
                let inputs: Vec<&[Change]> = inputs.iter().map(Vec::as_slice).collect();
                encode_update(*now, *starting_over, &inputs)
            }
        }
    }

    /// Decodes a request.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one request.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a request: an array")?;
        let tag = reader.uint("a request's tag: 0 or 1")?;
        let request = match (tag, fields) {
            (0, 3) => {
                let at = reader.at();
                let version = reader.uint("an ABI version")?;
                Self::Init {
                    abi_version: u32::try_from(version).map_err(|_overflow| {
                        DecodeError::Malformed {
                            expected: "an ABI version that fits in u32",
                            at,
                        }
                    })?,
                    settings: reader.bin("settings: a bin")?.to_vec(),
                }
            }
            (1, 4) => {
                let now = Timestamp(reader.int("a time: an integer")?);
                let starting_over = reader.bool("whether the node starts over: a bool")?;
                let len = reader.array("the changes per input: an array")?;
                let mut inputs = reader.vec(len);
                for _ in 0..len {
                    inputs.push(read_changes(&mut reader)?);
                }
                Self::Update {
                    now,
                    starting_over,
                    inputs,
                }
            }
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a request: tag 0 or 1, with its fields",
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(request)
    }
}

/// Encodes an Init request with the current [`ABI_VERSION`], without copying the settings into a
/// [`Request`] first.
///
/// # Errors
///
/// [`TooLarge`] if the settings are longer than `u32::MAX` bytes.
pub fn encode_init(settings: &[u8]) -> Result<Vec<u8>, TooLarge> {
    init(ABI_VERSION, settings)
}

fn init(abi_version: u32, settings: &[u8]) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(3);
    writer.uint(0);
    writer.uint(abi_version.into());
    writer.bin_len(settings.len());
    writer.raw(settings);
    writer.finish()
}

/// Encodes an Update request from the changes the graph holds, without copying them into a
/// [`Request`] first.
///
/// # Errors
///
/// [`TooLarge`] if a length doesn't fit in a `u32`.
pub fn encode_update(
    now: Timestamp,
    starting_over: bool,
    inputs: &[&[Change]],
) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(4);
    writer.uint(1);
    writer.int(now.0);
    writer.bool(starting_over);
    writer.array(inputs.len());
    for changes in inputs {
        write_changes(&mut writer, changes);
    }
    writer.finish()
}

/// A plugin's answer to a [`Request`].
#[derive(Clone, Debug, PartialEq)]
pub enum Response {
    /// The node's ports, in answer to Init, as [`Node::inputs`](achart_core::Node::inputs) and
    /// [`Node::outputs`](achart_core::Node::outputs) give them.
    Ports {
        /// What each input port needs.
        inputs: Vec<Schema>,
        /// What each output port gives.
        outputs: Vec<Schema>,
    },
    /// The changes on each output port, in answer to Update.
    Changes(Vec<Vec<Change>>),
    /// Why the plugin couldn't do what the request asked.
    Error(String),
}

impl Response {
    /// Encodes the response.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Ports { inputs, outputs } => {
                writer.array(3);
                writer.uint(0);
                for schemas in [inputs, outputs] {
                    writer.array(schemas.len());
                    for schema in schemas {
                        write_schema(&mut writer, schema);
                    }
                }
            }
            Self::Changes(outputs) => {
                writer.array(2);
                writer.uint(1);
                writer.array(outputs.len());
                for changes in outputs {
                    write_changes(&mut writer, changes);
                }
            }
            Self::Error(message) => {
                writer.array(2);
                writer.uint(2);
                writer.str(message);
            }
        }
        writer.finish()
    }

    /// Decodes a response.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one response.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a response: an array")?;
        let tag = reader.uint("a response's tag: 0 to 2")?;
        let response = match (tag, fields) {
            (0, 3) => {
                let inputs = read_schemas(&mut reader)?;
                let outputs = read_schemas(&mut reader)?;
                Self::Ports { inputs, outputs }
            }
            (1, 2) => {
                let len = reader.array("the changes per output: an array")?;
                let mut outputs = reader.vec(len);
                for _ in 0..len {
                    outputs.push(read_changes(&mut reader)?);
                }
                Self::Changes(outputs)
            }
            (2, 2) => Self::Error(reader.str("an error message: a str")?.into()),
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a response: tag 0 to 2, with its fields",
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(response)
    }
}

fn read_schemas(reader: &mut Reader<'_>) -> Result<Vec<Schema>, DecodeError> {
    let len = reader.array("a list of schemas: an array")?;
    let mut schemas = reader.vec(len);
    for _ in 0..len {
        schemas.push(read_schema(reader)?);
    }
    Ok(schemas)
}

#[cfg(test)]
mod tests;
