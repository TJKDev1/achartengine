//! A compute plugin for `achart-host-wasmtime`'s tests, which provides the `greeting` service,
//! version 1.2.0, to other plugins (ADR 0046).
//!
//! A request to `greeting` is a name in UTF-8, and the answer is `hello, ` and the name. When
//! it's built, the plugin starts serving, and each update answers the requests that arrived
//! since the last. It has no settings, inputs or outputs, so it updates only when it's woken,
//! as the app does when requests arrive.

use achart_sdk::Settings;
use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
use achart_sdk::host::HostError;
use achart_sdk::host::service::{self, Serving};
use achart_sdk::services::{Provided, Services};

/// The service the plugin provides.
const SERVICES: Services = Services {
    provides: &[Provided {
        name: "greeting",
        version: "1.2.0",
    }],
    needs: &[],
};

/// Answers each request to `greeting`.
#[derive(Debug)]
struct Greeter {
    serving: Serving,
}

impl Node for Greeter {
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
        while let Some(request) = self.serving.next_request() {
            let request = request.map_err(node_error)?;
            let greeting = [b"hello, ".as_slice(), &request.request].concat();
            service::respond(request.id, &greeting).map_err(node_error)?;
        }
        Ok(Vec::new())
    }
}

fn node_error(error: HostError) -> NodeError {
    NodeError {
        message: error.message,
    }
}

/// Starts serving `greeting`.
fn greeter(_settings: &Settings) -> Result<Greeter, String> {
    let serving = service::serve("greeting").map_err(|error| error.message)?;
    Ok(Greeter { serving })
}

achart_sdk::compute_plugin!(greeter, id = "test.greeter", services = SERVICES);
