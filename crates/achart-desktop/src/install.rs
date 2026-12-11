//! Installing plugins from `.wasm` files into a folder the app picks, and removing them
//! (ADR 0059).

use core::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use achart_host::manifest::{Manifest, Permission};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{
    Bus, Commands, Dependent, Grants, PluginError, Services, Version, read_commands, read_manifest,
    read_services, read_settings_schema,
};

use crate::grants_file::{
    self, Approval, DamagedGrants, GrantsFileError, ModuleStamp, read_limited, replace_with,
    valid_host,
};
use crate::storage::{names_a_folder, names_a_plugin};

/// The largest plugin module the desktop installs: 64 MiB. A plugin built in release mode is a
/// few MiB at most, and the module is read whole into memory before anything checks it.
pub const MAX_PLUGIN_BYTES: u64 = 64 << 20;

/// The longest plugin version the desktop installs, in bytes. The trust screens show it in
/// their headings.
pub const MAX_VERSION_LEN: usize = 64;

/// The name of a plugin's module in its folder.
const MODULE_FILE: &str = "plugin.wasm";
/// What the module is written to first, then renamed over [`MODULE_FILE`].
const PARTIAL_MODULE: &str = "plugin.wasm.partial";

/// A plugin's module, with what the host read from it without running it: its manifest,
/// settings schema, services and commands (ADR 0012, 0040, 0046, 0052).
///
/// A `PluginFile` has passed every check an install needs, so it can be shown in a
/// [`PermissionPrompt`](crate::PermissionPrompt) and kept in a folder of its own.
#[derive(Clone, Debug)]
pub struct PluginFile {
    wasm: Vec<u8>,
    manifest: Manifest,
    settings: Option<SettingsSchema>,
    services: Services,
    commands: Commands,
}

impl PluginFile {
    /// Reads the module at `path` and checks it as [`from_wasm`](Self::from_wasm) does.
    ///
    /// # Errors
    ///
    /// [`InstallError::TooLarge`] if the file holds more than [`MAX_PLUGIN_BYTES`],
    /// [`InstallError::Io`] if it can't be read, and the errors of `from_wasm`.
    pub fn read(path: &Path) -> Result<Self, InstallError> {
        let wasm = read_limited(path, MAX_PLUGIN_BYTES).map_err(|error| {
            if error.kind() == io::ErrorKind::FileTooLarge {
                InstallError::TooLarge
            } else {
                InstallError::io(path, error)
            }
        })?;
        Self::from_wasm(wasm)
    }

    /// Checks the module `wasm` and reads its sections, without compiling or running it.
    /// The [`Host`](crate::Host) compiles it when the app loads it, and refuses a module that
    /// isn't valid WebAssembly past its sections.
    ///
    /// # Errors
    ///
    /// [`InstallError::TooLarge`] if `wasm` is longer than [`MAX_PLUGIN_BYTES`],
    /// [`InstallError::Invalid`] if its manifest, settings schema, services or commands don't
    /// read, [`InstallError::Id`] if its id can't name a folder on every platform,
    /// [`InstallError::Version`] if its version isn't one [`valid_version`] allows, and
    /// [`InstallError::Host`] if it asks for a `net` host that [`valid_host`] refuses.
    pub fn from_wasm(wasm: Vec<u8>) -> Result<Self, InstallError> {
        if !u64::try_from(wasm.len()).is_ok_and(|len| len <= MAX_PLUGIN_BYTES) {
            return Err(InstallError::TooLarge);
        }
        let manifest = read_manifest(&wasm)?;
        if !names_a_folder(&manifest.id) {
            return Err(InstallError::Id(manifest.id));
        }
        if !valid_version(&manifest.version) {
            return Err(InstallError::Version(manifest.version));
        }
        for permission in &manifest.permissions {
            if let Permission::Net(hosts) = permission
                && let Some(host) = hosts.iter().find(|host| !valid_host(host))
            {
                return Err(InstallError::Host(host.clone()));
            }
        }
        Ok(Self {
            settings: read_settings_schema(&wasm)?,
            services: read_services(&wasm)?,
            commands: read_commands(&wasm)?,
            manifest,
            wasm,
        })
    }

    /// The module's bytes, which [`Host::load_plugin`](crate::Host::load_plugin) takes.
    #[must_use]
    pub fn wasm(&self) -> &[u8] {
        &self.wasm
    }

    /// The plugin's id, version, roles and the permissions it asks for.
    #[must_use]
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The settings its nodes take, if it declares them.
    #[must_use]
    pub fn settings_schema(&self) -> Option<&SettingsSchema> {
        self.settings.as_ref()
    }

    /// The services it provides to other plugins and needs from them.
    #[must_use]
    pub fn services(&self) -> &Services {
        &self.services
    }

    /// The commands it offers the app.
    #[must_use]
    pub fn commands(&self) -> &Commands {
        &self.commands
    }
}

/// What installing a plugin would replace: nothing, or the plugin with the same id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Replaces {
    /// No plugin with the id is installed.
    Nothing,
    /// The installed plugin has the same version.
    SameVersion,
    /// The installed plugin has another version.
    OtherVersion {
        /// The installed plugin's version.
        previous: String,
        /// Whether both versions are semver versions and the new one is older, which the
        /// prompt warns about.
        older: bool,
    },
    /// A plugin folder with the id exists but its module doesn't read, for instance because it
    /// was built for an older ABI.
    Unreadable,
}

/// An installed plugin: its module, and what the user approved, if they have decided.
#[derive(Clone, Debug)]
pub struct InstalledPlugin {
    /// The module and what was read from it.
    pub file: PluginFile,
    /// What the user approved, or `None` if they haven't decided on this module: an install
    /// stopped before its grants were written, or the grants were written for another module.
    /// Such a plugin gets no permissions until the user decides.
    pub approval: Option<Approval>,
}

impl InstalledPlugin {
    /// The grants its nodes run with: what both its manifest and the user's approval allow.
    #[must_use]
    pub fn grants(&self) -> Grants {
        self.approval
            .as_ref()
            .map(|approval| approval.grants(&self.file.manifest))
            .unwrap_or_default()
    }

    /// What the plugin asks for that the user hasn't decided on, after an upgrade that asks
    /// for more. The user is asked again while this isn't empty.
    #[must_use]
    pub fn newly_asked(&self) -> Vec<Permission> {
        self.approval
            .clone()
            .unwrap_or_default()
            .newly_asked(&self.file.manifest)
    }
}

/// An entry of [`PluginFolder::list`]: a plugin's id and the plugin, or why it doesn't read.
#[derive(Debug)]
pub struct Listed {
    /// The id, which is the name of the plugin's folder.
    pub id: String,
    /// The plugin, or why its module or grants don't read. The plugin manager shows the error
    /// and offers to remove it.
    pub plugin: Result<InstalledPlugin, InstallError>,
}

/// The folder the app installs plugins into, which it picks, such as `plugins` in its data
/// folder. Each plugin has a folder named after its id, holding `plugin.wasm`, its module, and
/// `grants`, what the user approved (ADR 0059).
///
/// Each file is written to a file beside it, flushed and renamed over it, as
/// [`FileStorage`](crate::FileStorage) writes a store, so a crash leaves the old file or the new
/// one. An install writes the module before the grants, and the grants name the module they
/// were written for. A crash or a failed write between the two leaves the new module with
/// grants for the old one, which grant nothing until the user decides again.
#[derive(Clone, Debug)]
pub struct PluginFolder {
    folder: PathBuf,
}

impl PluginFolder {
    /// The plugins installed in `folder`. Nothing is read or created until a call needs it.
    #[must_use]
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    /// The folder holding each plugin's folder.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Every installed plugin, by id. A missing folder holds none. Entries that aren't a
    /// plugin's folder, whose name isn't a plugin id or that hold no module, are left out.
    ///
    /// # Errors
    ///
    /// [`InstallError::Io`] if the folder can't be listed. A plugin that doesn't read is
    /// listed with its error.
    pub fn list(&self) -> Result<Vec<Listed>, InstallError> {
        let entries = match fs::read_dir(&self.folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(InstallError::io(&self.folder, error)),
        };
        let mut ids = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| InstallError::io(&self.folder, error))?;
            let Ok(id) = entry.file_name().into_string() else {
                continue;
            };
            // `plugin` leaves out a folder without a module.
            if names_a_plugin(&id) {
                ids.push(id);
            }
        }
        // The order `read_dir` gives depends on the file system.
        ids.sort();
        Ok(ids
            .into_iter()
            .filter_map(|id| {
                let plugin = self.plugin(&id).transpose()?;
                Some(Listed { id, plugin })
            })
            .collect())
    }

    /// The installed plugin `id`, or `None` if it isn't installed.
    ///
    /// # Errors
    ///
    /// The errors of [`PluginFile::read`] if its module doesn't read, and
    /// [`InstallError::Grants`] or [`InstallError::Io`] if its grants file doesn't.
    pub fn plugin(&self, id: &str) -> Result<Option<InstalledPlugin>, InstallError> {
        let Some(folder) = self.plugin_folder(id) else {
            return Ok(None);
        };
        let module = folder.join(MODULE_FILE);
        if !module.is_file() {
            return Ok(None);
        }
        let file = PluginFile::read(&module)?;
        if file.manifest.id != id {
            // A module copied into another plugin's folder would run under that plugin's grants.
            return Err(InstallError::Id(file.manifest.id));
        }
        let stamp = ModuleStamp::of(&file.wasm);
        let approval = load_grants(&folder)?
            .and_then(|(module, approval)| (module == stamp).then_some(approval));
        Ok(Some(InstalledPlugin { file, approval }))
    }

    /// What installing `file` would replace.
    ///
    /// # Errors
    ///
    /// [`InstallError::Io`] if the installed module exists but can't be read.
    pub fn replaces(&self, file: &PluginFile) -> Result<Replaces, InstallError> {
        let new = &file.manifest;
        let Some(folder) = self.plugin_folder(&new.id) else {
            return Ok(Replaces::Nothing);
        };
        let module = folder.join(MODULE_FILE);
        let wasm = match read_limited(&module, MAX_PLUGIN_BYTES) {
            Ok(wasm) => wasm,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Replaces::Nothing),
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                return Ok(Replaces::Unreadable);
            }
            Err(error) => return Err(InstallError::io(&module, error)),
        };
        let Ok(old) = read_manifest(&wasm) else {
            return Ok(Replaces::Unreadable);
        };
        if old.version == new.version {
            return Ok(Replaces::SameVersion);
        }
        // Equal versions are equal strings, which returned above, so `<` and `<=` agree here.
        let older = match (Version::parse(&new.version), Version::parse(&old.version)) {
            (Some(new), Some(old)) => new < old,
            (None, _) | (_, None) => false,
        };
        Ok(Replaces::OtherVersion {
            previous: old.version,
            older,
        })
    }

    /// What the user approved for the installed plugin `id`, or `None` if it isn't installed
    /// or they haven't decided. A prompt for an upgrade starts from it. Unlike
    /// [`plugin`](Self::plugin), it returns an approval written for another module too, such
    /// as the version an interrupted upgrade replaced.
    ///
    /// # Errors
    ///
    /// [`InstallError::Grants`] or [`InstallError::Io`] if the grants file doesn't read.
    pub fn approval(&self, id: &str) -> Result<Option<Approval>, InstallError> {
        match self.plugin_folder(id) {
            Some(folder) => Ok(load_grants(&folder)?.map(|(_, approval)| approval)),
            None => Ok(None),
        }
    }

    /// Installs `file` with what the user approved, in place of any plugin with its id.
    ///
    /// The app shows a [`PermissionPrompt`](crate::PermissionPrompt) first and passes its
    /// approval. Nodes already running the old module keep running it until the app loads the
    /// new one.
    ///
    /// # Errors
    ///
    /// [`InstallError::Io`] if a folder or file can't be written. The plugin then has no
    /// grants until the user decides again, if the module was replaced.
    pub fn install(&self, file: &PluginFile, approval: &Approval) -> Result<(), InstallError> {
        let folder = self.folder.join(&file.manifest.id);
        fs::create_dir_all(&folder).map_err(|error| InstallError::io(&folder, error))?;
        let module = folder.join(MODULE_FILE);
        replace_with(&folder.join(PARTIAL_MODULE), &module, &file.wasm)
            .map_err(|error| InstallError::io(&module, error))?;
        grants_file::save(&folder, ModuleStamp::of(&file.wasm), approval)
            .map_err(|error| InstallError::io(&folder, error))
    }

    /// Replaces what the user approved for the installed plugin whose module is `file`, after
    /// they review its permissions again. Its nodes get the new grants when the app loads it again.
    ///
    /// The approval holds for `file`'s module only. If another install has replaced it since
    /// the user reviewed it, the plugin gets no grants until the user decides again.
    ///
    /// # Errors
    ///
    /// [`InstallError::NotInstalled`] if no plugin with `file`'s id is installed, and
    /// [`InstallError::Io`] if the grants file can't be written.
    pub fn set_approval(&self, file: &PluginFile, approval: &Approval) -> Result<(), InstallError> {
        let id = &file.manifest.id;
        let folder = self
            .plugin_folder(id)
            .filter(|folder| folder.join(MODULE_FILE).is_file())
            .ok_or_else(|| InstallError::NotInstalled(id.clone()))?;
        grants_file::save(&folder, ModuleStamp::of(&file.wasm), approval)
            .map_err(|error| InstallError::io(&folder, error))
    }

    /// Removes the installed plugin `id`, unless a plugin loaded on `bus` needs a service only
    /// it provides. Returns the plugins that needed it but turn to another provider, which the
    /// app may tell the user about.
    ///
    /// # Errors
    ///
    /// [`InstallError::Needed`] with the plugins that would be left without a provider, which
    /// the app shows the user before calling [`remove_anyway`](Self::remove_anyway), and the
    /// errors of `remove_anyway`.
    pub fn remove(&self, id: &str, bus: &Bus) -> Result<Vec<Dependent>, InstallError> {
        let (left_without, rerouted): (Vec<Dependent>, Vec<Dependent>) = bus
            .dependents(id)
            .into_iter()
            .partition(|dependent| dependent.fallback.is_none());
        if !left_without.is_empty() {
            return Err(InstallError::Needed(left_without));
        }
        self.remove_anyway(id)?;
        Ok(rerouted)
    }

    /// Removes the installed plugin `id` and its grants, whatever needs it. Its store, under
    /// the [`FileStorage`](crate::FileStorage) folder, stays. The app unloads the plugin and
    /// removes its nodes itself.
    ///
    /// The module goes first, so a crash part way leaves a folder that [`list`](Self::list)
    /// leaves out.
    ///
    /// # Errors
    ///
    /// [`InstallError::NotInstalled`] if no plugin `id` is installed, and [`InstallError::Io`]
    /// if its files can't be removed.
    pub fn remove_anyway(&self, id: &str) -> Result<(), InstallError> {
        let folder = self
            .plugin_folder(id)
            .ok_or_else(|| InstallError::NotInstalled(id.to_owned()))?;
        let module = folder.join(MODULE_FILE);
        match fs::remove_file(&module) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(InstallError::NotInstalled(id.to_owned()));
            }
            Err(error) => return Err(InstallError::io(&module, error)),
        }
        fs::remove_dir_all(&folder).map_err(|error| InstallError::io(&folder, error))
    }

    /// The folder of plugin `id`, or `None` if `id` can't be a plugin's id, so it can't be
    /// installed.
    fn plugin_folder(&self, id: &str) -> Option<PathBuf> {
        names_a_plugin(id).then(|| self.folder.join(id))
    }
}

/// Why a plugin couldn't be installed, read back or removed.
#[derive(Debug)]
pub enum InstallError {
    /// The module is larger than [`MAX_PLUGIN_BYTES`].
    TooLarge,
    /// The module's manifest, settings schema, services or commands don't read.
    Invalid(PluginError),
    /// The plugin's id can't name a folder on every platform, or a module sits in the folder
    /// of another id. Holds the module's id.
    Id(String),
    /// The plugin's version isn't one [`valid_version`] allows, so the trust screens can't
    /// show it as it is.
    Version(String),
    /// The plugin asks for this `net` host, which no request can reach and the user can't be
    /// shown as it is.
    Host(String),
    /// No plugin with this id is installed.
    NotInstalled(String),
    /// Removing the plugin would leave these plugins without a service they need.
    Needed(Vec<Dependent>),
    /// The plugin's grants file doesn't read back.
    Grants(DamagedGrants),
    /// A file or folder couldn't be read or written.
    Io {
        /// The file or folder.
        path: PathBuf,
        /// What went wrong.
        error: io::Error,
    },
}

impl InstallError {
    fn io(path: &Path, error: io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            error,
        }
    }
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => write!(f, "the plugin is larger than {MAX_PLUGIN_BYTES} bytes"),
            Self::Invalid(error) => write!(f, "not a plugin: {error}"),
            Self::Id(id) => write!(f, "`{id}` can't be installed under that name"),
            Self::Version(version) => write!(f, "the plugin's version {version:?} isn't valid"),
            Self::Host(host) => write!(f, "the plugin asks for the invalid host {host:?}"),
            Self::NotInstalled(id) => write!(f, "no plugin `{id}` is installed"),
            Self::Needed(dependents) => {
                let ids: Vec<&str> = dependents
                    .iter()
                    .map(|dependent| dependent.plugin.as_str())
                    .collect();
                write!(f, "{} need it", ids.join(", "))
            }
            Self::Grants(error) => write!(f, "the grants file is damaged: {error}"),
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for InstallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Invalid(error) => Some(error),
            Self::Grants(error) => Some(error),
            Self::Io { error, .. } => Some(error),
            Self::TooLarge
            | Self::Id(_)
            | Self::Version(_)
            | Self::Host(_)
            | Self::NotInstalled(_)
            | Self::Needed(_) => None,
        }
    }
}

impl From<PluginError> for InstallError {
    fn from(error: PluginError) -> Self {
        Self::Invalid(error)
    }
}

/// Whether `version` may be a plugin's version: 1 to [`MAX_VERSION_LEN`] bytes of ASCII
/// letters, digits, `.`, `-` and `+`, which semver versions and names such as `nightly` use.
///
/// The prompt's heading shows the version, so one holding a line break or a long run of text
/// could make the heading say something the plugin chose.
#[must_use]
pub fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= MAX_VERSION_LEN
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-+".contains(&byte))
}

fn load_grants(folder: &Path) -> Result<Option<(ModuleStamp, Approval)>, InstallError> {
    grants_file::load(folder).map_err(|error| match error {
        GrantsFileError::Io(error) => InstallError::io(folder, error),
        GrantsFileError::Damaged(damaged) => InstallError::Grants(damaged),
    })
}

#[cfg(test)]
pub(crate) mod fixtures;
#[cfg(test)]
mod tests;
