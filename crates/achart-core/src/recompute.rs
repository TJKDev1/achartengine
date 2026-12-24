//! The `Recompute` adapter (DESIGN §6.3): an indicator written as one function from its whole
//! inputs to its whole outputs, which the adapter turns into a [`Node`] that speaks the update
//! protocol.

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::change::{Change, SentEnd, changes_from_row};
use crate::dataset::Dataset;
use crate::graph::{Context, Input, Node, NodeError};
use crate::schema::Schema;

/// A computation that works out its outputs from scratch every time, such as a simple moving
/// average written the obvious way.
///
/// Wrap it in a [`Recomputed`] to add it to a graph. It never sees the changes on its inputs,
/// only the inputs with the changes applied, so it can't get them wrong.
pub trait Recompute: fmt::Debug {
    /// What each input port needs, in port order, as in [`Node::inputs`].
    fn inputs(&self) -> Vec<Schema>;

    /// What each output port produces, in port order, as in [`Node::outputs`].
    fn outputs(&self) -> Vec<Schema>;

    /// Whether input port `port` is optional, as in [`Node::input_is_optional`]. The default is
    /// `false`.
    fn input_is_optional(&self, _port: usize) -> bool {
        false
    }

    /// What each output port produces given the schemas feeding the inputs, as in
    /// [`Node::outputs_for`]. The default is [`outputs`](Self::outputs).
    fn outputs_for(&self, _inputs: &[Schema]) -> Vec<Schema> {
        self.outputs()
    }

    /// The whole of every output, one dataset per output port, from the whole of every input.
    ///
    /// `inputs` has one dataset per input port, each satisfying that port's schema.
    ///
    /// # Errors
    ///
    /// Whatever the computation finds wrong with its inputs or settings.
    fn recompute(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError>;
}

/// The [`Node`] for a [`Recompute`].
///
/// Each update recomputes every output and sends only the rows that differ from the last
/// outputs it sent: an append, an update of the last row or a revise from the first row that
/// changed. Sending a reset each time would be simpler, but then every node downstream would
/// start over on every new bar, so an incremental indicator fed by a recomputed one would
/// never update incrementally (DESIGN §10, T3).
///
/// To compare, it keeps a copy of each output it sent, and every update costs time in
/// proportion to the size of its inputs and outputs.
#[derive(Clone, Debug)]
pub struct Recomputed<R> {
    computation: R,
    /// The outputs last sent, one per port. Empty until the first update.
    sent: Vec<Dataset>,
}

impl<R: Recompute> Recomputed<R> {
    /// A node that runs `computation`.
    #[must_use]
    pub fn new(computation: R) -> Self {
        Self {
            computation,
            sent: Vec::new(),
        }
    }
}

impl<R: Recompute> Node for Recomputed<R> {
    fn inputs(&self) -> Vec<Schema> {
        self.computation.inputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.computation.outputs()
    }

    fn input_is_optional(&self, port: usize) -> bool {
        self.computation.input_is_optional(port)
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        self.computation.outputs_for(inputs)
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let datasets: Vec<&Dataset> = inputs.iter().map(|input| input.dataset).collect();
        let outputs = self.computation.recompute(context, &datasets)?;
        let changes = outputs
            .iter()
            .enumerate()
            .map(|(port, new)| {
                let old = self.sent.get(port).filter(|_| !context.starting_over());
                changes_between(old, new)
            })
            .collect();
        self.sent = outputs;
        Ok(changes)
    }
}

/// The changes that turn `old` into `new`: a reset if there is no `old`, or its columns
/// differ, and otherwise the changes [`changes_from_row`] picks to resend every row from the
/// first that differs.
fn changes_between(old: Option<&Dataset>, new: &Dataset) -> Vec<Change> {
    let Some(old) = old.filter(|old| old.has_same_columns(new)) else {
        return vec![Change::Reset(new.clone())];
    };
    let (old_len, new_len) = (old.row_count(), new.row_count());
    let shared = old.common_prefix(new);
    if shared == old_len && shared == new_len {
        return Vec::new();
    }
    // `shared` is at most `new_len`, so this never resets, but a reset is safer than a panic if
    // that ever breaks.
    let Some(tail) = new.copy_rows(shared..new_len) else {
        return vec![Change::Reset(new.clone())];
    };
    changes_from_row(shared, old_len, tail, SentEnd::of(old))
}

#[cfg(test)]
mod tests;
