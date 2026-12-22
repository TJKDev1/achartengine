//! Plugins' HTTP requests, WebSocket connections and event streams, sent from worker threads
//! (ADR 0022, ADR 0024, ADR 0025, ADR 0072).
//!
//! [`Network`] is the desktop host's `NetBackend`. `HostServices` has checked each request
//! against the plugin's `net` grant and put the user's secrets into it before the network sees
//! it, and the network sends it as it is. Requests run on a pool of [`Tuning::http_workers`]
//! threads, each plugin with its share of them. Each event stream has a thread of its own, since a
//! blocking client holds its thread for as long as its connection is open, and each WebSocket
//! has two: one only reads, so the other can wait for the server's bytes and the plugin's sends
//! at once. The threads report what happens through a channel and ring a [`Wake`], and the event loop's thread passes the
//! reports on to the plugins' calls in [`Network::deliver`]. `achart-host`'s completions and
//! event sinks stay on that thread, which is the only one that may touch them.

mod event_stream;
mod flow;
mod http;
mod inbox;
mod interrupt;
mod link;
mod requests;
mod sinks;
mod socket;
mod tls;
mod wake;

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use achart_abi::{ErrorKind, HostError, HttpResponse, SocketMessage};
use achart_host::{
    Completion, HttpRequest, MAX_UNREAD_SOCKET_BYTES, MAX_UNREAD_SOCKET_EVENTS, NetBackend,
    ServerEvents, SocketEvents, SocketId, SocketRequest,
};

use flow::Flow;
pub(crate) use http::HttpJob;
use http::HttpPool;
use inbox::Inbox;
use requests::Requests;
pub(crate) use sinks::{CallSink, EventSink, SocketSink};
use socket::{Outgoing, SocketJob};
use tls::Tls;
pub(crate) use wake::Wake;

/// How long the network waits and how much it holds. [`Tuning::DESKTOP`] is what the host
/// uses; tests set their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tuning {
    /// How long resolving a name and opening a TCP connection may take.
    pub(crate) connect: Duration,
    /// How long a request, or a WebSocket's handshake, may wait for the server to send or take
    /// the next bytes before it fails.
    pub(crate) idle: Duration,
    /// How long a whole HTTP request may take, from connecting to the body's last byte.
    pub(crate) request: Duration,
    /// How long an event stream may go without a byte from the server before it fails.
    pub(crate) event_stream_idle: Duration,
    /// How long a WebSocket may go without a frame from the server before the network pings
    /// it. Another as long without one fails the connection.
    pub(crate) ping_after: Duration,
    /// How long a WebSocket waits for the server's close frame after sending its own.
    pub(crate) close_wait: Duration,
    /// How many bytes of messages a stream's thread hands the event loop before it waits for
    /// the loop to take them.
    pub(crate) unread_bytes: usize,
    /// How many messages a stream's thread hands the event loop before it waits for the loop
    /// to take them.
    pub(crate) unread_events: usize,
    /// How many bytes of a WebSocket's sends may wait to be written before the network fails
    /// the connection.
    pub(crate) queued_send_bytes: usize,
    /// How many `WebSocket`s and event streams may have threads running at once, over all
    /// plugins, counting those still closing.
    pub(crate) max_streams: usize,
    /// How many requests may be in flight at once; the rest wait in order.
    pub(crate) http_workers: usize,
    /// How many of one plugin's requests the pool may hold at once.
    pub(crate) plugin_in_flight: usize,
    /// How many more of one plugin's requests may wait for those. Past it a request fails with
    /// Too large.
    pub(crate) plugin_queued: usize,
    /// How long dropping the network waits for the streams' threads to close their
    /// connections.
    pub(crate) shutdown: Duration,
}

impl Tuning {
    /// The waits and limits ADR 0072 decides.
    pub(crate) const DESKTOP: Self = Self {
        connect: Duration::from_secs(10),
        idle: Duration::from_secs(30),
        request: Duration::from_mins(2),
        event_stream_idle: Duration::from_mins(5),
        ping_after: Duration::from_secs(30),
        close_wait: Duration::from_millis(500),
        unread_bytes: MAX_UNREAD_SOCKET_BYTES,
        unread_events: MAX_UNREAD_SOCKET_EVENTS,
        queued_send_bytes: MAX_UNREAD_SOCKET_BYTES,
        max_streams: 64,
        http_workers: 6,
        plugin_in_flight: 6,
        // A source paging through history sends one request at a time, and one that sends more
        // than 128 at once has a bug; queueing them would hold their bodies for minutes.
        plugin_queued: 128,
        shutdown: Duration::from_secs(1),
    };
}

/// The desktop host's `NetBackend`. Its type parameters are where it reports what happened:
/// `achart-host`'s completions and event sinks, which tests replace with their own.
pub(crate) struct Network<C = Completion<HttpResponse>, S = SocketEvents, E = ServerEvents> {
    tuning: Tuning,
    tls: Tls,
    /// The proxy `https` requests and event streams go through, if any.
    proxy: Option<ureq::Proxy>,
    outbox: Outbox,
    reports: Receiver<Report>,
    /// The id of the next request, connection or event stream. Ids aren't reused, so a report
    /// that arrives after its call was closed finds nothing.
    next_id: u64,
    /// The pool, started by the first request.
    http: Option<HttpPool>,
    requests: Requests<C>,
    sockets: BTreeMap<u64, OpenSocket<S>>,
    event_streams: BTreeMap<u64, OpenEventStream<E>>,
    /// The streams' threads that haven't ended, which dropping the network waits for.
    live: Arc<Live>,
}

/// A WebSocket whose threads are running.
struct OpenSocket<S> {
    sink: S,
    /// Where its thread takes commands from.
    inbox: Arc<Inbox>,
    flow: Arc<Flow>,
    /// The bytes of sends its thread hasn't written yet.
    queued: Arc<Mutex<usize>>,
}

/// An event stream whose thread is running.
struct OpenEventStream<E> {
    sink: E,
    /// Shutting it down breaks off the stream's connection, wherever its thread waits.
    agent: ureq::Agent,
    flow: Arc<Flow>,
}

/// What a worker thread reports to the event loop.
#[derive(Debug)]
enum Report {
    /// A request finished.
    Response {
        call: u64,
        outcome: Result<HttpResponse, HostError>,
    },
    /// Something happened on a WebSocket.
    Socket { stream: u64, event: SocketReport },
    /// Something happened on an event stream.
    Events { stream: u64, event: EventReport },
}

#[derive(Debug)]
enum SocketReport {
    /// The handshake finished, and the server chose this subprotocol, `""` for none.
    Opened(String),
    Text(String),
    Binary(Vec<u8>),
    /// The server's close frame: its code, 1005 if it had none, and its reason. Ends the
    /// stream.
    Closed {
        code: u16,
        reason: String,
    },
    /// Ends the stream.
    Failed(HostError),
}

#[derive(Debug)]
enum EventReport {
    /// The response's status and `content-type`, `""` for none.
    Response { status: u16, content_type: String },
    /// The next bytes of the body.
    Body(Vec<u8>),
    /// The body ended. Ends the stream.
    Ended,
    /// Ends the stream.
    Failed(HostError),
}

impl SocketReport {
    /// The bytes a message takes from its stream's [`Flow`], which the loop gives back once it
    /// passes the message on. The events that open and end a stream take nothing, since they
    /// come once each.
    fn flow_cost(&self) -> Option<usize> {
        match self {
            Self::Text(text) => Some(text.len()),
            Self::Binary(bytes) => Some(bytes.len()),
            Self::Opened(_) | Self::Closed { .. } | Self::Failed(_) => None,
        }
    }
}

/// Where worker threads send their reports. Each report rings the wake, so the event loop
/// delivers it.
#[derive(Clone, Debug)]
struct Outbox {
    reports: Sender<Report>,
    wake: Wake,
}

impl Outbox {
    fn send(&self, report: Report) {
        // The network is gone once the receiver is, and nothing waits for the report.
        if self.reports.send(report).is_ok() {
            self.wake.ring();
        }
    }
}

impl<C: CallSink, S: SocketSink, E: EventSink> Network<C, S, E> {
    /// A network with nothing open, waiting and holding what `tuning` says, that rings `wake`
    /// whenever a report waits for [`deliver`](Self::deliver). `https` requests, event streams
    /// over `https`, go through `proxy` if there is one; plain `http` never does, since it
    /// reaches only localhost, and a proxy on another machine would send it to its own.
    pub(crate) fn new(tuning: Tuning, proxy: Option<ureq::Proxy>, wake: Wake) -> Self {
        let (reports, receiver) = mpsc::channel();
        Self {
            tuning,
            tls: Tls::new(),
            proxy,
            outbox: Outbox { reports, wake },
            reports: receiver,
            next_id: 0,
            http: None,
            requests: Requests::new(tuning),
            sockets: BTreeMap::new(),
            event_streams: BTreeMap::new(),
            live: Arc::new(Live::default()),
        }
    }

    /// The wake the worker threads ring.
    pub(crate) fn wake(&self) -> &Wake {
        &self.outbox.wake
    }

    /// Passes on everything the threads reported since the last call: finishes requests, and
    /// reports each stream's events to its sink. A stream whose sink says the host ended it is
    /// closed. Call it on the event loop's thread whenever the wake rings, before the graph
    /// steps.
    pub(crate) fn deliver(&mut self) {
        // Cleared first, so a report sent after the loop below emptied the channel rings again.
        self.outbox.wake.clear();
        while let Ok(report) = self.reports.try_recv() {
            match report {
                Report::Response { call, outcome } => {
                    if let Some(pool) = &self.http {
                        self.requests.finish(pool, call, outcome);
                    }
                }
                Report::Socket { stream, event } => self.deliver_socket(stream, event),
                Report::Events { stream, event } => self.deliver_events(stream, event),
            }
        }
    }

    /// Sends `job` for `plugin` from the pool, and finishes `done` with its response.
    pub(crate) fn start_request(&mut self, plugin: &str, job: HttpJob, done: C) {
        let call = self.take_id();
        let pool = self.http.get_or_insert_with(|| {
            HttpPool::new(&self.tls, self.tuning, self.proxy.as_ref(), &self.outbox)
        });
        self.requests.start(pool, plugin, (call, job), done);
    }

    /// Opens the WebSocket `job` asks for on threads of its own, reports its events to
    /// `sink`, and returns the id [`send`](Self::send_message) and
    /// [`close`](Self::close_stream) name it by.
    pub(crate) fn start_socket(&mut self, job: SocketJob, sink: S) -> u64 {
        let id = self.take_id();
        if let Err(error) = self.check_stream_count() {
            sink.on_fail(error);
            return id;
        }
        let tls = match job.secure.then(|| self.tls.websocket()).transpose() {
            Ok(tls) => tls,
            Err(error) => {
                sink.on_fail(error);
                return id;
            }
        };
        let flow = Arc::new(Flow::new(self.tuning));
        let queued = Arc::new(Mutex::new(0));
        let inbox = Arc::new(Inbox::new(self.tuning.idle));
        let thread = socket::Thread {
            id,
            job,
            tls,
            tuning: self.tuning,
            outbox: self.outbox.clone(),
            flow: Arc::clone(&flow),
            queued: Arc::clone(&queued),
            inbox: Arc::clone(&inbox),
        };
        match thread.spawn(Live::enter(&self.live)) {
            Ok(()) => {
                self.sockets.insert(
                    id,
                    OpenSocket {
                        sink,
                        inbox,
                        flow,
                        queued,
                    },
                );
            }
            Err(error) => sink.on_fail(error),
        }
        id
    }

    /// Sends `job`, a `GET`, on a thread of its own, reports the response to `sink`, and
    /// returns the id [`close`](Self::close_stream) names it by.
    pub(crate) fn start_event_stream(&mut self, job: HttpJob, sink: E) -> u64 {
        let id = self.take_id();
        if let Err(error) = self.check_stream_count() {
            sink.on_fail(error);
            return id;
        }
        let proxy = if job.secure { self.proxy.clone() } else { None };
        let agent = http::event_stream_agent(&self.tls, self.tuning, proxy);
        let flow = Arc::new(Flow::new(self.tuning));
        let thread = event_stream::Thread {
            id,
            job,
            agent: agent.clone(),
            outbox: self.outbox.clone(),
            flow: Arc::clone(&flow),
        };
        match thread.spawn(Live::enter(&self.live)) {
            Ok(()) => {
                self.event_streams
                    .insert(id, OpenEventStream { sink, agent, flow });
            }
            Err(error) => sink.on_fail(error),
        }
        id
    }

    /// Queues `message` on WebSocket `id`. A send past
    /// [`queued_send_bytes`](Tuning::queued_send_bytes) fails the connection with Too large.
    pub(crate) fn send_message(&mut self, id: u64, message: SocketMessage<'_>) {
        let Some(open) = self.sockets.get(&id) else {
            return;
        };
        let outgoing = Outgoing::from(message);
        let len = outgoing.len();
        let fits = {
            let mut queued = open.queued.lock().unwrap_or_else(PoisonError::into_inner);
            let fits = queued.saturating_add(len) <= self.tuning.queued_send_bytes;
            if fits {
                *queued += len;
            }
            fits
        };
        if !fits {
            let limit = self.tuning.queued_send_bytes;
            self.fail_socket(
                id,
                HostError {
                    kind: ErrorKind::TooLarge,
                    message: format!(
                        "the plugin queued more than {limit} bytes the server hasn't taken"
                    ),
                },
            );
            return;
        }
        // A thread that has ended reports its end itself, so a send it missed needs no report.
        open.inbox.post(socket::Control::Send(outgoing));
    }

    /// Closes WebSocket or event stream `id`. A WebSocket sends a close frame with code 1000
    /// first. Nothing more is reported on it.
    pub(crate) fn close_stream(&mut self, id: u64) {
        if let Some(open) = self.sockets.remove(&id) {
            open.flow.close();
            open.inbox.post(socket::Control::Close);
        }
        if let Some(open) = self.event_streams.remove(&id) {
            open.flow.close();
            open.agent.shutdown();
        }
    }

    fn deliver_socket(&mut self, id: u64, event: SocketReport) {
        if let (Some(cost), Some(open)) = (event.flow_cost(), self.sockets.get(&id)) {
            open.flow.release(cost);
        }
        let delivered = match event {
            SocketReport::Opened(protocol) => {
                self.report_socket(id, |sink| sink.on_open(&protocol))
            }
            SocketReport::Text(text) => {
                self.report_socket(id, |sink| sink.on_message(SocketMessage::Text(&text)))
            }
            SocketReport::Binary(bytes) => {
                self.report_socket(id, |sink| sink.on_message(SocketMessage::Binary(&bytes)))
            }
            SocketReport::Closed { code, reason } => {
                if let Some(open) = self.sockets.remove(&id) {
                    open.sink.on_close(code, &reason);
                }
                true
            }
            SocketReport::Failed(error) => {
                if let Some(open) = self.sockets.remove(&id) {
                    open.sink.on_fail(error);
                }
                true
            }
        };
        if !delivered {
            self.close_stream(id);
        }
    }

    /// Reports an event on WebSocket `id` with `report`, and returns whether the host still
    /// wants the stream. One that's gone already says yes, since there's nothing to close.
    fn report_socket(
        &mut self,
        id: u64,
        report: impl FnOnce(&mut S) -> Result<(), achart_host::StreamEnded>,
    ) -> bool {
        self.sockets
            .get_mut(&id)
            .is_none_or(|open| report(&mut open.sink).is_ok())
    }

    fn deliver_events(&mut self, id: u64, event: EventReport) {
        let delivered = match event {
            EventReport::Response {
                status,
                content_type,
            } => self.report_events(id, |sink| sink.on_response(status, &content_type)),
            EventReport::Body(bytes) => {
                if let Some(open) = self.event_streams.get(&id) {
                    open.flow.release(bytes.len());
                }
                self.report_events(id, |sink| sink.on_body(&bytes))
            }
            EventReport::Ended => {
                if let Some(open) = self.event_streams.remove(&id) {
                    open.sink.on_end();
                }
                true
            }
            EventReport::Failed(error) => {
                if let Some(open) = self.event_streams.remove(&id) {
                    open.sink.on_fail(error);
                }
                true
            }
        };
        if !delivered {
            self.close_stream(id);
        }
    }

    /// As [`report_socket`](Self::report_socket), for event stream `id`.
    fn report_events(
        &mut self,
        id: u64,
        report: impl FnOnce(&mut E) -> Result<(), achart_host::StreamEnded>,
    ) -> bool {
        self.event_streams
            .get_mut(&id)
            .is_none_or(|open| report(&mut open.sink).is_ok())
    }

    /// Ends WebSocket `id` with `error` and closes it.
    fn fail_socket(&mut self, id: u64, error: HostError) {
        if let Some(open) = self.sockets.remove(&id) {
            open.flow.close();
            open.inbox.post(socket::Control::Close);
            open.sink.on_fail(error);
        }
    }

    /// Refuses a stream past [`max_streams`](Tuning::max_streams). A stream the host closed
    /// still counts until its threads end, since one of them may still wait to connect
    /// or shake hands, so closing and opening again can't pile up threads.
    fn check_stream_count(&self) -> Result<(), HostError> {
        let running = self.live.count();
        if running < self.tuning.max_streams {
            return Ok(());
        }
        Err(HostError {
            kind: ErrorKind::TooLarge,
            message: format!(
                "the app has {running} connections and event streams running, its limit"
            ),
        })
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

impl NetBackend for Network {
    fn request(&mut self, plugin: &str, request: HttpRequest, done: Completion<HttpResponse>) {
        self.start_request(plugin, HttpJob::from(request), done);
    }

    fn connect(&mut self, _plugin: &str, request: SocketRequest, events: SocketEvents) -> SocketId {
        SocketId(self.start_socket(SocketJob::from(request), events))
    }

    fn send(&mut self, socket: SocketId, message: SocketMessage<'_>) {
        self.send_message(socket.0, message);
    }

    fn open_event_stream(
        &mut self,
        _plugin: &str,
        request: HttpRequest,
        events: ServerEvents,
    ) -> SocketId {
        SocketId(self.start_event_stream(HttpJob::from(request), events))
    }

    fn close(&mut self, socket: SocketId) {
        self.close_stream(socket.0);
    }
}

impl<C, S, E> Drop for Network<C, S, E> {
    /// Closes every stream, breaks off the requests in flight, and waits up to
    /// [`shutdown`](Tuning::shutdown) for the streams' threads to close their connections.
    fn drop(&mut self) {
        for open in std::mem::take(&mut self.sockets).into_values() {
            open.flow.close();
            open.inbox.post(socket::Control::Close);
        }
        for open in std::mem::take(&mut self.event_streams).into_values() {
            open.flow.close();
            open.agent.shutdown();
        }
        if let Some(pool) = self.http.take() {
            pool.shut_down();
        }
        self.live.wait_until_none(self.tuning.shutdown);
    }
}

impl<C, S, E> std::fmt::Debug for Network<C, S, E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Network")
            .field("sockets", &self.sockets.keys().collect::<Vec<_>>())
            .field(
                "event_streams",
                &self.event_streams.keys().collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

/// Counts the streams whose threads haven't ended.
#[derive(Debug, Default)]
struct Live {
    count: Mutex<usize>,
    ended: Condvar,
}

/// One stream counted in [`Live`], until the last of its threads drops this.
#[derive(Debug)]
struct LiveStream(Arc<Live>);

impl Live {
    fn enter(live: &Arc<Self>) -> LiveStream {
        *live.count.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        LiveStream(Arc::clone(live))
    }

    /// How many streams are counted.
    fn count(&self) -> usize {
        *self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until no stream is counted, or `timeout` has passed.
    fn wait_until_none(&self, timeout: Duration) {
        let count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
        let _waited = self
            .ended
            .wait_timeout_while(count, timeout, |count| *count > 0)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

impl Drop for LiveStream {
    fn drop(&mut self) {
        let mut count = self.0.count.lock().unwrap_or_else(PoisonError::into_inner);
        *count = count.saturating_sub(1);
        self.0.ended.notify_all();
    }
}

/// A failure of the I/O behind a call, with `message`.
fn failed(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message,
    }
}

#[cfg(test)]
pub(crate) mod tests;
