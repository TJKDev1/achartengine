//! What a node used in its latest update, and what a panel's messages used, for a profiler or a
//! graph inspector (ADR 0034, ADR 0063).

use achart_core::{Change, Context, Input, Node, NodeError, Schema, Timestamp};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;

use crate::link::PanelMessage;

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
/// [`NodeLink`](crate::NodeLink), and [`Metered`] records for any other node. A panel's
/// [`PluginPanel`](crate::PluginPanel) records its messages between steps into its node's meter
/// too, apart from the updates: [`take_panel`](Self::take_panel) gives them.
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
    /// How many updates the meter recorded, taken or not.
    updates: u64,
    /// What the panel's messages used since the app last took it.
    panel: Option<PanelUsage>,
}

/// What a panel's messages of one kind used since the app last took the [`PanelUsage`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MessageUsage {
    /// How many messages of the kind the panel answered, or failed in.
    pub count: u64,
    /// The fuel they spent together, or `None` if the backend couldn't say for one of them.
    pub fuel: Option<u64>,
    /// How many ticks of the meter's [`Clock`] they took together, or `None` without a clock.
    pub ticks: Option<u64>,
    /// The ticks of the slowest of them, which an app compares with a budget such as ADR
    /// 0070's 1 ms for a View, or `None` without a clock.
    pub slowest: Option<u64>,
}

impl MessageUsage {
    /// Adds one message that spent `fuel` and took `ticks`.
    fn add(&mut self, fuel: Option<u64>, ticks: Option<u64>) {
        let first = self.count == 0;
        let sum = |total: Option<u64>, one: Option<u64>| {
            if first {
                one
            } else {
                total.zip(one).map(|(total, one)| total.saturating_add(one))
            }
        };
        self.fuel = sum(self.fuel, fuel);
        self.ticks = sum(self.ticks, ticks);
        self.slowest = if first {
            ticks
        } else {
            self.slowest
                .zip(ticks)
                .map(|(slowest, one)| slowest.max(one))
        };
        self.count = self.count.saturating_add(1);
    }
}

/// What a panel's messages used since the app last took it from its node's [`Meter`], each kind
/// apart: a View runs each time the panel is drawn again, and an Input with each event, while
/// the node updates once a step (#455).
///
/// It holds totals, so it takes the same memory however long the app leaves it untaken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelUsage {
    /// The Theme messages.
    pub themes: MessageUsage,
    /// The View messages.
    pub views: MessageUsage,
    /// The Input messages.
    pub inputs: MessageUsage,
    /// The App data messages.
    pub app_data: MessageUsage,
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

    /// The latest update's usage, if no one took it since, without clearing it. A second reader,
    /// such as the developer channel's usage history (ADR 0074), reads it after each step and
    /// leaves it for the app's [`take`](Self::take).
    #[must_use]
    pub fn latest(&self) -> Option<Usage> {
        self.state.borrow().latest
    }

    /// Whether `other` is this meter or a clone of it. A node built again, in a restart, a
    /// replace or a reload, has a new meter, whose count of [`updates`](Self::updates) starts
    /// again from 0.
    #[must_use]
    pub fn shares_with(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.state, &other.state)
    }

    /// How many updates the node ran since its meter was made, failed ones included. A panel's
    /// host compares it with the count it last saw to tell whether a step updated the node, so
    /// its last draw list may be stale (ADR 0063). Taking the usage doesn't change it.
    #[must_use]
    pub fn updates(&self) -> u64 {
        self.state.borrow().updates
    }

    /// Returns what the panel's messages used since the last call and clears it, or `None` if
    /// the panel answered no message since.
    #[must_use]
    pub fn take_panel(&self) -> Option<PanelUsage> {
        self.state.borrow_mut().panel.take()
    }

    /// Records a panel's `message` that started when the clock read `started_at_tick` and spent
    /// `fuel`.
    pub(crate) fn record_panel(
        &self,
        message: PanelMessage,
        started_at_tick: Option<u64>,
        fuel: Option<u64>,
    ) {
        let ticks = started_at_tick
            .zip(self.read_clock())
            .map(|(started, ended)| ended.saturating_sub(started));
        let mut state = self.state.borrow_mut();
        let panel = state.panel.get_or_insert_with(PanelUsage::default);
        let kind = match message {
            PanelMessage::Theme => &mut panel.themes,
            PanelMessage::View => &mut panel.views,
            PanelMessage::Input => &mut panel.inputs,
            PanelMessage::AppData => &mut panel.app_data,
        };
        kind.add(fuel, ticks);
    }

    /// Records an update at `now` that started when the clock read `started_at_tick` and spent
    /// `fuel`.
    pub(crate) fn record(&self, now: Timestamp, started_at_tick: Option<u64>, fuel: Option<u64>) {
        let ticks = started_at_tick
            .zip(self.read_clock())
            .map(|(started, ended)| ended.saturating_sub(started));
        let mut state = self.state.borrow_mut();
        state.latest = Some(Usage { now, fuel, ticks });
        state.updates = state.updates.saturating_add(1);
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
            .field("updates", &state.updates)
            .field("panel", &state.panel)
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

#[deny(
    clippy::missing_trait_methods,
    reason = "a method left to its default hides the wrapped node's own"
)]
impl Node for Metered {
    fn inputs(&self) -> Vec<Schema> {
        self.node.inputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.node.outputs()
    }

    fn input_is_optional(&self, port: usize) -> bool {
        self.node.input_is_optional(port)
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

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        self.node.outputs_for(inputs)
    }
}

#[cfg(test)]
mod tests;
