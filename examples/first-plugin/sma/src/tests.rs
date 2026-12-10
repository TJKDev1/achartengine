use achart_sdk::Settings;
use achart_sdk::core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Node, Recompute, Rng,
    Timestamp, Validity,
};

use crate::{MovingAverage, moving_average};

/// Bars at times 1, 2, … with `closes`, where `None` is a missing close.
fn bars(closes: &[Option<f64>]) -> Dataset {
    let times = (1..).take(closes.len()).map(Timestamp).collect();
    let values = closes.iter().map(|close| close.unwrap_or(0.0)).collect();
    let validity = Validity::from_bools(closes.iter().map(Option::is_some));
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::with_validity("close", ColumnValues::F64(values), validity),
        ],
        Some("time"),
    )
    .unwrap()
}

/// The averages `average` computes from `closes`, with the time of each.
fn averages(average: &mut MovingAverage, closes: &[Option<f64>]) -> Vec<(i64, Option<f64>)> {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, true);
    let outputs = average.recompute(&mut context, &[&bars(closes)]).unwrap();
    let [output] = &outputs[..] else {
        panic!("one output, got {outputs:?}");
    };
    let ColumnValues::Timestamp(times) = &output.column("time").unwrap().values else {
        panic!("`time` holds timestamps");
    };
    let sma = output.column("sma").unwrap();
    let ColumnValues::F64(values) = &sma.values else {
        panic!("`sma` holds f64s");
    };
    let rows = times.iter().zip(values).enumerate();
    rows.map(|(row, (time, &value))| (time.0, sma.is_valid(row).then_some(value)))
        .collect()
}

#[test]
fn each_window_of_period_closes_has_its_mean() {
    let mut average = MovingAverage {
        column: "close".to_owned(),
        period: 3,
    };
    let closes = [Some(10.0), Some(11.0), Some(12.0), Some(16.0)];
    assert_eq!(
        averages(&mut average, &closes),
        [(3, Some(11.0)), (4, Some(13.0))],
        "a mean at the time of each window's last row"
    );
    assert_eq!(
        averages(&mut average, &closes[..2]),
        [],
        "no average before the first whole window"
    );
}

#[test]
fn a_window_with_a_missing_close_has_a_missing_average() {
    let mut average = MovingAverage {
        column: "close".to_owned(),
        period: 2,
    };
    let closes = [Some(10.0), None, Some(12.0), Some(14.0)];
    assert_eq!(
        averages(&mut average, &closes),
        [(2, None), (3, None), (4, Some(13.0))],
        "the missing close leaves out both windows it is in"
    );
}

#[test]
fn the_settings_name_the_column_and_the_period() {
    let settings = Settings::new().with("column", "open").with("period", 5_i64);
    let node = moving_average(&settings).unwrap();
    let input = &node.inputs()[0];
    assert_eq!(
        input.columns,
        [ColumnSpec::new("open", ColumnType::F64)],
        "the input reads the column the settings name"
    );
    assert_eq!(
        input.key,
        Some(ColumnType::Timestamp),
        "the input needs a time key"
    );
    let output = &node.outputs()[0];
    assert_eq!(
        output.columns,
        [
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("sma", ColumnType::F64),
        ],
        "the output has the time and the average"
    );
}

#[test]
fn a_period_outside_1_to_500_is_refused() {
    for period in [0, -1, 501, 70_000] {
        let settings = Settings::new()
            .with("column", "close")
            .with("period", period);
        assert_eq!(
            moving_average(&settings).unwrap_err(),
            "the period must be from 1 to 500",
            "a period of {period} is refused"
        );
    }
}

#[test]
fn periods_of_1_and_500_are_accepted() {
    for period in [1, 500_i64] {
        let settings = Settings::new()
            .with("column", "close")
            .with("period", period);
        assert!(
            moving_average(&settings).is_ok(),
            "a period of {period} is accepted"
        );
    }
}
