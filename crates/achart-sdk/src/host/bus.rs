//! The bus that plugins and the app publish and subscribe on, which needs the `bus`
//! permission for each topic (DESIGN §6.4, ADR 0029).
//!
//! A message is MessagePack bytes in the layout its topic defines, such as an [`Alert`] on
//! [`ALERT`]. A message a plugin publishes reaches the topic's subscribers after the step, so
//! a node that subscribes gets it in a later update, as a result of its subscribe call. The
//! host wakes the node then.
//!
//! A message carries the licence of the rows its publisher had read. Once a node receives one
//! whose licence forbids redistribution, the host refuses its network calls, as if it had read
//! those rows itself.
//!
//! The engine's topics each have a message type that implements [`TopicMessage`], such as
//! [`Crosshair`] on [`CROSSHAIR`], [`SymbolChange`] on [`SYMBOL`] and [`Selection`] on
//! [`SELECTION`], the topics charts and panels share (ADR 0052). [`publish_message`] encodes one and publishes it on its topic, and
//! [`subscribe_to`] decodes each message of the topic as it arrives.
//!
//! A sink that tells the user when a row arrives:
//!
//! ```
//! use achart_sdk::core::Timestamp;
//! use achart_sdk::host::bus::{self, Alert};
//!
//! fn tell(time: Timestamp, text: &str) {
//!     let alert = Alert { time, text: text.into() };
//!     // Without the permission, or natively, the alert goes nowhere.
//!     let _refused = bus::publish_alert(&alert);
//! }
//! # tell(Timestamp(0), "BTC crossed 100,000");
//! ```

use core::marker::PhantomData;

pub use achart_abi::bus::{
    ALERT, Alert, CROSSHAIR, Crosshair, CrosshairAt, SELECTION, SYMBOL, Selected, Selection,
    SymbolChange, TopicMessage,
};
use achart_abi::{CallValue, HostRequest};

use super::{ErrorKind, HostError, abandon, finish, malformed, results, start_pending};

/// Publishes `message` on `topic`.
///
/// # Errors
///
/// Why the host refused the call: [`ErrorKind::Denied`] without the permission to publish on
/// `topic`, or [`ErrorKind::TooLarge`] if the bus is full until its next delivery.
pub fn publish(topic: &str, message: &[u8]) -> Result<(), HostError> {
    finish(&HostRequest::Publish { topic, message })
}

/// Publishes `alert` on [`ALERT`].
///
/// # Errors
///
/// As [`publish_message`].
pub fn publish_alert(alert: &Alert) -> Result<(), HostError> {
    publish_message(alert)
}

/// Publishes `message` on its topic, [`TopicMessage::TOPIC`].
///
/// # Errors
///
/// As [`publish`], or [`ErrorKind::TooLarge`] if a str in the message is longer than 4 GiB.
pub fn publish_message<M: TopicMessage>(message: &M) -> Result<(), HostError> {
    let bytes = message.encode().map_err(|_too_large| HostError {
        kind: ErrorKind::TooLarge,
        message: "the message is longer than 4 GiB".into(),
    })?;
    publish(M::TOPIC, &bytes)
}

/// Subscribes to the topic of `M`, whose messages [`Messages`] decodes.
///
/// # Errors
///
/// As [`subscribe`].
pub fn subscribe_to<M: TopicMessage>() -> Result<Messages<M>, HostError> {
    Ok(Messages::of(subscribe(M::TOPIC)?))
}

/// The messages published on a topic of the engine, decoded, from [`subscribe_to`].
#[must_use = "the messages arrive through it, and dropping it unsubscribes"]
#[derive(Debug)]
pub struct Messages<M> {
    subscription: Subscription,
    message: PhantomData<fn() -> M>,
}

impl<M: TopicMessage> Messages<M> {
    /// The messages of `subscription`, decoded as `M`s.
    pub(super) fn of(subscription: Subscription) -> Self {
        Self {
            subscription,
            message: PhantomData,
        }
    }

    /// The oldest message that has arrived and hasn't been read, or `None` if there's none
    /// now. A message that doesn't decode is [`ErrorKind::Malformed`], and the next one may
    /// still decode, since another plugin published it. A failure of the subscription ends it,
    /// as it does a [`Subscription`].
    pub fn next_message(&mut self) -> Option<Result<M, HostError>> {
        let message = self.subscription.next_message()?;
        Some(message.and_then(|bytes| {
            M::decode(&bytes).map_err(|error| {
                malformed(format!(
                    "couldn't decode a message on {}: {error}",
                    M::TOPIC
                ))
            })
        }))
    }

    /// Whether a failure has ended the subscription.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.subscription.has_ended()
    }
}

/// Subscribes to `topic`. Keep the [`Subscription`] in the node and read its messages in each
/// update; dropping it unsubscribes.
///
/// # Errors
///
/// Why the host refused the call, such as [`ErrorKind::Denied`] without the permission to
/// subscribe to `topic`.
pub fn subscribe(topic: &str) -> Result<Subscription, HostError> {
    let id = start_pending(
        &HostRequest::Subscribe { topic },
        results::Kind::Subscription,
    )?;
    Ok(Subscription::waiting_for(id))
}

/// The messages published on a topic the plugin subscribed to with [`subscribe`].
#[must_use = "the messages arrive through it, and dropping it unsubscribes"]
#[derive(Debug)]
pub struct Subscription {
    id: u64,
    /// Whether [`next_message`](Self::next_message) has returned the failure that ended it.
    ended: bool,
}

impl Subscription {
    /// The subscription of subscribe call `id`, which the host answered Pending.
    pub(super) fn waiting_for(id: u64) -> Self {
        Self { id, ended: false }
    }

    /// The oldest message that has arrived and hasn't been read, or `None` if there's none
    /// now. A failure, such as [`ErrorKind::TooLarge`] when the node fell behind, ends the
    /// subscription, and it returns `None` for good after it.
    pub fn next_message(&mut self) -> Option<Result<Vec<u8>, HostError>> {
        if self.ended {
            return None;
        }
        let message = results::take_event(self.id)?.and_then(|bytes| {
            <Vec<u8> as CallValue>::decode(&bytes)
                .map_err(|error| malformed(format!("couldn't decode the message: {error}")))
        });
        if message.is_err() {
            self.ended = true;
            // A message that doesn't decode ends the subscription here, so stop the host
            // sending more. After the host's own failure this does nothing.
            abandon(self.id, results::Kind::Subscription);
        }
        Some(message)
    }

    /// Whether a failure has ended the subscription.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.ended
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        abandon(self.id, results::Kind::Subscription);
    }
}
