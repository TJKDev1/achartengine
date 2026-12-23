//! A tool plugin: a [`Tool`] behind the ABI's Create, Drag and Draw messages (ADR 0048).

use achart_abi::{Request, Response};
use achart_tools::Tool;

/// Answers an encoded request with `tool`, as the `call` export of
/// [`tool_plugin!`](crate::tool_plugin) does, and returns the encoded response.
///
/// Create, Drag and Draw get [`Response::Created`], [`Response::Dragged`] and
/// [`Response::Drawn`], or [`Response::Error`] with the
/// [`ToolError`](achart_tools::ToolError)'s message. Any other
/// request gets an error, since a tool has no node. A plugin's tests can call this with
/// requests encoded with `achart-abi`.
#[must_use]
pub fn answer_tool(tool: &dyn Tool, request: &[u8]) -> Vec<u8> {
    let response = match Request::decode(request) {
        Ok(request) => answer(tool, request).unwrap_or_else(Response::Error),
        Err(error) => Response::Error(format!("couldn't decode the request: {error}")),
    };
    // Encoding fails only for a list over 4 GiB, which wasm32 memory can't hold, so the empty
    // fallback never runs.
    response
        .encode()
        .or_else(|too_large| Response::Error(too_large.to_string()).encode())
        .unwrap_or_default()
}

fn answer(tool: &dyn Tool, request: Request) -> Result<Response, String> {
    match request {
        Request::Create { at, frame } => tool
            .create(at, &frame)
            .map(Response::Created)
            .map_err(|error| error.to_string()),
        Request::Drag { state, drag, frame } => tool
            .drag(&state, drag, &frame)
            .map(Response::Dragged)
            .map_err(|error| error.to_string()),
        Request::Draw { state, frame, look } => tool
            .draw(&state, &frame, look)
            .map(Response::Drawn)
            .map_err(|error| error.to_string()),
        Request::Init { .. }
        | Request::Update { .. }
        | Request::OutputsFor { .. }
        | Request::InitCatalog { .. }
        | Request::InitPalette { .. }
        | Request::InitQuotes { .. }
        | Request::Bind { .. }
        | Request::Feed { .. }
        | Request::DrawSeries { .. } => {
            Err("a tool plugin answers only Create, Drag and Draw".into())
        }
    }
}

#[cfg(test)]
mod tests;
