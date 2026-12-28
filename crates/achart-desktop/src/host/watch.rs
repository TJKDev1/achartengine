//! Watching a plugin's `.wasm` file and reloading the plugin when a build writes it (#261).
//!
//! A thread per watched file reads the file's length and modification time every
//! [`WATCH_INTERVAL`]. Once they have changed and then held for one interval, the thread reads
//! the file, sends its bytes to the loop and rings the loads' wake, and
//! [`Host::finish_loads`] begins the reload. Waiting for the file to hold makes a build that
//! writes it in parts cause one reload.
//!
//! Polling needs no new dependency: it is one `metadata` call per watched file every 200 ms.
//! The operating system's file events would save the polling, but each platform has its own,
//! and a watcher crate is a new dependency.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, SystemTime};

use super::Host;
use super::loading::{LoadKind, PluginLoaded};
use crate::install::MAX_PLUGIN_BYTES;
use crate::net::Wake;
use crate::{Approval, DesktopError};

/// How often a watch reads its file's length and modification time. A build that ends is
/// reloaded between one and two intervals later.
pub const WATCH_INTERVAL: Duration = Duration::from_millis(200);

/// The files the host watches, by plugin id, and the channel their new builds come back on.
pub(crate) struct Watches {
    watching: BTreeMap<String, Watch>,
    /// Numbers each watch, so a build that a replaced or stopped watch sent is dropped.
    next_ticket: u64,
    sender: Sender<Built>,
    builds: Receiver<Built>,
}

/// A watched file.
struct Watch {
    ticket: u64,
    /// What the user approved, which each reload runs with.
    approval: Approval,
    /// Dropping it stops the thread at its next check.
    _stop: Sender<()>,
}

/// A new build of a watched plugin's module.
struct Built {
    ticket: u64,
    plugin: String,
    wasm: Vec<u8>,
}

impl Default for Watches {
    fn default() -> Self {
        let (sender, builds) = mpsc::channel();
        Self {
            watching: BTreeMap::new(),
            next_ticket: 0,
            sender,
            builds,
        }
    }
}

impl Watches {
    /// Starts the thread that watches `path` for `plugin`, in place of the plugin's earlier
    /// watch. A watch without its thread would never reload, so if the thread doesn't start,
    /// the plugin is left unwatched.
    fn start(&mut self, plugin: &str, path: PathBuf, approval: Approval, wake: Wake) {
        let poll = self.register(plugin.to_owned(), path, approval, wake);
        let started = thread::Builder::new()
            .name("achart-plugin-watch".into())
            .spawn(move || poll.run());
        if started.is_err() {
            self.watching.remove(plugin);
        }
    }

    /// Registers a watch of `path` for `plugin`, in place of the plugin's earlier one, and
    /// returns what checks the file.
    fn register(&mut self, plugin: String, path: PathBuf, approval: Approval, wake: Wake) -> Poll {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        let (stop, stopped) = mpsc::channel();
        // The file as it is now, read here rather than on the thread, so a build that writes
        // the file before the thread first runs still counts as a change.
        let last_sent = stamp(&path);
        let watch = Watch {
            ticket,
            approval,
            _stop: stop,
        };
        self.watching.insert(plugin.clone(), watch);
        Poll {
            plugin,
            ticket,
            path,
            last_sent,
            previous: last_sent,
            stopped,
            sender: self.sender.clone(),
            wake,
        }
    }
}

impl Host {
    /// Reloads the loaded plugin `plugin` each time a build writes `path`, as
    /// [`begin_reload`](Self::begin_reload) does with the permissions `approval` gives. The
    /// plugin may be a node plugin, a series plugin or both. This replaces the plugin's earlier
    /// watch, if it had one.
    ///
    /// A thread checks the file every [`WATCH_INTERVAL`] and reads it once it has changed and
    /// then stayed the same for one interval, so a build that writes the file in parts causes
    /// one reload. [`finish_loads`](Self::finish_loads) begins the reload, and
    /// [`App::plugin_loaded`](crate::App::plugin_loaded) gets how it ended: a reload that
    /// [`begin_reload`](Self::begin_reload) refuses, such as one that asks for more than
    /// `approval` covers, as its error. A build that arrives while the previous one compiles
    /// takes its place.
    ///
    /// A file that is missing or past [`MAX_PLUGIN_BYTES`] isn't read; the watch goes on. If
    /// the watch's thread can't start, the plugin stays unwatched and this still returns `Ok`;
    /// [`is_watched`](Self::is_watched) says which.
    /// [`unwatch_plugin_file`](Self::unwatch_plugin_file) and
    /// [`unload_plugin`](Self::unload_plugin) stop the watch.
    ///
    /// # Errors
    ///
    /// [`DesktopError::UnknownPlugin`] if no plugin `plugin` is loaded, and
    /// [`DesktopError::DeveloperTools`] if a developer tool loaded it.
    pub fn watch_plugin_file(
        &mut self,
        plugin: &str,
        path: PathBuf,
        approval: Approval,
    ) -> Result<(), DesktopError> {
        if !self.is_reloadable(plugin) {
            return Err(DesktopError::UnknownPlugin(plugin.to_owned()));
        }
        self.refuse_dev_tools_plugin(plugin)?;
        let wake = self.loads.wake().clone();
        self.loads.watches.start(plugin, path, approval, wake);
        Ok(())
    }

    /// Stops watching the file of plugin `plugin`, and returns whether it was watched. A
    /// reload the watch began goes on.
    pub fn unwatch_plugin_file(&mut self, plugin: &str) -> bool {
        self.loads.watches.watching.remove(plugin).is_some()
    }

    /// Whether the file of plugin `plugin` is watched.
    #[must_use]
    pub fn is_watched(&self, plugin: &str) -> bool {
        self.loads.watches.watching.contains_key(plugin)
    }

    /// Begins a reload for each watched file a build wrote since the last call, and returns
    /// those [`begin_reload`](Self::begin_reload) refused.
    pub(super) fn begin_watched_reloads(&mut self) -> Vec<PluginLoaded> {
        let builds: Vec<Built> = self.loads.watches.builds.try_iter().collect();
        let mut refused = Vec::new();
        for Built {
            ticket,
            plugin,
            wasm,
        } in builds
        {
            let Some(watch) = self.loads.watches.watching.get(&plugin) else {
                continue;
            };
            if watch.ticket != ticket {
                continue;
            }
            let approval = watch.approval.clone();
            // The newer build takes the place of one still compiling.
            if self.loads.is_compiling_as(&plugin, LoadKind::Reload) {
                let _cancelled = self.cancel_load(&plugin);
            }
            if let Err(error) = self.begin_reload(&plugin, wasm, &approval) {
                refused.push(PluginLoaded {
                    plugin,
                    result: Err(error),
                });
            }
        }
        refused
    }
}

/// What a watch's thread holds.
struct Poll {
    plugin: String,
    ticket: u64,
    path: PathBuf,
    /// The file as it was when it was last sent, or when the watch started.
    last_sent: Option<Stamp>,
    /// The file as it was at the previous check, or when the watch started.
    previous: Option<Stamp>,
    stopped: Receiver<()>,
    sender: Sender<Built>,
    wake: Wake,
}

impl Poll {
    /// Checks the file every interval until the watch stops.
    fn run(mut self) {
        // `recv_timeout` is the pause between checks. It ends early only when the host drops
        // the watch's `_stop` sender, which ends the loop.
        while let Err(RecvTimeoutError::Timeout) = self.stopped.recv_timeout(WATCH_INTERVAL) {
            self.check();
        }
    }

    /// Checks the file once, and sends it to the loop if a build has finished writing it.
    fn check(&mut self) {
        let now = stamp(&self.path);
        let finished = is_finished_build(now, self.previous, self.last_sent);
        self.previous = now;
        if !finished {
            return;
        }
        let Ok(wasm) = fs::read(&self.path) else {
            // The next check tries again, since `last_sent` still differs from the file.
            return;
        };
        self.last_sent = now;
        let built = Built {
            ticket: self.ticket,
            plugin: self.plugin.clone(),
            wasm,
        };
        // Dropping the host also drops the watch's `_stop` sender, which ends `run`.
        let _host_gone = self.sender.send(built);
        self.wake.ring();
    }
}

/// A file's length and modification time.
type Stamp = (u64, SystemTime);

/// Whether a build has finished writing the file: it changed since the build last sent, and
/// it hasn't changed since the previous check.
fn is_finished_build(
    now: Option<Stamp>,
    previous: Option<Stamp>,
    last_sent: Option<Stamp>,
) -> bool {
    now.is_some() && now == previous && now != last_sent
}

/// The file's length and modification time, or `None` if it can't be read or is too large to
/// be a plugin.
fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok()?;
    let length = metadata.len();
    if length > MAX_PLUGIN_BYTES {
        return None;
    }
    Some((length, metadata.modified().ok()?))
}

#[cfg(test)]
mod tests;
