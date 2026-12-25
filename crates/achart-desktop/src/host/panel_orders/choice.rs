//! Which broker the user chose for a panel, and the connection the host makes of it (ADR 0105,
//! "Asking").

use std::fmt;
use std::rc::Rc;

use achart_core::{Connection as Wire, Graph, NodeId};
use achart_host::{Grants, ModuleDigest};

use super::HostNumber;
use crate::Host;
use crate::host::hand_orders::{HandOrderError, Origin};

/// That the user chose a broker for a panel, from [`Host::choose_broker`], for
/// [`Host::connect_panel_to_broker`].
///
/// It holds what the user saw then: the panel's node, its plugin and that plugin's module, the
/// workspace that is open, and the broker with its settings and everything its prices come from.
/// Once any of that has changed, it connects nothing, and the user has to choose again.
#[derive(Clone, Debug)]
pub struct BrokerChoice {
    panel: NodeId,
    plugin: String,
    module: ModuleDigest,
    /// The host, and how many graphs it had opened. Another workspace may have nodes with the same
    /// ids, and so may one in another host.
    workspace: (HostNumber, u64),
    broker: NodeId,
    origin: Rc<Origin>,
}

impl BrokerChoice {
    /// The panel it is for.
    #[must_use]
    pub const fn panel(&self) -> NodeId {
        self.panel
    }

    /// The broker the user chose.
    #[must_use]
    pub const fn broker(&self) -> NodeId {
        self.broker
    }
}

/// Why a panel isn't connected to a broker, from [`Host::choose_broker`] and
/// [`Host::connect_panel_to_broker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PanelConnectError {
    /// The node isn't a panel the graph holds.
    NotAPanel,
    /// The panel isn't the one the user chose the broker for: another workspace has opened, or its
    /// node now runs another plugin or another version of it. The user has to choose again.
    PanelChanged,
    /// The user hasn't granted the panel's plugin the `orders` permission.
    NoPermission,
    /// The broker can't get orders by hand. For [`HandOrderError::BrokerChanged`] it isn't the one
    /// the user chose any more, since its settings or what feeds it changed, and they have to
    /// choose again.
    Broker(HandOrderError),
}

impl fmt::Display for PanelConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAPanel => f.write_str("the node isn't a panel of the graph"),
            Self::PanelChanged => {
                f.write_str("the panel isn't the one the user chose the broker for")
            }
            Self::NoPermission => f.write_str("the plugin wasn't granted the orders permission"),
            Self::Broker(error) => write!(f, "the broker can't get the panel's orders: {error}"),
        }
    }
}

impl std::error::Error for PanelConnectError {}

/// A panel's connection to a broker, which the panel's instance holds.
#[derive(Clone, Debug)]
pub(in crate::host) struct Connection {
    /// Its own, so a request made with one connection never goes out by another.
    pub(in crate::host) number: u64,
    pub(super) broker: NodeId,
    /// The broker as it was. After an edit, the node may trade another account or market.
    origin: Rc<Origin>,
    panel: NodeId,
    /// What fed the panel, over the user's wires and the app's. With others, the panel may show
    /// another account than the one it orders at.
    fed_by: Vec<Wire>,
}

impl Connection {
    /// Whether the broker and what feeds the panel are as they were.
    pub(in crate::host) fn holds(&self, graph: &Graph) -> bool {
        self.has_same_broker(graph) && wires_into(graph, self.panel) == self.fed_by
    }

    fn has_same_broker(&self, graph: &Graph) -> bool {
        Origin::of(graph, self.broker).as_ref() == Some(&*self.origin)
    }

    /// Why what was requested with it isn't sent, now that it ended.
    pub(super) fn ended(&self, graph: &Graph) -> HandOrderError {
        if self.has_same_broker(graph) {
            HandOrderError::PanelDisconnected
        } else {
            HandOrderError::BrokerChanged
        }
    }
}

/// Every connection into `panel`, by input port.
fn wires_into(graph: &Graph, panel: NodeId) -> Vec<Wire> {
    let mut wires = graph.connections(panel);
    wires.retain(|wire| wire.to.node == panel);
    wires
}

impl Host {
    /// The user's choice of `broker` for the panel `panel`, for
    /// [`connect_panel_to_broker`](Self::connect_panel_to_broker).
    ///
    /// Call it when the user picks the broker in the app's own controls, and never because a plugin
    /// says so. It binds the panel to the broker as it is: the kind, the settings and the settings
    /// version of the broker and of every node its prices come from, and the wires between them. A
    /// strategy's wire into the broker's `orders` doesn't count.
    ///
    /// | What changes | The choice |
    /// |--------------|------------|
    /// | A fee, the start amount, the market or the timeframe, also through the user's defaults | is over, with [`HandOrderError::BrokerChanged`] |
    /// | The panel's plugin has new code, or another workspace opens | is over, with [`PanelConnectError::PanelChanged`] |
    /// | New data, a source that lost its connection and comes back, a node built again with the same settings, an account reset in the store, an update of the broker's plugin with the same settings version | still connects |
    ///
    /// The choice itself can't be saved. For after a restart, the app keeps what
    /// [`Graph::description`] says of these nodes, and the version of the panel's plugin, in data
    /// of its own and not in the workspace, which may come from someone else. If all of that is the
    /// same, it may choose again for the user, and otherwise it asks.
    ///
    /// # Errors
    ///
    /// [`PanelConnectError::NotAPanel`], and [`PanelConnectError::Broker`] if the broker takes no
    /// orders by hand on paper.
    pub fn choose_broker(
        &self,
        panel: NodeId,
        broker: NodeId,
    ) -> Result<BrokerChoice, PanelConnectError> {
        let (plugin, module) = self.panel_module(panel)?;
        self.broker_ports(broker)
            .map_err(PanelConnectError::Broker)?;
        let gone = PanelConnectError::Broker(HandOrderError::NoSuchBroker);
        Ok(BrokerChoice {
            panel,
            plugin: plugin.to_owned(),
            module,
            workspace: self.workspace(),
            broker,
            origin: Rc::new(Origin::of(&self.graph, broker).ok_or(gone)?),
        })
    }

    /// Connects a panel to the broker the user [chose](Self::choose_broker) for it, so that what
    /// the user presses in it can order there (ADR 0105). Returns whether that changed anything.
    /// The windows then have to draw again, since the panel may show whether it can order.
    ///
    /// A panel isn't connected at first. It has one broker at most, and one broker can have many
    /// panels. The connection is no edit of the graph: it makes no undo step, isn't saved with the
    /// workspace, and the panel doesn't start over. So the app keeps the choice, and calls this for
    /// each panel in [`before_step`](crate::MultiWindowApp::before_step), as
    /// [`carry_out_panel_orders`](Self::carry_out_panel_orders) shows. While the panel has that
    /// connection already, it only checks that orders still reach the broker. The app has to call
    /// it that often, since a connection ends by itself
    ///
    /// - when the panel's instance is built again, as after an undo, a restart, or a change of its
    ///   settings or permissions. The same choice then connects it again;
    /// - when another wire feeds the panel, or none does any more: the user's or a
    ///   [view wire](Graph::connect_view), also after an undo. The panel may then show another
    ///   account than the one it orders at. The same choice connects it again, so make the panel's
    ///   view wires first and call this after them;
    /// - when the plugin has another module, another workspace opens, or the broker's settings or
    ///   what feeds it change. The broker may then trade another account or market, so the choice
    ///   is refused from then on.
    ///
    /// [`disconnect_panel`](Self::disconnect_panel) ends it.
    ///
    /// # Errors
    ///
    /// The [`PanelConnectError`] that says why it can't be connected. It is then connected to no
    /// broker, unless `choice` is for another panel than the one that is there now
    /// ([`PanelConnectError::PanelChanged`]).
    pub fn connect_panel_to_broker(
        &mut self,
        choice: &BrokerChoice,
    ) -> Result<bool, PanelConnectError> {
        let panel = choice.panel;
        if self.panel_module(panel)? != (choice.plugin.as_str(), choice.module)
            || self.workspace() != choice.workspace
        {
            return Err(PanelConnectError::PanelChanged);
        }
        if let Err(error) = self.can_connect(choice) {
            self.disconnect_panel(panel);
            return Err(error);
        }
        let connection = self.hosted(panel).and_then(|hosted| hosted.connection());
        let is_the_same = |has: &Connection| {
            has.broker == choice.broker && has.origin == choice.origin && has.holds(&self.graph)
        };
        if connection.is_some_and(is_the_same) {
            return Ok(false);
        }
        let fed_by = wires_into(&self.graph, panel);
        let number = self.panel_requests.number_connection();
        if let Some(hosted) = self.hosted_mut(panel) {
            hosted.connect(Some(Connection {
                number,
                broker: choice.broker,
                origin: Rc::clone(&choice.origin),
                panel,
                fed_by,
            }));
        }
        // What the old connection had is over before the app does anything else.
        self.end_panel_requests();
        Ok(true)
    }

    /// Ends the connection of the panel `panel` to its broker, and returns whether it had one. The
    /// windows then have to draw again.
    ///
    /// Disconnect every panel when the app locks, and a panel whose requests the user blocks. No
    /// order it requested goes out from then on: not what waits for the app, nor a new order, a
    /// change or a close that still waits for the broker. A cancel the broker was asked for goes
    /// on, since the user wanted the order gone. Its open question about a stop is over.
    pub fn disconnect_panel(&mut self, panel: NodeId) -> bool {
        let hosted = self.hosted_mut(panel);
        let had_one = hosted.is_some_and(|hosted| hosted.connect(None));
        self.end_panel_requests();
        had_one
    }

    /// The broker the panel `panel` is connected to, if it is to one.
    #[must_use]
    pub fn panel_broker(&self, panel: NodeId) -> Option<NodeId> {
        let connection = self.hosted(panel)?.connection()?;
        connection.holds(&self.graph).then_some(connection.broker)
    }

    /// Checks that the broker of `choice` is the one the user chose and gets orders by hand, and
    /// that the panel may request them.
    fn can_connect(&self, choice: &BrokerChoice) -> Result<(), PanelConnectError> {
        let loaded = self.plugins.get(&choice.plugin);
        let may_order = loaded.is_some_and(|loaded| {
            let grants = Grants::new(&loaded.manifest, &loaded.approved);
            grants.orders().is_some()
        });
        if !may_order {
            return Err(PanelConnectError::NoPermission);
        }
        let reached = self.hand_orders.reach(&self.graph, choice.broker);
        reached.map_err(PanelConnectError::Broker)?;
        if Origin::of(&self.graph, choice.broker).as_ref() == Some(&*choice.origin) {
            Ok(())
        } else {
            Err(PanelConnectError::Broker(HandOrderError::BrokerChanged))
        }
    }

    fn workspace(&self) -> (HostNumber, u64) {
        (self.panel_requests.host, self.graphs_opened)
    }

    /// The plugin of the panel `panel`, and the module it runs.
    fn panel_module(&self, panel: NodeId) -> Result<(&str, ModuleDigest), PanelConnectError> {
        let hosted = self.hosted(panel).ok_or(PanelConnectError::NotAPanel)?;
        let loaded = self.plugins.get(hosted.plugin());
        let loaded = loaded.ok_or(PanelConnectError::NotAPanel)?;
        Ok((hosted.plugin(), loaded.digest))
    }
}
