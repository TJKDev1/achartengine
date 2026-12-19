//! Opening the developer control channel and answering its requests on the event loop
//! (ADR 0074).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use achart_core::Timestamp;
use achart_dev_channel::{ErrorAnswer, ErrorKind, Json, Request};

use super::Host;
use crate::Windows;
use crate::dev_channel::{self, DevChannel, DevChannelError, HELLO_WITHIN, Inbox, Options};
use crate::net::Wake;
use crate::windows::WindowKey;

mod answers;
mod json;
mod usage;

use json::{Args, error};
use usage::UsageHistory;

/// What the host keeps while the channel is open. Dropped when the channel closes, when
/// `serve_dev_channel` frees the log history too.
#[derive(Debug)]
pub(super) struct DevState {
    inbox: Arc<Inbox>,
    /// The dev folder, which `app.info` gives.
    folder: PathBuf,
    /// The app's name and version.
    app: String,
    /// New random hex for each opening, which `logs.read` and `usage.read` answer with, so a
    /// client can tell its cursor is from an earlier opening.
    session: String,
    usage: UsageHistory,
    /// The time of the latest step since the channel opened, which each answer that reads the
    /// graph names as `step`.
    last_step: Option<Timestamp>,
}

/// What the app shows, which `app.info` gives beside what the host holds: the windows the app
/// lists, each with its title, and the charts of those built on [`Windows`].
#[derive(Debug, Default)]
pub(crate) struct AppView<'a> {
    pub(crate) windows: Vec<(WindowKey, String)>,
    pub(crate) layout: Option<&'a Windows>,
}

/// The operations of ADR 0074's table that a later issue adds, each with that issue. A request
/// for one gets `unsupported` naming it, so a client knows the protocol has it and this host
/// doesn't yet.
const LATER: [(&str, &str); 8] = [
    ("plugins.load", "#519 and #521"),
    ("plugins.reload", "#519 and #521"),
    ("plugins.unload", "#518"),
    ("commands.run", "#520"),
    ("record.start", "#262"),
    ("record.stop", "#262"),
    ("record.list", "#262"),
    ("render.chart", "#264"),
];

/// The error for an operation this host doesn't answer: `unsupported` for one a later issue
/// adds, naming the issue, and `unknown-op` for any other.
fn unavailable(op: &str) -> ErrorAnswer {
    match LATER.iter().find(|(later, _)| *later == op) {
        Some((_, issue)) => error(
            ErrorKind::Unsupported,
            &format!("{op} comes with {issue}; this host doesn't offer it yet"),
        ),
        None => error(
            ErrorKind::UnknownOp,
            &format!("no operation is named {op:?}"),
        ),
    }
}

impl Host {
    /// Opens the developer control channel in `folder`, for an app named `app`, such as
    /// `AChart 0.3.0`, and returns it; dropping the [`DevChannel`] closes it.
    ///
    /// The app passes a folder of its own, such as `dev` in its data folder; the host reads no
    /// environment variable or platform folder. The folder is made with only the user's access
    /// if it's missing, but its parent must exist. On macOS and Linux the socket goes in it as
    /// `channel.sock`, or, when that path is longer than a Unix socket takes, in
    /// `socket_folder` under a random name: the app passes `$XDG_RUNTIME_DIR` on Linux and the
    /// per-user temporary folder on macOS. Windows uses a named pipe and ignores
    /// `socket_folder`.
    ///
    /// While the channel is open, the event loop answers its requests between steps, the host
    /// keeps a history of the log and of each node's usage for them, and every window's title
    /// ends in ` · Dev`. The folder holds `channel.lock`, `channel.json`, the socket and an
    /// `out` folder emptied each time the channel opens.
    ///
    /// # Errors
    ///
    /// A [`DevChannelError`]: this host or another instance has the channel open, the socket's
    /// path doesn't fit, a folder fails the checks, or a file, the token or the socket can't be
    /// made.
    pub fn open_dev_channel(
        &mut self,
        folder: &Path,
        socket_folder: Option<&Path>,
        app: &str,
    ) -> Result<DevChannel, DevChannelError> {
        self.open_dev_channel_with(&Options {
            folder,
            socket_folder,
            app,
            hello_within: HELLO_WITHIN,
        })
    }

    /// Whether the developer channel is open, so another process may be steering the app. A
    /// shell can show its own mark while it is.
    #[must_use]
    pub fn dev_channel_open(&self) -> bool {
        self.dev.as_ref().is_some_and(|dev| !dev.inbox.is_closed())
    }

    /// [`open_dev_channel`](Self::open_dev_channel) with every option given, as tests do.
    pub(crate) fn open_dev_channel_with(
        &mut self,
        options: &Options<'_>,
    ) -> Result<DevChannel, DevChannelError> {
        if self.dev_channel_open() {
            return Err(DevChannelError::AlreadyOpen);
        }
        let (channel, inbox) = dev_channel::open(options, self.dev_wake.clone())?;
        self.logs.keep_history();
        self.dev = Some(DevState {
            inbox,
            folder: options.folder.to_owned(),
            app: options.app.to_owned(),
            session: dev_channel::random_hex(8)?,
            usage: UsageHistory::default(),
            last_step: None,
        });
        // The loop adds the `Dev` mark to the windows' titles when it serves.
        self.dev_wake.ring();
        Ok(channel)
    }

    /// What the channel's connections ring when they have requests. The event loop sets it to
    /// wake itself.
    pub(crate) fn dev_wake(&self) -> &Wake {
        &self.dev_wake
    }

    /// Answers every request the channel's connections handed the loop since the last call, in
    /// the order they came, with `app` for `app.info`, and forgets the channel once it has
    /// closed. The event loop calls it whenever [`dev_wake`](Self::dev_wake) rings.
    pub(crate) fn serve_dev_channel(&mut self, app: &AppView<'_>) {
        self.dev_wake.clear();
        let Some(dev) = &self.dev else {
            return;
        };
        // `take` gives `None` once the channel has closed.
        let Some(requests) = dev.inbox.take() else {
            self.dev = None;
            self.logs.drop_history();
            return;
        };
        for pending in requests {
            let result = self.answer_dev_request(&pending.request, app);
            pending.answer(result);
        }
    }

    /// Adds each metered node's latest usage to the channel's history, after a step at `now`.
    pub(super) fn record_dev_usage(&mut self, now: Timestamp) {
        if let Some(dev) = &mut self.dev {
            dev.last_step = Some(now);
            // Collected first, since `dev` borrows `self` mutably.
            let meters: Vec<_> = self
                .links
                .iter()
                .map(|(&node, linked)| (node, linked.link.meter()))
                .collect();
            dev.usage
                .record(meters.iter().map(|(node, meter)| (*node, meter)));
        }
    }

    /// The answer to one request.
    fn answer_dev_request(
        &self,
        request: &Request,
        app: &AppView<'_>,
    ) -> Result<Json, ErrorAnswer> {
        let Some(dev) = &self.dev else {
            return Err(error(ErrorKind::Failed, "the channel closed"));
        };
        let args = Args::of(request.args.as_ref())?;
        match request.op.as_str() {
            "app.info" => Ok(answers::app_info(dev, app)),
            "commands.list" => Ok(self.commands_list()),
            "graph.hash" => self.graph_hash(dev, &args),
            "graph.nodes" => Ok(self.graph_nodes(dev)),
            "logs.read" => self.logs_read(dev, &args),
            "plugins.list" => Ok(self.plugins_list()),
            "usage.read" => answers::usage_read(dev, &args),
            op => Err(unavailable(op)),
        }
    }
}

#[cfg(test)]
mod tests;
