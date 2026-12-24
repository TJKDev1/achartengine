//! Unit tests for the runtime-agnostic replay engine [`replay_node`].

use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{
    CallResult, CallValue, ErrorKind, HostError, HostRequest, HostResponse, LogLevel, Request,
    Response,
};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Licence, Node,
    NodeDescription, Rng, Schema, Timestamp,
};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{
    DEFAULT_REPLAY_MEMORY_BYTES, DEFAULT_REPLAY_START_FUEL, HostCallKind, NodeReplayError,
    PortHash, RecordConfig, RecordedCallResult, RecordedHostCall, RecordedOutputsFor, RecordedStep,
    Recording, ReplayOptions, ReplayPhase, ReplayReport, StepOutcome, StoreReadMarker,
    dataset_hash, outputs_hash, replay_node,
};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Grants, HostCall, HostServices, Limits, Logs, MemoryStorage, NodeLink, Plugin, PluginError,
    PluginNode, Runtime, StorageBackend, StorageCall,
};

const FUEL: u64 = 10_000;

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

fn schema(column: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(column, ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

struct ScriptRuntime;

#[derive(Clone)]
struct ScriptModule {
    responses: Vec<Vec<u8>>,
    host_calls: Vec<Vec<Vec<u8>>>,
    fail_instantiate: bool,
}

impl Runtime for ScriptRuntime {
    type Module = ScriptModule;
    type Plugin<H: HostCall + 'static> = TestPlugin<H>;

    fn load(&self, _wasm: &[u8]) -> Result<ScriptModule, PluginError> {
        Ok(ScriptModule {
            responses: Vec::new(),
            host_calls: Vec::new(),
            fail_instantiate: false,
        })
    }

    fn instantiate<H: HostCall + 'static>(
        &self,
        module: &ScriptModule,
        limits: Limits,
        host: H,
    ) -> Result<TestPlugin<H>, PluginError> {
        if module.fail_instantiate {
            return Err(PluginError::Trap("start trapped".into()));
        }
        let mut plugin = TestRuntime.instantiate(&(), limits, host)?;
        plugin.responses = module.responses.iter().cloned().collect();
        plugin.host_calls = module.host_calls.iter().cloned().collect();
        Ok(plugin)
    }
}

struct InspectRuntime {
    requests: Rc<RefCell<Vec<Request>>>,
}

struct InspectPlugin<H> {
    inner: TestPlugin<H>,
    requests: Rc<RefCell<Vec<Request>>>,
}

impl<H: HostCall> Plugin for InspectPlugin<H> {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        let out = self.inner.call(name, args)?;
        if name == "call"
            && let Some(last) = self.inner.requests.last()
        {
            self.requests
                .borrow_mut()
                .push(Request::decode(last).unwrap());
        }
        Ok(out)
    }
    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        self.inner.read(ptr, buffer)
    }
    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        self.inner.write(ptr, bytes)
    }
    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.inner.set_fuel(fuel)
    }
    fn fuel(&self) -> Result<u64, PluginError> {
        self.inner.fuel()
    }
}

impl Runtime for InspectRuntime {
    type Module = ScriptModule;
    type Plugin<H: HostCall + 'static> = InspectPlugin<H>;

    fn load(&self, wasm: &[u8]) -> Result<ScriptModule, PluginError> {
        ScriptRuntime.load(wasm)
    }

    fn instantiate<H: HostCall + 'static>(
        &self,
        module: &ScriptModule,
        limits: Limits,
        host: H,
    ) -> Result<InspectPlugin<H>, PluginError> {
        let inner = ScriptRuntime.instantiate(module, limits, host)?;
        Ok(InspectPlugin {
            inner,
            requests: Rc::clone(&self.requests),
        })
    }
}

fn step_changes(
    now: i64,
    starting_over: bool,
    inputs: Vec<Vec<Change>>,
    outputs: Vec<Vec<Change>>,
    port_datasets: &[Option<&Dataset>],
) -> RecordedStep {
    let port_hashes = port_datasets
        .iter()
        .map(|slot| slot.map_or(PortHash::Empty, |ds| PortHash::Dataset(dataset_hash(ds))))
        .collect();
    RecordedStep {
        now: Timestamp(now),
        starting_over,
        load_older: None,
        inputs,
        results: Vec::new(),
        host_calls: Vec::new(),
        outcome: StepOutcome::Changes {
            outputs,
            port_hashes,
            outputs_hash: Some(outputs_hash(port_datasets)),
            update_again: false,
        },
    }
}

fn two_port_recording() -> Recording {
    let out0_s0 = bars(&[1], &[10.0]);
    let out1_s0 = bars(&[1], &[100.0]);
    let out0_s1_full = bars(&[1, 2], &[10.0, 20.0]);
    let out1_s1_full = bars(&[1, 2], &[100.0, 200.0]);
    Recording {
        description: NodeDescription {
            kind: "two-port".into(),
            settings: b"cfg".to_vec(),
            settings_version: 1,
        },
        role: Role::Compute,
        orders: None,
        fuel: FUEL,
        inputs: vec![schema("close")],
        outputs: vec![schema("a"), schema("b")],
        init_host_calls: Vec::new(),
        initial_rng: Some(Rng::new(7)),
        outputs_for: vec![RecordedOutputsFor {
            before_step: 0,
            inputs: vec![schema("close")],
            host_calls: Vec::new(),
            outputs: Some(vec![schema("a"), schema("b")]),
        }],
        steps: vec![
            step_changes(
                1,
                true,
                vec![vec![Change::Reset(bars(&[1], &[1.0]))]],
                vec![
                    vec![Change::Reset(out0_s0.clone())],
                    vec![Change::Reset(out1_s0.clone())],
                ],
                &[Some(&out0_s0), Some(&out1_s0)],
            ),
            RecordedStep {
                load_older: Some(Timestamp(0)),
                ..step_changes(
                    2,
                    false,
                    vec![vec![Change::Append(bars(&[2], &[2.0]))]],
                    vec![
                        vec![Change::Append(bars(&[2], &[20.0]))],
                        vec![Change::Append(bars(&[2], &[200.0]))],
                    ],
                    &[Some(&out0_s1_full), Some(&out1_s1_full)],
                )
            },
        ],
    }
}

fn matching_two_port_module() -> ScriptModule {
    let rec = two_port_recording();
    let mut responses = vec![
        Response::Ports {
            inputs: rec.inputs.clone(),
            outputs: rec.outputs.clone(),
            optional_inputs: Vec::new(),
        }
        .encode()
        .unwrap(),
        Response::Outputs(rec.outputs.clone()).encode().unwrap(),
    ];
    for step in &rec.steps {
        if let StepOutcome::Changes { outputs, .. } = &step.outcome {
            responses.push(
                Response::Changes {
                    outputs: outputs.clone(),
                    rng: Rng::new(7),
                    update_again: false,
                }
                .encode()
                .unwrap(),
            );
        }
    }
    ScriptModule {
        responses,
        host_calls: Vec::new(),
        fail_instantiate: false,
    }
}

fn storage_recording_and_module() -> (Recording, ScriptModule) {
    let mut rec = two_port_recording();
    rec.outputs_for.clear();
    let call = |kind, id| RecordedHostCall {
        kind,
        response: HostResponse::Pending { id },
    };
    rec.init_host_calls = vec![
        call(HostCallKind::StorageGet, 0),
        call(HostCallKind::StorageSet, 1),
    ];
    rec.steps[0].results = vec![RecordedCallResult::StoreRead(StoreReadMarker {
        id: 0,
        key: "k".into(),
        len: Some(3),
    })];
    rec.steps[0].host_calls = vec![
        call(HostCallKind::StorageGet, 2),
        call(HostCallKind::StorageDelete, 3),
        call(HostCallKind::StorageGet, 4),
        RecordedHostCall {
            kind: HostCallKind::Forget,
            response: HostResponse::Done,
        },
    ];
    rec.steps[1].results = vec![
        RecordedCallResult::StoreRead(StoreReadMarker {
            id: 2,
            key: "k".into(),
            len: Some(3),
        }),
        RecordedCallResult::Call(CallResult {
            id: 3,
            outcome: Ok(().encode().unwrap()),
        }),
    ];
    let mut module = matching_two_port_module();
    module.responses.remove(1);
    module.host_calls = vec![
        vec![
            HostRequest::StorageGet { key: "k" }.encode().unwrap(),
            HostRequest::StorageSet {
                key: "k",
                value: b"v2!",
            }
            .encode()
            .unwrap(),
        ],
        vec![
            HostRequest::StorageGet { key: "k" }.encode().unwrap(),
            HostRequest::StorageDelete { key: "k" }.encode().unwrap(),
            HostRequest::StorageGet { key: "k" }.encode().unwrap(),
            HostRequest::Forget { id: 4 }.encode().unwrap(),
        ],
        Vec::new(),
    ];
    (rec, module)
}

#[test]
fn replay_defaults_and_exact_match_with_extra_log_calls_succeed() {
    assert_eq!(DEFAULT_REPLAY_MEMORY_BYTES, 64 * 1024 * 1024);
    assert_eq!(DEFAULT_REPLAY_START_FUEL, 1_000_000);
    let rec = two_port_recording();
    let mut module = matching_two_port_module();
    module.host_calls = vec![
        vec![
            HostRequest::Log {
                level: LogLevel::Debug,
                message: "init",
            }
            .encode()
            .unwrap(),
        ],
        Vec::new(),
        vec![
            HostRequest::Log {
                level: LogLevel::Info,
                message: "step 0",
            }
            .encode()
            .unwrap(),
        ],
    ];
    let report = replay_node(&ScriptRuntime, &module, &rec, &ReplayOptions::default()).unwrap();
    assert_eq!(
        report,
        ReplayReport {
            steps: 2,
            outputs_hash: rec.final_outputs_hash().unwrap(),
            port_hashes: vec![
                Some(dataset_hash(&bars(&[1, 2], &[10.0, 20.0]))),
                Some(dataset_hash(&bars(&[1, 2], &[100.0, 200.0]))),
            ],
        }
    );
}

#[test]
fn replay_reports_exact_step_and_port_on_divergence() {
    let rec = two_port_recording();
    let mut module = matching_two_port_module();
    let wrong_full = bars(&[1, 2], &[100.0, 999.0]);
    module.responses[3] = Response::Changes {
        outputs: vec![
            vec![Change::Append(bars(&[2], &[20.0]))],
            vec![Change::Append(bars(&[2], &[999.0]))],
        ],
        rng: Rng::new(7),
        update_again: false,
    }
    .encode()
    .unwrap();
    let err = replay_node(&ScriptRuntime, &module, &rec, &ReplayOptions::default()).unwrap_err();
    assert_eq!(
        err,
        NodeReplayError::OutputDiverged {
            step: 1,
            port: 1,
            recorded: PortHash::Dataset(dataset_hash(&bars(&[1, 2], &[100.0, 200.0]))),
            actual: Some(dataset_hash(&wrong_full)),
        }
    );
    assert!(format!("{err}").contains("step 1, output port 1"));
}

#[test]
fn replay_enforces_store_read_markers_and_resolves_them_with_supplied_store() {
    let (rec, module) = storage_recording_and_module();
    let err = replay_node(&ScriptRuntime, &module, &rec, &ReplayOptions::default()).unwrap_err();
    assert_eq!(
        err,
        NodeReplayError::RedactedStoreRead {
            step: 0,
            key: "k".into(),
            len: Some(3),
        }
    );
    assert!(format!("{err}").contains("key `k` (3 bytes)"));
    assert!(
        format!(
            "{}",
            NodeReplayError::RedactedStoreRead {
                step: 1,
                key: "absent".into(),
                len: None,
            }
        )
        .contains("key `absent` (missing)")
    );

    let mut store = BTreeMap::new();
    store.insert("k".into(), b"v1!".to_vec());
    let report = replay_node(
        &ScriptRuntime,
        &module,
        &rec,
        &ReplayOptions::with_store(store),
    )
    .unwrap();
    assert_eq!(report.steps, 2);
}

fn read_before_write_recording(ds: &Dataset) -> Recording {
    let call = |kind, id| RecordedHostCall {
        kind,
        response: HostResponse::Pending { id },
    };
    let marker = |id| {
        RecordedCallResult::StoreRead(StoreReadMarker {
            id,
            key: "k".into(),
            len: Some(3),
        })
    };
    Recording {
        description: NodeDescription {
            kind: "order".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
        role: Role::Compute,
        orders: None,
        fuel: FUEL,
        inputs: Vec::new(),
        outputs: vec![schema("out")],
        init_host_calls: vec![
            call(HostCallKind::StorageGet, 0),
            call(HostCallKind::StorageSet, 1),
            call(HostCallKind::StorageGet, 2),
        ],
        initial_rng: Some(Rng::new(1)),
        outputs_for: Vec::new(),
        steps: vec![RecordedStep {
            results: vec![marker(0), marker(2)],
            ..step_changes(
                1,
                true,
                Vec::new(),
                vec![vec![Change::Reset(ds.clone())]],
                &[Some(ds)],
            )
        }],
    }
}

fn read_before_write_module(ds: &Dataset) -> ScriptModule {
    ScriptModule {
        responses: vec![
            Response::Ports {
                inputs: Vec::new(),
                outputs: vec![schema("out")],
                optional_inputs: Vec::new(),
            }
            .encode()
            .unwrap(),
            Response::Changes {
                outputs: vec![vec![Change::Reset(ds.clone())]],
                rng: Rng::new(1),
                update_again: false,
            }
            .encode()
            .unwrap(),
        ],
        host_calls: vec![
            vec![
                HostRequest::StorageGet { key: "k" }.encode().unwrap(),
                HostRequest::StorageSet {
                    key: "k",
                    value: b"new",
                }
                .encode()
                .unwrap(),
                HostRequest::StorageGet { key: "k" }.encode().unwrap(),
            ],
            Vec::new(),
        ],
        fail_instantiate: false,
    }
}

#[test]
fn replay_store_read_preserves_read_before_later_write_order() {
    let ds = bars(&[1], &[1.0]);
    let rec = read_before_write_recording(&ds);
    let module = read_before_write_module(&ds);
    let captured = Rc::new(RefCell::new(Vec::new()));
    let runtime = InspectRuntime {
        requests: Rc::clone(&captured),
    };
    let mut store = BTreeMap::new();
    store.insert("k".into(), b"old".to_vec());
    replay_node(&runtime, &module, &rec, &ReplayOptions::with_store(store)).unwrap();
    let reqs = captured.borrow();
    let Request::Update { results, .. } = &reqs[1] else {
        panic!("expected Update");
    };
    assert_eq!(
        Option::<Vec<u8>>::decode(results[0].outcome.as_ref().unwrap()).unwrap(),
        Some(b"old".to_vec())
    );
    assert_eq!(
        Option::<Vec<u8>>::decode(results[1].outcome.as_ref().unwrap()).unwrap(),
        Some(b"new".to_vec())
    );
}

#[test]
fn replay_reports_unexpected_host_calls_ports_and_outputs_for_mismatches() {
    let rec = two_port_recording();

    let mut extra_call = matching_two_port_module();
    extra_call.host_calls = vec![
        Vec::new(),
        Vec::new(),
        vec![HostRequest::StorageKeys.encode().unwrap()],
    ];
    assert_eq!(
        replay_node(&ScriptRuntime, &extra_call, &rec, &ReplayOptions::default()),
        Err(NodeReplayError::UnexpectedHostCall {
            phase: ReplayPhase::Step(0),
            call_index: 0,
            expected: None,
            actual: HostCallKind::StorageKeys,
        })
    );

    let mut rec_init = rec.clone();
    rec_init.init_host_calls = vec![RecordedHostCall {
        kind: HostCallKind::StorageSet,
        response: HostResponse::Pending { id: 0 },
    }];
    let mut wrong_kind = matching_two_port_module();
    wrong_kind.host_calls = vec![vec![HostRequest::StorageKeys.encode().unwrap()]];
    assert_eq!(
        replay_node(
            &ScriptRuntime,
            &wrong_kind,
            &rec_init,
            &ReplayOptions::default()
        ),
        Err(NodeReplayError::UnexpectedHostCall {
            phase: ReplayPhase::Init,
            call_index: 0,
            expected: Some(HostCallKind::StorageSet),
            actual: HostCallKind::StorageKeys,
        })
    );

    let mut bad_of = matching_two_port_module();
    bad_of.responses[1] = Response::Error("unsupported".into()).encode().unwrap();
    assert_eq!(
        replay_node(&ScriptRuntime, &bad_of, &rec, &ReplayOptions::default()),
        Err(NodeReplayError::OutputsForMismatch {
            call: 0,
            before_step: 0
        })
    );
}

#[test]
fn replay_reports_input_and_output_port_count_mismatches_independently() {
    let rec = two_port_recording();
    let mut bad_inputs = matching_two_port_module();
    bad_inputs.responses[0] = Response::Ports {
        inputs: Vec::new(),
        outputs: rec.outputs.clone(),
        optional_inputs: Vec::new(),
    }
    .encode()
    .unwrap();
    assert_eq!(
        replay_node(&ScriptRuntime, &bad_inputs, &rec, &ReplayOptions::default()),
        Err(NodeReplayError::PortsMismatch {
            recorded_inputs: 1,
            actual_inputs: 0,
            recorded_outputs: 2,
            actual_outputs: 2,
        })
    );

    let mut bad_outputs = matching_two_port_module();
    bad_outputs.responses[0] = Response::Ports {
        inputs: rec.inputs.clone(),
        outputs: vec![schema("a")],
        optional_inputs: Vec::new(),
    }
    .encode()
    .unwrap();
    assert_eq!(
        replay_node(
            &ScriptRuntime,
            &bad_outputs,
            &rec,
            &ReplayOptions::default()
        ),
        Err(NodeReplayError::PortsMismatch {
            recorded_inputs: 1,
            actual_inputs: 1,
            recorded_outputs: 2,
            actual_outputs: 1,
        })
    );
}

fn empty_sink_recording() -> Recording {
    Recording {
        description: NodeDescription {
            kind: "sink".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
        role: Role::Sink,
        orders: None,
        fuel: FUEL,
        inputs: vec![schema("close")],
        outputs: Vec::new(),
        init_host_calls: Vec::new(),
        initial_rng: None,
        outputs_for: Vec::new(),
        steps: Vec::new(),
    }
}

fn single_response_module(response: &Response) -> ScriptModule {
    ScriptModule {
        responses: vec![response.encode().unwrap()],
        host_calls: Vec::new(),
        fail_instantiate: false,
    }
}

#[test]
fn replay_handles_sink_roles_and_unexpected_init_responses() {
    let sink_rec = empty_sink_recording();
    let opts = ReplayOptions::default();

    let ok_sink = single_response_module(&Response::Ports {
        inputs: vec![schema("close")],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    });
    assert_eq!(
        replay_node(&ScriptRuntime, &ok_sink, &sink_rec, &opts)
            .unwrap()
            .steps,
        0
    );

    let bad_sink = single_response_module(&Response::Ports {
        inputs: vec![schema("close")],
        outputs: vec![schema("x")],
        optional_inputs: Vec::new(),
    });
    assert!(matches!(
        replay_node(&ScriptRuntime, &bad_sink, &sink_rec, &opts),
        Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Init,
            ..
        })
    ));

    let init_err = single_response_module(&Response::Error("init boom".into()));
    assert_eq!(
        replay_node(&ScriptRuntime, &init_err, &sink_rec, &opts),
        Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Init,
            message: "init boom".into(),
        })
    );

    let init_wrong = single_response_module(&Response::Fed);
    assert_eq!(
        replay_node(&ScriptRuntime, &init_wrong, &sink_rec, &opts),
        Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Init,
            message: "the plugin didn't answer Init with its ports".into(),
        })
    );
}

#[test]
fn replay_preserves_outputs_for_declared_tags_wrong_len_and_second_host_call_index() {
    let mut rec = two_port_recording();
    rec.outputs[0].tags = vec!["orders".into()];
    rec.outputs_for[0].outputs.as_mut().unwrap()[0].tags = vec!["orders".into()];
    let mut tagged_mod = matching_two_port_module();
    // Module returns derived schemas without tags; replay must copy declared tags from rec.outputs.
    tagged_mod.responses[1] = Response::Outputs(vec![schema("a"), schema("b")])
        .encode()
        .unwrap();
    assert!(replay_node(&ScriptRuntime, &tagged_mod, &rec, &ReplayOptions::default()).is_ok());

    let mut wrong_len_of = rec.clone();
    wrong_len_of.outputs_for[0].outputs = None;
    let mut one_schema_mod = matching_two_port_module();
    one_schema_mod.responses[1] = Response::Outputs(vec![schema("a")]).encode().unwrap();
    assert!(
        replay_node(
            &ScriptRuntime,
            &one_schema_mod,
            &wrong_len_of,
            &ReplayOptions::default()
        )
        .is_ok()
    );

    let mut two_call_rec = two_port_recording();
    two_call_rec.init_host_calls = vec![RecordedHostCall {
        kind: HostCallKind::StorageKeys,
        response: HostResponse::Pending { id: 0 },
    }];
    let mut extra_second = matching_two_port_module();
    extra_second.host_calls = vec![vec![
        HostRequest::StorageKeys.encode().unwrap(),
        HostRequest::StorageKeys.encode().unwrap(),
    ]];
    assert_eq!(
        replay_node(
            &ScriptRuntime,
            &extra_second,
            &two_call_rec,
            &ReplayOptions::default()
        ),
        Err(NodeReplayError::UnexpectedHostCall {
            phase: ReplayPhase::Init,
            call_index: 1,
            expected: None,
            actual: HostCallKind::StorageKeys,
        })
    );
}

#[test]
fn replay_reports_outcome_mismatches_for_recorded_and_actual_errors() {
    let rec = two_port_recording();

    let mut actual_err = matching_two_port_module();
    actual_err.responses[2] = Response::Error("bad math".into()).encode().unwrap();
    assert_eq!(
        replay_node(&ScriptRuntime, &actual_err, &rec, &ReplayOptions::default()),
        Err(NodeReplayError::OutcomeMismatch {
            step: 0,
            recorded_error: None,
            actual_error: Some("bad math".into()),
        })
    );

    let mut err_rec = rec;
    err_rec.outputs_for.clear();
    err_rec.steps.truncate(1);
    err_rec.steps[0].outcome = StepOutcome::Error("expected err".into());
    let mut ok_mod = matching_two_port_module();
    ok_mod.responses.remove(1);
    assert_eq!(
        replay_node(&ScriptRuntime, &ok_mod, &err_rec, &ReplayOptions::default()),
        Err(NodeReplayError::OutcomeMismatch {
            step: 0,
            recorded_error: Some("expected err".into()),
            actual_error: None,
        })
    );
    let mut same_err = ok_mod.clone();
    same_err.responses[1] = Response::Error("expected err".into()).encode().unwrap();
    assert!(
        replay_node(
            &ScriptRuntime,
            &same_err,
            &err_rec,
            &ReplayOptions::default()
        )
        .is_ok()
    );
    let mut diff_err = ok_mod;
    diff_err.responses[1] = Response::Error("other".into()).encode().unwrap();
    assert_eq!(
        replay_node(
            &ScriptRuntime,
            &diff_err,
            &err_rec,
            &ReplayOptions::default()
        ),
        Err(NodeReplayError::OutcomeMismatch {
            step: 0,
            recorded_error: Some("expected err".into()),
            actual_error: Some("other".into()),
        })
    );
}

#[test]
fn replay_reports_invalid_change_role_init_and_fuel_errors() {
    let rec = two_port_recording();

    let mut bad_change = matching_two_port_module();
    bad_change.responses[2] = Response::Changes {
        outputs: vec![vec![Change::Append(bars(&[1], &[1.0]))], Vec::new()],
        rng: Rng::new(7),
        update_again: false,
    }
    .encode()
    .unwrap();
    assert!(matches!(
        replay_node(&ScriptRuntime, &bad_change, &rec, &ReplayOptions::default()),
        Err(NodeReplayError::InvalidOutputChange {
            step: 0,
            port: 0,
            ..
        })
    ));

    let mut bad_role = rec.clone();
    bad_role.role = Role::Tool;
    assert!(matches!(
        replay_node(
            &ScriptRuntime,
            &matching_two_port_module(),
            &bad_role,
            &ReplayOptions::default()
        ),
        Err(NodeReplayError::Recording(_))
    ));
    let mut fail_inst = matching_two_port_module();
    fail_inst.fail_instantiate = true;
    assert!(matches!(
        replay_node(&ScriptRuntime, &fail_inst, &rec, &ReplayOptions::default()),
        Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Init,
            ..
        })
    ));
    let mut low_fuel = rec;
    low_fuel.fuel = 1;
    assert!(matches!(
        replay_node(
            &ScriptRuntime,
            &matching_two_port_module(),
            &low_fuel,
            &ReplayOptions::default()
        ),
        Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Init,
            ..
        })
    ));
}

fn unanchored_recording(ds1: &Dataset) -> Recording {
    Recording {
        description: NodeDescription {
            kind: "unanchored".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
        role: Role::Compute,
        orders: None,
        fuel: FUEL,
        inputs: Vec::new(),
        outputs: vec![schema("a"), schema("b")],
        init_host_calls: Vec::new(),
        initial_rng: Some(Rng::new(1)),
        outputs_for: Vec::new(),
        steps: vec![
            RecordedStep {
                now: Timestamp(1),
                starting_over: true,
                load_older: None,
                inputs: Vec::new(),
                results: Vec::new(),
                host_calls: Vec::new(),
                outcome: StepOutcome::Changes {
                    outputs: vec![vec![Change::Append(ds1.clone())], Vec::new()],
                    port_hashes: vec![PortHash::Unanchored, PortHash::Empty],
                    outputs_hash: None,
                    update_again: false,
                },
            },
            RecordedStep {
                now: Timestamp(2),
                starting_over: false,
                load_older: None,
                inputs: Vec::new(),
                results: Vec::new(),
                host_calls: Vec::new(),
                outcome: StepOutcome::Changes {
                    outputs: vec![vec![Change::Append(bars(&[2], &[20.0]))], Vec::new()],
                    port_hashes: vec![PortHash::Unanchored, PortHash::Empty],
                    outputs_hash: None,
                    update_again: false,
                },
            },
        ],
    }
}

#[test]
fn replay_catches_unanchored_step1_and_empty_port_divergence() {
    let ds1 = bars(&[1], &[10.0]);
    let rec = unanchored_recording(&ds1);
    let ports_enc = Response::Ports {
        inputs: Vec::new(),
        outputs: vec![schema("a"), schema("b")],
        optional_inputs: Vec::new(),
    }
    .encode()
    .unwrap();
    let enc_changes = |outputs: Vec<Vec<Change>>| {
        Response::Changes {
            outputs,
            rng: Rng::new(1),
            update_again: false,
        }
        .encode()
        .unwrap()
    };
    let bad_empty = ScriptModule {
        responses: vec![
            ports_enc.clone(),
            enc_changes(vec![
                vec![Change::Reset(ds1.clone())],
                vec![Change::Reset(ds1.clone())],
            ]),
        ],
        host_calls: Vec::new(),
        fail_instantiate: false,
    };
    assert_eq!(
        replay_node(&ScriptRuntime, &bad_empty, &rec, &ReplayOptions::default()),
        Err(NodeReplayError::OutputDiverged {
            step: 0,
            port: 1,
            recorded: PortHash::Empty,
            actual: Some(dataset_hash(&ds1)),
        })
    );

    let bad_step1 = ScriptModule {
        responses: vec![
            ports_enc,
            enc_changes(vec![vec![Change::Reset(ds1)], Vec::new()]),
            enc_changes(vec![vec![Change::Append(bars(&[2], &[21.0]))], Vec::new()]),
        ],
        host_calls: Vec::new(),
        fail_instantiate: false,
    };
    assert!(matches!(
        replay_node(&ScriptRuntime, &bad_step1, &rec, &ReplayOptions::default()),
        Err(NodeReplayError::OutputDiverged {
            step: 1,
            port: 0,
            recorded: PortHash::Unanchored,
            ..
        })
    ));
}

fn storage_test_services(key: &str, value: &[u8]) -> HostServices {
    let manifest = Manifest {
        id: "test.mem".into(),
        version: "0.1.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![Permission::Storage],
        ..Manifest::BLANK
    };
    let mem = Rc::new(RefCell::new(MemoryStorage::new(65536)));
    mem.borrow_mut().start(
        &manifest.id,
        StorageCall::Set {
            key: key.into(),
            value: value.to_vec(),
            done: crate::Completion::new(0, NodeLink::default().inbox().clone()),
        },
    );
    let storage: Rc<RefCell<dyn StorageBackend>> = Rc::<RefCell<MemoryStorage>>::clone(&mem);
    HostServices::new(Logs::new(), Grants::new(&manifest, &[Permission::Storage]))
        .with_storage(&manifest.id, storage)
}

#[test]
fn replay_end_to_end_record_encode_decode_replay_through_plugin_node() {
    let services = storage_test_services("alpha", b"secret-val");
    let link = services.link();
    let out_ds = bars(&[1], &[123.0]);
    let ports_enc = Response::Ports {
        inputs: Vec::new(),
        outputs: vec![schema("out")],
        optional_inputs: Vec::new(),
    }
    .encode()
    .unwrap();
    let step_enc = Response::Changes {
        outputs: vec![vec![Change::Reset(out_ds.clone())]],
        rng: Rng::new(5),
        update_again: false,
    }
    .encode()
    .unwrap();
    let limits = Limits {
        fuel: FUEL,
        memory_bytes: 128 * 1024,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    let get_alpha = HostRequest::StorageGet { key: "alpha" }.encode().unwrap();
    plugin.host_calls.push_back(vec![get_alpha.clone()]);
    plugin.responses.push_back(ports_enc.clone());
    plugin.responses.push_back(step_enc.clone());

    let mut node = PluginNode::new(plugin, Role::Compute, b"cfg", FUEL, link.clone()).unwrap();
    link.start_recording(RecordConfig::for_kind("test.mem"))
        .unwrap();
    let mut rng = Rng::new(5);
    let mut ctx = Context::new(Timestamp(1), &mut rng, true).with_read_licence(Licence::default());
    node.update(&mut ctx, &[]).unwrap();
    let bytes = link.stop_recording().unwrap().encode().unwrap();
    assert!(!bytes.windows(10).any(|w| w == b"secret-val"));
    let decoded = Recording::decode(&bytes).unwrap();

    let module = ScriptModule {
        responses: vec![ports_enc, step_enc],
        host_calls: vec![vec![get_alpha], Vec::new()],
        fail_instantiate: false,
    };
    assert!(matches!(
        replay_node(&ScriptRuntime, &module, &decoded, &ReplayOptions::default()),
        Err(NodeReplayError::RedactedStoreRead { step: 0, ref key, len: Some(10) }) if key == "alpha"
    ));
    let mut store = BTreeMap::new();
    store.insert("alpha".into(), b"secret-val".to_vec());
    let report = replay_node(
        &ScriptRuntime,
        &module,
        &decoded,
        &ReplayOptions::with_store(store),
    )
    .unwrap();
    assert_eq!(report.outputs_hash, outputs_hash(&[Some(&out_ds)]));
}

#[test]
fn replay_error_display_covers_module_init_and_host_call_variants() {
    let errors: Vec<(NodeReplayError, &str)> = vec![
        (NodeReplayError::Module("bad".into()), "module error: bad"),
        (
            NodeReplayError::Plugin {
                phase: ReplayPhase::OutputsFor {
                    call: 1,
                    before_step: 2,
                },
                message: "trap".into(),
            },
            "OutputsFor #1 (before step 2): trap",
        ),
        (
            NodeReplayError::PortsMismatch {
                recorded_inputs: 1,
                actual_inputs: 2,
                recorded_outputs: 1,
                actual_outputs: 0,
            },
            "Init ports mismatch",
        ),
        (
            NodeReplayError::OutputsForMismatch {
                call: 0,
                before_step: 1,
            },
            "OutputsFor #0 (before step 1)",
        ),
        (
            NodeReplayError::UnexpectedHostCall {
                phase: ReplayPhase::Init,
                call_index: 0,
                expected: Some(HostCallKind::Http),
                actual: HostCallKind::Forget,
            },
            "expected `http`",
        ),
        (
            NodeReplayError::MissingHostCall {
                phase: ReplayPhase::Step(1),
                call_index: 2,
                expected: HostCallKind::StorageSet,
            },
            "missing recorded host call #2 (`storage.set`)",
        ),
    ];
    for (error, needle) in errors {
        let text = format!("{error}");
        assert!(text.contains(needle), "expected `{needle}` in `{text}`");
    }
}

#[test]
fn replay_error_display_covers_divergence_outcome_and_recording_variants() {
    let errors: Vec<(NodeReplayError, &str)> = vec![
        (
            NodeReplayError::UnexpectedHostCall {
                phase: ReplayPhase::Step(2),
                call_index: 1,
                expected: None,
                actual: HostCallKind::Publish,
            },
            "unexpected host call #1 (`publish`)",
        ),
        (
            NodeReplayError::OutputDiverged {
                step: 3,
                port: 0,
                recorded: PortHash::Dataset(1),
                actual: None,
            },
            "actual empty",
        ),
        (
            NodeReplayError::OutcomeMismatch {
                step: 0,
                recorded_error: None,
                actual_error: Some("x".into()),
            },
            "outcome mismatch",
        ),
        (
            NodeReplayError::InvalidOutputChange {
                step: 1,
                port: 0,
                message: "bad".into(),
            },
            "invalid output change: bad",
        ),
        (
            NodeReplayError::UpdateAgainMismatch {
                step: 2,
                recorded: true,
                actual: false,
            },
            "update_again mismatch (recorded true, actual false)",
        ),
        (
            NodeReplayError::Recording("corrupt".into()),
            "recording error: corrupt",
        ),
    ];
    for (error, needle) in errors {
        let text = format!("{error}");
        assert!(text.contains(needle), "expected `{needle}` in `{text}`");
    }
}

#[test]
fn replay_reports_missing_host_calls_in_init_and_outputs_for() {
    let opts = ReplayOptions::default();
    let mut init_rec = empty_sink_recording();
    init_rec.init_host_calls = vec![
        RecordedHostCall {
            kind: HostCallKind::StorageKeys,
            response: HostResponse::Pending { id: 0 },
        },
        RecordedHostCall {
            kind: HostCallKind::StorageSet,
            response: HostResponse::Pending { id: 1 },
        },
    ];
    let mut init_mod = single_response_module(&Response::Ports {
        inputs: vec![schema("close")],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    });
    init_mod.host_calls = vec![vec![HostRequest::StorageKeys.encode().unwrap()]];
    assert_eq!(
        replay_node(&ScriptRuntime, &init_mod, &init_rec, &opts),
        Err(NodeReplayError::MissingHostCall {
            phase: ReplayPhase::Init,
            call_index: 1,
            expected: HostCallKind::StorageSet,
        })
    );

    let mut of_rec = two_port_recording();
    of_rec.outputs_for[0].host_calls = vec![RecordedHostCall {
        kind: HostCallKind::StorageKeys,
        response: HostResponse::Pending { id: 0 },
    }];
    assert_eq!(
        replay_node(&ScriptRuntime, &matching_two_port_module(), &of_rec, &opts),
        Err(NodeReplayError::MissingHostCall {
            phase: ReplayPhase::OutputsFor {
                call: 0,
                before_step: 0,
            },
            call_index: 0,
            expected: HostCallKind::StorageKeys,
        })
    );
}

#[test]
fn replay_reports_missing_host_calls_on_changes_and_error_steps() {
    let opts = ReplayOptions::default();
    let mut step_rec = two_port_recording();
    step_rec.steps[0].host_calls = vec![RecordedHostCall {
        kind: HostCallKind::Publish,
        response: HostResponse::Done,
    }];
    assert_eq!(
        replay_node(
            &ScriptRuntime,
            &matching_two_port_module(),
            &step_rec,
            &opts
        ),
        Err(NodeReplayError::MissingHostCall {
            phase: ReplayPhase::Step(0),
            call_index: 0,
            expected: HostCallKind::Publish,
        })
    );

    let mut err_rec = two_port_recording();
    err_rec.outputs_for.clear();
    err_rec.steps.truncate(1);
    err_rec.steps[0].host_calls = vec![RecordedHostCall {
        kind: HostCallKind::Publish,
        response: HostResponse::Done,
    }];
    err_rec.steps[0].outcome = StepOutcome::Error("fail".into());
    let mut err_mod = matching_two_port_module();
    err_mod.responses.remove(1);
    err_mod.responses[1] = Response::Error("fail".into()).encode().unwrap();
    assert_eq!(
        replay_node(&ScriptRuntime, &err_mod, &err_rec, &opts),
        Err(NodeReplayError::MissingHostCall {
            phase: ReplayPhase::Step(0),
            call_index: 0,
            expected: HostCallKind::Publish,
        })
    );
}

#[test]
fn replay_verifies_update_again_flag_matches_recording() {
    let opts = ReplayOptions::default();
    let mut rec = two_port_recording();
    if let StepOutcome::Changes { update_again, .. } = &mut rec.steps[0].outcome {
        *update_again = true;
    }
    assert_eq!(
        replay_node(&ScriptRuntime, &matching_two_port_module(), &rec, &opts),
        Err(NodeReplayError::UpdateAgainMismatch {
            step: 0,
            recorded: true,
            actual: false,
        })
    );

    let mut flipped_mod = matching_two_port_module();
    if let StepOutcome::Changes { outputs, .. } = &rec.steps[0].outcome {
        flipped_mod.responses[2] = Response::Changes {
            outputs: outputs.clone(),
            rng: Rng::new(7),
            update_again: true,
        }
        .encode()
        .unwrap();
    }
    assert!(replay_node(&ScriptRuntime, &flipped_mod, &rec, &opts).is_ok());
    assert_eq!(
        replay_node(&ScriptRuntime, &flipped_mod, &two_port_recording(), &opts),
        Err(NodeReplayError::UpdateAgainMismatch {
            step: 0,
            recorded: false,
            actual: true,
        })
    );
}

fn failed_store_write_recording(ds: &Dataset) -> Recording {
    let call = |kind, id| RecordedHostCall {
        kind,
        response: HostResponse::Pending { id },
    };
    let err_result = |id, kind, msg: &str| {
        RecordedCallResult::Call(CallResult {
            id,
            outcome: Err(HostError {
                kind,
                message: msg.into(),
            }),
        })
    };
    let marker = |id, key: &str| {
        RecordedCallResult::StoreRead(StoreReadMarker {
            id,
            key: key.into(),
            len: Some(4),
        })
    };
    Recording {
        description: NodeDescription {
            kind: "store-err".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
        role: Role::Compute,
        orders: None,
        fuel: FUEL,
        inputs: Vec::new(),
        outputs: vec![schema("out")],
        init_host_calls: vec![
            call(HostCallKind::StorageSet, 0),
            call(HostCallKind::StorageDelete, 1),
            call(HostCallKind::StorageGet, 2),
            call(HostCallKind::StorageGet, 3),
        ],
        initial_rng: Some(Rng::new(1)),
        outputs_for: Vec::new(),
        steps: vec![RecordedStep {
            results: vec![
                err_result(0, ErrorKind::TooLarge, "quota"),
                err_result(1, ErrorKind::Failed, "disk"),
                marker(2, "k"),
                marker(3, "keep"),
            ],
            ..step_changes(
                1,
                true,
                Vec::new(),
                vec![vec![Change::Reset(ds.clone())]],
                &[Some(ds)],
            )
        }],
    }
}

#[test]
fn replay_skips_store_mutation_when_recorded_set_or_delete_failed() {
    let ds = bars(&[1], &[1.0]);
    let rec = failed_store_write_recording(&ds);
    let module = ScriptModule {
        responses: vec![
            Response::Ports {
                inputs: Vec::new(),
                outputs: vec![schema("out")],
                optional_inputs: Vec::new(),
            }
            .encode()
            .unwrap(),
            Response::Changes {
                outputs: vec![vec![Change::Reset(ds)]],
                rng: Rng::new(1),
                update_again: false,
            }
            .encode()
            .unwrap(),
        ],
        host_calls: vec![
            vec![
                HostRequest::StorageSet {
                    key: "k",
                    value: b"bad!",
                }
                .encode()
                .unwrap(),
                HostRequest::StorageDelete { key: "keep" }.encode().unwrap(),
                HostRequest::StorageGet { key: "k" }.encode().unwrap(),
                HostRequest::StorageGet { key: "keep" }.encode().unwrap(),
            ],
            Vec::new(),
        ],
        fail_instantiate: false,
    };
    let captured = Rc::new(RefCell::new(Vec::new()));
    let runtime = InspectRuntime {
        requests: Rc::clone(&captured),
    };
    let mut store = BTreeMap::new();
    store.insert("k".into(), b"orig".to_vec());
    store.insert("keep".into(), b"stay".to_vec());
    replay_node(&runtime, &module, &rec, &ReplayOptions::with_store(store)).unwrap();
    let reqs = captured.borrow();
    let Request::Update { results, .. } = &reqs[1] else {
        panic!("expected Update");
    };
    assert_eq!(
        Option::<Vec<u8>>::decode(results[2].outcome.as_ref().unwrap()).unwrap(),
        Some(b"orig".to_vec())
    );
    assert_eq!(
        Option::<Vec<u8>>::decode(results[3].outcome.as_ref().unwrap()).unwrap(),
        Some(b"stay".to_vec())
    );
}

#[test]
fn replay_accepts_non_decreasing_outputs_for_including_at_steps_len() {
    let mut rec = two_port_recording();
    let entry = |before_step| RecordedOutputsFor {
        before_step,
        inputs: vec![schema("close")],
        host_calls: Vec::new(),
        outputs: Some(vec![schema("a"), schema("b")]),
    };
    rec.outputs_for = vec![entry(0), entry(0), entry(1), entry(2)];
    let of_resp = Response::Outputs(vec![schema("a"), schema("b")])
        .encode()
        .unwrap();
    let mut module = matching_two_port_module();
    // Insert a second OutputsFor before step 0, one before step 1, and one after step 1 (at 2).
    module.responses.insert(2, of_resp.clone());
    module.responses.insert(4, of_resp.clone());
    module.responses.push(of_resp);
    let report = replay_node(&ScriptRuntime, &module, &rec, &ReplayOptions::default()).unwrap();
    assert_eq!(report.steps, 2);
}

#[test]
fn replay_validates_in_memory_recording_and_starting_over_reset_rule() {
    let opts = ReplayOptions::default();
    let mut no_rng = two_port_recording();
    no_rng.initial_rng = None;
    assert!(matches!(
        replay_node(&ScriptRuntime, &matching_two_port_module(), &no_rng, &opts),
        Err(NodeReplayError::Recording(_))
    ));

    let mut oob_of = two_port_recording();
    oob_of.outputs_for[0].before_step = 9;
    assert!(matches!(
        replay_node(&ScriptRuntime, &matching_two_port_module(), &oob_of, &opts),
        Err(NodeReplayError::Recording(_))
    ));

    let mut unsorted_of = two_port_recording();
    unsorted_of.outputs_for.push(RecordedOutputsFor {
        before_step: 1,
        inputs: vec![schema("close")],
        host_calls: Vec::new(),
        outputs: Some(vec![schema("a"), schema("b")]),
    });
    unsorted_of.outputs_for.swap(0, 1);
    assert!(matches!(
        replay_node(
            &ScriptRuntime,
            &matching_two_port_module(),
            &unsorted_of,
            &opts
        ),
        Err(NodeReplayError::Recording(_))
    ));

    let mut restart_rec = two_port_recording();
    restart_rec.steps[1].starting_over = true;
    assert!(matches!(
        replay_node(
            &ScriptRuntime,
            &matching_two_port_module(),
            &restart_rec,
            &opts
        ),
        Err(NodeReplayError::InvalidOutputChange {
            step: 1,
            port: 0,
            ..
        })
    ));
}

fn record_mid_session_unchanged_two_port(
    p0: &Dataset,
    p1: &Dataset,
    p0_delta: &Dataset,
    p1_delta: &Dataset,
) -> (Recording, Response) {
    let ports = Response::Ports {
        inputs: vec![schema("close")],
        outputs: vec![schema("a"), schema("b")],
        optional_inputs: Vec::new(),
    };
    let mk = |a: Vec<Change>, b: Vec<Change>| Response::Changes {
        outputs: vec![a, b],
        rng: Rng::new(7),
        update_again: false,
    };
    let mut plugin = TestPlugin::new();
    plugin.responses = [
        ports.clone(),
        mk(
            vec![Change::Reset(p0.clone())],
            vec![Change::Reset(p1.clone())],
        ),
        mk(Vec::new(), vec![Change::Reset(p1.clone())]),
        mk(
            vec![Change::Append(p0_delta.clone())],
            vec![Change::Append(p1_delta.clone())],
        ),
    ]
    .iter()
    .map(|r| r.encode().unwrap())
    .collect();
    let link = NodeLink::default();
    let mut node = PluginNode::new(plugin, Role::Compute, b"cfg", FUEL, link.clone()).unwrap();
    let mut rng = Rng::new(7);
    let in1 = bars(&[1], &[1.0]);
    let in2 = bars(&[1, 2], &[1.0, 2.0]);
    let mut step = |t: i64, start: bool, ds: &Dataset, ch: &[Change]| {
        let mut ctx =
            Context::new(Timestamp(t), &mut rng, start).with_read_licence(Licence::default());
        node.update(
            &mut ctx,
            &[Input {
                dataset: ds,
                changes: ch,
            }],
        )
        .unwrap();
    };
    step(1, true, &in1, &[Change::Reset(in1.clone())]);
    link.start_recording(RecordConfig::for_kind("mid")).unwrap();
    step(2, false, &in1, &[]);
    step(3, false, &in2, &[Change::Append(bars(&[2], &[2.0]))]);
    (link.stop_recording().unwrap(), ports)
}

#[test]
fn replay_mid_session_unchanged_port_without_initial_outputs_succeeds() {
    let p0 = bars(&[1], &[10.0]);
    let p1 = bars(&[1], &[100.0]);
    let p0_delta = bars(&[2], &[20.0]);
    let p1_delta = bars(&[2], &[200.0]);
    let (rec, ports) = record_mid_session_unchanged_two_port(&p0, &p1, &p0_delta, &p1_delta);
    let mk = |a: Change, b: Change| Response::Changes {
        outputs: vec![vec![a], vec![b]],
        rng: Rng::new(7),
        update_again: false,
    };
    let fresh_mod = ScriptModule {
        responses: [
            ports,
            mk(Change::Reset(p0), Change::Reset(p1)),
            mk(Change::Append(p0_delta), Change::Append(p1_delta)),
        ]
        .iter()
        .map(|r| r.encode().unwrap())
        .collect(),
        host_calls: Vec::new(),
        fail_instantiate: false,
    };
    let report = replay_node(&ScriptRuntime, &fresh_mod, &rec, &ReplayOptions::default()).unwrap();
    assert_eq!(report.steps, 2);
}
