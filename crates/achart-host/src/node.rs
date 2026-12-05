//! Runs a compute or sink plugin as a node of the graph.

use achart_abi::manifest::Role;
use achart_abi::{Response, encode_init, encode_update};
use achart_core::{Change, Context, Input, Licence, Node, NodeError, Schema};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::fmt;

use crate::{NodeLink, Plugin, PluginError, Region, copy_in, copy_out};

/// A graph node that a WASM plugin computes, using the compute messages from `achart-abi`.
///
/// Each request goes to the plugin's `call(ptr, len) -> u64` export. The host places the
/// request with the plugin's `alloc`, and `call` returns its response as a packed
/// [`Region`]. Whoever receives a buffer frees it: the plugin frees the request, and the host
/// frees the response.
///
/// Only changes cross the boundary. The plugin keeps its own copy of each input by applying
/// them, so an update with one new bar sends one row.
///
/// Every request starts with the same `fuel`, so a plugin stops at the same point on every run
/// (DESIGN §7). Each Update carries the node's random number generator, and the plugin sends it
/// back after drawing from it. A failed update leaves the generator as it was.
///
/// The node shares a [`NodeLink`] with the plugin's [`HostServices`](crate::HostServices).
/// While the plugin handles an Update, the node lends
/// the services the update's [`Context::read_licence`] through it, so the host calls the plugin
/// makes then can check it (ADR 0016). Each Update carries the results of the plugin's pending
/// host calls that arrived through it since the last one (ADR 0021), and the node is journaled
/// if the link says so.
///
/// While the plugin handles Init, the node lends a licence that allows everything, since the
/// plugin hasn't read any rows yet, so a source can send a request when it's built (ADR 0022).
///
/// A failed request can leave the plugin's state, and buffers in its memory, behind, and the
/// results a failed Update carried are gone. An error from the node means the plugin can't be
/// trusted, so drop it rather than update it again.
#[derive(Debug)]
pub struct PluginNode<P> {
    plugin: P,
    /// Fuel for each request.
    fuel: u64,
    inputs: Vec<Schema>,
    outputs: Vec<Schema>,
    link: NodeLink,
}

impl<P: Plugin> PluginNode<P> {
    /// Starts `plugin` as a node of `role` with `settings`, encoded however the plugin chose
    /// (ADR 0008), and asks it for its ports. Every request, this one included, gets `fuel`.
    /// The node shares `link` with the plugin's [`HostServices`](crate::HostServices), from
    /// [`HostServices::link`](crate::HostServices::link).
    ///
    /// Both roles speak the compute messages. A [`Role::Sink`] has no outputs (ADR 0029).
    ///
    /// # Errors
    ///
    /// The plugin's own error if it refuses the settings, why the request failed (a trap, a
    /// limit, or a response that breaks the ABI), or that a sink declared outputs.
    pub fn new(
        mut plugin: P,
        role: Role,
        settings: &[u8],
        fuel: u64,
        link: NodeLink,
    ) -> Result<Self, NodeError> {
        let request = encode_init(settings).map_err(|error| node_error(&error))?;
        let read_licence = link.read_licence();
        // The default licence allows everything, and the plugin has read nothing yet.
        read_licence.set(Some(Licence::default()));
        let response = exchange(&mut plugin, fuel, &request);
        read_licence.set(None);
        match response? {
            Response::Ports { outputs, .. } if role == Role::Sink && !outputs.is_empty() => {
                Err(NodeError {
                    message: format!(
                        "a sink has no outputs, but the plugin declared {}",
                        outputs.len()
                    ),
                })
            }
            Response::Ports { inputs, outputs } => Ok(Self {
                plugin,
                fuel,
                inputs,
                outputs,
                link,
            }),
            Response::Error(message) => Err(NodeError { message }),
            Response::Changes { .. } => Err(NodeError {
                message: "the plugin answered Init with changes instead of its ports".into(),
            }),
        }
    }
}

impl<P: Plugin + fmt::Debug> Node for PluginNode<P> {
    fn inputs(&self) -> Vec<Schema> {
        self.inputs.clone()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.outputs.clone()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let changes: Vec<&[Change]> = inputs.iter().map(|input| input.changes).collect();
        let results = self.link.take_results();
        let request = encode_update(
            context.now(),
            context.starting_over(),
            context.rng(),
            &changes,
            &results,
        )
        .map_err(|error| node_error(&error))?;
        let read_licence = self.link.read_licence();
        read_licence.set(context.read_licence());
        let response = exchange(&mut self.plugin, self.fuel, &request);
        read_licence.set(None);
        match response? {
            Response::Changes { outputs, rng } => {
                *context.rng() = rng;
                Ok(outputs)
            }
            Response::Error(message) => Err(NodeError { message }),
            Response::Ports { .. } => Err(NodeError {
                message: "the plugin answered Update with its ports instead of changes".into(),
            }),
        }
    }

    fn journaled(&self) -> bool {
        self.link.journaled()
    }
}

/// Sets the fuel, runs `request` through the plugin's `call` export, and decodes the response.
fn exchange(plugin: &mut dyn Plugin, fuel: u64, request: &[u8]) -> Result<Response, NodeError> {
    plugin.set_fuel(fuel).map_err(|error| node_error(&error))?;
    let response = call_export(plugin, request).map_err(|error| node_error(&error))?;
    Response::decode(&response)
        .map_err(|error| node_error(&format!("couldn't decode the plugin's response: {error}")))
}

/// Copies `request` into the plugin, calls `call` with it, and copies the response out.
fn call_export(plugin: &mut dyn Plugin, request: &[u8]) -> Result<Vec<u8>, PluginError> {
    let request = copy_in(plugin, request)?;
    let results = plugin.call("call", &[request.ptr.into(), request.len.into()])?;
    let [response] = results[..] else {
        return Err(PluginError::Abi(format!(
            "`call` returned {} values instead of one",
            results.len()
        )));
    };
    copy_out(plugin, Region::unpack(response))
}

fn node_error(error: &impl ToString) -> NodeError {
    NodeError {
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests;
