//! Orders a panel requests in the user's name (ADR 0105).
//!
//! A panel requests one when the user presses its button, and hears what became of it in its node's
//! next updates. A new order can wait for its broker for up to 10 seconds before the first news, so
//! draw something as soon as it is requested:
//!
//! ```
//! use achart_sdk::host::HostError;
//! use achart_sdk::host::order::{
//!     NewOrder, OrderCall, OrderNews, OrderRequest, can_order, not_sent, request_order,
//! };
//!
//! #[derive(Default)]
//! struct Ticket {
//!     orders: Vec<OrderCall>,
//!     line: String,
//! }
//!
//! impl Ticket {
//!     /// In a View: whether to grey the Buy button. The host asks for a View when it changes.
//!     fn is_grey(&self) -> bool {
//!         !can_order().unwrap_or(false)
//!     }
//!
//!     /// In an Input: the Buy button acted.
//!     fn buy(&mut self, quantity: f64) {
//!         let buy = OrderRequest::Place(NewOrder::market(quantity));
//!         self.line = match request_order(buy, None) {
//!             Ok(order) => {
//!                 self.orders.push(order);
//!                 "On its way".into()
//!             }
//!             Err(HostError { message, .. }) => message,
//!         };
//!     }
//!
//!     /// In each update of the node, which brings the news.
//!     fn hear(&mut self) {
//!         for order in &mut self.orders {
//!             while let Some(news) = order.next_news() {
//!                 self.line = match news {
//!                     Ok(OrderNews::Asking) => "Remove the stop? Answer beside it".into(),
//!                     Ok(OrderNews::Sent(_)) => "On its way".into(),
//!                     // It may have refused the order: its `hand_fills` say what it did. After a
//!                     // cancel this means that nothing rests.
//!                     Ok(OrderNews::Answered(_)) => "The broker answered".into(),
//!                     Ok(OrderNews::Unknown(_)) => "No answer from the broker".into(),
//!                     Ok(OrderNews::NotSent(why)) => match why.as_str() {
//!                         not_sent::LATE => "The broker wasn't ready in time".into(),
//!                         not_sent::NOTHING_HELD => "There is nothing to close".into(),
//!                         _ => "Not sent".into(),
//!                     },
//!                     Ok(OrderNews::AlreadyEnded) => "It had ended already".into(),
//!                     Err(error) => error.message,
//!                 };
//!             }
//!         }
//!         self.orders.retain(|order| !order.has_ended());
//!     }
//! }
//! # let _ = (Ticket::is_grey, Ticket::buy, Ticket::hear);
//! ```

use achart_abi::orders::{EncodedOrder, not_sent as words};
pub use achart_abi::orders::{NewOrder, OrderName, OrderNews, OrderRequest};
use achart_abi::{CallValue as _, HostError, HostRequest};
use achart_draw::Rect;

use super::{abandon, malformed, results, start_pending, value};

/// The words that say why an order wasn't sent, in [`OrderNews::NotSent`].
pub mod not_sent {
    pub use super::words::*;
}

/// Requests an order in the user's name, at the broker the user connected the panel to. It needs
/// the `orders` permission.
///
/// The host takes one for each press of the primary button, each finger and each key, from the
/// event in which it goes down to the one in which it comes up, a drag included. A held key's
/// repeats can't request anything, and neither can a modifier key. A press that may only have
/// brought the window to the front has none, since the window has to be active for a moment before
/// it. The panel gets its events all the same. The request uses up its press,
/// also if no broker is connected, and a press loses its request when the pointer leaves the panel
/// without a drag, the panel loses the focus, or the user connects it to another broker.
///
/// `anchor` is where the control is, in the panel's own pixels, so the app can draw a question
/// about a stop beside it.
///
/// # Errors
///
/// The host's refusal: [`ErrorKind::Denied`](super::ErrorKind::Denied) without the permission,
/// without a press or with one that has used its request, and while no broker is connected,
/// [`ErrorKind::Malformed`](super::ErrorKind::Malformed) for a size of 0 or a number that isn't
/// finite, and [`ErrorKind::Failed`](super::ErrorKind::Failed) if the app takes no orders from
/// panels.
pub fn request_order(request: OrderRequest, anchor: Option<Rect>) -> Result<OrderCall, HostError> {
    let id = start_pending(
        &HostRequest::RequestOrder(EncodedOrder::new(request, anchor)),
        NEWS,
    )?;
    Ok(OrderCall { id, ended: false })
}

/// Whether a request can reach a broker: the plugin has the `orders` permission, and the user has
/// connected the panel to one. Grey the buttons if not. The host asks the panel for a View when it
/// changes.
///
/// It doesn't say whether the broker is ready. A panel learns that from [`OrderNews::NotSent`].
///
/// # Errors
///
/// The host's refusal: [`ErrorKind::Denied`](super::ErrorKind::Denied) outside a panel's messages,
/// as in a node's update.
pub fn can_order() -> Result<bool, HostError> {
    value(&HostRequest::CanOrder)
}

/// The news of an order, which a failure or the last of them ends.
const NEWS: results::Kind = results::Kind::Stream(|outcome| {
    outcome.as_ref().map_or(true, |bytes| {
        OrderNews::decode(bytes).is_ok_and(|news| news.is_last())
    })
});

/// Something the panel requested with [`request_order`], and the news about it. Dropping it stops
/// the news, and the order goes on.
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
            abandon(self.id, NEWS);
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
        abandon(self.id, NEWS);
    }
}
