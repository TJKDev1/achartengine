//! The compute role's messages.

use achart_core::{Change, Rng, Schema, Timestamp};
use alloc::string::String;
use alloc::vec::Vec;

use crate::data::{read_port_changes, read_schema, write_port_changes, write_schema};
use crate::host_call::{CallResult, read_results, write_results};
use crate::manifest::Orders;
use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// The version of the messages, which Init carries so a plugin can refuse a host it wasn't
/// built for. It changes whenever the layout does, until the ABI is published (DESIGN §6.5).
///
/// A new request that a plugin may refuse doesn't change it, as long as the host keeps the
/// plugin working when it is refused: a plugin built before [`Request::OutputsFor`] answers it
/// with an error, and keeps its declared schemas (ADR 0043).
pub const ABI_VERSION: u32 = 9;

/// The tags of [`Request`]'s variants.
const INIT: u64 = 0;
const UPDATE: u64 = 1;
const OUTPUTS_FOR: u64 = 2;

/// The tags of [`Response`]'s variants.
const PORTS: u64 = 0;
const CHANGES: u64 = 1;
const ERROR: u64 = 2;
const OUTPUTS: u64 = 3;

/// A message from the host to a plugin.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Sets the plugin up as a node with these settings. The first message a plugin gets.
    Init {
        /// The [`ABI_VERSION`] of the host.
        abi_version: u32,
        /// The node's settings, in the encoding the plugin chose (ADR 0008).
        settings: Vec<u8>,
        /// The orders the plugin was granted, or `None` without the `orders` permission, so a
        /// plugin built only for live trading can refuse paper (ADR 0031).
        orders: Option<Orders>,
    },
    /// Asks the node to update, as [`Node::update`](achart_core::Node::update) does.
    Update {
        /// The step's time.
        now: Timestamp,
        /// Whether the node starts over, as [`Context::starting_over`](achart_core::Context)
        /// says.
        starting_over: bool,
        /// The node's random number generator. The plugin draws from it and sends it back in
        /// [`Response::Changes`].
        rng: Rng,
        /// The changes on each input port since the last update.
        inputs: Vec<Vec<Change>>,
        /// The results of the plugin's I/O calls that finished since the last update, in the
        /// order the host received them (ADR 0014).
        results: Vec<CallResult>,
    },
    /// Asks for the node's output schemas given the schemas feeding its inputs, as
    /// [`Node::outputs_for`](achart_core::Node::outputs_for) does (ADR 0032). The plugin
    /// answers with [`Response::Outputs`]. A plugin built before this request answers it with
    /// [`Response::Error`], since it can't decode it (ADR 0043).
    OutputsFor {
        /// The schema of the output feeding each input port, in port order.
        inputs: Vec<Schema>,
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
                orders,
            } => encode_init_with(*abi_version, settings, *orders),
            Self::Update {
                now,
                starting_over,
                rng,
                inputs,
                results,
            } => encode_update_of(*now, *starting_over, rng, inputs, results),
            Self::OutputsFor { inputs } => encode_outputs_for(inputs),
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
        let tag = reader.uint("a request's tag: 0 to 2")?;
        let request = match (tag, fields) {
            (INIT, 4) => Self::Init {
                abi_version: read_abi_version(&mut reader)?,
                settings: reader.bin("settings: a bin")?.to_vec(),
                orders: read_granted_orders(&mut reader)?,
            },
            (UPDATE, 6) => Self::Update {
                now: Timestamp(reader.int("a time: an integer")?),
                starting_over: reader.bool("whether the node starts over: a bool")?,
                rng: read_rng(&mut reader)?,
                inputs: read_port_changes(&mut reader)?,
                results: read_results(&mut reader)?,
            },
            (OUTPUTS_FOR, 2) => Self::OutputsFor {
                inputs: read_schemas(&mut reader)?,
            },
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a request: tag 0 to 2, with its fields",
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(request)
    }
}

/// Encodes an Init request with the current [`ABI_VERSION`], without copying the settings into a
/// [`Request`] first. `orders` is what the plugin was granted, if anything.
///
/// # Errors
///
/// [`TooLarge`] if the settings are longer than `u32::MAX` bytes.
pub fn encode_init(settings: &[u8], orders: Option<Orders>) -> Result<Vec<u8>, TooLarge> {
    encode_init_with(ABI_VERSION, settings, orders)
}

fn encode_init_with(
    abi_version: u32,
    settings: &[u8],
    orders: Option<Orders>,
) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(4);
    writer.uint(INIT);
    writer.uint(abi_version.into());
    writer.bin_len(settings.len());
    writer.raw(settings);
    match orders {
        Some(orders) => writer.bool(matches!(orders, Orders::Live)),
        None => writer.nil(),
    }
    writer.finish()
}

/// Init's granted orders: nil without the permission, or whether they're live, the bool the
/// manifest writes for `orders` too.
fn read_granted_orders(reader: &mut Reader<'_>) -> Result<Option<Orders>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    let live = reader.bool("the granted orders: nil or a bool")?;
    Ok(Some(if live { Orders::Live } else { Orders::Paper }))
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
    rng: &Rng,
    inputs: &[&[Change]],
    results: &[CallResult],
) -> Result<Vec<u8>, TooLarge> {
    encode_update_of(now, starting_over, rng, inputs, results)
}

/// [`encode_update`] for changes held either way, borrowed or in a [`Request`].
fn encode_update_of<C: AsRef<[Change]>>(
    now: Timestamp,
    starting_over: bool,
    rng: &Rng,
    inputs: &[C],
    results: &[CallResult],
) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(6);
    writer.uint(UPDATE);
    writer.int(now.0);
    writer.bool(starting_over);
    write_rng(&mut writer, rng);
    write_port_changes(&mut writer, inputs);
    write_results(&mut writer, results);
    writer.finish()
}

/// Encodes an `OutputsFor` request for the schemas feeding a node's inputs, without copying them
/// into a [`Request`] first.
///
/// # Errors
///
/// [`TooLarge`] if a length doesn't fit in a `u32`.
pub fn encode_outputs_for(inputs: &[Schema]) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(2);
    writer.uint(OUTPUTS_FOR);
    write_schemas(&mut writer, inputs);
    writer.finish()
}

/// Writes a generator's state as an array of its four words.
fn write_rng(writer: &mut Writer, rng: &Rng) {
    let state = rng.state();
    writer.array(state.len());
    for word in state {
        writer.uint(word);
    }
}

/// Reads a generator's state, which can't be all zeros.
fn read_rng(reader: &mut Reader<'_>) -> Result<Rng, DecodeError> {
    let at = reader.at();
    reader.fields(4, "a generator's state: an array of 4 integers")?;
    let mut state = [0; 4];
    for word in &mut state {
        *word = reader.uint("a word of a generator's state: an integer")?;
    }
    Rng::from_state(state).ok_or(DecodeError::Malformed {
        expected: "a generator's state: not all zeros",
        at,
    })
}

/// Reads an Init's version, which must fit in a `u32`.
pub(crate) fn read_abi_version(reader: &mut Reader<'_>) -> Result<u32, DecodeError> {
    let at = reader.at();
    let version = reader.uint("an ABI version")?;
    u32::try_from(version).map_err(|_overflow| DecodeError::Malformed {
        expected: "an ABI version that fits in u32",
        at,
    })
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
    /// The node's changes, in answer to Update.
    Changes {
        /// The changes on each output port.
        outputs: Vec<Vec<Change>>,
        /// The generator from the request, after the plugin drew from it.
        rng: Rng,
    },
    /// Why the plugin couldn't do what the request asked.
    Error(String),
    /// The node's output schemas, in answer to `OutputsFor`, as
    /// [`Node::outputs_for`](achart_core::Node::outputs_for) gives them.
    Outputs(Vec<Schema>),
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
                writer.uint(PORTS);
                write_schemas(&mut writer, inputs);
                write_schemas(&mut writer, outputs);
            }
            Self::Changes { outputs, rng } => {
                writer.array(3);
                writer.uint(CHANGES);
                write_port_changes(&mut writer, outputs);
                write_rng(&mut writer, rng);
            }
            Self::Error(message) => {
                writer.array(2);
                writer.uint(ERROR);
                writer.str(message);
            }
            Self::Outputs(outputs) => {
                writer.array(2);
                writer.uint(OUTPUTS);
                write_schemas(&mut writer, outputs);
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
        let tag = reader.uint("a response's tag: 0 to 3")?;
        let response = match (tag, fields) {
            (PORTS, 3) => Self::Ports {
                inputs: read_schemas(&mut reader)?,
                outputs: read_schemas(&mut reader)?,
            },
            (CHANGES, 3) => Self::Changes {
                outputs: read_port_changes(&mut reader)?,
                rng: read_rng(&mut reader)?,
            },
            (ERROR, 2) => Self::Error(reader.str("an error message: a str")?.into()),
            (OUTPUTS, 2) => Self::Outputs(read_schemas(&mut reader)?),
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a response: tag 0 to 3, with its fields",
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(response)
    }
}

fn write_schemas(writer: &mut Writer, schemas: &[Schema]) {
    writer.array(schemas.len());
    for schema in schemas {
        write_schema(writer, schema);
    }
}

fn read_schemas(reader: &mut Reader<'_>) -> Result<Vec<Schema>, DecodeError> {
    let len = reader.array("a list of schemas: an array")?;
    let mut schemas = reader.vec_for(len);
    for _ in 0..len {
        schemas.push(read_schema(reader)?);
    }
    Ok(schemas)
}

#[cfg(test)]
mod tests;
