//! A WebSocket's TCP connection, read on a thread of its own so that the connection's thread
//! can wait for the server and for the plugin's sends at once.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::thread;

use achart_abi::HostError;

use super::inbox::Inbox;
use super::{LiveStream, Tuning, failed};

/// The stream under a WebSocket, and under its TLS. Reads take what the reader's thread put in
/// the [`Inbox`], and writes go to the TCP connection directly. TLS sits above it, so
/// rustls hands over what it has already decrypted before it asks this stream for more.
///
/// Dropping it shuts the TCP connection down, which ends the reader.
#[derive(Debug)]
pub(super) struct Link {
    tcp: TcpStream,
    inbox: Arc<Inbox>,
}

impl Link {
    /// Starts reading `tcp` into `inbox` on a new thread, which holds `live` until it ends.
    pub(super) fn start(
        tcp: TcpStream,
        inbox: Arc<Inbox>,
        tuning: Tuning,
        live: Arc<LiveStream>,
    ) -> Result<Self, HostError> {
        let mut reading = tcp
            .try_clone()
            .map_err(|error| failed(format!("the socket couldn't be shared: {error}")))?;
        // Without `TCP_NODELAY` a small send could wait for the server to acknowledge the one
        // before, which servers put off by up to 40 ms.
        tcp.set_nodelay(true)
            .and_then(|()| tcp.set_write_timeout(Some(tuning.idle)))
            .map_err(|error| failed(format!("the socket couldn't be set up: {error}")))?;
        let link = Self {
            tcp,
            inbox: Arc::clone(&inbox),
        };
        thread::Builder::new()
            .name("achart-websocket-reader".into())
            .spawn(move || {
                let _live = live;
                // Returns once the server closes the connection, the link is dropped, or the
                // connection breaks.
                let copied = io::copy(&mut reading, &mut Delivery(&inbox));
                inbox.end_received(copied.err());
            })
            .map_err(|error| failed(format!("the connection's reader didn't start: {error}")))?;
        Ok(link)
    }
}

impl Read for Link {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inbox.read(buf)
    }
}

impl Write for Link {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        // A TCP stream buffers nothing.
        Ok(())
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.inbox.stop_reader();
        // It fails if the connection is gone already, which has ended the reader too.
        let _gone = self.tcp.shutdown(Shutdown::Both);
    }
}

/// Writes the server's bytes to the inbox.
struct Delivery<'a>(&'a Inbox);

impl Write for Delivery<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.deliver(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        // The inbox has the bytes already.
        Ok(())
    }
}
