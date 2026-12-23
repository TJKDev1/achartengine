//! Runs a source's quotes outside the graph (ADR 0102).

use achart_abi::quotes::encode_entries;
use achart_abi::{ConnectionState, encode_init_quotes};
use achart_core::{NodeError, Timestamp};
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use crate::node::node_error;
use crate::portless::Portless;
use crate::quote_board::Quoted;
use crate::{NodeLink, Plugin};

/// A source's quotes: an instance of the plugin outside the graph that gives the last price and
/// the daily change of a set of its catalog's entries, by the `source.quotes` contract (ADR 0102).
///
/// The app makes the plugin's services with
/// [`HostServices::for_quotes`](crate::HostServices::for_quotes), builds the instance with
/// [`open`](Self::open), and gives it the whole set with [`ask`](Self::ask) each time it
/// changes. [`update`](Self::update) runs it, when it [`has_work`](Self::has_work) and now and
/// then without, so it can time a reconnect. [`quoted`](Self::quoted) reads its answers.
///
/// An instance that traps, runs out of fuel or fails an update stops, and every later call
/// fails with the same error. The app drops it, which closes its connections, and opens another
/// after a wait.
#[derive(Debug)]
pub struct PluginQuotes<P> {
    instance: Portless<P>,
}

impl<P: Plugin> PluginQuotes<P> {
    /// Builds `plugin`'s quotes instance with `settings`, giving each request `fuel`. Its
    /// updates draw from a generator seeded with `seed`. `link` is the link of the plugin's
    /// services.
    ///
    /// # Errors
    ///
    /// That `link` isn't a quotes instance's, the plugin's own error if it refuses
    /// `InitQuotes`, why the request failed (a trap, a limit, or a response that breaks the
    /// ABI), that the instance declared ports, or that it didn't take the entries to quote.
    pub fn open(
        plugin: P,
        settings: &[u8],
        fuel: u64,
        seed: u64,
        link: NodeLink,
    ) -> Result<Self, NodeError> {
        if !link.is_quotes() {
            return Err(NodeError {
                message: "a quotes instance's services come from HostServices::for_quotes".into(),
            });
        }
        let request = encode_init_quotes(settings).map_err(|error| node_error(&error))?;
        let instance = Portless::open(plugin, ("InitQuotes", &request), fuel, seed, link)?;
        let quotes = Self { instance };
        quotes.entries_call()?;
        Ok(quotes)
    }

    /// Makes `entries`, catalog ids, the set to quote. The instance gets it in its next update.
    /// The answers for entries that stay in the set are kept, and the others go.
    ///
    /// # Errors
    ///
    /// That the set breaks a rule that
    /// [`QuotesError`](achart_abi::quotes::QuotesError) lists, such as holding more than
    /// [`MAX_ENTRIES`](achart_abi::quotes::MAX_ENTRIES), or that the instance no longer takes
    /// sets. The set before then stays.
    pub fn ask(&mut self, entries: &BTreeSet<String>) -> Result<(), NodeError> {
        let ids: Vec<&String> = entries.iter().collect();
        let set = encode_entries(&ids).map_err(|error| node_error(&error))?;
        let call = self.entries_call()?;
        self.link()
            .inbox()
            .push_from_app(call, &set)
            .map_err(|_ended| no_entries_call())?;
        self.link().quote_board().borrow_mut().ask(entries);
        Ok(())
    }

    /// Whether a set or the result of a host call waits for the instance, so the app should
    /// [`update`](Self::update) it. One that failed waits for nothing.
    #[must_use]
    pub fn has_work(&self) -> bool {
        self.instance.has_work()
    }

    /// Runs the instance with what waits for it, at `now`, the time the host steps it at.
    ///
    /// # Errors
    ///
    /// Why the update failed: a trap, a limit, the plugin's own error, an answer other than
    /// changes for no outputs, or that the instance gave up its call for the entries. Every
    /// later update then fails too.
    pub fn update(&mut self, now: Timestamp) -> Result<(), NodeError> {
        self.link().quote_board().borrow_mut().start_update();
        self.instance.update(now)?;
        self.entries_call().map(|_call| ())
    }

    /// The instance's latest answer for the entry `id`, or `None` if it has given none since
    /// the entry came into the set, or if the entry isn't in it.
    #[must_use]
    pub fn quoted(&self, id: &str) -> Option<Quoted> {
        self.link().quote_board().borrow().answer(id)
    }

    /// Whether an answer changed since the last call, so the app should draw again.
    #[must_use]
    pub fn take_changed(&self) -> bool {
        self.link().quote_board().borrow_mut().take_changed()
    }

    /// How the instance's connection stands, as it last reported it.
    #[must_use]
    pub fn connection(&self) -> Option<ConnectionState> {
        self.link().connection()
    }

    /// The link of the instance's services.
    #[must_use]
    pub fn link(&self) -> &NodeLink {
        self.instance.link()
    }

    /// The id of the call the instance takes its entries with, if it hasn't given it up.
    fn entries_call(&self) -> Result<u64, NodeError> {
        let call = self.link().quote_board().borrow().call;
        call.filter(|&call| self.link().inbox().is_serving(call))
            .ok_or_else(no_entries_call)
    }
}

fn no_entries_call() -> NodeError {
    NodeError {
        message: "the quotes instance doesn't take the entries to quote".into(),
    }
}

#[cfg(test)]
mod tests;
