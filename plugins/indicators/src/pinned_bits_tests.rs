//! Pins the bits of both nodes' outputs, so a change to their maths can't alter them unnoticed
//! (ADR 0094).

use crate::test_support::{below, describe, random_batches, script};
use crate::{Ema, Sma};
use achart_core::{ColumnValues, Dataset, Graph, Node, Rng, Timestamp};
use alloc::boxed::Box;
use alloc::vec::Vec;

/// A close from 100 to 110 with an uneven binary fraction, missing one time in eight.
fn close_with_gaps(rng: &mut Rng) -> Option<f64> {
    (below(rng, 8) > 0).then(|| 100.0 + 10.0 * rng.next_f64())
}

/// Where an FNV-1a hash starts.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// `hash` carried on over `word`'s bytes with FNV-1a.
fn hash_word(hash: u64, word: u64) -> u64 {
    word.to_le_bytes().iter().fold(hash, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// `hash` carried on over the times, the values' bits and the missing rows of `output`.
fn hash_output(mut hash: u64, output: &Dataset) -> u64 {
    for column in output.columns() {
        let words: Vec<u64> = match &column.values {
            ColumnValues::F64(values) => values.iter().map(|value| value.to_bits()).collect(),
            ColumnValues::Timestamp(times) => {
                times.iter().map(|time| time.0.cast_unsigned()).collect()
            }
            ColumnValues::I64(_) | ColumnValues::Str(_) | ColumnValues::Bool(_) => {
                panic!("indicators write times and f64s, got {:?}", column.values)
            }
        };
        for (row, word) in words.into_iter().enumerate() {
            hash = hash_word(hash, word);
            hash = hash_word(hash, u64::from(column.is_valid(row)));
        }
    }
    hash
}

/// Hashes the output of the node from `new` after every step of 20 random streams of appends,
/// forming bars, revises and resets.
fn hash_of_streams(new: impl Fn() -> Box<dyn Node>) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    for seed in 0..20 {
        let (batches, _) = random_batches(seed, 40, close_with_gaps);
        let steps = batches.len();
        let mut graph = Graph::new();
        let source = graph.add_node(script(batches), describe("source"));
        let node = graph.add_node(new(), describe("indicator"));
        graph.connect(source.output(0), node.input(0)).unwrap();
        for _ in 0..steps {
            graph.wake(source);
            graph.step(Timestamp(0)).unwrap();
            hash = hash_output(hash, graph.output(node.output(0)).unwrap());
        }
    }
    hash
}

#[test]
fn the_nodes_keep_their_output_bits() {
    let cases: [(u32, u64, u64); 4] = [
        (1, 0x0f99_111f_fbfc_4ad7, 0x0f99_111f_fbfc_4ad7),
        (2, 0x5a81_8e43_0964_af93, 0x9ad1_a297_48b5_230a),
        (5, 0x2e5c_c3ca_6f2a_ecab, 0x7c3a_d630_7e6a_d6a2),
        (14, 0xb543_99d1_c7f7_9644, 0x31c7_a0c1_56ac_d5ce),
    ];
    for (period, sma, ema) in cases {
        assert_eq!(
            hash_of_streams(|| Box::new(Sma::new("close", period).unwrap())),
            sma,
            "SMA over {period}"
        );
        assert_eq!(
            hash_of_streams(|| Box::new(Ema::new("close", period).unwrap())),
            ema,
            "EMA over {period}"
        );
    }
}
