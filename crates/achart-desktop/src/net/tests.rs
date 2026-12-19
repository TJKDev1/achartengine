//! The network against servers on 127.0.0.1, run in the test's own threads. None of them
//! reaches the internet.

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use achart_abi::{ErrorKind, HostError, HttpMethod, HttpResponse, SocketMessage};
use achart_host::{MAX_HTTP_RESPONSE_BYTES, StreamEnded};
use tungstenite::handshake::server::{Request, Response};
use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{Message, WebSocket};

use super::flow::Flow;

mod through_host;
use super::{CallSink, EventSink, HttpJob, Network, SocketSink, Tuning, Wake, socket::SocketJob};

/// Waits long enough that a loaded test runner doesn't trip them. The tests of a timeout
/// shorten only the wait they test.
const TUNING: Tuning = Tuning {
    connect: Duration::from_secs(5),
    idle: Duration::from_secs(5),
    request: Duration::from_secs(10),
    event_stream_idle: Duration::from_secs(5),
    ping_after: Duration::from_secs(5),
    poll: Duration::from_millis(10),
    unread_bytes: 1 << 20,
    unread_events: 100,
    queued_send_bytes: 64,
    max_streams: 4,
    http_workers: 2,
    plugin_in_flight: 6,
    plugin_queued: 8,
    shutdown: Duration::from_secs(5),
};

/// A wait the timeout tests shorten theirs to.
const SHORT: Duration = Duration::from_millis(200);

/// The plugin the tests send requests for.
const PLUGIN: &str = "test.plugin";

/// How long a test waits for something the network does before it fails.
const PATIENCE: Duration = Duration::from_secs(5);

type TestNetwork = Network<TestCall, TestSocket, TestEvents>;

/// A network with `tuning`, and the rings of its wake.
fn network(tuning: Tuning) -> (TestNetwork, Receiver<()>) {
    network_through(tuning, None)
}

/// A network with `tuning` whose secure connections go through `proxy`, and the rings of its
/// wake.
fn network_through(tuning: Tuning, proxy: Option<ureq::Proxy>) -> (TestNetwork, Receiver<()>) {
    let (rang, rings) = mpsc::channel();
    let wake = Wake::default();
    wake.set(move || {
        let _gone = rang.send(());
    });
    (Network::new(tuning, proxy, wake), rings)
}

/// Delivers the network's reports as they ring until `done` holds.
fn deliver_until(net: &mut TestNetwork, rings: &Receiver<()>, done: impl Fn() -> bool) {
    // 100 waits of at most 50 ms: PATIENCE.
    for _ in 0..100 {
        net.deliver();
        if done() {
            return;
        }
        let _quiet = rings.recv_timeout(Duration::from_millis(50));
    }
    panic!("the network didn't get there in time");
}

// What the network reported, which the tests read.

#[derive(Clone, Default)]
struct TestCall(Rc<RefCell<Option<Result<HttpResponse, HostError>>>>);

impl CallSink for TestCall {
    fn deliver(self, outcome: Result<HttpResponse, HostError>) {
        *self.0.borrow_mut() = Some(outcome);
    }
}

impl TestCall {
    fn outcome(&self) -> Option<Result<HttpResponse, HostError>> {
        self.0.borrow().clone()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Seen {
    Opened(String),
    Text(String),
    Binary(Vec<u8>),
    Closed(u16, String),
    Failed(ErrorKind),
    Response(u16, String),
    Body(Vec<u8>),
    Ended,
}

/// A log of reports. With `messages_wanted`, the host ends the stream after that many
/// messages or body pieces.
#[derive(Clone, Default)]
struct Log {
    seen: Rc<RefCell<Vec<Seen>>>,
    failure: Rc<RefCell<Option<HostError>>>,
    messages_wanted: Option<usize>,
}

impl Log {
    fn seen(&self) -> Vec<Seen> {
        self.seen.borrow().clone()
    }

    fn ended(&self) -> bool {
        self.seen
            .borrow()
            .last()
            .is_some_and(|seen| matches!(seen, Seen::Closed(..) | Seen::Failed(_) | Seen::Ended))
    }

    fn failure(&self) -> HostError {
        self.failure.borrow().clone().unwrap()
    }

    fn push(&self, seen: Seen) {
        self.seen.borrow_mut().push(seen);
    }

    /// Records a message, and says whether the host still wants the stream.
    fn message(&self, seen: Seen) -> Result<(), StreamEnded> {
        self.push(seen);
        let messages = self
            .seen
            .borrow()
            .iter()
            .filter(|seen| matches!(seen, Seen::Text(_) | Seen::Binary(_) | Seen::Body(_)))
            .count();
        if self
            .messages_wanted
            .is_some_and(|wanted| messages >= wanted)
        {
            Err(StreamEnded)
        } else {
            Ok(())
        }
    }

    fn fail(&self, error: HostError) {
        self.push(Seen::Failed(error.kind));
        *self.failure.borrow_mut() = Some(error);
    }
}

struct TestSocket(Log);

impl SocketSink for TestSocket {
    fn on_open(&mut self, protocol: &str) -> Result<(), StreamEnded> {
        self.0.push(Seen::Opened(protocol.into()));
        Ok(())
    }

    fn on_message(&mut self, message: SocketMessage<'_>) -> Result<(), StreamEnded> {
        self.0.message(match message {
            SocketMessage::Text(text) => Seen::Text(text.into()),
            SocketMessage::Binary(bytes) => Seen::Binary(bytes.into()),
        })
    }

    fn on_close(self, code: u16, reason: &str) {
        self.0.push(Seen::Closed(code, reason.into()));
    }

    fn on_fail(self, error: HostError) {
        self.0.fail(error);
    }
}

/// Refuses a response other than a 200, as `ServerEvents` does.
struct TestEvents(Log);

impl EventSink for TestEvents {
    fn on_response(&mut self, status: u16, content_type: &str) -> Result<(), StreamEnded> {
        self.0.push(Seen::Response(status, content_type.into()));
        if status == 200 {
            Ok(())
        } else {
            Err(StreamEnded)
        }
    }

    fn on_body(&mut self, bytes: &[u8]) -> Result<(), StreamEnded> {
        self.0.message(Seen::Body(bytes.into()))
    }

    fn on_end(self) {
        self.0.push(Seen::Ended);
    }

    fn on_fail(self, error: HostError) {
        self.0.fail(error);
    }
}

// Servers.

/// An HTTP server that answers each connection with the next of `responses` and closes it,
/// and sends the test each request it read.
pub(crate) fn http_server(responses: Vec<Vec<u8>>) -> (u16, Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sent, requests) = mpsc::channel();
    thread::spawn(move || {
        for response in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            let _gone = sent.send(request);
            // The client may hang up first, as when the body is too large.
            let _hung_up = stream.write_all(&response);
        }
    });
    (port, requests)
}

/// A response with `status`, `headers` and `body`, which closes the connection.
pub(crate) fn reply(status: &str, headers: &[&str], body: &[u8]) -> Vec<u8> {
    let mut head = format!("HTTP/1.1 {status}\r\nconnection: close\r\n");
    for header in headers {
        head.push_str(header);
        head.push_str("\r\n");
    }
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(format!("content-length: {}\r\n\r\n", body.len()).as_bytes());
    bytes.extend_from_slice(body);
    bytes
}

/// Reads a request's head and the body its `content-length` gives.
pub(crate) fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap() == 0 {
            return request;
        }
        request.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&request).to_ascii_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |length| length.trim().parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    request.extend_from_slice(&body);
    request
}

/// A server that accepts connections and hands them to the test without answering.
pub(crate) fn silent_server() -> (u16, Receiver<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sent, accepted) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            if sent.send(stream.unwrap()).is_err() {
                return;
            }
        }
    });
    (port, accepted)
}

/// A port nothing listens on.
fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Waits until the client closes `stream`.
pub(crate) fn wait_for_hang_up(mut stream: TcpStream) {
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    let mut buffer = [0; 1024];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return,
            Ok(_) => {}
            Err(error) => {
                assert!(
                    !matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ),
                    "the client didn't hang up within {PATIENCE:?}"
                );
                return;
            }
        }
    }
}

/// A WebSocket server for one connection, which chooses `protocol` and runs `script` on the
/// connection. The subprotocols the client offered go to the test.
fn ws_server(
    protocol: Option<&'static str>,
    script: impl FnOnce(&mut WebSocket<TcpStream>) + Send + 'static,
) -> (u16, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sent, offered) = mpsc::channel();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let choose = |request: &Request, mut response: Response| {
            let header = request
                .headers()
                .get("sec-websocket-protocol")
                .map(|value| value.to_str().unwrap().to_owned())
                .unwrap_or_default();
            let _gone = sent.send(header);
            if let Some(protocol) = protocol {
                response
                    .headers_mut()
                    .insert("sec-websocket-protocol", protocol.parse().unwrap());
            }
            Ok(response)
        };
        let mut socket = tungstenite::accept_hdr(stream, choose).unwrap();
        script(&mut socket);
    });
    (port, offered)
}

/// Reads until the client's close frame, and returns its code.
fn read_close_code(socket: &mut WebSocket<TcpStream>) -> Option<u16> {
    loop {
        match socket.read() {
            Ok(Message::Close(frame)) => return frame.map(|frame| u16::from(frame.code)),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

fn http_job(method: HttpMethod, url: &str) -> HttpJob {
    HttpJob {
        method,
        url: url.into(),
        headers: Vec::new(),
        body: Vec::new(),
        secure: url.starts_with("https:"),
    }
}

fn socket_job(port: u16, protocols: &[&str]) -> SocketJob {
    SocketJob {
        url: format!("ws://127.0.0.1:{port}/feed"),
        host: "127.0.0.1".into(),
        port,
        protocols: protocols.iter().map(|&protocol| protocol.into()).collect(),
        secure: false,
    }
}

/// Sends `job` and waits for its outcome.
fn fetch(tuning: Tuning, job: HttpJob) -> Result<HttpResponse, HostError> {
    let (mut net, rings) = network(tuning);
    let call = TestCall::default();
    net.start_request(PLUGIN, job, call.clone());
    deliver_until(&mut net, &rings, || call.outcome().is_some());
    call.outcome().unwrap()
}

fn header<'r>(response: &'r HttpResponse, name: &str) -> Option<&'r str> {
    response
        .headers
        .iter()
        .find(|(found, _)| found == name)
        .map(|(_, value)| value.as_str())
}

// HTTP requests.

#[test]
fn a_request_gets_its_status_headers_and_body_whatever_the_status() {
    let (port, requests) = http_server(vec![reply("404 Not Found", &["X-Rate: 5"], b"nope")]);
    let mut job = http_job(
        HttpMethod::Get,
        &format!("http://127.0.0.1:{port}/v1/bars?n=5"),
    );
    job.headers = vec![("x-api-key".into(), "k".into())];
    let response = fetch(TUNING, job).unwrap();
    assert_eq!(response.status, 404, "a 404 is a response");
    assert_eq!(
        header(&response, "x-rate"),
        Some("5"),
        "names in lower case"
    );
    assert_eq!(response.body, b"nope", "the body");
    let request = String::from_utf8(requests.recv().unwrap()).unwrap();
    assert!(
        request.starts_with("GET /v1/bars?n=5 HTTP/1.1\r\n"),
        "the method and target: {request}"
    );
    assert!(request.contains("x-api-key: k\r\n"), "the plugin's header");
    assert!(
        !request.to_ascii_lowercase().contains("content-length"),
        "a GET sends no body: {request}"
    );
}

#[test]
fn a_header_value_that_isnt_utf8_holds_replacement_characters() {
    let (port, _requests) = http_server(vec![
        b"HTTP/1.1 200 OK\r\nx-bad: a\xffb\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            .to_vec(),
    ]);
    let response = fetch(
        TUNING,
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
    )
    .unwrap();
    assert_eq!(
        header(&response, "x-bad"),
        Some("a\u{fffd}b"),
        "the byte that isn't UTF-8"
    );
}

#[test]
fn requests_at_once_each_get_their_own_response() {
    let (first, _requests) = http_server(vec![reply("200 OK", &[], b"first")]);
    let (second, _requests) = http_server(vec![reply("200 OK", &[], b"second")]);
    let (mut net, rings) = network(TUNING);
    let calls = [TestCall::default(), TestCall::default()];
    for (port, call) in [first, second].into_iter().zip(&calls) {
        net.start_request(
            PLUGIN,
            http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
            call.clone(),
        );
    }
    deliver_until(&mut net, &rings, || {
        calls.iter().all(|call| call.outcome().is_some())
    });
    let bodies: Vec<Vec<u8>> = calls
        .iter()
        .map(|call| call.outcome().unwrap().unwrap().body)
        .collect();
    assert_eq!(
        bodies,
        [b"first".to_vec(), b"second".to_vec()],
        "each its own"
    );
}

#[test]
fn a_post_sends_its_body() {
    let (port, requests) = http_server(vec![reply("201 Created", &[], b"")]);
    let mut job = http_job(HttpMethod::Post, &format!("http://127.0.0.1:{port}/orders"));
    job.body = b"buy 1".to_vec();
    let response = fetch(TUNING, job).unwrap();
    assert_eq!(response.status, 201, "the status");
    let request = String::from_utf8(requests.recv().unwrap()).unwrap();
    assert!(
        request.starts_with("POST /orders "),
        "the method: {request}"
    );
    assert!(request.ends_with("\r\n\r\nbuy 1"), "the body: {request}");
}

#[test]
fn a_head_request_has_no_body() {
    let (port, requests) = http_server(vec![
        b"HTTP/1.1 200 OK\r\ncontent-length: 50\r\nconnection: close\r\n\r\n".to_vec(),
    ]);
    let response = fetch(
        TUNING,
        http_job(HttpMethod::Head, &format!("http://127.0.0.1:{port}/")),
    )
    .unwrap();
    assert_eq!(response.status, 200, "the status");
    assert!(response.body.is_empty(), "no body");
    assert!(
        requests.recv().unwrap().starts_with(b"HEAD / "),
        "the method"
    );
}

#[test]
fn every_method_goes_out_by_its_name() {
    for method in [HttpMethod::Put, HttpMethod::Patch, HttpMethod::Delete] {
        let (port, requests) = http_server(vec![reply("200 OK", &[], b"")]);
        let mut job = http_job(method, &format!("http://127.0.0.1:{port}/"));
        job.body = b"x".to_vec();
        fetch(TUNING, job).unwrap();
        let request = requests.recv().unwrap();
        assert!(
            request.starts_with(format!("{} / ", method.name()).as_bytes()),
            "{method:?}"
        );
    }
}

#[test]
fn a_body_may_be_as_long_as_the_limit_and_no_longer() {
    let body = vec![b'a'; MAX_HTTP_RESPONSE_BYTES];
    let (port, _requests) = http_server(vec![reply("200 OK", &[], &body)]);
    let response = fetch(
        TUNING,
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
    )
    .unwrap();
    assert_eq!(
        response.body.len(),
        MAX_HTTP_RESPONSE_BYTES,
        "the whole body"
    );

    let body = vec![b'a'; MAX_HTTP_RESPONSE_BYTES + 1];
    let (port, _requests) = http_server(vec![reply("200 OK", &[], &body)]);
    let error = fetch(
        TUNING,
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::TooLarge, "{error}");
}

#[test]
fn a_redirect_reaches_the_plugin_and_isnt_followed() {
    let (elsewhere, reached) = silent_server();
    let (port, _requests) = http_server(vec![reply(
        "302 Found",
        &[&format!("location: http://127.0.0.1:{elsewhere}/")],
        b"",
    )]);
    let response = fetch(
        TUNING,
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
    )
    .unwrap();
    assert_eq!(response.status, 302, "the plugin gets the redirect");
    assert_eq!(
        header(&response, "location"),
        Some(format!("http://127.0.0.1:{elsewhere}/").as_str()),
        "and where it leads, to send again past the host's checks"
    );
    assert!(
        reached.recv_timeout(Duration::from_millis(200)).is_err(),
        "the network didn't go there"
    );
}

#[test]
fn a_status_a_plugin_cant_decode_fails() {
    let (port, _requests) = http_server(vec![reply("999 Odd", &[], b"")]);
    let error = fetch(
        TUNING,
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed, "{error}");
    assert!(error.message.contains("999"), "{error}");
}

#[test]
fn a_server_that_doesnt_answer_times_out() {
    let (port, _accepted) = silent_server();
    let error = fetch(
        Tuning {
            idle: SHORT,
            ..TUNING
        },
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed, "{error}");
    assert!(error.message.contains("timed out"), "{error}");
}

#[test]
fn a_host_that_cant_be_reached_fails() {
    let url = format!("http://127.0.0.1:{}/", closed_port());
    let error = fetch(TUNING, http_job(HttpMethod::Get, &url)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed, "{error}");
    assert!(
        error.message.contains(&url),
        "the message names the URL: {error}"
    );
}

#[test]
fn https_to_a_server_that_doesnt_speak_tls_fails() {
    let (port, _requests) = http_server(vec![reply("200 OK", &[], b"plain")]);
    let error = fetch(
        Tuning {
            idle: SHORT,
            ..TUNING
        },
        http_job(HttpMethod::Get, &format!("https://127.0.0.1:{port}/")),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed, "{error}");
}

#[test]
fn a_plugin_past_its_share_waits_or_is_refused_and_others_still_go() {
    let (port, accepted) = silent_server();
    let (mut net, _rings) = network(Tuning {
        plugin_in_flight: 1,
        plugin_queued: 1,
        ..TUNING
    });
    let url = format!("http://127.0.0.1:{port}/");
    let calls: Vec<TestCall> = (0..3).map(|_| TestCall::default()).collect();
    for call in &calls {
        net.start_request("test.busy", http_job(HttpMethod::Get, &url), call.clone());
    }
    let _first = accepted.recv_timeout(PATIENCE).unwrap();
    assert!(calls[1].outcome().is_none(), "the second waits");
    let error = calls[2].outcome().unwrap().unwrap_err();
    assert_eq!(
        error.kind,
        ErrorKind::TooLarge,
        "the third is past the queue: {error}"
    );
    assert!(
        accepted.recv_timeout(SHORT).is_err(),
        "the second doesn't go while the first is in flight"
    );
    net.start_request(
        "test.other",
        http_job(HttpMethod::Get, &url),
        TestCall::default(),
    );
    assert!(
        accepted.recv_timeout(PATIENCE).is_ok(),
        "another plugin's request goes at once"
    );
}

#[test]
fn a_plugins_waiting_request_goes_once_its_first_finishes() {
    let (port, _requests) = http_server(vec![
        reply("200 OK", &[], b"first"),
        reply("200 OK", &[], b"second"),
    ]);
    let (mut net, rings) = network(Tuning {
        plugin_in_flight: 1,
        ..TUNING
    });
    let url = format!("http://127.0.0.1:{port}/");
    let calls = [TestCall::default(), TestCall::default()];
    for call in &calls {
        net.start_request(PLUGIN, http_job(HttpMethod::Get, &url), call.clone());
    }
    deliver_until(&mut net, &rings, || {
        calls.iter().all(|call| call.outcome().is_some())
    });
    let bodies: Vec<Vec<u8>> = calls
        .iter()
        .map(|call| call.outcome().unwrap().unwrap().body)
        .collect();
    assert_eq!(bodies, [b"first".to_vec(), b"second".to_vec()], "in order");
}

#[test]
fn a_plugin_keeps_its_share_once_its_queue_is_empty() {
    let (port, accepted) = silent_server();
    let (mut net, rings) = network(Tuning {
        plugin_in_flight: 1,
        ..TUNING
    });
    let url = format!("http://127.0.0.1:{port}/");
    let first = TestCall::default();
    for call in [first.clone(), TestCall::default()] {
        net.start_request(PLUGIN, http_job(HttpMethod::Get, &url), call);
    }
    let mut stream = accepted.recv_timeout(PATIENCE).unwrap();
    read_request(&mut stream);
    stream.write_all(&reply("200 OK", &[], b"")).unwrap();
    deliver_until(&mut net, &rings, || first.outcome().is_some());
    let _second = accepted.recv_timeout(PATIENCE).unwrap();
    net.start_request(PLUGIN, http_job(HttpMethod::Get, &url), TestCall::default());
    assert!(
        accepted.recv_timeout(SHORT).is_err(),
        "a third waits for the second, though none waited when the first finished"
    );
}

#[test]
fn a_plugin_keeps_its_share_while_its_queue_drains() {
    let (port, accepted) = silent_server();
    let (mut net, rings) = network(Tuning {
        plugin_in_flight: 1,
        ..TUNING
    });
    let url = format!("http://127.0.0.1:{port}/");
    let first = TestCall::default();
    for call in [first.clone(), TestCall::default(), TestCall::default()] {
        net.start_request(PLUGIN, http_job(HttpMethod::Get, &url), call);
    }
    let mut stream = accepted.recv_timeout(PATIENCE).unwrap();
    read_request(&mut stream);
    stream.write_all(&reply("200 OK", &[], b"")).unwrap();
    deliver_until(&mut net, &rings, || first.outcome().is_some());
    let _second = accepted.recv_timeout(PATIENCE).unwrap();
    assert!(
        accepted.recv_timeout(SHORT).is_err(),
        "the third waits for the second, which took the first's place"
    );
    net.start_request(PLUGIN, http_job(HttpMethod::Get, &url), TestCall::default());
    assert!(
        accepted.recv_timeout(SHORT).is_err(),
        "and so does a fourth"
    );
}

#[test]
fn plain_http_never_goes_through_the_proxy_and_https_does() {
    let (proxy_port, proxied) = silent_server();
    let proxy = ureq::Proxy::new(&format!("http://127.0.0.1:{proxy_port}")).unwrap();
    let (port, _requests) = http_server(vec![reply("200 OK", &[], b"direct")]);
    let (mut net, rings) = network_through(TUNING, Some(proxy));
    let plain = TestCall::default();
    net.start_request(
        PLUGIN,
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
        plain.clone(),
    );
    deliver_until(&mut net, &rings, || plain.outcome().is_some());
    assert_eq!(
        plain.outcome().unwrap().unwrap().body,
        b"direct",
        "straight to localhost"
    );
    assert!(proxied.try_recv().is_err(), "the proxy saw nothing");

    let (events_port, _pieces, _requests) = event_server(EVENT_STREAM_HEAD);
    let log = Log::default();
    net.start_event_stream(
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{events_port}/")),
        TestEvents(log.clone()),
    );
    deliver_until(&mut net, &rings, || !log.seen().is_empty());
    assert!(proxied.try_recv().is_err(), "nor of a plain event stream");

    net.start_request(
        PLUGIN,
        http_job(
            HttpMethod::Get,
            &format!("https://127.0.0.1:{}/", closed_port()),
        ),
        TestCall::default(),
    );
    assert!(
        proxied.recv_timeout(PATIENCE).is_ok(),
        "https goes through the proxy"
    );
    net.start_event_stream(
        http_job(
            HttpMethod::Get,
            &format!("https://127.0.0.1:{}/", closed_port()),
        ),
        TestEvents(Log::default()),
    );
    assert!(
        proxied.recv_timeout(PATIENCE).is_ok(),
        "and so does an event stream over https"
    );
}

#[test]
fn closed_streams_count_until_their_threads_end() {
    // The server never shakes hands, so each connection's thread waits until its idle
    // timeout, after the host has closed it.
    let (port, _accepted) = silent_server();
    let (mut net, _rings) = network(Tuning {
        max_streams: 2,
        shutdown: SHORT,
        ..TUNING
    });
    for _ in 0..2 {
        let id = net.start_socket(socket_job(port, &[]), TestSocket(Log::default()));
        net.close_stream(id);
    }
    let log = Log::default();
    net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    assert_eq!(
        log.seen(),
        [Seen::Failed(ErrorKind::TooLarge)],
        "two threads still run"
    );
}

#[test]
fn dropping_the_network_breaks_off_requests_in_flight() {
    let (port, accepted) = silent_server();
    let (mut net, _rings) = network(Tuning {
        idle: PATIENCE * 2,
        request: PATIENCE * 2,
        ..TUNING
    });
    net.start_request(
        PLUGIN,
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
        TestCall::default(),
    );
    let stream = accepted.recv_timeout(PATIENCE).unwrap();
    drop(net);
    wait_for_hang_up(stream);
}

// WebSockets.

#[test]
fn a_websocket_opens_passes_messages_both_ways_and_reports_the_servers_close() {
    let (port, offered) = ws_server(Some("v1"), |socket| {
        socket.send(Message::text("hi")).unwrap();
        socket.send(Message::binary(vec![1, 2])).unwrap();
        let Message::Text(sent) = socket.read().unwrap() else {
            panic!("the plugin's send is text");
        };
        socket.send(Message::text(format!("echo {sent}"))).unwrap();
        socket
            .close(Some(CloseFrame {
                code: CloseCode::from(4000),
                reason: "bye".into(),
            }))
            .unwrap();
        let _closed = read_close_code(socket);
    });
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    let id = net.start_socket(socket_job(port, &["v0", "v1"]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || !log.seen().is_empty());
    net.send_message(id, SocketMessage::Text("subscribe"));
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(
        log.seen(),
        [
            Seen::Opened("v1".into()),
            Seen::Text("hi".into()),
            Seen::Binary(vec![1, 2]),
            Seen::Text("echo subscribe".into()),
            Seen::Closed(4000, "bye".into()),
        ],
        "the events in order"
    );
    assert_eq!(
        offered.recv().unwrap(),
        "v0, v1",
        "the subprotocols offered"
    );
}

#[test]
fn a_websocket_without_subprotocols_opens_with_none() {
    let (port, offered) = ws_server(None, |socket| {
        socket.close(None).unwrap();
        let _closed = read_close_code(socket);
    });
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(
        log.seen(),
        [
            Seen::Opened(String::new()),
            Seen::Closed(1005, String::new())
        ],
        "a close frame with no code reads as 1005"
    );
    assert_eq!(offered.recv().unwrap(), "", "no subprotocol header");
}

#[test]
fn closing_a_websocket_sends_code_1000_and_reports_nothing_more() {
    let (codes, code) = mpsc::channel();
    let (port, _offered) = ws_server(None, move |socket| {
        socket.send(Message::text("one")).unwrap();
        codes.send(read_close_code(socket)).unwrap();
    });
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    let id = net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || !log.seen().is_empty());
    net.close_stream(id);
    assert_eq!(
        code.recv_timeout(PATIENCE).unwrap(),
        Some(1000),
        "the close frame's code"
    );
    net.deliver();
    assert!(
        !log.ended(),
        "the host closed it, so no end is reported: {:?}",
        log.seen()
    );
}

#[test]
fn a_stream_the_host_ended_is_closed() {
    let (codes, code) = mpsc::channel();
    let (port, _offered) = ws_server(None, move |socket| {
        for text in ["a", "b", "c"] {
            socket.send(Message::text(text)).unwrap();
        }
        codes.send(read_close_code(socket)).unwrap();
    });
    let (mut net, rings) = network(TUNING);
    let log = Log {
        messages_wanted: Some(1),
        ..Log::default()
    };
    net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || log.seen().len() >= 2);
    assert_eq!(
        code.recv_timeout(PATIENCE).unwrap(),
        Some(1000),
        "the close frame's code"
    );
    net.deliver();
    assert_eq!(
        log.seen(),
        [Seen::Opened(String::new()), Seen::Text("a".into())],
        "nothing after the host ended it"
    );
}

#[test]
fn a_refused_handshake_fails_with_its_status() {
    let (port, _requests) = http_server(vec![reply("404 Not Found", &[], b"")]);
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(log.seen(), [Seen::Failed(ErrorKind::Failed)], "no Opened");
    assert!(log.failure().message.contains("404"), "{}", log.failure());
}

#[test]
fn a_websocket_to_a_closed_port_fails() {
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    net.start_socket(socket_job(closed_port(), &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(log.seen(), [Seen::Failed(ErrorKind::Failed)], "no Opened");
}

#[test]
fn wss_to_a_server_that_doesnt_speak_tls_fails() {
    let (port, _accepted) = silent_server();
    let mut job = socket_job(port, &[]);
    job.url = format!("wss://127.0.0.1:{port}/feed");
    job.secure = true;
    let (mut net, rings) = network(Tuning {
        idle: SHORT,
        ..TUNING
    });
    let log = Log::default();
    net.start_socket(job, TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(log.seen(), [Seen::Failed(ErrorKind::Failed)], "no Opened");
}

#[test]
fn a_message_past_the_hosts_unread_limit_fails_too_large() {
    let (port, _offered) = ws_server(None, |socket| {
        let message = vec![0; achart_host::MAX_UNREAD_SOCKET_BYTES + 1];
        let _hung_up = socket.send(Message::binary(message));
        let _closed = read_close_code(socket);
    });
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(
        log.seen(),
        [
            Seen::Opened(String::new()),
            Seen::Failed(ErrorKind::TooLarge)
        ],
        "{}",
        log.failure()
    );
}

#[test]
fn a_quiet_server_is_pinged_and_fails_once_it_stops_answering() {
    let (pinged, ping) = mpsc::channel();
    let (release, held) = mpsc::channel::<()>();
    let (port, _offered) = ws_server(None, move |socket| {
        // Reading answers the ping. After it the server holds the connection without reading,
        // so it never answers the next one.
        loop {
            if let Message::Ping(_) = socket.read().unwrap() {
                pinged.send(()).unwrap();
                break;
            }
        }
        let _released = held.recv();
    });
    let (mut net, rings) = network(Tuning {
        ping_after: SHORT,
        ..TUNING
    });
    let log = Log::default();
    net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    ping.recv_timeout(PATIENCE).unwrap();
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(
        log.seen(),
        [Seen::Opened(String::new()), Seen::Failed(ErrorKind::Failed)],
        "the events"
    );
    drop(release);
    assert!(
        log.failure().message.contains("stopped answering"),
        "{}",
        log.failure()
    );
}

#[test]
fn sends_past_the_queue_limit_fail_the_connection() {
    let (port, _offered) = ws_server(None, |socket| {
        let _hold = read_close_code(socket);
    });
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    let id = net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || !log.seen().is_empty());
    net.send_message(id, SocketMessage::Binary(&[0; 65]));
    assert_eq!(
        log.seen(),
        [
            Seen::Opened(String::new()),
            Seen::Failed(ErrorKind::TooLarge)
        ],
        "a send past 64 queued bytes"
    );
}

#[test]
fn sends_count_against_the_queue_until_they_go_out() {
    // The server never shakes hands, so the connection's thread takes no sends.
    let (port, _accepted) = silent_server();
    let (mut net, _rings) = network(Tuning {
        shutdown: SHORT,
        ..TUNING
    });
    let log = Log::default();
    let id = net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    net.send_message(id, SocketMessage::Text(&"a".repeat(40)));
    assert!(log.seen().is_empty(), "40 bytes fit");
    net.send_message(id, SocketMessage::Text(&"b".repeat(40)));
    assert_eq!(
        log.seen(),
        [Seen::Failed(ErrorKind::TooLarge)],
        "80 bytes don't"
    );
}

#[test]
fn a_websocket_that_outpaces_the_loop_delivers_everything_in_order() {
    let (port, _offered) = ws_server(None, |socket| {
        for n in 0..6 {
            socket.send(Message::text(n.to_string())).unwrap();
        }
        socket.close(None).unwrap();
        let _closed = read_close_code(socket);
    });
    let (mut net, rings) = network(Tuning {
        unread_events: 2,
        ..TUNING
    });
    let log = Log::default();
    net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || log.ended());
    let texts: Vec<Seen> = (0..6).map(|n| Seen::Text(n.to_string())).collect();
    assert_eq!(
        log.seen().get(1..7),
        Some(texts.as_slice()),
        "{:?}",
        log.seen()
    );
}

#[test]
fn sends_up_to_the_queue_limit_go_out() {
    let (received, message) = mpsc::channel();
    let (port, _offered) = ws_server(None, move |socket| {
        received.send(socket.read().unwrap()).unwrap();
        let _hold = read_close_code(socket);
    });
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    let id = net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || !log.seen().is_empty());
    net.send_message(id, SocketMessage::Binary(&[7; 64]));
    assert_eq!(
        message.recv_timeout(PATIENCE).unwrap(),
        Message::binary(vec![7; 64]),
        "the message"
    );
    assert_eq!(log.seen(), [Seen::Opened(String::new())], "no failure");
}

#[test]
fn streams_past_the_apps_limit_are_refused() {
    let (port, _accepted) = silent_server();
    let (mut net, _rings) = network(Tuning {
        max_streams: 1,
        shutdown: SHORT,
        ..TUNING
    });
    net.start_socket(socket_job(port, &[]), TestSocket(Log::default()));
    let socket = Log::default();
    net.start_socket(socket_job(port, &[]), TestSocket(socket.clone()));
    assert_eq!(
        socket.seen(),
        [Seen::Failed(ErrorKind::TooLarge)],
        "a second socket"
    );
    let events = Log::default();
    net.start_event_stream(
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
        TestEvents(events.clone()),
    );
    assert_eq!(
        events.seen(),
        [Seen::Failed(ErrorKind::TooLarge)],
        "an event stream"
    );
}

#[test]
fn dropping_the_network_closes_its_websockets() {
    let (codes, code) = mpsc::channel();
    let (port, _offered) = ws_server(None, move |socket| {
        codes.send(read_close_code(socket)).unwrap();
    });
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || !log.seen().is_empty());
    let started = now();
    drop(net);
    assert!(
        now() - started < TUNING.shutdown / 2,
        "the drop waits only until the threads end"
    );
    assert_eq!(
        code.try_recv().unwrap(),
        Some(1000),
        "the close frame went out before the drop returned"
    );
}

// Event streams.

/// A server that answers with `head`, then sends each of `pieces` once the test asks, then
/// closes.
fn event_server(head: &'static str) -> (u16, mpsc::Sender<Vec<u8>>, Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (pieces, next) = mpsc::channel::<Vec<u8>>();
    let (sent, requests) = mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        sent.send(read_request(&mut stream)).unwrap();
        stream.write_all(head.as_bytes()).unwrap();
        for piece in next {
            if stream.write_all(&piece).is_err() {
                return;
            }
        }
    });
    (port, pieces, requests)
}

const EVENT_STREAM_HEAD: &str = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\nconnection: close\r\n\r\n";

fn events_body(log: &Log) -> Vec<u8> {
    log.seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Body(bytes) => Some(bytes),
            Seen::Opened(_)
            | Seen::Text(_)
            | Seen::Binary(_)
            | Seen::Closed(..)
            | Seen::Failed(_)
            | Seen::Response(..)
            | Seen::Ended => None,
        })
        .flatten()
        .collect()
}

#[test]
fn an_event_stream_passes_on_its_response_and_its_bytes_as_they_come() {
    let (port, pieces, requests) = event_server(EVENT_STREAM_HEAD);
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    let mut job = http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/events"));
    job.headers = vec![("last-event-id".into(), "7".into())];
    net.start_event_stream(job, TestEvents(log.clone()));
    let first = b"\xef\xbb\xbfdata: a\r\n\r\n".to_vec();
    pieces.send(first.clone()).unwrap();
    deliver_until(&mut net, &rings, || events_body(&log) == first);
    assert_eq!(
        log.seen().first(),
        Some(&Seen::Response(
            200,
            "text/event-stream; charset=utf-8".into()
        )),
        "the status and content type"
    );
    pieces.send(b": comment\rdata: b\n\n".to_vec()).unwrap();
    drop(pieces);
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(
        events_body(&log),
        b"\xef\xbb\xbfdata: a\r\n\r\n: comment\rdata: b\n\n",
        "the bytes as the server sent them"
    );
    assert_eq!(log.seen().last(), Some(&Seen::Ended), "the end");
    let request = String::from_utf8(requests.recv().unwrap()).unwrap();
    assert!(request.starts_with("GET /events "), "{request}");
    assert!(
        request.contains("accept: text/event-stream\r\n"),
        "{request}"
    );
    assert!(request.contains("last-event-id: 7\r\n"), "{request}");
}

#[test]
fn an_event_stream_the_host_refuses_is_closed() {
    let (port, _requests) = http_server(vec![reply(
        "302 Found",
        &[
            "location: http://127.0.0.1:1/",
            "content-type: text/event-stream",
        ],
        b"data: a\n\n",
    )]);
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    net.start_event_stream(
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
        TestEvents(log.clone()),
    );
    deliver_until(&mut net, &rings, || !log.seen().is_empty());
    net.deliver();
    assert_eq!(
        log.seen(),
        [Seen::Response(302, "text/event-stream".into())],
        "the redirect isn't followed, and nothing follows the refusal"
    );
}

#[test]
fn closing_an_event_stream_hangs_up() {
    let (port, accepted) = silent_server();
    let (mut net, _rings) = network(TUNING);
    let id = net.start_event_stream(
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
        TestEvents(Log::default()),
    );
    let stream = accepted.recv_timeout(PATIENCE).unwrap();
    net.close_stream(id);
    wait_for_hang_up(stream);
}

#[test]
fn an_event_stream_that_goes_quiet_fails() {
    let (port, _pieces, _requests) = event_server(EVENT_STREAM_HEAD);
    let (mut net, rings) = network(Tuning {
        event_stream_idle: SHORT,
        ..TUNING
    });
    let log = Log::default();
    net.start_event_stream(
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
        TestEvents(log.clone()),
    );
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(
        log.seen(),
        [
            Seen::Response(200, "text/event-stream; charset=utf-8".into()),
            Seen::Failed(ErrorKind::Failed)
        ],
        "after {SHORT:?} without a byte"
    );
}

#[test]
fn an_event_stream_the_host_ends_stops_reading() {
    let (port, pieces, _requests) = event_server(EVENT_STREAM_HEAD);
    let (mut net, rings) = network(TUNING);
    let log = Log {
        messages_wanted: Some(1),
        ..Log::default()
    };
    net.start_event_stream(
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
        TestEvents(log.clone()),
    );
    pieces.send(b"data: a\n\n".to_vec()).unwrap();
    deliver_until(&mut net, &rings, || log.seen().len() == 2);
    pieces.send(b"data: b\n\n".to_vec()).unwrap();
    drop(pieces);
    net.deliver();
    assert_eq!(
        log.seen().len(),
        2,
        "nothing after the end: {:?}",
        log.seen()
    );
}

#[test]
fn an_event_stream_without_a_content_type_reports_none() {
    let (port, _requests) = http_server(vec![reply("200 OK", &[], b"")]);
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    net.start_event_stream(
        http_job(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
        TestEvents(log.clone()),
    );
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(
        log.seen(),
        [Seen::Response(200, String::new()), Seen::Ended],
        "an empty content type, and an empty body ends"
    );
}

#[test]
fn an_event_stream_to_a_closed_port_fails() {
    let (mut net, rings) = network(TUNING);
    let log = Log::default();
    net.start_event_stream(
        http_job(
            HttpMethod::Get,
            &format!("http://127.0.0.1:{}/", closed_port()),
        ),
        TestEvents(log.clone()),
    );
    deliver_until(&mut net, &rings, || log.ended());
    assert_eq!(log.seen(), [Seen::Failed(ErrorKind::Failed)], "no response");
}

// The parts.

#[expect(
    clippy::disallowed_methods,
    reason = "the test checks that a drop doesn't wait out its whole timeout"
)]
fn now() -> std::time::Instant {
    std::time::Instant::now()
}

#[test]
fn a_wait_is_counted_in_whole_polls() {
    let poll = Duration::from_millis(10);
    assert_eq!(
        super::socket::polls_in(Duration::from_millis(100), poll),
        10,
        "ten polls"
    );
    assert_eq!(
        super::socket::polls_in(Duration::from_millis(105), poll),
        10,
        "rounded down"
    );
    assert_eq!(
        super::socket::polls_in(Duration::from_millis(5), poll),
        1,
        "at least one"
    );
    assert_eq!(
        super::socket::polls_in(Duration::from_secs(1 << 40), Duration::ZERO),
        u32::MAX,
        "a poll of nothing waits as long as it can"
    );
}

#[test]
fn a_wake_rings_once_until_it_is_cleared() {
    let rung = Arc::new(AtomicUsize::new(0));
    let wake = Wake::default();
    wake.ring();
    let counter = Arc::clone(&rung);
    wake.set(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    wake.clear();
    wake.ring();
    wake.ring();
    assert_eq!(
        rung.load(Ordering::SeqCst),
        1,
        "a pending wake doesn't ring again"
    );
    wake.clear();
    wake.ring();
    assert_eq!(rung.load(Ordering::SeqCst), 2, "a cleared one does");
}

/// Reserves `bytes` of `flow` on a thread of its own, so a flow that never lets it through
/// fails the test instead of hanging it. Returns `None` while it waits past `wait`, and the
/// receiver to wait on further.
fn reserve_within(
    flow: &Arc<Flow>,
    bytes: usize,
    wait: Duration,
) -> (Option<bool>, Receiver<bool>) {
    let waiting = Arc::clone(flow);
    let (done, reserved) = mpsc::channel();
    thread::spawn(move || {
        let _gone = done.send(waiting.reserve(bytes));
    });
    (reserved.recv_timeout(wait).ok(), reserved)
}

fn flow(unread_events: usize, unread_bytes: usize) -> Arc<Flow> {
    Arc::new(Flow::new(Tuning {
        unread_bytes,
        unread_events,
        ..TUNING
    }))
}

#[test]
fn a_flow_holds_a_thread_back_until_the_loop_takes_its_messages() {
    let flow = flow(2, 10);
    assert_eq!(
        reserve_within(&flow, 4, PATIENCE).0,
        Some(true),
        "the first message"
    );
    assert_eq!(
        reserve_within(&flow, 4, PATIENCE).0,
        Some(true),
        "the second"
    );
    let (third, reserved) = reserve_within(&flow, 1, SHORT);
    assert_eq!(third, None, "a third message waits");
    flow.release(4);
    assert_eq!(
        reserved.recv_timeout(PATIENCE),
        Ok(true),
        "until one is taken"
    );
}

#[test]
fn a_flow_bounds_bytes_but_lets_one_large_message_through() {
    let flow = flow(100, 10);
    assert_eq!(
        reserve_within(&flow, 25, PATIENCE).0,
        Some(true),
        "a message past the limit when nothing waits"
    );
    flow.release(25);
    assert_eq!(
        reserve_within(&flow, 6, PATIENCE).0,
        Some(true),
        "six bytes"
    );
    let (more, reserved) = reserve_within(&flow, 5, SHORT);
    assert_eq!(more, None, "eleven bytes wait");
    flow.close();
    assert_eq!(
        reserved.recv_timeout(PATIENCE),
        Ok(false),
        "closing stops the wait"
    );
    assert!(flow.is_closing(), "and it stays closed");
    assert_eq!(
        reserve_within(&flow, 0, PATIENCE).0,
        Some(false),
        "a closed flow takes nothing"
    );
}

#[test]
fn a_flow_lets_a_message_through_up_to_the_byte_limit() {
    let flow = flow(100, 10);
    assert_eq!(
        reserve_within(&flow, 4, PATIENCE).0,
        Some(true),
        "four bytes"
    );
    assert_eq!(
        reserve_within(&flow, 6, PATIENCE).0,
        Some(true),
        "ten bytes in all fit"
    );
    let (more, reserved) = reserve_within(&flow, 1, SHORT);
    assert_eq!(more, None, "eleven don't");
    flow.release(6);
    assert_eq!(
        reserved.recv_timeout(PATIENCE),
        Ok(true),
        "releasing six bytes makes room for one"
    );
}

#[test]
fn a_websocket_that_outpaces_the_loop_by_bytes_delivers_everything() {
    let (port, _offered) = ws_server(None, |socket| {
        for n in 0..5 {
            socket.send(Message::text(format!("message {n}"))).unwrap();
        }
        socket.close(None).unwrap();
        let _closed = read_close_code(socket);
    });
    // Each message is 9 bytes, so the thread holds one at a time until the loop takes it.
    let (mut net, rings) = network(Tuning {
        unread_bytes: 10,
        ..TUNING
    });
    let log = Log::default();
    net.start_socket(socket_job(port, &[]), TestSocket(log.clone()));
    deliver_until(&mut net, &rings, || log.ended());
    let texts: Vec<Seen> = (0..5).map(|n| Seen::Text(format!("message {n}"))).collect();
    assert_eq!(
        log.seen().get(1..6),
        Some(texts.as_slice()),
        "{:?}",
        log.seen()
    );
}

#[test]
fn a_read_is_retried_only_after_a_timeout() {
    use super::socket::{ReadFailure, classify};
    let io = |kind| tungstenite::Error::Io(std::io::Error::from(kind));
    for (error, expected) in [
        (io(std::io::ErrorKind::WouldBlock), ReadFailure::Timeout),
        (io(std::io::ErrorKind::TimedOut), ReadFailure::Timeout),
        (io(std::io::ErrorKind::ConnectionReset), ReadFailure::Broken),
        (tungstenite::Error::ConnectionClosed, ReadFailure::Closed),
        (tungstenite::Error::AlreadyClosed, ReadFailure::Broken),
    ] {
        assert_eq!(classify(&error), expected, "{error}");
    }
}

#[test]
fn after_its_close_frame_a_socket_reads_until_the_connection_ends() {
    use super::socket::{CLOSE_POLLS, drain_after_close};
    let timeout = || Err(tungstenite::Error::Io(std::io::ErrorKind::TimedOut.into()));
    let mut reads = vec![
        timeout(),
        Ok(Message::text("late")),
        timeout(),
        Err(tungstenite::Error::ConnectionClosed),
    ]
    .into_iter();
    assert_eq!(
        drain_after_close(|| reads.next().unwrap()),
        4,
        "timeouts and late messages read on, and the close ends it"
    );
    let mut reads = vec![
        timeout(),
        Err(tungstenite::Error::Io(
            std::io::ErrorKind::ConnectionReset.into(),
        )),
    ]
    .into_iter();
    assert_eq!(
        drain_after_close(|| reads.next().unwrap()),
        2,
        "a broken connection ends it"
    );
    assert_eq!(
        drain_after_close(timeout),
        CLOSE_POLLS,
        "a server that never answers gets the polls and no more"
    );
}

#[test]
fn the_network_and_its_wake_say_what_they_hold() {
    let (port, _accepted) = silent_server();
    let (mut net, _rings) = network(Tuning {
        shutdown: SHORT,
        ..TUNING
    });
    let id = net.start_socket(socket_job(port, &[]), TestSocket(Log::default()));
    assert_eq!(
        format!("{net:?}"),
        format!("Network {{ sockets: [{id}], event_streams: [], .. }}"),
        "the open streams"
    );
    let wake = Wake::default();
    assert_eq!(
        format!("{wake:?}"),
        "Wake { pending: false, .. }",
        "a quiet wake"
    );
    wake.ring();
    assert_eq!(
        format!("{wake:?}"),
        "Wake { pending: true, .. }",
        "a rung one"
    );
}
