//! The port tags the host knows (ADR 0031).
//!
//! A [`Schema`](achart_core::Schema)'s tags say what kind of port it is beyond its columns. A
//! plugin declares them in its Ports response. The host keeps an output's tag only if the
//! plugin's grants allow it, and fails a plugin that declares a tag not listed here.

/// Orders a strategy writes for a broker, on paper or live. An output gets it with the `orders`
/// permission, and a broker's orders input needs it.
pub const ORDERS: &str = "orders";

/// Orders that may go to a live broker. An output gets it with `orders: live`. A live broker's
/// orders input needs it, and the host gates that input until the user arms the broker.
pub const LIVE_ORDERS: &str = "orders-live";

/// Orders the user places by hand, for a broker on paper (ADR 0105). A broker's input for them
/// needs it. Only the host's own node has it: the host drops it from every plugin's output,
/// whatever the plugin was granted, so no plugin can place an order in the user's name.
pub const ORDERS_BY_HAND: &str = "orders-by-hand";

/// Orders the user places by hand, for a broker that trades for real, as [`ORDERS_BY_HAND`] is for
/// one on paper. The host's node for a paper broker doesn't have it, so it can't feed a live one.
/// The input of a plugin that can reach the network needs this one, whichever of the two it
/// declares.
pub const LIVE_ORDERS_BY_HAND: &str = "orders-by-hand-live";
