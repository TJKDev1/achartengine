//! Switches a broker's strategy off and on for the user, who then trades by hand beside it
//! (ADR 0105).
//!
//! Only the app calls these, through [`Host`]. No plugin, command, palette plan or message of the
//! developer channel leads here, and a test looks for calls from elsewhere in this crate.

use std::fmt;

use achart_abi::tags::{LIVE_ORDERS, ORDERS};
use achart_core::NodeId;
use achart_host::{ArmState, NodeLink, StrategySwitch};

use super::Host;

/// What [`Host::switch_strategy_off`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SwitchedOff {
    /// The strategy was on, and is off from the next step on.
    Now,
    /// It was off already. That includes a live broker that isn't armed.
    Already,
    /// The broker isn't running, as while its plugin isn't loaded, so the host can't tell whether
    /// it takes a strategy's orders. If it does, the strategy is off when it runs again.
    NotRunning,
}

/// Why a broker's strategy can't be switched off or on, or the host can't tell which it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StrategySwitchError {
    /// The graph has no such node.
    NoSuchBroker,
    /// The node takes no strategy's orders, or it is a node of the app's own and no plugin.
    NoSwitch,
    /// The broker trades for real, so its strategy is on while the user has armed the broker.
    Live,
    /// The broker isn't running, and the host doesn't know how the user left its strategy.
    NotRunning,
}

impl fmt::Display for StrategySwitchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoSuchBroker => "there is no such broker",
            Self::NoSwitch => "the node has no strategy to switch off",
            Self::Live => "the broker trades for real, so it has to be armed",
            Self::NotRunning => "the broker isn't running",
        })
    }
}

impl std::error::Error for StrategySwitchError {}

impl Host {
    /// Switches off the strategy that feeds `broker`, so that only the user trades there. A live
    /// broker is disarmed.
    ///
    /// From the next step on nothing the strategy sends reaches the broker, and what it sends
    /// meanwhile never will. What rests at the broker stays there, and so does the position. If the
    /// strategy starts over while it is off, the broker hears of that and ends the strategy's
    /// opening orders, and its stops and targets stay (ADR 0105).
    ///
    /// The switch holds while the graph is open, also when the broker is built again, as with other
    /// settings or another version of its plugin, or removed and brought back by an undo. The host
    /// doesn't save it. An app that remembers it sets it again after it opens the workspace and
    /// before the first step, or the broker gets the strategy's history. A node that
    /// the opened undo history names, and that wasn't a paper broker then, starts off if an undo, a
    /// redo or a new setting makes it one. So does a removed broker that an undo brings back.
    ///
    /// ```no_run
    /// # use achart_core::{NodeId, Timestamp};
    /// # use achart_desktop::Host;
    /// /// What the app saves with the workspace: the brokers whose strategy is off.
    /// fn switched_off(host: &Host) -> Vec<NodeId> {
    ///     let running = host.graph().descriptions().map(|(node, _)| node);
    ///     let not_running = host.unbuilt_nodes().iter().map(|entry| entry.node.id);
    ///     running
    ///         .chain(not_running)
    ///         .filter(|&node| host.strategy_is_on(node) == Ok(false))
    ///         .collect()
    /// }
    ///
    /// /// Runs after the app opened a workspace that was saved with `off`.
    /// fn opened(host: &mut Host, off: &[NodeId], now: Timestamp) {
    ///     for &broker in off {
    ///         // Its strategy trades, so the app tells the user. The others still have to be
    ///         // switched off.
    ///         if let Err(error) = host.switch_strategy_off(broker) {
    ///             eprintln!("{broker}: {error}");
    ///         }
    ///     }
    ///     let _report = host.step(now);
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`NoSuchBroker`](StrategySwitchError::NoSuchBroker) or
    /// [`NoSwitch`](StrategySwitchError::NoSwitch). Nothing changes then, and the strategy of a
    /// node without a switch goes on trading.
    pub fn switch_strategy_off(
        &mut self,
        broker: NodeId,
    ) -> Result<SwitchedOff, StrategySwitchError> {
        let done = match self.running_broker(broker)? {
            Some(link) => {
                let was_on = is_on(&link)?;
                link.disarm();
                // A live broker has no switch, and is disarmed instead. Any other has one.
                let _has_switch = link.switch_strategy_off();
                if was_on {
                    SwitchedOff::Now
                } else {
                    SwitchedOff::Already
                }
            }
            None => SwitchedOff::NotRunning,
        };
        // Also for a live broker, which could be built again as a paper one.
        self.links.set_switch(broker, StrategySwitch::Off);
        Ok(done)
    }

    /// Switches off every strategy that feeds a broker, as
    /// [`switch_strategy_off`](Self::switch_strategy_off) does, for the app's Cancel all. It holds
    /// for every node that was ever in this graph: one that becomes a paper broker later, by an
    /// undo or another setting, starts off. A node added after it starts on.
    ///
    /// Returns the answer for each node of the graph that takes a strategy's orders, in order of
    /// id. One that says [`NoSwitch`](StrategySwitchError::NoSwitch) is a node of the app's own and
    /// goes on trading. Of a node that isn't running, the host can't tell whether it is a broker,
    /// so each of those is in the list as [`NotRunning`](SwitchedOff::NotRunning).
    #[must_use = "a strategy that has no switch goes on trading"]
    pub fn switch_all_strategies_off(
        &mut self,
    ) -> Vec<(NodeId, Result<SwitchedOff, StrategySwitchError>)> {
        let running = self.graph.descriptions().map(|(node, _)| node);
        let mut brokers: Vec<NodeId> = running
            .filter(|&node| self.takes_strategy_orders(node))
            .chain(self.unbuilt_nodes().iter().map(|entry| entry.node.id))
            .collect();
        brokers.sort_unstable();
        let answers = brokers
            .into_iter()
            .map(|broker| (broker, self.switch_strategy_off(broker)))
            .collect();
        self.links.set_all_off(self.graph.next_node_id());
        answers
    }

    /// Switches the strategy that feeds the paper broker `broker` on again, so that its new orders
    /// reach the broker from the next step on. What it sent while it was off never does. A strategy
    /// that is on stays as it is.
    ///
    /// Every plugin on the way from the strategy to the broker that takes orders has a switch of
    /// its own, such as one that checks the orders and passes them on. After
    /// [`switch_all_strategies_off`](Self::switch_all_strategies_off) each of them is off, and no
    /// order arrives until each is on again. So the app's control switches all of them.
    ///
    /// The host doesn't ask the user. An app that locks trading checks its lock before it calls
    /// this.
    ///
    /// The host doesn't save that the strategy was off. After a restart it counts as never switched
    /// off, and its whole history reaches the broker as a reset, which a broker that keeps an
    /// account doesn't trade.
    ///
    /// During a bar replay the strategy's orders can arrive as history, since the replay sends the
    /// bars it reaches that way (ADR 0044). A broker whose strategy was off before gets none of
    /// those until the workspace is opened again.
    ///
    /// # Errors
    ///
    /// - [`NoSuchBroker`](StrategySwitchError::NoSuchBroker) or
    ///   [`NoSwitch`](StrategySwitchError::NoSwitch).
    /// - [`Live`](StrategySwitchError::Live) for a broker that trades for real: the user has to arm
    ///   it.
    /// - [`NotRunning`](StrategySwitchError::NotRunning) if the broker isn't running, and hasn't
    ///   run or been switched off since the graph was opened. If it has, its strategy is on when it
    ///   runs again, unless it trades for real then.
    pub fn switch_strategy_on(&mut self, broker: NodeId) -> Result<(), StrategySwitchError> {
        if let Some(link) = self.running_broker(broker)? {
            if link.arm_state().is_some() {
                return Err(StrategySwitchError::Live);
            }
            if !link.switch_strategy_on() {
                return Err(StrategySwitchError::NoSwitch);
            }
        }
        if self.remembered(broker)? == StrategySwitch::Off {
            self.links.set_switch(broker, StrategySwitch::OnAgain);
        }
        Ok(())
    }

    /// Whether the strategy that feeds `broker` is on: its new orders reach the broker. On a live
    /// broker that is while the user has armed it. Also `true` for a paper broker that no strategy
    /// is connected to, since the orders of one that is connected next will reach it.
    ///
    /// It says nothing about the plugins between the strategy and the broker. If one of those takes
    /// orders and is off, none arrives either, so an app asks for each of them.
    ///
    /// For a broker that isn't running, it is how the user left it. If it trades for real when it
    /// runs again, the user has to arm it all the same.
    ///
    /// # Errors
    ///
    /// - [`NoSuchBroker`](StrategySwitchError::NoSuchBroker) or
    ///   [`NoSwitch`](StrategySwitchError::NoSwitch).
    /// - [`NotRunning`](StrategySwitchError::NotRunning) if the broker isn't running, and hasn't
    ///   run or been switched off since the graph was opened, so the host can't tell.
    pub fn strategy_is_on(&self, broker: NodeId) -> Result<bool, StrategySwitchError> {
        match self.running_broker(broker)? {
            Some(link) => is_on(&link),
            None => Ok(self.remembered(broker)? != StrategySwitch::Off),
        }
    }

    /// How the user left the strategy of `broker`.
    fn remembered(&self, broker: NodeId) -> Result<StrategySwitch, StrategySwitchError> {
        let switch = self.links.switch_of(broker);
        switch.ok_or(StrategySwitchError::NotRunning)
    }

    /// Whether `node`, which the graph runs, has an input for a strategy's orders.
    fn takes_strategy_orders(&self, node: NodeId) -> bool {
        let inputs = self.graph.inputs(node).unwrap_or_default();
        let mut tags = inputs.iter().flat_map(|input| &input.tags);
        tags.any(|tag| tag == ORDERS || tag == LIVE_ORDERS)
    }

    /// The link of `broker`, or `None` if it isn't running.
    fn running_broker(&self, broker: NodeId) -> Result<Option<NodeLink>, StrategySwitchError> {
        if self.graph.description(broker).is_some() {
            // One of the host's own nodes has no link, and takes no orders either.
            let linked = self.links.get(&broker);
            let link = linked.map(|linked| linked.link.clone());
            return link.map(Some).ok_or(StrategySwitchError::NoSwitch);
        }
        let mut unbuilt = self.unbuilt_nodes().iter();
        if unbuilt.any(|entry| entry.node.id == broker) {
            Ok(None)
        } else {
            Err(StrategySwitchError::NoSuchBroker)
        }
    }
}

/// Whether the strategy that feeds the broker of `link` is on, or an error if it has no switch and
/// can't be armed.
fn is_on(link: &NodeLink) -> Result<bool, StrategySwitchError> {
    match (link.strategy_switch(), link.arm_state()) {
        (Some(switch), _) => Ok(switch != StrategySwitch::Off),
        (None, Some(armed)) => Ok(armed == ArmState::Armed),
        (None, None) => Err(StrategySwitchError::NoSwitch),
    }
}

#[cfg(test)]
pub(super) mod tests;
