//! A blocking client: connects to a host's channel, checks the host is the user's, says hello
//! and sends requests (ADR 0074).

use std::fmt;
use std::io::{self, BufReader, Write};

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
/// its answer arrives. After any [`ClientError`] the connection may be in the middle of a line;
/// drop the client and connect again.
#[derive(Debug)]
pub struct Client {
    stream: BufReader<platform::Stream>,
    next_id: u64,
    host: HelloAnswer,
}

impl Client {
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
    /// [`ClientError::HelloRefused`] if the host refuses the token, and the other
    /// [`ClientError`]s if the connection breaks or the host's answer is malformed.
    pub fn connect(discovery: &Discovery, client_name: &str) -> Result<Self, ClientError> {
        let own_user = platform::current_user()?;
        Self::connect_as(discovery, client_name, &own_user)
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
    /// [`ClientError::RequestTooLong`] if the request's line is over 1 MiB, and the other
    /// [`ClientError`]s if the connection breaks or the answer is malformed, over 16 MiB, or
    /// answers another request.
    pub fn request(
        &mut self,
        op: &str,
        args: Option<Json>,
    ) -> Result<Result<Json, ErrorAnswer>, ClientError> {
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
        Ok(exchange(&mut self.stream, id, &line)?.result)
    }

    /// [`connect`](Self::connect) with the user to compare the host's against. Tests pass
    /// another user to see the check refuse a host without creating a real one.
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
        let mut stream = BufReader::new(stream);
        let host = hello(&mut stream, discovery, client_name)?;
        Ok(Self {
            stream,
            next_id: HELLO_ID + 1,
            host,
        })
    }
}

/// The hello's request id; requests count up from the next one.
const HELLO_ID: u64 = 1;

/// Sends the hello and reads the host's answer to it.
fn hello(
    stream: &mut BufReader<platform::Stream>,
    discovery: &Discovery,
    client_name: &str,
) -> Result<HelloAnswer, ClientError> {
    let line = Hello {
        id: HELLO_ID,
        token: discovery.token.clone(),
        protocol: PROTOCOL,
        client: client_name.to_owned(),
    }
    .to_line();
    let ok = exchange(stream, HELLO_ID, &line)?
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

/// Writes one request line and reads the answer to it, which must carry the request's `id`.
fn exchange(
    stream: &mut BufReader<platform::Stream>,
    id: u64,
    line: &str,
) -> Result<Answer, ClientError> {
    let writer = stream.get_mut();
    writer.write_all(line.as_bytes())?;
    writer.flush()?;
    let answer = read_line(stream, MAX_ANSWER_LINE)?.ok_or(ClientError::Closed)?;
    let answer = Answer::from_line(&answer).map_err(ClientError::BadAnswer)?;
    if answer.id != id {
        return Err(ClientError::WrongId {
            sent: id,
            got: answer.id,
        });
    }
    Ok(answer)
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
            | Self::WrongId { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests;
