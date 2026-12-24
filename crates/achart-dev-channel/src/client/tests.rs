//! The client against a fake host on a real Unix socket.

#![cfg(unix)]

use std::error::Error as _;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::*;
use crate::message::ErrorKind;

/// How long the fake host waits for a line. A client that sends no line, or one without its
/// `\n`, fails the test after this instead of hanging it. The host then closes the connection,
/// so a test that sees [`ClientError::Closed`] instead of [`ClientError::Timeout`] shows the
/// client waited longer than this.
const HOST_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// The client's timeout in the tests of timeouts, well under [`HOST_READ_TIMEOUT`].
const SHORT: Duration = Duration::from_millis(200);

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A host that serves one connection and returns the lines it read.
struct FakeHost {
    path: PathBuf,
    thread: JoinHandle<Vec<String>>,
}

impl FakeHost {
    /// Listens on a fresh socket and answers each line the client sends with `answer`, closing
    /// the connection when it returns `None` or the client closes.
    fn start(case: &str, answer: impl Fn(&str) -> Option<String> + Send + 'static) -> Self {
        let (path, listener) = listen(case);
        let thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            // macOS refuses the option once the client has closed, and then there is nothing
            // left to wait for.
            drop(stream.set_read_timeout(Some(HOST_READ_TIMEOUT)));
            let mut writer = stream.try_clone().unwrap();
            let mut lines = Vec::new();
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else {
                    // Timed out or broken: close, so the client sees the end of the stream.
                    drop(writer.shutdown(std::net::Shutdown::Both));
                    break;
                };
                let reply = answer(&line);
                lines.push(line);
                let Some(reply) = reply else { break };
                // The client may have gone after reading part of a long reply.
                drop(writer.write_all(reply.as_bytes()));
            }
            lines
        });
        Self { path, thread }
    }

    fn discovery(&self) -> Discovery {
        discovery_at(self.path.to_str().unwrap())
    }

    /// Waits for the connection to end and returns the lines the host read. Drop the client
    /// first, or this waits for it to close.
    fn lines(self) -> Vec<String> {
        let lines = self.thread.join().unwrap();
        drop(std::fs::remove_file(&self.path));
        lines
    }
}

/// A fresh socket for the test `case`.
fn listen(case: &str) -> (PathBuf, UnixListener) {
    let path = std::env::temp_dir().join(format!(
        "achart-dev-channel-{}-{case}.sock",
        std::process::id()
    ));
    drop(std::fs::remove_file(&path));
    let listener = UnixListener::bind(&path).unwrap();
    (path, listener)
}

/// Starts a host that answers the hello, then hands the connection to `serve` as a writer and a
/// buffered reader.
fn serve_after_hello(
    case: &str,
    serve: impl FnOnce(UnixStream, BufReader<UnixStream>) + Send + 'static,
) -> (Discovery, JoinHandle<()>) {
    let (path, listener) = listen(case);
    let discovery = discovery_at(path.to_str().unwrap());
    let thread = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        drop(std::fs::remove_file(&path));
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let hello = read_line(&mut reader, MAX_REQUEST_LINE).unwrap().unwrap();
        writer
            .write_all(host_answer(&hello).unwrap().as_bytes())
            .unwrap();
        serve(writer, reader);
    });
    (discovery, thread)
}

fn discovery_at(address: &str) -> Discovery {
    Discovery {
        protocol: PROTOCOL,
        pid: std::process::id(),
        app: "AChart 0.3.0".to_owned(),
        engine: "0.1.0".to_owned(),
        address: address.to_owned(),
        token: TOKEN.to_owned(),
    }
}

fn hello_answer() -> HelloAnswer {
    HelloAnswer {
        protocol: PROTOCOL,
        app: "AChart 0.3.0".to_owned(),
        engine: "0.1.0".to_owned(),
        ops: vec!["app.info".to_owned(), "graph.nodes".to_owned()],
    }
}

/// Answers a hello with the right token, and any request with its op name.
fn host_answer(line: &str) -> Option<String> {
    if let Ok(hello) = Hello::from_line(line) {
        let result = if hello.token == TOKEN {
            Ok(hello_answer().to_json())
        } else {
            Err(ErrorAnswer {
                kind: ErrorKind::Refused,
                message: "wrong token".to_owned(),
            })
        };
        return Some(
            Answer {
                id: hello.id,
                result,
            }
            .to_line(),
        );
    }
    let request = Request::from_line(line).ok()?;
    let result = Ok(Json::Str(request.op));
    Some(
        Answer {
            id: request.id,
            result,
        }
        .to_line(),
    )
}

#[test]
fn says_hello_and_gets_answers_in_order() {
    let host = FakeHost::start("round-trip", host_answer);
    let mut client = Client::connect(&host.discovery(), "achart-dev test").unwrap();
    assert_eq!(*client.host(), hello_answer(), "the hello's answer");
    let first = client.request("app.info", None).unwrap();
    let args = Json::Object(vec![("node".to_owned(), Json::Number("3".to_owned()))]);
    let second = client.request("graph.nodes", Some(args.clone())).unwrap();
    assert_eq!(first, Ok(Json::Str("app.info".to_owned())), "first answer");
    assert_eq!(
        second,
        Ok(Json::Str("graph.nodes".to_owned())),
        "second answer"
    );
    drop(client);

    let lines = host.lines();
    let hello = Hello::from_line(&lines[0]).unwrap();
    assert_eq!(hello.id, 1, "the hello's id");
    assert_eq!(hello.token, TOKEN, "the hello carries the token");
    assert_eq!(hello.protocol, PROTOCOL, "the hello's protocol");
    assert_eq!(hello.client, "achart-dev test", "the client's name");
    let requests: Vec<_> = lines[1..]
        .iter()
        .map(|line| Request::from_line(line).unwrap())
        .collect();
    assert_eq!(
        requests,
        [
            Request {
                id: 2,
                op: "app.info".to_owned(),
                args: None
            },
            Request {
                id: 3,
                op: "graph.nodes".to_owned(),
                args: Some(args)
            },
        ],
        "requests with rising ids"
    );
}

#[test]
fn a_host_of_another_user_never_gets_the_token() {
    let host = FakeHost::start("other-user", host_answer);
    let someone_else = platform::current_user().unwrap().wrapping_add(1);
    let result = Client::connect_as(
        &host.discovery(),
        "test",
        &someone_else,
        Client::HELLO_TIMEOUT,
    );
    assert!(
        matches!(result, Err(ClientError::NotSameUser)),
        "refused: {result:?}"
    );
    assert_eq!(host.lines(), Vec::<String>::new(), "the host read nothing");
}

#[test]
fn a_refused_hello_is_an_error() {
    let host = FakeHost::start("refused", host_answer);
    let mut discovery = host.discovery();
    discovery.token = "f".repeat(64);
    let result = Client::connect(&discovery, "test");
    assert!(
        matches!(&result, Err(ClientError::HelloRefused(error)) if error.kind == ErrorKind::Refused),
        "refused: {result:?}"
    );
    drop(result);
    assert_eq!(host.lines().len(), 1, "the host read the hello alone");
}

#[test]
fn an_answer_over_16_mib_is_refused() {
    let host = FakeHost::start("too-long", |_| {
        let mut line = " ".repeat(MAX_ANSWER_LINE + 1);
        line.push('\n');
        Some(line)
    });
    let result = Client::connect(&host.discovery(), "test");
    assert!(
        matches!(result, Err(ClientError::Line(LineError::TooLong))),
        "refused: {result:?}"
    );
    drop(result);
    host.lines();
}

#[test]
fn an_answer_with_another_id_is_refused() {
    let host = FakeHost::start("wrong-id", |line| {
        let hello = Hello::from_line(line).ok()?;
        Some(
            Answer {
                id: hello.id + 8,
                result: Ok(hello_answer().to_json()),
            }
            .to_line(),
        )
    });
    let result = Client::connect(&host.discovery(), "test");
    assert!(
        matches!(result, Err(ClientError::WrongId { sent: 1, got: 9 })),
        "refused: {result:?}"
    );
    drop(result);
    host.lines();
}

#[test]
fn a_host_that_closes_before_answering_is_reported() {
    let host = FakeHost::start("closed", |line| {
        Hello::from_line(line).ok()?;
        host_answer(line)
    });
    let mut client = Client::connect(&host.discovery(), "test").unwrap();
    let result = client.request("app.info", None);
    assert!(
        matches!(result, Err(ClientError::Closed)),
        "closed: {result:?}"
    );
    drop(client);
    host.lines();
}

#[test]
fn a_host_that_closed_before_the_request_is_reported() {
    let (discovery, host) = serve_after_hello("closed-early", |_, _| {});
    let mut client = Client::connect(&discovery, "test").unwrap();
    host.join().unwrap();
    let result = client.request("app.info", None);
    assert!(
        matches!(result, Err(ClientError::Closed)),
        "closed: {result:?}"
    );
}

#[test]
fn a_connection_the_host_closed_is_closed_for_every_call() {
    for kind in [io::ErrorKind::BrokenPipe, io::ErrorKind::ConnectionReset] {
        assert!(
            matches!(write_error(kind.into()), ClientError::Closed),
            "a write: {kind}"
        );
        assert!(
            matches!(read_error(LineError::Io(kind.into())), ClientError::Closed),
            "a read: {kind}"
        );
    }
}

#[test]
fn what_a_host_sent_before_it_closed_is_still_read() {
    let (mut client, mut host) = UnixStream::pair().unwrap();
    host.write_all(b"hi").unwrap();
    drop(host);
    let mut buf = [0; 8];
    let read = platform::read(&mut client, &mut buf, Some(SHORT)).unwrap();
    assert_eq!(&buf[..read], b"hi", "what it sent");
    let read = platform::read(&mut client, &mut buf, Some(SHORT)).unwrap();
    assert_eq!(read, 0, "the end");
}

#[test]
fn only_the_error_of_a_closed_socket_is_left_out_of_a_timeout() {
    let closed = io::Error::from_raw_os_error(libc::EINVAL);
    platform::ignore_closed(Err(closed)).unwrap();
    let (mut client, _host) = UnixStream::pair().unwrap();
    // A refused timeout leaves this one, so a read that ignored the refusal would end too.
    client.set_read_timeout(Some(SHORT)).unwrap();
    let zero = Some(Duration::ZERO);
    let read = platform::read(&mut client, &mut [0], zero).unwrap_err();
    assert_eq!(read.kind(), io::ErrorKind::InvalidInput, "a read");
    let write = platform::write(&mut client, b"x", zero).unwrap_err();
    assert_eq!(write.kind(), io::ErrorKind::InvalidInput, "a write");
}

#[test]
fn a_request_of_exactly_1_mib_is_sent_and_one_byte_more_is_not() {
    let host = FakeHost::start("long-request", host_answer);
    let mut client = Client::connect(&host.discovery(), "test").unwrap();
    // The line of a request with empty text arguments, without its `\n`. Ids 2 and 3, which the
    // two requests get, have the same length.
    let empty = Request {
        id: 2,
        op: "app.info".to_owned(),
        args: Some(Json::Str(String::new())),
    };
    let room = MAX_REQUEST_LINE - (empty.to_line().len() - 1);

    let over = client.request("app.info", Some(Json::Str("x".repeat(room + 1))));
    assert!(
        matches!(over, Err(ClientError::RequestTooLong)),
        "one byte over 1 MiB: {over:?}"
    );
    let at_cap = client.request("app.info", Some(Json::Str("x".repeat(room))));
    assert_eq!(
        at_cap.unwrap(),
        Ok(Json::Str("app.info".to_owned())),
        "exactly 1 MiB"
    );
    drop(client);
    let lines = host.lines();
    assert_eq!(lines.len(), 2, "the hello and the request at the cap");
    assert_eq!(lines[1].len(), MAX_REQUEST_LINE, "the request's line");
}

#[test]
fn a_hello_answer_with_another_protocol_is_refused() {
    let host = FakeHost::start("host-protocol", |line| {
        let hello = Hello::from_line(line).ok()?;
        let mut answer = hello_answer();
        answer.protocol = PROTOCOL + 1;
        Some(
            Answer {
                id: hello.id,
                result: Ok(answer.to_json()),
            }
            .to_line(),
        )
    });
    let result = Client::connect(&host.discovery(), "test");
    assert!(
        matches!(result, Err(ClientError::UnsupportedProtocol { host }) if host == PROTOCOL + 1),
        "refused: {result:?}"
    );
    drop(result);
    host.lines();
}

#[test]
fn checks_the_discovery_file_before_connecting() {
    let mut discovery = discovery_at("/nonexistent/achart-dev-channel.sock");
    let unreachable = Client::connect(&discovery, "test");
    assert!(
        matches!(unreachable, Err(ClientError::Unreachable(_))),
        "no socket: {unreachable:?}"
    );

    discovery.protocol = PROTOCOL + 1;
    let newer = Client::connect(&discovery, "test");
    assert!(
        matches!(newer, Err(ClientError::UnsupportedProtocol { host }) if host == PROTOCOL + 1),
        "checked before connecting: {newer:?}"
    );

    discovery.protocol = PROTOCOL;
    discovery.address = "channel.sock".to_owned();
    let relative = Client::connect(&discovery, "test");
    assert!(
        matches!(relative, Err(ClientError::BadAddress(_))),
        "relative path: {relative:?}"
    );
}

#[test]
fn only_a_missing_or_refusing_socket_means_dev_mode_is_off() {
    let cases = [
        (
            io::ErrorKind::NotFound,
            "the app isn't running with dev mode on",
        ),
        (
            io::ErrorKind::ConnectionRefused,
            "the app isn't running with dev mode on",
        ),
        (
            io::ErrorKind::PermissionDenied,
            "can't connect to the app's channel",
        ),
    ];
    for (kind, message) in cases {
        let error = ClientError::Unreachable(io::Error::from(kind));
        assert!(
            error.to_string().starts_with(message),
            "{kind}: `{error}` should start with `{message}`"
        );
    }
}

#[test]
fn the_socket_peer_is_this_process_user() {
    let file =
        std::env::temp_dir().join(format!("achart-dev-channel-{}-owner", std::process::id()));
    std::fs::write(&file, b"").unwrap();
    let owner = std::fs::metadata(&file).unwrap().uid();
    std::fs::remove_file(&file).unwrap();
    assert_eq!(
        platform::current_user().unwrap(),
        owner,
        "the user that owns the files this process creates"
    );

    let (client_end, _host_end) = UnixStream::pair().unwrap();
    let peer = platform::server_user(&client_end, &discovery_at("/unused")).unwrap();
    assert_eq!(peer, owner, "the peer's user");
}

#[test]
fn a_host_that_never_answers_the_hello_times_out() {
    let host = FakeHost::start("silent-hello", |_| Some(String::new()));
    let own_user = platform::current_user().unwrap();
    let result = Client::connect_as(&host.discovery(), "test", &own_user, SHORT);
    assert!(
        matches!(result, Err(ClientError::Timeout)),
        "timed out: {result:?}"
    );
    drop(result);
    assert_eq!(host.lines().len(), 1, "the host read the hello");
}

#[test]
fn a_timeout_too_large_for_a_deadline_waits_without_one() {
    let host = FakeHost::start("no-deadline", host_answer);
    let mut client = Client::connect(&host.discovery(), "test").unwrap();
    client.set_timeout(Duration::MAX);
    let answer = client.request("app.info", None).unwrap();
    assert_eq!(answer, Ok(Json::Str("app.info".to_owned())), "the answer");
    drop(client);
    host.lines();
}

#[test]
fn a_late_answer_is_never_read_as_the_next_one() {
    let (release_answer, wait_for_release) = mpsc::channel::<()>();
    let host = FakeHost::start("late", move |line| {
        // Answers the hello at once, and a request once the client has given up on it. A client
        // with no deadline never gives up, so the host answers after `HOST_READ_TIMEOUT` anyway,
        // and the request gets the answer instead of `Timeout`.
        if Hello::from_line(line).is_err() {
            let _timed_out = wait_for_release.recv_timeout(HOST_READ_TIMEOUT);
        }
        host_answer(line)
    });
    let mut client = Client::connect(&host.discovery(), "test").unwrap();
    client.set_timeout(SHORT);
    let first = client.request("app.info", None);
    assert!(
        matches!(first, Err(ClientError::Timeout)),
        "timed out: {first:?}"
    );
    release_answer.send(()).unwrap();
    let second = client.request("graph.nodes", None);
    assert!(
        matches!(second, Err(ClientError::Unusable)),
        "the connection is closed: {second:?}"
    );
    drop(client);
    let lines = host.lines();
    assert_eq!(lines.len(), 2, "the hello and the first request alone");
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the host waits between bytes to answer slowly"
)]
fn a_timeout_counts_the_whole_answer_not_each_read() {
    let (discovery, host) = serve_after_hello("trickle", |mut writer, mut reader| {
        let request = read_line(&mut reader, MAX_REQUEST_LINE).unwrap().unwrap();
        // Each byte comes well within the client's timeout, and the whole line well after it.
        for byte in host_answer(&request).unwrap().bytes() {
            thread::sleep(SHORT / 4);
            if writer.write_all(&[byte]).is_err() {
                break;
            }
        }
    });
    let mut client = Client::connect(&discovery, "test").unwrap();
    client.set_timeout(SHORT);
    let result = client.request("app.info", None);
    assert!(
        matches!(result, Err(ClientError::Timeout)),
        "timed out: {result:?}"
    );
    drop(client);
    host.join().unwrap();
}

#[test]
fn a_zero_timeout_gives_up_before_writing() {
    let host = FakeHost::start("zero", host_answer);
    let mut client = Client::connect(&host.discovery(), "test").unwrap();
    client.set_timeout(Duration::ZERO);
    let result = client.request("app.info", None);
    assert!(
        matches!(result, Err(ClientError::Timeout)),
        "timed out: {result:?}"
    );
    drop(client);
    assert_eq!(host.lines().len(), 1, "the host read the hello alone");
}

#[test]
fn a_request_the_host_never_reads_times_out() {
    let (done, wait_for_done) = mpsc::channel::<()>();
    let (discovery, host) = serve_after_hello("unread", move |_, _| {
        // Reads nothing more until the test is done, so a long request fills the socket. A
        // client with no deadline never finishes, so the host closes after `HOST_READ_TIMEOUT`
        // anyway, and the write fails with `Closed` instead of `Timeout`.
        let _timed_out = wait_for_done.recv_timeout(HOST_READ_TIMEOUT);
    });
    let mut client = Client::connect(&discovery, "test").unwrap();
    client.set_timeout(SHORT);
    // As long as a request may be, far more than a socket's buffer holds, so the write is what
    // times out.
    let big = Json::Str("x".repeat(MAX_REQUEST_LINE - 64));
    let result = client.request("app.info", Some(big));
    assert!(
        matches!(result, Err(ClientError::Timeout)),
        "timed out: {result:?}"
    );
    done.send(()).unwrap();
    host.join().unwrap();
}

#[test]
fn only_a_wait_that_ran_out_is_a_timeout() {
    let timed_out = || io::Error::from(io::ErrorKind::TimedOut);
    let failed = || io::Error::from(io::ErrorKind::PermissionDenied);
    assert!(
        matches!(write_error(timed_out()), ClientError::Timeout),
        "a write that ran out"
    );
    assert!(
        matches!(write_error(failed()), ClientError::Io(_)),
        "a write that failed"
    );
    assert!(
        matches!(read_error(LineError::Io(timed_out())), ClientError::Timeout),
        "a read that ran out"
    );
    assert!(
        matches!(
            read_error(LineError::Io(failed())),
            ClientError::Line(LineError::Io(_))
        ),
        "a read that failed"
    );
    assert!(
        matches!(
            read_error(LineError::Truncated),
            ClientError::Line(LineError::Truncated)
        ),
        "a line cut off"
    );
}

/// Checks each error's message starts with the text given, and whether it has a source.
fn check_errors(cases: Vec<(ClientError, &str, bool)>) {
    for (error, message, has_source) in cases {
        assert!(
            error.to_string().starts_with(message),
            "`{error}` should start with `{message}`"
        );
        assert_eq!(error.source().is_some(), has_source, "source of {error}");
    }
}

#[test]
fn connect_errors_say_what_failed_and_keep_their_cause() {
    check_errors(vec![
        (
            ClientError::UnsupportedProtocol { host: 2 },
            "the app speaks protocol 2 and this client speaks 1",
            false,
        ),
        (
            ClientError::BadAddress("x".to_owned()),
            "\"x\" isn't a local channel address",
            false,
        ),
        (
            ClientError::Unreachable(io::Error::from(io::ErrorKind::NotFound)),
            "the app isn't running with dev mode on",
            true,
        ),
        (
            ClientError::PeerCheck(io::Error::from(io::ErrorKind::PermissionDenied)),
            "can't read the channel host's user",
            true,
        ),
        (
            ClientError::NotSameUser,
            "the channel's host runs as another user",
            false,
        ),
        (
            ClientError::WrongProcess {
                expected: 4,
                actual: 8,
            },
            "the channel's pipe belongs to process 8, not the app's process 4",
            false,
        ),
    ]);
}

#[test]
fn answer_errors_say_what_failed_and_keep_their_cause() {
    let refused = ErrorAnswer {
        kind: ErrorKind::Refused,
        message: "wrong token".to_owned(),
    };
    check_errors(vec![
        (
            ClientError::HelloRefused(refused),
            "the app refused the connection: refused: wrong token",
            true,
        ),
        (
            ClientError::RequestTooLong,
            "the request is over 1048576 bytes",
            false,
        ),
        (ClientError::Closed, "the app closed the connection", false),
        (
            ClientError::Line(LineError::TooLong),
            "can't read the answer: the line is longer than allowed",
            true,
        ),
        (
            ClientError::BadAnswer(ParseError::NotObject),
            "the answer is malformed: not a JSON object",
            true,
        ),
        (
            ClientError::WrongId { sent: 2, got: 3 },
            "the answer to request 2 has id 3",
            false,
        ),
        (ClientError::Timeout, "the app didn't answer in time", false),
        (
            ClientError::Unusable,
            "an earlier request failed, so the connection is closed",
            false,
        ),
        (
            ClientError::Io(io::Error::from(io::ErrorKind::PermissionDenied)),
            "can't write to the app",
            true,
        ),
    ]);
}
