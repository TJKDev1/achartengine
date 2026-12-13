//! The property the first indicators must have (DESIGN §10, T3): streaming changes through an
//! SMA, an EMA of that SMA and an EMA of the bars gives the same outputs, to the bit, as
//! computing them from the whole input.

use crate::test_support::{Probe, describe, random_batches, script};
use crate::{Ema, Sma};
use achart_core::{Change, Dataset, Graph, NodeId, Rng, Timestamp};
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
        let sma = graph.add_node(Box::new(Sma::new("close", 3).unwrap()), describe("sma"));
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
        let (batches, inputs) = random_batches(seed, 40, close_without_gaps);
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

/// A close from 100 to 110.
#[expect(
    clippy::unnecessary_wraps,
    reason = "`random_batches` takes closes that may be missing"
)]
fn close_without_gaps(rng: &mut Rng) -> Option<f64> {
    Some(100.0 + 10.0 * rng.next_f64())
}
