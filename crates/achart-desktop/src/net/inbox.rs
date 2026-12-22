//! Where a WebSocket's thread waits for the server's bytes and the plugin's sends together.
//!
//! Three threads meet here. The event loop posts commands, the reader, which
//! [`Link`](super::link::Link) starts, delivers the server's bytes, and the connection's thread
//! takes both.

use std::collections::VecDeque;
use std::io::{self, Read as _};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::socket::Control;

/// How many of the server's bytes may wait for the connection's thread before the reader stops
/// taking more from the TCP connection, so a server that outpaces that thread backs up in its
/// socket: 64 KiB.
pub(super) const READ_AHEAD: usize = 65_536;

/// The commands and the server's bytes that the connection's thread hasn't taken yet.
#[derive(Debug)]
pub(super) struct Inbox {
    state: Mutex<State>,
    changed: Condvar,
}

/// What to do about a server that may have gone quiet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeepAlive {
    /// It hasn't been quiet for long enough.
    Wait,
    Ping,
    /// It was pinged and sent nothing since: fail the connection.
    GiveUp,
}

#[derive(Debug)]
struct State {
    commands: VecDeque<Control>,
    received: VecDeque<u8>,
    /// Set once the server sends nothing more.
    server_ended: bool,
    /// The error that ended the connection, until a read returns it.
    failure: Option<io::Error>,
    /// Set once the connection's thread has dropped the link, which stops the reader.
    link_dropped: bool,
    phase: Phase,
    /// How many times a waiting read has checked its condition, which it does on each wake. Only
    /// tests look at it, to see that nothing wakes an idle connection's thread.
    wait_checks: u64,
}

/// What a read waits for besides the server's bytes.
#[derive(Clone, Copy, Debug)]
enum Phase {
    /// The handshakes: each read waits this long, and commands wait until the connection is
    /// open.
    Opening(Duration),
    /// A read also stops for a command, and at `deadline`, when the server has been quiet for
    /// `ping_after`.
    Open {
        ping_after: Duration,
        deadline: Instant,
        /// Whether the server was pinged since its last byte.
        pinged: bool,
    },
    /// The close frame is out: reads wait for the server's close frame until this deadline.
    Closing(Instant),
}

impl Inbox {
    /// An empty inbox for a connection that is opening, whose reads wait up to `idle`.
    pub(super) fn new(idle: Duration) -> Self {
        Self {
            state: Mutex::new(State {
                commands: VecDeque::new(),
                received: VecDeque::new(),
                server_ended: false,
                failure: None,
                link_dropped: false,
                phase: Phase::Opening(idle),
                wait_checks: 0,
            }),
            changed: Condvar::new(),
        }
    }

    /// Queues `command`, and stops the read of the connection's thread if the connection is open.
    pub(super) fn post(&self, command: Control) {
        self.lock().commands.push_back(command);
        self.changed.notify_all();
    }

    /// The oldest command not taken yet.
    pub(super) fn take_command(&self) -> Option<Control> {
        self.lock().commands.pop_front()
    }

    /// From now on a command stops a read, and so does a server that is quiet for
    /// `ping_after`.
    pub(super) fn start_open(&self, ping_after: Duration) {
        self.lock().phase = Phase::Open {
            ping_after,
            deadline: now() + ping_after,
            pinged: false,
        };
    }

    /// From now on commands no longer stop a read, and reads give up once `wait` has passed in
    /// total.
    pub(super) fn start_closing(&self, wait: Duration) {
        self.lock().phase = Phase::Closing(now() + wait);
    }

    /// Whether the wait [`start_closing`](Self::start_closing) set has run out.
    pub(super) fn closing_ran_out(&self) -> bool {
        matches!(self.lock().phase, Phase::Closing(deadline) if time_until(deadline).is_zero())
    }

    /// The next step to keep an open connection alive. Returning [`KeepAlive::Ping`] counts as
    /// pinging: the server then has another `ping_after` to answer.
    pub(super) fn next_keep_alive(&self) -> KeepAlive {
        let mut state = self.lock();
        let heard = !state.received.is_empty();
        let Phase::Open {
            ping_after,
            deadline,
            pinged,
        } = &mut state.phase
        else {
            return KeepAlive::Wait;
        };
        if heard || !time_until(*deadline).is_zero() {
            KeepAlive::Wait
        } else if *pinged {
            KeepAlive::GiveUp
        } else {
            *pinged = true;
            *deadline = now() + *ping_after;
            KeepAlive::Ping
        }
    }

    /// Takes the server's next bytes into `buffer`, waiting as the connection's phase says.
    /// Returns 0 once the server has ended the connection.
    ///
    /// # Errors
    ///
    /// `WouldBlock` if the wait ended without a byte, or the error that broke the connection.
    pub(super) fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let state = self.lock();
        let timeout = state.phase.time_left();
        let (mut state, _timed_out) = self
            .changed
            .wait_timeout_while(state, timeout, |state| {
                state.wait_checks += 1;
                !state.read_should_stop()
            })
            .unwrap_or_else(PoisonError::into_inner);
        if !state.received.is_empty() {
            state.phase.restart_silence();
            let read = state.received.read(buffer);
            self.changed.notify_all();
            return read;
        }
        if let Some(failure) = state.failure.take() {
            return Err(failure);
        }
        if state.server_ended {
            return Ok(0);
        }
        Err(io::ErrorKind::WouldBlock.into())
    }

    /// Hands the connection's thread `bytes` from the server, once fewer than [`READ_AHEAD`]
    /// wait.
    ///
    /// # Errors
    ///
    /// `BrokenPipe` once that thread has dropped the link.
    pub(super) fn deliver(&self, bytes: &[u8]) -> io::Result<()> {
        let mut state = self
            .changed
            .wait_while(self.lock(), |state| {
                !state.link_dropped && state.received.len() >= READ_AHEAD
            })
            .unwrap_or_else(PoisonError::into_inner);
        if state.link_dropped {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        state.received.extend(bytes);
        self.changed.notify_all();
        Ok(())
    }

    /// The server sends nothing more, because of `failure` if there is one. Reads return the
    /// bytes that came before first.
    pub(super) fn end_received(&self, failure: Option<io::Error>) {
        let mut state = self.lock();
        state.server_ended = true;
        state.failure = failure;
        self.changed.notify_all();
    }

    /// The connection's thread has dropped the link: stop the reader.
    pub(super) fn stop_reader(&self) {
        self.lock().link_dropped = true;
        self.changed.notify_all();
    }

    /// How many times a waiting read has checked its condition.
    #[cfg(test)]
    pub(super) fn wait_checks(&self) -> u64 {
        self.lock().wait_checks
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// Whether a read should stop waiting: bytes or the end arrived, or a command needs the
    /// connection's thread.
    fn read_should_stop(&self) -> bool {
        let command_waits = matches!(self.phase, Phase::Open { .. }) && !self.commands.is_empty();
        command_waits || self.server_ended || !self.received.is_empty()
    }
}

impl Phase {
    /// How long a read that starts now may wait.
    fn time_left(&self) -> Duration {
        match self {
            Self::Opening(idle) => *idle,
            Self::Open { deadline, .. } | Self::Closing(deadline) => time_until(*deadline),
        }
    }

    /// The server sent something, so an open connection's silence starts over.
    fn restart_silence(&mut self) {
        match self {
            Self::Open {
                ping_after,
                deadline,
                pinged,
            } => {
                *deadline = now() + *ping_after;
                *pinged = false;
            }
            Self::Opening(_) | Self::Closing(_) => {}
        }
    }
}

/// How long it is until `deadline`, zero once it has passed.
fn time_until(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(now())
}

#[expect(
    clippy::disallowed_methods,
    reason = "the network keeps its own timeouts, since the host has no clock (ADR 0072)"
)]
fn now() -> Instant {
    Instant::now()
}
