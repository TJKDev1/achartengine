//! Where connections leave requests for the event loop, and wait for its answers.

use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError};

use achart_dev_channel::{Answer, ErrorAnswer, Json, Request};

use crate::net::Wake;

/// The requests waiting for the event loop. A connection's thread [`ask`](Self::ask)s and
/// blocks until the loop answers through the [`Pending`] it [`take`](Self::take)s.
#[derive(Debug)]
pub(crate) struct Inbox {
    queue: Mutex<Queue>,
    /// Rung for each batch of requests; the loop clears it before taking them.
    wake: Wake,
}

#[derive(Debug, Default)]
struct Queue {
    requests: Vec<Pending>,
    /// Set when the channel closes. The flag shares the lock with `requests`, so no request
    /// arrives after [`Inbox::close`] has dropped the waiting ones.
    closed: bool,
}

impl Inbox {
    pub(crate) fn new(wake: Wake) -> Self {
        Self {
            queue: Mutex::new(Queue::default()),
            wake,
        }
    }

    /// Hands `request`, from the client that said hello as `client`, to the event loop and waits
    /// for its answer. `None` if the channel closed before the loop answered.
    pub(crate) fn ask(&self, request: Request, client: &str) -> Option<Answer> {
        let id = request.id;
        let (reply, answer) = mpsc::channel();
        {
            let mut queue = self.lock();
            if queue.closed {
                return None;
            }
            queue.requests.push(Pending {
                request,
                client: client.to_owned(),
                reply,
            });
        }
        self.wake.ring();
        let finish = answer.recv().ok()?;
        Some(Answer {
            id,
            result: finish(),
        })
    }

    /// The requests that arrived since the last take, in order, or `None` once the channel has
    /// closed.
    pub(crate) fn take(&self) -> Option<Vec<Pending>> {
        let mut queue = self.lock();
        (!queue.closed).then(|| std::mem::take(&mut queue.requests))
    }

    /// Whether the channel has closed.
    pub(crate) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Closes the inbox: the requests still waiting are dropped, which ends their connections'
    /// waits, and the loop is woken to see it closed.
    pub(crate) fn close(&self) {
        let dropped = {
            let mut queue = self.lock();
            queue.closed = true;
            std::mem::take(&mut queue.requests)
        };
        // Dropped after the lock is released: each drop ends a connection's wait.
        drop(dropped);
        self.wake.ring();
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A request waiting for the event loop's answer.
#[derive(Debug)]
pub(crate) struct Pending {
    pub(crate) request: Request,
    /// The name the client said hello with, which a permission prompt it opens shows.
    pub(crate) client: String,
    reply: Sender<Finish>,
}

/// The blocking part of an answer. The connection thread runs it before taking
/// another request and joins before the channel releases its lock.
pub(crate) type Finish = Box<dyn FnOnce() -> Result<Json, ErrorAnswer> + Send>;

impl Pending {
    /// Sends the answer back to the request's connection, which writes it.
    pub(crate) fn answer(self, finish: Finish) {
        // The connection may have closed meanwhile, and then no one waits for the answer.
        drop(self.reply.send(finish));
    }
}
