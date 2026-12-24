use std::fmt;

/// Why an order placed by hand can't be placed, or wasn't sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HandOrderError {
    /// The graph has no such node.
    NoSuchBroker,
    /// The node takes no orders by hand: it isn't a broker, or one without the ports for them.
    TakesNone,
    /// The broker trades for real. An order for it needs the host's screen, which there isn't yet.
    Live,
    /// Something other than the host's node feeds the broker's input for orders by hand.
    InputTaken,
    /// The broker's input for orders by hand asks for a column the host doesn't write.
    OtherColumns,
    /// The broker has no node of the host's yet:
    /// [`Host::connect_hand_orders`](crate::Host::connect_hand_orders) adds it.
    NotConnected,
    /// The host's node feeds something besides its broker, which would get the user's orders too.
    FeedsOthers,
    /// The broker hasn't run yet, as while its bars haven't come, it hasn't read its account, or
    /// the orders that rest at it can't be read. To close a position, it also has to have said once
    /// what it holds.
    NotReady,
    /// The size or a price isn't a finite number.
    NotANumber,
    /// The size is 0.
    NoSize,
    /// The stop or the target is on the wrong side of the order's own price.
    WrongSide,
    /// A closing order can't have a stop-loss.
    StopLossOnClosing,
    /// A closing order can have a target only if it is a stop.
    TargetOnClosing,
    /// No such order rests at the broker: it has ended, or there never was one.
    UnknownOrder,
    /// The order is a strategy's, which would place its own again. It can only be cancelled.
    StrategyOrder,
    /// The order protects the position, so the user has to be asked before it is cancelled:
    /// [`Host::remove_stop`](crate::Host::remove_stop).
    CancelsStop,
    /// The order protects the position and the one to take its place wouldn't, or not as well, so
    /// the user has to be asked first. A stop may grow, live longer and come closer to the market.
    /// The app may also move it further away, and a panel may not.
    ReplacesStop,
    /// The account holds nothing, so there is nothing to close.
    NothingHeld,
    /// The host can't be sure how much there is to close, since another order may still change it:
    /// one by hand that waits or has no answer yet, or one at the market that hasn't filled.
    PositionUnsure,
    /// The broker doesn't say what the account holds, so the host can't close it.
    PositionNotTold,
    /// Too many orders wait for this broker already. For a panel's request it can also be that the
    /// panel has too many of its own, or that a question about a stop is open which has to be
    /// answered first: one about the same order, or another one of that panel.
    TooManyWaiting,
    /// The order couldn't go out in time, and one that comes late is dangerous. The broker wasn't
    /// ready, or the app didn't carry out a panel's request.
    TooLate,
    /// The broker was removed, or its workspace closed, before the order went out.
    BrokerGone,
    /// The broker or what feeds it was changed before the order went out, so it might have reached
    /// another account or market. Only a change of the broker itself ends a cancel.
    BrokerChanged,
    /// A panel requested it, and the panel's [connection](crate::Host::connect_panel_to_broker) to
    /// the broker ended before it went out.
    PanelDisconnected,
    /// The question about the stop [isn't open](crate::Host::is_stop_question_open) any more: it
    /// was answered, or the stop has changed or ended.
    QuestionOver,
}

impl fmt::Display for HandOrderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoSuchBroker => "there is no such broker",
            Self::TakesNone => "the broker takes no orders by hand",
            Self::Live => "the broker trades for real, which orders by hand can't do yet",
            Self::InputTaken => "something else feeds the broker's input for orders by hand",
            Self::OtherColumns => "the broker asks for more than an order by hand has",
            Self::NotConnected => "the broker isn't set up for orders by hand",
            Self::FeedsOthers => "the orders by hand would reach more than this broker",
            Self::NotReady => "the broker isn't running yet",
            Self::NotANumber => "the size and the prices have to be numbers",
            Self::NoSize => "the order has no size",
            Self::WrongSide => "the stop or the target is on the wrong side of the order's price",
            Self::StopLossOnClosing => "an order that closes a position can't have a stop-loss",
            Self::TargetOnClosing => {
                "an order that closes a position can have a target only if it is a stop"
            }
            Self::UnknownOrder => "no such order rests at the broker",
            Self::StrategyOrder => "a strategy's order can only be cancelled",
            Self::CancelsStop => "the order is a stop that protects the position",
            Self::ReplacesStop => {
                "the order is a stop, and the new one would protect the position less"
            }
            Self::NothingHeld => "there is no position to close",
            Self::PositionUnsure => "another order may still change the position",
            Self::PositionNotTold => "the broker doesn't say what the account holds",
            Self::TooManyWaiting => "too many orders wait for the broker",
            Self::TooLate => "the order couldn't go out in time",
            Self::BrokerGone => "the broker is gone",
            Self::BrokerChanged => "the broker was changed before the order went out",
            Self::PanelDisconnected => "the panel was disconnected before the order went out",
            Self::QuestionOver => "the question about the stop is over",
        })
    }
}

impl std::error::Error for HandOrderError {}
