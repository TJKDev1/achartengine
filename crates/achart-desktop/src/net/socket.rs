//! A WebSocket's thread: it opens the connection, reads what the server sends, and writes what
//! the plugin queues (ADR 0024).

use std::io::ErrorKind as IoKind;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs as _};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use achart_abi::{ErrorKind, HostError, SocketMessage};
use achart_host::{MAX_UNREAD_SOCKET_BYTES, SocketRequest};
use rustls::ClientConfig;
use tungstenite::client::IntoClientRequest as _;
use tungstenite::protocol::frame::Utf8Bytes;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector, HandshakeError, Message, WebSocket};

use super::flow::Flow;
use super::{LiveThread, Outbox, Report, SocketReport, Tuning, failed};

/// The header that offers subprotocols and names the one the server chose.
const PROTOCOL_HEADER: &str = "sec-websocket-protocol";

/// How many polls the thread waits for the server's close frame after sending its own.
pub(super) const CLOSE_POLLS: u32 = 10;

/// A connection as the network opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SocketJob {
    /// The URL the host rebuilt from the parts it checked.
    pub(crate) url: String,
    /// The host to connect to, without IPv6's brackets, and its port.
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) protocols: Vec<String>,
    /// Whether it goes over TLS.
    pub(crate) secure: bool,
}

impl From<SocketRequest> for SocketJob {
    fn from(request: SocketRequest) -> Self {
        let host = request.url.host();
        let host = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host);
        Self {
            host: host.to_owned(),
            port: request.url.port(),
            secure: request.url.scheme().is_secure(),
            url: request.url.to_string(),
            protocols: request.protocols,
        }
    }
}

/// A message the plugin queued, owned so it can cross to the connection's thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Outgoing {
    Text(String),
    Binary(Vec<u8>),
}

impl From<SocketMessage<'_>> for Outgoing {
    fn from(message: SocketMessage<'_>) -> Self {
        match message {
            SocketMessage::Text(text) => Self::Text(text.to_owned()),
            SocketMessage::Binary(bytes) => Self::Binary(bytes.to_vec()),
        }
    }
}

impl Outgoing {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Binary(bytes) => bytes.len(),
        }
    }

    fn into_message(self) -> Message {
        match self {
            Self::Text(text) => Message::text(text),
            Self::Binary(bytes) => Message::binary(bytes),
        }
    }
}

/// What the event loop asks of a connection's thread.
#[derive(Debug)]
pub(super) enum Control {
    Send(Outgoing),
    /// Send a close frame with code 1000, and end.
    Close,
}

/// What a connection's thread needs.
pub(super) struct Thread {
    pub(super) id: u64,
    pub(super) job: SocketJob,
    /// The client settings for `wss`, `None` for `ws`.
    pub(super) tls: Option<Arc<ClientConfig>>,
    pub(super) tuning: Tuning,
    pub(super) outbox: Outbox,
    pub(super) flow: Arc<Flow>,
    /// The bytes of sends not written yet, which the network counts up and this counts down.
    pub(super) queued: Arc<Mutex<usize>>,
    pub(super) commands: Receiver<Control>,
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// What the thread does after passing on a message.
enum Next {
    Read,
    /// The host closed the stream: send a close frame.
    HostClosed,
    /// The server closed the connection.
    ServerClosed,
}

/// How the thread's work on the connection ended.
enum Ending {
    /// The server closed it, or the host asked for the close: nothing more to report.
    Quiet,
    Failed(HostError),
}

impl Thread {
    /// Starts the thread, which holds `live` until it ends.
    pub(super) fn spawn(self, live: LiveThread) -> Result<(), HostError> {
        thread::Builder::new()
            .name("achart-websocket".into())
            .spawn(move || {
                let _live = live;
                self.run();
            })
            .map(drop)
            .map_err(|error| failed(format!("the connection's thread didn't start: {error}")))
    }

    fn run(self) {
        let ending = match self.open() {
            Ok(socket) => self.follow(socket),
            Err(error) => Ending::Failed(error),
        };
        if let Ending::Failed(error) = ending
            && !self.flow.is_closing()
        {
            self.report(SocketReport::Failed(error));
        }
    }

    /// Connects, shakes hands, and reports Opened.
    fn open(&self) -> Result<Socket, HostError> {
        let stream = self.connect_tcp()?;
        set_timeouts(&stream, self.tuning.idle, self.tuning.idle)?;
        let mut request = self
            .job
            .url
            .as_str()
            .into_client_request()
            .map_err(|error| self.failure(&error))?;
        if !self.job.protocols.is_empty() {
            let offered = self.job.protocols.join(", ");
            let value = offered
                .parse()
                .map_err(|_bad| failed(format!("{offered:?} can't be a header's value")))?;
            request.headers_mut().insert(PROTOCOL_HEADER, value);
        }
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_UNREAD_SOCKET_BYTES))
            .max_frame_size(Some(MAX_UNREAD_SOCKET_BYTES));
        let connector = match &self.tls {
            Some(tls) => Connector::Rustls(Arc::clone(tls)),
            None => Connector::Plain,
        };
        let (socket, response) =
            tungstenite::client_tls_with_config(request, stream, Some(config), Some(connector))
                .map_err(|error| match error {
                    HandshakeError::Failure(error) => self.failure(&error),
                    HandshakeError::Interrupted(_) => {
                        failed(format!("the handshake with {} timed out", self.job.url))
                    }
                })?;
        let protocol = response
            .headers()
            .get(PROTOCOL_HEADER)
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
            .unwrap_or_default();
        // Reads wait a poll at most, so queued sends go out while the server is quiet. The
        // timeouts go on the stream the socket reads: on Windows a timeout set on a clone of a
        // socket doesn't reach the original, whose reads would then never time out.
        set_timeouts(
            tcp_of(socket.get_ref())?,
            self.tuning.poll,
            self.tuning.idle,
        )?;
        self.report(SocketReport::Opened(protocol));
        Ok(socket)
    }

    /// Opens a TCP connection to the first of the host's addresses that answers.
    fn connect_tcp(&self) -> Result<TcpStream, HostError> {
        let addresses: Vec<SocketAddr> = (self.job.host.as_str(), self.job.port)
            .to_socket_addrs()
            .map_err(|error| failed(format!("{} couldn't be found: {error}", self.job.host)))?
            .collect();
        let mut last = None;
        for address in addresses {
            match TcpStream::connect_timeout(&address, self.tuning.connect) {
                Ok(stream) => return Ok(stream),
                Err(error) => last = Some(error),
            }
        }
        let reason = last.map_or_else(|| "it has no address".to_owned(), |error| error.to_string());
        Err(failed(format!(
            "couldn't connect to {}: {reason}",
            self.job.url
        )))
    }

    /// Reads and writes until the connection ends, pinging a quiet server.
    fn follow(&self, mut socket: Socket) -> Ending {
        let ping_polls = polls_in(self.tuning.ping_after, self.tuning.poll);
        let mut quiet_polls = 0;
        loop {
            match self.take_commands(&mut socket) {
                Ok(true) => {}
                Ok(false) => return close(&mut socket),
                Err(error) => return Ending::Failed(error),
            }
            match socket.read() {
                Ok(message) => {
                    quiet_polls = 0;
                    match self.pass_on(message) {
                        Next::Read => {}
                        Next::HostClosed => return close(&mut socket),
                        Next::ServerClosed => return Ending::Quiet,
                    }
                }
                Err(error) => match classify(&error) {
                    ReadFailure::Timeout => {
                        quiet_polls += 1;
                        if let Err(error) = self.keep_alive(&mut socket, quiet_polls, ping_polls) {
                            return Ending::Failed(error);
                        }
                    }
                    ReadFailure::Closed => return Ending::Quiet,
                    ReadFailure::Broken => return Ending::Failed(self.failure(&error)),
                },
            }
        }
    }

    /// Pings the server once it has been quiet for `ping_polls` polls, and fails the
    /// connection once it has been quiet for twice as many.
    fn keep_alive(
        &self,
        socket: &mut Socket,
        quiet_polls: u32,
        ping_polls: u32,
    ) -> Result<(), HostError> {
        if quiet_polls == ping_polls {
            socket
                .send(Message::Ping(Vec::new().into()))
                .map_err(|error| self.failure(&error))
        } else if quiet_polls >= ping_polls.saturating_mul(2) {
            Err(failed(format!("{} stopped answering pings", self.job.url)))
        } else {
            Ok(())
        }
    }

    /// Writes what the plugin queued. Returns `false` once the event loop asked for a close.
    fn take_commands(&self, socket: &mut Socket) -> Result<bool, HostError> {
        loop {
            match self.commands.try_recv() {
                Ok(Control::Send(outgoing)) => {
                    let len = outgoing.len();
                    let sent = socket.send(outgoing.into_message());
                    let mut queued = self.queued.lock().unwrap_or_else(PoisonError::into_inner);
                    *queued = queued.saturating_sub(len);
                    drop(queued);
                    sent.map_err(|error| self.failure(&error))?;
                }
                Ok(Control::Close) | Err(TryRecvError::Disconnected) => return Ok(false),
                Err(TryRecvError::Empty) => return Ok(true),
            }
        }
    }

    /// Reports `message`, and says what to do next.
    fn pass_on(&self, message: Message) -> Next {
        let (cost, report) = match message {
            Message::Text(text) => (text.len(), SocketReport::Text(text.as_str().to_owned())),
            Message::Binary(bytes) => (bytes.len(), SocketReport::Binary(bytes.to_vec())),
            // tungstenite answers pings itself, and a pong only shows the server is there.
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => return Next::Read,
            Message::Close(frame) => {
                let (code, reason) = frame.map_or((1005, String::new()), |frame| {
                    (u16::from(frame.code), frame.reason.as_str().to_owned())
                });
                self.report(SocketReport::Closed { code, reason });
                return Next::ServerClosed;
            }
        };
        // The host closed the stream while the thread waited for the event loop.
        if !self.flow.reserve(cost) {
            return Next::HostClosed;
        }
        self.report(report);
        Next::Read
    }

    fn report(&self, event: SocketReport) {
        self.outbox.send(Report::Socket {
            stream: self.id,
            event,
        });
    }

    /// A failure on the connection, with a message that names it.
    fn failure(&self, error: &tungstenite::Error) -> HostError {
        let kind = if matches!(error, tungstenite::Error::Capacity(_)) {
            ErrorKind::TooLarge
        } else {
            ErrorKind::Failed
        };
        let reason = if let tungstenite::Error::Http(response) = error {
            format!("the server answered with status {}", response.status())
        } else {
            error.to_string()
        };
        HostError {
            kind,
            message: format!("the connection to {} failed: {reason}", self.job.url),
        }
    }
}

/// Sends a close frame with code 1000 and waits a few polls for the server's, so the server
/// sees a clean close.
fn close(socket: &mut Socket) -> Ending {
    let frame = CloseFrame {
        code: CloseCode::Normal,
        reason: Utf8Bytes::from_static(""),
    };
    if socket.close(Some(frame)).is_ok() {
        drain_after_close(|| socket.read());
    }
    Ending::Quiet
}

/// Reads with `read` after the close frame went out, until the server's close ends the
/// connection or [`CLOSE_POLLS`] polls pass, and returns how many reads it made. A read that
/// timed out polls again; one that found the connection closed or broken ends it.
pub(super) fn drain_after_close(mut read: impl FnMut() -> tungstenite::Result<Message>) -> u32 {
    for reads in 1..=CLOSE_POLLS {
        if let Err(error) = read() {
            match classify(&error) {
                ReadFailure::Timeout => {}
                ReadFailure::Closed | ReadFailure::Broken => return reads,
            }
        }
    }
    CLOSE_POLLS
}

/// Why a read on a connection returned no message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadFailure {
    /// The poll's timeout ran out: read again.
    Timeout,
    /// The close handshake finished.
    Closed,
    /// Anything else: the connection is lost.
    Broken,
}

/// Why `error` stopped a read. A timeout reads as `WouldBlock` on Unix and as `TimedOut` on
/// Windows.
pub(super) fn classify(error: &tungstenite::Error) -> ReadFailure {
    if let tungstenite::Error::Io(io) = error
        && matches!(io.kind(), IoKind::WouldBlock | IoKind::TimedOut)
    {
        ReadFailure::Timeout
    } else if matches!(error, tungstenite::Error::ConnectionClosed) {
        ReadFailure::Closed
    } else {
        ReadFailure::Broken
    }
}

/// How many polls of `poll` make `wait`, at least one.
pub(super) fn polls_in(wait: Duration, poll: Duration) -> u32 {
    let polls = wait.as_nanos() / poll.as_nanos().max(1);
    u32::try_from(polls).unwrap_or(u32::MAX).max(1)
}

/// The TCP stream under `stream`, with or without TLS.
fn tcp_of(stream: &MaybeTlsStream<TcpStream>) -> Result<&TcpStream, HostError> {
    // tungstenite's enum is non-exhaustive; the network turns on only its plain and rustls
    // kinds.
    match stream {
        MaybeTlsStream::Plain(tcp) => Ok(tcp),
        MaybeTlsStream::Rustls(tls) => Ok(tls.get_ref()),
        _ => Err(failed(
            "the connection uses a TLS stack the network doesn't know".into(),
        )),
    }
}

fn set_timeouts(stream: &TcpStream, read: Duration, write: Duration) -> Result<(), HostError> {
    stream
        .set_read_timeout(Some(read))
        .and_then(|()| stream.set_write_timeout(Some(write)))
        .map_err(|error| failed(format!("the socket's timeouts couldn't be set: {error}")))
}
