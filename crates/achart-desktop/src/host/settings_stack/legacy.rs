//! Node layers for workspaces saved before format version 6 (ADR 0062).

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use achart_abi::{Settings, SettingsCodec};
use achart_core::{LayerScope, NodeId, SavedEdit, SavedGraph, SavedNode, SavedStep, SettingsLayer};

use super::{Host, Subject, differences, layer_bytes, own_target};

impl Host {
    /// Gives each legacy node its non-default values before the graph loads. Leave the
    /// description intact even if the plugin is missing or its bytes can't form a layer.
    pub(crate) fn seed_node_layers(&self, graph: &mut SavedGraph) -> Vec<NodeId> {
        let mut seeded = BTreeMap::new();
        for node in &graph.nodes {
            let description = &node.description;
            let Some(schema) = self
                .plugins
                .get(&description.kind)
                .and_then(|plugin| plugin.schema.as_ref())
            else {
                continue;
            };
            let Ok(settings) = Settings::decode(&description.settings) else {
                continue;
            };
            let own = differences(&settings, &schema.defaults());
            let Ok(Some(values)) = layer_bytes(&own) else {
                continue;
            };
            let key = own_target(description.kind.clone(), Subject::Node(node.id)).key();
            if let Entry::Vacant(entry) = graph.layers.entry(key.clone()) {
                entry.insert(SettingsLayer {
                    scope: LayerScope::Node(node.id),
                    version: 1,
                    values,
                });
                seeded.insert(node.id, key);
            }
        }
        let nodes = seeded.keys().copied().collect();
        let seeded: BTreeMap<_, _> = seeded
            .into_iter()
            .map(|(id, key)| (Subject::Node(id), key))
            .collect();
        remove_before_change(&mut graph.history.undo, seeded.clone());
        remove_before_change(&mut graph.history.redo, seeded);
        nodes
    }
}

/// A remove refuses a node or series that still has a layer. A replace needs the old description to
/// supply its own values again. Take the layer away in the same step, the first time either
/// happens in each direction. Walking back restores it with the node.
pub(super) fn remove_before_change(
    steps: &mut [SavedStep],
    mut seeded: BTreeMap<Subject, Vec<u8>>,
) {
    for step in steps.iter_mut().rev() {
        if seeded.is_empty() {
            break;
        }
        for edit in std::mem::take(&mut step.edits) {
            let subject = if let SavedEdit::Remove { node }
            | SavedEdit::Replace {
                node: SavedNode { id: node, .. },
            } = &edit
            {
                Some(Subject::Node(*node))
            } else if let SavedEdit::RemoveSeries { id } | SavedEdit::SetSeries { id, .. } = &edit {
                Some(Subject::Series(*id))
            } else {
                None
            };
            if let Some(key) = subject.and_then(|id| seeded.remove(&id)) {
                step.edits.push(SavedEdit::RemoveLayer { key });
            }
            step.edits.push(edit);
        }
    }
}
