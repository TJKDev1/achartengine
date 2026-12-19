//! The client against a fake host on a real Unix socket.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};

use super::*;
use crate::message::ErrorKind;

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
        let path = std::env::temp_dir().join(format!(
            "achart-dev-channel-{}-{case}.sock",
            std::process::id()
        ));
        drop(std::fs::remove_file(&path));
        let listener = UnixListener::bind(&path).unwrap();
        let thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut lines = Vec::new();
            for line in BufReader::new(stream).lines() {
                let line = line.unwrap();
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
    let result = Client::connect_as(&host.discovery(), "test", &someone_else);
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
fn a_request_over_1_mib_is_not_sent() {
    let host = FakeHost::start("long-request", host_answer);
    let mut client = Client::connect(&host.discovery(), "test").unwrap();
    let args = Json::Str("x".repeat(MAX_REQUEST_LINE));
    let result = client.request("app.info", Some(args));
    assert!(
        matches!(result, Err(ClientError::RequestTooLong)),
        "refused: {result:?}"
    );
    let fits = client.request("app.info", None).unwrap();
    assert_eq!(
        fits,
        Ok(Json::Str("app.info".to_owned())),
        "the next request"
    );
    drop(client);
    assert_eq!(host.lines().len(), 2, "the hello and the request that fits");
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
