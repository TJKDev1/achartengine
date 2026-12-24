//! Unit tests for DESIGN §7 output hashing, recording lifecycle, licence enforcement, and
//! store-read redaction.

use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::tags::{LIVE_ORDERS, ORDERS, ORDERS_BY_HAND};
use achart_abi::{
    CallResult, CallValue, ErrorKind, HostError, HostRequest, HostResponse, LogLevel, Response,
};
use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph,
    Input, Licence, LicenceRule, Node, NodeDescription, NodeError, Precision, Rng, Schema,
    StrValues, Timestamp, Unit, Validity,
};
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::hash::changes_hash;
use super::{
    HostCallKind, MAX_INIT_HOST_CALLS, PortHash, RecordConfig, RecordError, RecordedCallResult,
    Recording, StepOutcome, StoreReadMarker, dataset_hash, outputs_hash, redact_call_result,
};
use crate::test_runtime::{RefuseHostCalls, TestPlugin, TestRuntime};
use crate::{
    Bus, Grants, HostServices, Limits, Logs, MemoryStorage, NodeLink, PluginNode, Runtime,
    StorageBackend, StorageCall, StrategySwitch,
};

const FUEL: u64 = 1_000;

const NO_EXPORT: Licence = Licence {
    export: LicenceRule::Forbidden,
    redistribute: LicenceRule::Allowed,
};

const NO_REDISTRIBUTE: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Forbidden,
};

fn bars(times: &[i64], closes: &[f64]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::new("close", ColumnValues::F64(closes.to_vec())),
        ],
        Some("t"),
    )
    .unwrap()
}

fn licensed_bars(times: &[i64], closes: &[f64], licence: Licence) -> Dataset {
    let mut close = Column::new("close", ColumnValues::F64(closes.to_vec()));
    close.meta.licence = licence;
    Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            close,
        ],
        Some("t"),
    )
    .unwrap()
}

fn schema(column: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(column, ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn ports() -> Response {
    Response::Ports {
        inputs: vec![schema("close")],
        outputs: vec![schema("out")],
        optional_inputs: Vec::new(),
    }
}

fn changes_response(outputs: Vec<Vec<Change>>, rng: Rng, update_again: bool) -> Response {
    Response::Changes {
        outputs,
        rng,
        update_again,
    }
}

fn node_with_responses(
    responses: &[Response],
    link: NodeLink,
) -> PluginNode<TestPlugin<RefuseHostCalls>> {
    let mut plugin = TestPlugin::new();
    plugin.responses = responses.iter().map(|r| r.encode().unwrap()).collect();
    PluginNode::new(plugin, Role::Compute, b"cfg", FUEL, link).unwrap()
}

fn storage_manifest() -> Manifest {
    Manifest {
        id: "test.storage".into(),
        version: "0.1.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![Permission::Storage],
        ..Manifest::BLANK
    }
}

fn update_once(
    node: &mut PluginNode<TestPlugin<RefuseHostCalls>>,
    now: i64,
    starting_over: bool,
    licence: Option<Licence>,
    input: Input<'_>,
) -> Result<Vec<Vec<Change>>, NodeError> {
    let mut rng = Rng::new(7);
    let ctx = Context::new(Timestamp(now), &mut rng, starting_over);
    let mut ctx = match licence {
        Some(licence) => ctx.with_read_licence(licence),
        None => ctx,
    };
    node.update(&mut ctx, &[input])
}

#[derive(Debug)]
struct FixedOutputsNode {
    outputs: Vec<Option<Dataset>>,
}

impl Node for FixedOutputsNode {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.outputs
            .iter()
            .map(|slot| slot.as_ref().map_or_else(|| schema("out"), Dataset::schema))
            .collect()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(self
            .outputs
            .iter()
            .map(|slot| {
                slot.as_ref()
                    .map(|dataset| vec![Change::Reset(dataset.clone())])
                    .unwrap_or_default()
            })
            .collect())
    }
}

#[test]
fn dataset_hash_matches_core_pinned_vectors() {
    assert_eq!(dataset_hash(&bars(&[1], &[2.5])), 0x05b3_62fc_d5d7_8103);
    let missing = Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2)]),
            ),
            Column::with_validity(
                "close",
                ColumnValues::F64(vec![2.5, 0.0]),
                Validity::from_bools([true, false]),
            ),
        ],
        Some("t"),
    )
    .unwrap();
    assert_eq!(dataset_hash(&missing), 0x0cac_6f25_47f1_bbe9);

    let mut close = Column::new("close", ColumnValues::F64(vec![2.5]));
    close.meta = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence: NO_REDISTRIBUTE,
    };
    let with_meta = Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(1)])),
            close,
        ],
        Some("t"),
    )
    .unwrap();
    assert_eq!(dataset_hash(&with_meta), 0xf79c_5e48_0417_51d6);
}

#[test]
fn outputs_hash_matches_graph_outputs_hash_for_all_column_types() {
    let mut pct = Column::new("p", ColumnValues::F64(vec![50.0, f64::NAN]));
    pct.meta = ColumnMeta {
        precision: Precision::Decimals(2),
        unit: Unit::Percent,
        licence: Licence::default(),
    };
    let rich = Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2)]),
            ),
            Column::new("i", ColumnValues::I64(vec![-7, 42])),
            Column::new(
                "s",
                ColumnValues::Str(StrValues::from_strs(["ab", "c"]).unwrap()),
            ),
            Column::new("b", ColumnValues::Bool(vec![true, false])),
            pct,
        ],
        Some("t"),
    )
    .unwrap();
    let plain = bars(&[1], &[2.5]);
    let mut graph = Graph::new();
    let id = graph.add_node(
        Box::new(FixedOutputsNode {
            outputs: vec![Some(rich.clone()), None, Some(plain.clone())],
        }),
        NodeDescription {
            kind: "fixed".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
    );
    graph.wake(id);
    graph.step(Timestamp(1)).unwrap();
    assert_eq!(
        outputs_hash(&[Some(&rich), None, Some(&plain)]),
        graph.outputs_hash()
    );
}

#[test]
fn dataset_hash_and_changes_hash_canonicalize_nans_and_separate_variants() {
    let other_nan = f64::from_bits(f64::NAN.to_bits() ^ 0x55);
    assert_eq!(
        dataset_hash(&bars(&[1], &[f64::NAN])),
        dataset_hash(&bars(&[1], &[other_nan]))
    );
    assert_ne!(
        dataset_hash(&bars(&[1], &[0.0])),
        dataset_hash(&bars(&[1], &[-0.0]))
    );
    let d = bars(&[1], &[1.0]);
    let hashes = [
        changes_hash(&[]),
        changes_hash(&[Change::Reset(d.clone())]),
        changes_hash(&[Change::Append(d.clone())]),
        changes_hash(&[Change::UpdateLast(d.clone())]),
        changes_hash(&[Change::Revise {
            rows: 0..1,
            with: d.clone(),
        }]),
        changes_hash(&[Change::Revise {
            rows: 1..2,
            with: d,
        }]),
    ];
    for (i, a) in hashes.iter().enumerate() {
        for (j, b) in hashes.iter().enumerate().skip(i + 1) {
            assert_ne!(a, b, "changes_hash variants {i} and {j}");
        }
    }
}

#[test]
fn start_and_stop_lifecycle_checks_errors_and_link_accessor() {
    let link = NodeLink::default();
    assert!(!link.is_recording());
    assert_eq!(link.stop_recording(), Err(RecordError::NotRecording));

    let catalog_link = HostServices::new(Logs::new(), Grants::new(&storage_manifest(), &[]))
        .for_catalog()
        .link();
    assert_eq!(
        catalog_link.start_recording(RecordConfig::for_kind("cat")),
        Err(RecordError::NotANode)
    );
    let palette_link = HostServices::new(Logs::new(), Grants::new(&storage_manifest(), &[]))
        .for_palette()
        .link();
    assert_eq!(
        palette_link.start_recording(RecordConfig::for_kind("pal")),
        Err(RecordError::NotANode)
    );

    link.start_recording(RecordConfig::for_kind("uninit"))
        .unwrap();
    assert!(link.is_recording());
    assert!(link.recorder().is_active());
    assert_eq!(
        link.start_recording(RecordConfig::for_kind("uninit")),
        Err(RecordError::AlreadyRecording)
    );
    assert_eq!(link.stop_recording(), Err(RecordError::NodeNotInitialized));
    assert!(!link.is_recording());
    assert!(!link.recorder().is_active());

    let node = node_with_responses(&[ports()], link);
    assert!(!node.link().is_recording());
    assert!(!node.link().recorder().is_active());
    let wrong_settings = NodeDescription {
        kind: "test".into(),
        settings: b"other".to_vec(),
        settings_version: 1,
    };
    assert_eq!(
        node.link()
            .start_recording(RecordConfig::new(wrong_settings)),
        Err(RecordError::SettingsMismatch)
    );
    assert_eq!(
        node.link()
            .start_recording(RecordConfig::for_kind("test").with_initial_outputs(vec![None, None])),
        Err(RecordError::OutputPortCountMismatch {
            expected: 1,
            got: 2,
        })
    );
}

#[test]
fn starting_before_init_catches_settings_and_output_count_mismatches() {
    let link = NodeLink::default();
    let wrong = NodeDescription {
        kind: "test".into(),
        settings: b"wrong".to_vec(),
        settings_version: 1,
    };
    link.start_recording(RecordConfig::new(wrong)).unwrap();
    let _node = node_with_responses(&[ports()], link.clone());
    assert!(!link.is_recording());
    assert_eq!(link.stop_recording(), Err(RecordError::SettingsMismatch));

    let link2 = NodeLink::default();
    link2
        .start_recording(RecordConfig::for_kind("test").with_initial_outputs(vec![None, None]))
        .unwrap();
    let _node2 = node_with_responses(&[ports()], link2.clone());
    assert_eq!(
        link2.stop_recording(),
        Err(RecordError::OutputPortCountMismatch {
            expected: 1,
            got: 2,
        })
    );
}

#[test]
fn init_host_call_cap_blocks_pre_recording_overflow_but_allows_active_recording() {
    let manifest = storage_manifest();
    let limits = Limits {
        fuel: 100_000,
        memory_bytes: 128 * 1024,
        deadline_ticks: None,
    };
    let call_bytes = HostRequest::StorageKeys.encode().unwrap();

    let storage: Rc<RefCell<dyn StorageBackend>> = Rc::new(RefCell::new(MemoryStorage::new(65536)));
    let services = HostServices::new(Logs::new(), Grants::new(&manifest, &[Permission::Storage]))
        .with_storage(&manifest.id, storage);
    let link = services.link();
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    plugin
        .host_calls
        .push_back(vec![call_bytes.clone(); MAX_INIT_HOST_CALLS + 1]);
    plugin.responses.push_back(ports().encode().unwrap());
    let _node = PluginNode::new(plugin, Role::Compute, b"cfg", 100_000, link.clone()).unwrap();
    assert_eq!(
        link.start_recording(RecordConfig::for_kind("test")),
        Err(RecordError::TooManyInitHostCalls)
    );

    let storage2: Rc<RefCell<dyn StorageBackend>> =
        Rc::new(RefCell::new(MemoryStorage::new(65536)));
    let services2 = HostServices::new(Logs::new(), Grants::new(&manifest, &[Permission::Storage]))
        .with_storage(&manifest.id, storage2);
    let link2 = services2.link();
    link2
        .start_recording(RecordConfig::for_kind("test"))
        .unwrap();
    let mut plugin2 = TestRuntime.instantiate(&(), limits, services2).unwrap();
    plugin2
        .host_calls
        .push_back(vec![call_bytes; MAX_INIT_HOST_CALLS + 1]);
    plugin2.responses.push_back(ports().encode().unwrap());
    let _node2 = PluginNode::new(plugin2, Role::Compute, b"cfg", 100_000, link2.clone()).unwrap();
    assert_eq!(
        link2.stop_recording().unwrap().init_host_calls.len(),
        MAX_INIT_HOST_CALLS + 1
    );
}

#[test]
fn start_recording_checks_licences_and_allows_redistribute_forbidden() {
    let link = NodeLink::default();
    let mut node = node_with_responses(
        &[
            ports(),
            changes_response(
                vec![vec![Change::Reset(bars(&[1], &[10.0]))]],
                Rng::new(1),
                false,
            ),
            changes_response(
                vec![vec![Change::Append(bars(&[2], &[20.0]))]],
                Rng::new(1),
                false,
            ),
        ],
        link.clone(),
    );
    assert_eq!(
        link.start_recording(RecordConfig::for_kind("test").with_read_licence(NO_EXPORT)),
        Err(RecordError::ExportForbidden)
    );
    let forbidden_initial = vec![Some(licensed_bars(&[1], &[10.0], NO_EXPORT))];
    assert_eq!(
        link.start_recording(
            RecordConfig::for_kind("test").with_initial_outputs(forbidden_initial)
        ),
        Err(RecordError::ExportForbidden)
    );

    link.start_recording(RecordConfig::for_kind("test").with_read_licence(NO_REDISTRIBUTE))
        .unwrap();
    let ds = licensed_bars(&[1], &[10.0], NO_REDISTRIBUTE);
    let ch = [Change::Reset(ds.clone())];
    update_once(
        &mut node,
        1,
        true,
        Some(NO_REDISTRIBUTE),
        Input {
            dataset: &ds,
            changes: &ch,
        },
    )
    .unwrap();
    let rec = link.stop_recording().unwrap();
    assert_eq!(Recording::decode(&rec.encode().unwrap()).unwrap(), rec);
}

#[test]
fn unknown_read_licence_stops_recording_fail_safe() {
    let link = NodeLink::default();
    let mut node = node_with_responses(
        &[
            ports(),
            changes_response(
                vec![vec![Change::Reset(bars(&[1], &[10.0]))]],
                Rng::new(1),
                false,
            ),
        ],
        link.clone(),
    );
    link.start_recording(RecordConfig::for_kind("test"))
        .unwrap();
    let ds = bars(&[1], &[10.0]);
    let ch = [Change::Reset(ds.clone())];
    update_once(
        &mut node,
        2,
        true,
        None,
        Input {
            dataset: &ds,
            changes: &ch,
        },
    )
    .unwrap();
    assert!(!link.is_recording());
    assert_eq!(link.stop_recording(), Err(RecordError::UnknownLicence));
    assert_eq!(
        link.start_recording(RecordConfig::for_kind("test")),
        Err(RecordError::UnknownLicence)
    );
}

fn run_single_update_expect_export_forbidden(
    output_ds: Dataset,
    read_licence: Licence,
    input_ds: &Dataset,
) -> NodeLink {
    let link = NodeLink::default();
    let mut node = node_with_responses(
        &[
            ports(),
            changes_response(vec![vec![Change::Reset(output_ds)]], Rng::new(1), false),
        ],
        link.clone(),
    );
    link.start_recording(RecordConfig::for_kind("test"))
        .unwrap();
    let ch = [Change::Reset(input_ds.clone())];
    update_once(
        &mut node,
        1,
        true,
        Some(read_licence),
        Input {
            dataset: input_ds,
            changes: &ch,
        },
    )
    .unwrap();
    assert_eq!(link.stop_recording(), Err(RecordError::ExportForbidden));
    link
}

#[test]
fn update_licence_checks_catch_forbidden_read_input_and_output_rows() {
    let ds = bars(&[1], &[1.0]);
    let forbidden_ds = licensed_bars(&[1], &[1.0], NO_EXPORT);

    let link = run_single_update_expect_export_forbidden(ds.clone(), NO_EXPORT, &ds);
    assert_eq!(
        link.start_recording(RecordConfig::for_kind("test")),
        Err(RecordError::ExportForbidden)
    );
    run_single_update_expect_export_forbidden(ds.clone(), Licence::default(), &forbidden_ds);
    run_single_update_expect_export_forbidden(forbidden_ds, Licence::default(), &ds);
}

#[test]
fn received_bus_licence_forbidding_export_blocks_recording() {
    let bus = Bus::new();
    let bus_manifest = Manifest {
        id: "test.bus".into(),
        version: "0.1.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![Permission::Bus {
            publish: Vec::new(),
            subscribe: vec!["feed".into()],
        }],
        ..Manifest::BLANK
    };
    let services = HostServices::new(
        Logs::new(),
        Grants::new(&bus_manifest, &bus_manifest.permissions),
    )
    .with_bus(bus.clone());
    let link = services.link();
    let limits = Limits {
        fuel: FUEL,
        memory_bytes: 128 * 1024,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    plugin.host_calls.push_back(vec![
        HostRequest::Subscribe { topic: "feed" }.encode().unwrap(),
    ]);
    plugin.responses.push_back(ports().encode().unwrap());
    let _node = PluginNode::new(plugin, Role::Compute, b"cfg", FUEL, link.clone()).unwrap();
    bus.publish_under("feed", b"msg".to_vec(), NO_EXPORT)
        .unwrap();
    let _unreached = bus.deliver();
    assert_eq!(
        link.start_recording(RecordConfig::for_kind("test")),
        Err(RecordError::ExportForbidden)
    );
}

fn storage_node_reading_secret(secret: &[u8]) -> (PluginNode<TestPlugin<HostServices>>, NodeLink) {
    let manifest = storage_manifest();
    let mem = Rc::new(RefCell::new(MemoryStorage::new(65536)));
    mem.borrow_mut().start(
        &manifest.id,
        StorageCall::Set {
            key: "token".into(),
            value: secret.to_vec(),
            done: crate::Completion::new(0, NodeLink::default().inbox().clone()),
        },
    );
    let storage: Rc<RefCell<dyn StorageBackend>> = Rc::<RefCell<MemoryStorage>>::clone(&mem);
    let services = HostServices::new(Logs::new(), Grants::new(&manifest, &[Permission::Storage]))
        .with_storage(&manifest.id, storage);
    let link = services.link();
    let limits = Limits {
        fuel: 10_000,
        memory_bytes: 128 * 1024,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    plugin.host_calls.push_back(vec![
        HostRequest::Log {
            level: LogLevel::Info,
            message: "booting",
        }
        .encode()
        .unwrap(),
        HostRequest::StorageGet { key: "token" }.encode().unwrap(),
        HostRequest::StorageGet { key: "absent" }.encode().unwrap(),
        HostRequest::StorageGet { key: "forgotten" }
            .encode()
            .unwrap(),
        HostRequest::Forget { id: 2 }.encode().unwrap(),
    ]);
    plugin.responses.push_back(ports().encode().unwrap());
    plugin.responses.push_back(
        changes_response(
            vec![vec![Change::Reset(bars(&[1], &[42.0]))]],
            Rng::new(9),
            false,
        )
        .encode()
        .unwrap(),
    );
    let node = PluginNode::new(plugin, Role::Compute, b"cfg", 10_000, link.clone()).unwrap();
    (node, link)
}

#[test]
fn store_reads_are_redacted_even_when_started_before_recording() {
    let secret = b"ultra-secret-store-payload-12345";
    let (mut node, link) = storage_node_reading_secret(secret);
    link.start_recording(RecordConfig::for_kind("test.storage"))
        .unwrap();
    let mut rng = Rng::new(9);
    let ds = bars(&[1], &[1.0]);
    let ch = [Change::Reset(ds.clone())];
    let mut ctx = Context::new(Timestamp(10), &mut rng, true).with_read_licence(Licence::default());
    node.update(
        &mut ctx,
        &[Input {
            dataset: &ds,
            changes: &ch,
        }],
    )
    .unwrap();
    let recording = link.stop_recording().unwrap();
    assert_eq!(recording.init_host_calls.len(), 4);
    assert_eq!(recording.init_host_calls[0].kind, HostCallKind::StorageGet);
    assert_eq!(recording.init_host_calls[3].response, HostResponse::Done);
    assert_eq!(
        recording.steps[0].results,
        vec![
            RecordedCallResult::StoreRead(StoreReadMarker {
                id: 0,
                key: "token".into(),
                len: Some(secret.len()),
            }),
            RecordedCallResult::StoreRead(StoreReadMarker {
                id: 1,
                key: "absent".into(),
                len: None,
            }),
        ]
    );
    let encoded = recording.encode().unwrap();
    assert!(!encoded.windows(secret.len()).any(|w| w == secret));
}

#[test]
fn redact_call_result_handles_present_missing_malformed_and_error() {
    let encoded_some = Some(b"secret".to_vec()).encode().unwrap();
    let encoded_none = Option::<Vec<u8>>::None.encode().unwrap();
    let err = HostError {
        kind: ErrorKind::Failed,
        message: "disk".into(),
    };
    let marker = |id, len| {
        RecordedCallResult::StoreRead(StoreReadMarker {
            id,
            key: "k".into(),
            len,
        })
    };
    let call = |id, outcome| CallResult { id, outcome };
    assert_eq!(
        redact_call_result(call(1, Ok(encoded_some)), Some("k".into())),
        marker(1, Some(6))
    );
    assert_eq!(
        redact_call_result(call(2, Ok(encoded_none)), Some("k".into())),
        marker(2, None)
    );
    assert_eq!(
        redact_call_result(call(3, Ok(vec![0xff, 0xee, 0xdd])), Some("k".into())),
        marker(3, Some(3))
    );
    assert_eq!(
        redact_call_result(call(4, Err(err.clone())), Some("k".into())),
        RecordedCallResult::Call(call(4, Err(err)))
    );
    assert_eq!(
        redact_call_result(call(5, Ok(vec![1, 2])), None),
        RecordedCallResult::Call(call(5, Ok(vec![1, 2])))
    );
}

#[test]
fn mid_session_recording_anchors_with_initial_outputs() {
    let out0 = bars(&[1], &[10.0]);
    let out1_delta = bars(&[2], &[20.0]);
    let out_full = bars(&[1, 2], &[10.0, 20.0]);
    let in_full = bars(&[1, 2], &[1.0, 2.0]);
    let in_delta = [Change::Append(bars(&[2], &[2.0]))];
    let link = NodeLink::default();
    let mut node = node_with_responses(
        &[
            ports(),
            changes_response(vec![vec![Change::Append(out1_delta)]], Rng::new(7), false),
        ],
        link.clone(),
    );
    link.start_recording(RecordConfig::for_kind("test").with_initial_outputs(vec![Some(out0)]))
        .unwrap();
    let input = Input {
        dataset: &in_full,
        changes: &in_delta,
    };
    update_once(&mut node, 2, false, Some(Licence::default()), input).unwrap();
    let rec = link.stop_recording().unwrap();
    assert!(rec.steps[0].starting_over);
    assert_eq!(rec.steps[0].inputs, vec![vec![Change::Reset(in_full)]]);
    assert_eq!(
        rec.final_outputs_hash(),
        Some(outputs_hash(&[Some(&out_full)]))
    );
}

#[test]
fn mid_session_recording_without_initial_outputs_reanchors_after_reset() {
    let out1_delta = bars(&[2], &[20.0]);
    let out_full = bars(&[1, 2], &[10.0, 20.0]);
    let in_full = bars(&[1, 2], &[1.0, 2.0]);
    let in_delta = [Change::Append(bars(&[2], &[2.0]))];
    let link = NodeLink::default();
    let mut node = node_with_responses(
        &[
            ports(),
            changes_response(
                vec![vec![Change::Append(out1_delta.clone())]],
                Rng::new(7),
                false,
            ),
            changes_response(
                vec![vec![Change::Reset(out_full.clone())]],
                Rng::new(7),
                false,
            ),
        ],
        link.clone(),
    );
    link.start_recording(RecordConfig::for_kind("test"))
        .unwrap();
    let input = Input {
        dataset: &in_full,
        changes: &in_delta,
    };
    update_once(&mut node, 2, false, Some(Licence::default()), input).unwrap();
    let empty_in = Input {
        dataset: &in_full,
        changes: &[],
    };
    update_once(&mut node, 3, false, Some(Licence::default()), empty_in).unwrap();
    let rec = link.stop_recording().unwrap();
    assert!(rec.steps[0].starting_over);
    assert!(!rec.steps[1].starting_over);
    assert_eq!(rec.steps[1].inputs, vec![Vec::new()]);
    assert_eq!(
        rec.steps[0].outcome,
        StepOutcome::Changes {
            outputs: vec![vec![Change::Append(out1_delta)]],
            port_hashes: vec![PortHash::Unanchored],
            outputs_hash: None,
            update_again: false,
        }
    );
    assert_eq!(
        rec.final_outputs_hash(),
        Some(outputs_hash(&[Some(&out_full)]))
    );
}

#[test]
fn recording_captures_outputs_for_and_error_steps() {
    let link = NodeLink::default();
    let mut plugin = TestPlugin::new();
    let derived = vec![schema("derived")];
    plugin.responses = [
        ports(),
        Response::Outputs(derived.clone()),
        Response::Error("boom".into()),
    ]
    .iter()
    .map(|r| r.encode().unwrap())
    .collect();
    let mut node = PluginNode::new(plugin, Role::Compute, b"cfg", FUEL, link.clone()).unwrap();
    link.start_recording(RecordConfig::for_kind("test"))
        .unwrap();
    assert_eq!(node.outputs_for(&[schema("in")]), derived);
    let ds = bars(&[1], &[1.0]);
    let err = update_once(
        &mut node,
        5,
        true,
        Some(Licence::default()),
        Input {
            dataset: &ds,
            changes: &[Change::Reset(ds.clone())],
        },
    )
    .unwrap_err();
    assert_eq!(err.message, "boom");
    let rec = link.stop_recording().unwrap();
    assert_eq!(rec.outputs_for.len(), 1);
    assert_eq!(rec.outputs_for[0].before_step, 0);
    assert_eq!(rec.outputs_for[0].outputs, Some(derived));
    assert_eq!(rec.steps[0].outcome, StepOutcome::Error("boom".into()));
    assert_eq!(rec.final_outputs_hash(), Some(outputs_hash(&[None])));
}

#[test]
fn broken_node_records_error_steps_and_phase_guard_drop_clears_active() {
    let link = NodeLink::default();
    let guard = link.recorder().enter_init();
    assert!(link.recorder().is_active());
    drop(guard);
    assert!(!link.recorder().is_active());

    let mut plugin = TestPlugin::new();
    plugin.responses.push_back(ports().encode().unwrap());
    plugin.responses.push_back(vec![0xff]); // corrupt ABI response breaks node in outputs_for
    let mut node = PluginNode::new(plugin, Role::Compute, b"cfg", FUEL, link.clone()).unwrap();
    assert_eq!(node.outputs_for(&[schema("close")]), vec![schema("out")]);

    link.start_recording(RecordConfig::for_kind("broken"))
        .unwrap();
    let ds = bars(&[1], &[1.0]);
    let ch = [Change::Reset(ds.clone())];
    assert!(
        update_once(
            &mut node,
            10,
            true,
            Some(Licence::default()),
            Input {
                dataset: &ds,
                changes: &ch
            }
        )
        .is_err()
    );
    let rec = link.stop_recording().unwrap();
    assert_eq!(rec.steps.len(), 1);
    assert!(matches!(rec.steps[0].outcome, StepOutcome::Error(_)));

    link.start_recording(RecordConfig::for_kind("broken"))
        .unwrap();
    assert!(
        update_once(
            &mut node,
            11,
            true,
            Some(NO_EXPORT),
            Input {
                dataset: &ds,
                changes: &ch
            }
        )
        .is_err()
    );
    assert_eq!(link.stop_recording(), Err(RecordError::ExportForbidden));
}

#[test]
fn mid_session_unchanged_port_records_unanchored_not_empty() {
    let two_ports = Response::Ports {
        inputs: vec![schema("close")],
        outputs: vec![schema("a"), schema("b")],
        optional_inputs: Vec::new(),
    };
    let ds = bars(&[1], &[10.0]);
    let out_a = bars(&[1], &[100.0]);
    let out_b = bars(&[1], &[200.0]);
    let in_ch = [Change::Reset(ds.clone())];
    let link = NodeLink::default();
    let step_resp =
        |a: Vec<Change>, b: Vec<Change>| changes_response(vec![a, b], Rng::new(1), false);
    let mut node = node_with_responses(
        &[
            two_ports,
            step_resp(
                vec![Change::Reset(out_a)],
                vec![Change::Reset(out_b.clone())],
            ),
            step_resp(Vec::new(), vec![Change::Reset(out_b.clone())]),
            step_resp(Vec::new(), Vec::new()),
        ],
        link.clone(),
    );
    let input = Input {
        dataset: &ds,
        changes: &in_ch,
    };
    update_once(&mut node, 1, true, Some(Licence::default()), input).unwrap();
    link.start_recording(RecordConfig::for_kind("mid")).unwrap();
    update_once(&mut node, 2, false, Some(Licence::default()), input).unwrap();
    let rec = link.stop_recording().unwrap();
    assert_eq!(
        rec.steps[0].outcome,
        StepOutcome::Changes {
            outputs: vec![Vec::new(), vec![Change::Reset(out_b.clone())]],
            port_hashes: vec![
                PortHash::Unanchored,
                PortHash::Dataset(dataset_hash(&out_b))
            ],
            outputs_hash: None,
            update_again: false,
        }
    );

    // Even a starting_over=true update after prior updates keeps unchanged ports Unanchored.
    link.start_recording(RecordConfig::for_kind("mid")).unwrap();
    update_once(&mut node, 3, true, Some(Licence::default()), input).unwrap();
    let rec2 = link.stop_recording().unwrap();
    assert_eq!(
        rec2.steps[0].outcome,
        StepOutcome::Changes {
            outputs: vec![Vec::new(), Vec::new()],
            port_hashes: vec![PortHash::Unanchored, PortHash::Unanchored],
            outputs_hash: None,
            update_again: false,
        }
    );
}

#[test]
fn start_of_life_empty_output_records_empty_and_initial_outputs_stay_anchored() {
    let ds = bars(&[1], &[1.0]);
    let ch = [Change::Reset(ds.clone())];
    let input = Input {
        dataset: &ds,
        changes: &ch,
    };

    // Start-of-life (has_updated == false, initial_outputs == None): unchanged port is Empty.
    let link = NodeLink::default();
    let mut node = node_with_responses(
        &[
            ports(),
            changes_response(vec![Vec::new()], Rng::new(1), false),
        ],
        link.clone(),
    );
    link.start_recording(RecordConfig::for_kind("fresh"))
        .unwrap();
    update_once(&mut node, 1, true, Some(Licence::default()), input).unwrap();
    let rec = link.stop_recording().unwrap();
    assert_eq!(
        rec.steps[0].outcome,
        StepOutcome::Changes {
            outputs: vec![Vec::new()],
            port_hashes: vec![PortHash::Empty],
            outputs_hash: Some(outputs_hash(&[None])),
            update_again: false,
        }
    );

    // Mid-session (has_updated == true) WITH initial_outputs: unchanged port keeps its hash.
    let prior = bars(&[1], &[42.0]);
    let link2 = NodeLink::default();
    let mut node2 = node_with_responses(
        &[
            ports(),
            changes_response(vec![vec![Change::Reset(prior.clone())]], Rng::new(1), false),
            changes_response(vec![Vec::new()], Rng::new(1), false),
        ],
        link2.clone(),
    );
    update_once(&mut node2, 1, true, Some(Licence::default()), input).unwrap();
    link2
        .start_recording(
            RecordConfig::for_kind("mid").with_initial_outputs(vec![Some(prior.clone())]),
        )
        .unwrap();
    update_once(&mut node2, 2, false, Some(Licence::default()), input).unwrap();
    let rec2 = link2.stop_recording().unwrap();
    assert_eq!(
        rec2.steps[0].outcome,
        StepOutcome::Changes {
            outputs: vec![Vec::new()],
            port_hashes: vec![PortHash::Dataset(dataset_hash(&prior))],
            outputs_hash: Some(outputs_hash(&[Some(&prior)])),
            update_again: false,
        }
    );
}

#[test]
fn direct_mid_session_step0_with_empty_output_records_unanchored() {
    let ds = bars(&[1], &[1.0]);
    let link = NodeLink::default();
    let mut node = node_with_responses(
        &[
            ports(),
            changes_response(vec![Vec::new()], Rng::new(1), false),
        ],
        link.clone(),
    );
    link.start_recording(RecordConfig::for_kind("mid")).unwrap();
    update_once(
        &mut node,
        2,
        false,
        Some(Licence::default()),
        Input {
            dataset: &ds,
            changes: &[],
        },
    )
    .unwrap();
    let rec = link.stop_recording().unwrap();
    assert_eq!(
        rec.steps[0].outcome,
        StepOutcome::Changes {
            outputs: vec![Vec::new()],
            port_hashes: vec![PortHash::Unanchored],
            outputs_hash: None,
            update_again: false,
        }
    );
}

fn live_orders_node(responses: &[Response]) -> (PluginNode<TestPlugin<RefuseHostCalls>>, NodeLink) {
    let mut order_schema = schema("close");
    order_schema.tags = vec![LIVE_ORDERS.into()];
    let init = Response::Ports {
        inputs: vec![order_schema],
        outputs: vec![schema("out")],
        optional_inputs: Vec::new(),
    };
    let link = NodeLink::default();
    let mut all = vec![init];
    all.extend_from_slice(responses);
    let node = node_with_responses(&all, link.clone());
    (node, link)
}

#[test]
fn mid_session_gated_orders_input_emits_empty_reset_without_historical_rows() {
    let hist = bars(&[1, 2], &[10.0, 20.0]);
    let full = bars(&[1, 2, 3], &[10.0, 20.0, 30.0]);
    let new_bar = bars(&[3], &[30.0]);
    let step_resp = changes_response(vec![Vec::new()], Rng::new(1), false);
    let (mut node, link) = live_orders_node(&[step_resp.clone(), step_resp.clone(), step_resp]);
    let reset_hist = [Change::Reset(hist.clone())];
    update_once(
        &mut node,
        1,
        true,
        Some(Licence::default()),
        Input {
            dataset: &hist,
            changes: &reset_hist,
        },
    )
    .unwrap();

    // Disarmed mid-session step 0: no historical or disarmed rows leak into the recorded Reset.
    link.start_recording(RecordConfig::for_kind("broker"))
        .unwrap();
    let app = [Change::Append(new_bar.clone())];
    update_once(
        &mut node,
        2,
        false,
        Some(Licence::default()),
        Input {
            dataset: &full,
            changes: &app,
        },
    )
    .unwrap();
    let rec = link.stop_recording().unwrap();
    let empty = full.copy_rows(3..3).unwrap();
    assert_eq!(rec.steps[0].inputs, vec![vec![Change::Reset(empty)]]);

    // Armed mid-session step 0: empty Reset precedes only the newly passed order.
    assert!(link.arm());
    let full2 = bars(&[1, 2, 3, 4], &[10.0, 20.0, 30.0, 40.0]);
    let live_bar = bars(&[4], &[40.0]);
    let live_app = [Change::Append(live_bar.clone())];
    link.start_recording(RecordConfig::for_kind("broker"))
        .unwrap();
    update_once(
        &mut node,
        3,
        false,
        Some(Licence::default()),
        Input {
            dataset: &full2,
            changes: &live_app,
        },
    )
    .unwrap();
    let rec2 = link.stop_recording().unwrap();
    let empty2 = full2.copy_rows(4..4).unwrap();
    assert_eq!(
        rec2.steps[0].inputs,
        vec![vec![Change::Reset(empty2), Change::Append(live_bar)]]
    );
}

#[test]
fn a_mid_session_recording_of_a_switched_off_broker_holds_no_history() {
    let tagged = |tag: &str| {
        let mut schema = schema("close");
        schema.tags = vec![tag.into()];
        schema
    };
    let init = Response::Ports {
        inputs: vec![tagged(ORDERS), tagged(ORDERS_BY_HAND)],
        outputs: vec![schema("out")],
        optional_inputs: Vec::new(),
    };
    let done = changes_response(vec![Vec::new()], Rng::new(1), false);
    let history = bars(&[1, 2], &[10.0, 20.0]);
    let no_rows = bars(&[], &[]);
    for (switch, recorded) in [
        (StrategySwitch::NeverOff, history.clone()),
        (StrategySwitch::Off, no_rows.clone()),
        (StrategySwitch::OnAgain, no_rows.clone()),
    ] {
        let link = NodeLink::default();
        let mut node =
            node_with_responses(&[init.clone(), done.clone(), done.clone()], link.clone());
        let mut update = |changes: &[Change]| {
            let mut rng = Rng::new(7);
            let mut context =
                Context::new(Timestamp(1), &mut rng, false).with_read_licence(Licence::default());
            let inputs = [
                Input {
                    dataset: &history,
                    changes,
                },
                Input {
                    dataset: &no_rows,
                    changes: &[],
                },
            ];
            node.update(&mut context, &inputs).unwrap();
        };
        update(&[Change::Reset(history.clone())]);
        link.set_strategy_switch(switch);
        link.start_recording(RecordConfig::for_kind("broker"))
            .unwrap();
        update(&[]);
        let recording = link.stop_recording().unwrap();
        assert_eq!(
            recording.steps[0].inputs[0],
            [Change::Reset(recorded)],
            "{switch:?}"
        );
    }
}

#[test]
fn mid_session_gated_orders_input_does_not_duplicate_passed_reset() {
    let hist = bars(&[1, 2], &[10.0, 20.0]);
    let step_resp = changes_response(vec![Vec::new()], Rng::new(1), false);
    let (mut node, link) = live_orders_node(&[step_resp]);
    link.start_recording(RecordConfig::for_kind("broker"))
        .unwrap();
    let ch = [Change::Reset(hist.clone())];
    update_once(
        &mut node,
        1,
        false,
        Some(Licence::default()),
        Input {
            dataset: &hist,
            changes: &ch,
        },
    )
    .unwrap();
    let rec = link.stop_recording().unwrap();
    let empty = hist.copy_rows(2..2).unwrap();
    assert_eq!(rec.steps[0].inputs, vec![vec![Change::Reset(empty)]]);
}

#[test]
fn last_read_licence_tightens_monotonically_across_updates() {
    let ds = bars(&[1], &[1.0]);
    let ch = [Change::Reset(ds.clone())];
    let ok = changes_response(vec![Vec::new()], Rng::new(1), false);

    let link = NodeLink::default();
    let mut node = node_with_responses(&[ports(), ok.clone(), ok.clone()], link.clone());
    let input = Input {
        dataset: &ds,
        changes: &ch,
    };
    update_once(&mut node, 1, true, Some(NO_EXPORT), input).unwrap();
    update_once(&mut node, 2, false, Some(Licence::default()), input).unwrap();
    assert_eq!(
        link.start_recording(RecordConfig::for_kind("test")),
        Err(RecordError::ExportForbidden)
    );

    let link2 = NodeLink::default();
    let mut node2 = node_with_responses(&[ports(), ok.clone(), ok], link2.clone());
    update_once(&mut node2, 1, true, None, input).unwrap();
    update_once(&mut node2, 2, false, Some(Licence::default()), input).unwrap();
    assert_eq!(
        link2.start_recording(RecordConfig::for_kind("test")),
        Err(RecordError::UnknownLicence)
    );
}

#[test]
fn record_error_and_display_messages_are_readable() {
    let cases = [
        (
            RecordError::AlreadyRecording,
            "a recording is already active on this node",
        ),
        (
            RecordError::NotRecording,
            "no recording is active on this node",
        ),
        (RecordError::NotANode, "only a graph node can be recorded"),
        (
            RecordError::NodeNotInitialized,
            "the node wasn't initialized before stopping the recording",
        ),
        (
            RecordError::SettingsMismatch,
            "the recording's settings don't match the node's Init settings",
        ),
        (
            RecordError::OutputPortCountMismatch {
                expected: 1,
                got: 3,
            },
            "initial outputs have 3 ports, but the node declared 1",
        ),
        (
            RecordError::ExportForbidden,
            "the licence forbids exporting these rows, so they weren't recorded (ADR 0016)",
        ),
        (
            RecordError::UnknownLicence,
            "the update carried no read licence, so recording refused to write the step (ADR 0016)",
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(format!("{error}"), expected);
    }
    assert!(format!("{}", RecordError::TooManyInitHostCalls).contains("Init"));
    assert_eq!(format!("{}", PortHash::Empty), "empty");
    assert_eq!(format!("{}", PortHash::Dataset(0x1a)), "0x000000000000001a");
    assert_eq!(format!("{}", PortHash::Unanchored), "unanchored");
    assert_eq!(format!("{}", HostCallKind::StorageGet), "storage.get");
    assert_eq!(format!("{}", HostCallKind::Invalid), "invalid");
}

#[test]
fn the_byte_limit_counts_the_header_derivations_and_each_update_once() {
    fn capture(limit: usize) -> Result<Recording, RecordError> {
        let link = NodeLink::default();
        let mut node = node_with_responses(
            &[
                ports(),
                Response::Outputs(vec![schema("derived")]),
                Response::Error("first".into()),
                Response::Error("second".into()),
            ],
            link.clone(),
        );
        link.start_recording(RecordConfig::for_kind("test").with_byte_limit(limit))?;
        let _outputs = node.outputs_for(&[schema("in")]);
        let dataset = bars(&[1], &[2.0]);
        for now in 1..=2 {
            update_once(
                &mut node,
                now,
                now == 1,
                Some(Licence::default()),
                Input {
                    dataset: &dataset,
                    changes: &[Change::Reset(dataset.clone())],
                },
            )
            .unwrap_err();
        }
        link.stop_recording()
    }
    let full = capture(usize::MAX).unwrap();
    let size = full.encode().unwrap().len();
    assert_eq!(capture(size), Ok(full));
    assert_eq!(capture(size - 1), Err(RecordError::TooLarge));
    assert_eq!(capture(0), Err(RecordError::TooLarge));
}
