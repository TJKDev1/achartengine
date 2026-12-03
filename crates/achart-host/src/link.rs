//! What a plugin's [`HostServices`](crate::HostServices) and its node share.

use achart_abi::{CallResult, CallValue, ErrorKind, HostError, SocketEvent};
use achart_core::Licence;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use crate::socket::{MAX_UNREAD_SOCKET_BYTES, MAX_UNREAD_SOCKET_EVENTS, StreamEnded};

/// The connection between a plugin's [`HostServices`](crate::HostServices) and its
/// [`PluginNode`](crate::PluginNode). Get it with
/// [`HostServices::link`](crate::HostServices::link) and give it to
/// [`PluginNode::new`](crate::PluginNode::new). Clones share one connection. It holds an `Rc`,
/// so a node and its services stay on one thread.
///
/// The results of the plugin's pending host calls reach the node through it. A result arrives
/// when one of the app's backends finishes a call or reports an event on a connection, which
/// may be during a step or between steps. After each step, and each time the backend finishes calls,
/// the app wakes every node whose link [`has_results`](Self::has_results), and the node passes
/// them on in its next Update (ADR 0021).
///
/// A default link connects to no services: its node gets no results and isn't journaled.
#[derive(Clone, Debug, Default)]
pub struct NodeLink {
    /// What the node lends the services while it updates (ADR 0016).
    read_licence: ReadLicence,
    results: Inbox,
    /// Whether the plugin has any permission, which makes its node journaled.
    journaled: bool,
}

impl NodeLink {
    pub(crate) fn new(journaled: bool) -> Self {
        Self {
            journaled,
            ..Self::default()
        }
    }

    /// Whether results wait for the node's next update, so the app should wake it.
    #[must_use]
    pub fn has_results(&self) -> bool {
        !self.results.0.borrow().arrived.is_empty()
    }

    pub(crate) fn read_licence(&self) -> &ReadLicence {
        &self.read_licence
    }

    pub(crate) fn inbox(&self) -> &Inbox {
        &self.results
    }

    /// Removes and returns the results that arrived since the last call, oldest first.
    pub(crate) fn take_results(&self) -> Vec<CallResult> {
        let mut results = self.results.0.borrow_mut();
        for stream in results.streams.values_mut() {
            stream.unread_events = 0;
            stream.unread_bytes = 0;
        }
        results.arrived.drain(..).collect()
    }

    pub(crate) fn journaled(&self) -> bool {
        self.journaled
    }
}

/// Where the results of a node's pending host calls wait for the node.
#[derive(Clone, Debug, Default)]
pub(crate) struct Inbox(Rc<RefCell<Results>>);

#[derive(Debug, Default)]
struct Results {
    /// The results the node hasn't taken, in the order they arrived.
    arrived: VecDeque<CallResult>,
    /// The calls that haven't finished, and whether the plugin still wants each one's result.
    unfinished: BTreeMap<u64, bool>,
    /// The connections whose stream of events hasn't ended (ADR 0024).
    streams: BTreeMap<u64, Stream>,
}

/// A connection's stream of events, while it lasts.
#[derive(Debug, Default)]
struct Stream {
    opened: bool,
    /// The events waiting in `arrived`, and the bytes of their messages.
    unread_events: usize,
    unread_bytes: usize,
}

/// Whether a connection may take a send (see [`Inbox::stream_state`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamState {
    /// Its stream has ended, or it never opened one.
    Ended,
    /// It hasn't reported Opened yet.
    Opening,
    /// It has opened.
    Open,
}

impl Inbox {
    /// Expects the result of call `id`.
    pub(crate) fn expect(&self, id: u64) {
        self.0.borrow_mut().unfinished.insert(id, true);
    }

    /// Queues `result` for the node, unless the plugin forgot its call.
    pub(crate) fn push(&self, result: CallResult) {
        let mut results = self.0.borrow_mut();
        if results.unfinished.remove(&result.id) != Some(false) {
            results.arrived.push_back(result);
        }
    }

    /// Throws away the result of call `id`, now if it has arrived or else when it does.
    /// Returns whether call `id` was waiting for the node.
    pub(crate) fn forget(&self, id: u64) -> bool {
        let mut results = self.0.borrow_mut();
        if let Some(wanted) = results.unfinished.get_mut(&id) {
            *wanted = false;
            return true;
        }
        let before = results.arrived.len();
        results.arrived.retain(|result| result.id != id);
        results.arrived.len() < before
    }

    /// Expects a stream of events for connect call `id`.
    pub(crate) fn open_stream(&self, id: u64) {
        self.0.borrow_mut().streams.insert(id, Stream::default());
    }

    /// Queues an event of connection `id` for the node, or a failure, which ends the stream.
    ///
    /// The stream fails instead if the event takes it past [`MAX_UNREAD_SOCKET_EVENTS`] or
    /// [`MAX_UNREAD_SOCKET_BYTES`], is a message before Opened, or is a second Opened.
    ///
    /// # Errors
    ///
    /// [`StreamEnded`] if the stream has ended, before this event or because of it, unless the
    /// event is Closed, which ends it as it should.
    pub(crate) fn push_event(
        &self,
        id: u64,
        event: Result<SocketEvent, HostError>,
    ) -> Result<(), StreamEnded> {
        let mut results = self.0.borrow_mut();
        let stream = results.streams.get_mut(&id).ok_or(StreamEnded)?;
        let outcome = event.and_then(|event| admit(stream, &event).map(|()| event));
        let ends = outcome.as_ref().map_or(true, SocketEvent::ends_stream);
        let outcome = outcome.and_then(|event| {
            event.encode().map_err(|_too_large| HostError {
                kind: ErrorKind::TooLarge,
                message: "the message is longer than 4 GiB".into(),
            })
        });
        let failed = outcome.is_err();
        if ends {
            results.streams.remove(&id);
        }
        results.arrived.push_back(CallResult { id, outcome });
        if failed { Err(StreamEnded) } else { Ok(()) }
    }

    /// Whether connection `id` may take a send now.
    pub(crate) fn stream_state(&self, id: u64) -> StreamState {
        match self.0.borrow().streams.get(&id) {
            None => StreamState::Ended,
            Some(Stream { opened: false, .. }) => StreamState::Opening,
            Some(Stream { opened: true, .. }) => StreamState::Open,
        }
    }

    /// Ends connection `id`'s stream and throws away the events that wait for the node.
    /// Returns whether the stream was still open, so its socket needs closing.
    pub(crate) fn end_stream(&self, id: u64) -> bool {
        let mut results = self.0.borrow_mut();
        results.arrived.retain(|result| result.id != id);
        results.streams.remove(&id).is_some()
    }
}

/// Counts `event` against its stream's limits and checks that it comes in order, or says why
/// the stream fails instead.
fn admit(stream: &mut Stream, event: &SocketEvent) -> Result<(), HostError> {
    let failed = |kind, message: &str| {
        Err(HostError {
            kind,
            message: message.into(),
        })
    };
    match event {
        SocketEvent::Opened { .. } if stream.opened => {
            return failed(ErrorKind::Failed, "the app opened the connection twice");
        }
        SocketEvent::Opened { .. } => stream.opened = true,
        SocketEvent::Text(_) | SocketEvent::Binary(_) if !stream.opened => {
            return failed(
                ErrorKind::Failed,
                "the app reported a message before the connection opened",
            );
        }
        SocketEvent::Text(_) | SocketEvent::Binary(_) | SocketEvent::Closed { .. } => {}
    }
    // Closed ends the stream, so it frees what the stream held rather than adding to it.
    if event.ends_stream() {
        return Ok(());
    }
    stream.unread_events += 1;
    stream.unread_bytes = stream.unread_bytes.saturating_add(event.message_bytes());
    if stream.unread_events > MAX_UNREAD_SOCKET_EVENTS
        || stream.unread_bytes > MAX_UNREAD_SOCKET_BYTES
    {
        return failed(
            ErrorKind::TooLarge,
            "the plugin fell behind: the connection's unread messages passed the host's limit",
        );
    }
    Ok(())
}

/// The licence rules of what a node has read, while its plugin updates (ADR 0016).
///
/// A [`PluginNode`](crate::PluginNode) sets it to the update's
/// [`Context::read_licence`](achart_core::Context::read_licence) for as long as the plugin
/// handles the Update request, and clears it after. It stays empty during an update whose
/// context doesn't know the rules. During Init it allows everything, since the plugin has read
/// nothing yet. The graph is busy during the update, so this is how a host call made then,
/// such as an HTTP request (ADR 0022) or a sink's write (#152), learns what the plugin may do
/// with the rows it holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct ReadLicence(Rc<Cell<Option<Licence>>>);

impl ReadLicence {
    /// The rules for the Init or Update running now. `None` outside them, or during an update
    /// whose context doesn't know them, so a check should refuse on `None`.
    pub(crate) fn get(&self) -> Option<Licence> {
        self.0.get()
    }

    pub(crate) fn set(&self, licence: Option<Licence>) {
        self.0.set(licence);
    }
}
