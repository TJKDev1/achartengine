//! A blocking client: connects to a host's channel, checks the host is the user's, says hello
//! and sends requests (ADR 0074).

use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::time::{Duration, Instant};

use achart_json::Json;

use crate::PROTOCOL;
use crate::discovery::Discovery;
use crate::line::{LineError, MAX_ANSWER_LINE, MAX_REQUEST_LINE, read_line};
use crate::message::{Answer, ErrorAnswer, Hello, HelloAnswer, ParseError, Request};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

/// A connection to a host's channel, past the hello.
///
/// Requests are answered one at a time, in order, so [`request`](Self::request) blocks until
/// its answer arrives or its timeout runs out. A request that fails once it has started, such
/// as one whose answer comes too late, may leave the connection in the middle of a line, so the
/// client closes it, and later requests fail with [`ClientError::Unusable`]; connect again.
#[derive(Debug)]
pub struct Client {
    /// `None` once a request failed after it started, so a late answer is never read as the
    /// next request's.
    stream: Option<BufReader<Timed>>,
    timeout: Duration,
    next_id: u64,
    host: HelloAnswer,
}

impl Client {
    /// How long a request waits for its answer unless [`set_timeout`](Self::set_timeout) says
    /// otherwise: 10 seconds (ADR 0074 explains the number).
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

    /// How long [`connect`](Self::connect) waits for the answer to its hello: 5 seconds, the
    /// same as the host's limit for receiving the hello.
    pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

    /// Connects to the host `discovery` describes and says hello as `client_name`, such as
    /// `achart-dev 0.3.0`.
    ///
    /// Before it sends anything it checks that the host runs as the user this process runs as:
    /// on macOS and Linux by the socket peer's user, on Windows by the pipe server's process,
    /// which must be the `pid` in `channel.json`, and that process's user. A server that fails
    /// the check never receives the token.
    ///
    /// # Errors
    ///
    /// [`ClientError::UnsupportedProtocol`] if the host speaks another protocol version,
    /// [`ClientError::Unreachable`] if the address refuses, [`ClientError::NotSameUser`] or
    /// [`ClientError::WrongProcess`] if the host fails the user check,
    /// [`ClientError::HelloRefused`] if the host refuses the token, [`ClientError::Timeout`] if
    /// it doesn't answer the hello within [`HELLO_TIMEOUT`](Self::HELLO_TIMEOUT), and the other
    /// [`ClientError`]s if the connection breaks or the host's answer is malformed.
    pub fn connect(discovery: &Discovery, client_name: &str) -> Result<Self, ClientError> {
        let own_user = platform::current_user()?;
        Self::connect_as(discovery, client_name, &own_user, Self::HELLO_TIMEOUT)
    }

    /// Sets how long each later request may take, from the start of its write to the end of its
    /// answer. A timeout so large that the deadline would overflow means no deadline, and
    /// [`Duration::ZERO`] fails the request with [`ClientError::Timeout`] before it sends
    /// anything.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// The host's protocol version, app and engine versions, and operations, from its answer to
    /// the hello.
    #[must_use]
    pub fn host(&self) -> &HelloAnswer {
        &self.host
    }

    /// Sends a request for `op` with `args` and waits for its answer: `Ok` with the operation's
    /// result, or `Err` with the host's error.
    ///
    /// # Errors
    ///
    /// [`ClientError::RequestTooLong`] if the request's line is over 1 MiB,
    /// [`ClientError::Timeout`] if the answer hasn't arrived within the timeout,
    /// [`ClientError::Unusable`] if an earlier request failed, and the other [`ClientError`]s
    /// if the connection breaks or the answer is malformed, over 16 MiB, or answers another
    /// request.
    ///
    /// Any error except `RequestTooLong`, which is checked before anything is sent, closes the
    /// connection.
    pub fn request(
        &mut self,
        op: &str,
        args: Option<Json>,
    ) -> Result<Result<Json, ErrorAnswer>, ClientError> {
        let stream = self.stream.as_mut().ok_or(ClientError::Unusable)?;
        let id = self.next_id;
        self.next_id += 1;
        let line = Request {
            id,
            op: op.to_owned(),
            args,
        }
        .to_line();
        // The cap doesn't count the line's `\n`.
        if line.len() - 1 > MAX_REQUEST_LINE {
            return Err(ClientError::RequestTooLong);
        }
        match exchange(stream, id, &line, self.timeout) {
            Ok(answer) => Ok(answer.result),
            Err(error) => {
                self.stream = None;
                Err(error)
            }
        }
    }

    /// [`connect`](Self::connect) with the user to compare the host's against and the time to
    /// wait for the hello's answer. Tests pass another user to see the check refuse a host
    /// without creating a real one, and a short wait.
    #[cfg_attr(
        unix,
        expect(
            clippy::trivially_copy_pass_by_ref,
            reason = "a user id on Unix, but a security identifier's bytes on Windows"
        )
    )]
    fn connect_as(
        discovery: &Discovery,
        client_name: &str,
        own_user: &platform::User,
        hello_timeout: Duration,
    ) -> Result<Self, ClientError> {
        if discovery.protocol != PROTOCOL {
            return Err(ClientError::UnsupportedProtocol {
                host: discovery.protocol,
            });
        }
        let stream = platform::open(&discovery.address)?;
        // On Windows this also checks the pipe's server is the `pid` in `discovery`.
        if platform::server_user(&stream, discovery)? != *own_user {
            return Err(ClientError::NotSameUser);
        }
        let mut stream = BufReader::new(Timed {
            stream,
            deadline: None,
        });
        let host = hello(&mut stream, discovery, client_name, hello_timeout)?;
        Ok(Self {
            stream: Some(stream),
            timeout: Self::DEFAULT_TIMEOUT,
            next_id: HELLO_ID + 1,
            host,
        })
    }
}

/// The hello's request id; requests count up from the next one.
const HELLO_ID: u64 = 1;

/// Sends the hello and reads the host's answer to it.
fn hello(
    stream: &mut BufReader<Timed>,
    discovery: &Discovery,
    client_name: &str,
    timeout: Duration,
) -> Result<HelloAnswer, ClientError> {
    let line = Hello {
        id: HELLO_ID,
        token: discovery.token.clone(),
        protocol: PROTOCOL,
        client: client_name.to_owned(),
    }
    .to_line();
    let ok = exchange(stream, HELLO_ID, &line, timeout)?
        .result
        .map_err(ClientError::HelloRefused)?;
    let host = HelloAnswer::from_json(&ok).map_err(ClientError::BadAnswer)?;
    if host.protocol != PROTOCOL {
        return Err(ClientError::UnsupportedProtocol {
            host: host.protocol,
        });
    }
    Ok(host)
}

/// Writes one request line and reads the answer to it, which must carry the request's `id`,
/// all within `timeout`.
fn exchange(
    stream: &mut BufReader<Timed>,
    id: u64,
    line: &str,
    timeout: Duration,
) -> Result<Answer, ClientError> {
    stream.get_mut().start(timeout);
    stream
        .get_mut()
        .write_all(line.as_bytes())
        .map_err(write_error)?;
    let answer = read_line(stream, MAX_ANSWER_LINE)
        .map_err(read_error)?
        .ok_or(ClientError::Closed)?;
    let answer = Answer::from_line(&answer).map_err(ClientError::BadAnswer)?;
    if answer.id != id {
        return Err(ClientError::WrongId {
            sent: id,
            got: answer.id,
        });
    }
    Ok(answer)
}

fn write_error(error: io::Error) -> ClientError {
    if error.kind() == io::ErrorKind::TimedOut {
        ClientError::Timeout
    } else if platform::is_closed(&error) {
        ClientError::Closed
    } else {
        ClientError::Io(error)
    }
}

fn read_error(error: LineError) -> ClientError {
    match error {
        LineError::Io(io_error) if io_error.kind() == io::ErrorKind::TimedOut => {
            ClientError::Timeout
        }
        LineError::Io(io_error) if platform::is_closed(&io_error) => ClientError::Closed,
        LineError::TooLong | LineError::Truncated | LineError::NotUtf8 | LineError::Io(_) => {
            ClientError::Line(error)
        }
    }
}

/// The platform's stream with a deadline on its reads and writes, so a whole exchange waits at
/// most its timeout however the host splits its answer.
#[derive(Debug)]
struct Timed {
    stream: platform::Stream,
    /// `None` means no deadline.
    deadline: Option<Instant>,
}

impl Timed {
    /// Starts an exchange that may take `timeout`.
    fn start(&mut self, timeout: Duration) {
        self.deadline = now().checked_add(timeout);
    }

    /// The time left before the deadline, never zero: `None` if there is no deadline, or a
    /// [`io::ErrorKind::TimedOut`] error once it has passed.
    fn time_left(&self) -> io::Result<Option<Duration>> {
        let Some(deadline) = self.deadline else {
            return Ok(None);
        };
        let left = deadline.saturating_duration_since(now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Some(left))
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.time_left()?;
        platform::read(&mut self.stream, buf, left)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let left = self.time_left()?;
        platform::write(&mut self.stream, buf, left)
    }

    /// Writes go straight to the socket or pipe, so there is nothing to flush.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "a request's timeout is wall time; the client is a command line's, not engine code"
)]
fn now() -> Instant {
    Instant::now()
}

/// Why the client couldn't connect, or couldn't get an answer.
#[derive(Debug)]
pub enum ClientError {
    /// The host speaks another protocol version than this client.
    UnsupportedProtocol {
        /// The host's version.
        host: u32,
    },
    /// `channel.json`'s address isn't a local socket path or pipe name.
    BadAddress(String),
    /// Connecting failed. With [`io::ErrorKind::NotFound`] or
    /// [`io::ErrorKind::ConnectionRefused`] the app isn't running with dev mode on, or it closed
    /// the channel; on Windows the host may also be serving all the connections it takes.
    Unreachable(io::Error),
    /// The host's user couldn't be read.
    PeerCheck(io::Error),
    /// The other end runs as another user, so it isn't the user's app.
    NotSameUser,
    /// On Windows, the pipe's server isn't the process `channel.json` names.
    WrongProcess {
        /// The `pid` in `channel.json`.
        expected: u32,
        /// The pipe server's process id.
        actual: u32,
    },
    /// The host refused the hello, such as for a wrong token or protocol.
    HelloRefused(ErrorAnswer),
    /// A request's line is longer than the host reads (1 MiB).
    RequestTooLong,
    /// The host closed the connection before answering.
    Closed,
    /// The answer's line couldn't be read: over 16 MiB, cut off, or not UTF-8.
    Line(LineError),
    /// The answer isn't a valid answer.
    BadAnswer(ParseError),
    /// The answer carries another request's id.
    WrongId {
        /// The id of the request sent.
        sent: u64,
        /// The id in the answer.
        got: u64,
    },
    /// The host didn't read the request or finish its answer within the timeout.
    Timeout,
    /// An earlier request failed after it started, so the client closed the connection.
    Unusable,
    /// Writing to the host failed.
    Io(io::Error),
}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<LineError> for ClientError {
    fn from(error: LineError) -> Self {
        Self::Line(error)
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedProtocol { host } => write!(
                f,
                "the app speaks protocol {host} and this client speaks {PROTOCOL}; use a matching version"
            ),
            Self::BadAddress(address) => write!(f, "{address:?} isn't a local channel address"),
            Self::Unreachable(error) => {
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) {
                    write!(f, "the app isn't running with dev mode on ({error})")
                } else {
                    write!(f, "can't connect to the app's channel: {error}")
                }
            }
            Self::PeerCheck(error) => write!(f, "can't read the channel host's user: {error}"),
            Self::NotSameUser => f.write_str("the channel's host runs as another user"),
            Self::WrongProcess { expected, actual } => write!(
                f,
                "the channel's pipe belongs to process {actual}, not the app's process {expected}"
            ),
            Self::HelloRefused(error) => write!(f, "the app refused the connection: {error}"),
            Self::RequestTooLong => write!(f, "the request is over {MAX_REQUEST_LINE} bytes"),
            Self::Closed => f.write_str("the app closed the connection"),
            Self::Line(error) => write!(f, "can't read the answer: {error}"),
            Self::BadAnswer(error) => write!(f, "the answer is malformed: {error}"),
            Self::WrongId { sent, got } => {
                write!(f, "the answer to request {sent} has id {got}")
            }
            Self::Timeout => f.write_str("the app didn't answer in time; it may be busy or stuck"),
            Self::Unusable => {
                f.write_str("an earlier request failed, so the connection is closed; connect again")
            }
            Self::Io(error) => write!(f, "can't write to the app: {error}"),
        }
    }
}

impl std::error::Error for ClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unreachable(error) | Self::PeerCheck(error) | Self::Io(error) => Some(error),
            Self::HelloRefused(error) => Some(error),
            Self::Line(error) => Some(error),
            Self::BadAnswer(error) => Some(error),
            Self::UnsupportedProtocol { .. }
            | Self::BadAddress(_)
            | Self::NotSameUser
            | Self::WrongProcess { .. }
            | Self::RequestTooLong
            | Self::Closed
            | Self::WrongId { .. }
            | Self::Timeout
            | Self::Unusable => None,
        }
    }
}

#[cfg(test)]
mod tests;
