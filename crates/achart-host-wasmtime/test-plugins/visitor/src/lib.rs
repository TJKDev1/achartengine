//! A compute plugin for `achart-host-wasmtime`'s tests, which needs the `greeting` service,
//! in a version `^1.1` takes, from another plugin (ADR 0046).
//!
//! When it's built, it sends `visitor` to `greeting`, and a call the host refuses refuses the
//! node. The update that brings the answer logs it at the info level, and a failed answer
//! fails the update. It has no settings, inputs or outputs, so it updates only when it's
//! woken, as the app does when the answer arrives.

use achart_sdk::Settings;
use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
use achart_sdk::host::{self, HostError, LogLevel, Token, service};
use achart_sdk::services::{Needed, Services};

/// The service the plugin needs.
const SERVICES: Services = Services {
    provides: &[],
    needs: &[Needed {
        name: "greeting",
        range: "^1.1",
    }],
};

/// Asks for one greeting and logs it.
#[derive(Debug)]
struct Visitor {
    /// The call, until its answer arrives.
    greeting: Option<Token<Vec<u8>>>,
}

impl Node for Visitor {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let Some(answer) = self.greeting.as_mut().and_then(Token::take) else {
            return Ok(Vec::new());
        };
        self.greeting = None;
        let answer = answer.map_err(node_error)?;
        let text = String::from_utf8(answer).map_err(|_not_utf8| NodeError {
            message: "the greeting isn't UTF-8".into(),
        })?;
        host::log(LogLevel::Info, &text);
        Ok(Vec::new())
    }
}

fn node_error(error: HostError) -> NodeError {
    NodeError {
        message: error.message,
    }
}

/// Sends the request.
fn visitor(_settings: &Settings) -> Result<Visitor, String> {
    let greeting = service::call("greeting", b"visitor").map_err(|error| error.message)?;
    Ok(Visitor {
        greeting: Some(greeting),
    })
}

achart_sdk::compute_plugin!(visitor, id = "test.visitor", services = SERVICES);

#[cfg(test)]
mod tests;
