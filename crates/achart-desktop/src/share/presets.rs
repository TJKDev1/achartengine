//! The desktop preset picker and new preset files (ADR 0062).

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use achart_abi::Settings;
use achart_core::NodeId;
use achart_draw::theme::About;
use achart_workspace::share::{MAX_SHARE_BYTES, ShareBody, ShareFile};

use super::preview::file_settings_version;
use super::{PresetId, ShareFileError, UserShareFolders, read_share_file};
use crate::storage::names_a_plugin;
use crate::{Host, StackError, Subject};

/// One row of the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetChoice {
    /// What to pass to [`Host::pick_preset`].
    pub id: PresetId,
    /// The schema label or the file stem.
    pub label: String,
}

/// Why the host couldn't list, pick or save a preset.
#[derive(Debug)]
pub enum PresetError {
    /// The plugin or node has no stack, or its edit failed.
    Stack(StackError),
    /// The file name, contents or filesystem operation failed.
    File(ShareFileError),
    /// No such built-in, or a file that doesn't apply to this plugin and version.
    Unavailable(PresetId),
    /// None of the selected fields can be shared.
    Empty,
}

impl fmt::Display for PresetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stack(error) => error.fmt(f),
            Self::File(error) => error.fmt(f),
            Self::Unavailable(id) => write!(f, "{id} isn't available for this plugin"),
            Self::Empty => write!(f, "the preset has no shareable fields"),
        }
    }
}

impl std::error::Error for PresetError {}

impl Host {
    /// Built-ins in schema order, then usable user files by name. Skips invalid files.
    ///
    /// # Errors
    ///
    /// The plugin has no schema or its presets folder can't be read.
    pub fn presets(
        &self,
        plugin: &str,
        folders: &UserShareFolders,
    ) -> Result<Vec<PresetChoice>, PresetError> {
        let schema = self.schema_of(plugin).map_err(PresetError::Stack)?;
        let mut choices: Vec<_> = schema
            .presets
            .iter()
            .map(|preset| PresetChoice {
                id: PresetId::BuiltIn(preset.name.clone()),
                label: preset.label.clone(),
            })
            .collect();
        let dir = preset_dir(folders, plugin)?;
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(choices),
            Err(error) => return Err(file_error(&dir, error)),
        };
        let start = choices.len();
        for entry in entries {
            let path = entry.map_err(|error| file_error(&dir, error))?.path();
            if path.extension().is_none_or(|ext| ext != "toml") {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let id = PresetId::User(name.into());
            if self.preset_values(plugin, &id, folders).is_ok() {
                choices.push(PresetChoice {
                    id,
                    label: name.into(),
                });
            }
        }
        choices
            .split_at_mut(start)
            .1
            .sort_by(|a, b| a.label.cmp(&b.label));
        Ok(choices)
    }

    /// Follows a fresh copy of the preset, clearing matching own values but keeping every
    /// symbol and timeframe override. One undo restores the old copy and overrides.
    ///
    /// # Errors
    ///
    /// The choice no longer applies, the file can't be read or the node can't be rebuilt.
    pub fn pick_preset(
        &mut self,
        node: NodeId,
        id: &PresetId,
        folders: &UserShareFolders,
    ) -> Result<(), PresetError> {
        let plugin = self.preset_plugin(node)?;
        let values = self.preset_values(plugin, id, folders)?;
        self.apply_preset(node, id, &values)
            .map_err(PresetError::Stack)
    }

    /// Nodes following a readable preset whose values have changed since they took their copy.
    /// Missing files and copies from newer versions stay in the workspace.
    #[must_use]
    pub fn outdated_preset_copies(&self, folders: &UserShareFolders) -> Vec<NodeId> {
        self.graph()
            .descriptions()
            .filter_map(|(node, desc)| {
                let id = self.followed_preset(node)?;
                let values = self.preset_values(&desc.kind, &id, folders).ok()?;
                let target = crate::LayerTarget {
                    plugin: desc.kind.clone(),
                    scope: crate::TargetScope::Preset(node, Box::new(id)),
                    variant: crate::Variant::All,
                };
                let achart_host::LayerValues::Applied(copy) =
                    self.settings_layer(&target).ok()??
                else {
                    return None;
                };
                (values != copy).then_some(node)
            })
            .collect()
    }

    /// Refreshes the copy each node of this plugin follows in one undo step. Unlike picking a
    /// preset, refreshing leaves each node's own values in place.
    ///
    /// # Errors
    ///
    /// The preset can't be read, a copy is unreadable or a replacement node fails to build.
    pub fn update_preset_copies(
        &mut self,
        plugin: &str,
        id: &PresetId,
        folders: &UserShareFolders,
    ) -> Result<(), PresetError> {
        let values = self.preset_values(plugin, id, folders)?;
        self.refresh_preset(plugin, id, &values)
            .map_err(PresetError::Stack)
    }

    /// Writes selected resolved fields to a new preset. Local fields stay on this machine.
    /// `name` is a portable file stem following the plugin id rules, without the .toml suffix.
    ///
    /// # Errors
    ///
    /// No shareable fields, an invalid name, an existing file or a stack or I/O error.
    pub fn save_preset(
        &self,
        node: NodeId,
        name: &str,
        folders: &UserShareFolders,
        include: impl Fn(&str) -> bool,
    ) -> Result<PathBuf, PresetError> {
        let plugin = self.preset_plugin(node)?;
        let resolved = self
            .resolve_settings(Subject::Node(node))
            .map_err(PresetError::Stack)?;
        let values = resolved
            .settings
            .iter()
            .filter(|(field, _)| include(field))
            .fold(Settings::new(), |values, (field, value)| {
                values.with(field, value.clone())
            });
        let file = self.export_preset(
            plugin,
            &values,
            About {
                name: Some(name.into()),
                ..About::default()
            },
        );
        write_preset(folders, name, &file)
    }

    fn preset_plugin(&self, node: NodeId) -> Result<&str, PresetError> {
        self.graph()
            .description(node)
            .map(|desc| desc.kind.as_str())
            .ok_or(PresetError::Stack(StackError::NoSuchSubject(
                Subject::Node(node),
            )))
    }

    fn preset_values(
        &self,
        plugin: &str,
        id: &PresetId,
        folders: &UserShareFolders,
    ) -> Result<Settings, PresetError> {
        let schema = self.schema_of(plugin).map_err(PresetError::Stack)?;
        let unavailable = || PresetError::Unavailable(id.clone());
        let name = match id {
            PresetId::BuiltIn(name) => {
                return schema
                    .presets
                    .iter()
                    .find(|preset| preset.name == *name)
                    .map(|preset| preset.values.clone())
                    .ok_or_else(unavailable);
            }
            PresetId::User(name) => name,
        };
        if !names_a_plugin(name) {
            return Err(PresetError::File(ShareFileError::InvalidName(name.clone())));
        }
        let path = preset_dir(folders, plugin)?.join(format!("{name}.toml"));
        let meta = fs::symlink_metadata(&path).map_err(|error| file_error(&path, error))?;
        if !meta.is_file() {
            return Err(unavailable());
        }
        let file = read_share_file(&path).map_err(PresetError::File)?.file;
        let ShareBody::Preset(preset) = &file.body else {
            return Err(unavailable());
        };
        if preset.plugin != plugin || !self.check_plugin_needs(&file, &mut Vec::new()).is_empty() {
            return Err(unavailable());
        }
        let version = file_settings_version(&file, plugin);
        let (prepared, _, _) = self.prepare_plugin_values(plugin, name, version, &preset.values);
        let mut values = Settings::new();
        for field in schema.fields() {
            if let Some(value) = prepared.values.get(&field.name)
                && field.check_for(Some(value), Some(plugin)).is_ok()
            {
                values = values.with(&field.name, value.clone());
            }
        }
        if values.is_empty() {
            return Err(unavailable());
        }
        Ok(values)
    }
}

/// Writes a new preset without replacing an existing file.
pub(super) fn write_preset(
    folders: &UserShareFolders,
    name: &str,
    file: &ShareFile,
) -> Result<PathBuf, PresetError> {
    let ShareBody::Preset(preset) = &file.body else {
        return Err(PresetError::File(ShareFileError::UnsupportedCopyKind(
            file.kind(),
        )));
    };
    if preset.values.is_empty() {
        return Err(PresetError::Empty);
    }
    let path = folders
        .destination_for(name, file)
        .map_err(PresetError::File)?;
    let bytes = file.to_toml();
    if bytes.len() > MAX_SHARE_BYTES {
        return Err(PresetError::File(ShareFileError::TooLarge(path)));
    }
    let dir = preset_dir(folders, &preset.plugin)?;
    fs::create_dir_all(&dir).map_err(|error| file_error(&dir, error))?;
    let mut new = fs::File::create_new(&path).map_err(|error| file_error(&path, error))?;
    if let Err(error) = new
        .write_all(bytes.as_bytes())
        .and_then(|()| new.sync_all())
    {
        drop(new);
        let _ignored = fs::remove_file(&path);
        return Err(file_error(&path, error));
    }
    Ok(path)
}

fn file_error(path: &Path, error: io::Error) -> PresetError {
    PresetError::File(ShareFileError::Io {
        path: path.into(),
        error,
    })
}

fn preset_dir(folders: &UserShareFolders, plugin: &str) -> Result<PathBuf, PresetError> {
    if !names_a_plugin(plugin) {
        return Err(PresetError::File(ShareFileError::InvalidName(
            plugin.into(),
        )));
    }
    let dir = folders.presets.join(plugin);
    for path in [&folders.presets, &dir] {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_symlink() => {
                return Err(PresetError::File(ShareFileError::Symlink(path.clone())));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(file_error(path, error)),
        }
    }
    Ok(dir)
}
