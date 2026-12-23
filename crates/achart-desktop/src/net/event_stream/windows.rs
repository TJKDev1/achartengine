//! An event stream's connection on Windows, whose shutdown ends a read that already waits.
//! ureq's own connection leaves such a read until the server sends something (ADR 0072).

use std::io::{self, Read as _, Write as _};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, Weak};
use std::thread;

use ureq::config::Config;
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectProxyConnector, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout,
    RustlsConnector, ShutdownHandle, Transport,
};
use ureq::{Agent, Error, Timeout};

use crate::net::interrupt::shut_down;

/// An agent with `config` for one event stream, whose shutdown ends a read that already waits.
pub(in crate::net) fn interruptible_agent(config: &Config) -> Agent {
    // The chain of ureq's `DefaultConnector` with our TCP connector in place of its own. Its links
    // that report a missing SOCKS or TLS feature are left out.
    let connector =
        ().chain(ConnectProxyConnector::default())
            .chain(TcpConnector)
            .chain(RustlsConnector::default());
    Agent::with_parts(config.clone(), connector, DefaultResolver::default())
}

/// Opens a TCP connection, unless the chain has one through a proxy already.
#[derive(Debug)]
struct TcpConnector;

impl<In: Transport> Connector<In> for TcpConnector {
    type Out = Either<In, Connection>;

    fn connect(
        &self,
        details: &ConnectionDetails<'_>,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, Error> {
        if let Some(proxied) = chained {
            return Ok(Some(Either::A(proxied)));
        }
        let tcp = connect_to_first(&details.addrs, details.timeout)?;
        tcp.set_nodelay(details.config.no_delay())?;
        let socket = Arc::new(Socket(Arc::new(tcp)));
        let handle: Weak<Socket> = Arc::downgrade(&socket);
        (details.register_shutdown)(handle)?;
        let buffers = LazyBuffers::new(
            details.config.input_buffer_size(),
            details.config.output_buffer_size(),
        );
        Ok(Some(Either::B(Connection { socket, buffers })))
    }
}

/// Opens a connection to the first of `addrs` that answers, all within `timeout`. Each address
/// gets half of the time the ones before it left, and the last gets all of it.
fn connect_to_first(addrs: &[SocketAddr], timeout: NextTimeout) -> Result<TcpStream, Error> {
    let timeout = in_time(timeout)?;
    let mut last_error = io::Error::from(io::ErrorKind::AddrNotAvailable);
    for (addr, tried) in addrs.iter().zip(1_u32..) {
        let left = u32::try_from(addrs.len()).unwrap_or(u32::MAX) - tried;
        let halvings = if left == 0 { tried - 1 } else { tried };
        let opened = match timeout.not_zero() {
            Some(timeout) => {
                TcpStream::connect_timeout(addr, *timeout / 2_u32.saturating_pow(halvings))
            }
            None => TcpStream::connect(addr),
        };
        match opened {
            Ok(tcp) => return Ok(tcp),
            Err(error) => last_error = error,
        }
    }
    Err(socket_error(last_error, Timeout::Connect))
}

/// A connection, which ureq reads and writes through buffers.
#[derive(Debug)]
struct Connection {
    socket: Arc<Socket>,
    buffers: LazyBuffers,
}

impl Transport for Connection {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), Error> {
        let timeout = in_time(timeout.for_write())?;
        let mut tcp = &*self.socket.0;
        tcp.set_write_timeout(timeout.not_zero().map(|timeout| *timeout))?;
        let output = self.buffers.output().get(..amount).unwrap_or_default();
        tcp.write_all(output)
            .map_err(|error| socket_error(error, timeout.reason))
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        let timeout = in_time(timeout.for_read())?;
        let mut tcp = &*self.socket.0;
        tcp.set_read_timeout(timeout.not_zero().map(|timeout| *timeout))?;
        let read = tcp
            .read(self.buffers.input_append_buf())
            .map_err(|error| socket_error(error, timeout.reason))?;
        self.buffers.input_appended(read);
        Ok(read > 0)
    }

    /// ureq asks before it uses a kept connection again. An event stream takes its connection
    /// for itself, so this one is never kept.
    fn is_open(&mut self) -> bool {
        false
    }
}

/// `timeout`, or its error if no time is left. `NextTimeout::not_zero` would give another second.
fn in_time(timeout: NextTimeout) -> Result<NextTimeout, Error> {
    if timeout.after.is_zero() {
        Err(Error::Timeout(timeout.reason))
    } else {
        Ok(timeout)
    }
}

/// Turns a socket's `error` into ureq's: a timeout for `reason` if the operation ran out of time,
/// and otherwise the I/O error.
fn socket_error(error: io::Error, reason: Timeout) -> Error {
    if matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) {
        Error::Timeout(reason)
    } else {
        Error::Io(error)
    }
}

/// A connection's socket, as the handle ureq shuts it down by.
///
/// Only the [`Connection`] owns it, and the agent has a weak reference. The inner `Arc` lets the
/// thread that shuts the socket down keep it open, and see from the count when the stream's
/// thread has dropped the connection.
#[derive(Debug)]
struct Socket(Arc<TcpStream>);

impl ShutdownHandle for Socket {
    fn shutdown(&self) {
        let tcp = Arc::clone(&self.0);
        // On a thread of its own, because the event loop calls this and mustn't wait. Once the
        // stream's thread drops the connection, `tcp` is the last handle.
        let started = thread::Builder::new()
            .name("achart-interrupt".into())
            .spawn(move || shut_down(&tcp, || Arc::strong_count(&tcp) == 1));
        if started.is_err() {
            // Without a thread to wait on, only refuse later reads. One that already waits stays
            // until the server sends something or the read times out.
            let _gone = self.0.shutdown(Shutdown::Both);
        }
    }
}
