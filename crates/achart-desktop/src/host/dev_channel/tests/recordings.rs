//! Recording a live plugin through the developer channel.

use achart_core::{
    Change, Column, ColumnValues, Context, Dataset, Input, LicenceRule, Node, NodeDescription,
    NodeError, Schema, Timestamp,
};
use achart_dev_channel::ErrorKind;
use achart_host::{MAX_RECORDING_BYTES, Recording};

use super::super::super::tests::add;
use super::{args, ask, get, index, items, logger, number, opened, reopen, text, wake_and_step};

#[test]
fn a_recording_can_use_the_last_byte_of_the_channel_budget() {
    let (mut host, channel) = opened("dev-last");
    let id = add(&mut host, "achart-test-plugin-random-walk");
    let query = args(&format!(r#"{{"node":{}}}"#, id.index()));
    // Without a graph step, the next recording has the same encoded size.
    ask(&mut host, "record.start", Some(query.clone())).unwrap();
    let first = ask(&mut host, "record.stop", Some(query.clone())).unwrap();
    let size = std::fs::read(text(get(&first, "path"))).unwrap().len();
    host.dev
        .as_mut()
        .unwrap()
        .recordings
        .set_usage(1, MAX_RECORDING_BYTES - size);

    ask(&mut host, "record.start", Some(query.clone())).unwrap();
    let last = ask(&mut host, "record.stop", Some(query.clone())).unwrap();
    assert_eq!(std::fs::read(text(get(&last, "path"))).unwrap().len(), size);
    assert_eq!(
        host.dev.as_ref().unwrap().recordings.usage(),
        (2, MAX_RECORDING_BYTES)
    );
    assert_eq!(
        ask(&mut host, "record.start", Some(query))
            .unwrap_err()
            .kind,
        ErrorKind::Failed
    );
    assert_eq!(channel.folder().join("out").read_dir().unwrap().count(), 2);
}

#[test]
fn recording_usage_counts_each_file_and_resets_on_reopen() {
    let (mut host, channel) = opened("dev-record-usage");
    let id = add(&mut host, "achart-test-plugin-random-walk");
    let query = args(&format!(r#"{{"node":{}}}"#, id.index()));
    let mut bytes = 0;
    for files in 1..=2 {
        ask(&mut host, "record.start", Some(query.clone())).unwrap();
        let stop = ask(&mut host, "record.stop", Some(query.clone())).unwrap();
        bytes += std::fs::read(text(get(&stop, "path"))).unwrap().len();
        assert_eq!(
            host.dev.as_ref().unwrap().recordings.usage(),
            (files, bytes)
        );
    }
    let _next = reopen(&mut host, channel, "dev-usage-next");
    assert_eq!(host.dev.as_ref().unwrap().recordings.usage(), (0, 0));
}

#[test]
fn the_host_chooses_the_file_and_records_the_live_node() {
    let (mut host, channel) = opened("dev-record");
    let id = add(&mut host, "achart-test-plugin-random-walk");
    let outside = channel.folder().join("outside");
    let query = args(&format!(
        r#"{{"node":{},"path":{:?}}}"#,
        id.index(),
        outside.display().to_string()
    ));
    assert_eq!(
        ask(&mut host, "record.start", None).unwrap_err().kind,
        ErrorKind::BadRequest
    );
    let start = ask(&mut host, "record.start", Some(query.clone())).unwrap();
    assert_eq!(number(get(&start, "node")), index(id));
    assert_eq!(
        ask(&mut host, "record.start", Some(query.clone()))
            .unwrap_err()
            .kind,
        ErrorKind::Busy
    );
    wake_and_step(&mut host, id, 11);
    let list = ask(&mut host, "record.list", None).unwrap();
    assert_eq!(
        items(get(&list, "nodes"))
            .iter()
            .map(number)
            .collect::<Vec<_>>(),
        [index(id)]
    );
    let stop = ask(&mut host, "record.stop", Some(query.clone())).unwrap();
    let path = std::path::Path::new(text(get(&stop, "path")));
    assert_eq!(path.parent().unwrap(), channel.folder().join("out"));
    assert!(!outside.exists());
    let recording = Recording::decode(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(
        &recording.description,
        host.graph().description(id).unwrap()
    );
    assert_eq!(recording.steps[0].now, Timestamp(11));
    let report = achart_host_wasmtime::testing::replay_file(
        path,
        &super::wasm("achart-test-plugin-random-walk"),
        &achart_host::ReplayOptions::default(),
    )
    .unwrap();
    assert_eq!(report.steps, 1);
    assert_eq!(
        report.outputs_hash,
        achart_host::outputs_hash(&[host.graph().output(id.output(0))])
    );
    assert_eq!(
        ask(&mut host, "record.stop", Some(query.clone()))
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    ask(&mut host, "record.start", Some(query)).unwrap();
    let _next = reopen(&mut host, channel, "dev-next");
    assert!(!host.node_link(id).unwrap().is_recording());
}

#[cfg(unix)]
#[test]
fn replacing_out_with_a_link_cannot_redirect_a_recording() {
    let (mut host, channel) = opened("dev-out-link");
    let id = add(&mut host, "achart-test-plugin-random-walk");
    let query = args(&format!(r#"{{"node":{}}}"#, id.index()));
    ask(&mut host, "record.start", Some(query.clone())).unwrap();
    let out = channel.folder().join("out");
    let target = channel.folder().join("elsewhere");
    std::fs::rename(&out, &target).unwrap();
    std::os::unix::fs::symlink(&target, &out).unwrap();
    assert_eq!(
        ask(&mut host, "record.stop", Some(query)).unwrap_err().kind,
        ErrorKind::Failed
    );
    assert_eq!(target.read_dir().unwrap().count(), 0);
}

#[derive(Debug)]
struct Restricted(Schema);

impl Node for Restricted {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![self.0.clone()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let mut close = Column::new("close", ColumnValues::F64(vec![1.0]));
        close.meta.licence.export = LicenceRule::Forbidden;
        let time = Column::new("time", ColumnValues::Timestamp(vec![Timestamp(1)]));
        let bars = Dataset::new(vec![time, close], Some("time")).unwrap();
        Ok(vec![vec![Change::Reset(bars)]])
    }
}

#[test]
fn restricted_rows_end_capture_and_block_a_fresh_start() {
    let (mut host, channel) = opened("dev-lic");
    let sma = add(&mut host, "achart-plugin-sma");
    let schema = host.graph().inputs(sma).unwrap()[0].clone();
    let source = host.graph_mut().add_node(
        Box::new(Restricted(schema)),
        NodeDescription {
            kind: "restricted".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
    );
    host.graph_mut()
        .connect(source.output(0), sma.input(0))
        .unwrap();
    let query = args(&format!(r#"{{"node":{}}}"#, sma.index()));
    ask(&mut host, "record.start", Some(query.clone())).unwrap();
    wake_and_step(&mut host, source, 1);
    for op in ["record.stop", "record.start"] {
        assert_eq!(
            ask(&mut host, op, Some(query.clone())).unwrap_err().kind,
            ErrorKind::Licence
        );
    }
    assert_eq!(channel.folder().join("out").read_dir().unwrap().count(), 0);
}

#[test]
fn an_unlinked_text_setting_cannot_escape_through_the_description() {
    use achart_abi::{Settings, SettingsCodec};
    let (mut host, _channel, _) = logger("dev-txt");
    let settings = Settings::new()
        .with("start", 10.0)
        .with("volatility", 0.1)
        .with("token", "private")
        .encode()
        .unwrap();
    let id = host
        .add_node("test.logger", settings, crate::YourDefaults::none())
        .unwrap();
    let query = args(&format!(r#"{{"node":{}}}"#, id.index()));
    assert_eq!(
        ask(&mut host, "record.start", Some(query))
            .unwrap_err()
            .kind,
        ErrorKind::Refused
    );
}

#[test]
fn a_pending_store_read_reaches_the_file_as_a_marker() {
    use achart_host::{RecordedCallResult, StoreReadMarker};
    let (mut host, _channel) = opened("dev-store");
    let id = add(&mut host, "achart-test-plugin-counter");
    host.step(Timestamp(1)).unwrap();
    host.restart(id).unwrap();
    let query = args(&format!(r#"{{"node":{}}}"#, id.index()));
    ask(&mut host, "record.start", Some(query.clone())).unwrap();
    host.step(Timestamp(2)).unwrap();
    let stop = ask(&mut host, "record.stop", Some(query)).unwrap();
    let bytes = std::fs::read(text(get(&stop, "path"))).unwrap();
    let recording = Recording::decode(&bytes).unwrap();
    assert_eq!(
        recording.steps[0].results,
        [RecordedCallResult::StoreRead(StoreReadMarker {
            id: 0,
            key: "count".into(),
            len: Some(8),
        })]
    );
}
