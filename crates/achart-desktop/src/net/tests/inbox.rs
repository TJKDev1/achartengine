//! The inbox on its own, with no TCP connection.

use std::io::{Error, ErrorKind as IoKind};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::super::inbox::{Inbox, KeepAlive, READ_AHEAD};
use super::super::socket::Control;
use super::{PATIENCE, SHORT, now};

/// Reads up to eight bytes.
fn read(inbox: &Inbox) -> Result<Vec<u8>, IoKind> {
    let mut buffer = [0; 8];
    inbox
        .read(&mut buffer)
        .map(|read| buffer[..read].to_vec())
        .map_err(|error| error.kind())
}

/// Delivers `bytes` on a thread of its own, since a full inbox holds it back, and returns where
/// its outcome arrives.
fn start_delivery(inbox: &Arc<Inbox>, bytes: &[u8]) -> mpsc::Receiver<Result<(), IoKind>> {
    let inbox = Arc::clone(inbox);
    let bytes = bytes.to_vec();
    let (sent, delivered) = mpsc::channel();
    thread::spawn(move || {
        let outcome = inbox.deliver(&bytes).map_err(|error| error.kind());
        let _gone = sent.send(outcome);
    });
    delivered
}

/// Delivers `bytes`, which the inbox has room for.
fn deliver(inbox: &Arc<Inbox>, bytes: &[u8]) {
    assert_eq!(
        start_delivery(inbox, bytes).recv_timeout(PATIENCE),
        Ok(Ok(())),
        "the inbox takes {} bytes",
        bytes.len()
    );
}

#[test]
fn a_command_breaks_off_a_read_only_once_the_connection_is_open() {
    let inbox = Inbox::new(SHORT);
    inbox.post(Control::Close);
    let started = now();
    assert_eq!(read(&inbox), Err(IoKind::WouldBlock), "nothing arrived");
    assert!(
        now() - started >= SHORT,
        "a handshake's read waits its whole time"
    );
    inbox.start_open(PATIENCE);
    let started = now();
    assert_eq!(read(&inbox), Err(IoKind::WouldBlock), "a command waits");
    assert!(
        now() - started < PATIENCE / 2,
        "an open connection's read stops for the command"
    );
    assert!(
        matches!(inbox.take_command(), Some(Control::Close)),
        "the command"
    );
    assert!(inbox.take_command().is_none(), "and no more");
}

#[test]
fn a_silence_is_pinged_once_and_then_goes_unanswered() {
    let inbox = Arc::new(Inbox::new(PATIENCE));
    assert_eq!(
        inbox.next_keep_alive(),
        KeepAlive::Wait,
        "a connection that is opening isn't pinged"
    );
    inbox.start_open(PATIENCE);
    assert_eq!(inbox.next_keep_alive(), KeepAlive::Wait, "just opened");

    // With a `ping_after` of zero, any silence is long enough to act on.
    inbox.start_open(Duration::ZERO);
    assert_eq!(inbox.next_keep_alive(), KeepAlive::Ping, "quiet");
    assert_eq!(inbox.next_keep_alive(), KeepAlive::GiveUp, "still quiet");
    deliver(&inbox, b"pong");
    assert_eq!(inbox.next_keep_alive(), KeepAlive::Wait, "an answer waits");
    assert_eq!(read(&inbox), Ok(b"pong".to_vec()), "the answer");
    assert_eq!(inbox.next_keep_alive(), KeepAlive::Ping, "quiet again");
}

#[test]
fn a_ping_and_an_answer_each_start_the_wait_over() {
    let wait = Duration::from_secs(1);
    let inbox = Arc::new(Inbox::new(PATIENCE));
    inbox.start_open(wait);
    assert_eq!(read(&inbox), Err(IoKind::WouldBlock), "a quiet server");
    assert_eq!(inbox.next_keep_alive(), KeepAlive::Ping, "after the wait");
    assert_eq!(
        inbox.next_keep_alive(),
        KeepAlive::Wait,
        "the server has time to answer"
    );
    deliver(&inbox, b"pong");
    assert_eq!(read(&inbox), Ok(b"pong".to_vec()), "the answer");
    assert_eq!(inbox.next_keep_alive(), KeepAlive::Wait, "after the answer");
}

#[test]
fn what_came_before_the_end_is_read_first() {
    let inbox = Arc::new(Inbox::new(PATIENCE));
    deliver(&inbox, b"last words");
    inbox.end_received(Some(Error::from(IoKind::ConnectionReset)));
    assert_eq!(read(&inbox), Ok(b"last wor".to_vec()), "a full buffer");
    assert_eq!(read(&inbox), Ok(b"ds".to_vec()), "the rest");
    assert_eq!(read(&inbox), Err(IoKind::ConnectionReset), "the failure");
    assert_eq!(read(&inbox), Ok(Vec::new()), "and the end");
}

#[test]
fn a_full_inbox_holds_the_reader_back() {
    let inbox = Arc::new(Inbox::new(PATIENCE));
    deliver(&inbox, &vec![0; READ_AHEAD - 1]);
    deliver(&inbox, &[1]);
    let delivered = start_delivery(&inbox, &[1]);
    assert!(delivered.recv_timeout(SHORT).is_err(), "one more waits");
    assert_eq!(read(&inbox).unwrap().len(), 8, "a read makes room");
    assert_eq!(
        delivered.recv_timeout(PATIENCE),
        Ok(Ok(())),
        "the byte that waited"
    );

    // The read took 8 bytes and the waiting byte took one place, so 7 fill it again.
    deliver(&inbox, &[0; 7]);
    let delivered = start_delivery(&inbox, &[1]);
    inbox.stop_reader();
    assert_eq!(
        delivered.recv_timeout(PATIENCE),
        Ok(Err(IoKind::BrokenPipe)),
        "a thread that has finished stops the reader"
    );
}
