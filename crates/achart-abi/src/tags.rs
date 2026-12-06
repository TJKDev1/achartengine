//! The port tags the host knows (ADR 0031).
//!
//! A [`Schema`](achart_core::Schema)'s tags say what kind of port it is beyond its columns. A
//! plugin declares them in its Ports response, and the host keeps an output's tag only if the
//! plugin's grants allow it, and fails a plugin that declares a tag not listed here.

/// Orders a strategy writes for a broker, on paper or live. An output gets it with the `orders`
/// permission, and a broker's orders input needs it.
pub const ORDERS: &str = "orders";

/// Orders that may go to a live broker. An output gets it with `orders: live`, and a live
/// broker's orders input needs it, which also gates the input until the user arms the broker.
pub const LIVE_ORDERS: &str = "orders-live";
