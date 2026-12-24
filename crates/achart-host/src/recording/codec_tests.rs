//! Unit tests for the versioned binary codec of [`Recording`].

use achart_abi::manifest::{Orders, Role};
use achart_abi::orders::{EncodedOrder, OrderRequest};
use achart_abi::{CallResult, ErrorKind, HostError, HostResponse};
use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Dataset, Licence,
    LicenceRule, NodeDescription, Precision, Rng, Schema, StrValues, Timestamp, Unit, Validity,
};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    HostCallKind, MAX_RECORDING_BYTES, PortHash, RECORDING_FORMAT_VERSION, RecordedCallResult,
    RecordedHostCall, RecordedOutputsFor, RecordedStep, Recording, RecordingDecodeError,
    RecordingEncodeError, StepOutcome, StoreReadMarker, dataset_hash, host_call_kind, outputs_hash,
};

fn sample_schema(name: &str, key: Option<ColumnType>, tags: &[&str]) -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new(name, ColumnType::F64),
            ColumnSpec::new("flag", ColumnType::Bool),
        ],
        key,
        tags: tags.iter().map(|t| (*t).into()).collect(),
    }
}

fn rich_dataset(nan_bits: u64, licence: Licence) -> Dataset {
    let mut f64_col = Column::with_validity(
        "close",
        ColumnValues::F64(vec![100.5, f64::from_bits(nan_bits), -0.0]),
        Validity::from_bools([true, true, false]),
    );
    f64_col.meta = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence,
    };
    let mut pct_col = Column::new("rsi", ColumnValues::F64(vec![45.0, 50.0, 55.0]));
    pct_col.meta = ColumnMeta {
        precision: Precision::Decimals(2),
        unit: Unit::Percent,
        licence: Licence::default(),
    };
    Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(vec![Timestamp(10), Timestamp(20), Timestamp(30)]),
            ),
            f64_col,
            pct_col,
            Column::new("count", ColumnValues::I64(vec![-5, 0, 9])),
            Column::new(
                "sym",
                ColumnValues::Str(StrValues::from_strs(["BTC", "ETH", "BTC"]).unwrap()),
            ),
            Column::new("ok", ColumnValues::Bool(vec![true, false, true])),
        ],
        Some("t"),
    )
    .unwrap()
}

fn delta_dataset() -> Dataset {
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(40)])),
            Column::new("v", ColumnValues::F64(vec![1.5])),
        ],
        Some("t"),
    )
    .unwrap()
}

fn all_host_call_kinds() -> Vec<RecordedHostCall> {
    [
        (HostCallKind::StorageGet, HostResponse::Pending { id: 1 }),
        (HostCallKind::StorageSet, HostResponse::Pending { id: 2 }),
        (HostCallKind::StorageDelete, HostResponse::Pending { id: 3 }),
        (HostCallKind::StorageKeys, HostResponse::Pending { id: 4 }),
        (HostCallKind::Forget, HostResponse::Done),
        (HostCallKind::Http, HostResponse::Pending { id: 5 }),
        (HostCallKind::Connect, HostResponse::Pending { id: 6 }),
        (HostCallKind::Send, HostResponse::Done),
        (HostCallKind::EventStream, HostResponse::Pending { id: 7 }),
        (HostCallKind::Publish, HostResponse::Done),
        (HostCallKind::Subscribe, HostResponse::Pending { id: 8 }),
        (HostCallKind::CallService, HostResponse::Pending { id: 9 }),
        (HostCallKind::Serve, HostResponse::Pending { id: 10 }),
        (HostCallKind::Respond, HostResponse::Done),
        (
            HostCallKind::HandleCommands,
            HostResponse::Pending { id: 11 },
        ),
        (
            HostCallKind::MeasureText,
            HostResponse::Value(vec![9, 8, 7]),
        ),
        (
            HostCallKind::Shell,
            HostResponse::Error(HostError {
                kind: ErrorKind::Denied,
                message: "no shell".into(),
            }),
        ),
        (HostCallKind::CommandState, HostResponse::Done),
        (HostCallKind::WriteClipboard, HostResponse::Done),
        (HostCallKind::CommandAvailability, HostResponse::Done),
        (HostCallKind::ConnectionState, HostResponse::Done),
        (
            HostCallKind::QuotedEntries,
            HostResponse::Pending { id: 12 },
        ),
        (HostCallKind::ReportQuotes, HostResponse::Done),
        (HostCallKind::StorageClaim, HostResponse::Pending { id: 13 }),
        (HostCallKind::RequestOrder, HostResponse::Pending { id: 14 }),
        (HostCallKind::CanOrder, HostResponse::Value(vec![0xc3])),
        (
            HostCallKind::Invalid,
            HostResponse::Error(HostError {
                kind: ErrorKind::Malformed,
                message: "bad".into(),
            }),
        ),
    ]
    .into_iter()
    .map(|(kind, response)| RecordedHostCall { kind, response })
    .collect()
}

fn sample_step_zero(ds: &Dataset, delta: &Dataset) -> RecordedStep {
    RecordedStep {
        now: Timestamp(100),
        starting_over: true,
        load_older: Some(Timestamp(5)),
        inputs: vec![vec![
            Change::Reset(ds.clone()),
            Change::Append(delta.clone()),
            Change::UpdateLast(delta.clone()),
            Change::Revise {
                rows: 1..2,
                with: delta.clone(),
            },
            Change::Revise {
                rows: 0..0,
                with: delta.clone(),
            },
        ]],
        results: vec![
            RecordedCallResult::Call(CallResult {
                id: 5,
                outcome: Ok(vec![1, 2, 3]),
            }),
            RecordedCallResult::Call(CallResult {
                id: 6,
                outcome: Err(HostError {
                    kind: ErrorKind::TooLarge,
                    message: "big".into(),
                }),
            }),
            RecordedCallResult::Call(CallResult {
                id: 7,
                outcome: Err(HostError {
                    kind: ErrorKind::Failed,
                    message: "io".into(),
                }),
            }),
            RecordedCallResult::StoreRead(StoreReadMarker {
                id: 1,
                key: "count".into(),
                len: Some(8),
            }),
            RecordedCallResult::StoreRead(StoreReadMarker {
                id: 2,
                key: "empty".into(),
                len: None,
            }),
        ],
        host_calls: vec![RecordedHostCall {
            kind: HostCallKind::StorageSet,
            response: HostResponse::Pending { id: 99 },
        }],
        outcome: StepOutcome::Changes {
            outputs: vec![vec![Change::Reset(ds.clone())], Vec::new()],
            port_hashes: vec![PortHash::Dataset(dataset_hash(ds)), PortHash::Empty],
            outputs_hash: Some(outputs_hash(&[Some(ds), None])),
            update_again: true,
        },
    }
}

fn sample_outputs_for() -> Vec<RecordedOutputsFor> {
    vec![
        RecordedOutputsFor {
            before_step: 0,
            inputs: vec![sample_schema("close", Some(ColumnType::Timestamp), &[])],
            host_calls: vec![RecordedHostCall {
                kind: HostCallKind::Invalid,
                response: HostResponse::Error(HostError {
                    kind: ErrorKind::UnknownCall,
                    message: "u".into(),
                }),
            }],
            outputs: Some(vec![sample_schema("sma", Some(ColumnType::Timestamp), &[])]),
        },
        RecordedOutputsFor {
            before_step: 3,
            inputs: Vec::new(),
            host_calls: Vec::new(),
            outputs: None,
        },
    ]
}

fn sample_recording() -> Recording {
    let no_redist = Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    };
    let ds = rich_dataset(f64::NAN.to_bits(), no_redist);
    let delta = delta_dataset();
    Recording {
        description: NodeDescription {
            kind: "achart.sma".into(),
            settings: vec![0x81, 0xa1, b'p', 0x05],
            settings_version: 2,
        },
        role: Role::Compute,
        orders: Some(Orders::Paper),
        fuel: 5_000_000,
        inputs: vec![sample_schema(
            "close",
            Some(ColumnType::Timestamp),
            &["orders"],
        )],
        outputs: vec![
            sample_schema("sma", Some(ColumnType::Timestamp), &[]),
            sample_schema("aux", None, &[]),
        ],
        init_host_calls: all_host_call_kinds(),
        initial_rng: Some(Rng::new(42)),
        outputs_for: sample_outputs_for(),
        steps: vec![
            sample_step_zero(&ds, &delta),
            RecordedStep {
                now: Timestamp(200),
                starting_over: false,
                load_older: None,
                inputs: vec![Vec::new()],
                results: Vec::new(),
                host_calls: Vec::new(),
                outcome: StepOutcome::Changes {
                    outputs: vec![vec![Change::Append(delta.clone())], Vec::new()],
                    port_hashes: vec![
                        PortHash::Dataset(dataset_hash(&delta)),
                        PortHash::Unanchored,
                    ],
                    outputs_hash: None,
                    update_again: false,
                },
            },
            RecordedStep {
                now: Timestamp(300),
                starting_over: false,
                load_older: None,
                inputs: vec![Vec::new()],
                results: Vec::new(),
                host_calls: Vec::new(),
                outcome: StepOutcome::Error("plugin failed".into()),
            },
        ],
    }
}

fn empty_recording(role: Role, orders: Option<Orders>) -> Recording {
    Recording {
        description: NodeDescription {
            kind: "k".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
        role,
        orders,
        fuel: 100,
        inputs: Vec::new(),
        outputs: Vec::new(),
        init_host_calls: Vec::new(),
        initial_rng: None,
        outputs_for: Vec::new(),
        steps: Vec::new(),
    }
}

#[test]
fn rich_recording_round_trips_deterministically_and_canonicalizes_nan() {
    let rec = sample_recording();
    let bytes1 = rec.encode().unwrap();
    let bytes2 = rec.encode().unwrap();
    assert_eq!(bytes1, bytes2);
    assert_eq!(&bytes1[..8], b"ACHREC\0\0");
    assert_eq!(
        u32::from_le_bytes([bytes1[8], bytes1[9], bytes1[10], bytes1[11]]),
        RECORDING_FORMAT_VERSION
    );
    let decoded = Recording::decode(&bytes1).unwrap();
    assert_eq!(decoded.encode().unwrap(), bytes1);
    assert_eq!(decoded.description, rec.description);
    assert_eq!(decoded.init_host_calls, rec.init_host_calls);
    assert_eq!(decoded.outputs_for, rec.outputs_for);

    let mut alt = sample_recording();
    let alt_ds = rich_dataset(
        f64::NAN.to_bits() ^ 0x1234,
        Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
    );
    alt.steps[0].inputs[0][0] = Change::Reset(alt_ds.clone());
    if let StepOutcome::Changes { outputs, .. } = &mut alt.steps[0].outcome {
        outputs[0][0] = Change::Reset(alt_ds);
    }
    assert_eq!(alt.encode().unwrap(), bytes1);
}

#[test]
fn empty_recordings_round_trip_for_every_node_role_and_orders_grant() {
    for (role, orders) in [
        (Role::Compute, None),
        (Role::Sink, Some(Orders::Paper)),
        (Role::Panel, Some(Orders::Live)),
    ] {
        let empty = empty_recording(role, orders);
        let enc = empty.encode().unwrap();
        assert_eq!(Recording::decode(&enc).unwrap(), empty);
    }
}

#[test]
fn encode_refuses_non_node_roles_and_export_forbidden_datasets() {
    let mut base = sample_recording();
    for bad_role in [Role::Tool, Role::Series, Role::Shell] {
        base.role = bad_role;
        assert_eq!(base.encode(), Err(RecordingEncodeError::NotANodeRole));
    }

    let forbidden = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Allowed,
    };
    let mut bad_in = sample_recording();
    bad_in.steps[0].inputs[0][0] = Change::Reset(rich_dataset(f64::NAN.to_bits(), forbidden));
    assert_eq!(bad_in.encode(), Err(RecordingEncodeError::ExportForbidden));

    let mut bad_out = sample_recording();
    if let StepOutcome::Changes { outputs, .. } = &mut bad_out.steps[0].outcome {
        outputs[0][0] = Change::Reset(rich_dataset(f64::NAN.to_bits(), forbidden));
    }
    assert_eq!(bad_out.encode(), Err(RecordingEncodeError::ExportForbidden));
}

#[test]
fn decode_rejects_size_limit_magic_version_trailing_and_all_truncations() {
    assert_eq!(MAX_RECORDING_BYTES, 64 * 1024 * 1024);
    let encoded = sample_recording().encode().unwrap();

    assert!(Recording::decode_with_limit(&encoded, encoded.len()).is_ok());
    assert_eq!(
        Recording::decode_with_limit(&encoded, encoded.len() - 1),
        Err(RecordingDecodeError::TooLarge {
            len: encoded.len(),
            max: encoded.len() - 1,
        })
    );
    assert_eq!(
        Recording::decode(b""),
        Err(RecordingDecodeError::InvalidMagic)
    );
    assert_eq!(
        Recording::decode(b"ACHREC\0"),
        Err(RecordingDecodeError::InvalidMagic)
    );
    let mut bad_magic = encoded.clone();
    bad_magic[0] = b'X';
    assert_eq!(
        Recording::decode(&bad_magic),
        Err(RecordingDecodeError::InvalidMagic)
    );

    for version in [0_u32, 2_u32] {
        let mut bad_ver = encoded.clone();
        bad_ver[8..12].copy_from_slice(&version.to_le_bytes());
        assert_eq!(
            Recording::decode(&bad_ver),
            Err(RecordingDecodeError::UnsupportedVersion { version })
        );
    }
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert_eq!(
        Recording::decode(&trailing),
        Err(RecordingDecodeError::TrailingBytes { at: encoded.len() })
    );
    for cut in 0..encoded.len() {
        assert!(Recording::decode(&encoded[..cut]).is_err(), "cut {cut}");
    }
}

#[test]
fn decode_rejects_malformed_header_fields_and_zero_rng_without_oom() {
    let empty_rec = empty_recording(Role::Compute, None);
    let valid = empty_rec.encode().unwrap();

    let mut huge_len = valid.clone();
    huge_len[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        Recording::decode(&huge_len),
        Err(RecordingDecodeError::Malformed { .. })
    ));

    // Remaining bytes after inputs.len() (offset 35..39) are 17, which holds at most 1 schema
    // (min 9 bytes each); len = 2 must fail right at offset 35 before entering read_schema.
    let mut impossible_schemas = valid.clone();
    impossible_schemas[35..39].copy_from_slice(&2_u32.to_le_bytes());
    assert_eq!(
        Recording::decode(&impossible_schemas),
        Err(RecordingDecodeError::Malformed {
            expected: "schema list length",
            at: 35,
        })
    );

    let mut bad_utf8 = valid.clone();
    bad_utf8[16] = 0xff;
    assert!(matches!(
        Recording::decode(&bad_utf8),
        Err(RecordingDecodeError::Malformed { .. })
    ));

    for (offset, bad_byte) in [(25, 2), (26, 3), (47, 2)] {
        let mut bytes = valid.clone();
        bytes[offset] = bad_byte;
        assert!(
            matches!(
                Recording::decode(&bytes),
                Err(RecordingDecodeError::Malformed { .. })
            ),
            "offset {offset}"
        );
    }

    let mut zero_rng = empty_rec;
    zero_rng.initial_rng = Some(Rng::new(1));
    let mut zero_bytes = zero_rng.encode().unwrap();
    for byte in &mut zero_bytes[48..80] {
        *byte = 0;
    }
    assert!(matches!(
        Recording::decode(&zero_bytes),
        Err(RecordingDecodeError::Malformed { .. })
    ));
}

#[test]
fn decode_rejects_inconsistent_steps_outputs_for_hashes_and_revise_ranges() {
    let mut missing_rng = sample_recording();
    missing_rng.initial_rng = None;
    assert!(matches!(
        Recording::decode(&missing_rng.encode().unwrap()),
        Err(RecordingDecodeError::Malformed { .. })
    ));

    let mut bad_of = sample_recording();
    bad_of.outputs_for[0].before_step = bad_of.steps.len() + 1;
    assert!(matches!(
        Recording::decode(&bad_of.encode().unwrap()),
        Err(RecordingDecodeError::Malformed { .. })
    ));

    let mut unsorted_of = sample_recording();
    unsorted_of.outputs_for.swap(0, 1);
    assert!(matches!(
        Recording::decode(&unsorted_of.encode().unwrap()),
        Err(RecordingDecodeError::Malformed { .. })
    ));

    let mut bad_hashes = sample_recording();
    if let StepOutcome::Changes { port_hashes, .. } = &mut bad_hashes.steps[0].outcome {
        port_hashes.pop();
    }
    assert!(matches!(
        Recording::decode(&bad_hashes.encode().unwrap()),
        Err(RecordingDecodeError::Malformed { .. })
    ));

    let mut bad_unanchored = sample_recording();
    if let StepOutcome::Changes { outputs_hash, .. } = &mut bad_unanchored.steps[1].outcome {
        *outputs_hash = Some(123);
    }
    assert!(matches!(
        Recording::decode(&bad_unanchored.encode().unwrap()),
        Err(RecordingDecodeError::Malformed { .. })
    ));

    let mut bad_revise = sample_recording();
    let delta = delta_dataset();
    #[expect(
        clippy::reversed_empty_ranges,
        reason = "testing malformed revise range rejection"
    )]
    {
        bad_revise.steps[0].inputs[0][3] = Change::Revise {
            rows: 5..2,
            with: delta,
        };
    }
    assert!(matches!(
        Recording::decode(&bad_revise.encode().unwrap()),
        Err(RecordingDecodeError::Malformed { .. })
    ));
}

#[test]
fn decode_rejects_mismatched_port_hash_count_before_allocating() {
    let mut rec = empty_recording(Role::Sink, None);
    rec.initial_rng = Some(Rng::new(1));
    rec.steps.push(RecordedStep {
        now: Timestamp(1),
        starting_over: true,
        load_older: None,
        inputs: Vec::new(),
        results: Vec::new(),
        host_calls: Vec::new(),
        outcome: StepOutcome::Changes {
            outputs: Vec::new(),
            port_hashes: Vec::new(),
            outputs_hash: Some(outputs_hash(&[])),
            update_again: false,
        },
    });
    let mut bytes = rec.encode().unwrap();
    // Tail of Changes outcome: outputs_len(4) + hash_len(4) + outputs_hash(9) + update_again(1).
    let hash_len_offset = bytes.len() - 14;
    assert_eq!(
        &bytes[hash_len_offset..hash_len_offset + 4],
        &0_u32.to_le_bytes()
    );
    bytes[hash_len_offset..hash_len_offset + 4].copy_from_slice(&5_u32.to_le_bytes());
    bytes.extend_from_slice(&[0_u8; 32]);
    assert_eq!(
        Recording::decode(&bytes),
        Err(RecordingDecodeError::Malformed {
            expected: "one port hash per output port",
            at: hash_len_offset,
        })
    );
}

#[test]
fn str_values_encode_canonically_after_revise_tombstones() {
    let make_ds = |times: &[i64], labels: &[&str]| {
        Dataset::new(
            vec![
                Column::new(
                    "t",
                    ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
                ),
                Column::new(
                    "sym",
                    ColumnValues::Str(StrValues::from_strs(labels.iter().copied()).unwrap()),
                ),
            ],
            Some("t"),
        )
        .unwrap()
    };
    let mut revised = make_ds(&[1, 2, 3], &["old_a", "keep_b", "old_c"]);
    Change::Revise {
        rows: 0..1,
        with: make_ds(&[1], &["new_d"]),
    }
    .apply(&mut revised)
    .unwrap();
    Change::Revise {
        rows: 2..3,
        with: make_ds(&[3], &["keep_b"]),
    }
    .apply(&mut revised)
    .unwrap();

    let mut rec = empty_recording(Role::Compute, None);
    rec.initial_rng = Some(Rng::new(3));
    rec.steps.push(RecordedStep {
        now: Timestamp(10),
        starting_over: true,
        load_older: None,
        inputs: vec![vec![Change::Reset(revised)]],
        results: Vec::new(),
        host_calls: Vec::new(),
        outcome: StepOutcome::Changes {
            outputs: Vec::new(),
            port_hashes: Vec::new(),
            outputs_hash: Some(outputs_hash(&[])),
            update_again: false,
        },
    });
    let first = rec.encode().unwrap();
    assert!(!first.windows(5).any(|w| w == b"old_a" || w == b"old_c"));
    let decoded = Recording::decode(&first).unwrap();
    assert_eq!(decoded, rec);
    assert_eq!(decoded.encode().unwrap(), first);
}

#[test]
fn codec_errors_format_clearly() {
    assert!(format!("{}", RecordingEncodeError::ExportForbidden).contains("export"));
    assert!(format!("{}", RecordingEncodeError::NotANodeRole).contains("role"));
    assert!(format!("{}", RecordingEncodeError::TooLarge).contains("u32::MAX"));
    assert!(format!("{}", RecordingDecodeError::TooLarge { len: 10, max: 5 }).contains("10 bytes"));
    assert!(format!("{}", RecordingDecodeError::InvalidMagic).contains("ACHREC"));
    assert!(
        format!(
            "{}",
            RecordingDecodeError::UnsupportedVersion { version: 9 }
        )
        .contains("version 9")
    );
    assert!(
        format!(
            "{}",
            RecordingDecodeError::Malformed {
                expected: "tag",
                at: 4
            }
        )
        .contains("byte 4")
    );
    assert!(format!("{}", RecordingDecodeError::TrailingBytes { at: 9 }).contains("byte 9"));
    let ds_err = Dataset::new(
        vec![Column::new(
            "t",
            ColumnValues::Timestamp(vec![Timestamp(2), Timestamp(1)]),
        )],
        Some("t"),
    )
    .unwrap_err();
    assert!(
        format!("{}", RecordingDecodeError::InvalidDataset(ds_err)).contains("invalid dataset")
    );
}

#[test]
fn a_connection_state_call_is_recorded_by_its_kind() {
    assert_eq!(
        HostCallKind::ConnectionState.to_string(),
        "connection_state"
    );
    let kind = host_call_kind(&achart_abi::HostRequest::ConnectionState(
        achart_abi::ConnectionState::Offline,
    ));
    assert_eq!(kind, Some(HostCallKind::ConnectionState));
}

#[test]
fn the_calls_for_quotes_claims_and_orders_are_recorded_by_their_kinds() {
    let order = EncodedOrder::new(OrderRequest::Close, None);
    let order = achart_abi::HostRequest::RequestOrder(order);
    for (request, kind, name) in [
        (
            achart_abi::HostRequest::QuotedEntries,
            HostCallKind::QuotedEntries,
            "quoted_entries",
        ),
        (
            achart_abi::HostRequest::ReportQuotes { report: b"" },
            HostCallKind::ReportQuotes,
            "report_quotes",
        ),
        (
            achart_abi::HostRequest::StorageClaim { name: "a" },
            HostCallKind::StorageClaim,
            "storage.claim",
        ),
        (order, HostCallKind::RequestOrder, "request_order"),
        (
            achart_abi::HostRequest::CanOrder,
            HostCallKind::CanOrder,
            "can_order",
        ),
    ] {
        assert_eq!(host_call_kind(&request), Some(kind));
        assert_eq!(kind.to_string(), name);
    }
}

#[test]
fn a_command_state_call_is_recorded_by_its_kind() {
    assert_eq!(HostCallKind::CommandState.to_string(), "command_state");
    let kind = host_call_kind(&achart_abi::HostRequest::CommandState {
        command: "crosshair",
        on: true,
    });
    assert_eq!(kind, Some(HostCallKind::CommandState));
}

#[test]
fn a_command_availability_call_is_recorded_by_its_kind() {
    assert_eq!(
        HostCallKind::CommandAvailability.to_string(),
        "command_availability"
    );
    let kind = host_call_kind(&achart_abi::HostRequest::CommandAvailability {
        command: "tools",
        availability: achart_abi::commands::Availability::Hidden,
    });
    assert_eq!(kind, Some(HostCallKind::CommandAvailability));
}
