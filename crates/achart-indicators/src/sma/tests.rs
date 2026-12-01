use super::Sma;
use crate::test_support::{
    bars, closes, closes_with_gaps, describe, line, line_with_gaps, meta_of, script, values,
    with_meta,
};
use achart_core::{
    Change, Column, ColumnMeta, ColumnValues, ConnectError, Dataset, Graph, Licence, LicenceRule,
    Precision, Recomputed, Timestamp, Unit,
};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// What an SMA of `close` over `period` makes of `input`.
fn sma_of(input: Dataset, period: u32) -> Dataset {
    let mut graph = Graph::new();
    let source = graph.add_node(script([vec![Change::Reset(input)]]), describe("source"));
    let sma = graph.add_node(
        Box::new(Recomputed::new(Sma::new("close", period).unwrap())),
        describe("sma"),
    );
    graph.connect(source.output(0), sma.input(0)).unwrap();
    graph.step(Timestamp(0)).unwrap();
    graph.output(sma.output(0)).unwrap().clone()
}

#[test]
fn the_period_must_be_positive() {
    assert!(Sma::new("close", 0).is_none(), "period 0");
    assert!(Sma::new("close", 1).is_some(), "period 1");
}

#[test]
fn each_value_is_the_mean_of_a_full_window() {
    let sma = sma_of(closes(&[1.0, 2.0, 3.0, 4.0, 6.0]), 3);
    assert_eq!(
        sma,
        line("sma", &[(3, 2.0), (4, 3.0), (5, 13.0 / 3.0)]),
        "windows ending at times 3, 4 and 5"
    );
}

#[test]
fn a_period_of_one_copies_the_column() {
    let sma = sma_of(closes(&[1.0, 2.0, 3.0]), 1);
    assert_eq!(
        sma,
        line("sma", &[(1, 1.0), (2, 2.0), (3, 3.0)]),
        "the closes"
    );
}

#[test]
fn there_are_no_values_until_the_first_window_is_full() {
    let cases: [(&[f64], Vec<f64>); 3] = [
        (&[], vec![]),
        (&[1.0, 2.0], vec![]),
        (&[1.0, 2.0, 3.0], vec![2.0]),
    ];
    for (input, expected) in cases {
        let sma = sma_of(closes(input), 3);
        assert_eq!(values(&sma, "sma"), expected, "{} closes", input.len());
    }
}

#[test]
fn it_averages_the_column_it_was_made_with() {
    let mut columns = bars(&[(1, 1.0), (2, 2.0)]).columns().to_vec();
    columns.push(Column::new("high", ColumnValues::F64(vec![10.0, 20.0])));
    let input = Dataset::new(columns, Some("time")).unwrap();
    let mut graph = Graph::new();
    let source = graph.add_node(script([vec![Change::Reset(input)]]), describe("source"));
    let sma = graph.add_node(
        Box::new(Recomputed::new(Sma::new("high", 2).unwrap())),
        describe("sma"),
    );
    graph.connect(source.output(0), sma.input(0)).unwrap();
    graph.step(Timestamp(0)).unwrap();
    assert_eq!(
        graph.output(sma.output(0)),
        Some(&line("sma", &[(2, 15.0)])),
        "the mean of the highs"
    );
}

#[test]
fn it_needs_the_column_it_averages() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(closes(&[1.0]))]]),
        describe("source"),
    );
    let sma = graph.add_node(
        Box::new(Recomputed::new(Sma::new("high", 2).unwrap())),
        describe("sma"),
    );
    assert!(
        matches!(
            graph.connect(source.output(0), sma.input(0)),
            Err(ConnectError::Mismatch { .. })
        ),
        "bars without highs"
    );
}

#[test]
fn a_window_with_a_missing_row_has_no_average() {
    let sma = sma_of(
        closes_with_gaps(&[Some(1.0), Some(2.0), None, Some(4.0), Some(5.0), Some(6.0)]),
        2,
    );
    assert_eq!(
        sma,
        line_with_gaps(
            "sma",
            &[
                (2, Some(1.5)),
                (3, None),
                (4, None),
                (5, Some(4.5)),
                (6, Some(5.5)),
            ]
        ),
        "the windows ending at times 3 and 4 hold the missing close at time 3"
    );
}

#[test]
fn an_input_without_missing_rows_gives_an_output_without_a_bitmap() {
    let sma = sma_of(closes(&[1.0, 2.0]), 1);
    assert_eq!(
        sma.column("sma").map(|column| &column.validity),
        Some(&None),
        "every row has a value"
    );
}

#[test]
fn the_average_keeps_the_close_metadata_but_its_step() {
    let close = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence: Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
    };
    let input = with_meta(&closes(&[1.0, 2.0, 3.0]), &[("close", close.clone())]);
    let sma = sma_of(input, 2);
    assert_eq!(meta_of(&sma, "sma"), close.derived(), "the average");
    assert_eq!(meta_of(&sma, "time"), ColumnMeta::default(), "the time");
}
