//! A WebSocket's two threads on a real connection, with and without TLS: how soon a send goes
//! out, that an idle connection wakes no thread, large messages, messages that share a TLS
//! record, and how a connection closes.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use achart_abi::SocketMessage;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig, ServerConnection, StreamOwned};
use tungstenite::{Message, WebSocket};

use super::super::tls::Tls;
use super::{
    Log, PATIENCE, SHORT, Seen, TUNING, TestNetwork, TestSocket, Tuning, deliver_until, network,
    now, read_close_code, socket_job, ws_server,
};

/// A self-signed certificate for 127.0.0.1, and its key, which nothing but these tests trusts.
/// Made with `openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -days 36500 -nodes
/// -subj /CN=localhost -addext subjectAltName=IP:127.0.0.1 -addext
/// basicConstraints=critical,CA:FALSE`.
const CERTIFICATE: &[u8] = include_bytes!("localhost-cert.der");
const KEY: &[u8] = include_bytes!("localhost-key.der");

/// Larger than what the two ends of a connection buffer, so it goes out in many writes.
const LARGE: usize = 8 << 20;

/// Under the 45 ms a send takes when its thread polls every 50 ms, with room for a busy machine.
const PROMPT: Duration = Duration::from_millis(30);

/// Limits that let a [`LARGE`] message through, and waits that let a busy machine send it.
const ROOMY: Tuning = Tuning {
    idle: Duration::from_secs(10),
    ping_after: Duration::from_secs(10),
    unread_bytes: 2 * LARGE,
    queued_send_bytes: 2 * LARGE,
    ..TUNING
};

/// Whether a connection goes over TLS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Ws,
    Wss,
}

/// Starts a connection to the server on `port`.
fn start(tuning: Tuning, port: u16, scheme: Scheme) -> (TestNetwork, Receiver<()>, Log, u64) {
    let (mut net, rings) = network(tuning);
    let mut job = socket_job(port, &[]);
    if scheme == Scheme::Wss {
        net.tls.websocket.set(Ok(trusting_client())).unwrap();
        job.url = job.url.replace("ws://", "wss://");
        job.secure = true;
    }
    let log = Log::default();
    let id = net.start_socket(job, TestSocket(log.clone()));
    (net, rings, log, id)
}

/// As [`start`], and waits for the connection to open.
fn open(tuning: Tuning, port: u16, scheme: Scheme) -> (TestNetwork, Receiver<()>, Log, u64) {
    let (mut net, rings, log, id) = start(tuning, port, scheme);
    deliver_until(&mut net, &rings, || !log.seen().is_empty());
    assert_eq!(
        log.seen(),
        [Seen::Opened(String::new())],
        "the connection opened"
    );
    (net, rings, log, id)
}

/// The network's own TLS settings, except that they trust [`CERTIFICATE`] alone.
fn trusting_client() -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(CERTIFICATE)).unwrap();
    let platform = Tls::new().websocket().unwrap();
    let config = ClientConfig::builder_with_provider(Arc::clone(platform.crypto_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

/// As [`ws_server`], over TLS.
fn wss_server(
    script: impl FnOnce(&mut WebSocket<StreamOwned<ServerConnection, TcpStream>>) + Send + 'static,
) -> u16 {
    let provider = Arc::clone(Tls::new().websocket().unwrap().crypto_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(CERTIFICATE)],
            PrivatePkcs8KeyDer::from(KEY).into(),
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        let tls = ServerConnection::new(Arc::new(config)).unwrap();
        script(&mut tungstenite::accept(StreamOwned::new(tls, tcp)).unwrap());
    });
    port
}

/// Tells the test when each text message arrives, until the connection ends.
fn time_arrivals<S: Read + Write>(socket: &mut WebSocket<S>, arrivals: &mpsc::Sender<Instant>) {
    while let Ok(Message::Text(_)) = socket.read() {
        arrivals.send(now()).unwrap();
    }
}

/// Sends the first message back.
fn echo<S: Read + Write>(socket: &mut WebSocket<S>) {
    let message = loop {
        let message = socket.read().unwrap();
        // A client held up by a busy machine may ping first.
        if !message.is_ping() {
            break message;
        }
    };
    socket.send(message).unwrap();
    let _closed = socket.read();
}

/// The median wait of 21 sends on a quiet connection, so that a few sends a busy machine held
/// up don't count.
fn median_send_wait(port: u16, scheme: Scheme, arrivals: &Receiver<Instant>) -> Duration {
    let (mut net, rings, _log, id) = open(Tuning::DESKTOP, port, scheme);
    let mut waits: Vec<Duration> = (0..21)
        .map(|_| {
            // Lets the connection's thread go back to waiting for the server.
            let _quiet = rings.recv_timeout(Duration::from_millis(5));
            let sent = now();
            net.send_message(id, SocketMessage::Text("order"));
            arrivals.recv_timeout(PATIENCE).unwrap() - sent
        })
        .collect();
    waits.sort_unstable();
    waits[10]
}

#[test]
fn a_send_on_a_quiet_connection_goes_out_at_once() {
    let (sent, arrivals) = mpsc::channel();
    let (port, _offered) = ws_server(None, move |socket| time_arrivals(socket, &sent));
    let wait = median_send_wait(port, Scheme::Ws, &arrivals);
    assert!(wait < PROMPT, "it took {wait:?}");
}

#[test]
fn a_send_on_a_quiet_tls_connection_goes_out_at_once() {
    let (sent, arrivals) = mpsc::channel();
    let port = wss_server(move |socket| time_arrivals(socket, &sent));
    let wait = median_send_wait(port, Scheme::Wss, &arrivals);
    assert!(wait < PROMPT, "it took {wait:?}");
}

#[test]
fn an_idle_connection_wakes_no_thread() {
    let (port, _offered) = ws_server(None, |socket| {
        let _closed = read_close_code(socket);
    });
    let (mut net, rings, _log, id) = open(Tuning::DESKTOP, port, Scheme::Ws);
    let inbox = Arc::clone(&net.sockets[&id].inbox);
    let mut idle = inbox.wait_checks();
    // The first checks may still be the end of opening the connection. A thread that polls
    // never stands still for this long.
    let stood_still = (0..20).any(|_| {
        let _quiet = rings.recv_timeout(SHORT * 2);
        let before = std::mem::replace(&mut idle, inbox.wait_checks());
        idle == before
    });
    assert!(stood_still, "the thread keeps waking");
    assert!(idle > 0, "the handshake's waits are counted");

    net.send_message(id, SocketMessage::Text("order"));
    let woke = (0..100).any(|_| {
        let _quiet = rings.recv_timeout(Duration::from_millis(50));
        inbox.wait_checks() > idle
    });
    assert!(woke, "a send wakes the thread");
}

#[test]
fn a_large_message_goes_both_ways() {
    // Bytes that vary, so a lost or reordered piece shows.
    let message: Vec<u8> = (0..LARGE).map(|n| n.to_le_bytes()[n % 3]).collect();
    let (ws, _offered) = ws_server(None, echo);
    for (port, scheme) in [(ws, Scheme::Ws), (wss_server(echo), Scheme::Wss)] {
        let (mut net, rings, log, id) = open(ROOMY, port, scheme);
        net.send_message(id, SocketMessage::Binary(&message));
        deliver_until(&mut net, &rings, || log.seen().len() > 1);
        assert!(
            log.seen()[1] == Seen::Binary(message.clone()),
            "the echo is the message, over {scheme:?}"
        );
    }
}

#[test]
fn messages_that_share_a_tls_record_all_arrive() {
    let port = wss_server(|socket| {
        // `write` only queues, so the flush puts all three in one record. Nothing follows it
        // that could wake the client for what rustls still holds.
        for text in ["a", "b", "c"] {
            socket.write(Message::text(text)).unwrap();
        }
        socket.flush().unwrap();
        let _closed = socket.read();
    });
    let (mut net, rings, log, _id) = start(TUNING, port, Scheme::Wss);
    deliver_until(&mut net, &rings, || log.seen().len() == 4);
    let texts = ["a", "b", "c"].map(|text| Seen::Text(text.into()));
    assert_eq!(log.seen()[1..], texts, "in order");
}

#[test]
fn a_close_goes_out_after_the_sends_before_it() {
    let (go, may_read) = mpsc::channel();
    let (sent, received) = mpsc::channel();
    let (port, _offered) = ws_server(None, move |socket| {
        may_read.recv_timeout(PATIENCE).unwrap();
        let message = socket.read().unwrap();
        sent.send((message.len(), read_close_code(socket))).unwrap();
    });
    let (mut net, _rings, _log, id) = open(ROOMY, port, Scheme::Ws);
    // The server doesn't read yet, so the send is still going out when the close comes.
    net.send_message(id, SocketMessage::Binary(&vec![7; LARGE]));
    net.close_stream(id);
    go.send(()).unwrap();
    assert_eq!(
        received.recv_timeout(PATIENCE * 2).unwrap(),
        (LARGE, Some(1000)),
        "the whole message, then the close frame"
    );
}

/// Closes the connection, and returns the error that ends the server's reads.
fn close_and_read_to_end<S: Read + Write>(socket: &mut WebSocket<S>) -> tungstenite::Error {
    socket.close(None).unwrap();
    loop {
        if let Err(error) = socket.read() {
            return error;
        }
    }
}

#[test]
fn a_servers_close_frame_is_answered() {
    let (sent, ends) = mpsc::channel();
    let wss_sent = sent.clone();
    let (ws, _offered) = ws_server(None, move |socket| {
        sent.send(close_and_read_to_end(socket)).unwrap();
    });
    let wss = wss_server(move |socket| wss_sent.send(close_and_read_to_end(socket)).unwrap());
    for (port, scheme) in [(ws, Scheme::Ws), (wss, Scheme::Wss)] {
        let (_net, _rings, _log, _id) = start(TUNING, port, scheme);
        let end = ends.recv_timeout(PATIENCE).unwrap();
        assert!(
            matches!(end, tungstenite::Error::ConnectionClosed),
            "the server sees a clean close over {scheme:?}: {end:?}"
        );
    }
}

#[test]
fn a_server_that_ignores_the_close_frame_is_left_after_the_wait() {
    let (sent, code) = mpsc::channel();
    let (release, held) = mpsc::channel::<()>();
    let (port, _offered) = ws_server(None, move |socket| {
        // The answer to a close frame goes out with the next read, which never comes.
        sent.send(read_close_code(socket)).unwrap();
        let _released = held.recv();
    });
    let tuning = Tuning {
        close_wait: SHORT,
        ..TUNING
    };
    let (mut net, _rings, _log, id) = open(tuning, port, Scheme::Ws);
    let started = now();
    net.close_stream(id);
    assert_eq!(code.recv_timeout(PATIENCE), Ok(Some(1000)), "its code");
    net.live.wait_until_none(PATIENCE);
    let waited = now() - started;
    assert_eq!(
        net.live.count(),
        0,
        "both of the connection's threads ended"
    );
    assert!(waited >= SHORT, "it waited for the server: {waited:?}");
    drop(release);
}

#[test]
fn dropping_the_network_doesnt_wait_for_a_silent_server() {
    let (release, held) = mpsc::channel::<()>();
    let (port, _offered) = ws_server(None, move |_socket| {
        let _released = held.recv();
    });
    let tuning = Tuning {
        close_wait: SHORT,
        ..TUNING
    };
    let (net, _rings, _log, _id) = open(tuning, port, Scheme::Ws);
    let live = Arc::clone(&net.live);
    let started = now();
    drop(net);
    let waited = now() - started;
    assert!(waited < TUNING.shutdown / 2, "it took {waited:?}");
    assert_eq!(live.count(), 0, "both of the connection's threads ended");
    drop(release);
}
