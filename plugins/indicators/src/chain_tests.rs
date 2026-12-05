//! The property the first indicators must have (DESIGN §10, T3): streaming changes through an
//! SMA, an EMA of that SMA and an EMA of the bars gives the same outputs, to the bit, as
//! computing them from the whole input.

use crate::test_support::{Probe, bars, describe, script};
use crate::{Ema, Sma};
use achart_core::{Change, Dataset, Graph, NodeId, Recomputed, Rng, Timestamp};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// The three indicators, fed by a script of `batches`.
struct Chain {
    graph: Graph,
    source: NodeId,
    sma: NodeId,
    ema_of_sma: NodeId,
    ema: NodeId,
    /// What the SMA sent the EMA after it, one list per update.
    sma_sent: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl Chain {
    fn new(batches: Vec<Vec<Change>>) -> Self {
        let mut graph = Graph::new();
        let source = graph.add_node(script(batches), describe("source"));
        let sma = graph.add_node(
            Box::new(Recomputed::new(Sma::new("close", 3).unwrap())),
            describe("sma"),
        );
        let ema_of_sma = graph.add_node(
            Box::new(Ema::new("sma", 4).unwrap()),
            describe("ema_of_sma"),
        );
        let ema = graph.add_node(Box::new(Ema::new("close", 5).unwrap()), describe("ema"));
        let probe = Probe::default();
        let sma_sent = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        for (from, to) in [
            (source, sma),
            (sma, ema_of_sma),
            (source, ema),
            (sma, probe),
        ] {
            graph.connect(from.output(0), to.input(0)).unwrap();
        }
        Self {
            graph,
            source,
            sma,
            ema_of_sma,
            ema,
            sma_sent,
        }
    }

    fn step(&mut self) {
        self.graph.wake(self.source);
        self.graph.step(Timestamp(0)).unwrap();
    }

    /// The outputs of the SMA, the EMA of it and the EMA of the bars.
    fn outputs(&self) -> [Option<&Dataset>; 3] {
        [self.sma, self.ema_of_sma, self.ema].map(|node| self.graph.output(node.output(0)))
    }
}

#[test]
fn streaming_gives_the_same_outputs_as_recomputing() {
    let mut appends_after_the_first_step = 0;
    for seed in 0..30 {
        let (batches, inputs) = random_batches(seed, 40);
        let mut streamed = Chain::new(batches);
        for (step, input) in inputs.into_iter().enumerate() {
            streamed.step();
            let mut whole = Chain::new(vec![vec![Change::Reset(input)]]);
            whole.step();
            assert_eq!(
                streamed.outputs(),
                whole.outputs(),
                "seed {seed}, step {step}: streamed and recomputed outputs differ"
            );
        }
        appends_after_the_first_step += streamed
            .sma_sent
            .borrow()
            .iter()
            .skip(1)
            .flatten()
            .filter(|change| matches!(change, Change::Append(_)))
            .count();
    }
    // Otherwise the EMA of the SMA might only ever have been reset, and its incremental path
    // would go untested.
    assert!(
        appends_after_the_first_step > 100,
        "the SMA sent only {appends_after_the_first_step} appends"
    );
}

/// `steps` batches of one to three random changes to a series of bars, starting with a reset,
/// and the series after each batch.
fn random_batches(seed: u64, steps: usize) -> (Vec<Vec<Change>>, Vec<Dataset>) {
    let mut rng = Rng::new(seed);
    let mut input = bars(&[]);
    let mut batches = Vec::new();
    let mut inputs = Vec::new();
    for step in 0..steps {
        let mut batch = Vec::new();
        for _ in 0..=below(&mut rng, 3) {
            let change = if step == 0 && batch.is_empty() {
                random_reset(&mut rng)
            } else {
                random_change(&mut rng, &input)
            };
            change.apply(&mut input).unwrap();
            batch.push(change);
        }
        batches.push(batch);
        inputs.push(input.clone());
    }
    (batches, inputs)
}

/// A random change that fits `input`: mostly appends and updates of the last bar, as a live
/// feed sends, with some revises and the odd reset.
fn random_change(rng: &mut Rng, input: &Dataset) -> Change {
    let times = time_values(input);
    let len = times.len();
    let next_time = times.last().map_or(1, |last| last + 1);
    match below(rng, 10) {
        0 => random_reset(rng),
        1..=4 => {
            let count = 1 + below(rng, 3);
            Change::Append(random_bars(rng, next_time, count))
        }
        5..=7 if len > 0 => {
            let last = times.last().copied().unwrap_or_default();
            Change::UpdateLast(random_bars(rng, last, 1))
        }
        _ => {
            let start = below(rng, len + 1);
            let end = start + below(rng, len - start + 1);
            let before = start.checked_sub(1).and_then(|row| times.get(row));
            let low = before.copied().unwrap_or(0);
            let high = times.get(end).copied().unwrap_or(low + 20);
            let count = below(rng, 4);
            Change::Revise {
                rows: start..end,
                with: random_bars_between(rng, low, high, count),
            }
        }
    }
}

/// A reset to up to seven bars from time 1.
fn random_reset(rng: &mut Rng) -> Change {
    let count = below(rng, 8);
    Change::Reset(random_bars(rng, 1, count))
}

/// `count` bars one time unit apart from `first`, with random closes.
fn random_bars(rng: &mut Rng, first: i64, count: usize) -> Dataset {
    let pairs: Vec<(i64, f64)> = (first..)
        .take(count)
        .map(|time| (time, random_close(rng)))
        .collect();
    bars(&pairs)
}

/// `count` bars at sorted random times from `low` to `high`, with random closes.
fn random_bars_between(rng: &mut Rng, low: i64, high: i64, count: usize) -> Dataset {
    let span = u64::try_from(high - low + 1).unwrap();
    let mut times: Vec<i64> = (0..count)
        .map(|_| low + i64::try_from(rng.next_u64() % span).unwrap())
        .collect();
    times.sort_unstable();
    let pairs: Vec<(i64, f64)> = times
        .into_iter()
        .map(|time| (time, random_close(rng)))
        .collect();
    bars(&pairs)
}

fn random_close(rng: &mut Rng) -> f64 {
    100.0 + 10.0 * rng.next_f64()
}

/// A random number from 0 to `n - 1`.
fn below(rng: &mut Rng, n: usize) -> usize {
    usize::try_from(rng.next_u64() % u64::try_from(n).unwrap()).unwrap()
}

fn time_values(input: &Dataset) -> Vec<i64> {
    match input.key().map(|key| &key.values) {
        Some(achart_core::ColumnValues::Timestamp(times)) => times.iter().map(|t| t.0).collect(),
        other => panic!("expected a time key, got {other:?}"),
    }
}
