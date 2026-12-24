//! The words that a broker writes in the `reason` column of its fills (ADR 0105).
//!
//! A reader that doesn't know a word says only what happened, such as "Refused", so a broker may
//! have words of its own.

/// Refused: its time was over, or it was placed too long ago, by the time the broker could act on
/// it.
pub const LATE: &str = "late";
/// Refused: its numbers make no order, or the broker can't do what it asks.
pub const INVALID: &str = "invalid";
/// Refused: it is smaller than the smallest order of its market.
pub const TOO_SMALL: &str = "too-small";
/// Refused: it is larger than the broker or its market takes.
pub const TOO_LARGE: &str = "too-large";
/// Refused: the account has no cash for it.
pub const NO_CASH: &str = "no-cash";
/// Refused or ended: nothing is there for it to close that no other order claims.
pub const NOTHING_FREE: &str = "nothing-free";
/// Refused: the broker has no price to judge it by.
pub const NO_PRICE: &str = "no-price";
/// Refused: too many orders rest already.
pub const TOO_MANY: &str = "too-many";
/// Refused: the order it names no longer rests.
pub const GONE: &str = "gone";
/// Refused: the order it was to replace has already filled as much as it asks for.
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
/// Ended: another order took its place.
pub const REPLACED: &str = "replaced";
/// Ended: its time was over.
pub const EXPIRED: &str = "expired";
/// Ended: it was a target whose stop sold what both would have closed, or the other way round.
pub const PARTNER_FILLED: &str = "partner-filled";
/// Ended: the position it would have closed reached zero or changed side.
pub const FLAT: &str = "flat";
/// Ended: the strategy or the account started over.
pub const RESET: &str = "reset";
