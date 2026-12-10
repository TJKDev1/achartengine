//! A compute plugin: a node behind the ABI's Init, Update and `OutputsFor` messages.

use core::fmt;

use achart_abi::manifest::Orders;
use achart_abi::{ABI_VERSION, Request, Response, Settings};
use achart_core::{Change, Context, Dataset, Input, Node, Rng, Timestamp};

/// Builds the plugin's node from its settings, or says why it can't.
type MakeNode = Box<dyn Fn(&Settings) -> Result<Box<dyn Node>, String>>;

/// A compute plugin's state between requests: its node, and its copy of each input.
///
/// [`compute_plugin!`](crate::compute_plugin) keeps one for the exports. A plugin's tests can
/// make their own and send it requests encoded with `achart-abi`.
pub struct ComputePlugin {
    make: MakeNode,
    /// The node, once Init has built it.
    node: Option<Box<dyn Node>>,
    /// The plugin's copy of each input, kept by applying the changes. `None` until the input's
    /// first reset.
    inputs: Vec<Option<Dataset>>,
}

impl ComputePlugin {
    /// A plugin whose node `make` builds from the settings in Init.
    #[must_use]
    pub fn new<N: Node + 'static>(make: fn(&Settings) -> Result<N, String>) -> Self {
        Self {
            make: Box::new(move |settings| {
                let node: Box<dyn Node> = Box::new(make(settings)?);
                Ok(node)
            }),
            node: None,
            inputs: Vec::new(),
        }
    }

    /// Answers an encoded request with an encoded response, as the `call` export does.
    #[must_use]
    pub fn answer(&mut self, request: &[u8]) -> Vec<u8> {
        let response = match Request::decode(request) {
            Ok(request) => self.answer_request(request).unwrap_or_else(Response::Error),
            Err(error) => Response::Error(format!("couldn't decode the request: {error}")),
        };
        // Encoding fails only for a column over 4 GiB, which wasm32 memory can't hold, so the
        // empty fallback never runs.
        response
            .encode()
            .or_else(|too_large| Response::Error(too_large.to_string()).encode())
            .unwrap_or_default()
    }

    fn answer_request(&mut self, request: Request) -> Result<Response, String> {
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
            Request::Create { .. } | Request::Drag { .. } | Request::Draw { .. } => {
                Err("a compute plugin doesn't answer the tool messages".into())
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
        if abi_version != ABI_VERSION {
            return Err(format!(
                "built for ABI version {ABI_VERSION}, but the host speaks {abi_version}"
            ));
        }
        crate::host::set_granted_orders(orders);
        let settings = Settings::decode(settings)
            .map_err(|error| format!("couldn't decode the settings: {error}"))?;
        let node = (self.make)(&settings)?;
        let inputs = node.inputs();
        self.inputs = vec![None; inputs.len()];
        let ports = Response::Ports {
            inputs,
            outputs: node.outputs(),
        };
        self.node = Some(node);
        Ok(ports)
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
        Ok(Response::Changes { outputs, rng })
    }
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
            .field("node", &self.node)
            .field("inputs", &self.inputs)
            .finish_non_exhaustive()
    }
}

/// Applies `change` to the plugin's copy of an input, which a reset creates.
fn apply(input: &mut Option<Dataset>, change: &Change) -> Result<(), String> {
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
