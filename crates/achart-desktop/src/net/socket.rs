//! A WebSocket's thread: it opens the connection, passes on what the server sends, and writes
//! what the plugin queues (ADR 0024).

use std::io::ErrorKind as IoKind;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs as _};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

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
use super::inbox::{Inbox, KeepAlive};
use super::link::Link;
use super::{LiveStream, Outbox, Report, SocketReport, Tuning, failed};

/// The header that offers subprotocols and names the one the server chose.
const PROTOCOL_HEADER: &str = "sec-websocket-protocol";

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
    /// Where the event loop's commands and the server's bytes arrive.
    pub(super) inbox: Arc<Inbox>,
}

type Socket = WebSocket<MaybeTlsStream<Link>>;

/// What the thread does after passing on a message.
enum Next {
    Read,
    /// The host closed the stream: send a close frame.
    HostClosed,
    /// The server closed the connection: send the answer to its close frame.
    ServerClosed,
}

/// How the thread's work on the connection ended.
enum Ending {
    /// The server closed it, or the host asked for the close: nothing more to report.
    Quiet,
    Failed(HostError),
}

impl Thread {
    /// Starts the thread. It and the connection's reader hold `live` until both have ended.
    pub(super) fn spawn(self, live: LiveStream) -> Result<(), HostError> {
        thread::Builder::new()
            .name("achart-websocket".into())
            .spawn(move || {
                self.run(&Arc::new(live));
            })
            .map(drop)
            .map_err(|error| failed(format!("the connection's thread didn't start: {error}")))
    }

    fn run(self, live: &Arc<LiveStream>) {
        let ending = match self.open(live) {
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
    fn open(&self, live: &Arc<LiveStream>) -> Result<Socket, HostError> {
        let link = Link::start(
            self.connect_tcp()?,
            Arc::clone(&self.inbox),
            self.tuning,
            Arc::clone(live),
        )?;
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
            tungstenite::client_tls_with_config(request, link, Some(config), Some(connector))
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
        self.inbox.start_open(self.tuning.ping_after);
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
        loop {
            match self.take_commands(&mut socket) {
                Ok(true) => {}
                Ok(false) => return self.close(&mut socket),
                Err(error) => return Ending::Failed(error),
            }
            match socket.read() {
                Ok(message) => match self.pass_on(message) {
                    Next::Read => {}
                    Next::HostClosed => return self.close(&mut socket),
                    Next::ServerClosed => {
                        // tungstenite only queued the answer to the server's close frame. The
                        // close is reported already, so a server that is gone changes nothing.
                        let _gone = socket.flush();
                        return Ending::Quiet;
                    }
                },
                Err(error) => match classify(&error) {
                    ReadFailure::NothingYet => {
                        if let Err(error) = self.keep_alive(&mut socket) {
                            return Ending::Failed(error);
                        }
                    }
                    ReadFailure::Closed => return Ending::Quiet,
                    ReadFailure::Broken => return Ending::Failed(self.failure(&error)),
                },
            }
        }
    }

    /// Pings a server that has been quiet for [`ping_after`](Tuning::ping_after), and fails the
    /// connection once the ping has gone unanswered for as long.
    fn keep_alive(&self, socket: &mut Socket) -> Result<(), HostError> {
        match self.inbox.next_keep_alive() {
            KeepAlive::Wait => Ok(()),
            KeepAlive::Ping => socket
                .send(Message::Ping(Vec::new().into()))
                .map_err(|error| self.failure(&error)),
            KeepAlive::GiveUp => Err(failed(format!("{} stopped answering pings", self.job.url))),
        }
    }

    /// Writes what the plugin queued. Returns `false` once the event loop asked for a close.
    fn take_commands(&self, socket: &mut Socket) -> Result<bool, HostError> {
        while let Some(command) = self.inbox.take_command() {
            match command {
                Control::Send(outgoing) => {
                    let len = outgoing.len();
                    let sent = socket.send(outgoing.into_message());
                    let mut queued = self.queued.lock().unwrap_or_else(PoisonError::into_inner);
                    *queued = queued.saturating_sub(len);
                    drop(queued);
                    sent.map_err(|error| self.failure(&error))?;
                }
                Control::Close => return Ok(false),
            }
        }
        Ok(true)
    }

    /// Sends a close frame with code 1000 and reads until the server's close frame ends the connection or
    /// [`close_wait`](Tuning::close_wait) has passed, so the server sees a clean close.
    fn close(&self, socket: &mut Socket) -> Ending {
        let frame = CloseFrame {
            code: CloseCode::Normal,
            reason: Utf8Bytes::from_static(""),
        };
        if socket.close(Some(frame)).is_ok() {
            self.inbox.start_closing(self.tuning.close_wait);
            while !self.inbox.closing_ran_out() {
                match socket.read().map_err(|error| classify(&error)) {
                    // A message the server sent before it saw the close frame.
                    Ok(_) | Err(ReadFailure::NothingYet) => {}
                    Err(ReadFailure::Closed | ReadFailure::Broken) => break,
                }
            }
        }
        Ending::Quiet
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

/// Why a read on a connection returned no message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadFailure {
    /// A command or the end of its wait stopped it: read again.
    NothingYet,
    /// The close handshake finished.
    Closed,
    /// Anything else: the connection is lost.
    Broken,
}

/// Why `error` stopped a read. [`Inbox::read`] gives `WouldBlock` when its wait ends without a
/// byte. A read can also write, since tungstenite answers pings as it reads, and on Windows that
/// write gives `TimedOut` if the server doesn't take the answer in time. The answer then goes
/// out with the next message.
pub(super) fn classify(error: &tungstenite::Error) -> ReadFailure {
    if let tungstenite::Error::Io(io) = error
        && matches!(io.kind(), IoKind::WouldBlock | IoKind::TimedOut)
    {
        ReadFailure::NothingYet
    } else if matches!(error, tungstenite::Error::ConnectionClosed) {
        ReadFailure::Closed
    } else {
        ReadFailure::Broken
    }
}
