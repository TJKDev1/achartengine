//! What both ends of the developer control channel share (ADR 0074): the request, answer and
//! error types, reading the discovery file, and a blocking client.
//!
//! A host in developer mode listens on a local socket (a Unix domain socket on macOS and Linux, a
//! named pipe on Windows) and describes it in `channel.json` in its dev folder. A client reads
//! that file with [`Discovery::read`], and [`Client::connect`] opens the socket, checks the host
//! runs as the same user before it sends anything, and says hello with the file's token. Each
//! message is one line of compact JSON ended by `\n`.
//!
//! ```no_run
//! use std::path::Path;
//!
//! use achart_dev_channel::{Client, Discovery};
//!
//! let discovery = Discovery::read(Path::new("/path/to/AChart/dev"))?;
//! let mut client = Client::connect(&discovery, "achart-dev 0.3.0")?;
//! println!("connected to {}", client.host().app);
//! match client.request("app.info", None)? {
//!     Ok(info) => println!("{}", achart_json::write(&info)),
//!     Err(error) => eprintln!("{}: {}", error.kind, error.message),
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The server lives in `achart-desktop`.

mod client;
mod discovery;
mod fields;
mod line;
mod message;

/// The JSON value requests' arguments and answers carry, from `achart-json`, so a client or
/// host builds them without depending on that crate itself.
pub use achart_json::Json;
pub use client::{Client, ClientError};
pub use discovery::{DISCOVERY_FILE, DISCOVERY_FORMAT, Discovery, DiscoveryError};
pub use line::{LineError, MAX_ANSWER_LINE, MAX_REQUEST_LINE, read_line};
pub use message::{Answer, ErrorAnswer, ErrorKind, Hello, HelloAnswer, ParseError, Request};

/// The protocol version this crate speaks, carried by the hello and `channel.json`.
///
/// A new operation, optional argument or answer field keeps the version; removing or renaming an
/// operation, or changing what a field means, raises it (ADR 0074).
pub const PROTOCOL: u32 = 1;
