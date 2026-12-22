//! State of the app's own that belongs to the workspace, such as a watchlist's symbols
//! (ADR 0097).

use std::{error, fmt};

use achart_core::{LayerScope, SettingsLayer};
use achart_host::MAX_LAYER_BYTES;
use achart_host::manifest::valid_id;

use super::Host;
use super::settings_stack::push_part;

/// The first part of an app state's key, where a settings layer has its plugin's id.
const OWNER: &str = "achart.app";
/// The second part, where a settings layer has the kind of its scope. No scope has this kind, so
/// the host never takes the state for the settings of a plugin.
const KIND: &str = "state";

/// A value the app keeps with the workspace, as [`Host::app_state`] reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppState<'a> {
    /// The version of the value's layout, which the app gave. It may be above the one this app
    /// writes, if a newer app saved the workspace.
    pub version: u32,
    /// The bytes the app gave.
    pub value: &'a [u8],
}

/// Why the host left an app's state as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppStateError {
    /// The name isn't 1 to 64 lowercase ASCII letters, digits, `.`, `-` and `_`.
    Name(String),
    /// A newer app wrote the state at this version, so an edit would lose what it holds.
    Newer {
        /// The state's name.
        name: String,
        /// The version it has.
        version: u32,
    },
    /// The value takes more than [`MAX_LAYER_BYTES`], 64 KiB.
    TooLarge {
        /// How many bytes it takes.
        len: usize,
    },
}

impl fmt::Display for AppStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => write!(
                f,
                "`{name}` can't name an app's state: use 1 to 64 lowercase letters, digits, \
                 `.`, `-` and `_`"
            ),
            Self::Newer { name, version } => write!(
                f,
                "a newer app wrote `{name}` at version {version}, so an edit would lose it"
            ),
            Self::TooLarge { len } => write!(
                f,
                "the state takes {len} bytes, more than the {MAX_LAYER_BYTES} it may"
            ),
        }
    }
}

impl error::Error for AppStateError {}

impl Host {
    /// The app's state `name` in the workspace, or `None` if there is none.
    ///
    /// Read it again after each [`undo`](Self::undo), [`redo`](Self::redo) and
    /// [`open_workspace`](Self::open_workspace), which change it without a call from the app.
    /// Read every version the app ever wrote, since an undo can bring an older one back. If
    /// `version` is newer than the app can read, show nothing and don't change the state.
    #[must_use]
    pub fn app_state(&self, name: &str) -> Option<AppState<'_>> {
        let layer = self.graph.layer(&key(name))?;
        Some(AppState {
            version: layer.version,
            value: &layer.values,
        })
    }

    /// Sets the app's state `name` in the workspace, replacing any value it has.
    ///
    /// The change is one undo step, or part of the open
    /// [group](achart_core::Graph::begin_group). Setting the same version and value again adds
    /// no step.
    ///
    /// Several apps may open one workspace, so start the name with the app's own, such as
    /// `achart-app.watchlist`. The app picks `version` and raises it when it changes the
    /// value's layout in a way its older versions can't read. The value may be any bytes. A map
    /// encoded with [`SettingsCodec`](achart_host::SettingsCodec) is readable in
    /// `workspace.json`, and others are saved as hex.
    ///
    /// The history keeps a copy of the value for each step that changes it, so give parts that
    /// change on their own names of their own. Plugins can't read the state, and share files
    /// and setups don't hold it.
    ///
    /// # Errors
    ///
    /// With nothing changed (an undo or a redo isn't checked, so it can still take back a newer
    /// app's edit): [`AppStateError::Name`], [`AppStateError::TooLarge`], and
    /// [`AppStateError::Newer`] if the state is at a version above `version`.
    pub fn set_app_state(
        &mut self,
        name: &str,
        version: u32,
        value: Vec<u8>,
    ) -> Result<(), AppStateError> {
        if !valid_id(name) {
            return Err(AppStateError::Name(name.to_owned()));
        }
        if value.len() > MAX_LAYER_BYTES {
            return Err(AppStateError::TooLarge { len: value.len() });
        }
        self.check_not_newer(name, version)?;
        let layer = SettingsLayer {
            scope: LayerScope::Workspace,
            version,
            values: value,
        };
        // The graph refuses only an empty key or a scope it lacks, and always has the workspace.
        let _always_set = self.graph.set_layer(key(name), layer);
        Ok(())
    }

    /// Removes the app's state `name` as one undo step or part of the open group, and returns
    /// whether there was one. `version` is the newest the app reads.
    ///
    /// # Errors
    ///
    /// [`AppStateError::Newer`] if the state is at a version above `version`.
    pub fn remove_app_state(&mut self, name: &str, version: u32) -> Result<bool, AppStateError> {
        self.check_not_newer(name, version)?;
        Ok(self.graph.remove_layer(&key(name)).is_some())
    }

    fn check_not_newer(&self, name: &str, version: u32) -> Result<(), AppStateError> {
        match self.app_state(name) {
            Some(state) if state.version > version => Err(AppStateError::Newer {
                name: name.to_owned(),
                version: state.version,
            }),
            Some(_) | None => Ok(()),
        }
    }
}

/// The key of the graph's layer that holds the state `name`: netstrings, as ADR 0062 makes the
/// keys of settings layers.
fn key(name: &str) -> Vec<u8> {
    let mut key = Vec::new();
    for part in [OWNER, KIND, name] {
        push_part(&mut key, part);
    }
    key
}

#[cfg(test)]
mod tests;
