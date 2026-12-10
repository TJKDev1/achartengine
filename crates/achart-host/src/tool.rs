//! Runs a tool plugin as a drawing tool of the editor (ADR 0048).

use achart_abi::{Response, TooLarge, encode_create, encode_drag, encode_draw};
use achart_draw::Point;
use achart_tools::{Created, Drag, Drawn, Frame, Look, Tool, ToolError};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::Plugin;
use crate::node::exchange;

/// A [`Tool`] that a WASM plugin with the `tool` role answers, using the tool messages from
/// `achart-abi`.
///
/// Each of [`Tool::create`], [`Tool::drag`] and [`Tool::draw`] is one request to the plugin's
/// `call` export, as for a [`PluginNode`](crate::PluginNode), and each starts with the same
/// `fuel`, so a plugin that loops stops at the same point every time.
///
/// The plugin's own error, such as for a state it can't read, comes back as
/// [`ToolError::Plugin`] and leaves the tool working. A failed call, such as a trap, running out
/// of fuel or an answer that doesn't decode, can leave the plugin's memory half changed, so the
/// tool remembers it and fails every later call with it. The editor then reports the drawings
/// of this kind as failed, and the app can load the plugin again.
#[derive(Debug)]
pub struct PluginTool<P> {
    /// In a cell, because the calls of [`Tool`] take `&self`.
    plugin: RefCell<P>,
    kind: String,
    /// Fuel for each call.
    fuel: u64,
    /// Why a call failed, if one did.
    broken: RefCell<Option<String>>,
}

impl<P: Plugin> PluginTool<P> {
    /// Runs `plugin` as the tool for drawings of `kind`, giving each call `fuel`.
    ///
    /// An app passes the plugin's id as `kind`, so drawings of two plugins never share a kind,
    /// and checks first that the plugin's manifest has the `tool` role. Nothing is sent to the
    /// plugin until the editor calls it.
    pub fn new(plugin: P, kind: impl Into<String>, fuel: u64) -> Self {
        Self {
            plugin: RefCell::new(plugin),
            kind: kind.into(),
            fuel,
            broken: RefCell::new(None),
        }
    }

    /// Sends `request` and returns the plugin's answer, or why there is none.
    fn ask(&self, request: Result<Vec<u8>, TooLarge>) -> Result<Response, ToolError> {
        if let Some(why) = self.broken.borrow().as_ref() {
            return Err(ToolError::Plugin(why.clone()));
        }
        let request = request.map_err(|error| ToolError::Plugin(error.to_string()))?;
        let (response, _spent) = exchange(&mut *self.plugin.borrow_mut(), self.fuel, &request);
        match response {
            Ok(Response::Error(message)) => Err(ToolError::Plugin(message)),
            Ok(response) => Ok(response),
            Err(error) => {
                *self.broken.borrow_mut() = Some(error.message.clone());
                Err(ToolError::Plugin(error.message))
            }
        }
    }
}

impl<P: Plugin> Tool for PluginTool<P> {
    fn kind(&self) -> &str {
        &self.kind
    }

    fn create(&self, at: Point, frame: &Frame) -> Result<Created, ToolError> {
        let response = self.ask(encode_create(at, frame))?;
        if let Response::Created(created) = response {
            Ok(created)
        } else {
            Err(wrong_answer("Create", &response))
        }
    }

    fn drag(&self, state: &[u8], drag: Drag, frame: &Frame) -> Result<Vec<u8>, ToolError> {
        let response = self.ask(encode_drag(state, &drag, frame))?;
        if let Response::Dragged(state) = response {
            Ok(state)
        } else {
            Err(wrong_answer("Drag", &response))
        }
    }

    fn draw(&self, state: &[u8], frame: &Frame, look: Look) -> Result<Drawn, ToolError> {
        let response = self.ask(encode_draw(state, frame, look))?;
        if let Response::Drawn(drawn) = response {
            Ok(drawn)
        } else {
            Err(wrong_answer("Draw", &response))
        }
    }
}

/// The error for an answer of the wrong kind to `request`.
fn wrong_answer(request: &str, answer: &Response) -> ToolError {
    let answer = match answer {
        Response::Ports { .. } => "ports",
        Response::Changes { .. } => "changes",
        Response::Error(_) => "an error",
        Response::Outputs(_) => "output schemas",
        Response::Created(_) => "a new drawing",
        Response::Dragged(_) => "a dragged state",
        Response::Drawn(_) => "draw commands",
    };
    ToolError::Plugin(format!("the plugin answered {request} with {answer}"))
}

#[cfg(test)]
mod tests;
