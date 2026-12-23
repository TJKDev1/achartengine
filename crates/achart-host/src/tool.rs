//! Runs a tool plugin as a drawing tool of the editor (ADR 0048).

use achart_abi::{Response, TooLarge, encode_create, encode_drag, encode_draw};
use achart_draw::Point;
use achart_tools::{Created, Drag, Drawn, Frame, Look, Tool, ToolError};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::node::call_export;
use crate::{Plugin, PluginError, StopRecord};

/// A [`Tool`] that a WASM plugin with the `tool` role answers (ADR 0048).
///
/// Each call is one request to the plugin's `call` export and starts with the same `fuel`, so a
/// plugin that loops stops at the same point every time.
///
/// The plugin's own error, and an answer that doesn't decode, such as one naming a theme token
/// this host doesn't know, come back as [`ToolError::Plugin`] and leave the tool working. A
/// failed call (a trap or running out of fuel) may leave the plugin's memory half changed, so
/// every later call fails with the same error.
#[derive(Debug)]
pub struct PluginTool<P> {
    /// In a cell, because the calls of [`Tool`] take `&self`.
    plugin: RefCell<P>,
    kind: String,
    fuel: u64,
    /// The error of the call that failed, after which the plugin isn't called again.
    broken: RefCell<Option<String>>,
    stop_record: StopRecord,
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
            stop_record: StopRecord::default(),
        }
    }

    /// The same tool, noting in `stop_record` why it stopped, once it does.
    #[must_use]
    pub fn with_stop_record(self, stop_record: StopRecord) -> Self {
        Self {
            stop_record,
            ..self
        }
    }

    /// Sends `request` and returns the plugin's answer, or why there is none.
    fn ask(&self, request: &[u8]) -> Result<Response, ToolError> {
        if let Some(why) = self.broken.borrow().as_ref() {
            return Err(ToolError::Plugin(why.clone()));
        }
        let answer = self.call(request).map_err(|error| {
            self.stop_record.note_error(&error);
            let why = error.to_string();
            *self.broken.borrow_mut() = Some(why.clone());
            ToolError::Plugin(why)
        })?;
        match Response::decode(&answer) {
            Ok(Response::Error(message)) => Err(ToolError::Plugin(message)),
            Ok(response) => Ok(response),
            Err(error) => Err(ToolError::Plugin(format!(
                "couldn't decode the plugin's answer: {error}"
            ))),
        }
    }

    /// Runs `request` through the plugin's `call` export on a fresh tank of fuel.
    fn call(&self, request: &[u8]) -> Result<Vec<u8>, PluginError> {
        let plugin = &mut *self.plugin.borrow_mut();
        plugin.set_fuel(self.fuel)?;
        call_export(plugin, request)
    }
}

impl<P: Plugin> Tool for PluginTool<P> {
    fn kind(&self) -> &str {
        &self.kind
    }

    fn create(&self, at: Point, frame: &Frame) -> Result<Created, ToolError> {
        let response = self.ask(&encode_create(at, frame).map_err(too_large)?)?;
        if let Response::Created(created) = response {
            Ok(created)
        } else {
            Err(wrong_answer("Create", &response))
        }
    }

    fn drag(&self, state: &[u8], drag: Drag, frame: &Frame) -> Result<Vec<u8>, ToolError> {
        let response = self.ask(&encode_drag(state, &drag, frame).map_err(too_large)?)?;
        if let Response::Dragged(state) = response {
            Ok(state)
        } else {
            Err(wrong_answer("Drag", &response))
        }
    }

    fn draw(&self, state: &[u8], frame: &Frame, look: Look) -> Result<Drawn, ToolError> {
        let response = self.ask(&encode_draw(state, frame, look).map_err(too_large)?)?;
        if let Response::Drawn(drawn) = response {
            Ok(drawn)
        } else {
            Err(wrong_answer("Draw", &response))
        }
    }
}

/// The error for a request that can't be encoded: a state over 4 GiB.
fn too_large(error: TooLarge) -> ToolError {
    ToolError::Plugin(error.to_string())
}

/// The error for an answer of the wrong kind to `request`.
fn wrong_answer(request: &str, answer: &Response) -> ToolError {
    ToolError::Plugin(format!(
        "the plugin answered {request} with {}",
        answer_name(answer)
    ))
}

/// What `answer` is, as an error about an answer of the wrong kind names it.
pub(crate) fn answer_name(answer: &Response) -> &'static str {
    match answer {
        Response::Ports { .. } => "ports",
        Response::Changes { .. } => "changes",
        Response::Error(_) => "an error",
        Response::Outputs(_) => "output schemas",
        Response::Created(_) => "a new drawing",
        Response::Dragged(_) => "a dragged state",
        Response::Drawn(_) => "draw commands",
        Response::Bound(_) => "what a series binds",
        Response::Fed => "fed",
        Response::SeriesDrawn(_) => "a series' draw commands",
    }
}

#[cfg(test)]
mod tests;
