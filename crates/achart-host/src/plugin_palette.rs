//! Runs a palette provider outside the graph (ADR 0075).

use achart_abi::encode_init_palette;
use achart_abi::manifest::Permission;
use achart_core::{NodeError, Timestamp};
use alloc::vec::Vec;

use crate::node::node_error;
use crate::portless::Portless;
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
    instance: Portless<P>,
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
        plugin: P,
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
        let instance = Portless::open(plugin, ("InitPalette", &request), fuel, seed, link)?;
        Ok(Self { instance })
    }

    /// Whether a request or the result of a host call waits for the palette instance, so the
    /// app should [`update`](Self::update) it. A failed instance waits for nothing.
    #[must_use]
    pub fn has_work(&self) -> bool {
        self.instance.has_work()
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
        self.instance.update(now)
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
        self.link().inbox().refused_permissions()
    }

    /// The link of the palette instance's services.
    #[must_use]
    pub fn link(&self) -> &NodeLink {
        self.instance.link()
    }
}

#[cfg(test)]
mod tests;
