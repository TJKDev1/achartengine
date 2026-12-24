//! End-to-end WASM integration tests for recording one node and replaying it on wasmtime
//! (#262, ADR 0074).

use std::collections::BTreeMap;
use std::ops::Range;

use achart_abi::manifest::{Role, StaticManifest};
use achart_abi::{CallValue as _, Response, Settings, SettingsCodec};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Licence,
    LicenceRule, Node, NodeDescription, NodeError, Rng, Schema, Timestamp,
};

use crate::testing::{
    NodeReplayError, PortHash, RecordConfig, RecordError, RecordedCallResult, Recording,
    ReplayOptions, ReplayPhase, StoreReadMarker, TestHost, dataset_hash, outputs_hash,
    plugin_node_in, replay, replay_bytes, replay_file, replay_with, with_section,
};

const FUEL: u64 = 10_000_000;

const NO_EXPORT: Licence = Licence {
    export: LicenceRule::Forbidden,
    redistribute: LicenceRule::Allowed,
};

const NO_REDISTRIBUTE: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Forbidden,
};

fn sma_wasm() -> Vec<u8> {
    crate::build_plugin!("achart-plugin-sma").unwrap()
}

fn ema_wasm() -> Vec<u8> {
    crate::build_plugin!("achart-plugin-ema").unwrap()
}

fn counter_wasm() -> Vec<u8> {
    crate::build_plugin!("achart-test-plugin-counter").unwrap()
}

fn sma_settings(period: i64, column: &str) -> Vec<u8> {
    Settings::new()
        .with("period", period)
        .with("column", column)
        .encode()
        .unwrap()
}

fn bars(first_time: i64, closes: &[f64], licence: Licence) -> Dataset {
    let times = (first_time..).take(closes.len()).map(Timestamp).collect();
    let mut close = Column::new("close", ColumnValues::F64(closes.to_vec()));
    close.meta.licence = licence;
    Dataset::new(
        vec![Column::new("time", ColumnValues::Timestamp(times)), close],
        Some("time"),
    )
    .unwrap()
}

fn uneven_bars(times: Range<i64>, licence: Licence) -> Dataset {
    let closes: Vec<f64> = times
        .clone()
        .map(|t| 100.0 + f64::from(i32::try_from(t).unwrap()) / 7.0)
        .collect();
    bars(times.start, &closes, licence)
}

fn desc(kind: &str, settings: &[u8]) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: settings.to_vec(),
        settings_version: 1,
    }
}

#[derive(Debug)]
struct ScriptSource {
    schema: Schema,
    batches: std::collections::VecDeque<Vec<Change>>,
}

impl Node for ScriptSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.schema.clone()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![self.batches.pop_front().unwrap_or_default()])
    }
}

fn bar_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn record_sma_steps(wasm: &[u8], period: i64, steps: &[Vec<Change>]) -> (Recording, u64) {
    let settings = sma_settings(period, "close");
    let (node, link) = plugin_node_in(&TestHost::default(), wasm, &settings, FUEL).unwrap();
    let mut graph = Graph::with_seed(7);
    let src = graph.add_node(
        Box::new(ScriptSource {
            schema: bar_schema(),
            batches: steps.to_vec().into(),
        }),
        desc("source", &[]),
    );
    let sma = graph.add_node(node, desc("achart.sma", &settings));
    graph.connect(src.output(0), sma.input(0)).unwrap();
    link.start_recording(RecordConfig::new(desc("achart.sma", &settings)))
        .unwrap();
    for step_idx in 0..steps.len() {
        graph.wake(src);
        graph
            .step(Timestamp(i64::try_from(step_idx).unwrap() + 100))
            .unwrap();
    }
    let hash = outputs_hash(&[graph.output(sma.output(0))]);
    (link.stop_recording().unwrap(), hash)
}

fn push_uleb(out: &mut Vec<u8>, mut n: usize) {
    loop {
        let byte = u8::try_from(n & 0x7f).unwrap();
        n >>= 7;
        out.push(if n == 0 { byte } else { byte | 0x80 });
        if n == 0 {
            break;
        }
    }
}

fn push_sleb(out: &mut Vec<u8>, mut v: i64) {
    loop {
        let byte = u8::try_from(v & 0x7f).unwrap();
        v >>= 7;
        let done = (v == 0 && (byte & 0x40) == 0) || (v == -1 && (byte & 0x40) != 0);
        out.push(if done { byte } else { byte | 0x80 });
        if done {
            break;
        }
    }
}

fn push_section(wasm: &mut Vec<u8>, id: u8, body: &[u8]) {
    wasm.push(id);
    push_uleb(wasm, body.len());
    wasm.extend_from_slice(body);
}

fn push_export(out: &mut Vec<u8>, name: &str, kind: u8, index: usize) {
    push_uleb(out, name.len());
    out.extend_from_slice(name.as_bytes());
    out.push(kind);
    push_uleb(out, index);
}

fn push_func_body(out: &mut Vec<u8>, body: &[u8]) {
    push_uleb(out, body.len());
    out.extend_from_slice(body);
}

fn build_call_body(segments: &[(usize, &[u8])]) -> Vec<u8> {
    let mut call = vec![
        1, 1, 0x7f, 0x23, 0, 0x21, 2, 0x20, 2, 0x41, 1, 0x6a, 0x24, 0,
    ];
    for (idx, (offset, bytes)) in segments.iter().enumerate() {
        let packed = (u64::try_from(*offset).unwrap() << 32) | u64::try_from(bytes.len()).unwrap();
        call.extend_from_slice(&[0x20, 2, 0x41]);
        push_sleb(&mut call, i64::try_from(idx).unwrap());
        call.extend_from_slice(&[0x46, 0x04, 0x40, 0x42]);
        push_sleb(&mut call, i64::try_from(packed).unwrap());
        call.extend_from_slice(&[0x0f, 0x0b]);
    }
    call.extend_from_slice(&[0x00, 0x0b]);
    call
}

/// Builds a genuine WASM compute plugin with a valid `achart.manifest` section that returns
/// `responses[0]` on `Init`, `responses[1]` on the first `Update`, and so on.
fn wasm_compute_plugin(id: &'static str, responses: &[Response]) -> Vec<u8> {
    let encoded: Vec<Vec<u8>> = responses.iter().map(|r| r.encode().unwrap()).collect();
    let mut offset: usize = 64;
    let mut segments = Vec::with_capacity(encoded.len());
    for bytes in &encoded {
        segments.push((offset, bytes.as_slice()));
        offset += bytes.len().max(1);
    }
    let bump_start = i64::try_from(offset.next_multiple_of(8)).unwrap();
    let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    push_section(
        &mut wasm,
        1,
        &[
            3, 0x60, 1, 0x7f, 1, 0x7f, 0x60, 2, 0x7f, 0x7f, 0, 0x60, 2, 0x7f, 0x7f, 1, 0x7e,
        ],
    );
    push_section(&mut wasm, 3, &[3, 0, 1, 2]);
    push_section(&mut wasm, 5, &[1, 0x00, 2]);
    let mut globals = vec![2, 0x7f, 0x01, 0x41, 0x00, 0x0b, 0x7f, 0x01, 0x41];
    push_sleb(&mut globals, bump_start);
    globals.push(0x0b);
    push_section(&mut wasm, 6, &globals);
    let mut exports = vec![4];
    push_export(&mut exports, "memory", 0x02, 0);
    push_export(&mut exports, "alloc", 0x00, 0);
    push_export(&mut exports, "free", 0x00, 1);
    push_export(&mut exports, "call", 0x00, 2);
    push_section(&mut wasm, 7, &exports);
    let mut code = vec![3];
    push_func_body(
        &mut code,
        &[
            1, 1, 0x7f, 0x23, 1, 0x21, 1, 0x20, 1, 0x20, 0, 0x6a, 0x24, 1, 0x20, 1, 0x0b,
        ],
    );
    push_func_body(&mut code, &[0, 0x0b]);
    push_func_body(&mut code, &build_call_body(&segments));
    push_section(&mut wasm, 10, &code);
    let mut data = Vec::new();
    push_uleb(&mut data, segments.len());
    for (seg_off, bytes) in &segments {
        data.extend_from_slice(&[0x00, 0x41]);
        push_sleb(&mut data, i64::try_from(*seg_off).unwrap());
        data.push(0x0b);
        push_uleb(&mut data, bytes.len());
        data.extend_from_slice(bytes);
    }
    push_section(&mut wasm, 11, &data);
    with_section(
        &wasm,
        achart_host::manifest::SECTION,
        &encode_compute_manifest(id),
    )
    .unwrap()
}

fn encode_compute_manifest(id: &'static str) -> Vec<u8> {
    match id {
        "test.two_v1" => {
            const M: StaticManifest = StaticManifest {
                id: "test.two_v1",
                version: "0.1.0",
                roles: &[Role::Compute],
                permissions: &[],
                ..StaticManifest::BLANK
            };
            M.encode::<{ M.encoded_len() }>().unwrap().to_vec()
        }
        "test.two_v2" => {
            const M: StaticManifest = StaticManifest {
                id: "test.two_v2",
                version: "0.2.0",
                roles: &[Role::Compute],
                permissions: &[],
                ..StaticManifest::BLANK
            };
            M.encode::<{ M.encoded_len() }>().unwrap().to_vec()
        }
        other => panic!("add a StaticManifest arm for `{other}`"),
    }
}

fn two_port_wasm_pair() -> (Vec<u8>, Vec<u8>, Dataset, Dataset) {
    let p0_s0 = bars(1, &[10.0], Licence::default());
    let p1_s0 = bars(1, &[100.0], Licence::default());
    let p0_s1 = bars(2, &[20.0], Licence::default());
    let p1_s1 = bars(2, &[200.0], Licence::default());
    let p0_s2 = bars(3, &[30.0], Licence::default());
    let p1_s2_v1 = bars(3, &[300.0], Licence::default());
    let p1_s2_v2 = bars(3, &[300.5], Licence::default());
    let ports = Response::Ports {
        inputs: vec![bar_schema()],
        outputs: vec![bar_schema(), bar_schema()],
        optional_inputs: Vec::new(),
    };
    let mk = |a: Change, b: Change| Response::Changes {
        outputs: vec![vec![a], vec![b]],
        rng: Rng::new(7),
        update_again: false,
    };
    let outputs_for = Response::Outputs(vec![bar_schema(), bar_schema()]);
    let s0 = mk(Change::Reset(p0_s0), Change::Reset(p1_s0.clone()));
    let s1 = mk(Change::Append(p0_s1), Change::Append(p1_s1.clone()));
    let s2_v1 = mk(
        Change::Append(p0_s2.clone()),
        Change::Append(p1_s2_v1.clone()),
    );
    let s2_v2 = mk(Change::Append(p0_s2), Change::Append(p1_s2_v2.clone()));
    let v1 = wasm_compute_plugin(
        "test.two_v1",
        &[
            ports.clone(),
            outputs_for.clone(),
            s0.clone(),
            s1.clone(),
            s2_v1,
        ],
    );
    let v2 = wasm_compute_plugin("test.two_v2", &[ports, outputs_for, s0, s1, s2_v2]);

    let mut exp_p1 = p1_s0.clone();
    exp_p1.append(&p1_s1).unwrap();
    exp_p1.append(&p1_s2_v1).unwrap();
    let mut act_p1 = p1_s0;
    act_p1.append(&p1_s1).unwrap();
    act_p1.append(&p1_s2_v2).unwrap();
    (v1, v2, exp_p1, act_p1)
}

fn prime_counter_store(host: &TestHost, wasm: &[u8], count: usize) -> Vec<u8> {
    let empty = Settings::new().encode().unwrap();
    let (primer, _link) = plugin_node_in(host, wasm, &empty, FUEL).unwrap();
    let mut graph = Graph::with_seed(1);
    let id = graph.add_node(primer, desc("test.counter", &empty));
    for t in 1..=count {
        graph.wake(id);
        graph.step(Timestamp(i64::try_from(t).unwrap())).unwrap();
    }
    host.storage
        .borrow()
        .get("test.counter", "count")
        .unwrap()
        .to_vec()
}

#[test]
fn sma_recording_round_trips_through_bytes_and_file_to_exact_output_hash() {
    let wasm = sma_wasm();
    let steps = vec![
        vec![Change::Reset(uneven_bars(0..15, Licence::default()))],
        vec![Change::Append(uneven_bars(15..20, Licence::default()))],
        vec![Change::UpdateLast(bars(19, &[123.456], Licence::default()))],
        vec![Change::Revise {
            rows: 6..8,
            with: uneven_bars(6..9, Licence::default()),
        }],
    ];
    let (recording, expected_hash) = record_sma_steps(&wasm, 5, &steps);
    assert_eq!(recording.steps.len(), 4);
    assert_eq!(recording.final_outputs_hash(), Some(expected_hash));

    let encoded = recording.encode().unwrap();
    let report = replay_bytes(&encoded, &wasm, &ReplayOptions::default()).unwrap();
    assert_eq!(report.steps, 4);
    assert_eq!(report.outputs_hash, expected_hash);

    let path = std::env::temp_dir().join(format!(
        "achart_replay_test_{}_{}.arec",
        std::process::id(),
        expected_hash
    ));
    std::fs::write(&path, &encoded).unwrap();
    let file_report = replay_file(&path, &wasm, &ReplayOptions::default()).unwrap();
    drop(std::fs::remove_file(&path));
    assert_eq!(file_report, report);
}

#[test]
fn sma_recording_replayed_against_ema_reports_step_and_port() {
    let (recording, _) = record_sma_steps(
        &sma_wasm(),
        5,
        &[vec![Change::Reset(uneven_bars(0..15, Licence::default()))]],
    );
    let err = replay(&recording, &ema_wasm()).unwrap_err();
    assert!(
        matches!(
            err,
            NodeReplayError::OutputDiverged {
                step: 0,
                port: 0,
                ..
            }
        ),
        "expected divergence at step 0, port 0, got {err:?}"
    );
}

#[test]
fn modified_wasm_module_reports_exact_later_step_and_port_that_changed() {
    let (v1_wasm, v2_wasm, expected_p1, actual_p1) = two_port_wasm_pair();
    let (node, link) = plugin_node_in(&TestHost::default(), &v1_wasm, &[], FUEL).unwrap();
    let mut graph = Graph::with_seed(7);
    let src = graph.add_node(
        Box::new(ScriptSource {
            schema: bar_schema(),
            batches: vec![
                vec![Change::Reset(bars(1, &[1.0], Licence::default()))],
                vec![Change::Append(bars(2, &[2.0], Licence::default()))],
                vec![Change::Append(bars(3, &[3.0], Licence::default()))],
            ]
            .into(),
        }),
        desc("src", &[]),
    );
    let target = graph.add_node(node, desc("test.two_v1", &[]));
    link.start_recording(RecordConfig::for_kind("test.two_v1"))
        .unwrap();
    graph.connect(src.output(0), target.input(0)).unwrap();
    for t in 1..=3 {
        graph.wake(src);
        graph.step(Timestamp(t)).unwrap();
    }
    let recording = link.stop_recording().unwrap();
    let encoded = recording.encode().unwrap();

    let report = replay_bytes(&encoded, &v1_wasm, &ReplayOptions::default()).unwrap();
    assert_eq!(report.steps, 3);
    assert_eq!(Some(report.outputs_hash), recording.final_outputs_hash());

    assert_eq!(
        replay_bytes(&encoded, &v2_wasm, &ReplayOptions::default()),
        Err(NodeReplayError::OutputDiverged {
            step: 2,
            port: 1,
            recorded: PortHash::Dataset(dataset_hash(&expected_p1)),
            actual: Some(dataset_hash(&actual_p1)),
        })
    );
}

#[test]
fn storage_plugin_redacts_store_bytes_stops_without_store_and_replays_with_store() {
    let wasm = counter_wasm();
    let host = TestHost::default();
    let empty = Settings::new().encode().unwrap();
    let stored = prime_counter_store(&host, &wasm, 77);
    assert_eq!(stored, 77_i64.to_le_bytes());

    let (node, link) = plugin_node_in(&host, &wasm, &empty, FUEL).unwrap();
    let mut graph = Graph::with_seed(2);
    let id = graph.add_node(node, desc("test.counter", &empty));
    link.start_recording(RecordConfig::new(desc("test.counter", &empty)))
        .unwrap();
    graph.wake(id);
    graph.step(Timestamp(1_000)).unwrap();
    graph.wake(id);
    graph.step(Timestamp(2_000)).unwrap();
    let recording = link.stop_recording().unwrap();

    assert_eq!(
        recording.steps[0].results,
        vec![RecordedCallResult::StoreRead(StoreReadMarker {
            id: 0,
            key: "count".into(),
            len: Some(8),
        })]
    );
    let encoded = recording.encode().unwrap();
    assert!(
        !encoded
            .windows(stored.len())
            .any(|w| w == stored.as_slice())
    );

    assert_eq!(
        replay_bytes(&encoded, &wasm, &ReplayOptions::default()),
        Err(NodeReplayError::RedactedStoreRead {
            step: 0,
            key: "count".into(),
            len: Some(8),
        })
    );

    let mut supplied = BTreeMap::new();
    supplied.insert("count".into(), stored);
    let report = replay_bytes(&encoded, &wasm, &ReplayOptions::with_store(supplied)).unwrap();
    assert_eq!(report.steps, 2);
    assert_eq!(
        report.outputs_hash,
        outputs_hash(&[graph.output(id.output(0))])
    );

    let mut wrong_store = BTreeMap::new();
    wrong_store.insert("count".into(), 999_i64.to_le_bytes().to_vec());
    assert!(matches!(
        replay_bytes(&encoded, &wasm, &ReplayOptions::with_store(wrong_store)),
        Err(NodeReplayError::OutputDiverged {
            step: 0,
            port: 0,
            ..
        })
    ));
}

/// The account plugin claims its name in Init, reads its balance once it holds the name, and then
/// writes in each update. The replay has no other node and no app that settles claims, so each
/// answer has to come from the recording.
#[test]
fn a_claim_and_its_answer_replay_from_the_recording() {
    let wasm = crate::build_plugin!("achart-test-plugin-account").unwrap();
    let settings = Settings::new().with("name", "a").encode().unwrap();
    let theirs = ("test.account".to_owned(), "a".to_owned());
    let host = TestHost::default();
    host.claimed_elsewhere.borrow_mut().insert(theirs.clone());
    let (node, link) = plugin_node_in(&host, &wasm, &settings, FUEL).unwrap();
    let mut graph = Graph::with_seed(2);
    let id = graph.add_node(node, desc("test.account", &settings));
    link.start_recording(RecordConfig::new(desc("test.account", &settings)))
        .unwrap();
    for now in 0..6 {
        if now == 2 {
            host.claimed_elsewhere.borrow_mut().remove(&theirs);
        }
        host.settle_claims([(id, &link)]);
        graph.wake(id);
        graph.step(Timestamp(now)).unwrap();
    }
    let recording = link.stop_recording().unwrap();
    let results = recording.steps.iter().flat_map(|step| &step.results);
    let answers: Vec<bool> = results
        .filter_map(|result| match result {
            RecordedCallResult::Call(result) => bool::decode(result.outcome.as_ref().ok()?).ok(),
            RecordedCallResult::StoreRead(_) => None,
        })
        .collect();
    assert_eq!(answers, [false, true]);
    let report = replay_bytes(
        &recording.encode().unwrap(),
        &wasm,
        &ReplayOptions::with_store(BTreeMap::new()),
    )
    .unwrap();
    assert_eq!(report.steps, 6);
    let live = graph.output(id.output(0)).unwrap();
    assert_eq!(
        live.column("holds").unwrap().values,
        ColumnValues::Bool(vec![true])
    );
    assert_eq!(report.outputs_hash, outputs_hash(&[Some(live)]));
}

#[test]
fn sma_refuses_export_forbidden_rows_without_failing_live_graph() {
    let settings = sma_settings(3, "close");
    let wasm = sma_wasm();
    let (node, link) = plugin_node_in(&TestHost::default(), &wasm, &settings, FUEL).unwrap();
    let mut graph = Graph::with_seed(7);
    let src = graph.add_node(
        Box::new(ScriptSource {
            schema: bar_schema(),
            batches: vec![vec![Change::Reset(uneven_bars(0..6, NO_EXPORT))]].into(),
        }),
        desc("src", &[]),
    );
    let sma = graph.add_node(node, desc("achart.sma", &settings));
    graph.connect(src.output(0), sma.input(0)).unwrap();
    link.start_recording(RecordConfig::for_kind("achart.sma"))
        .unwrap();
    graph.wake(src);
    graph.step(Timestamp(1)).unwrap();
    assert!(graph.output(sma.output(0)).is_some());
    assert_eq!(link.stop_recording(), Err(RecordError::ExportForbidden));
}

#[test]
fn sma_records_and_replays_redistribute_forbidden_rows() {
    let wasm = sma_wasm();
    let (rec, expected_hash) = record_sma_steps(
        &wasm,
        3,
        &[
            vec![Change::Reset(uneven_bars(0..6, NO_REDISTRIBUTE))],
            vec![Change::Append(uneven_bars(6..9, NO_REDISTRIBUTE))],
        ],
    );
    let bytes = rec.encode().unwrap();
    let report = replay_bytes(&bytes, &wasm, &ReplayOptions::default()).unwrap();
    assert_eq!(report.outputs_hash, expected_hash);
}

#[test]
fn mid_session_sma_recording_with_initial_outputs_replays_from_fresh_init() {
    let settings = sma_settings(3, "close");
    let wasm = sma_wasm();
    let (node, link) = plugin_node_in(&TestHost::default(), &wasm, &settings, FUEL).unwrap();
    let mut graph = Graph::with_seed(7);
    let src = graph.add_node(
        Box::new(ScriptSource {
            schema: bar_schema(),
            batches: vec![
                vec![Change::Reset(uneven_bars(0..6, Licence::default()))],
                vec![Change::Append(uneven_bars(6..8, Licence::default()))],
                vec![Change::UpdateLast(bars(7, &[150.0], Licence::default()))],
                vec![Change::Append(uneven_bars(8..12, Licence::default()))],
                vec![Change::Revise {
                    rows: 4..6,
                    with: uneven_bars(4..6, Licence::default()),
                }],
            ]
            .into(),
        }),
        desc("src", &[]),
    );
    let sma = graph.add_node(node, desc("achart.sma", &settings));
    graph.connect(src.output(0), sma.input(0)).unwrap();

    for t in 1..=2 {
        graph.wake(src);
        graph.step(Timestamp(t)).unwrap();
    }
    let initial = vec![graph.output(sma.output(0)).cloned()];
    link.start_recording(
        RecordConfig::for_kind("achart.sma")
            .with_read_licence(graph.read_licence(sma).unwrap())
            .with_initial_outputs(initial),
    )
    .unwrap();
    for t in 3..=5 {
        graph.wake(src);
        graph.step(Timestamp(t)).unwrap();
    }
    let recording = link.stop_recording().unwrap();
    assert_eq!(recording.steps.len(), 3);
    assert!(recording.steps[0].starting_over);
    let bytes = recording.encode().unwrap();
    let report = replay_bytes(&bytes, &wasm, &ReplayOptions::default()).unwrap();
    assert_eq!(
        report.outputs_hash,
        outputs_hash(&[graph.output(sma.output(0))])
    );
}

#[test]
fn wasmtime_harness_validates_role_settings_bytes_file_and_fuel() {
    const TOOL: StaticManifest = StaticManifest {
        id: "test.tool",
        version: "0.1.0",
        roles: &[Role::Tool],
        permissions: &[],
        ..StaticManifest::BLANK
    };
    let wasm = sma_wasm();
    let (recording, _) = record_sma_steps(
        &wasm,
        3,
        &[vec![Change::Reset(uneven_bars(0..5, Licence::default()))]],
    );
    let tool_bytes = TOOL.encode::<{ TOOL.encoded_len() }>().unwrap();
    let tool_wasm = with_section(&wasm, achart_host::manifest::SECTION, &tool_bytes).unwrap();
    assert!(matches!(
        replay(&recording, &tool_wasm),
        Err(NodeReplayError::Module(_))
    ));

    let mut bad_settings = recording.clone();
    bad_settings.description.settings = sma_settings(0, "close");
    assert!(matches!(
        replay(&bad_settings, &wasm),
        Err(NodeReplayError::Module(_))
    ));

    assert!(matches!(
        replay(&recording, b"not wasm"),
        Err(NodeReplayError::Module(_))
    ));
    assert!(matches!(
        replay_bytes(b"not a recording", &wasm, &ReplayOptions::default()),
        Err(NodeReplayError::Recording(_))
    ));
    assert!(matches!(
        replay_file(
            std::env::temp_dir().join("achart_definitely_missing_recording_262.arec"),
            &wasm,
            &ReplayOptions::default()
        ),
        Err(NodeReplayError::Recording(_))
    ));

    let mut tiny_fuel = recording;
    tiny_fuel.fuel = 10;
    assert!(matches!(
        replay_with(&tiny_fuel, &wasm, &ReplayOptions::default()),
        Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Init,
            ..
        })
    ));
}

#[test]
fn read_bounded_caps_reads_at_max_bytes_plus_one() {
    let exact = replay::read_bounded(&[1_u8; 8][..], 8).unwrap();
    assert_eq!(exact, vec![1_u8; 8]);

    let oversized = replay::read_bounded(&[2_u8; 16][..], 8).unwrap();
    assert_eq!(oversized, vec![2_u8; 9]);
    assert!(matches!(
        Recording::decode_with_limit(&oversized, 8),
        Err(achart_host::RecordingDecodeError::TooLarge { len: 9, max: 8 })
    ));
}
