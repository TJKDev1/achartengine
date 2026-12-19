//! One connection's thread: the hello, then each request handed to the event loop in turn.

use std::io::{BufReader, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use achart_dev_channel::{
    Answer, ErrorAnswer, ErrorKind, Hello, HelloAnswer, MAX_REQUEST_LINE, PROTOCOL, Request,
    read_line,
};

use super::{ENGINE_VERSION, Inbox, OPERATIONS, platform};

/// What a hello must carry, and what the host answers it with.
pub(super) struct HelloCheck {
    /// 64 hex digits, as `channel.json` gives them.
    pub(super) token: String,
    /// The app's name and version.
    pub(super) app: String,
    /// How long a connection has to send its hello.
    pub(super) within: Duration,
}

/// Serves one connection until the client closes it, it breaks, or the channel closes.
///
/// The first line must be a hello with the token, within [`HelloCheck::within`]. Every later
/// line is a request, which goes to the event loop through `inbox`; its answer is written back
/// before the next line is read, so answers come in the order of the requests.
pub(super) fn serve(stream: &platform::Stream, hello: &HelloCheck, inbox: &Inbox) {
    let mut reader = BufReader::new(stream);
    if let Some(client) = check_hello_before_deadline(&mut reader, stream, hello) {
        answer_requests(&mut reader, stream, inbox, &client);
    }
    platform::shut_down(stream);
}

/// [`check_hello`], with a watchdog thread that ends the read if no line arrives within
/// [`HelloCheck::within`]. Returns the client's name if the hello was right.
fn check_hello_before_deadline(
    reader: &mut BufReader<&platform::Stream>,
    stream: &platform::Stream,
    hello: &HelloCheck,
) -> Option<String> {
    let (hello_done, deadline) = mpsc::channel::<()>();
    // The watchdog ends as soon as `hello_done` drops, or interrupts the stream when the time
    // is up, which ends the blocked read below.
    thread::scope(|scope| {
        scope.spawn(move || {
            if deadline.recv_timeout(hello.within) == Err(RecvTimeoutError::Timeout) {
                platform::interrupt(stream);
            }
        });
        let accepted = check_hello(reader, stream, hello);
        drop(hello_done);
        accepted
    })
}

/// Reads the first line, which must be a hello with the token and the host's protocol, and
/// answers it. Returns the client's name, such as `achart-dev 0.3.0`, if the hello was right.
fn check_hello(
    reader: &mut BufReader<&platform::Stream>,
    mut writer: &platform::Stream,
    check: &HelloCheck,
) -> Option<String> {
    let Ok(Some(line)) = read_line(reader, MAX_REQUEST_LINE) else {
        return None;
    };
    let (answer, client) = match Hello::from_line(&line) {
        Err(_) => (
            Answer {
                id: UNKNOWN_ID,
                result: Err(error(
                    ErrorKind::BadRequest,
                    "the first message must be a hello",
                )),
            },
            None,
        ),
        Ok(hello) => {
            let result = hello_result(&hello, check);
            let client = result.is_ok().then(|| hello.client.clone());
            (
                Answer {
                    id: hello.id,
                    result,
                },
                client,
            )
        }
    };
    writer
        .write_all(answer.to_line().as_bytes())
        .ok()
        .and(client)
}

/// The answer to a well-formed hello: the host's versions and operations, or why it's refused.
/// The token is checked first, so a client without it learns nothing else.
fn hello_result(
    hello: &Hello,
    check: &HelloCheck,
) -> Result<achart_dev_channel::Json, ErrorAnswer> {
    if !same_token(&hello.token, &check.token) {
        return Err(error(ErrorKind::Refused, "wrong token"));
    }
    if hello.protocol != PROTOCOL {
        return Err(error(
            ErrorKind::BadRequest,
            format!(
                "this host speaks protocol {PROTOCOL}, not {}",
                hello.protocol
            ),
        ));
    }
    Ok(HelloAnswer {
        protocol: PROTOCOL,
        app: check.app.clone(),
        engine: ENGINE_VERSION.to_owned(),
        ops: OPERATIONS.iter().map(|&op| op.to_owned()).collect(),
    }
    .to_json())
}

/// Reads requests and writes their answers until the stream ends or the channel closes.
fn answer_requests(
    reader: &mut BufReader<&platform::Stream>,
    mut writer: &platform::Stream,
    inbox: &Inbox,
    client: &str,
) {
    // A line over the cap, cut off or not UTF-8 leaves the stream somewhere in a line, so the
    // connection closes.
    while let Ok(Some(line)) = read_line(reader, MAX_REQUEST_LINE) {
        let answer = match Request::from_line(&line) {
            Err(parse) => Answer {
                id: UNKNOWN_ID,
                result: Err(error(ErrorKind::BadRequest, parse.to_string())),
            },
            Ok(request) if request.op == "hello" => Answer {
                id: request.id,
                result: Err(error(
                    ErrorKind::BadRequest,
                    "the connection said hello already",
                )),
            },
            Ok(request) => match inbox.ask(request, client) {
                Some(answer) => answer,
                None => return,
            },
        };
        if writer.write_all(answer.to_line().as_bytes()).is_err() {
            return;
        }
    }
}

/// The id of an answer to a line whose own id couldn't be read.
const UNKNOWN_ID: u64 = 0;

fn error(kind: ErrorKind, message: impl Into<String>) -> ErrorAnswer {
    ErrorAnswer {
        kind,
        message: message.into(),
    }
}

/// Whether two tokens are equal, in a time that depends only on their lengths, so a client
/// can't find the token a byte at a time by timing its hellos.
fn same_token(given: &str, token: &str) -> bool {
    if given.len() != token.len() {
        return false;
    }
    let difference = given
        .bytes()
        .zip(token.bytes())
        .fold(0_u8, |difference, (a, b)| difference | (a ^ b));
    std::hint::black_box(difference) == 0
}

#[cfg(test)]
mod tests {
    use super::same_token;

    #[test]
    fn tokens_are_the_same_only_when_every_byte_is() {
        let token = "ab".repeat(32);
        let cases = [
            (token.clone(), true, "the token itself"),
            (
                format!("{}ac", "ab".repeat(31)),
                false,
                "the last digit differs",
            ),
            (
                format!("bb{}", "ab".repeat(31)),
                false,
                "the first digit differs",
            ),
            ("ab".repeat(31), false, "shorter"),
            (
                format!("cbcb{}", "ab".repeat(30)),
                false,
                "two digits differ by the same bits",
            ),
            (String::new(), false, "empty"),
        ];
        for (given, same, case) in cases {
            assert_eq!(same_token(&given, &token), same, "{case}");
        }
    }
}
