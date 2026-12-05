//! The bus that plugins and the app publish and subscribe on (DESIGN §6.4, ADR 0029).

use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::link::{Inbox, WeakInbox};

/// How many messages the bus holds between two deliveries. A publish past it is refused, so a
/// plugin that publishes in a loop can't fill the host's memory.
pub const MAX_QUEUED_BUS_MESSAGES: usize = 10_000;

/// How many bytes of messages the bus holds between two deliveries: 16 MiB, as many as a node
/// may hold unread ([`MAX_UNREAD_SOCKET_BYTES`](crate::MAX_UNREAD_SOCKET_BYTES)).
pub const MAX_QUEUED_BUS_BYTES: usize = 16 << 20;

/// The bus: topics that plugins and the app publish messages on, and subscribe to.
///
/// The app makes one and gives a clone to each plugin's
/// [`HostServices`](crate::HostServices) with
/// [`with_bus`](crate::HostServices::with_bus). Clones share one bus. It holds an `Rc`, so the
/// bus and the nodes stay on one thread.
///
/// A message published during a step reaches no one until the app calls
/// [`deliver`](Self::deliver) after the step. That hands each message, in the order they were
/// published, to each of its topic's subscribers, in the order they subscribed, so what a node
/// sees doesn't depend on where the graph put it. A plugin gets each message as a result of its
/// subscribe call, so the app then wakes every node whose
/// [`NodeLink::has_results`](crate::NodeLink::has_results), as it does for I/O results.
///
/// A plugin needs the `bus` permission for each topic it publishes on or subscribes to. The app
/// needs none: [`publish`](Self::publish) and [`listen`](Self::listen) are its own.
#[derive(Clone, Debug, Default)]
pub struct Bus(Rc<RefCell<Topics>>);

#[derive(Debug, Default)]
struct Topics {
    /// The messages published since the last delivery, oldest first, with their topics.
    queued: VecDeque<Published>,
    /// The bytes of the queued messages.
    queued_bytes: usize,
    /// The subscribers, in the order they subscribed.
    subscribers: Vec<Subscriber>,
}

#[derive(Debug)]
struct Published {
    topic: String,
    message: Vec<u8>,
}

#[derive(Debug)]
struct Subscriber {
    topic: String,
    to: Recipient,
}

#[derive(Debug)]
enum Recipient {
    /// A plugin's subscribe call, whose results go to its node's inbox. The inbox is weak, so
    /// a removed node stops getting messages without telling the bus.
    Plugin { inbox: WeakInbox, id: u64 },
    /// The app, through a [`Listener`] it holds. The bus drops the subscriber when the app
    /// drops the listener.
    App(Rc<RefCell<Vec<Vec<u8>>>>),
}

/// The bus is full: it holds [`MAX_QUEUED_BUS_MESSAGES`] messages, or
/// [`MAX_QUEUED_BUS_BYTES`] bytes of them, until the next delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusFull;

impl core::fmt::Display for BusFull {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("the bus holds as many messages as it may until the next delivery")
    }
}

impl core::error::Error for BusFull {}

impl Bus {
    /// A bus with no subscribers and no messages.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues `message` on `topic`, for the next [`deliver`](Self::deliver). The app publishes
    /// with this; a plugin publishes through its host calls.
    ///
    /// # Errors
    ///
    /// [`BusFull`] if the queue is at [`MAX_QUEUED_BUS_MESSAGES`] or the message would take it
    /// past [`MAX_QUEUED_BUS_BYTES`].
    pub fn publish(&self, topic: &str, message: Vec<u8>) -> Result<(), BusFull> {
        let mut topics = self.0.borrow_mut();
        let bytes = topics.queued_bytes.saturating_add(message.len());
        if topics.queued.len() >= MAX_QUEUED_BUS_MESSAGES || bytes > MAX_QUEUED_BUS_BYTES {
            return Err(BusFull);
        }
        topics.queued_bytes = bytes;
        topics.queued.push_back(Published {
            topic: topic.into(),
            message,
        });
        Ok(())
    }

    /// Subscribes the app to `topic`. The messages delivered on it wait in the [`Listener`]
    /// until the app takes them, and stop when it drops the listener.
    #[must_use]
    pub fn listen(&self, topic: &str) -> Listener {
        let messages = Rc::new(RefCell::new(Vec::new()));
        self.0.borrow_mut().subscribers.push(Subscriber {
            topic: topic.into(),
            to: Recipient::App(Rc::clone(&messages)),
        });
        Listener { messages }
    }

    /// Hands every queued message to its topic's subscribers, and empties the queue. Call it
    /// after each step, then wake the nodes whose links have results.
    ///
    /// A subscriber that's gone stops getting messages: an app's listener that was dropped, a
    /// plugin's subscription that it forgot, and the subscriptions of a node that was removed.
    /// So does a plugin's subscription that falls behind its node's limits, which fails it
    /// (see [`HostServices`](crate::HostServices)).
    pub fn deliver(&self) {
        let mut topics = self.0.borrow_mut();
        let Topics {
            queued,
            queued_bytes,
            subscribers,
        } = &mut *topics;
        *queued_bytes = 0;
        for Published { topic, message } in queued.drain(..) {
            subscribers
                .retain(|subscriber| subscriber.topic != topic || subscriber.to.receive(&message));
        }
        subscribers.retain(|subscriber| subscriber.to.is_there());
    }

    /// Subscribes call `id` of the node whose inbox is `inbox` to `topic`.
    pub(crate) fn subscribe(&self, topic: &str, inbox: &Inbox, id: u64) {
        self.0.borrow_mut().subscribers.push(Subscriber {
            topic: topic.into(),
            to: Recipient::Plugin {
                inbox: inbox.downgrade(),
                id,
            },
        });
    }
}

impl Recipient {
    /// Hands over `message`. Returns whether the recipient is still there to take more.
    fn receive(&self, message: &[u8]) -> bool {
        match self {
            Self::Plugin { inbox, id } => inbox
                .upgrade()
                .is_some_and(|inbox| inbox.push_message(*id, message).is_ok()),
            Self::App(messages) => {
                messages.borrow_mut().push(message.to_vec());
                self.is_there()
            }
        }
    }

    /// Whether the recipient is still there.
    fn is_there(&self) -> bool {
        match self {
            Self::Plugin { inbox, id } => {
                inbox.upgrade().is_some_and(|inbox| inbox.knows_stream(*id))
            }
            // The bus holds one count, and the listener the other.
            Self::App(messages) => Rc::strong_count(messages) > 1,
        }
    }
}

/// The messages delivered on a topic the app listens to, from [`Bus::listen`]. Dropping it
/// unsubscribes the app.
#[derive(Debug)]
pub struct Listener {
    messages: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl Listener {
    /// Removes and returns the messages delivered since the last call, oldest first.
    #[must_use]
    pub fn take(&self) -> Vec<Vec<u8>> {
        core::mem::take(&mut *self.messages.borrow_mut())
    }
}

#[cfg(test)]
mod tests;
