//! `channel.json`, the discovery file that says where a host's channel listens (ADR 0074).

use std::fmt;
use std::io;
use std::path::Path;

use achart_json::Json;

use crate::fields::{Fields, member, number, string};
use crate::message::{ParseError, parse_json};

/// The discovery file's name in the dev folder.
pub const DISCOVERY_FILE: &str = "channel.json";

/// The version of the discovery file's layout this crate reads and writes.
pub const DISCOVERY_FORMAT: u32 = 1;

/// How to reach a running host: the contents of `channel.json`.
///
/// The host writes the file after its socket opens and removes it before the socket closes.
/// `Debug` hides the token.
#[derive(Clone, PartialEq, Eq)]
pub struct Discovery {
    /// The protocol version the host speaks.
    pub protocol: u32,
    /// The host's process id. On Windows the client checks the pipe's server is this process.
    pub pid: u32,
    /// The app's name and version, such as `AChart 0.3.0`.
    pub app: String,
    /// The engine's version.
    pub engine: String,
    /// The socket's absolute path on macOS and Linux, or the pipe's name on Windows
    /// (`\\.\pipe\achart-dev-` and 32 hex digits).
    pub address: String,
    /// The token a client sends in its hello: 64 hex digits, new each time the channel opens.
    pub token: String,
}

impl Discovery {
    /// Reads `channel.json` in the host's dev folder.
    ///
    /// # Errors
    ///
    /// [`DiscoveryError::NoFile`] if there is no `channel.json`, which means no host has the
    /// channel open; otherwise the errors of [`parse`](Self::parse), or
    /// [`DiscoveryError::Io`] if reading fails.
    pub fn read(dev_folder: &Path) -> Result<Self, DiscoveryError> {
        let text = match std::fs::read_to_string(dev_folder.join(DISCOVERY_FILE)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(DiscoveryError::NoFile);
            }
            Err(error) => return Err(DiscoveryError::Io(error)),
        };
        Self::parse(&text)
    }

    /// Reads the text of a `channel.json`.
    ///
    /// # Errors
    ///
    /// [`DiscoveryError::UnsupportedFormat`] if the file's `format` isn't
    /// [`DISCOVERY_FORMAT`], and [`DiscoveryError::Parse`] if the text isn't a JSON object, a
    /// member is missing or has the wrong type, or the token isn't 64 hex digits.
    pub fn parse(text: &str) -> Result<Self, DiscoveryError> {
        let value = parse_json(text)?;
        let fields = Fields::of(&value)?;
        let format = fields.u32("format")?;
        if format != DISCOVERY_FORMAT {
            return Err(DiscoveryError::UnsupportedFormat(format));
        }
        let token = fields.str("token")?;
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ParseError::Invalid("token").into());
        }
        Ok(Self {
            protocol: fields.u32("protocol")?,
            pid: fields.u32("pid")?,
            app: fields.str("app")?.to_owned(),
            engine: fields.str("engine")?.to_owned(),
            address: fields.str("address")?.to_owned(),
            token: token.to_owned(),
        })
    }

    /// The text of `channel.json` for this host, indented as JSON, ended by `\n`.
    #[must_use]
    pub fn to_text(&self) -> String {
        achart_json::write(&Json::Object(vec![
            member("format", number(DISCOVERY_FORMAT)),
            member("protocol", number(self.protocol)),
            member("pid", number(self.pid)),
            member("app", string(&self.app)),
            member("engine", string(&self.engine)),
            member("address", string(&self.address)),
            member("token", string(&self.token)),
        ]))
    }
}

impl fmt::Debug for Discovery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Discovery")
            .field("protocol", &self.protocol)
            .field("pid", &self.pid)
            .field("app", &self.app)
            .field("engine", &self.engine)
            .field("address", &self.address)
            .field("token", &"<hidden>")
            .finish()
    }
}

/// Why `channel.json` couldn't be read.
#[derive(Debug)]
pub enum DiscoveryError {
    /// The dev folder has no `channel.json`: no host has the channel open.
    NoFile,
    /// Reading the file failed.
    Io(io::Error),
    /// The file's `format` is one this crate doesn't read, so the host is newer or older.
    UnsupportedFormat(u32),
    /// The file isn't a valid discovery file.
    Parse(ParseError),
}

impl From<ParseError> for DiscoveryError {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFile => write!(
                f,
                "no {DISCOVERY_FILE}: the app isn't running with dev mode on"
            ),
            Self::Io(error) => write!(f, "can't read {DISCOVERY_FILE}: {error}"),
            Self::UnsupportedFormat(format) => write!(
                f,
                "{DISCOVERY_FILE} has format {format}, and this client reads format {DISCOVERY_FORMAT}"
            ),
            Self::Parse(error) => write!(f, "{DISCOVERY_FILE} is malformed: {error}"),
        }
    }
}

impl std::error::Error for DiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Parse(error) => Some(error),
            Self::NoFile | Self::UnsupportedFormat(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Discovery {
        Discovery {
            protocol: 1,
            pid: 4242,
            app: "AChart 0.3.0".to_owned(),
            engine: "0.1.0".to_owned(),
            address: "/Users/ada/Library/Application Support/AChart/dev/channel.sock".to_owned(),
            token: "9f2c".repeat(16),
        }
    }

    /// The example from ADR 0074 with the member `name` set to the JSON text `value`, or left out
    /// when `value` is `None`.
    fn adr_text_with(name: &str, value: Option<&str>) -> String {
        let members = [
            ("format", "1".to_owned()),
            ("protocol", "1".to_owned()),
            ("pid", "4242".to_owned()),
            ("app", "\"AChart 0.3.0\"".to_owned()),
            ("engine", "\"0.1.0\"".to_owned()),
            ("address", "\"/tmp/dev/channel.sock\"".to_owned()),
            ("token", format!("\"{}\"", "9f2c".repeat(16))),
        ];
        let lines: Vec<String> = members
            .iter()
            .filter_map(|(member, text)| {
                if *member != name {
                    return Some(format!("\"{member}\": {text}"));
                }
                value.map(|value| format!("\"{member}\": {value}"))
            })
            .collect();
        format!("{{\n{}\n}}\n", lines.join(",\n"))
    }

    /// The example from ADR 0074 as it is.
    fn adr_text() -> String {
        adr_text_with("", None)
    }

    #[test]
    fn reads_the_adr_example() {
        let discovery = Discovery::parse(&adr_text()).unwrap();
        assert_eq!(discovery.protocol, 1, "protocol");
        assert_eq!(discovery.pid, 4242, "pid");
        assert_eq!(discovery.app, "AChart 0.3.0", "app");
        assert_eq!(discovery.engine, "0.1.0", "engine");
        assert_eq!(discovery.address, "/tmp/dev/channel.sock", "address");
        assert_eq!(discovery.token, "9f2c".repeat(16), "token");
    }

    #[test]
    fn round_trips_through_its_text() {
        let discovery = example();
        let text = discovery.to_text();
        assert!(
            text.starts_with("{\n  \"format\": 1,"),
            "format first: {text}"
        );
        assert_eq!(Discovery::parse(&text).unwrap(), discovery, "round trip");
    }

    #[test]
    fn debug_hides_the_token() {
        let debug = format!("{:?}", example());
        assert!(!debug.contains("9f2c"), "token shown in {debug}");
        assert!(debug.contains("4242"), "pid missing from {debug}");
    }

    #[test]
    fn refuses_files_that_break_the_format() {
        let short_token = format!("\"{}\"", "ab".repeat(31));
        let not_hex = format!("\"{}\"", "zz".repeat(32));
        // (case, member, its new JSON text or None to leave it out, what the error says)
        let cases = [
            ("format 2", "format", Some("2"), "has format 2"),
            (
                "no format",
                "format",
                None,
                "is malformed: no `format` member",
            ),
            ("no token", "token", None, "is malformed: no `token` member"),
            (
                "short token",
                "token",
                Some(short_token.as_str()),
                "the `token` member",
            ),
            (
                "token not hex",
                "token",
                Some(not_hex.as_str()),
                "the `token` member",
            ),
            ("pid as text", "pid", Some("\"4242\""), "the `pid` member"),
            (
                "pid over u32",
                "pid",
                Some("4294967296"),
                "the `pid` member",
            ),
            ("no address", "address", None, "no `address` member"),
            (
                "protocol negative",
                "protocol",
                Some("-1"),
                "the `protocol` member",
            ),
        ];
        for (case, name, value, message) in cases {
            let error = Discovery::parse(&adr_text_with(name, value)).expect_err(case);
            assert!(
                error.to_string().contains(message),
                "{case}: `{error}` should contain `{message}`"
            );
        }
        for (case, text) in [("not JSON", "{"), ("array", "[]")] {
            assert!(
                matches!(Discovery::parse(text), Err(DiscoveryError::Parse(_))),
                "{case}"
            );
        }
    }

    #[test]
    fn reads_the_file_in_the_dev_folder() {
        let folder =
            std::env::temp_dir().join(format!("achart-dev-channel-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        assert!(
            matches!(Discovery::read(&folder), Err(DiscoveryError::NoFile)),
            "no channel.json yet"
        );
        std::fs::write(folder.join(DISCOVERY_FILE), example().to_text()).unwrap();
        let read = Discovery::read(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(read.unwrap(), example(), "the file's contents");
    }

    #[test]
    fn a_channel_json_that_cant_be_read_is_an_io_error() {
        let folder = std::env::temp_dir().join(format!(
            "achart-dev-channel-{}-unreadable",
            std::process::id()
        ));
        std::fs::create_dir_all(folder.join(DISCOVERY_FILE)).unwrap();
        let read = Discovery::read(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(
            matches!(read, Err(DiscoveryError::Io(_))),
            "a folder named channel.json: {read:?}"
        );
    }

    #[test]
    fn errors_say_what_failed_and_keep_their_cause() {
        use std::error::Error as _;

        let cases = [
            (
                DiscoveryError::NoFile,
                "no channel.json: the app isn't running with dev mode on",
                false,
            ),
            (
                DiscoveryError::Io(io::Error::from(io::ErrorKind::PermissionDenied)),
                "can't read channel.json: ",
                true,
            ),
            (
                DiscoveryError::UnsupportedFormat(2),
                "channel.json has format 2, and this client reads format 1",
                false,
            ),
            (
                DiscoveryError::Parse(ParseError::NotObject),
                "channel.json is malformed: not a JSON object",
                true,
            ),
        ];
        for (error, message, has_source) in cases {
            assert!(
                error.to_string().starts_with(message),
                "`{error}` should start with `{message}`"
            );
            assert_eq!(error.source().is_some(), has_source, "source of {error}");
        }
    }
}
