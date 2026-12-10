//! What a node used in its latest update, for a profiler or a graph inspector (ADR 0034).

use achart_core::{Change, Context, Input, Node, NodeError, Schema, Timestamp};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;

/// A wall clock the app gives a [`Meter`], in ticks of the app's choosing, such as nanoseconds
/// since the app started. It must not go back.
pub type Clock = Rc<dyn Fn() -> u64>;

/// What a node used in one update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    /// The time of the step the update was part of, from [`Context::now`].
    pub now: Timestamp,
    /// The fuel the plugin spent, or `None` for a native node or a backend that can't meter
    /// fuel. It is the same on every run of the same update (DESIGN §7).
    pub fuel: Option<u64>,
    /// How many ticks of the meter's [`Clock`] the update took, or `None` if the meter has no
    /// clock. It differs from run to run.
    pub ticks: Option<u64>,
}

/// Holds a node's [`Usage`] in its latest update. The app keeps a clone and
/// [`take`](Self::take)s the usage after each step: a step in which the node didn't update
/// leaves nothing to take.
///
/// Each node has its own meter, so a node that the factory builds again, in a
/// [`reload`](crate::reload), an undo, a replay or a settings change, has a new one without a
/// clock. The app gets the new node's meter and gives it the clock again.
///
/// A [`PluginNode`](crate::PluginNode) records into the meter of its
/// [`NodeLink`](crate::NodeLink), and [`Metered`] records for any other node.
///
/// The wall time it measures stays here, as a diagnostic: no node, journal or output sees it,
/// so a replay gives the same results with or without a clock. A meter holds one usage, so it
/// takes the same memory however long the app leaves it untaken.
#[derive(Clone, Default)]
pub struct Meter {
    state: Rc<RefCell<MeterState>>,
}

#[derive(Default)]
struct MeterState {
    clock: Option<Clock>,
    latest: Option<Usage>,
}

impl Meter {
    /// A meter without a clock, which records fuel alone.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Measures each update's time with `clock` from now on. Clones share it.
    pub fn set_clock(&self, clock: Clock) {
        self.state.borrow_mut().clock = Some(clock);
    }

    /// Returns the latest update's usage and clears it, so a second call returns `None` until
    /// the node updates again.
    #[must_use]
    pub fn take(&self) -> Option<Usage> {
        self.state.borrow_mut().latest.take()
    }

    /// Records an update at `now` that started when the clock read `started_at_tick` and spent
    /// `fuel`.
    pub(crate) fn record(&self, now: Timestamp, started_at_tick: Option<u64>, fuel: Option<u64>) {
        let ticks = started_at_tick
            .zip(self.read_clock())
            .map(|(started, ended)| ended.saturating_sub(started));
        self.state.borrow_mut().latest = Some(Usage { now, fuel, ticks });
    }

    /// The clock's ticks now, or `None` without a clock. An update reads it as it starts and
    /// passes it to [`record`](Self::record).
    pub(crate) fn read_clock(&self) -> Option<u64> {
        // Cloned out, so a clock that looks at the meter finds it unborrowed.
        let clock = self.state.borrow().clock.clone()?;
        Some(clock())
    }
}

impl fmt::Debug for Meter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.borrow();
        f.debug_struct("Meter")
            .field("clock", &state.clock.is_some())
            .field("latest", &state.latest)
            .finish()
    }
}

/// Wraps a native node and records the time of each of its updates in a [`Meter`]. A
/// [`PluginNode`](crate::PluginNode) records into its link's meter itself, so wrap only other
/// nodes. A host's factory does this for the native nodes it builds.
///
/// It passes everything else through to the node it wraps, so the graph sees that node.
#[derive(Debug)]
pub struct Metered {
    node: Box<dyn Node>,
    meter: Meter,
}

impl Metered {
    /// Wraps `node`, recording its updates in `meter`.
    #[must_use]
    pub fn new(node: Box<dyn Node>, meter: Meter) -> Self {
        Self { node, meter }
    }
}

impl Node for Metered {
    fn inputs(&self) -> Vec<Schema> {
        self.node.inputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.node.outputs()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let started_at_tick = self.meter.read_clock();
        let changes = self.node.update(context, inputs);
        self.meter.record(context.now(), started_at_tick, None);
        changes
    }

    fn journaled(&self) -> bool {
        self.node.journaled()
    }

    fn live_window(&self) -> u64 {
        self.node.live_window()
    }
}

#[cfg(test)]
mod tests;
