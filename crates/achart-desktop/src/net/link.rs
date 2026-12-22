//! A WebSocket's TCP connection, read on a thread of its own so that the connection's thread
//! can wait for the server and for the plugin's sends at once.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use achart_abi::HostError;

use super::inbox::Inbox;
use super::{LiveStream, Tuning, failed};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::end_read;

/// The stream under a WebSocket, and under its TLS. Reads take what the reader's thread put in
/// the [`Inbox`], and writes go to the TCP connection directly. TLS sits above it, so
/// rustls hands over what it has already decrypted before it asks this stream for more.
///
/// Dropping it shuts the TCP connection down and ends the reader, even while the server keeps
/// its side open and sends nothing.
#[derive(Debug)]
pub(super) struct Link {
    tcp: Arc<TcpStream>,
    inbox: Arc<Inbox>,
    reader: JoinHandle<()>,
}

impl Link {
    /// Starts reading `tcp` into `inbox` on a new thread, which holds `live` until it ends.
    pub(super) fn start(
        tcp: TcpStream,
        inbox: Arc<Inbox>,
        tuning: Tuning,
        live: Arc<LiveStream>,
    ) -> Result<Self, HostError> {
        // Without `TCP_NODELAY` a small send could wait for the server to acknowledge the one
        // before, which servers put off by up to 40 ms.
        tcp.set_nodelay(true)
            .and_then(|()| tcp.set_write_timeout(Some(tuning.idle)))
            .map_err(|error| failed(format!("the socket couldn't be set up: {error}")))?;
        let tcp = Arc::new(tcp);
        let reading = Arc::clone(&tcp);
        let delivering = Arc::clone(&inbox);
        let reader = thread::Builder::new()
            .name("achart-websocket-reader".into())
            .spawn(move || {
                let _live = live;
                // Returns once the server closes the connection, the link is dropped, or the
                // connection breaks.
                let copied = io::copy(&mut &*reading, &mut Delivery(&delivering));
                delivering.end_received(copied.err());
            })
            .map_err(|error| failed(format!("the connection's reader didn't start: {error}")))?;
        Ok(Self { tcp, inbox, reader })
    }
}

impl Read for Link {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inbox.read(buf)
    }
}

impl Write for Link {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.tcp).write(buf)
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
        end_read(&self.tcp, &self.reader);
    }
}

/// Does nothing: outside Windows the shutdown has ended the reader's blocked read.
#[cfg(not(windows))]
const fn end_read(_tcp: &TcpStream, _reader: &JoinHandle<()>) {}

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
