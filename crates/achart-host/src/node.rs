//! Runs a compute plugin as a node of the graph.

use achart_abi::{Response, encode_init, encode_update};
use achart_core::{Change, Context, Input, Node, NodeError, Schema};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::fmt;

use crate::{Plugin, PluginError, ReadLicence, Region, copy_in, copy_out};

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
/// While the plugin handles an Update, the node puts the update's
/// [`Context::read_licence`] in its [`ReadLicence`], so the host calls the plugin makes then
/// can check it (ADR 0016). Give it the one from the plugin's [`HostServices`](crate::HostServices)
/// with [`with_read_licence`](Self::with_read_licence).
///
/// A failed request can leave the plugin's state, and buffers in its memory, behind. An
/// error from the node means the plugin can't be trusted, so drop it rather than update it
/// again.
#[derive(Debug)]
pub struct PluginNode<P> {
    plugin: P,
    /// Fuel for each request.
    fuel: u64,
    inputs: Vec<Schema>,
    outputs: Vec<Schema>,
    read_licence: ReadLicence,
}

impl<P: Plugin> PluginNode<P> {
    /// Starts `plugin` with `settings`, encoded however the plugin chose (ADR 0008), and asks
    /// it for its ports. Every request, this one included, gets `fuel`.
    ///
    /// # Errors
    ///
    /// The plugin's own error if it refuses the settings, or why the request failed: a trap, a
    /// limit, or a response that breaks the ABI.
    pub fn new(mut plugin: P, settings: &[u8], fuel: u64) -> Result<Self, NodeError> {
        let request = encode_init(settings).map_err(|error| node_error(&error))?;
        match exchange(&mut plugin, fuel, &request)? {
            Response::Ports { inputs, outputs } => Ok(Self {
                plugin,
                fuel,
                inputs,
                outputs,
                read_licence: ReadLicence::default(),
            }),
            Response::Error(message) => Err(NodeError { message }),
            Response::Changes { .. } => Err(NodeError {
                message: "the plugin answered Init with changes instead of its ports".into(),
            }),
        }
    }

    /// The same node, setting `read_licence` during each update. Pass the handle from the
    /// [`HostServices`](crate::HostServices) that answers the plugin's host calls.
    #[must_use]
    pub fn with_read_licence(self, read_licence: ReadLicence) -> Self {
        Self {
            read_licence,
            ..self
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
        let request = encode_update(
            context.now(),
            context.starting_over(),
            context.rng(),
            &changes,
            // No host call needs I/O yet, so no results wait (ADR 0014).
            &[],
        )
        .map_err(|error| node_error(&error))?;
        self.read_licence.set(Some(context.read_licence()));
        let response = exchange(&mut self.plugin, self.fuel, &request);
        self.read_licence.set(None);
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
