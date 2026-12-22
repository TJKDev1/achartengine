//! Checks saved node descriptions against what their saved settings layers resolve to (ADR 0062).

use achart_abi::settings_schema::same_setting;
use achart_abi::{DecodeError, Setting, Settings, SettingsCodec, SettingsSchema};
use achart_core::{ChartId, NodeId, Owner, SavedGraph, SavedNode, SettingsLayer, WindowId};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use super::{Layer, WarningKind, resolve_for};

/// A saved node whose description doesn't match what its saved settings layers resolve to under
/// its plugin's schema (ADR 0062).
#[derive(Clone, Debug, PartialEq)]
pub struct DescriptionMismatch {
    /// The node in the saved graph.
    pub node: NodeId,
    /// The node's kind (plugin id).
    pub kind: String,
    /// The settings version recorded on the saved description.
    pub saved_version: u32,
    /// The settings version of the plugin's schema that the layers resolved to.
    pub schema_version: u32,
    /// How the saved description's settings compare with what the layers resolve to.
    pub settings: SettingsDiff,
    /// Warnings the resolver emitted while reading or migrating the node's saved layers, in
    /// layer order from the bottom.
    pub layer_warnings: Vec<LayerWarning>,
}

/// How a saved node description's settings compare with what its saved layers resolve to.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsDiff {
    /// The decoded settings match the resolved values; only the settings version differs.
    Matches,
    /// The description's settings bytes don't decode as [`Settings`].
    Malformed(DecodeError),
    /// The settings that differ from the resolved values: the schema's fields in schema order,
    /// then unknown names in byte order. Never empty.
    Fields(Vec<FieldDiff>),
}

/// One setting where a saved description differs from what its saved layers resolve to.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldDiff {
    /// The setting's name.
    pub name: String,
    /// How the saved description differs from the resolved value.
    pub kind: FieldDiffKind,
}

/// How one setting in a saved description differs from what its saved layers resolve to.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldDiffKind {
    /// The description sets `saved`, while the layers resolve to `resolved`.
    Changed {
        /// The value in the saved description.
        saved: Setting,
        /// The value the saved layers resolve to.
        resolved: Setting,
    },
    /// The description omits the field, while the layers resolve to `resolved`.
    Missing {
        /// The value the saved layers resolve to.
        resolved: Setting,
    },
    /// The description sets a name the schema doesn't have.
    Unknown {
        /// The value in the saved description.
        saved: Setting,
    },
}

/// A warning the resolver emitted for one saved layer while checking a description.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerWarning {
    /// The layer's name, such as `"the workspace"` or `"chart 0 for BTCUSDT"`.
    pub layer: String,
    /// What the resolver skipped or dropped.
    pub kind: WarningKind,
}

impl fmt::Display for FieldDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            FieldDiffKind::Changed { saved, resolved } => write!(
                f,
                "`{}` is {}, layers resolve to {}",
                self.name,
                DisplaySetting(saved),
                DisplaySetting(resolved)
            ),
            FieldDiffKind::Missing { resolved } => write!(
                f,
                "`{}` is missing, layers resolve to {}",
                self.name,
                DisplaySetting(resolved)
            ),
            FieldDiffKind::Unknown { saved } => write!(
                f,
                "`{}` is {}, not in the schema",
                self.name,
                DisplaySetting(saved)
            ),
        }
    }
}

impl fmt::Display for DescriptionMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): ", self.node, self.kind)?;
        let mut sep = "";
        if self.saved_version != self.schema_version {
            write!(
                f,
                "settings version is {}, schema is at version {}",
                self.saved_version, self.schema_version
            )?;
            sep = "; ";
        }
        match &self.settings {
            SettingsDiff::Matches => Ok(()),
            SettingsDiff::Malformed(error) => {
                write!(f, "{sep}settings don't decode: {error}")
            }
            SettingsDiff::Fields(diffs) => {
                for diff in diffs {
                    write!(f, "{sep}{diff}")?;
                    sep = "; ";
                }
                Ok(())
            }
        }
    }
}

/// Checks each saved node's description against what its saved settings layers resolve to
/// (ADR 0062).
///
/// Nodes whose kind has a schema from `schema_of` are checked in the order of `saved.nodes`,
/// resolving each node's layers in ADR 0062's stack order and returning a
/// [`DescriptionMismatch`] for each node whose description differs. A loader that builds nodes
/// from descriptions alone, without the desktop host, calls this with the installed plugins'
/// schemas to warn about descriptions that drifted from their saved layers, such as a file
/// edited by hand or saved before a plugin upgraded its settings version. Nodes whose kind has
/// no schema (`schema_of` returns `None`), such as built-in nodes or uninstalled plugins, are
/// skipped.
///
/// Layers are looked up in `saved.layers` under ADR 0062's netstring keys from the bottom:
/// `defaults`, `workspace`, the owning `window`, the owning `chart`, the preset copy and the
/// `node`'s own layer. The preset has no variants. For a chart-owned node, the other scopes
/// check `all`, `timeframe`, `symbol`, and `both`
/// variants in that order for the chart's saved symbol and timeframe; window-owned and unowned
/// nodes check only `all`.
///
/// # Example
///
/// ```
/// use achart_abi::settings_schema::{StaticField, StaticGroup, StaticSettingsSchema, ToSchema};
/// use achart_core::{NodeDescription, NodeId, SavedGraph, SavedNode, Settings};
/// use achart_host::{SettingsCodec, check_saved_descriptions};
///
/// const SMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
///     "Inputs",
///     &[StaticField::int("period", "Period", 14, 1..=500, 1)],
/// )]);
/// let schema = SMA.to_schema();
///
/// // A hand-edited description sets period = 50 while no saved layer overrides the default 14.
/// let edited = Settings::new().with("period", 50_i64).encode()?;
/// let saved = SavedGraph {
///     nodes: vec![SavedNode {
///         id: NodeId::from_index(0),
///         description: NodeDescription {
///             kind: "achart.sma".into(),
///             settings: edited,
///             settings_version: 1,
///         },
///     }],
///     ..SavedGraph::default()
/// };
///
/// let warnings = check_saved_descriptions(&saved, |kind| (kind == "achart.sma").then_some(&schema));
/// assert_eq!(warnings.len(), 1);
/// assert_eq!(
///     warnings[0].to_string(),
///     "node 0 (achart.sma): `period` is 50, layers resolve to 14"
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use]
pub fn check_saved_descriptions<'a>(
    saved: &SavedGraph,
    mut schema_of: impl FnMut(&str) -> Option<&'a SettingsSchema>,
) -> Vec<DescriptionMismatch> {
    let mut mismatches = Vec::new();
    for node in &saved.nodes {
        let Some(schema) = schema_of(&node.description.kind) else {
            continue;
        };
        let entries = saved_layers(saved, node.id, &node.description.kind);
        let layers: Vec<Layer<'_>> = entries
            .iter()
            .map(|(name, layer)| Layer {
                name,
                version: layer.version,
                values: &layer.values,
            })
            .collect();
        if let Some(mismatch) = check_description(node, schema, &layers) {
            mismatches.push(mismatch);
        }
    }
    mismatches
}

/// Checks one saved node's description against what `layers`, ordered from the bottom, resolve
/// to under `schema` (ADR 0062).
///
/// Returns `None` when `node.description.settings_version` matches `schema.version` and the
/// decoded settings match every resolved field with no extra names. Otherwise returns a
/// [`DescriptionMismatch`] with the version difference, decode error or differing fields, and
/// any warnings the resolver emitted while reading `layers`.
///
/// Own-plugin tokens `{plugin/<kind>/<token>}` are validated against `node.description.kind`.
///
/// # Example
///
/// ```
/// use achart_abi::settings_schema::{StaticField, StaticGroup, StaticSettingsSchema, ToSchema};
/// use achart_core::{NodeDescription, NodeId, SavedNode, Settings};
/// use achart_host::{Layer, SettingsCodec, check_description};
///
/// const SMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
///     "Inputs",
///     &[StaticField::int("period", "Period", 14, 1..=500, 1)],
/// )]);
/// let schema = SMA.to_schema();
/// let layer_values = Settings::new().with("period", 21_i64).encode()?;
/// let node = SavedNode {
///     id: NodeId::from_index(0),
///     description: NodeDescription {
///         kind: "achart.sma".into(),
///         settings: layer_values.clone(),
///         settings_version: 1,
///     },
/// };
/// let layers = [Layer {
///     name: "the workspace",
///     version: 1,
///     values: &layer_values,
/// }];
///
/// assert_eq!(check_description(&node, &schema, &layers), None);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use]
pub fn check_description(
    node: &SavedNode,
    schema: &SettingsSchema,
    layers: &[Layer<'_>],
) -> Option<DescriptionMismatch> {
    let resolved = resolve_for(schema, layers, Some(&node.description.kind));
    let settings = diff_settings(schema, &node.description.settings, &resolved.settings);
    let version_matches = node.description.settings_version == schema.version;
    if version_matches && matches!(settings, SettingsDiff::Matches) {
        return None;
    }
    let layer_warnings = resolved
        .warnings
        .into_iter()
        .map(|warning| LayerWarning {
            layer: layers
                .get(warning.layer)
                .map_or_else(String::new, |layer| String::from(layer.name)),
            kind: warning.kind,
        })
        .collect();
    Some(DescriptionMismatch {
        node: node.id,
        kind: node.description.kind.clone(),
        saved_version: node.description.settings_version,
        schema_version: schema.version,
        settings,
        layer_warnings,
    })
}

/// Formats a [`Setting`] for human-readable mismatch messages.
struct DisplaySetting<'a>(&'a Setting);

impl fmt::Display for DisplaySetting<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Setting::Bool(value) => write!(f, "{value}"),
            Setting::Int(value) => write!(f, "{value}"),
            // `Debug` keeps a decimal point or exponent on finite whole-number floats so an
            // `Int(70)` vs `F64(70.0)` mismatch displays distinct values.
            Setting::F64(value) => write!(f, "{value:?}"),
            Setting::Str(value) => write!(f, "{value:?}"),
        }
    }
}

/// Compares encoded `saved_bytes` against `resolved`, reporting schema fields in schema order
/// and unknown names in byte order.
fn diff_settings(schema: &SettingsSchema, saved_bytes: &[u8], resolved: &Settings) -> SettingsDiff {
    let saved = match Settings::decode(saved_bytes) {
        Ok(saved) => saved,
        Err(error) => return SettingsDiff::Malformed(error),
    };
    let mut diffs = Vec::new();
    for field in schema.fields() {
        let Some(expected) = resolved.get(&field.name) else {
            continue;
        };
        match saved.get(&field.name) {
            None => diffs.push(FieldDiff {
                name: field.name.clone(),
                kind: FieldDiffKind::Missing {
                    resolved: expected.clone(),
                },
            }),
            Some(actual) if !same_setting(actual, expected) => diffs.push(FieldDiff {
                name: field.name.clone(),
                kind: FieldDiffKind::Changed {
                    saved: actual.clone(),
                    resolved: expected.clone(),
                },
            }),
            Some(_) => {}
        }
    }
    for (name, value) in saved.iter() {
        if resolved.get(name).is_none() {
            diffs.push(FieldDiff {
                name: String::from(name),
                kind: FieldDiffKind::Unknown {
                    saved: value.clone(),
                },
            });
        }
    }
    if diffs.is_empty() {
        SettingsDiff::Matches
    } else {
        SettingsDiff::Fields(diffs)
    }
}

/// Which preset a node follows. A user's file and a built-in can have the same name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresetId {
    /// A name in the plugin's schema.
    BuiltIn(String),
    /// The stem of a file in the plugin's presets folder.
    User(String),
}

impl PresetId {
    /// The part of a preset layer key shared by every choice for this node.
    #[must_use]
    pub fn prefix(plugin: &str, node: NodeId) -> Vec<u8> {
        let mut key = Vec::new();
        push_netstring(&mut key, plugin);
        push_netstring(&mut key, "preset");
        push_netstring(&mut key, &node.index().to_string());
        key
    }

    /// The key of the node's copy. Its values stay an ordinary settings map.
    #[must_use]
    pub fn key(&self, plugin: &str, node: NodeId) -> Vec<u8> {
        let mut key = Self::prefix(plugin, node);
        let (source, name) = match self {
            Self::BuiltIn(name) => ("builtin", name),
            Self::User(name) => ("user", name),
        };
        push_netstring(&mut key, source);
        push_netstring(&mut key, name);
        key
    }

    /// Reads a canonical preset layer key for this plugin and node.
    #[must_use]
    pub fn from_key(key: &[u8], plugin: &str, node: NodeId) -> Option<Self> {
        let suffix =
            core::str::from_utf8(key.strip_prefix(Self::prefix(plugin, node).as_slice())?).ok()?;
        let (source, part) = suffix.split_once(',')?;
        let (_, name) = part.strip_suffix(',')?.split_once(':')?;
        if !achart_abi::manifest::valid_id(name) {
            return None;
        }
        let id = match source {
            "7:builtin" => Self::BuiltIn(name.into()),
            "4:user" => Self::User(name.into()),
            _ => return None,
        };
        (id.key(plugin, node) == key).then_some(id)
    }
}

impl fmt::Display for PresetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BuiltIn(name) => write!(f, "built-in preset {name}"),
            Self::User(name) => write!(f, "preset {name}"),
        }
    }
}

/// Scope part of an ADR 0062 layer key, in bottom-to-top stack order.
#[derive(Clone, Copy)]
enum SavedScope {
    Defaults,
    Workspace,
    Window(WindowId),
    Chart(ChartId),
    Node(NodeId),
}

/// Variant part of an ADR 0062 layer key, in bottom-to-top stack order.
#[derive(Clone, Copy)]
enum SavedVariant<'a> {
    All,
    Timeframe(&'a str),
    Symbol(&'a str),
    Both { symbol: &'a str, timeframe: &'a str },
}

/// The saved layers that reach `node` of `plugin` in `saved`, from the bottom, each paired
/// with its human-readable name.
fn saved_layers<'a>(
    saved: &'a SavedGraph,
    node: NodeId,
    plugin: &str,
) -> Vec<(String, &'a SettingsLayer)> {
    if saved.layers.is_empty() {
        return Vec::new();
    }
    let owner = saved.owners.get(&node).copied();
    let mut scopes = Vec::with_capacity(5);
    scopes.push(SavedScope::Defaults);
    scopes.push(SavedScope::Workspace);
    let chart = match owner {
        Some(Owner::Chart(chart)) => {
            let state = saved.charts.get(&chart);
            if let Some(state) = state {
                scopes.push(SavedScope::Window(state.window));
            }
            scopes.push(SavedScope::Chart(chart));
            state
        }
        Some(Owner::Window(window)) => {
            scopes.push(SavedScope::Window(window));
            None
        }
        Some(Owner::Node(_)) | None => None,
    };
    scopes.push(SavedScope::Node(node));

    let mut variants = Vec::with_capacity(4);
    variants.push(SavedVariant::All);
    if let Some(state) = chart {
        variants.push(SavedVariant::Timeframe(&state.timeframe));
        variants.push(SavedVariant::Symbol(&state.symbol));
        variants.push(SavedVariant::Both {
            symbol: &state.symbol,
            timeframe: &state.timeframe,
        });
    }

    let mut found = Vec::new();
    for scope in scopes {
        if let SavedScope::Node(id) = scope {
            let prefix = PresetId::prefix(plugin, id);
            let preset = saved
                .layers
                .range(prefix.clone()..)
                .take_while(|(key, _)| key.starts_with(&prefix))
                .find_map(|(key, layer)| {
                    if layer.scope != achart_core::LayerScope::Node(id) {
                        return None;
                    }
                    PresetId::from_key(key, plugin, id).map(|name| (name.to_string(), layer))
                });
            found.extend(preset);
        }
        for &variant in &variants {
            let key = layer_key(plugin, scope, variant);
            if let Some(layer) = saved.layers.get(&key) {
                found.push((layer_name(scope, variant), layer));
            }
        }
    }
    found
}

/// ADR 0062 netstring key for one layer of `plugin`: plugin id, scope kind (and decimal id),
/// variant kind (and symbol / timeframe).
fn layer_key(plugin: &str, scope: SavedScope, variant: SavedVariant<'_>) -> Vec<u8> {
    let mut key = Vec::new();
    push_netstring(&mut key, plugin);
    match scope {
        SavedScope::Defaults => push_netstring(&mut key, "defaults"),
        SavedScope::Workspace => push_netstring(&mut key, "workspace"),
        SavedScope::Window(window) => {
            push_netstring(&mut key, "window");
            push_netstring(&mut key, &window.0.to_string());
        }
        SavedScope::Chart(chart) => {
            push_netstring(&mut key, "chart");
            push_netstring(&mut key, &chart.0.to_string());
        }
        SavedScope::Node(node) => {
            push_netstring(&mut key, "node");
            push_netstring(&mut key, &node.index().to_string());
        }
    }
    match variant {
        SavedVariant::All => push_netstring(&mut key, "all"),
        SavedVariant::Timeframe(timeframe) => {
            push_netstring(&mut key, "timeframe");
            push_netstring(&mut key, timeframe);
        }
        SavedVariant::Symbol(symbol) => {
            push_netstring(&mut key, "symbol");
            push_netstring(&mut key, symbol);
        }
        SavedVariant::Both { symbol, timeframe } => {
            push_netstring(&mut key, "both");
            push_netstring(&mut key, symbol);
            push_netstring(&mut key, timeframe);
        }
    }
    key
}

fn push_netstring(key: &mut Vec<u8>, part: &str) {
    key.extend_from_slice(part.len().to_string().as_bytes());
    key.push(b':');
    key.extend_from_slice(part.as_bytes());
    key.push(b',');
}

/// Human-readable layer name matching `achart-desktop`'s `LayerTarget` display.
fn layer_name(scope: SavedScope, variant: SavedVariant<'_>) -> String {
    let mut name = match scope {
        SavedScope::Defaults => String::from("your defaults"),
        SavedScope::Workspace => String::from("the workspace"),
        SavedScope::Window(window) => window.to_string(),
        SavedScope::Chart(chart) => chart.to_string(),
        SavedScope::Node(node) => node.to_string(),
    };
    match variant {
        SavedVariant::All => {}
        SavedVariant::Timeframe(timeframe) => {
            name.push_str(" at ");
            name.push_str(timeframe);
        }
        SavedVariant::Symbol(symbol) => {
            name.push_str(" for ");
            name.push_str(symbol);
        }
        SavedVariant::Both { symbol, timeframe } => {
            name.push_str(" for ");
            name.push_str(symbol);
            name.push_str(" at ");
            name.push_str(timeframe);
        }
    }
    name
}

#[cfg(test)]
mod tests;
