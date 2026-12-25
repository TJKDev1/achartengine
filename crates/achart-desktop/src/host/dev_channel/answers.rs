//! The answers of the channel's operations, read from the host between two steps (ADR 0074).
//!
//! Each answer lists nodes, plugins and commands sorted by id, writes its keys in a fixed
//! order, and, if it reads the graph, names the step it read as `step`, so an agent that asks
//! twice about the same state gets the same bytes.
//!
//! The answers that read the graph, the plugins or the log are `Host` methods; `app.info` and
//! `usage.read` read only what the channel keeps, so they are plain functions.

use achart_abi::manifest::{Manifest, Orders, Permission, Role};
use achart_abi::settings_schema::{FieldKind, SettingsSchema};
use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{Edge, NodeId, Owner};
use achart_dev_channel::{ErrorAnswer, ErrorKind, Json};
use achart_host::{
    LogAuthor, LogLevel, LogSource, MAX_LOG_LINES, NumberedLine, Trial, Usage, outputs_hash,
};

use super::json::{Args, error, float, node, number, object, optional, text, text_list};
use super::usage::USAGE_STEPS;
use super::{AppView, DevState};
use crate::SavedWindow;
use crate::host::{Host, Loaded};
use crate::windows::WindowKey;

/// The most log lines one `logs.read` answer holds: all the log keeps.
const MAX_LOG_PAGE: u64 = MAX_LOG_LINES as u64;

/// How many log lines `logs.read` gives when the client doesn't say.
const DEFAULT_LOG_PAGE: u64 = 200;

impl Host {
    /// `graph.nodes`: each node's id, kind, plugin, settings, owner and the wires into it. A
    /// sensitive plugin's nodes show no settings. Free text shows as its length unless the
    /// channel linked the plugin and the node was added since, as a user may have pasted a token.
    pub(super) fn graph_nodes(&self, dev: &DevState) -> Json {
        let mut ids: Vec<NodeId> = self.graph.descriptions().map(|(id, _)| id).collect();
        ids.sort_unstable();
        let nodes = ids
            .into_iter()
            .filter_map(|id| self.node_json(dev, id))
            .collect();
        object([("step", step_json(dev)), ("nodes", Json::Array(nodes))])
    }

    /// `graph.hash`: the DESIGN §7 output hash of each of the given nodes, or of every node,
    /// at the latest step.
    pub(super) fn graph_hash(&self, dev: &DevState, args: &Args<'_>) -> Result<Json, ErrorAnswer> {
        let ids = match args.node_ids("nodes")? {
            Some(ids) => ids,
            None => self.graph.descriptions().map(|(id, _)| id).collect(),
        };
        Ok(object([
            ("step", step_json(dev)),
            ("nodes", self.node_hashes(ids)?),
        ]))
    }

    pub(super) fn node_hashes(&self, ids: Vec<NodeId>) -> Result<Json, ErrorAnswer> {
        let mut hashes = Vec::new();
        for id in ids {
            let ports = self
                .graph
                .outputs(id)
                .ok_or_else(|| not_found(&format!("no node {}", id.index())))?;
            let outputs: Vec<_> = (0..ports.len())
                .map(|port| self.graph.output(id.output(port)))
                .collect();
            hashes.push((id, outputs_hash(&outputs)));
        }
        hashes.sort_unstable();
        hashes.dedup();
        let nodes = hashes
            .into_iter()
            .map(|(id, hash)| object([("id", node(id)), ("hash", text(&format!("{hash:016x}")))]))
            .collect();
        Ok(Json::Array(nodes))
    }

    /// `plugins.list`: each loaded plugin's id, version, roles, whether the channel linked it,
    /// its state, and what it asked for and was granted.
    pub(super) fn plugins_list(&self, dev: &DevState) -> Json {
        let mut plugins: Vec<(&str, Json)> = self
            .plugins
            .values()
            .map(|loaded| (loaded.manifest.id.as_str(), self.loaded_json(dev, loaded)))
            .collect();
        // A linked plugin that isn't loaded yet, or failed to, and one whose prompt waits, has
        // no module to read: it shows its id, path and state alone.
        let linked = dev
            .linked
            .ids()
            .filter_map(|id| Some((id, dev.linked.path(id)?)))
            .chain(dev.linked.waiting());
        for (id, path) in linked {
            if !self.is_apps(id) && !plugins.iter().any(|&(listed, _)| listed == id) {
                plugins.push((
                    id,
                    object([
                        ("id", text(id)),
                        ("linked", Json::Bool(true)),
                        ("path", text(&path.display().to_string())),
                        ("state", self.plugin_state(dev, id)),
                    ]),
                ));
            }
        }
        plugins.sort_by_key(|&(id, _)| id);
        object([(
            "plugins",
            Json::Array(plugins.into_iter().map(|(_, entry)| entry).collect()),
        )])
    }

    /// The entry of a loaded plugin in `plugins.list`. The path and the last error are a tool's, so
    /// a plugin of the app's with the same id has none.
    fn loaded_json(&self, dev: &DevState, loaded: &Loaded) -> Json {
        let manifest = &loaded.manifest;
        let id = manifest.id.as_str();
        let is_linked = self.is_linked(dev, id);
        let linked = is_linked.then_some(&dev.linked);
        let path = linked.and_then(|linked| linked.path(id));
        let last_error = linked.and_then(|linked| linked.failure(id));
        let unbuilt = linked.map(|_| {
            let kept = self.unbuilt_nodes().iter();
            kept.filter(|kept| kept.node.description.kind == id).count()
        });
        let roles = manifest.roles.iter().map(|&role| role_name(role));
        object([
            ("id", text(id)),
            ("version", text(&manifest.version)),
            ("roles", text_list(roles)),
            ("linked", Json::Bool(is_linked)),
            (
                "path",
                optional(path.map(|path| text(&path.display().to_string()))),
            ),
            ("state", self.plugin_state(dev, id)),
            ("last_error", optional(last_error.map(text))),
            (
                "unbuilt_nodes",
                optional(unbuilt.map(|count| number(count as u64))),
            ),
            ("sensitive", Json::Bool(is_sensitive(manifest))),
            ("asked", permissions_json(&manifest.permissions)),
            ("granted", permissions_json(&loaded.approved)),
        ])
    }

    /// A plugin's state: `compiling`, `waiting-for-user`, `loaded`, `unloaded`, or `failed` with
    /// why. A loaded plugin whose reload failed stays `loaded`, since its old module runs.
    fn plugin_state(&self, dev: &DevState, plugin: &str) -> Json {
        if self.is_compiling(plugin) {
            text("compiling")
        } else if dev.linked.is_waiting(plugin) {
            text("waiting-for-user")
        } else if self.plugins.contains_key(plugin) {
            text("loaded")
        } else if let Some(reason) = dev.linked.failure(plugin) {
            object([("failed", text(reason))])
        } else {
            text("unloaded")
        }
    }

    /// `commands.list`: the commands of the plugins that aren't sensitive, leaving out each
    /// command that declares itself sensitive. The app's and the shell's commands never show.
    pub(super) fn commands_list(&self) -> Json {
        let mut commands = Vec::new();
        for offered in self.bus.commands() {
            let sensitive_plugin = self
                .plugins
                .get(&offered.plugin)
                .is_none_or(|loaded| is_sensitive(&loaded.manifest) || is_shell(&loaded.manifest));
            if sensitive_plugin {
                continue;
            }
            for command in offered.commands.commands {
                if command.flags.sensitive {
                    continue;
                }
                commands.push(object([
                    ("plugin", text(&offered.plugin)),
                    ("id", text(&command.id)),
                    ("title", text(&command.title)),
                    ("toggle", Json::Bool(command.flags.toggle)),
                    ("parameters", Json::Bool(command.parameters.is_some())),
                ]));
            }
        }
        object([("commands", Json::Array(commands))])
    }

    /// `logs.read`: the log lines numbered above `after`, of one plugin or node if asked, at
    /// most `limit`. For a sensitive plugin the channel didn't link, refuse a request by name
    /// and omit its lines otherwise, since a broker may log account ids and orders.
    pub(super) fn logs_read(&self, dev: &DevState, args: &Args<'_>) -> Result<Json, ErrorAnswer> {
        let plugin = args.text("plugin")?;
        let only_node = args.node_id("node")?;
        let after = args.count("after", 0, u64::MAX)?;
        let limit = args.count("limit", DEFAULT_LOG_PAGE, MAX_LOG_PAGE)?;
        if let Some(plugin) = plugin
            && !self.is_linked(dev, plugin)
        {
            self.refuse_sensitive_logs(plugin)?;
        }
        // A cursor from another session, or past the newest line, isn't one of this history's
        // numbers: the page starts from the oldest kept line and says so.
        let mut reset = from_another_session(dev, args)?;
        let mut after = if reset { 0 } else { after };
        let mut page = self.logs.history_after(after);
        if page.as_ref().is_some_and(|page| after > page.newest) {
            reset = true;
            after = 0;
            page = self.logs.history_after(0);
        }
        let page = page.unwrap_or_default();
        let mut next = after;
        let mut lines = Vec::new();
        for numbered in &page.lines {
            if lines.len() as u64 == limit {
                break;
            }
            // The cursor moves past the lines left out too, so the next read doesn't look at
            // them again.
            next = numbered.number;
            let Some(source) = &numbered.line.source else {
                continue;
            };
            let readable = self.is_linked(dev, &source.plugin)
                || self
                    .plugins
                    .get(&source.plugin)
                    .is_some_and(|loaded| !is_sensitive(&loaded.manifest));
            let wanted = plugin.is_none_or(|plugin| plugin == source.plugin)
                && only_node.is_none_or(|only| source.node == Some(only));
            if readable && wanted {
                lines.push(log_line_json(numbered, source));
            }
        }
        Ok(object([
            ("step", step_json(dev)),
            ("session", text(&dev.session)),
            ("reset", Json::Bool(reset)),
            ("lines", Json::Array(lines)),
            ("next", number(next)),
            ("dropped", number(page.dropped)),
        ]))
    }

    /// Fails with `refused` if `plugin` is sensitive, since a broker may log account ids and
    /// orders, and with `not-found` if no such plugin is loaded.
    fn refuse_sensitive_logs(&self, plugin: &str) -> Result<(), ErrorAnswer> {
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| not_found(&format!("no plugin {plugin} is loaded")))?;
        if is_sensitive(&loaded.manifest) {
            return Err(error(
                ErrorKind::Refused,
                &format!("{plugin} asks for orders or secrets, so its logs stay in the app"),
            ));
        }
        Ok(())
    }

    /// A node as `graph.nodes` lists it, or `None` if the graph doesn't have it.
    fn node_json(&self, dev: &DevState, id: NodeId) -> Option<Json> {
        let description = self.graph.description(id)?;
        let loaded = self.plugin_of_kind(&description.kind);
        let plugin = loaded.map(|loaded| loaded.manifest.id.as_str());
        let text_settings = if plugin.is_some_and(|plugin| self.is_tools_node(dev, plugin, id)) {
            TextSettings::Shown
        } else {
            TextSettings::AsLength
        };
        let settings = node_settings(
            &description.settings,
            loaded.map(|loaded| (&loaded.manifest, loaded.schema.as_ref())),
            text_settings,
        );
        let plugin = plugin.map(text);
        Some(object([
            ("id", node(id)),
            ("kind", text(&description.kind)),
            ("plugin", optional(plugin)),
            ("settings", settings),
            ("owner", optional(self.graph.owner(id).map(owner_json))),
            ("inputs", self.wires_into(id)),
        ]))
    }

    /// The loaded plugin a node's kind names: the plugin's id, or its id and a module number
    /// after a reload (`id#2`).
    pub(super) fn plugin_of_kind(&self, kind: &str) -> Option<&Loaded> {
        self.plugins
            .get(kind)
            .or_else(|| self.plugins.get(kind.split('#').next()?))
    }

    /// The wires into `node`, by input port.
    fn wires_into(&self, id: NodeId) -> Json {
        let mut into: Vec<_> = self
            .graph
            .connections(id)
            .into_iter()
            .filter(|connection| connection.to.node == id)
            .collect();
        // `connections` lists a wire from the node to itself twice: once in, once out.
        into.sort_unstable_by_key(|connection| connection.to.port);
        into.dedup();
        let wires = into
            .into_iter()
            .map(|connection| {
                object([
                    ("port", number(connection.to.port as u64)),
                    ("from", node(connection.from.node)),
                    ("from_port", number(connection.from.port as u64)),
                    ("edge", text(edge_name(connection.edge))),
                ])
            })
            .collect();
        Json::Array(wires)
    }
}

/// `app.info`: the app and engine versions, the dev folder, the windows and their charts,
/// and the latest step's time.
pub(super) fn app_info(dev: &DevState, app: &AppView<'_>) -> Json {
    let saved = app.layout.map(crate::Windows::saved).unwrap_or_default();
    object([
        ("step", step_json(dev)),
        ("app", text(&dev.app)),
        ("engine", text(crate::dev_channel::ENGINE_VERSION)),
        ("folder", text(&dev.folder.display().to_string())),
        ("windows", windows_json(&app.windows, &saved)),
    ])
}

/// The windows the app lists, each with its key and title, and the charts and panels of the
/// one among `saved` with its key.
fn windows_json(listed: &[(WindowKey, String)], saved: &[SavedWindow]) -> Json {
    let windows = listed
        .iter()
        .map(|(key, title)| {
            let window = saved.iter().find(|window| window.key == key.0);
            let charts = window
                .and_then(|window| window.layout.as_ref())
                .map(|layout| {
                    layout
                        .charts()
                        .into_iter()
                        .map(|(chart, _)| number(chart.0))
                        .collect()
                })
                .unwrap_or_default();
            let panels = window
                .map(|window| window.panels.iter().map(|&panel| node(panel)).collect())
                .unwrap_or_default();
            object([
                ("key", number(key.0)),
                ("title", text(title)),
                ("charts", Json::Array(charts)),
                ("panels", Json::Array(panels)),
            ])
        })
        .collect();
    Json::Array(windows)
}

/// `usage.read`: one node's fuel and ticks per update numbered above `after`, at most
/// `limit`, or each node's newest entry when no node is asked for. The ticks are wall-clock
/// time and differ from run to run; the fuel doesn't.
pub(super) fn usage_read(dev: &DevState, args: &Args<'_>) -> Result<Json, ErrorAnswer> {
    let step = step_json(dev);
    let Some(only) = args.node_id("node")? else {
        let nodes = dev
            .usage
            .newest()
            .map(|(id, newest)| {
                object([
                    ("node", node(id)),
                    ("newest", optional(newest.map(usage_json))),
                ])
            })
            .collect();
        return Ok(object([("step", step), ("nodes", Json::Array(nodes))]));
    };
    let after = args.count("after", 0, u64::MAX)?;
    let other_session = from_another_session(dev, args)?;
    let after = if other_session { 0 } else { after };
    let limit = args.count("limit", USAGE_STEPS as u64, USAGE_STEPS as u64)?;
    let page = dev
        .usage
        .after(only, after, usize::try_from(limit).unwrap_or(USAGE_STEPS))
        .ok_or_else(|| not_found(&format!("no metered node {}", only.index())))?;
    let next = page
        .entries
        .last()
        .map_or(page.from, |&&(number, _)| number);
    Ok(object([
        ("step", step),
        ("session", text(&dev.session)),
        ("reset", Json::Bool(other_session || page.reset)),
        ("node", node(only)),
        (
            "usage",
            Json::Array(
                page.entries
                    .iter()
                    .map(|&entry| usage_json(entry))
                    .collect(),
            ),
        ),
        ("next", number(next)),
        ("dropped", number(page.dropped)),
    ]))
}

/// Whether a plugin is sensitive (ADR 0075): its manifest asks for orders, paper or live, or
/// secrets, whatever the user granted.
pub(super) fn is_sensitive(manifest: &Manifest) -> bool {
    manifest
        .permissions
        .iter()
        .any(|permission| matches!(permission, Permission::Orders(_) | Permission::Secrets(_)))
}

/// Whether the plugin is a shell, whose commands are the user's own (ADR 0064).
pub(super) fn is_shell(manifest: &Manifest) -> bool {
    manifest.roles.contains(&Role::Shell)
}

/// A node's settings as `graph.nodes` shows them: none for a sensitive plugin's node, and the
/// rest [`redacted`].
fn node_settings(
    bytes: &[u8],
    plugin: Option<(&Manifest, Option<&SettingsSchema>)>,
    text_settings: TextSettings,
) -> Json {
    match plugin {
        Some((manifest, _)) if is_sensitive(manifest) => Json::Null,
        Some((_, schema)) => redacted(bytes, schema, text_settings),
        None => redacted(bytes, None, text_settings),
    }
}

/// How `graph.nodes` shows a text setting: as it is for a plugin the channel linked, whose
/// code and settings came from the developer, and as its length otherwise, since a user may
/// have pasted a token into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextSettings {
    Shown,
    AsLength,
}

/// A node's settings with each text setting replaced by its length. Choices, colours, line
/// styles and columns show as they are; a text field the schema doesn't describe counts as
/// text.
fn redacted(bytes: &[u8], schema: Option<&SettingsSchema>, text_settings: TextSettings) -> Json {
    let Ok(settings) = Settings::decode(bytes) else {
        return object([("undecodable", Json::Bool(true))]);
    };
    let members = settings
        .iter()
        .map(|(name, setting)| {
            let value = match setting {
                Setting::Bool(value) => Json::Bool(*value),
                Setting::Int(value) => number(*value),
                Setting::F64(value) => float(*value),
                Setting::Str(value)
                    if text_settings == TextSettings::Shown
                        || shows_as_is(field_kind(schema, name)) =>
                {
                    text(value)
                }
                Setting::Str(value) => object([("length", number(value.len() as u64))]),
            };
            (name.to_owned(), value)
        })
        .collect();
    Json::Object(members)
}

/// A recording needs the original settings for replay. Refuse it if the file would reveal
/// text that an unlinked plugin's graph entry hides.
pub(super) fn settings_visible(bytes: &[u8], schema: Option<&SettingsSchema>) -> bool {
    bytes.is_empty()
        || Settings::decode(bytes).is_ok_and(|settings| {
            settings.iter().all(|(name, value)| {
                !matches!(value, Setting::Str(_)) || shows_as_is(field_kind(schema, name))
            })
        })
}

fn field_kind<'a>(schema: Option<&'a SettingsSchema>, name: &str) -> Option<&'a FieldKind> {
    Some(&schema?.field(name)?.kind)
}

/// Whether a text setting of `kind` holds one of a fixed set of values, so it can't hold a
/// token. A setting the schema doesn't describe could hold anything.
fn shows_as_is(kind: Option<&FieldKind>) -> bool {
    match kind {
        Some(
            FieldKind::Choice { .. }
            | FieldKind::Colour { .. }
            | FieldKind::LineStyle { .. }
            | FieldKind::Column { .. },
        ) => true,
        Some(
            FieldKind::Int { .. }
            | FieldKind::F64 { .. }
            | FieldKind::Bool { .. }
            | FieldKind::Text { .. },
        )
        | None => false,
    }
}

fn owner_json(owner: Owner) -> Json {
    match owner {
        Owner::Chart(chart) => object([("chart", number(chart.0))]),
        Owner::Window(window) => object([("window", number(window.0))]),
        Owner::Node(id) => object([("node", node(id))]),
    }
}

/// A log line as `logs.read` gives it.
fn log_line_json(numbered: &NumberedLine, source: &LogSource) -> Json {
    let line = &numbered.line;
    object([
        ("n", number(numbered.number)),
        ("level", text(level_name(line.level))),
        ("message", text(&line.message)),
        ("step", optional(line.step.map(|step| number(step.0)))),
        (
            "written_at",
            optional(line.written_at.map(|at| number(at.0))),
        ),
        ("author", text(author_name(line.author))),
        (
            "trial",
            optional(line.trial.map(|trial| text(trial_name(trial)))),
        ),
        ("plugin", text(&source.plugin)),
        ("node", optional(source.node.map(node))),
        ("feed", optional(source.feed.map(number))),
    ])
}

fn author_name(author: LogAuthor) -> &'static str {
    match author {
        LogAuthor::Plugin => "plugin",
        LogAuthor::Host => "host",
    }
}

fn trial_name(trial: Trial) -> &'static str {
    match trial {
        Trial::Start => "start",
        Trial::NewBuild => "new-build",
        Trial::Check => "check",
    }
}

fn level_name(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Debug => "debug",
        LogLevel::Info => "info",
        LogLevel::Warn => "warn",
        LogLevel::Error => "error",
        LogLevel::Trace => "trace",
    }
}

fn edge_name(edge: Edge) -> &'static str {
    match edge {
        Edge::Forward => "forward",
        Edge::Feedback => "feedback",
        Edge::View => "view",
    }
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Compute => "compute",
        Role::Sink => "sink",
        Role::Tool => "tool",
        Role::Series => "series",
        Role::Panel => "panel",
        Role::Shell => "shell",
    }
}

fn permissions_json(permissions: &[Permission]) -> Json {
    let names = |list: &[String]| text_list(list.iter().map(String::as_str));
    Json::Array(
        permissions
            .iter()
            .map(|permission| match permission {
                Permission::Net(hosts) => object([("net", names(hosts))]),
                Permission::Storage => text("storage"),
                Permission::Secrets(keys) => object([("secrets", names(keys))]),
                Permission::Orders(Orders::Paper) => object([("orders", text("paper"))]),
                Permission::Orders(Orders::Live) => object([("orders", text("live"))]),
                Permission::ReadGraph => text("read-graph"),
                Permission::Notify => text("notify"),
                Permission::Clipboard => text("clipboard"),
                Permission::FilesPick => text("files-pick"),
                Permission::Bus { publish, subscribe } => object([(
                    "bus",
                    object([("publish", names(publish)), ("subscribe", names(subscribe))]),
                )]),
                Permission::UserHosts => text("user-hosts"),
            })
            .collect(),
    )
}

fn usage_json(&(entry_number, usage): &(u64, Usage)) -> Json {
    object([
        ("n", number(entry_number)),
        ("step", number(usage.now.0)),
        ("fuel", optional(usage.fuel.map(number))),
        ("ticks", optional(usage.ticks.map(number))),
    ])
}

/// Whether the request names a `session` other than the channel's, as a cursor kept from
/// before the channel closed and opened again does. Each opening has a new random session, so
/// one from an earlier run of the app never matches either.
fn from_another_session(dev: &DevState, args: &Args<'_>) -> Result<bool, ErrorAnswer> {
    Ok(args
        .text("session")?
        .is_some_and(|session| session != dev.session))
}

/// The latest step's time, as every answer that reads the graph names it, or `null` before the
/// first step since the channel opened.
pub(super) fn step_json(dev: &DevState) -> Json {
    optional(dev.last_step.map(|step| number(step.0)))
}

fn not_found(message: &str) -> ErrorAnswer {
    error(ErrorKind::NotFound, message)
}

#[cfg(test)]
mod tests {
    use achart_abi::{Settings, SettingsCodec};

    use super::*;

    #[test]
    fn only_text_that_could_hold_a_token_is_hidden() {
        let text_kind = FieldKind::Text {
            default: String::new(),
        };
        let choice = FieldKind::Choice {
            default: "close".to_owned(),
            options: Vec::new(),
        };
        assert!(!shows_as_is(Some(&text_kind)), "free text");
        assert!(!shows_as_is(None), "a setting the schema doesn't describe");
        assert!(shows_as_is(Some(&choice)), "a choice");

        let settings = Settings::new()
            .with("url", "https://hooks.example.com/secret")
            .with("period", 14_i64)
            .with("factor", 1.5)
            .with("on", true)
            .encode()
            .unwrap();
        assert_eq!(
            redacted(&settings, None, TextSettings::AsLength),
            object([
                ("factor", float(1.5)),
                ("on", Json::Bool(true)),
                ("period", number(14)),
                ("url", object([("length", number(32))])),
            ]),
            "numbers and booleans as they are, text as its length"
        );
        assert_eq!(
            redacted(b"not msgpack", None, TextSettings::AsLength),
            object([("undecodable", Json::Bool(true))]),
            "settings that don't decode"
        );
    }

    #[test]
    fn a_sensitive_plugins_node_shows_no_settings() {
        let settings = Settings::new().with("period", 14_i64).encode().unwrap();
        let manifest = |permissions| Manifest {
            id: "broker".to_owned(),
            version: "1".to_owned(),
            roles: vec![Role::Compute],
            permissions,
            ..Manifest::BLANK
        };
        let cases = [
            (vec![Permission::Secrets(Vec::new())], true, "secrets"),
            (
                vec![Permission::Orders(Orders::Paper)],
                true,
                "paper orders",
            ),
            (vec![Permission::Storage], false, "storage"),
        ];
        for (permissions, hidden, case) in cases {
            let shown = node_settings(
                &settings,
                Some((&manifest(permissions), None)),
                TextSettings::Shown,
            );
            assert_eq!(shown == Json::Null, hidden, "{case}");
        }
        assert_eq!(
            node_settings(&settings, None, TextSettings::AsLength),
            object([("period", number(14))]),
            "a built-in node's"
        );
    }

    #[test]
    fn levels_and_edges_have_their_wire_names() {
        let levels = [
            LogLevel::Error,
            LogLevel::Warn,
            LogLevel::Info,
            LogLevel::Debug,
            LogLevel::Trace,
        ]
        .map(level_name);
        assert_eq!(
            levels,
            ["error", "warn", "info", "debug", "trace"],
            "levels"
        );
        assert_eq!(
            [Edge::Forward, Edge::Feedback, Edge::View].map(edge_name),
            ["forward", "feedback", "view"],
            "edges"
        );
        assert_eq!(
            [
                Role::Compute,
                Role::Sink,
                Role::Tool,
                Role::Series,
                Role::Panel,
                Role::Shell,
            ]
            .map(role_name),
            ["compute", "sink", "tool", "series", "panel", "shell"],
            "roles"
        );
    }

    #[test]
    fn each_window_gets_the_panels_saved_under_its_own_key() {
        let listed = [
            (WindowKey(1), "One".to_owned()),
            (WindowKey(2), "Two".to_owned()),
            (WindowKey(3), "Unsaved".to_owned()),
        ];
        let saved = [
            SavedWindow::new(2, None, vec![NodeId::from_index(20)]),
            SavedWindow::new(1, None, vec![NodeId::from_index(10)]),
        ];
        let window = |key: u64, title: &str, panels: Vec<Json>| {
            object([
                ("key", number(key)),
                ("title", text(title)),
                ("charts", Json::Array(Vec::new())),
                ("panels", Json::Array(panels)),
            ])
        };
        assert_eq!(
            windows_json(&listed, &saved),
            Json::Array(vec![
                window(1, "One", vec![number(10)]),
                window(2, "Two", vec![number(20)]),
                window(3, "Unsaved", Vec::new()),
            ]),
            "each window's own panels, and none for a window with nothing saved"
        );
    }

    #[test]
    fn a_float_json_can_hold_stays_a_number() {
        assert_eq!(float(2.0), Json::Number("2.0".to_owned()), "finite");
        assert_eq!(float(f64::NAN), Json::Str("NaN".to_owned()), "NaN as text");
    }
}
