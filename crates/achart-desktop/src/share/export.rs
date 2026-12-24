//! Exporting presets, defaults, study sets and themes without `local` fields or host-only tokens
//! (ADR 0062).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use achart_abi::manifest::valid_id;
use achart_abi::services::{Version, VersionRange};
use achart_abi::{Settings, SettingsCodec};
use achart_core::{ChartId, Edge, NodeId};
use achart_draw::theme::{About, ThemeFile};
use achart_host::{HAND_ORDERS_KIND, LayerValues, PresetId};
use achart_workspace::share::{
    DefaultsShare, PluginDefaults, PluginNeed, PresetShare, ShareBody, ShareFile, ShareHeader,
    ShareKind, StudyInput, StudyNode, StudySetShare,
};

use crate::Host;
use crate::host::{LayerTarget, TargetScope, Variant};

/// Why exporting a study set failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShareExportError {
    /// Study-set node name is not a valid id (`a-z`, `0-9`, `.`, `-`, `_`).
    InvalidName(String),
    /// Two exported nodes were given the same study-set name.
    DuplicateName(String),
    /// The same graph node was listed twice under different names.
    DuplicateNode(NodeId),
    /// Node does not exist in the graph.
    NoSuchNode(NodeId),
}

impl fmt::Display for ShareExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(f, "`{name}` isn't a valid study node name"),
            Self::DuplicateName(name) => write!(f, "study node `{name}` is listed twice"),
            Self::DuplicateNode(node) => write!(f, "{node} is listed twice in the study set"),
            Self::NoSuchNode(node) => write!(f, "the graph has no {node}"),
        }
    }
}

impl std::error::Error for ShareExportError {}

/// Builds a theme [`ShareFile`] stripped of host-only tokens (`color.live`, `color.paper`) and
/// marked untrusted.
#[must_use]
pub fn export_theme(theme: ThemeFile, about: About) -> ShareFile {
    export_theme_kind(theme, ShareKind::Theme, about)
}

/// Builds an overlay [`ShareFile`] stripped of host-only tokens (`color.live`, `color.paper`) and
/// marked untrusted.
#[must_use]
pub fn export_overlay(theme: ThemeFile, about: About) -> ShareFile {
    export_theme_kind(theme, ShareKind::Overlay, about)
}

fn export_theme_kind(mut theme: ThemeFile, kind: ShareKind, about: About) -> ShareFile {
    let mut header = ShareHeader::new();
    header.about = about.clone();
    theme.layer.about = about;
    let body = match kind {
        ShareKind::Overlay => ShareBody::Overlay(theme),
        ShareKind::Theme
        | ShareKind::Preset
        | ShareKind::Defaults
        | ShareKind::StudySet
        | ShareKind::Layout
        | ShareKind::Setup => ShareBody::Theme(theme),
    };
    let mut file = ShareFile { header, body };
    let _removed = file.strip_host_only_tokens();
    file
}

impl Host {
    /// Builds a preset [`ShareFile`] for `plugin` from `values`, omitting every `local` field
    /// declared in the plugin's schema and filling `[needs."<plugin>"]` (ADR 0062).
    #[must_use]
    pub fn export_preset(&self, plugin: &str, values: &Settings, about: About) -> ShareFile {
        let mut header = ShareHeader::new();
        header.about = about;
        header.needs.insert(plugin.into(), self.plugin_need(plugin));
        let mut file = ShareFile {
            header,
            body: ShareBody::Preset(PresetShare {
                plugin: plugin.into(),
                values: values.clone(),
            }),
        };
        let _stripped = file.strip_local(|id| self.schema_of(id).ok());
        file
    }

    /// Builds a defaults [`ShareFile`] from `entries`, omitting every `local` field across all
    /// plugins and variants and filling `[needs]` for each plugin (ADR 0062).
    #[must_use]
    pub fn export_defaults(
        &self,
        entries: &BTreeMap<String, PluginDefaults>,
        about: About,
    ) -> ShareFile {
        let mut header = ShareHeader::new();
        header.about = about;
        for plugin in entries.keys() {
            header
                .needs
                .insert(plugin.clone(), self.plugin_need(plugin));
        }
        let mut file = ShareFile {
            header,
            body: ShareBody::Defaults(DefaultsShare {
                plugins: entries.clone(),
            }),
        };
        let _stripped = file.strip_local(|id| self.schema_of(id).ok());
        file
    }

    /// Builds a study-set [`ShareFile`] from selected `(name, node_id)` pairs on `chart`,
    /// recording each node's preset and own values (without `local` fields) and wiring between selected
    /// nodes or from `source` (or the chart's first 0-input node when `source` is `None`).
    ///
    /// # Errors
    ///
    /// [`ShareExportError::InvalidName`], [`ShareExportError::DuplicateName`] or
    /// [`ShareExportError::NoSuchNode`].
    pub fn export_study_set(
        &self,
        chart: ChartId,
        nodes: &[(String, NodeId)],
        source: Option<NodeId>,
        about: About,
    ) -> Result<ShareFile, ShareExportError> {
        let by_id = validate_export_nodes(self, nodes)?;
        let chart_source = source.or_else(|| super::chart_source_node(self, chart));
        let mut header = ShareHeader::new();
        header.about = about;
        let mut study_nodes = BTreeMap::new();
        for (name, node_id) in nodes {
            let desc = self
                .graph()
                .description(*node_id)
                .ok_or(ShareExportError::NoSuchNode(*node_id))?;
            header
                .needs
                .entry(desc.kind.clone())
                .or_insert_with(|| self.plugin_need(&desc.kind));
            let (preset, values) = self.exported_node_values(*node_id, &desc.kind, &desc.settings);
            let inputs = self.exported_node_inputs(*node_id, chart_source, &by_id);
            study_nodes.insert(
                name.clone(),
                StudyNode {
                    plugin: desc.kind.clone(),
                    preset,
                    values,
                    inputs,
                },
            );
        }
        let mut file = ShareFile {
            header,
            body: ShareBody::StudySet(StudySetShare { nodes: study_nodes }),
        };
        let _stripped = file.strip_local(|id| self.schema_of(id).ok());
        Ok(file)
    }

    fn plugin_need(&self, plugin: &str) -> PluginNeed {
        let range = self
            .manifest(plugin)
            .and_then(|manifest| Version::parse(&manifest.version))
            .and_then(|v| VersionRange::parse(&format!("^{v}")).ok())
            .unwrap_or_else(VersionRange::any);
        let settings_ver = self.schema_of(plugin).map_or(1, |schema| schema.version);
        PluginNeed::new(range, settings_ver)
    }

    fn exported_node_values(
        &self,
        node: NodeId,
        plugin: &str,
        raw: &[u8],
    ) -> (Option<String>, Settings) {
        if self.schema_of(plugin).is_err() {
            return (None, Settings::decode(raw).unwrap_or_default());
        }
        let read = |scope| match self.settings_layer(&LayerTarget {
            plugin: plugin.into(),
            scope,
            variant: Variant::All,
        }) {
            Ok(Some(LayerValues::Applied(values))) => values,
            Ok(Some(LayerValues::Newer(_) | LayerValues::Unreadable) | None) | Err(_) => {
                Settings::new()
            }
        };
        let own = read(TargetScope::Node(node));
        let Some(id) = self.followed_preset(node) else {
            return (None, own);
        };
        // The recipient may lack this preset or have a different file of the same name.
        // Carry the workspace copy underneath the node's overrides.
        let copy = read(TargetScope::Preset(node, Box::new(id.clone())));
        let (PresetId::BuiltIn(name) | PresetId::User(name)) = id;
        let values = own.iter().fold(copy, |values, (field, value)| {
            values.with(field, value.clone())
        });
        (Some(name), values)
    }

    fn exported_node_inputs(
        &self,
        node: NodeId,
        chart_source: Option<NodeId>,
        by_id: &BTreeMap<NodeId, String>,
    ) -> BTreeMap<usize, StudyInput> {
        let mut inputs = BTreeMap::new();
        for conn in self.graph().connections(node) {
            if conn.to.node != node || conn.edge != Edge::Forward {
                continue;
            }
            if let Some(upstream_name) = by_id.get(&conn.from.node) {
                inputs.insert(
                    conn.to.port,
                    StudyInput::Node {
                        name: upstream_name.clone(),
                        port: conn.from.port,
                    },
                );
            } else if chart_source == Some(conn.from.node) {
                inputs.insert(
                    conn.to.port,
                    StudyInput::Chart {
                        port: conn.from.port,
                    },
                );
            }
        }
        inputs
    }
}

fn validate_export_nodes(
    host: &Host,
    nodes: &[(String, NodeId)],
) -> Result<BTreeMap<NodeId, String>, ShareExportError> {
    let mut names = BTreeSet::new();
    let mut by_id = BTreeMap::new();
    for (name, node_id) in nodes {
        if !valid_id(name) {
            return Err(ShareExportError::InvalidName(name.clone()));
        }
        if !names.insert(name.clone()) {
            return Err(ShareExportError::DuplicateName(name.clone()));
        }
        // The host's own node for orders by hand belongs to one broker here (ADR 0105).
        let description = host.graph().description(*node_id);
        if description.is_none_or(|description| description.kind == HAND_ORDERS_KIND) {
            return Err(ShareExportError::NoSuchNode(*node_id));
        }
        if by_id.insert(*node_id, name.clone()).is_some() {
            return Err(ShareExportError::DuplicateNode(*node_id));
        }
    }
    Ok(by_id)
}
