use achart_abi::{ABI_VERSION, Request, Response, encode_init, encode_update};
use achart_core::{Change, Column, ColumnValues, Dataset, Timestamp};

use crate::SmaPlugin;

fn settings(period: u32, column: &str) -> Vec<u8> {
    let mut settings = period.to_le_bytes().to_vec();
    settings.extend_from_slice(column.as_bytes());
    settings
}

fn bars(first_time: i64, closes: &[f64]) -> Dataset {
    let times = (first_time..).take(closes.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

fn answer(plugin: &mut SmaPlugin, request: &[u8]) -> Response {
    Response::decode(&plugin.answer_bytes(request)).unwrap()
}

fn init(plugin: &mut SmaPlugin, settings: &[u8]) -> Response {
    answer(plugin, &encode_init(settings).unwrap())
}

fn update(plugin: &mut SmaPlugin, starting_over: bool, changes: &[Change]) -> Response {
    let request = encode_update(Timestamp(0), starting_over, &[changes]).unwrap();
    answer(plugin, &request)
}

fn error(message: &str) -> Response {
    Response::Error(message.into())
}

#[test]
fn init_answers_with_the_smas_ports() {
    let mut plugin = SmaPlugin::default();
    let Response::Ports { inputs, outputs } = init(&mut plugin, &settings(3, "close")) else {
        panic!("Init gets ports");
    };
    let (input, output) = (&inputs[0], &outputs[0]);
    assert_eq!(
        input.columns[0].name, "close",
        "reads the column it was set up with"
    );
    assert_eq!(output.columns[1].name, "sma", "writes `sma`");
}

#[test]
fn init_refuses_bad_settings_and_other_abi_versions() {
    let other_version = Request::Init {
        abi_version: ABI_VERSION + 1,
        settings: settings(3, "close"),
    };
    let cases = [
        (
            "short settings",
            encode_init(&[3, 0]).unwrap(),
            "the settings start with a 4-byte period",
        ),
        (
            "period 0",
            encode_init(&settings(0, "close")).unwrap(),
            "the period is 0",
        ),
        (
            "column name not UTF-8",
            encode_init(&[3, 0, 0, 0, 0xff]).unwrap(),
            "the column name: invalid utf-8 sequence of 1 bytes from index 0",
        ),
        (
            "another ABI version",
            other_version.encode().unwrap(),
            "built for ABI version 0, but the host speaks 1",
        ),
        (
            "not a request",
            vec![0xc1],
            "couldn't decode the request: expected a request: an array at byte 0",
        ),
    ];
    for (case, request, message) in cases {
        let mut plugin = SmaPlugin::default();
        assert_eq!(answer(&mut plugin, &request), error(message), "{case}");
    }
}

#[test]
fn updates_apply_the_changes_and_send_only_new_averages() {
    let mut plugin = SmaPlugin::default();
    init(&mut plugin, &settings(2, "close"));
    let reset = [Change::Reset(bars(1, &[1.0, 3.0]))];
    assert_eq!(
        update(&mut plugin, true, &reset),
        Response::Changes(vec![vec![Change::Reset(line(&[(2, 2.0)]))]]),
        "the first update resets the output"
    );
    let append = [Change::Append(bars(3, &[7.0]))];
    assert_eq!(
        update(&mut plugin, false, &append),
        Response::Changes(vec![vec![Change::Append(line(&[(3, 5.0)]))]]),
        "an appended bar appends one average, from the plugin's copy of the input"
    );
}

#[test]
fn updates_fail_without_init_or_a_first_reset() {
    let append = [Change::Append(bars(1, &[1.0]))];
    let mut plugin = SmaPlugin::default();
    assert_eq!(
        update(&mut plugin, false, &append),
        error("Update came before Init"),
        "no Init"
    );
    init(&mut plugin, &settings(2, "close"));
    assert_eq!(
        update(&mut plugin, false, &append),
        error("an input's first change must be a reset"),
        "no reset"
    );
    assert_eq!(
        update(&mut plugin, false, &[]),
        error("the input has had no reset"),
        "no changes at all"
    );
    let two_inputs = encode_update(Timestamp(0), true, &[&[], &[]]).unwrap();
    assert_eq!(
        answer(&mut plugin, &two_inputs),
        error("an SMA has one input, got 2"),
        "two inputs"
    );
}

/// The SMA's output: `time` and `sma`.
fn line(pairs: &[(i64, f64)]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(pairs.iter().map(|&(t, _)| Timestamp(t)).collect()),
            ),
            Column::new(
                "sma",
                ColumnValues::F64(pairs.iter().map(|&(_, sma)| sma).collect()),
            ),
        ],
        Some("time"),
    )
    .unwrap()
}
