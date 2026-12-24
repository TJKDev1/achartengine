//! Orders a panel asks for in the user's name (ADR 0105).
//!
//! A panel asks when the user presses its button, and hears what became of it in its node's next
//! updates:
//!
//! ```
//! use achart_sdk::host::HostError;
//! use achart_sdk::host::order::{NewOrder, OrderAsk, OrderCall, OrderNews, ask_order};
//!
//! #[derive(Default)]
//! struct Ticket {
//!     orders: Vec<OrderCall>,
//!     line: String,
//! }
//!
//! impl Ticket {
//!     /// The Buy button acted, in an Input. A refusal says why, such as that no broker is there.
//!     fn buy(&mut self, quantity: f64) -> Result<(), HostError> {
//!         let ask = OrderAsk::Place(NewOrder::market(quantity));
//!         self.orders.push(ask_order(ask, None)?);
//!         Ok(())
//!     }
//!
//!     /// Each update of the node brings the news.
//!     fn hear(&mut self) {
//!         for order in &mut self.orders {
//!             while let Some(news) = order.next_news() {
//!                 self.line = match news {
//!                     Ok(OrderNews::Asking) => "Asking you first".into(),
//!                     Ok(OrderNews::Sent(_)) => "On its way".into(),
//!                     Ok(OrderNews::Answered(_)) => "The broker has it".into(),
//!                     Ok(OrderNews::Unknown(_)) => "No answer from the broker".into(),
//!                     Ok(OrderNews::NotSent(why)) => format!("Not sent: {why}"),
//!                     Ok(OrderNews::AlreadyEnded) => "It had ended already".into(),
//!                     Err(error) => error.message,
//!                 };
//!             }
//!         }
//!         self.orders.retain(|order| !order.has_ended());
//!     }
//! }
//! # let _ = (Ticket::buy, Ticket::hear);
//! ```

use achart_abi::orders::not_sent as words;
pub use achart_abi::orders::{NewOrder, OrderAsk, OrderName, OrderNews};
use achart_abi::{CallValue as _, HostError, HostRequest};
use achart_draw::Rect;

use super::{abandon, malformed, results, start_pending, value};

/// The words that say why an order wasn't sent, in [`OrderNews::NotSent`].
pub mod not_sent {
    pub use super::words::*;
}

/// Asks for an order in the user's name, at the broker the user connected the panel to. It needs
/// the `orders` permission.
///
/// The host takes one for each press of the primary button, each finger and each key, from the
/// event in which it goes down to the one in which it comes up. A held key's repeats belong to no
/// press. `anchor` is where the control is, in the panel's own pixels, so the app can draw a
/// question about a stop beside it.
///
/// # Errors
///
/// The host's refusal: [`ErrorKind::Denied`](super::ErrorKind::Denied) without the permission,
/// without a press or with one that has had its order, and while no broker is connected,
/// [`ErrorKind::Malformed`](super::ErrorKind::Malformed) for a size of 0 or a number that isn't
/// finite, and [`ErrorKind::Failed`](super::ErrorKind::Failed) if the app takes no orders from
/// panels.
pub fn ask_order(ask: OrderAsk, anchor: Option<Rect>) -> Result<OrderCall, HostError> {
    let id = start_pending(&HostRequest::AskOrder { ask, anchor }, results::Kind::Order)?;
    Ok(OrderCall { id, ended: false })
}

/// Whether the user has connected the panel to a broker, to grey its buttons if not. It needs no
/// permission. The host asks the panel for a View when it changes.
///
/// # Errors
///
/// The host's refusal: [`ErrorKind::Denied`](super::ErrorKind::Denied) outside a panel's messages,
/// as in a node's update.
pub fn can_order() -> Result<bool, HostError> {
    value(&HostRequest::CanOrder)
}

/// Something the panel asked for with [`ask_order`], and the news about it. Dropping it stops the
/// news, and the order goes on.
#[must_use = "the news arrive through it"]
#[derive(Debug)]
pub struct OrderCall {
    id: u64,
    /// Whether [`next_news`](Self::next_news) has returned the last.
    ended: bool,
}

impl OrderCall {
    /// The oldest news that has arrived and hasn't been read, or `None` if there's none now. After
    /// the [last](OrderNews::is_last), or a failure, it returns `None` for good.
    pub fn next_news(&mut self) -> Option<Result<OrderNews, HostError>> {
        if self.ended {
            return None;
        }
        let news = results::take_event(self.id)?.and_then(|bytes| {
            OrderNews::decode(&bytes)
                .map_err(|error| malformed(format!("couldn't decode the news: {error}")))
        });
        if news.as_ref().map_or(true, OrderNews::is_last) {
            self.ended = true;
            // For news that didn't decode, so the host sends no more. Otherwise it has ended.
            abandon(self.id, results::Kind::Order);
        }
        Some(news)
    }

    /// Whether the last news has been read.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.ended
    }
}

impl Drop for OrderCall {
    fn drop(&mut self) {
        abandon(self.id, results::Kind::Order);
    }
}
