//! The messages on the channel: a client's hello and requests, and the host's answers (ADR 0074).
//!
//! Each message is one line of compact JSON. `to_line` gives that line with its `\n`, and
//! `from_line` reads one with or without it. Readers ignore members they don't know, so a newer
//! peer can add fields without a protocol change.

use std::fmt;

use achart_json::{Json, SyntaxError};

use crate::fields::{Fields, member, number, string, take_member};

/// The first message on a connection: the token from `channel.json` and the protocol version.
///
/// `Debug` hides the token, so logging a hello doesn't print it.
#[derive(Clone, PartialEq, Eq)]
pub struct Hello {
    /// The request id; the answer repeats it.
    pub id: u64,
    /// The token from `channel.json`, 64 hex digits.
    pub token: String,
    /// The protocol version the client speaks.
    pub protocol: u32,
    /// The client's name and version, such as `achart-dev 0.3.0`, for the host's logs.
    pub client: String,
}

impl Hello {
    /// The hello as one line of JSON ended by `\n`.
    #[must_use]
    pub fn to_line(&self) -> String {
        encode_line(&Json::Object(vec![
            member("id", number(self.id)),
            member("op", string("hello")),
            member("token", string(&self.token)),
            member("protocol", number(self.protocol)),
            member("client", string(&self.client)),
        ]))
    }

    /// Reads a hello from one line of JSON.
    ///
    /// # Errors
    ///
    /// [`ParseError`] if the line isn't a JSON object, its `op` isn't `hello`, or a member is
    /// missing or has the wrong type.
    pub fn from_line(line: &str) -> Result<Self, ParseError> {
        let value = parse_json(line)?;
        let fields = Fields::of(&value)?;
        if fields.str("op")? != "hello" {
            return Err(ParseError::Invalid("op"));
        }
        Ok(Self {
            id: fields.u64("id")?,
            token: fields.str("token")?.to_owned(),
            protocol: fields.u32("protocol")?,
            client: fields.str("client")?.to_owned(),
        })
    }
}

impl fmt::Debug for Hello {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hello")
            .field("id", &self.id)
            .field("token", &"<hidden>")
            .field("protocol", &self.protocol)
            .field("client", &self.client)
            .finish()
    }
}

/// A request for one operation, such as `logs.read`, after the hello.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// An id the client picks; the answer repeats it.
    pub id: u64,
    /// The operation's name.
    pub op: String,
    /// The operation's arguments, left out of the line when `None`.
    pub args: Option<Json>,
}

impl Request {
    /// The request as one line of JSON ended by `\n`.
    #[must_use]
    pub fn to_line(&self) -> String {
        let mut members = vec![
            member("id", number(self.id)),
            member("op", string(&self.op)),
        ];
        if let Some(args) = &self.args {
            members.push(member("args", args.clone()));
        }
        encode_line(&Json::Object(members))
    }

    /// Reads a request from one line of JSON.
    ///
    /// # Errors
    ///
    /// [`ParseError`] if the line isn't a JSON object, or `id` or `op` is missing or has the
    /// wrong type.
    pub fn from_line(line: &str) -> Result<Self, ParseError> {
        let value = parse_json(line)?;
        let fields = Fields::of(&value)?;
        Ok(Self {
            id: fields.u64("id")?,
            op: fields.str("op")?.to_owned(),
            args: fields.get("args").cloned(),
        })
    }
}

/// The host's answer to a hello or a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The id of the request this answers.
    pub id: u64,
    /// What the operation gave (the line's `ok` member), or why it failed (`error`).
    pub result: Result<Json, ErrorAnswer>,
}

impl Answer {
    /// The answer as one line of JSON ended by `\n`.
    #[must_use]
    pub fn to_line(&self) -> String {
        let outcome = match &self.result {
            Ok(value) => member("ok", value.clone()),
            Err(error) => member("error", error.to_json()),
        };
        encode_line(&Json::Object(vec![member("id", number(self.id)), outcome]))
    }

    /// Reads an answer from one line of JSON.
    ///
    /// # Errors
    ///
    /// [`ParseError`] if the line isn't a JSON object, `id` is missing, it has both or neither
    /// of `ok` and `error`, or the error is malformed.
    pub fn from_line(line: &str) -> Result<Self, ParseError> {
        // Answers can be megabytes long, so `ok` is moved out of the parsed line, not copied.
        let Json::Object(mut members) = parse_json(line)? else {
            return Err(ParseError::NotObject);
        };
        let id = Fields::new(&members).u64("id")?;
        // An answer carries exactly one of `ok` and `error`.
        let result = match (
            take_member(&mut members, "ok"),
            take_member(&mut members, "error"),
        ) {
            (Some(value), None) => Ok(value),
            (None, Some(error)) => Err(ErrorAnswer::from_json(&error)?),
            (None, None) => return Err(ParseError::Missing("ok")),
            (Some(_), Some(_)) => return Err(ParseError::Invalid("error")),
        };
        Ok(Self { id, result })
    }
}

/// Why the host couldn't do what a request asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorAnswer {
    /// The kind of failure, for programs.
    pub kind: ErrorKind,
    /// What went wrong, for people.
    pub message: String,
}

impl ErrorAnswer {
    fn to_json(&self) -> Json {
        Json::Object(vec![
            member("kind", string(self.kind.name())),
            member("message", string(&self.message)),
        ])
    }

    fn from_json(value: &Json) -> Result<Self, ParseError> {
        let fields = Fields::of(value)?;
        Ok(Self {
            kind: ErrorKind::from_name(fields.str("kind")?),
            message: fields.str("message")?.to_owned(),
        })
    }
}

impl fmt::Display for ErrorAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)
    }
}

impl std::error::Error for ErrorAnswer {}

/// The kinds of error an answer can carry, from ADR 0074's table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The line isn't JSON, or the arguments don't fit the operation.
    BadRequest,
    /// No operation has that name in this protocol version.
    UnknownOp,
    /// The node, plugin, chart, window or command doesn't exist, or the plugin isn't linked.
    NotFound,
    /// A rule of the channel forbids it.
    Refused,
    /// The licence record forbids exporting the rows (ADR 0016).
    Licence,
    /// Another developer tool's permission prompt is still open.
    Busy,
    /// The operation ran and failed, such as a module that doesn't validate.
    Failed,
    /// The operation is in the protocol, but this host doesn't offer it yet; the message names
    /// the issue that adds it.
    Unsupported,
    /// A kind this crate doesn't know, by its wire name. A newer host may add kinds, and the
    /// client still shows their message.
    Other(String),
}

impl ErrorKind {
    /// Every kind ADR 0074's table names, in its order.
    pub const ALL: [Self; 8] = [
        Self::BadRequest,
        Self::UnknownOp,
        Self::NotFound,
        Self::Refused,
        Self::Licence,
        Self::Busy,
        Self::Failed,
        Self::Unsupported,
    ];

    /// The kind's name on the wire, such as `bad-request`.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::BadRequest => "bad-request",
            Self::UnknownOp => "unknown-op",
            Self::NotFound => "not-found",
            Self::Refused => "refused",
            Self::Licence => "licence",
            Self::Busy => "busy",
            Self::Failed => "failed",
            Self::Unsupported => "unsupported",
            Self::Other(name) => name,
        }
    }

    /// The kind with the wire name `name`, or [`Other`](Self::Other) for a name not in the
    /// table.
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|kind| kind.name() == name)
            .unwrap_or_else(|| Self::Other(name.to_owned()))
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What a successful hello answers: the host's protocol, versions and operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelloAnswer {
    /// The protocol version the host speaks.
    pub protocol: u32,
    /// The app's name and version, such as `AChart 0.3.0`.
    pub app: String,
    /// The engine's version.
    pub engine: String,
    /// The names of the operations the host offers.
    pub ops: Vec<String>,
}

impl HelloAnswer {
    /// The answer's `ok` value.
    #[must_use]
    pub fn to_json(&self) -> Json {
        Json::Object(vec![
            member("protocol", number(self.protocol)),
            member("app", string(&self.app)),
            member("engine", string(&self.engine)),
            member(
                "ops",
                Json::Array(self.ops.iter().map(|op| string(op)).collect()),
            ),
        ])
    }

    /// Reads a hello's `ok` value.
    ///
    /// # Errors
    ///
    /// [`ParseError`] if `value` isn't an object, or a member is missing or has the wrong type.
    pub fn from_json(value: &Json) -> Result<Self, ParseError> {
        let fields = Fields::of(value)?;
        let Json::Array(ops) = fields.required("ops")? else {
            return Err(ParseError::Invalid("ops"));
        };
        let ops = ops
            .iter()
            .map(|op| match op {
                Json::Str(name) => Ok(name.clone()),
                Json::Null | Json::Bool(_) | Json::Number(_) | Json::Array(_) | Json::Object(_) => {
                    Err(ParseError::Invalid("ops"))
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            protocol: fields.u32("protocol")?,
            app: fields.str("app")?.to_owned(),
            engine: fields.str("engine")?.to_owned(),
            ops,
        })
    }
}

/// Why a line or a file isn't the message the reader expected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The text isn't JSON.
    NotJson(SyntaxError),
    /// The JSON isn't an object.
    NotObject,
    /// The object has no member of this name.
    Missing(&'static str),
    /// The member of this name has the wrong type or value.
    Invalid(&'static str),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotJson(error) => write!(f, "not JSON: {error}"),
            Self::NotObject => f.write_str("not a JSON object"),
            Self::Missing(name) => write!(f, "no `{name}` member"),
            Self::Invalid(name) => write!(f, "the `{name}` member has the wrong type or value"),
        }
    }
}

impl std::error::Error for ParseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotJson(error) => Some(error),
            Self::NotObject | Self::Missing(_) | Self::Invalid(_) => None,
        }
    }
}

pub(crate) fn parse_json(text: &str) -> Result<Json, ParseError> {
    achart_json::parse(text).map_err(ParseError::NotJson)
}

fn encode_line(value: &Json) -> String {
    let mut text = achart_json::write_compact(value);
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> Json {
        Json::Object(vec![
            member("plugin", string("ind.sma")),
            member("after", number(340_u32)),
        ])
    }

    #[test]
    fn hello_round_trips_through_one_line() {
        let hello = Hello {
            id: 1,
            token: "ab".repeat(32),
            protocol: 1,
            client: "achart-dev 0.3.0".to_owned(),
        };
        let line = hello.to_line();
        assert_eq!(
            line,
            format!(
                "{{\"id\":1,\"op\":\"hello\",\"token\":\"{}\",\"protocol\":1,\"client\":\"achart-dev 0.3.0\"}}\n",
                "ab".repeat(32)
            ),
            "the hello is compact JSON ended by a newline"
        );
        assert_eq!(Hello::from_line(&line), Ok(hello), "round trip");
    }

    #[test]
    fn hello_debug_hides_the_token() {
        let hello = Hello {
            id: 1,
            token: "secret-token".to_owned(),
            protocol: 1,
            client: "test".to_owned(),
        };
        let debug = format!("{hello:?}");
        assert!(!debug.contains("secret-token"), "token shown in {debug}");
        assert!(debug.contains("<hidden>"), "no placeholder in {debug}");
    }

    #[test]
    fn hello_refuses_another_op() {
        let line = r#"{"id":1,"op":"app.info","token":"t","protocol":1,"client":"c"}"#;
        assert_eq!(Hello::from_line(line), Err(ParseError::Invalid("op")), "op");
    }

    #[test]
    fn requests_round_trip_with_and_without_args() {
        for (case, args) in [("with args", Some(args())), ("without args", None)] {
            let request = Request {
                id: 7,
                op: "logs.read".to_owned(),
                args,
            };
            let line = request.to_line();
            assert!(line.ends_with('\n'), "{case}: ends with a newline");
            assert_eq!(line.matches('\n').count(), 1, "{case}: one line");
            assert_eq!(Request::from_line(&line), Ok(request), "{case}: round trip");
        }
        let bare = Request {
            id: 2,
            op: "app.info".to_owned(),
            args: None,
        };
        assert_eq!(
            bare.to_line(),
            "{\"id\":2,\"op\":\"app.info\"}\n",
            "no args member when there are none"
        );
    }

    #[test]
    fn requests_and_answers_are_compact_lines() {
        let request = Request {
            id: 7,
            op: "logs.read".to_owned(),
            args: Some(args()),
        };
        assert_eq!(
            request.to_line(),
            "{\"id\":7,\"op\":\"logs.read\",\"args\":{\"plugin\":\"ind.sma\",\"after\":340}}\n",
            "a request"
        );
        let ok = Answer {
            id: 7,
            result: Ok(Json::Bool(true)),
        };
        assert_eq!(ok.to_line(), "{\"id\":7,\"ok\":true}\n", "an answer");
        let error = Answer {
            id: 8,
            result: Err(ErrorAnswer {
                kind: ErrorKind::NotFound,
                message: "no plugin".to_owned(),
            }),
        };
        assert_eq!(
            error.to_line(),
            "{\"id\":8,\"error\":{\"kind\":\"not-found\",\"message\":\"no plugin\"}}\n",
            "an error answer"
        );
    }

    #[test]
    fn answers_round_trip_for_every_error_kind() {
        let ok = Answer {
            id: 7,
            result: Ok(args()),
        };
        assert_eq!(Answer::from_line(&ok.to_line()), Ok(ok), "ok answer");
        let newer = ErrorKind::Other("unavailable".to_owned());
        for kind in ErrorKind::ALL.into_iter().chain([newer]) {
            let answer = Answer {
                id: 8,
                result: Err(ErrorAnswer {
                    kind: kind.clone(),
                    message: "no plugin ind.nope is linked".to_owned(),
                }),
            };
            let line = answer.to_line();
            assert!(
                line.contains(&format!("\"kind\":\"{}\"", kind.name())),
                "{kind}: wire name in {line}"
            );
            assert_eq!(Answer::from_line(&line), Ok(answer), "{kind}: round trip");
        }
    }

    #[test]
    fn error_kind_names_match_the_adr_table() {
        let names: Vec<_> = ErrorKind::ALL.iter().map(ErrorKind::name).collect();
        assert_eq!(
            names,
            [
                "bad-request",
                "unknown-op",
                "not-found",
                "refused",
                "licence",
                "busy",
                "failed",
                "unsupported"
            ],
            "names from ADR 0074"
        );
        for name in names {
            assert_eq!(ErrorKind::from_name(name).name(), name, "{name} is known");
            assert!(
                !matches!(ErrorKind::from_name(name), ErrorKind::Other(_)),
                "{name} is in the table"
            );
        }
        assert_eq!(
            ErrorKind::from_name("nope"),
            ErrorKind::Other("nope".to_owned()),
            "a kind from a newer host"
        );
    }

    #[test]
    fn answers_that_break_the_format_are_refused() {
        let cases = [
            ("not JSON", "{", "not JSON"),
            ("array", "[1]", "not a JSON object"),
            ("no id", r#"{"ok":1}"#, "no `id` member"),
            ("negative id", r#"{"id":-1,"ok":1}"#, "the `id` member"),
            ("neither", r#"{"id":1}"#, "no `ok` member"),
            (
                "both",
                r#"{"id":1,"ok":1,"error":{}}"#,
                "the `error` member",
            ),
            (
                "no message",
                r#"{"id":1,"error":{"kind":"busy"}}"#,
                "no `message` member",
            ),
        ];
        for (case, line, message) in cases {
            let error = Answer::from_line(line).expect_err(case);
            assert!(
                error.to_string().starts_with(message),
                "{case}: {error} should start with {message}"
            );
        }
    }

    #[test]
    fn unknown_members_are_ignored() {
        let line = r#"{"id":3,"ok":true,"later":"field"}"#;
        assert_eq!(
            Answer::from_line(line),
            Ok(Answer {
                id: 3,
                result: Ok(Json::Bool(true))
            }),
            "a newer host's extra member"
        );
    }

    #[test]
    fn hello_answer_round_trips() {
        let answer = HelloAnswer {
            protocol: 1,
            app: "AChart 0.3.0".to_owned(),
            engine: "0.1.0".to_owned(),
            ops: vec!["app.info".to_owned(), "graph.nodes".to_owned()],
        };
        assert_eq!(
            HelloAnswer::from_json(&answer.to_json()),
            Ok(answer),
            "round trip"
        );
        let bad_ops = parse_json(r#"{"protocol":1,"app":"a","engine":"e","ops":[1]}"#).unwrap();
        assert_eq!(
            HelloAnswer::from_json(&bad_ops),
            Err(ParseError::Invalid("ops")),
            "an op that isn't a string"
        );
    }

    #[test]
    fn errors_say_what_failed_and_keep_their_cause() {
        use std::error::Error as _;

        let syntax = achart_json::parse("{").expect_err("not JSON");
        let cases = [
            (
                ParseError::NotJson(syntax),
                format!("not JSON: {syntax}"),
                true,
            ),
            (ParseError::NotObject, "not a JSON object".to_owned(), false),
            (
                ParseError::Missing("id"),
                "no `id` member".to_owned(),
                false,
            ),
            (
                ParseError::Invalid("id"),
                "the `id` member has the wrong type or value".to_owned(),
                false,
            ),
        ];
        for (error, message, has_source) in cases {
            assert_eq!(error.to_string(), message, "message of {error:?}");
            assert_eq!(error.source().is_some(), has_source, "source of {error}");
        }
        let answer = ErrorAnswer {
            kind: ErrorKind::NotFound,
            message: "no plugin ind.nope is linked".to_owned(),
        };
        assert_eq!(
            answer.to_string(),
            "not-found: no plugin ind.nope is linked",
            "an error answer"
        );
        assert_eq!(ErrorKind::Busy.to_string(), "busy", "a kind");
        assert_eq!(
            ErrorKind::Other("later".to_owned()).to_string(),
            "later",
            "a kind from a newer host"
        );
    }
}
