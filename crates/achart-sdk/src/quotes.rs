//! The last price and the daily change of many symbols at once, for a watchlist (ADR 0102).
//!
//! A source with quotes provides [`SERVICE`] at [`VERSION`], has a
//! [`catalog`](crate::catalog), and gives [`compute_plugin!`](crate::compute_plugin) a `quotes`
//! that builds a node with no ports. The host runs that node outside the graph while the app
//! shows entries of the source, on the plugin's own grants. The node takes the set of entries
//! with [`entries`] as it is built, and [`report`]s their quotes in its updates, all over one
//! connection if the server allows it.
//!
//! - **The set** names each entry by its [catalog id](crate::catalog::Entry::id), holds at most
//!   [`MAX_ENTRIES`], and comes whole each time it changes. Subscribe to what is new in it and
//!   unsubscribe from what is gone.
//! - **Report each new entry** once its first price is there, and then when it changes. The host
//!   keeps the latest answer, and drops those about entries that aren't in the set. An entry
//!   that left the set and came back is new. Report an id the source doesn't have as
//!   [`Unknown`](QuoteAnswer::Unknown), and one the server turns down as
//!   [`Refused`](QuoteAnswer::Refused), so its row doesn't wait forever.
//! - **The instance** gets the settings and the store of the plugin's catalog, so it can read the
//!   symbols and decimals the catalog stored. It can't use the bus, serve or offer commands.
//! - **The connection** goes through
//!   [`set_connection_state`](crate::host::source::set_connection_state), as a node's does. With
//!   nothing waiting, an update still comes about once a second, so the node can time its
//!   reconnect from the update's [`now`](achart_core::Context::now).
//! - **An error or a trap**, while the node is built or in an update, stops the instance and
//!   drops its quotes. The host starts a new one after 1 second, and doubles the wait at each
//!   further failure, up to 60 seconds. Handle a lost connection in the node, and return an error
//!   only for what it can't get over.
//!
//! This source quotes a fixed table. One that has a server would subscribe where this one looks
//! the prices up:
//!
//! ```
//! use achart_sdk::Settings;
//! use achart_sdk::core::{Change, Context, Input, Licence, Node, NodeError, Schema};
//! use achart_sdk::quotes::{
//!     self, EntryAnswer, Quote, QuoteAnswer, QuoteChange, QuoteSince, QuotedEntries,
//! };
//!
//! #[derive(Debug)]
//! struct Prices {
//!     entries: Option<QuotedEntries>,
//! }
//!
//! fn prices(_settings: &Settings) -> Result<Prices, String> {
//!     // Natively there's no host, so the node runs without entries.
//!     Ok(Prices { entries: quotes::entries().ok() })
//! }
//!
//! fn answer(id: &str) -> QuoteAnswer {
//!     let (price, amount) = match id {
//!         "BTC/USD" => (64_000.5, -120.5),
//!         "ETH/USD" => (3_100.0, 14.2),
//!         _ => return QuoteAnswer::Unknown,
//!     };
//!     QuoteAnswer::Quote(Quote {
//!         price,
//!         decimals: 1,
//!         change: Some(QuoteChange { amount, since: QuoteSince::DayBefore }),
//!         traded_at: None,
//!     })
//! }
//!
//! impl Node for Prices {
//!     fn inputs(&self) -> Vec<Schema> {
//!         Vec::new()
//!     }
//!
//!     fn outputs(&self) -> Vec<Schema> {
//!         Vec::new()
//!     }
//!
//!     fn update(
//!         &mut self,
//!         _context: &mut Context<'_>,
//!         _inputs: &[Input<'_>],
//!     ) -> Result<Vec<Vec<Change>>, NodeError> {
//!         let newest = self.entries.as_mut().and_then(QuotedEntries::newest);
//!         if let Some(ids) = newest {
//!             let ids = ids.map_err(|error| NodeError { message: error.message })?;
//!             let answers: Vec<EntryAnswer> =
//!                 ids.iter().map(|id| EntryAnswer::new(id, answer(id))).collect();
//!             // The table is the plugin's own, so its licence allows everything.
//!             quotes::report(Licence::default(), &answers)
//!                 .map_err(|error| NodeError { message: error.message })?;
//!         }
//!         Ok(Vec::new())
//!     }
//! }
//! # prices(&Settings::new()).unwrap();
//! # assert_eq!(answer("DOGE/USD"), QuoteAnswer::Unknown);
//! ```
//!
//! The plugin exports it with `quotes = prices`, as
//! [`compute_plugin!`](crate::compute_plugin) shows.

use achart_abi::HostRequest;
pub use achart_abi::quotes::{
    EntryAnswer, MAX_DECIMALS, MAX_ENTRIES, MAX_MESSAGE_BYTES, MAX_REPORT_ANSWERS, Quote,
    QuoteAnswer, QuoteChange, QuoteSince, SERVICE, VERSION,
};
use achart_abi::quotes::{decode_entries, encode_report};
use achart_core::Licence;

use crate::host::{HostError, abandon, finish, malformed, results, start_pending};

/// Takes the entries the app wants quoted. Call it once, in the function that builds the quotes
/// node, and keep the [`QuotedEntries`]: the host stops an instance that doesn't take them or
/// that drops this.
///
/// # Errors
///
/// Why the host refused the call: [`ErrorKind::Denied`](crate::host::ErrorKind::Denied) from
/// anything but a quotes instance, or
/// [`ErrorKind::Malformed`](crate::host::ErrorKind::Malformed) if the instance takes them already.
pub fn entries() -> Result<QuotedEntries, HostError> {
    let id = start_pending(&HostRequest::QuotedEntries, results::Kind::Subscription)?;
    Ok(QuotedEntries { id })
}

/// Reports `answers` to the host. `licence` says what the source's feed allows to be done with
/// them (ADR 0016). Each [`MAX_REPORT_ANSWERS`] answers take one host call, and an update may make
/// 16, so it can report 1,600 answers.
///
/// # Errors
///
/// [`ErrorKind::Malformed`](crate::host::ErrorKind::Malformed) if an answer breaks a rule that
/// [`QuotesError`](achart_abi::quotes::QuotesError) lists, such as a price that isn't finite, or
/// why the host refused the call, such as
/// [`ErrorKind::TooLarge`](crate::host::ErrorKind::TooLarge) past 16 calls in an update. The
/// host keeps the answers of the calls before that one.
pub fn report(licence: Licence, answers: &[EntryAnswer]) -> Result<(), HostError> {
    for part in answers.chunks(MAX_REPORT_ANSWERS) {
        let report = encode_report(licence, part).map_err(|error| malformed(error.to_string()))?;
        finish(&HostRequest::ReportQuotes { report: &report })?;
    }
    Ok(())
}

/// The entries the app wants quoted, from [`entries`].
#[must_use = "the entries arrive through it, and the host stops an instance that drops it"]
#[derive(Debug)]
pub struct QuotedEntries {
    id: u64,
}

impl QuotedEntries {
    /// The newest set that has arrived since the last call, or `None` if the set hasn't changed.
    /// It is never empty, since the host stops the instance instead.
    ///
    /// # Errors
    ///
    /// The host ended the call or sent a set that doesn't decode. No later set arrives then.
    pub fn newest(&mut self) -> Option<Result<Vec<String>, HostError>> {
        let newest = std::iter::from_fn(|| results::take_event(self.id)).last()?;
        Some(newest.and_then(|bytes| {
            decode_entries(&bytes)
                .map_err(|error| malformed(format!("couldn't decode the entries: {error}")))
        }))
    }
}

impl Drop for QuotedEntries {
    fn drop(&mut self) {
        abandon(self.id, results::Kind::Subscription);
    }
}

#[cfg(test)]
mod tests;
