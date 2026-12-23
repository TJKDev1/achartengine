//! A plugin instance outside the graph, with no ports: a source's catalog (ADR 0067), its quotes
//! (ADR 0102) or a palette provider (ADR 0075).

use achart_abi::{Response, encode_update};
use achart_core::{Context, Licence, NodeError, Rng, Timestamp};
use alloc::format;

use crate::node::{exchange, node_error};
use crate::{NodeLink, Plugin, StopReason};

/// The instance, which gets updates with no inputs and answers them with no outputs.
#[derive(Debug)]
pub(crate) struct Portless<P> {
    pub(crate) plugin: P,
    /// Fuel for each request.
    fuel: u64,
    link: NodeLink,
    rng: Rng,
    /// Whether the instance has had an update, so the next isn't its first.
    updated: bool,
    /// Why the instance failed, if it did.
    failed: Option<NodeError>,
}

impl<P: Plugin> Portless<P> {
    /// Sets `plugin` up with `request`, the encoded Init request `request_name`, giving each
    /// request `fuel`. Its updates draw from a generator seeded with `seed`.
    ///
    /// # Errors
    ///
    /// The plugin's own error, why the request failed (a trap, a limit, or a response that
    /// breaks the ABI), or that the plugin declared ports.
    pub(crate) fn open(
        mut plugin: P,
        (request_name, request): (&str, &[u8]),
        fuel: u64,
        seed: u64,
        link: NodeLink,
    ) -> Result<Self, NodeError> {
        let read_licence = link.read_licence();
        // The instance has read no rows, so it may send what it holds anywhere.
        read_licence.set(Some(Licence::default()));
        let (response, _spent) = exchange(&mut plugin, link.stop_record(), fuel, request);
        read_licence.set(None);
        let mut instance = Self {
            plugin,
            fuel,
            link,
            rng: Rng::new(seed),
            updated: false,
            failed: None,
        };
        let outcome = response
            .and_then(|response| check_no_ports(response, request_name, instance.link.kind_name()));
        // A stream the plugin opened before it failed gets nothing more.
        instance.note_failure(outcome)?;
        Ok(instance)
    }

    /// Whether a request or the result of a host call waits for the instance. One that failed
    /// waits for nothing.
    pub(crate) fn has_work(&self) -> bool {
        self.failed.is_none() && self.link.has_results()
    }

    /// Runs the instance at `now` with what waits for it.
    ///
    /// # Errors
    ///
    /// Why the update failed: a trap, a limit, the plugin's own error, or an answer other than
    /// changes for no outputs. The instance then fails the requests it hasn't answered with
    /// that, and every later update fails with it too.
    pub(crate) fn update(&mut self, now: Timestamp) -> Result<(), NodeError> {
        if let Some(failed) = &self.failed {
            return Err(failed.clone());
        }
        let outcome = self.run(now);
        self.note_failure(outcome)
    }

    /// The link of the instance's services.
    pub(crate) fn link(&self) -> &NodeLink {
        &self.link
    }

    /// Ends the instance's streams and requests if `outcome` is a failure, and passes it on.
    fn note_failure(&mut self, outcome: Result<(), NodeError>) -> Result<(), NodeError> {
        if let Err(error) = &outcome {
            // The plugin's own error stops the instance too, where nothing noted a reason yet.
            self.link.stop_record().note(StopReason::Crashed);
            let kind = self.link.kind_name();
            self.link
                .inbox()
                .fail_all(&format!("the {kind} failed: {}", error.message));
            self.failed = Some(error.clone());
        }
        outcome
    }

    fn run(&mut self, now: Timestamp) -> Result<(), NodeError> {
        let results = self.link.take_results();
        let mut context = Context::new(now, &mut self.rng, !self.updated);
        let request =
            encode_update(&mut context, &[], &results).map_err(|error| node_error(&error))?;
        let read_licence = self.link.read_licence();
        // `HostServices::held_licence` combines this with the licence of what a palette
        // instance received.
        read_licence.set(Some(Licence::default()));
        let (response, _spent) = {
            let _step = self.link.enter_step(now);
            exchange(
                &mut self.plugin,
                self.link.stop_record(),
                self.fuel,
                &request,
            )
        };
        read_licence.set(None);
        match response? {
            Response::Changes { outputs, rng, .. } if outputs.is_empty() => {
                self.rng = rng;
                self.updated = true;
                Ok(())
            }
            Response::Changes { .. } => Err(NodeError {
                message: format!(
                    "a {} has no outputs, but the plugin answered with changes",
                    self.link.kind_name()
                ),
            }),
            Response::Error(message) => Err(NodeError { message }),
            Response::Ports { .. }
            | Response::Outputs(_)
            | Response::Created(_)
            | Response::Dragged(_)
            | Response::Drawn(_)
            | Response::Bound(_)
            | Response::Fed
            | Response::SeriesDrawn(_) => Err(wrong_answer("Update", "changes")),
        }
    }
}

/// Checks that an instance of `kind` answered the Init request `request_name` with no ports.
fn check_no_ports(response: Response, request_name: &str, kind: &str) -> Result<(), NodeError> {
    match response {
        Response::Ports { inputs, outputs } if inputs.is_empty() && outputs.is_empty() => Ok(()),
        Response::Ports { .. } => Err(NodeError {
            message: format!("a {kind} has no ports, but the plugin declared some"),
        }),
        Response::Error(message) => Err(NodeError { message }),
        Response::Changes { .. }
        | Response::Outputs(_)
        | Response::Created(_)
        | Response::Dragged(_)
        | Response::Drawn(_)
        | Response::Bound(_)
        | Response::Fed
        | Response::SeriesDrawn(_) => Err(wrong_answer(request_name, "no ports")),
    }
}

pub(crate) fn wrong_answer(request: &str, expected: &str) -> NodeError {
    NodeError {
        message: format!("the plugin answered {request} with something other than {expected}"),
    }
}
