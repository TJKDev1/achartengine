//! The words that a broker writes in the `reason` column of its fills (ADR 0105).
//!
//! What a row with a reason says follows from its other columns:
//!
//! - If its `quantity` or its `remaining` isn't 0, the order was cut down. The first row after the
//!   cut says so, once. A row that ends the order without a fill gives the reason for that instead.
//! - If both are 0, the order is over. It was refused if this is its first row, and ended
//!   otherwise. So a reader that doesn't know a word can still say what happened, such as
//!   "Refused", and a broker may have words of its own.
//! - A stop or a target that the broker makes is never refused, so its first row can say that it
//!   ended. Its `id` is 2^32 or more and its `of` is its own time, `order`. A replacement of such
//!   an order has its id too, but an earlier `of`, and it can be refused.
//!
//! If more than one word is true, these go first, in this order: [`EXPIRED`], [`PARTNER_FILLED`],
//! [`FLAT`], [`NOTHING_FREE`].

/// Refused: it came too late for the broker to act on, such as one placed by hand more than 10
/// seconds ago, or it was to replace an order and its own time is over. That order stays. Any other
/// order whose time is over ends as [`EXPIRED`].
pub const LATE: &str = "late";
/// Refused: its numbers make no order, or the broker can't do what it asks. An order that it was to
/// replace stays.
pub const INVALID: &str = "invalid";
/// Refused: it is smaller than the smallest order of its market.
pub const TOO_SMALL: &str = "too-small";
/// Refused: it is larger than the broker or its market takes.
pub const TOO_LARGE: &str = "too-large";
/// Refused: the account has no cash for it.
pub const NO_CASH: &str = "no-cash";
/// Refused or ended: nothing is there for it to close that no other order claims. It was refused if
/// this is its first row, and an order that it was to replace stays.
pub const NOTHING_FREE: &str = "nothing-free";
/// Refused: the broker has no price to judge it by.
pub const NO_PRICE: &str = "no-price";
/// Refused: too many orders rest already.
pub const TOO_MANY: &str = "too-many";
/// Refused: the order it was to replace has ended, which may be because it filled whole.
pub const GONE: &str = "gone";
/// Refused: the order it was to replace still rests, and has already filled as much as it asks for.
/// An old order that opens ends too, as [`REPLACED`]. One that closes stays.
pub const ALREADY_FILLED: &str = "already-filled";
/// Refused: the saved account can't be read, or is newer than the broker.
pub const NO_ACCOUNT: &str = "no-account";
/// Refused: another node has the account.
pub const IN_USE: &str = "in-use";
/// Refused: the exchange refused it, and `message` may have its words.
pub const EXCHANGE: &str = "exchange";

/// Cut down to what the cash is enough for.
pub const CUT_TO_CASH: &str = "cut-to-cash";
/// Cut down to what is there for it to close.
pub const CUT_TO_FREE: &str = "cut-to-free";

/// Ended: a row cancelled it.
pub const CANCELLED: &str = "cancelled";
/// Ended: another order took its place, or was to and asked for no more than had filled. That row
/// is then refused as [`ALREADY_FILLED`].
pub const REPLACED: &str = "replaced";
/// Ended: its time was over, whatever else happened to it then, unless a row replaced it. A new
/// order whose time is over says so in its first row.
pub const EXPIRED: &str = "expired";
/// Ended: it was a target whose stop sold what both would have closed, or the other way round.
pub const PARTNER_FILLED: &str = "partner-filled";
/// Ended: it rested, and the position it would have closed reached zero or changed side. A closing
/// order that never rested is refused as [`NOTHING_FREE`] then. A stop or a target that the broker
/// makes rests from the start, since no row asks for it.
pub const FLAT: &str = "flat";
/// Ended: the strategy or the account started over, and this order could have opened a position.
///
/// The strategy started over if its rows arrive as a reset while the broker isn't starting over
/// itself (`Context::starting_over`). The reset is empty if the user has switched the strategy off,
/// or did before. The strategy's stops, targets and other closing orders stay, since they protect a
/// position, and so does every order placed by hand.
pub const RESET: &str = "reset";
