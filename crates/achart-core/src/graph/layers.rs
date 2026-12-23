//! The graph's edits of settings layers (ADR 0062).
//!
//! Like drawings, they change no output, but setting and removing them are host edits the
//! journal records and the history takes back. Removing a chart, a window, a node or a series
//! takes the layers scoped to it in the same group.

use alloc::vec;
use alloc::vec::Vec;

use super::Graph;
use super::history::InverseEdit;
use crate::journal::HostEdit;
use crate::layer::{LayerError, LayerScope, SettingsLayer};

impl Graph {
    /// Sets the settings layer under `key` to `layer`, adding it or replacing the one there.
    /// Setting the layer it has records nothing.
    ///
    /// The graph reads neither the key nor the values. The host resolves the nodes the layer
    /// reaches and replaces the ones whose settings changed in the same group (ADR 0062).
    ///
    /// # Errors
    ///
    /// [`LayerError::EmptyKey`] if `key` is empty, and [`LayerError::NoSuchScope`] if the graph
    /// doesn't have the chart, window, node or series the layer is scoped to.
    pub fn set_layer(&mut self, key: Vec<u8>, layer: SettingsLayer) -> Result<(), LayerError> {
        if key.is_empty() {
            return Err(LayerError::EmptyKey);
        }
        if !self.has_scope(layer.scope) {
            return Err(LayerError::NoSuchScope(layer.scope));
        }
        self.put_layer(key, layer);
        Ok(())
    }

    /// Removes the settings layer under `key` and returns it, or `None` if there is none.
    pub fn remove_layer(&mut self, key: &[u8]) -> Option<SettingsLayer> {
        let layer = self.layers.remove(key)?;
        self.record(
            HostEdit::RemoveLayer { key: key.to_vec() },
            vec![InverseEdit::SetLayer {
                key: key.to_vec(),
                layer: layer.clone(),
            }],
        );
        Some(layer)
    }

    /// The settings layer under `key`, if the graph has one.
    #[must_use]
    pub fn layer(&self, key: &[u8]) -> Option<&SettingsLayer> {
        self.layers.get(key)
    }

    /// Every settings layer with its key, in order of key.
    pub fn layers(&self) -> impl Iterator<Item = (&[u8], &SettingsLayer)> {
        self.layers
            .iter()
            .map(|(key, layer)| (key.as_slice(), layer))
    }

    /// The keys of the layers scoped to `scope`, in order.
    #[must_use]
    pub fn layers_scoped(&self, scope: LayerScope) -> Vec<Vec<u8>> {
        let mut keys = Vec::new();
        for (key, layer) in self.layers.iter() {
            if layer.scope == scope {
                keys.push(key.clone());
            }
        }
        keys
    }

    /// Sets the layer under `key` and records the edit unless nothing changed, for
    /// [`set_layer`](Self::set_layer) and for an undo or a replay. Returns `false`, changing
    /// nothing, if `key` is empty or the graph doesn't have the layer's scope.
    pub(super) fn put_layer(&mut self, key: Vec<u8>, layer: SettingsLayer) -> bool {
        if key.is_empty() || !self.has_scope(layer.scope) {
            return false;
        }
        if self.layers.get(&key) == Some(&layer) {
            return true;
        }
        self.remove_in_group = Some(Self::remove_in_group);
        let old = self.layers.insert(key.clone(), layer.clone());
        let inverse = match old {
            Some(old) => InverseEdit::SetLayer {
                key: key.clone(),
                layer: old,
            },
            None => InverseEdit::RemoveLayer { key: key.clone() },
        };
        self.record(HostEdit::SetLayer { key, layer }, vec![inverse]);
        true
    }

    /// Removes every layer scoped to `scope`, in order of key, for the remove of its chart,
    /// window, node or series.
    pub(super) fn remove_layers_scoped(&mut self, scope: LayerScope) {
        for key in self.layers_scoped(scope) {
            self.remove_layer(&key);
        }
    }

    /// Whether a layer is scoped to `scope`.
    pub(super) fn has_layers_scoped(&self, scope: LayerScope) -> bool {
        self.layers.values().any(|layer| layer.scope == scope)
    }

    /// Whether the graph has the chart, window, node or series `scope` names. It always has the
    /// workspace.
    pub(super) fn has_scope(&self, scope: LayerScope) -> bool {
        match scope {
            LayerScope::Workspace => true,
            LayerScope::Chart(chart) => self.charts.contains_key(&chart),
            LayerScope::Window(window) => self.windows.contains(&window),
            LayerScope::Node(node) => self.exists(node),
            LayerScope::Series(series) => self.series(series).is_some(),
        }
    }
}
