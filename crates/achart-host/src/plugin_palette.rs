//! Runs a palette provider outside the graph (ADR 0075).

use achart_abi::manifest::Permission;
use achart_abi::{Response, encode_init_palette, encode_update};
use achart_core::{Context, Licence, NodeError, Rng, Timestamp};
use alloc::format;
use alloc::vec::Vec;

use crate::node::{exchange, node_error};
use crate::{NodeLink, Plugin};

/// A palette provider: an instance of a plugin outside the graph that serves `palette.search`
/// or `palette.ask` to the app (ADR 0075).
///
/// The app makes the plugin's services with
/// [`HostServices::for_palette`](crate::HostServices::for_palette), so that its serve calls
/// take only the requests the app sends with [`Bus::call_palette`](crate::Bus::call_palette),
/// and keeps its store in a [`PaletteStorage`](crate::PaletteStorage) apart from its nodes'
/// and its catalog's. [`open`](Self::open) builds the instance with `InitPalette`, and
/// [`update`](Self::update) runs it when its link [`has_results`](NodeLink::has_results): a
/// request, or the result of one of its host calls. Nothing of it reaches the graph or the
/// journal.
///
/// Any `Ask` request's licence joins the instance's received licence record when the bus
/// delivers it (ADR 0046): while the record forbids redistribution, the instance's network
/// calls are refused, and its answers carry the record.
///
/// A palette instance that traps, runs out of fuel or fails an update fails the requests it
/// hasn't answered and stops serving, and every later update fails with the same error. The
/// app drops it and opens it again the next time the palette opens.
#[derive(Debug)]
pub struct PluginPalette<P> {
    plugin: P,
    /// Fuel for each request.
    fuel: u64,
    link: NodeLink,
    rng: Rng,
    /// Whether the palette instance has had an update, so the next isn't its first.
    updated: bool,
    /// Why the palette instance failed, if it did.
    failed: Option<NodeError>,
}

impl<P: Plugin> PluginPalette<P> {
    /// Builds `plugin`'s palette instance with `settings`, giving each request `fuel`. Its
    /// updates draw from a generator seeded with `seed`. `link` is the link of the plugin's
    /// services, which must come from
    /// [`HostServices::for_palette`](crate::HostServices::for_palette).
    ///
    /// Sends `InitPalette` with `settings` and no orders grant; the plugin answers with no
    /// ports. Unlike [`PluginCatalog::open`](crate::PluginCatalog::open), a palette provider
    /// need not be a source, so this sends no probing `Init` request.
    ///
    /// # Errors
    ///
    /// That `link` isn't a palette instance's, the plugin's own error if it refuses
    /// `InitPalette`, why the request failed (a trap, a limit, or a response that breaks the
    /// ABI), or that the palette instance declared ports.
    pub fn open(
        mut plugin: P,
        settings: &[u8],
        fuel: u64,
        seed: u64,
        link: NodeLink,
    ) -> Result<Self, NodeError> {
        if !link.is_palette() {
            return Err(NodeError {
                message: "a palette instance's services come from HostServices::for_palette".into(),
            });
        }
        let request = encode_init_palette(settings).map_err(|error| node_error(&error))?;
        let read_licence = link.read_licence();
        // The instance hasn't received any request yet; received licences join through the inbox.
        read_licence.set(Some(Licence::default()));
        let (response, _spent) = exchange(&mut plugin, fuel, &request);
        read_licence.set(None);
        let outcome = match response {
            Ok(Response::Ports { inputs, outputs }) if inputs.is_empty() && outputs.is_empty() => {
                Ok(())
            }
            Ok(Response::Ports { .. }) => Err(NodeError {
                message: "a palette instance has no ports, but the plugin declared some".into(),
            }),
            Ok(Response::Error(message)) => Err(NodeError { message }),
            Ok(
                Response::Changes { .. }
                | Response::Outputs(_)
                | Response::Created(_)
                | Response::Dragged(_)
                | Response::Drawn(_)
                | Response::Bound(_)
                | Response::Fed
                | Response::SeriesDrawn(_),
            ) => Err(wrong_answer("InitPalette", "no ports")),
            Err(error) => Err(error),
        };
        if let Err(error) = outcome {
            // Close any Serve stream registered before InitPalette failed.
            link.inbox()
                .fail_all(&format!("the palette instance failed: {}", error.message));
            return Err(error);
        }
        Ok(Self {
            plugin,
            fuel,
            link,
            rng: Rng::new(seed),
            updated: false,
            failed: None,
        })
    }

    /// Whether a request or the result of a host call waits for the palette instance, so the
    /// app should [`update`](Self::update) it. A failed instance waits for nothing.
    #[must_use]
    pub fn has_work(&self) -> bool {
        self.failed.is_none() && self.link.has_results()
    }

    /// Runs the palette instance with what waits for it, at `now`, the time the host steps it
    /// at. The update carries no inputs and the results of its host calls and incoming
    /// requests. Host calls made during the update see the licence joined from every request
    /// delivered to this instance.
    ///
    /// # Errors
    ///
    /// Why the update failed: a trap, a limit, the plugin's own error, or an answer other than
    /// changes for no outputs. The instance then fails the requests it hasn't answered with
    /// that, and every later update fails with it too.
    pub fn update(&mut self, now: Timestamp) -> Result<(), NodeError> {
        if let Some(failed) = &self.failed {
            return Err(failed.clone());
        }
        let outcome = self.run(now);
        if let Err(error) = &outcome {
            self.link
                .inbox()
                .fail_all(&format!("the palette instance failed: {}", error.message));
            self.failed = Some(error.clone());
        }
        outcome
    }

    /// The permissions whose absence made the host refuse a call of the palette instance since
    /// the app's latest request reached it, each once, in the order of first refusal, as
    /// [`PluginCatalog::refused_permissions`](crate::PluginCatalog::refused_permissions) gives
    /// them for a catalog.
    ///
    /// A `Denied` answer is only the plugin's claim, so the app offers to review the plugin's
    /// grants only when this list isn't empty (ADR 0075).
    #[must_use]
    pub fn refused_permissions(&self) -> Vec<Permission> {
        self.link.inbox().refused_permissions()
    }

    /// The link of the palette instance's services.
    #[must_use]
    pub fn link(&self) -> &NodeLink {
        &self.link
    }

    fn run(&mut self, now: Timestamp) -> Result<(), NodeError> {
        let results = self.link.take_results();
        let mut context = Context::new(now, &mut self.rng, !self.updated);
        let request =
            encode_update(&mut context, &[], &results).map_err(|error| node_error(&error))?;
        let read_licence = self.link.read_licence();
        // `HostServices::held_licence` combines this with `inbox.received_licence()`.
        read_licence.set(Some(Licence::default()));
        let (response, _spent) = {
            let _step = self.link.enter_step(now);
            exchange(&mut self.plugin, self.fuel, &request)
        };
        read_licence.set(None);
        match response? {
            Response::Changes { outputs, rng, .. } if outputs.is_empty() => {
                self.rng = rng;
                self.updated = true;
                Ok(())
            }
            Response::Changes { .. } => Err(NodeError {
                message: "a palette instance has no outputs, but the plugin answered with changes"
                    .into(),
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

fn wrong_answer(request: &str, expected: &str) -> NodeError {
    NodeError {
        message: format!("the plugin answered {request} with something other than {expected}"),
    }
}

#[cfg(test)]
mod tests;
