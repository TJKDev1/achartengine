//! Opening the developer control channel and answering its requests on the event loop
//! (ADR 0074).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use achart_core::{NodeId, Timestamp};
use achart_dev_channel::{ErrorAnswer, ErrorKind, Json, Request};

use super::Host;
use super::whose::LoadedBy;
use crate::Windows;
use crate::dev_channel::{self, DevChannel, DevChannelError, HELLO_WITHIN, Inbox, Options};
use crate::net::Wake;
use crate::windows::WindowKey;

mod answers;
mod json;
mod plugins;
mod recordings;
mod render;
mod usage;

use answers::{is_sensitive, is_shell};
use plugins::Linked;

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
    recordings: recordings::Recordings,
    /// The connection owns the only strong reference until it finishes or drops the answer.
    rendering: std::sync::Weak<()>,
    /// The plugins the channel linked, and the install waiting for the user.
    linked: Linked,
    /// The time of the latest step since the channel opened, which each answer that reads the
    /// graph names as `step`.
    last_step: Option<Timestamp>,
}

/// What the app shows, which `app.info` gives beside what the host holds: the windows the app
/// lists, each with its title, and the charts of those built on [`Windows`].
#[derive(Default)]
pub(crate) struct AppView<'a> {
    pub(crate) windows: Vec<(WindowKey, String)>,
    pub(crate) layout: Option<&'a Windows>,
    pub(crate) gpu: Option<&'a achart_frontend_wgpu::Gpu>,
    pub(crate) display: Option<&'a DisplayFor<'a>>,
}

type DisplayFor<'a> = dyn Fn(WindowKey) -> Option<(f64, &'a achart_draw::theme::Theme)> + 'a;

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
        // A channel that closed before the loop saw it is forgotten first, which unloads the
        // plugins it linked.
        self.close_dev_channel();
        let (channel, inbox) = dev_channel::open(options, self.dev_wake.clone())?;
        self.logs.keep_history();
        self.open_dev_stores(options.folder);
        self.dev = Some(DevState {
            inbox,
            folder: options.folder.to_owned(),
            app: options.app.to_owned(),
            session: dev_channel::random_hex(8)?,
            usage: UsageHistory::default(),
            recordings: recordings::Recordings::default(),
            rendering: std::sync::Weak::new(),
            linked: Linked::new(options.folder),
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
            self.close_dev_channel();
            return;
        };
        for pending in requests {
            let finish = self.answer_dev_request(&pending.request, &pending.client, app);
            pending.answer(finish);
        }
    }

    /// Whether the plugin `id` is a tool's, which a tool may read, replace and unload. An attempt
    /// that failed, or that the user refused, gives no right to an id of the app's, and neither
    /// does a plugin of the app's that isn't loaded now.
    fn is_linked(&self, dev: &DevState, id: &str) -> bool {
        let is_tools = self.loaded_by(id) == Some(LoadedBy::DeveloperTool);
        !self.is_apps(id) && (is_tools || dev.linked.was_attempted(id))
    }

    /// Whether a tool may read all of `node`, whose plugin is `id`: the host saw it being added
    /// while a tool's plugin ran. Any other one may have the user's texts, such as one that came
    /// with a workspace, also the developer's own, and a copy of another node.
    fn is_tools_node(&self, dev: &DevState, id: &str, node: NodeId) -> bool {
        self.is_linked(dev, id) && self.is_fresh_node(id, node)
    }

    /// Forgets the closed channel: frees its histories and unloads every plugin a tool loaded.
    /// Their nodes stay in the workspace as nodes of a plugin that isn't loaded, and their installs
    /// stay in the dev folder for the next session (ADR 0074).
    fn close_dev_channel(&mut self) {
        let Some(dev) = self.dev.take() else {
            return;
        };
        dev.recordings.discard(self);
        self.logs.drop_history();
        // Turning dev mode off unloads them all, broker plugins included: the app asks the user
        // first while a linked broker holds paper orders (ADR 0074).
        self.unload_tools_plugins();
    }

    /// Unloads every plugin that a tool loaded, and ends its loads that still compile. The nodes
    /// stay, as nodes of a plugin that isn't loaded, with no step in the undo history. One that
    /// something still holds stays: a plugin that needs it, a palette preview, a repair, or the
    /// shell that it is.
    fn unload_tools_plugins(&mut self) {
        let is_tools = |host: &Self, id: &str| host.loaded_by(id) == Some(LoadedBy::DeveloperTool);
        let compiling: Vec<String> = self.loads.ids().cloned().collect();
        for id in compiling {
            if is_tools(self, &id) {
                let _was_compiling = self.cancel_load(&id);
            }
        }
        // One that another needs can go once that one has. Each turn but the last unloads one.
        for _ in 0..=self.plugins.len() {
            let loaded: Vec<String> = self.plugins.keys().cloned().collect();
            let mut gone = false;
            for id in loaded {
                gone |= is_tools(self, &id) && self.unload_keeping(&id).is_ok();
            }
            if !gone {
                return;
            }
        }
    }

    /// Unloads the plugins that a tool left loaded as its channel closed, once nothing holds them
    /// any more. A step asks for it.
    pub(super) fn unload_left_by_tools(&mut self) {
        let left = self
            .plugins
            .values()
            .any(|loaded| loaded.dev_stores.is_some());
        if left && self.dev.is_none() {
            self.unload_tools_plugins();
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
        &mut self,
        request: &Request,
        client: &str,
        app: &AppView<'_>,
    ) -> dev_channel::Finish {
        if request.op == "render.chart" {
            return match Args::of(request.args.as_ref())
                .and_then(|args| self.render_chart(&args, app))
            {
                Ok(finish) => finish,
                Err(reason) => Box::new(move || Err(reason)),
            };
        }
        let result = self.immediate_answer(request, client, app);
        Box::new(move || result)
    }

    fn immediate_answer(
        &mut self,
        request: &Request,
        client: &str,
        app: &AppView<'_>,
    ) -> Result<Json, ErrorAnswer> {
        let args = Args::of(request.args.as_ref())?;
        // These change the host, so they run before the channel's state is borrowed to read.
        match request.op.as_str() {
            "record.start" | "record.stop" | "record.list" => {
                return self.record_request(&request.op, &args);
            }
            "commands.run" => return self.commands_run(&args),
            "plugins.load" => return self.plugins_load(&args, client),
            "plugins.reload" => return self.plugins_reload(&args, client),
            "plugins.unload" => return self.plugins_unload(&args),
            _ => {}
        }
        let Some(dev) = &self.dev else {
            return Err(error(ErrorKind::Failed, "the channel closed"));
        };
        match request.op.as_str() {
            "app.info" => Ok(answers::app_info(dev, app)),
            "commands.list" => Ok(self.commands_list()),
            "graph.hash" => self.graph_hash(dev, &args),
            "graph.nodes" => Ok(self.graph_nodes(dev)),
            "logs.read" => self.logs_read(dev, &args),
            "plugins.list" => Ok(self.plugins_list(dev)),
            "usage.read" => answers::usage_read(dev, &args),
            op => Err(error(
                ErrorKind::UnknownOp,
                &format!("no operation is named {op:?}"),
            )),
        }
    }
}

#[cfg(test)]
mod tests;
