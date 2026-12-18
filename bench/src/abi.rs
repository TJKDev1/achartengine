//! Encoding and decoding the ABI's hot messages for each role (ADR 0001, ADR 0070).
//!
//! The host encodes requests and decodes responses; a plugin, through the SDK, does the
//! opposite with the same code. Each scenario handles one message [`REPEAT`] times, so it runs
//! long enough for its count to be steady.

use achart_abi::{Request, Response};
use achart_core::{Change, Column, ColumnValues, Context, Dataset, Rng, Timestamp};

use crate::Error;
use crate::rows::Walk;
use crate::{SEED, standard};

/// How many times a scenario encodes or decodes its message.
pub const REPEAT: usize = 100;

/// A hot message of a role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    /// A compute plugin's Init, with an SMA's settings.
    ComputeInit,
    /// A compute plugin's Update with one appended bar on its one input.
    ComputeUpdate,
    /// A compute plugin's answer to it: one appended row.
    ComputeChanges,
    /// A sink's Update with one appended bar. A sink answers with no changes.
    SinkUpdate,
    /// A source's Update, which has no inputs.
    SourceUpdate,
    /// A source's answer that appends 1,000 bars.
    SourceChanges,
}

impl Message {
    /// Every message.
    pub const ALL: [Self; 6] = [
        Self::ComputeInit,
        Self::ComputeUpdate,
        Self::ComputeChanges,
        Self::SinkUpdate,
        Self::SourceUpdate,
        Self::SourceChanges,
    ];

    /// The message's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ComputeInit => "compute_init",
            Self::ComputeUpdate => "compute_update",
            Self::ComputeChanges => "compute_changes",
            Self::SinkUpdate => "sink_update",
            Self::SourceUpdate => "source_update",
            Self::SourceChanges => "source_changes",
        }
    }
}

/// What a scenario encodes: a request, in the parts the host encodes an Update from, or a
/// response.
#[derive(Clone, Debug)]
enum Value {
    Init(Request),
    Update { inputs: Vec<Vec<Change>> },
    Response(Response),
}

/// One message, ready to encode and in its encoded bytes, ready to decode.
#[derive(Clone, Debug)]
pub struct Abi {
    value: Value,
    bytes: Vec<u8>,
}

impl Abi {
    /// The message `message`.
    ///
    /// # Errors
    ///
    /// If the bars can't be made or the message doesn't encode.
    pub fn new(message: Message) -> Result<Self, Error> {
        let mut walk = Walk::new()?;
        let value = match message {
            Message::ComputeInit => Value::Init(Request::Init {
                abi_version: achart_abi::ABI_VERSION,
                settings: standard::indicator_settings(standard::SMA_PERIOD)?,
                orders: None,
            }),
            Message::ComputeUpdate | Message::SinkUpdate => Value::Update {
                inputs: vec![vec![Change::Append(walk.next_bar()?)]],
            },
            Message::SourceUpdate => Value::Update { inputs: Vec::new() },
            Message::ComputeChanges => Value::Response(changes(sma_row(&mut walk)?)),
            Message::SourceChanges => Value::Response(changes(walk.bars(1_000)?)),
        };
        let mut abi = Self {
            value,
            bytes: Vec::new(),
        };
        abi.bytes = abi.encode_once()?;
        Ok(abi)
    }

    /// Encodes the message [`REPEAT`] times. Returns the bytes of the last.
    ///
    /// # Errors
    ///
    /// If the message doesn't encode.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        for _ in 0..REPEAT {
            bytes = self.encode_once()?;
        }
        Ok(bytes)
    }

    /// Decodes the message's bytes [`REPEAT`] times, as a request or a response. Returns how
    /// many decoded.
    ///
    /// # Errors
    ///
    /// If the bytes don't decode.
    pub fn decode(&self) -> Result<usize, Error> {
        let mut decoded = 0;
        for _ in 0..REPEAT {
            let fine = match self.value {
                Value::Init(_) | Value::Update { .. } => Request::decode(&self.bytes).is_ok(),
                Value::Response(_) => Response::decode(&self.bytes).is_ok(),
            };
            if !fine {
                return Err(Error::new("the message didn't decode"));
            }
            decoded += 1;
        }
        Ok(decoded)
    }

    fn encode_once(&self) -> Result<Vec<u8>, Error> {
        let encoded = match &self.value {
            Value::Init(request) => request.encode(),
            Value::Update { inputs } => {
                let mut rng = Rng::new(SEED);
                let mut context = Context::new(Timestamp(1), &mut rng, false);
                let inputs: Vec<&[Change]> = inputs.iter().map(Vec::as_slice).collect();
                achart_abi::encode_update(&mut context, &inputs, &[])
            }
            Value::Response(response) => response.encode(),
        };
        encoded.map_err(|error| Error::context("encoding", error))
    }
}

/// A Changes response that appends `rows` to the one output.
fn changes(rows: Dataset) -> Response {
    Response::Changes {
        outputs: vec![vec![Change::Append(rows)]],
        rng: Rng::new(SEED),
        update_again: false,
    }
}

/// One row of an SMA's output: a time and the average.
fn sma_row(walk: &mut Walk) -> Result<Dataset, Error> {
    let bar = walk.next_bar()?;
    let time = achart_series::rows::time_key(&bar)
        .ok()
        .and_then(|times| times.first().copied())
        .ok_or_else(|| Error::new("a bar without a time"))?;
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(vec![time])),
            Column::new("sma", ColumnValues::F64(vec![100.25])),
        ],
        Some("time"),
    )
    .map_err(|error| Error::context("an SMA row", error))
}
