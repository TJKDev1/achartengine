//! A compute plugin: a node behind the ABI's Init, Update and `OutputsFor` messages, a
//! source's catalog behind `InitCatalog` and Update (ADR 0067), its quotes behind `InitQuotes`
//! and Update (ADR 0102), or a palette provider behind `InitPalette` and Update (ADR 0075).

use core::fmt;

use achart_abi::manifest::Orders;
use achart_abi::{ABI_VERSION, Request, Response, Settings, SettingsCodec};
use achart_core::{Change, Context, Dataset, Input, Node, Rng, Timestamp};

/// Builds the plugin's node from its settings, or says why it can't. `N` is `dyn Node`, or
/// `dyn Panel` for a panel.
pub(crate) type MakeNode<N> = Box<dyn Fn(&Settings) -> Result<Box<N>, String>>;

/// A compute plugin's state between requests: its node, and its copy of each input.
///
/// [`compute_plugin!`](crate::compute_plugin) keeps one for the exports. A plugin's tests can
/// make their own and send it requests encoded with `achart-abi`.
///
/// The node is the one Init builds, the source's catalog that `InitCatalog` builds, its quotes
/// that `InitQuotes` builds, or the palette provider that `InitPalette` builds. All but the
/// first have no ports and serve their contracts in their updates.
pub struct ComputePlugin {
    state: NodeState<dyn Node>,
}

impl ComputePlugin {
    /// A plugin whose node `make` builds from the settings in Init.
    #[must_use]
    pub fn new<N: Node + 'static>(make: fn(&Settings) -> Result<N, String>) -> Self {
        Self {
            state: NodeState::new(boxed(make)),
        }
    }

    /// The same plugin, whose catalog `make` builds from the settings in `InitCatalog`. The
    /// catalog is a node with no ports, which serves the [`catalog`](crate::catalog) contract.
    #[must_use]
    pub fn with_catalog<C: Node + 'static>(self, make: fn(&Settings) -> Result<C, String>) -> Self {
        Self {
            state: NodeState {
                make_catalog: Some(boxed(make)),
                ..self.state
            },
        }
    }

    /// The same plugin, whose palette provider `make` builds from the settings in `InitPalette`.
    /// The palette provider is a node with no ports, which serves the [`palette`](crate::palette)
    /// contracts (ADR 0075).
    #[must_use]
    pub fn with_palette<P: Node + 'static>(self, make: fn(&Settings) -> Result<P, String>) -> Self {
        Self {
            state: NodeState {
                make_palette: Some(boxed(make)),
                ..self.state
            },
        }
    }

    /// The same plugin, whose quotes `make` builds from the settings in `InitQuotes`: a node with
    /// no ports that gives prices by the [`quotes`](crate::quotes) contract (ADR 0102).
    #[must_use]
    pub fn with_quotes<Q: Node + 'static>(self, make: fn(&Settings) -> Result<Q, String>) -> Self {
        Self {
            state: NodeState {
                make_quotes: Some(boxed(make)),
                ..self.state
            },
        }
    }

    /// Answers an encoded request with an encoded response, as the `call` export does.
    #[must_use]
    pub fn answer(&mut self, request: &[u8]) -> Vec<u8> {
        let response = match Request::decode(request) {
            Ok(request) => self
                .state
                .answer_request(request)
                .unwrap_or_else(Response::Error),
            Err(error) => Response::Error(format!("couldn't decode the request: {error}")),
        };
        encode_response(&response)
    }
}

/// Encodes `response`. Encoding fails only for a column over 4 GiB, which wasm32 memory can't
/// hold, so the empty fallback never runs.
pub(crate) fn encode_response(response: &Response) -> Vec<u8> {
    response
        .encode()
        .or_else(|too_large| Response::Error(too_large.to_string()).encode())
        .unwrap_or_default()
}

/// A node plugin's state between requests: its node, and its copy of each input. A compute
/// plugin's node is a `dyn Node`, and a panel's a `dyn Panel`.
pub(crate) struct NodeState<N: ?Sized> {
    make: MakeNode<N>,
    /// Builds the source's catalog from the settings in `InitCatalog`, if the plugin has one.
    make_catalog: Option<MakeNode<N>>,
    /// Builds the palette provider from the settings in `InitPalette`, if the plugin has one.
    make_palette: Option<MakeNode<N>>,
    /// Builds the source's quotes from the settings in `InitQuotes`, if the plugin has them.
    make_quotes: Option<MakeNode<N>>,
    /// The node, once Init has built it.
    node: Option<Box<N>>,
    /// The plugin's copy of each input, kept by applying the changes. `None` until the input's
    /// first reset.
    inputs: Vec<Option<Dataset>>,
}

impl<N: ?Sized + Node> NodeState<N> {
    /// The state of a plugin whose node `make` builds from the settings in Init.
    pub(crate) fn new(make: MakeNode<N>) -> Self {
        Self {
            make,
            make_catalog: None,
            make_palette: None,
            make_quotes: None,
            node: None,
            inputs: Vec::new(),
        }
    }

    /// The node, once Init has built it.
    pub(crate) fn node_mut(&mut self) -> Option<&mut N> {
        self.node.as_deref_mut()
    }

    /// Answers the compute messages. Any other request gets an error.
    pub(crate) fn answer_request(&mut self, request: Request) -> Result<Response, String> {
        match request {
            Request::Init {
                abi_version,
                settings,
                orders,
            } => self.init(abi_version, &settings, orders),
            Request::Update {
                now,
                starting_over,
                load_older,
                rng,
                inputs,
                results,
            } => {
                // Before the node updates, so its tokens can take the results that just came.
                crate::host::results::arrive(results)?;
                let step = Step {
                    now,
                    starting_over,
                    load_older,
                };
                self.update(&step, rng, &inputs)
            }
            Request::OutputsFor { inputs } => {
                let node = self.node.as_ref().ok_or("OutputsFor came before Init")?;
                Ok(Response::Outputs(node.outputs_for(&inputs)))
            }
            Request::InitCatalog {
                abi_version,
                settings,
            } => self.init_portless(abi_version, &settings, Portless::Catalog),
            Request::InitPalette {
                abi_version,
                settings,
            } => self.init_portless(abi_version, &settings, Portless::Palette),
            Request::InitQuotes {
                abi_version,
                settings,
            } => self.init_portless(abi_version, &settings, Portless::Quotes),
            Request::Create { .. } | Request::Drag { .. } | Request::Draw { .. } => {
                Err("a compute plugin doesn't answer the tool messages".into())
            }
            Request::Bind { .. } | Request::Feed { .. } | Request::DrawSeries { .. } => {
                Err("a compute plugin doesn't answer the series messages".into())
            }
        }
    }

    /// Handles Init: builds the node and answers with its ports. The node's constructor can
    /// read `orders`, the plugin's grant, from [`host::orders`](crate::host::orders).
    fn init(
        &mut self,
        abi_version: u32,
        settings: &[u8],
        orders: Option<Orders>,
    ) -> Result<Response, String> {
        check_abi_version(abi_version)?;
        crate::host::set_granted_orders(orders);
        let node = (self.make)(&decode_settings(settings)?)?;
        let inputs = node.inputs();
        self.inputs = vec![None; inputs.len()];
        let optional_inputs = (0..inputs.len())
            .filter(|&port| node.input_is_optional(port))
            .collect();
        let ports = Response::Ports {
            inputs,
            outputs: node.outputs(),
            optional_inputs,
        };
        self.node = Some(node);
        Ok(ports)
    }

    /// Handles `InitCatalog`, `InitPalette` and `InitQuotes`: builds the portless instance and
    /// answers that it has no ports.
    fn init_portless(
        &mut self,
        abi_version: u32,
        settings: &[u8],
        kind: Portless,
    ) -> Result<Response, String> {
        check_abi_version(abi_version)?;
        // An instance outside the graph has no orders grant, whatever an earlier Init said.
        crate::host::set_granted_orders(None);
        let (builder, missing, has_ports) = match kind {
            Portless::Catalog => (
                self.make_catalog.as_ref(),
                "the plugin has no catalog",
                "a catalog has no ports",
            ),
            Portless::Palette => (
                self.make_palette.as_ref(),
                "the plugin has no palette provider",
                "a palette provider has no ports",
            ),
            Portless::Quotes => (
                self.make_quotes.as_ref(),
                "the plugin has no quotes",
                "a quotes instance has no ports",
            ),
        };
        let make = builder.ok_or(missing)?;
        let instance = make(&decode_settings(settings)?)?;
        if !instance.inputs().is_empty() || !instance.outputs().is_empty() {
            return Err(has_ports.into());
        }
        self.inputs = Vec::new();
        self.node = Some(instance);
        Ok(Response::Ports {
            inputs: Vec::new(),
            outputs: Vec::new(),
            optional_inputs: Vec::new(),
        })
    }

    /// Handles Update: applies the changes to the plugin's copy of each input and answers with
    /// the node's changes and the generator after the node drew from it.
    fn update(
        &mut self,
        step: &Step,
        mut rng: Rng,
        changes_per_input: &[Vec<Change>],
    ) -> Result<Response, String> {
        let node = self.node.as_mut().ok_or("Update came before Init")?;
        if changes_per_input.len() != self.inputs.len() {
            return Err(format!(
                "the node has {} inputs, but the update has changes for {}",
                self.inputs.len(),
                changes_per_input.len()
            ));
        }
        for (port, (copy, port_changes)) in
            self.inputs.iter_mut().zip(changes_per_input).enumerate()
        {
            for change in port_changes {
                apply(copy, change).map_err(|error| format!("input {port}: {error}"))?;
            }
        }
        let mut node_inputs = Vec::with_capacity(changes_per_input.len());
        for (port, (copy, port_changes)) in self.inputs.iter().zip(changes_per_input).enumerate() {
            let dataset = copy
                .as_ref()
                .ok_or_else(|| format!("input {port} has had no reset"))?;
            node_inputs.push(Input {
                dataset,
                changes: port_changes,
            });
        }
        let mut context = Context::new(step.now, &mut rng, step.starting_over);
        if let Some(from) = step.load_older {
            context = context.with_load_older(from);
        }
        let outputs = node
            .update(&mut context, &node_inputs)
            .map_err(|error| error.message)?;
        let update_again = context.wants_update_again();
        Ok(Response::Changes {
            outputs,
            rng,
            update_again,
        })
    }
}

/// `make` with the node it builds boxed.
fn boxed<N: Node + 'static>(make: fn(&Settings) -> Result<N, String>) -> MakeNode<dyn Node> {
    Box::new(move |settings| {
        let node: Box<dyn Node> = Box::new(make(settings)?);
        Ok(node)
    })
}

fn check_abi_version(abi_version: u32) -> Result<(), String> {
    if abi_version == ABI_VERSION {
        Ok(())
    } else {
        Err(format!(
            "built for ABI version {ABI_VERSION}, but the host speaks {abi_version}"
        ))
    }
}

pub(crate) fn decode_settings(settings: &[u8]) -> Result<Settings, String> {
    Settings::decode(settings).map_err(|error| format!("couldn't decode the settings: {error}"))
}

/// Which portless instance `InitCatalog`, `InitPalette` or `InitQuotes` builds.
#[derive(Clone, Copy)]
enum Portless {
    Catalog,
    Palette,
    Quotes,
}

/// What an Update request says about the step, which the node reads from its [`Context`].
struct Step {
    now: Timestamp,
    starting_over: bool,
    load_older: Option<Timestamp>,
}

impl fmt::Debug for ComputePlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComputePlugin")
            .field("node", &self.state.node)
            .field("inputs", &self.state.inputs)
            .finish_non_exhaustive()
    }
}

impl<N: ?Sized + Node> fmt::Debug for NodeState<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeState")
            .field("node", &self.node)
            .field("inputs", &self.inputs)
            .finish_non_exhaustive()
    }
}

/// Applies `change` to the plugin's copy of an input, which a reset creates. A series plugin
/// keeps its copies with it too.
pub(crate) fn apply(input: &mut Option<Dataset>, change: &Change) -> Result<(), String> {
    match (input.as_mut(), change) {
        (Some(dataset), change) => change.apply(dataset).map_err(|error| error.to_string()),
        (None, Change::Reset(dataset)) => {
            *input = Some(dataset.clone());
            Ok(())
        }
        (None, Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. }) => {
            Err("the first change must be a reset".into())
        }
    }
}

#[cfg(test)]
mod tests;
