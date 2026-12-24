//! Versioned, deterministic binary codec for [`Recording`].
//!
//! All integers are little-endian and all `f64` `NaN` values are canonicalized on both encode
//! and decode. Decoding rejects oversized inputs, unknown versions, truncated or malformed
//! fields, invalid datasets, all-zero generator states, and trailing bytes without ever
//! pre-allocating past the bytes left in the input.

use achart_abi::manifest::{Orders, Role};
use achart_abi::{CallResult, ErrorKind, HostError, HostResponse};
use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Dataset, DatasetError,
    Licence, LicenceRule, NodeDescription, Precision, Rng, Schema, StrValues, Timestamp, Unit,
    Validity,
};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use super::hash::canonical_bits;
use super::{
    HostCallKind, PortHash, RecordedCallResult, RecordedHostCall, RecordedOutputsFor, RecordedStep,
    Recording, StepOutcome, StoreReadMarker, check_recording_export_licence,
};

/// 8-byte header magic identifying a node recording file.
const MAGIC: [u8; 8] = *b"ACHREC\0\0";

/// Current binary format version written by [`Recording::encode`] and accepted by
/// [`Recording::decode`].
pub const RECORDING_FORMAT_VERSION: u32 = 1;

/// Default maximum encoded size accepted by [`Recording::decode`]: 64 MiB.
pub const MAX_RECORDING_BYTES: usize = 64 * 1024 * 1024;

/// Why encoding a [`Recording`] failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingEncodeError {
    /// A dataset in the recording forbids exporting rows (ADR 0016, ADR 0074).
    ExportForbidden,
    /// The recording's role is not a graph node role (`Tool`, `Series`, or `Shell`).
    NotANodeRole,
    /// A string, byte slice, or list length exceeded `u32::MAX`.
    TooLarge,
}

impl fmt::Display for RecordingEncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExportForbidden => {
                f.write_str("the recording holds rows whose licence forbids export (ADR 0016)")
            }
            Self::NotANodeRole => {
                f.write_str("a node recording requires a compute, sink, or panel role")
            }
            Self::TooLarge => f.write_str("a length in the recording exceeds u32::MAX"),
        }
    }
}

impl core::error::Error for RecordingEncodeError {}

/// Why decoding a [`Recording`] from bytes failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingDecodeError {
    /// Input exceeds the decoder's byte limit.
    TooLarge {
        /// Actual byte length of the input.
        len: usize,
        /// Maximum allowed byte length.
        max: usize,
    },
    /// Input does not begin with the 8-byte `ACHREC\0\0` magic header.
    InvalidMagic,
    /// Header names a format version this build does not support.
    UnsupportedVersion {
        /// The version read from the header.
        version: u32,
    },
    /// A value at byte `at` is truncated or does not match `expected`.
    Malformed {
        /// Description of what the format expects at `at`.
        expected: &'static str,
        /// Byte offset from the start of the input.
        at: usize,
    },
    /// A decoded dataset violates `Dataset::new` invariants (such as an unsorted key).
    InvalidDataset(DatasetError),
    /// The recording ended cleanly at `at`, but extra bytes follow.
    TrailingBytes {
        /// Byte offset of the first trailing byte.
        at: usize,
    },
}

impl fmt::Display for RecordingDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { len, max } => {
                write!(f, "recording is {len} bytes, past the limit of {max}")
            }
            Self::InvalidMagic => {
                f.write_str("recording does not start with the ACHREC magic header")
            }
            Self::UnsupportedVersion { version } => write!(
                f,
                "unsupported recording format version {version} (expected {RECORDING_FORMAT_VERSION})"
            ),
            Self::Malformed { expected, at } => write!(f, "expected {expected} at byte {at}"),
            Self::InvalidDataset(error) => write!(f, "invalid dataset in recording: {error}"),
            Self::TrailingBytes { at } => {
                write!(f, "recording ended at byte {at}, but trailing bytes follow")
            }
        }
    }
}

impl core::error::Error for RecordingDecodeError {}

impl Recording {
    /// Encodes the recording into versioned, deterministic little-endian bytes.
    ///
    /// # Errors
    ///
    /// - [`RecordingEncodeError::ExportForbidden`] if any dataset in the recording has a column
    ///   whose licence forbids `export` (ADR 0016, ADR 0074).
    /// - [`RecordingEncodeError::NotANodeRole`] if [`role`](Self::role) is not `Compute`, `Sink`,
    ///   or `Panel`.
    /// - [`RecordingEncodeError::TooLarge`] if any collection, string, or byte slice is longer
    ///   than `u32::MAX`.
    pub fn encode(&self) -> Result<Vec<u8>, RecordingEncodeError> {
        let role_tag = encode_role_tag(self.role)?;
        if check_recording_export_licence(self).is_err() {
            return Err(RecordingEncodeError::ExportForbidden);
        }
        let mut writer = Writer::default();
        self.write(&mut writer, role_tag);
        writer.finish()
    }

    fn write(&self, writer: &mut Writer, role_tag: u8) {
        writer.raw(&MAGIC);
        writer.u32(RECORDING_FORMAT_VERSION);
        writer.str(&self.description.kind);
        writer.bytes(&self.description.settings);
        writer.u32(self.description.settings_version);
        writer.u8(role_tag);
        writer.u8(encode_orders_tag(self.orders));
        writer.u64(self.fuel);
        write_schemas(writer, &self.inputs);
        write_schemas(writer, &self.outputs);
        write_host_calls(writer, &self.init_host_calls);
        write_rng(writer, self.initial_rng.as_ref());
        write_outputs_for_list(writer, &self.outputs_for);
        write_steps(writer, &self.steps);
    }

    /// Decodes a recording written by [`encode`](Self::encode), rejecting inputs over
    /// [`MAX_RECORDING_BYTES`].
    ///
    /// # Errors
    ///
    /// Returns [`RecordingDecodeError`] if the input is too large, has a wrong magic header or
    /// unsupported format version, is truncated or malformed, contains an invalid dataset, or has
    /// trailing bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, RecordingDecodeError> {
        Self::decode_with_limit(bytes, MAX_RECORDING_BYTES)
    }

    /// As [`decode`](Self::decode), enforcing `max_bytes` as the maximum input size.
    ///
    /// # Errors
    ///
    /// As [`decode`](Self::decode).
    pub fn decode_with_limit(bytes: &[u8], max_bytes: usize) -> Result<Self, RecordingDecodeError> {
        if bytes.len() > max_bytes {
            return Err(RecordingDecodeError::TooLarge {
                len: bytes.len(),
                max: max_bytes,
            });
        }
        let mut reader = Reader::new(bytes);
        read_header(&mut reader)?;
        let description = read_description(&mut reader)?;
        let role = read_role(&mut reader)?;
        let orders = read_orders(&mut reader)?;
        let fuel = reader.u64("fuel: a u64")?;
        let inputs = read_schemas(&mut reader)?;
        let outputs = read_schemas(&mut reader)?;
        let init_host_calls = read_host_calls(&mut reader)?;
        let initial_rng = read_rng(&mut reader)?;
        let outputs_for_at = reader.at();
        let outputs_for = read_outputs_for_list(&mut reader)?;
        let steps_at = reader.at();
        let steps = read_steps(&mut reader)?;
        reader.end()?;
        validate_decoded_recording(
            initial_rng.is_some(),
            &outputs_for,
            outputs_for_at,
            &steps,
            steps_at,
        )?;
        Ok(Self {
            description,
            role,
            orders,
            fuel,
            inputs,
            outputs,
            init_host_calls,
            initial_rng,
            outputs_for,
            steps,
        })
    }
}

fn validate_decoded_recording(
    has_rng: bool,
    outputs_for: &[RecordedOutputsFor],
    outputs_for_at: usize,
    steps: &[RecordedStep],
    steps_at: usize,
) -> Result<(), RecordingDecodeError> {
    if !steps.is_empty() && !has_rng {
        return Err(RecordingDecodeError::Malformed {
            expected: "initial rng when recording contains steps",
            at: steps_at,
        });
    }
    let mut prev_before_step = 0;
    for entry in outputs_for {
        if entry.before_step > steps.len() || entry.before_step < prev_before_step {
            return Err(RecordingDecodeError::Malformed {
                expected: "OutputsFor before_step in ascending order within steps.len()",
                at: outputs_for_at,
            });
        }
        prev_before_step = entry.before_step;
    }
    Ok(())
}

fn read_header(reader: &mut Reader<'_>) -> Result<(), RecordingDecodeError> {
    let magic = reader
        .take(MAGIC.len(), "magic header")
        .map_err(|_truncated| RecordingDecodeError::InvalidMagic)?;
    if magic != MAGIC {
        return Err(RecordingDecodeError::InvalidMagic);
    }
    let version = reader.u32("format version: a u32")?;
    if version != RECORDING_FORMAT_VERSION {
        return Err(RecordingDecodeError::UnsupportedVersion { version });
    }
    Ok(())
}

fn read_description(reader: &mut Reader<'_>) -> Result<NodeDescription, RecordingDecodeError> {
    let kind = reader.str("node description kind: a str")?.into();
    let settings = reader.bytes("node description settings: bytes")?.to_vec();
    let settings_version = reader.u32("settings_version: a u32")?;
    Ok(NodeDescription {
        kind,
        settings,
        settings_version,
    })
}

const fn encode_role_tag(role: Role) -> Result<u8, RecordingEncodeError> {
    match role {
        Role::Compute => Ok(0),
        Role::Sink => Ok(1),
        Role::Panel => Ok(4),
        Role::Tool | Role::Series | Role::Shell => Err(RecordingEncodeError::NotANodeRole),
    }
}

fn read_role(reader: &mut Reader<'_>) -> Result<Role, RecordingDecodeError> {
    let at = reader.at();
    match reader.u8("role tag: 0, 1, or 4")? {
        0 => Ok(Role::Compute),
        1 => Ok(Role::Sink),
        4 => Ok(Role::Panel),
        _ => Err(RecordingDecodeError::Malformed {
            expected: "role tag: 0 (compute), 1 (sink), or 4 (panel)",
            at,
        }),
    }
}

const fn encode_orders_tag(orders: Option<Orders>) -> u8 {
    match orders {
        None => 0,
        Some(Orders::Paper) => 1,
        Some(Orders::Live) => 2,
    }
}

fn read_orders(reader: &mut Reader<'_>) -> Result<Option<Orders>, RecordingDecodeError> {
    let at = reader.at();
    match reader.u8("orders grant tag: 0, 1, or 2")? {
        0 => Ok(None),
        1 => Ok(Some(Orders::Paper)),
        2 => Ok(Some(Orders::Live)),
        _ => Err(RecordingDecodeError::Malformed {
            expected: "orders grant tag: 0 (none), 1 (paper), or 2 (live)",
            at,
        }),
    }
}

fn write_rng(writer: &mut Writer, rng: Option<&Rng>) {
    match rng {
        None => writer.u8(0),
        Some(rng) => {
            writer.u8(1);
            for word in rng.state() {
                writer.u64(word);
            }
        }
    }
}

fn read_rng(reader: &mut Reader<'_>) -> Result<Option<Rng>, RecordingDecodeError> {
    let at = reader.at();
    if !reader.option_tag("initial rng presence: 0 or 1")? {
        return Ok(None);
    }
    let state = [
        reader.u64("rng s0")?,
        reader.u64("rng s1")?,
        reader.u64("rng s2")?,
        reader.u64("rng s3")?,
    ];
    Rng::from_state(state)
        .map(Some)
        .ok_or(RecordingDecodeError::Malformed {
            expected: "non-zero rng state",
            at,
        })
}

fn write_schemas(writer: &mut Writer, schemas: &[Schema]) {
    writer.len(schemas.len());
    for schema in schemas {
        write_schema(writer, schema);
    }
}

fn read_schemas(reader: &mut Reader<'_>) -> Result<Vec<Schema>, RecordingDecodeError> {
    // Each schema has at least columns len (4) + key option (1) + tags len (4) = 9 bytes.
    let len = reader.len("schema list length", 9)?;
    let mut schemas = Vec::with_capacity(len);
    for _ in 0..len {
        schemas.push(read_schema(reader)?);
    }
    Ok(schemas)
}

fn write_schema(writer: &mut Writer, schema: &Schema) {
    writer.len(schema.columns.len());
    for column in &schema.columns {
        writer.str(&column.name);
        writer.u8(column_type_tag(column.column_type));
    }
    match schema.key {
        None => writer.u8(0),
        Some(key) => {
            writer.u8(1);
            writer.u8(column_type_tag(key));
        }
    }
    writer.len(schema.tags.len());
    for tag in &schema.tags {
        writer.str(tag);
    }
}

fn read_schema(reader: &mut Reader<'_>) -> Result<Schema, RecordingDecodeError> {
    // Each column spec takes at least 4 (str len) + 1 (type) = 5 bytes.
    let col_len = reader.len("schema column count", 5)?;
    let mut columns = Vec::with_capacity(col_len);
    for _ in 0..col_len {
        let name = reader.str("schema column name")?;
        let column_type = read_column_type(reader)?;
        columns.push(ColumnSpec::new(name, column_type));
    }
    let key = if reader.option_tag("schema key presence")? {
        Some(read_column_type(reader)?)
    } else {
        None
    };
    let tag_len = reader.len("schema tag count", 4)?;
    let mut tags = Vec::with_capacity(tag_len);
    for _ in 0..tag_len {
        tags.push(reader.str("schema tag")?.into());
    }
    Ok(Schema { columns, key, tags })
}

fn write_outputs_for_list(writer: &mut Writer, entries: &[RecordedOutputsFor]) {
    writer.len(entries.len());
    for entry in entries {
        writer.len(entry.before_step);
        write_schemas(writer, &entry.inputs);
        write_host_calls(writer, &entry.host_calls);
        match &entry.outputs {
            None => writer.u8(0),
            Some(outputs) => {
                writer.u8(1);
                write_schemas(writer, outputs);
            }
        }
    }
}

fn read_outputs_for_list(
    reader: &mut Reader<'_>,
) -> Result<Vec<RecordedOutputsFor>, RecordingDecodeError> {
    // Minimum size: before_step (4) + inputs len (4) + calls len (4) + outputs option (1) = 13.
    let len = reader.len("OutputsFor list length", 13)?;
    let mut entries = Vec::with_capacity(len);
    for _ in 0..len {
        let before_step = reader.u32_as_usize("OutputsFor before_step")?;
        let inputs = read_schemas(reader)?;
        let host_calls = read_host_calls(reader)?;
        let outputs = if reader.option_tag("OutputsFor outputs presence")? {
            Some(read_schemas(reader)?)
        } else {
            None
        };
        entries.push(RecordedOutputsFor {
            before_step,
            inputs,
            host_calls,
            outputs,
        });
    }
    Ok(entries)
}

fn write_steps(writer: &mut Writer, steps: &[RecordedStep]) {
    writer.len(steps.len());
    for step in steps {
        writer.i64(step.now.0);
        writer.bool(step.starting_over);
        match step.load_older {
            None => writer.u8(0),
            Some(ts) => {
                writer.u8(1);
                writer.i64(ts.0);
            }
        }
        write_port_changes(writer, &step.inputs);
        write_call_results(writer, &step.results);
        write_host_calls(writer, &step.host_calls);
        write_step_outcome(writer, &step.outcome);
    }
}

fn read_steps(reader: &mut Reader<'_>) -> Result<Vec<RecordedStep>, RecordingDecodeError> {
    // Minimum step: now(8) + starting_over(1) + load_older(1) + inputs(4) + results(4) +
    // host_calls(4) + outcome tag(1) = 23 bytes.
    let len = reader.len("steps count", 23)?;
    let mut steps = Vec::with_capacity(len);
    for _ in 0..len {
        let now = Timestamp(reader.i64("step timestamp")?);
        let starting_over = reader.bool("starting_over flag")?;
        let load_older = if reader.option_tag("load_older presence")? {
            Some(Timestamp(reader.i64("load_older timestamp")?))
        } else {
            None
        };
        let inputs = read_port_changes(reader)?;
        let results = read_call_results(reader)?;
        let host_calls = read_host_calls(reader)?;
        let outcome = read_step_outcome(reader)?;
        steps.push(RecordedStep {
            now,
            starting_over,
            load_older,
            inputs,
            results,
            host_calls,
            outcome,
        });
    }
    Ok(steps)
}

fn write_step_outcome(writer: &mut Writer, outcome: &StepOutcome) {
    match outcome {
        StepOutcome::Changes {
            outputs,
            port_hashes,
            outputs_hash,
            update_again,
        } => {
            writer.u8(0);
            write_port_changes(writer, outputs);
            writer.len(port_hashes.len());
            for hash in port_hashes {
                match *hash {
                    PortHash::Empty => writer.u8(0),
                    PortHash::Dataset(value) => {
                        writer.u8(1);
                        writer.u64(value);
                    }
                    PortHash::Unanchored => writer.u8(2),
                }
            }
            match *outputs_hash {
                None => writer.u8(0),
                Some(value) => {
                    writer.u8(1);
                    writer.u64(value);
                }
            }
            writer.bool(*update_again);
        }
        StepOutcome::Error(message) => {
            writer.u8(1);
            writer.str(message);
        }
    }
}

fn read_step_outcome(reader: &mut Reader<'_>) -> Result<StepOutcome, RecordingDecodeError> {
    let at = reader.at();
    match reader.u8("step outcome tag: 0 or 1")? {
        0 => read_changes_outcome(reader, at),
        1 => Ok(StepOutcome::Error(reader.str("step error message")?.into())),
        _ => Err(RecordingDecodeError::Malformed {
            expected: "step outcome tag: 0 (changes) or 1 (error)",
            at,
        }),
    }
}

fn read_changes_outcome(
    reader: &mut Reader<'_>,
    outcome_at: usize,
) -> Result<StepOutcome, RecordingDecodeError> {
    let outputs = read_port_changes(reader)?;
    let hash_at = reader.at();
    let hash_len = reader.len("port hashes count", 1)?;
    if hash_len != outputs.len() {
        return Err(RecordingDecodeError::Malformed {
            expected: "one port hash per output port",
            at: hash_at,
        });
    }
    let mut port_hashes = Vec::with_capacity(hash_len);
    for _ in 0..hash_len {
        let at = reader.at();
        let entry = match reader.u8("port hash tag: 0, 1, or 2")? {
            0 => PortHash::Empty,
            1 => PortHash::Dataset(reader.u64("port dataset hash")?),
            2 => PortHash::Unanchored,
            _ => {
                return Err(RecordingDecodeError::Malformed {
                    expected: "port hash tag: 0 (empty), 1 (dataset), or 2 (unanchored)",
                    at,
                });
            }
        };
        port_hashes.push(entry);
    }
    let outputs_hash = if reader.option_tag("outputs hash presence")? {
        Some(reader.u64("combined outputs hash")?)
    } else {
        None
    };
    let update_again = reader.bool("update_again flag")?;
    let has_unanchored = port_hashes
        .iter()
        .any(|hash| matches!(hash, PortHash::Unanchored));
    if has_unanchored != outputs_hash.is_none() {
        return Err(RecordingDecodeError::Malformed {
            expected: "outputs_hash present iff every port is anchored",
            at: outcome_at,
        });
    }
    Ok(StepOutcome::Changes {
        outputs,
        port_hashes,
        outputs_hash,
        update_again,
    })
}

fn write_host_calls(writer: &mut Writer, calls: &[RecordedHostCall]) {
    writer.len(calls.len());
    for call in calls {
        writer.u8(host_call_kind_tag(call.kind));
        write_host_response(writer, &call.response);
    }
}

fn read_host_calls(reader: &mut Reader<'_>) -> Result<Vec<RecordedHostCall>, RecordingDecodeError> {
    // Each call takes at least kind(1) + response tag(1) = 2 bytes.
    let len = reader.len("host calls count", 2)?;
    let mut calls = Vec::with_capacity(len);
    for _ in 0..len {
        let kind = read_host_call_kind(reader)?;
        let response = read_host_response(reader)?;
        calls.push(RecordedHostCall { kind, response });
    }
    Ok(calls)
}

fn write_host_response(writer: &mut Writer, response: &HostResponse) {
    match response {
        HostResponse::Done => writer.u8(0),
        HostResponse::Pending { id } => {
            writer.u8(1);
            writer.u64(*id);
        }
        HostResponse::Error(error) => {
            writer.u8(2);
            write_host_error(writer, error);
        }
        HostResponse::Value(bytes) => {
            writer.u8(3);
            writer.bytes(bytes);
        }
    }
}

fn read_host_response(reader: &mut Reader<'_>) -> Result<HostResponse, RecordingDecodeError> {
    let at = reader.at();
    match reader.u8("host response tag: 0 to 3")? {
        0 => Ok(HostResponse::Done),
        1 => Ok(HostResponse::Pending {
            id: reader.u64("pending call id")?,
        }),
        2 => Ok(HostResponse::Error(read_host_error(reader)?)),
        3 => Ok(HostResponse::Value(
            reader.bytes("host response value bytes")?.to_vec(),
        )),
        _ => Err(RecordingDecodeError::Malformed {
            expected: "host response tag: 0 to 3",
            at,
        }),
    }
}

fn write_call_results(writer: &mut Writer, results: &[RecordedCallResult]) {
    writer.len(results.len());
    for result in results {
        match result {
            RecordedCallResult::Call(call) => {
                writer.u8(0);
                writer.u64(call.id);
                match &call.outcome {
                    Ok(value) => {
                        writer.u8(0);
                        writer.bytes(value);
                    }
                    Err(error) => {
                        writer.u8(1);
                        write_host_error(writer, error);
                    }
                }
            }
            RecordedCallResult::StoreRead(marker) => {
                writer.u8(1);
                writer.u64(marker.id);
                writer.str(&marker.key);
                match marker.len {
                    None => writer.u8(0),
                    Some(len) => {
                        writer.u8(1);
                        writer.u64(usize_to_u64(len));
                    }
                }
            }
        }
    }
}

fn read_call_results(
    reader: &mut Reader<'_>,
) -> Result<Vec<RecordedCallResult>, RecordingDecodeError> {
    // Minimum call result: tag(1) + id(8) + outcome/key(5) = 14 bytes.
    let len = reader.len("call results count", 14)?;
    let mut results = Vec::with_capacity(len);
    for _ in 0..len {
        let at = reader.at();
        let entry = match reader.u8("call result tag: 0 or 1")? {
            0 => read_plain_call_result(reader)?,
            1 => read_store_read_marker(reader)?,
            _ => {
                return Err(RecordingDecodeError::Malformed {
                    expected: "call result tag: 0 (call) or 1 (store read marker)",
                    at,
                });
            }
        };
        results.push(entry);
    }
    Ok(results)
}

fn read_plain_call_result(
    reader: &mut Reader<'_>,
) -> Result<RecordedCallResult, RecordingDecodeError> {
    let id = reader.u64("call result id")?;
    let at = reader.at();
    let outcome = match reader.u8("call result outcome tag: 0 or 1")? {
        0 => Ok(reader.bytes("call result value bytes")?.to_vec()),
        1 => Err(read_host_error(reader)?),
        _ => {
            return Err(RecordingDecodeError::Malformed {
                expected: "call result outcome tag: 0 (ok) or 1 (error)",
                at,
            });
        }
    };
    Ok(RecordedCallResult::Call(CallResult { id, outcome }))
}

fn read_store_read_marker(
    reader: &mut Reader<'_>,
) -> Result<RecordedCallResult, RecordingDecodeError> {
    let id = reader.u64("store read marker id")?;
    let key = reader.str("store read marker key")?.into();
    let len = if reader.option_tag("store read length presence")? {
        let at = reader.at();
        let raw = reader.u64("store read byte length")?;
        Some(
            usize::try_from(raw).map_err(|_overflow| RecordingDecodeError::Malformed {
                expected: "store read byte length fitting in usize",
                at,
            })?,
        )
    } else {
        None
    };
    Ok(RecordedCallResult::StoreRead(StoreReadMarker {
        id,
        key,
        len,
    }))
}

fn write_host_error(writer: &mut Writer, error: &HostError) {
    writer.u8(error_kind_tag(error.kind));
    writer.str(&error.message);
}

fn read_host_error(reader: &mut Reader<'_>) -> Result<HostError, RecordingDecodeError> {
    let at = reader.at();
    let kind = match reader.u8("host error kind: 0 to 4")? {
        0 => ErrorKind::Denied,
        1 => ErrorKind::UnknownCall,
        2 => ErrorKind::TooLarge,
        3 => ErrorKind::Malformed,
        4 => ErrorKind::Failed,
        _ => {
            return Err(RecordingDecodeError::Malformed {
                expected: "host error kind: 0 to 4",
                at,
            });
        }
    };
    let message = reader.str("host error message")?.into();
    Ok(HostError { kind, message })
}

const fn error_kind_tag(kind: ErrorKind) -> u8 {
    match kind {
        ErrorKind::Denied => 0,
        ErrorKind::UnknownCall => 1,
        ErrorKind::TooLarge => 2,
        ErrorKind::Malformed => 3,
        ErrorKind::Failed => 4,
    }
}

const fn host_call_kind_tag(kind: HostCallKind) -> u8 {
    match kind {
        HostCallKind::StorageGet => 1,
        HostCallKind::StorageSet => 2,
        HostCallKind::StorageDelete => 3,
        HostCallKind::StorageKeys => 4,
        HostCallKind::Forget => 5,
        HostCallKind::Http => 6,
        HostCallKind::Connect => 7,
        HostCallKind::Send => 8,
        HostCallKind::EventStream => 9,
        HostCallKind::Publish => 10,
        HostCallKind::Subscribe => 11,
        HostCallKind::CallService => 12,
        HostCallKind::Serve => 13,
        HostCallKind::Respond => 14,
        HostCallKind::HandleCommands => 15,
        HostCallKind::MeasureText => 16,
        HostCallKind::Shell => 17,
        HostCallKind::CommandState => 18,
        HostCallKind::WriteClipboard => 19,
        HostCallKind::CommandAvailability => 20,
        HostCallKind::ConnectionState => 21,
        HostCallKind::QuotedEntries => 22,
        HostCallKind::ReportQuotes => 23,
        HostCallKind::StorageClaim => 24,
        HostCallKind::RequestOrder => 25,
        HostCallKind::CanOrder => 26,
        HostCallKind::Invalid => 255,
    }
}

fn read_host_call_kind(reader: &mut Reader<'_>) -> Result<HostCallKind, RecordingDecodeError> {
    let at = reader.at();
    match reader.u8("host call kind tag")? {
        1 => Ok(HostCallKind::StorageGet),
        2 => Ok(HostCallKind::StorageSet),
        3 => Ok(HostCallKind::StorageDelete),
        4 => Ok(HostCallKind::StorageKeys),
        5 => Ok(HostCallKind::Forget),
        6 => Ok(HostCallKind::Http),
        7 => Ok(HostCallKind::Connect),
        8 => Ok(HostCallKind::Send),
        9 => Ok(HostCallKind::EventStream),
        10 => Ok(HostCallKind::Publish),
        11 => Ok(HostCallKind::Subscribe),
        12 => Ok(HostCallKind::CallService),
        13 => Ok(HostCallKind::Serve),
        14 => Ok(HostCallKind::Respond),
        15 => Ok(HostCallKind::HandleCommands),
        16 => Ok(HostCallKind::MeasureText),
        17 => Ok(HostCallKind::Shell),
        18 => Ok(HostCallKind::CommandState),
        19 => Ok(HostCallKind::WriteClipboard),
        20 => Ok(HostCallKind::CommandAvailability),
        21 => Ok(HostCallKind::ConnectionState),
        22 => Ok(HostCallKind::QuotedEntries),
        23 => Ok(HostCallKind::ReportQuotes),
        24 => Ok(HostCallKind::StorageClaim),
        25 => Ok(HostCallKind::RequestOrder),
        26 => Ok(HostCallKind::CanOrder),
        255 => Ok(HostCallKind::Invalid),
        _ => Err(RecordingDecodeError::Malformed {
            expected: "host call kind tag: 1 to 26 or 255",
            at,
        }),
    }
}

fn write_port_changes(writer: &mut Writer, ports: &[Vec<Change>]) {
    writer.len(ports.len());
    for changes in ports {
        write_changes(writer, changes);
    }
}

fn read_port_changes(reader: &mut Reader<'_>) -> Result<Vec<Vec<Change>>, RecordingDecodeError> {
    let len = reader.len("port changes count", 4)?;
    let mut ports = Vec::with_capacity(len);
    for _ in 0..len {
        ports.push(read_changes(reader)?);
    }
    Ok(ports)
}

fn write_changes(writer: &mut Writer, changes: &[Change]) {
    writer.len(changes.len());
    for change in changes {
        match change {
            Change::Reset(dataset) => {
                writer.u8(0);
                write_dataset(writer, dataset);
            }
            Change::Append(dataset) => {
                writer.u8(1);
                write_dataset(writer, dataset);
            }
            Change::UpdateLast(dataset) => {
                writer.u8(2);
                write_dataset(writer, dataset);
            }
            Change::Revise { rows, with } => {
                writer.u8(3);
                writer.u64(usize_to_u64(rows.start));
                writer.u64(usize_to_u64(rows.end));
                write_dataset(writer, with);
            }
        }
    }
}

fn read_changes(reader: &mut Reader<'_>) -> Result<Vec<Change>, RecordingDecodeError> {
    // Each change has tag(1) + dataset(min 5) = 6 bytes.
    let len = reader.len("changes count", 6)?;
    let mut changes = Vec::with_capacity(len);
    for _ in 0..len {
        let at = reader.at();
        let change = match reader.u8("change tag: 0 to 3")? {
            0 => Change::Reset(read_dataset(reader)?),
            1 => Change::Append(read_dataset(reader)?),
            2 => Change::UpdateLast(read_dataset(reader)?),
            3 => read_revise(reader)?,
            _ => {
                return Err(RecordingDecodeError::Malformed {
                    expected: "change tag: 0 to 3",
                    at,
                });
            }
        };
        changes.push(change);
    }
    Ok(changes)
}

fn read_revise(reader: &mut Reader<'_>) -> Result<Change, RecordingDecodeError> {
    let start_at = reader.at();
    let start = usize::try_from(reader.u64("revise start")?).map_err(|_overflow| {
        RecordingDecodeError::Malformed {
            expected: "revise start fitting in usize",
            at: start_at,
        }
    })?;
    let end_at = reader.at();
    let end = usize::try_from(reader.u64("revise end")?).map_err(|_overflow| {
        RecordingDecodeError::Malformed {
            expected: "revise end fitting in usize",
            at: end_at,
        }
    })?;
    if start > end {
        return Err(RecordingDecodeError::Malformed {
            expected: "revise end >= revise start",
            at: end_at,
        });
    }
    Ok(Change::Revise {
        rows: start..end,
        with: read_dataset(reader)?,
    })
}

fn write_dataset(writer: &mut Writer, dataset: &Dataset) {
    writer.len(dataset.columns().len());
    for column in dataset.columns() {
        writer.str(&column.name);
        writer.u8(column_type_tag(column.values.column_type()));
        write_column_values(writer, &column.values);
        match &column.validity {
            None => writer.u8(0),
            Some(validity) => {
                writer.u8(1);
                writer.bytes(validity.as_bytes());
            }
        }
        write_column_meta(writer, &column.meta);
    }
    match dataset.key() {
        None => writer.u8(0),
        Some(key) => {
            writer.u8(1);
            writer.str(&key.name);
        }
    }
}

fn read_dataset(reader: &mut Reader<'_>) -> Result<Dataset, RecordingDecodeError> {
    // Each column has name(4) + type(1) + values(min 4) + validity(1) + meta(1) = 11 bytes.
    let col_len = reader.len("dataset column count", 11)?;
    let mut columns = Vec::with_capacity(col_len);
    for _ in 0..col_len {
        let name = reader.str("column name")?;
        let column_type = read_column_type(reader)?;
        let values = read_column_values(reader, column_type)?;
        let mut column = Column::new(name, values);
        column.validity = read_validity(reader, column.values.len())?;
        column.meta = read_column_meta(reader)?;
        columns.push(column);
    }
    let key = if reader.option_tag("dataset key presence")? {
        Some(reader.str("dataset key column name")?)
    } else {
        None
    };
    Dataset::new(columns, key).map_err(RecordingDecodeError::InvalidDataset)
}

fn write_column_values(writer: &mut Writer, values: &ColumnValues) {
    match values {
        ColumnValues::F64(rows) => {
            writer.len(rows.len());
            for &value in rows {
                writer.u64(canonical_bits(value));
            }
        }
        ColumnValues::I64(rows) => {
            writer.len(rows.len());
            for &value in rows {
                writer.i64(value);
            }
        }
        ColumnValues::Timestamp(rows) => {
            writer.len(rows.len());
            for value in rows {
                writer.i64(value.0);
            }
        }
        ColumnValues::Str(rows) => write_str_values(writer, rows),
        ColumnValues::Bool(rows) => {
            writer.len(rows.len());
            for &value in rows {
                writer.bool(value);
            }
        }
    }
}

/// Encodes `rows` canonically: only live strings in order of first appearance, omitting dead
/// tombstone slots left by `Revise` edits so `decode(encode(r)).encode() == encode(r)`.
fn write_str_values(writer: &mut Writer, rows: &StrValues) {
    let mut remap: Vec<Option<u32>> = vec![None; rows.dictionary().len()];
    let mut dict: Vec<&str> = Vec::new();
    let mut codes: Vec<u32> = Vec::with_capacity(rows.codes().len());
    for &old_code in rows.codes() {
        let Some(index) = usize::try_from(old_code).ok() else {
            continue;
        };
        let Some(slot) = remap.get_mut(index) else {
            continue;
        };
        let new_code = if let Some(code) = *slot {
            code
        } else {
            let Some(text) = rows.dictionary().get(index) else {
                continue;
            };
            let next = u32::try_from(dict.len()).unwrap_or(u32::MAX);
            dict.push(text.as_str());
            *slot = Some(next);
            next
        };
        codes.push(new_code);
    }
    writer.len(dict.len());
    for entry in dict {
        writer.str(entry);
    }
    writer.len(codes.len());
    for code in codes {
        writer.u32(code);
    }
}

fn read_column_values(
    reader: &mut Reader<'_>,
    column_type: ColumnType,
) -> Result<ColumnValues, RecordingDecodeError> {
    match column_type {
        ColumnType::F64 => {
            let len = reader.len("f64 column length", 8)?;
            let mut rows = Vec::with_capacity(len);
            for _ in 0..len {
                let value = f64::from_bits(reader.u64("f64 value")?);
                rows.push(if value.is_nan() { f64::NAN } else { value });
            }
            Ok(ColumnValues::F64(rows))
        }
        ColumnType::I64 => {
            let len = reader.len("i64 column length", 8)?;
            let mut rows = Vec::with_capacity(len);
            for _ in 0..len {
                rows.push(reader.i64("i64 value")?);
            }
            Ok(ColumnValues::I64(rows))
        }
        ColumnType::Timestamp => {
            let len = reader.len("timestamp column length", 8)?;
            let mut rows = Vec::with_capacity(len);
            for _ in 0..len {
                rows.push(Timestamp(reader.i64("timestamp value")?));
            }
            Ok(ColumnValues::Timestamp(rows))
        }
        ColumnType::Str => read_str_values(reader).map(ColumnValues::Str),
        ColumnType::Bool => {
            let len = reader.len("bool column length", 1)?;
            let mut rows = Vec::with_capacity(len);
            for _ in 0..len {
                rows.push(reader.bool("bool value")?);
            }
            Ok(ColumnValues::Bool(rows))
        }
    }
}

fn read_str_values(reader: &mut Reader<'_>) -> Result<StrValues, RecordingDecodeError> {
    let dict_len = reader.len("string dictionary length", 4)?;
    let mut dict = Vec::with_capacity(dict_len);
    for _ in 0..dict_len {
        dict.push(reader.str("dictionary string")?);
    }
    let codes_at = reader.at();
    let code_len = reader.len("string codes length", 4)?;
    let mut strs = Vec::with_capacity(code_len);
    for _ in 0..code_len {
        let at = reader.at();
        let code = reader.u32_as_usize("string dictionary code")?;
        let Some(&text) = dict.get(code) else {
            return Err(RecordingDecodeError::Malformed {
                expected: "string code below dictionary length",
                at,
            });
        };
        strs.push(text);
    }
    StrValues::from_strs(strs).ok_or(RecordingDecodeError::Malformed {
        expected: "valid string column",
        at: codes_at,
    })
}

fn read_validity(
    reader: &mut Reader<'_>,
    rows: usize,
) -> Result<Option<Validity>, RecordingDecodeError> {
    if !reader.option_tag("validity presence")? {
        return Ok(None);
    }
    let at = reader.at();
    let bytes = reader.bytes("validity bitmap bytes")?;
    Validity::from_bytes(bytes, rows)
        .map(Some)
        .ok_or(RecordingDecodeError::Malformed {
            expected: "validity bitmap of rows.div_ceil(8) bytes",
            at,
        })
}

fn write_column_meta(writer: &mut Writer, meta: &ColumnMeta) {
    if *meta == ColumnMeta::default() {
        writer.u8(0);
        return;
    }
    writer.u8(1);
    match meta.precision {
        Precision::Auto => writer.u8(0),
        Precision::Decimals(decimals) => {
            writer.u8(1);
            writer.u8(decimals);
        }
        Precision::Step(step) => {
            writer.u8(2);
            writer.u64(canonical_bits(step));
        }
    }
    match &meta.unit {
        Unit::None => writer.u8(0),
        Unit::Percent => writer.u8(1),
        Unit::Label(label) => {
            writer.u8(2);
            writer.str(label);
        }
    }
    writer.u8(licence_rule_tag(meta.licence.export));
    writer.u8(licence_rule_tag(meta.licence.redistribute));
}

fn read_column_meta(reader: &mut Reader<'_>) -> Result<ColumnMeta, RecordingDecodeError> {
    if !reader.option_tag("column metadata presence")? {
        return Ok(ColumnMeta::default());
    }
    let prec_at = reader.at();
    let precision = match reader.u8("precision tag: 0, 1, or 2")? {
        0 => Precision::Auto,
        1 => Precision::Decimals(reader.u8("precision decimals")?),
        2 => {
            let step = f64::from_bits(reader.u64("precision step")?);
            Precision::Step(if step.is_nan() { f64::NAN } else { step })
        }
        _ => {
            return Err(RecordingDecodeError::Malformed {
                expected: "precision tag: 0, 1, or 2",
                at: prec_at,
            });
        }
    };
    let unit_at = reader.at();
    let unit = match reader.u8("unit tag: 0, 1, or 2")? {
        0 => Unit::None,
        1 => Unit::Percent,
        2 => Unit::Label(reader.str("unit label")?.into()),
        _ => {
            return Err(RecordingDecodeError::Malformed {
                expected: "unit tag: 0, 1, or 2",
                at: unit_at,
            });
        }
    };
    let licence = Licence {
        export: read_licence_rule(reader)?,
        redistribute: read_licence_rule(reader)?,
    };
    Ok(ColumnMeta {
        precision,
        unit,
        licence,
    })
}

const fn licence_rule_tag(rule: LicenceRule) -> u8 {
    match rule {
        LicenceRule::Allowed => 0,
        LicenceRule::Forbidden => 1,
    }
}

fn read_licence_rule(reader: &mut Reader<'_>) -> Result<LicenceRule, RecordingDecodeError> {
    let at = reader.at();
    match reader.u8("licence rule: 0 or 1")? {
        0 => Ok(LicenceRule::Allowed),
        1 => Ok(LicenceRule::Forbidden),
        _ => Err(RecordingDecodeError::Malformed {
            expected: "licence rule: 0 (allowed) or 1 (forbidden)",
            at,
        }),
    }
}

const fn column_type_tag(column_type: ColumnType) -> u8 {
    match column_type {
        ColumnType::F64 => 0,
        ColumnType::I64 => 1,
        ColumnType::Timestamp => 2,
        ColumnType::Str => 3,
        ColumnType::Bool => 4,
    }
}

fn read_column_type(reader: &mut Reader<'_>) -> Result<ColumnType, RecordingDecodeError> {
    let at = reader.at();
    match reader.u8("column type tag: 0 to 4")? {
        0 => Ok(ColumnType::F64),
        1 => Ok(ColumnType::I64),
        2 => Ok(ColumnType::Timestamp),
        3 => Ok(ColumnType::Str),
        4 => Ok(ColumnType::Bool),
        _ => Err(RecordingDecodeError::Malformed {
            expected: "column type tag: 0 to 4",
            at,
        }),
    }
}

fn usize_to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// Count the same bytes the codec writes, without allocating a second copy of the recording.
pub(super) fn header_size(recording: &Recording) -> usize {
    counted(|writer| recording.write(writer, 0))
}

pub(super) fn step_size(step: &RecordedStep, rng: Option<&Rng>) -> usize {
    counted(|writer| {
        write_steps(writer, core::slice::from_ref(step));
        write_rng(writer, rng);
    })
    // The empty recording already counted the list length and the RNG presence tag.
    .saturating_sub(5)
}

pub(super) fn derivation_size(entry: &RecordedOutputsFor) -> usize {
    counted(|writer| write_outputs_for_list(writer, core::slice::from_ref(entry))).saturating_sub(4)
}

fn counted(write: impl FnOnce(&mut Writer)) -> usize {
    let mut writer = Writer {
        count: Some(0),
        ..Writer::default()
    };
    write(&mut writer);
    writer.count.unwrap_or_default()
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    count: Option<usize>,
    too_large: bool,
}

impl Writer {
    fn finish(self) -> Result<Vec<u8>, RecordingEncodeError> {
        if self.too_large {
            Err(RecordingEncodeError::TooLarge)
        } else {
            Ok(self.bytes)
        }
    }

    fn raw(&mut self, slice: &[u8]) {
        if let Some(count) = &mut self.count {
            *count = count.saturating_add(slice.len());
        } else if !self.too_large {
            self.bytes.extend_from_slice(slice);
        }
    }

    fn u8(&mut self, value: u8) {
        self.raw(&[value]);
    }

    fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    fn u32(&mut self, value: u32) {
        self.raw(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.raw(&value.to_le_bytes());
    }

    fn i64(&mut self, value: i64) {
        self.raw(&value.to_le_bytes());
    }

    fn len(&mut self, len: usize) {
        let fitted = u32::try_from(len).unwrap_or_else(|_| {
            self.too_large = true;
            0
        });
        self.u32(fitted);
    }

    fn bytes(&mut self, slice: &[u8]) {
        self.len(slice.len());
        self.raw(slice);
    }

    fn str(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }
}

/// Bounded little-endian binary reader tracking byte offsets for error messages.
struct Reader<'a> {
    bytes: &'a [u8],
    total: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            total: bytes.len(),
        }
    }

    fn at(&self) -> usize {
        self.total - self.bytes.len()
    }

    fn end(self) -> Result<(), RecordingDecodeError> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(RecordingDecodeError::TrailingBytes { at: self.at() })
        }
    }

    fn take(
        &mut self,
        len: usize,
        expected: &'static str,
    ) -> Result<&'a [u8], RecordingDecodeError> {
        let at = self.at();
        let Some((head, tail)) = self.bytes.split_at_checked(len) else {
            return Err(RecordingDecodeError::Malformed { expected, at });
        };
        self.bytes = tail;
        Ok(head)
    }

    fn u8(&mut self, expected: &'static str) -> Result<u8, RecordingDecodeError> {
        let at = self.at();
        let Some((&byte, tail)) = self.bytes.split_first() else {
            return Err(RecordingDecodeError::Malformed { expected, at });
        };
        self.bytes = tail;
        Ok(byte)
    }

    fn bool(&mut self, expected: &'static str) -> Result<bool, RecordingDecodeError> {
        let at = self.at();
        match self.u8(expected)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(RecordingDecodeError::Malformed { expected, at }),
        }
    }

    fn option_tag(&mut self, expected: &'static str) -> Result<bool, RecordingDecodeError> {
        self.bool(expected)
    }

    fn u32(&mut self, expected: &'static str) -> Result<u32, RecordingDecodeError> {
        let at = self.at();
        let Some((&chunk, tail)) = self.bytes.split_first_chunk::<4>() else {
            return Err(RecordingDecodeError::Malformed { expected, at });
        };
        self.bytes = tail;
        Ok(u32::from_le_bytes(chunk))
    }

    fn u32_as_usize(&mut self, expected: &'static str) -> Result<usize, RecordingDecodeError> {
        let at = self.at();
        usize::try_from(self.u32(expected)?)
            .map_err(|_overflow| RecordingDecodeError::Malformed { expected, at })
    }

    /// Reads a collection length and verifies enough bytes remain for `len * min_element_bytes`,
    /// preventing crafted headers from triggering large allocations or long loops.
    fn len(
        &mut self,
        expected: &'static str,
        min_element_bytes: usize,
    ) -> Result<usize, RecordingDecodeError> {
        let at = self.at();
        let len = self.u32_as_usize(expected)?;
        let max_possible = self.bytes.len() / min_element_bytes.max(1);
        if len > max_possible {
            return Err(RecordingDecodeError::Malformed { expected, at });
        }
        Ok(len)
    }

    fn u64(&mut self, expected: &'static str) -> Result<u64, RecordingDecodeError> {
        let at = self.at();
        let Some((&chunk, tail)) = self.bytes.split_first_chunk::<8>() else {
            return Err(RecordingDecodeError::Malformed { expected, at });
        };
        self.bytes = tail;
        Ok(u64::from_le_bytes(chunk))
    }

    fn i64(&mut self, expected: &'static str) -> Result<i64, RecordingDecodeError> {
        let at = self.at();
        let Some((&chunk, tail)) = self.bytes.split_first_chunk::<8>() else {
            return Err(RecordingDecodeError::Malformed { expected, at });
        };
        self.bytes = tail;
        Ok(i64::from_le_bytes(chunk))
    }

    fn bytes(&mut self, expected: &'static str) -> Result<&'a [u8], RecordingDecodeError> {
        let len = self.len(expected, 1)?;
        self.take(len, expected)
    }

    fn str(&mut self, expected: &'static str) -> Result<&'a str, RecordingDecodeError> {
        let at = self.at();
        let raw = self.bytes(expected)?;
        core::str::from_utf8(raw)
            .map_err(|_not_utf8| RecordingDecodeError::Malformed { expected, at })
    }
}
