//! The plugins the channel links, and the operations that load, reload, unload and run them
//! (ADR 0074). A plugin that asks for permissions waits for the user: the event loop hands the
//! app a [`PermissionPrompt`], one at a time, and the app answers with
//! [`Host::answer_dev_prompt`].

use std::collections::BTreeMap;
use std::fs::Metadata;
use std::path::{Path, PathBuf};

use achart_abi::manifest::{Manifest, Permission};
use achart_abi::{Setting, Settings};
use achart_dev_channel::{ErrorAnswer, ErrorKind, Json};
use achart_host::{Invocation, InvokedBy};

use super::json::{Args, error, number, object, text};
use super::{DevState, is_sensitive, is_shell};
use crate::dev_channel::{CATALOGS_FOLDER, STORES_FOLDER};
use crate::host::loading::DevLoad;
use crate::host::{Host, settings_version};
use crate::storage::STORE_FILE;
use crate::{
    Approval, Decision, InstallError, PermissionPrompt, PluginFile, PluginFolder, PluginLoaded,
};

/// The folder in the dev folder that linked plugins are installed in, apart from the app's
/// plugins, so a client never replaces the code of a plugin the user installed.
pub(super) const LINKED_FOLDER: &str = "plugins";

/// What the channel keeps of its linked plugins.
#[derive(Debug)]
pub(super) struct Linked {
    /// The dev folder.
    dev_folder: PathBuf,
    /// Where linked plugins are installed: `plugins` in the dev folder.
    folder: PluginFolder,
    /// Each linked plugin's `.wasm` path, which `plugins.reload` reads again, and why its last
    /// load or reload failed, if it did.
    plugins: BTreeMap<String, LinkedPlugin>,
    /// The install waiting for the user's answer. One at a time: another load or reload gets
    /// `busy` meanwhile.
    waiting: Option<Waiting>,
}

#[derive(Debug)]
struct LinkedPlugin {
    path: PathBuf,
    failed: Option<String>,
}

/// An install a developer tool asked for, whose prompt the app shows.
#[derive(Debug)]
struct Waiting {
    file: PluginFile,
    /// Where the file came from, which the plugin is linked to once the user approves.
    path: PathBuf,
    /// The prompt, until the event loop takes it for the app.
    prompt: Option<PermissionPrompt>,
    /// The prompt's number, which its answer has.
    ticket: u64,
    /// Whether the build may upgrade nodes that the workspace had before.
    upgrade_nodes: bool,
}

/// Refuses what is at `path` if it isn't a `kind`, as `is_kind` tells. Nothing may be there, and a
/// link is neither a folder nor a file.
fn check_kind(
    path: &Path,
    kind: &str,
    is_kind: impl Fn(&Metadata) -> bool,
) -> Result<(), ErrorAnswer> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if is_kind(&metadata) => Ok(()),
        Ok(_) => Err(refused(&format!(
            "{} must be a {kind} and not a link",
            path.display()
        ))),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(why) => Err(failed(&why.to_string())),
    }
}

impl Linked {
    pub(super) fn new(dev_folder: &Path) -> Self {
        Self {
            dev_folder: dev_folder.to_owned(),
            folder: PluginFolder::new(dev_folder.join(LINKED_FOLDER)),
            plugins: BTreeMap::new(),
            waiting: None,
        }
    }

    /// Checks the folders of the installs and of the stores, `plugin`'s in each and the files of
    /// its stores, before anything is read or written there. A link at any level could point at the
    /// app's own.
    fn check_folders(&self, plugin: &str) -> Result<(), ErrorAnswer> {
        let roots = [LINKED_FOLDER, STORES_FOLDER, CATALOGS_FOLDER];
        let roots = roots.map(|name| self.dev_folder.join(name));
        for root in roots {
            let folder = root.join(plugin);
            let file = folder.join(STORE_FILE);
            check_kind(&root, "folder", Metadata::is_dir)?;
            check_kind(&folder, "folder", Metadata::is_dir)?;
            check_kind(&file, "file", Metadata::is_file)?;
        }
        Ok(())
    }

    /// Whether a tool tried to load `plugin`, whatever came of it. This gives no right: ask
    /// [`Host::is_linked`].
    pub(super) fn was_attempted(&self, plugin: &str) -> bool {
        self.plugins.contains_key(plugin)
    }

    /// The path `plugin` was linked from, if the channel linked it.
    pub(super) fn path(&self, plugin: &str) -> Option<&Path> {
        Some(self.plugins.get(plugin)?.path.as_path())
    }

    /// Each linked plugin's id, in order.
    pub(super) fn ids(&self) -> impl Iterator<Item = &str> {
        self.plugins.keys().map(String::as_str)
    }

    /// The plugin whose prompt waits, and the path it would be linked to, if one waits.
    pub(super) fn waiting(&self) -> Option<(&str, &Path)> {
        let waiting = self.waiting.as_ref()?;
        Some((waiting.file.manifest().id.as_str(), waiting.path.as_path()))
    }

    /// Whether `plugin`'s install waits for the user's answer.
    pub(super) fn is_waiting(&self, plugin: &str) -> bool {
        self.waiting_plugin() == Some(plugin)
    }

    /// Why `plugin`'s last load or reload failed, if it did.
    pub(super) fn failure(&self, plugin: &str) -> Option<&str> {
        self.plugins.get(plugin)?.failed.as_deref()
    }

    fn waiting_plugin(&self) -> Option<&str> {
        Some(self.waiting.as_ref()?.file.manifest().id.as_str())
    }

    /// Links `plugin` to `path`, with how its load started.
    fn remember(&mut self, plugin: &str, path: &Path, started: Result<(), String>) {
        self.plugins.insert(
            plugin.to_owned(),
            LinkedPlugin {
                path: path.to_owned(),
                failed: started.err(),
            },
        );
    }
}

impl Host {
    /// The permission prompt a developer tool's `plugins.load` or `plugins.reload` opened, once.
    /// The event loop of [`run_windows`](crate::run_windows) hands it to
    /// [`MultiWindowApp::developer_tool_prompt`](crate::MultiWindowApp::developer_tool_prompt).
    pub fn take_dev_prompt(&mut self) -> Option<PermissionPrompt> {
        self.dev.as_mut()?.linked.waiting.as_mut()?.prompt.take()
    }

    /// Ends the wait of `prompt`, which [`take_dev_prompt`](Self::take_dev_prompt) gave, with the
    /// user's `decision`. An approved plugin is installed in the dev folder and starts loading or
    /// reloading; a refused one stays as it was, and `plugins.list` says why.
    ///
    /// Each prompt is answered once, and for the file it was made for. An answer to another one
    /// does nothing, such as one from a channel that has closed since.
    pub fn answer_dev_prompt(&mut self, prompt: &PermissionPrompt, decision: &Decision) {
        let plugin = prompt.plugin();
        let Some(dev) = self.dev.as_mut() else {
            return;
        };
        let waiting = dev.linked.waiting.as_ref();
        if waiting.map(|waiting| waiting.ticket) != prompt.ticket() {
            return;
        }
        let Some(waiting) = dev.linked.waiting.take() else {
            return;
        };
        let started = match decision {
            Decision::Approved(approval) => {
                self.start_linked(&waiting.file, approval, waiting.upgrade_nodes)
            }
            Decision::Refused => Err("the user refused the plugin".to_owned()),
        };
        let Some(dev) = self.dev.as_mut() else {
            return;
        };
        match (started, dev.linked.plugins.get_mut(plugin)) {
            // A refused or failed reload leaves the plugin linked to its old path, which its
            // running module came from.
            (Err(why), Some(linked)) => linked.failed = Some(why),
            (started, _) => dev.linked.remember(plugin, &waiting.path, started),
        }
    }

    /// Notes how each load or reload of a linked plugin in `finished` ended, which
    /// `plugins.list` says.
    pub(crate) fn note_dev_loads(&mut self, finished: &[PluginLoaded]) {
        let Some(dev) = self.dev.as_mut() else {
            return;
        };
        for loaded in finished {
            if let Some(linked) = dev.linked.plugins.get_mut(&loaded.plugin) {
                linked.failed = loaded.result.as_ref().err().map(ToString::to_string);
            }
        }
    }

    /// `plugins.load`: links the `.wasm` at the absolute `path`, installing it in the dev folder
    /// and loading it, or opening the permission prompt if it asks for anything.
    pub(super) fn plugins_load(
        &mut self,
        args: &Args<'_>,
        client: &str,
    ) -> Result<Json, ErrorAnswer> {
        let path = Path::new(args.required_text("path")?);
        if !path.is_absolute() {
            return Err(error(ErrorKind::BadRequest, "path must be absolute"));
        }
        let upgrade_nodes = args.flag("upgrade_nodes")?;
        let file = PluginFile::read(path).map_err(|why| failed(&why.to_string()))?;
        let plugin = file.manifest().id.clone();
        self.refuse_while_waiting()?;
        if self.is_apps(&plugin) {
            return Err(error(ErrorKind::Refused, &apps_own(&plugin)));
        }
        self.link(file, path, client, upgrade_nodes)
    }

    /// `plugins.reload`: installs a linked plugin again from its path and reloads it.
    pub(super) fn plugins_reload(
        &mut self,
        args: &Args<'_>,
        client: &str,
    ) -> Result<Json, ErrorAnswer> {
        let plugin = args.required_text("plugin")?;
        let upgrade_nodes = args.flag("upgrade_nodes")?;
        let path = self
            .dev_state()?
            .linked
            .path(plugin)
            .filter(|_| !self.is_apps(plugin))
            .map(Path::to_owned)
            .ok_or_else(|| not_linked(plugin))?;
        self.refuse_while_waiting()?;
        let file = PluginFile::read(&path).map_err(|why| failed(&why.to_string()))?;
        if file.manifest().id != plugin {
            return Err(failed(&format!(
                "{} now holds {}, not {plugin}",
                path.display(),
                file.manifest().id
            )));
        }
        self.link(file, &path, client, upgrade_nodes)
    }

    /// `plugins.unload`: unloads a linked plugin and removes its install. Its nodes stay as nodes
    /// of a plugin that isn't loaded. A plugin that asks for orders stays: its nodes may hold
    /// resting orders, which the user decides about in the window. A linked plugin that isn't
    /// loaded, such as one the user refused, is forgotten and its install removed.
    pub(super) fn plugins_unload(&mut self, args: &Args<'_>) -> Result<Json, ErrorAnswer> {
        let plugin = args.required_text("plugin")?;
        if !self.is_linked(self.dev_state()?, plugin) {
            return Err(not_linked(plugin));
        }
        if self
            .plugins
            .get(plugin)
            .is_some_and(|loaded| asks_for_orders(&loaded.manifest))
        {
            return Err(error(
                ErrorKind::Refused,
                &format!("{plugin} asks for orders; remove it in the window"),
            ));
        }
        let linked = &self.dev_state()?.linked;
        if linked.is_waiting(plugin) {
            return Err(error(
                ErrorKind::Busy,
                &format!("{plugin}'s permission prompt is still open"),
            ));
        }
        linked.check_folders(plugin)?;
        let loaded = self.plugins.contains_key(plugin) || self.is_compiling(plugin);
        let kept_nodes = if loaded {
            self.unload_keeping(plugin)
                .map_err(|why| failed(&why.to_string()))?
                .nodes
                .len()
        } else {
            0
        };
        let linked = &mut self.dev_state_mut()?.linked;
        linked.plugins.remove(plugin);
        match linked.folder.remove_anyway(plugin) {
            // A plugin the user refused was never installed.
            Ok(()) | Err(InstallError::NotInstalled(_)) => {}
            Err(why) => return Err(failed(&why.to_string())),
        }
        Ok(object([
            ("plugin", text(plugin)),
            // The channel removes no node. An earlier host did, and its clients read this.
            ("removed_nodes", number(0)),
            ("kept_nodes", number(kept_nodes as u64)),
        ]))
    }

    /// `commands.run`: runs a command of a plugin that isn't sensitive, marked as started by a
    /// developer tool, so the shell's host calls are Denied while it runs (ADR 0074).
    pub(super) fn commands_run(&mut self, args: &Args<'_>) -> Result<Json, ErrorAnswer> {
        let plugin = args.required_text("plugin")?;
        let command = args.required_text("command")?;
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| not_found(&format!("no plugin {plugin} is loaded")))?;
        if is_sensitive(&loaded.manifest) || is_shell(&loaded.manifest) {
            return Err(refused(&format!(
                "{plugin}'s commands are the user's to run"
            )));
        }
        let declared = loaded
            .commands
            .commands
            .iter()
            .find(|declared| declared.id == command)
            .ok_or_else(|| not_found(&format!("{plugin} has no command {command}")))?;
        if declared.flags.sensitive {
            return Err(refused(&format!(
                "{command} is sensitive; the user runs it"
            )));
        }
        let invocation = Invocation {
            command: command.to_owned(),
            point: None,
            arguments: args.object("arguments")?.map(arguments).transpose()?,
        };
        self.bus
            .invoke(plugin, &invocation, InvokedBy::DeveloperTool)
            .map_err(|why| failed(&why.to_string()))?;
        Ok(object([
            ("plugin", text(plugin)),
            ("command", text(command)),
        ]))
    }

    /// Links `file`, read from `path`: loads or reloads it at once if it needs no prompt, and
    /// otherwise opens the prompt and answers that it waits for the user.
    ///
    /// A build with a newer settings version changes what the workspace had of the plugin before
    /// only with `upgrade_nodes`. The answer says how many nodes stay unbuilt without it, and a
    /// reload is refused.
    fn link(
        &mut self,
        file: PluginFile,
        path: &Path,
        client: &str,
        upgrade_nodes: bool,
    ) -> Result<Json, ErrorAnswer> {
        let plugin = file.manifest().id.clone();
        let version = settings_version(file.settings_schema());
        let loaded = self.plugins.get(&plugin);
        if loaded.is_some_and(|loaded| settings_version(loaded.schema.as_ref()) < version) {
            self.refuse_upgrade_for_tool(&plugin, upgrade_nodes)
                .map_err(|why| refused(&why.to_string()))?;
        }
        let stay = if self.may_upgrade_for_tool(&plugin, upgrade_nodes) {
            0
        } else {
            let kept = self
                .unbuilt_nodes()
                .iter()
                .map(|kept| &kept.node.description);
            kept.filter(|kept| kept.kind == plugin && kept.settings_version < version)
                .count()
        };
        let answer = |state| {
            object([
                ("plugin", text(&plugin)),
                ("state", text(state)),
                ("unbuilt_nodes", number(stay as u64)),
            ])
        };
        let linked = &self.dev_state()?.linked;
        linked.check_folders(&plugin)?;
        let folder = &linked.folder;
        let previous = folder
            .approval(&plugin)
            .map_err(|why| failed(&why.to_string()))?;
        let replaces = folder
            .replaces(&file)
            .map_err(|why| failed(&why.to_string()))?;
        if let Some(approval) = approves_itself(file.manifest(), previous.as_ref()) {
            let started = self.start_linked(&file, &approval, upgrade_nodes);
            let begun = started.clone().map_err(|why| failed(&why));
            self.dev_state_mut()?
                .linked
                .remember(&plugin, path, started);
            return begun.map(|()| answer("compiling"));
        }
        let ticket = self.whose.ticket();
        let prompt =
            PermissionPrompt::for_developer_tool(&file, replaces, previous.as_ref(), client)
                .with_ticket(ticket);
        self.dev_state_mut()?.linked.waiting = Some(Waiting {
            file,
            path: path.to_owned(),
            prompt: Some(prompt),
            ticket,
            upgrade_nodes,
        });
        // The loop hands the prompt to the app when it wakes.
        self.dev_wake.ring();
        Ok(answer("waiting-for-user"))
    }

    /// Starts loading `file` with `approval`, or reloading it if it is loaded, then installs
    /// it in the dev folder. The install comes second, so a load or reload the host refuses
    /// leaves the install the running module came from.
    fn start_linked(
        &mut self,
        file: &PluginFile,
        approval: &Approval,
        upgrade_nodes: bool,
    ) -> Result<(), String> {
        let plugin = file.manifest().id.clone();
        // The user may have left the prompt open since the first checks.
        if self.is_apps(&plugin) {
            return Err(apps_own(&plugin));
        }
        self.dev_state()
            .and_then(|dev| dev.linked.check_folders(&plugin))
            .map_err(|why| why.to_string())?;
        let wasm = file.wasm().to_vec();
        let started = if self.plugins.contains_key(&plugin) {
            self.begin_any_reload(&plugin, wasm, approval, upgrade_nodes)
        } else {
            let approved = approval.approved.clone();
            let Some(stores) = self.whose.stores().cloned() else {
                return Err("the channel closed".to_owned());
            };
            let dev = DevLoad {
                stores,
                upgrade_nodes,
            };
            self.begin_load_with(Some(dev), wasm, approved).map(drop)
        };
        started.map_err(|why| why.to_string())?;
        let installed = match self.dev.as_ref() {
            Some(dev) => dev.linked.folder.install(file, approval),
            None => return Err("the channel closed".to_owned()),
        };
        installed.map_err(|why| {
            let _cancelled = self.cancel_load(&plugin);
            why.to_string()
        })
    }

    fn refuse_while_waiting(&self) -> Result<(), ErrorAnswer> {
        match self.dev_state()?.linked.waiting_plugin() {
            Some(waiting) => Err(error(
                ErrorKind::Busy,
                &format!("{waiting}'s permission prompt is still open"),
            )),
            None => Ok(()),
        }
    }

    fn dev_state(&self) -> Result<&DevState, ErrorAnswer> {
        self.dev
            .as_ref()
            .ok_or_else(|| error(ErrorKind::Failed, "the channel closed"))
    }

    fn dev_state_mut(&mut self) -> Result<&mut DevState, ErrorAnswer> {
        self.dev
            .as_mut()
            .ok_or_else(|| error(ErrorKind::Failed, "the channel closed"))
    }
}

/// The approval a linked plugin loads with at once, without asking: none for a plugin that
/// asks for nothing, and the earlier approval for one that asks for nothing new and isn't
/// sensitive. `None` means the user is asked, as for every reload of a sensitive plugin.
fn approves_itself(manifest: &Manifest, previous: Option<&Approval>) -> Option<Approval> {
    if manifest.permissions.is_empty() {
        return Some(Approval::default());
    }
    let previous = previous?;
    let nothing_new = previous.newly_asked(manifest).is_empty();
    (nothing_new && !is_sensitive(manifest)).then(|| previous.clone())
}

/// Whether the plugin asks for orders, paper or live, so its nodes may hold resting orders.
fn asks_for_orders(manifest: &Manifest) -> bool {
    manifest
        .permissions
        .iter()
        .any(|permission| matches!(permission, Permission::Orders(_)))
}

/// A command's arguments as settings: each member a bool, a whole number, a number or text.
fn arguments(members: &[(String, Json)]) -> Result<Settings, ErrorAnswer> {
    members
        .iter()
        .try_fold(Settings::new(), |settings, (name, value)| {
            let setting = match value {
                Json::Bool(value) => Setting::Bool(*value),
                Json::Number(number) => match number.parse::<i64>() {
                    Ok(whole) => Setting::Int(whole),
                    Err(_) => Setting::F64(number.parse().map_err(|_bad| {
                        error(ErrorKind::BadRequest, &format!("{name} isn't a number"))
                    })?),
                },
                Json::Str(value) => Setting::Str(value.clone()),
                Json::Null | Json::Array(_) | Json::Object(_) => {
                    return Err(error(
                        ErrorKind::BadRequest,
                        &format!("{name} must be a bool, a number or text"),
                    ));
                }
            };
            Ok(settings.with(name.clone(), setting))
        })
}

/// Why a tool can't load the plugin `plugin`, whose id is the app's in this run.
fn apps_own(plugin: &str) -> String {
    format!(
        "{plugin} is a plugin of the app's; give yours another id, or uninstall the app's and start \
         the app again"
    )
}

fn not_linked(plugin: &str) -> ErrorAnswer {
    not_found(&format!("no plugin {plugin} is linked"))
}

fn not_found(message: &str) -> ErrorAnswer {
    error(ErrorKind::NotFound, message)
}

fn refused(message: &str) -> ErrorAnswer {
    error(ErrorKind::Refused, message)
}

fn failed(message: &str) -> ErrorAnswer {
    error(ErrorKind::Failed, message)
}

#[cfg(test)]
mod tests {
    use achart_abi::manifest::{Orders, Role};

    use super::*;

    #[test]
    fn an_invalid_install_path_is_not_a_missing_folder() {
        let folder = crate::tests::empty_folder("dev-install-metadata");
        let linked = Linked::new(&folder);
        linked.check_folders("dev.plugin").unwrap();

        // An embedded NUL makes the metadata lookup fail even for a privileged user.
        let invalid = Linked::new(&folder.join("bad\0path"));
        let error = invalid.check_folders("dev.plugin").unwrap_err();
        assert_eq!(error.kind, ErrorKind::Failed);
    }

    fn manifest(permissions: Vec<Permission>) -> Manifest {
        Manifest {
            id: "dev.plugin".to_owned(),
            version: "1".to_owned(),
            roles: vec![Role::Compute],
            permissions,
            ..Manifest::BLANK
        }
    }

    fn approval(permissions: &[Permission]) -> Approval {
        Approval {
            asked: permissions.to_vec(),
            approved: permissions.to_vec(),
        }
    }

    #[test]
    fn only_a_plugin_that_asks_for_nothing_new_and_isnt_sensitive_skips_the_prompt() {
        let storage = vec![Permission::Storage];
        let orders = vec![Permission::Orders(Orders::Paper)];
        let cases = [
            (
                manifest(Vec::new()),
                None,
                Some(Approval::default()),
                "asks for nothing",
            ),
            (
                manifest(storage.clone()),
                None,
                None,
                "asks, and never approved",
            ),
            (
                manifest(storage.clone()),
                Some(approval(&storage)),
                Some(approval(&storage)),
                "asks for what was approved",
            ),
            (
                manifest(vec![Permission::Storage, Permission::Notify]),
                Some(approval(&storage)),
                None,
                "asks for more",
            ),
            (
                manifest(orders.clone()),
                Some(approval(&orders)),
                None,
                "a sensitive plugin asks every time",
            ),
        ];
        for (manifest, previous, expected, case) in cases {
            assert_eq!(
                approves_itself(&manifest, previous.as_ref()),
                expected,
                "{case}"
            );
        }
    }

    #[test]
    fn only_a_plugin_that_asks_for_orders_holds_them() {
        assert!(
            asks_for_orders(&manifest(vec![Permission::Orders(Orders::Paper)])),
            "paper"
        );
        assert!(
            !asks_for_orders(&manifest(vec![Permission::Secrets(Vec::new())])),
            "secrets alone"
        );
    }
}
