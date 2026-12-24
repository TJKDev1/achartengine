use achart_abi::settings_schema::{FieldKind, Importance, ToSchema};
use achart_abi::{Response, SettingsCodec, encode_init, encode_update};
use achart_sdk::core::{Change, Column, ColumnValues, Context, Dataset, Rng, Timestamp};
use achart_sdk::{ComputePlugin, Settings};

use crate::{SETTINGS, sma};

fn settings(period: i64, column: &str) -> Vec<u8> {
    Settings::new()
        .with("period", period)
        .with("column", column)
        .encode()
        .unwrap()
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

fn answer(plugin: &mut ComputePlugin, request: &[u8]) -> Response {
    Response::decode(&plugin.answer(request)).unwrap()
}

fn init(plugin: &mut ComputePlugin, settings: &[u8]) -> Response {
    answer(plugin, &encode_init(settings, None).unwrap())
}

fn update(plugin: &mut ComputePlugin, starting_over: bool, changes: &[Change]) -> Response {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, starting_over);
    let request = encode_update(&mut context, &[changes], &[]).unwrap();
    answer(plugin, &request)
}

/// The SMA's answer: one change on its output, and the generator it didn't draw from.
fn changes(change: Change) -> Response {
    Response::Changes {
        outputs: vec![vec![change]],
        rng: Rng::new(0),
        update_again: false,
    }
}

fn error(message: &str) -> Response {
    Response::Error(message.into())
}

#[test]
fn init_answers_with_the_smas_ports() {
    let mut plugin = ComputePlugin::new(sma);
    let Response::Ports {
        inputs, outputs, ..
    } = init(&mut plugin, &settings(3, "close"))
    else {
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
fn init_refuses_bad_settings() {
    let no_column = Settings::new().with("period", 3_i64).encode().unwrap();
    let no_period = Settings::new().with("column", "close").encode().unwrap();
    let cases = [
        (
            "no column",
            encode_init(&no_column, None).unwrap(),
            "the setting `column` is missing",
        ),
        (
            "no period",
            encode_init(&no_period, None).unwrap(),
            "the setting `period` is missing",
        ),
        (
            "period 0",
            encode_init(&settings(0, "close"), None).unwrap(),
            "the period must be from 1 to 10000",
        ),
        (
            "period below 0",
            encode_init(&settings(-1, "close"), None).unwrap(),
            "the period must be from 1 to 10000",
        ),
        (
            "period past the cap",
            encode_init(&settings(10_001, "close"), None).unwrap(),
            "the period must be from 1 to 10000",
        ),
        (
            "period past u32::MAX",
            encode_init(&settings(1 << 32, "close"), None).unwrap(),
            "the period must be from 1 to 10000",
        ),
    ];
    for (case, request, message) in cases {
        let mut plugin = ComputePlugin::new(sma);
        assert_eq!(answer(&mut plugin, &request), error(message), "{case}");
    }
}

#[test]
fn updates_apply_the_changes_and_send_only_new_averages() {
    let mut plugin = ComputePlugin::new(sma);
    init(&mut plugin, &settings(2, "close"));
    let reset = [Change::Reset(bars(1, &[1.0, 3.0]))];
    assert_eq!(
        update(&mut plugin, true, &reset),
        changes(Change::Reset(line(&[(2, 2.0)]))),
        "the first update resets the output"
    );
    let append = [Change::Append(bars(3, &[7.0]))];
    assert_eq!(
        update(&mut plugin, false, &append),
        changes(Change::Append(line(&[(3, 5.0)]))),
        "an appended bar appends one average, from the plugin's copy of the input"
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

#[test]
fn the_default_settings_build_the_sma() {
    let schema = SETTINGS.to_schema();
    let period = schema.field("period").expect("period field");
    assert_eq!(period.importance, Importance::Primary, "period is primary");
    let FieldKind::Int { unit, .. } = &period.kind else {
        panic!("period is an integer");
    };
    assert_eq!(unit, "bars", "period unit is bars");
    let defaults = schema.defaults();
    let mut plugin = ComputePlugin::new(sma);
    let Response::Ports { inputs, .. } = init(&mut plugin, &defaults.encode().unwrap()) else {
        panic!("the defaults build an SMA");
    };
    assert_eq!(inputs[0].columns[0].name, "close", "the default column");
}
