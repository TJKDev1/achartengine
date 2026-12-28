//! Each node's and series' settings stack, resolved from the graph's settings layers, and the
//! edits that change what a stack resolves to (ADR 0062, ADR 0065).
//!
//! For a node of plugin P owned by chart C in window W, the stack is, from the bottom: P's
//! defaults, the workspace's copy of your defaults for P, the workspace's values for P, W's, C's,
//! the preset the node follows and the node's own. Each layer except the base and preset has
//! variants for C's timeframe, its symbol and both, just above it in that order, but none for a
//! symbol or timeframe C doesn't have. A node owned by a window skips C and every variant, and
//! one with no owner skips W too. A series resolves the same way by its owner:
//! [`LayerScope::owner_chain`] gives the chain for both.
//!
//! A node's own layer holds the values the rest of its stack doesn't give it, so an edit of
//! another layer keeps them. A node the graph holds no own layer for, as one just added or one
//! without a schema at open, reads one made from its description: the values
//! that differ from what the rest of its stack, its own symbol and timeframe layers included,
//! resolves to. The first edit that reaches the node writes that layer in the edit's group.
//! A replace that those own variants would override is refused, so a description always holds
//! what its stack resolves to.
//!
//! An edit that changes what a stack resolves to builds the nodes whose bytes change first,
//! and then makes the edit, the replaces and the series edits in one undo group. From the build
//! to its replace, each such node has two plugin instances, each with its own memory: the
//! old one, still in the graph, and the new one. The replace drops the old one.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{
    ChartError, ChartId, ChartState, Graph, LayerError, LayerScope, Node, NodeDescription,
    NodeError, NodeFactory, NodeId, Owner, OwnerError, ReplaceError, Schema, Series, SeriesError,
    SeriesId, SettingsLayer, WindowId,
};
use achart_host::settings_schema::{SettingsSchema, same_setting};
use achart_host::{
    Layer, LayerValues, MAX_LAYER_BYTES, PresetId, Resolved, SettingsForm, Source, View,
    resolve_for,
};
use achart_workspace::share::DefaultsVariant;

use super::factory::{Linked, node_error};
use super::{Host, SeriesKind};
use crate::{DesktopError, SavedDefaults};

/// A layer of a settings stack: whose values it holds, for which plugin,
/// and for which of a chart's symbols and timeframes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerTarget {
    /// The plugin, or the kind of the series, whose settings the layer holds.
    pub plugin: String,
    /// Whose values they are.
    pub scope: TargetScope,
    /// For which symbols and timeframes.
    pub variant: Variant,
}

/// Whose values a [`LayerTarget`] holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetScope {
    /// The workspace's copy of your defaults for the plugin.
    Defaults,
    /// The workspace's values for every node of the plugin.
    Workspace,
    /// A window's values for every node of the plugin it or its charts own.
    Window(WindowId),
    /// A chart's values for every node of the plugin it owns.
    Chart(ChartId),
    /// The node's copy of a preset, with no variants.
    Preset(NodeId, Box<PresetId>),
    /// A node's own values.
    Node(NodeId),
    /// A series' own values.
    Series(SeriesId),
}

/// For which of a chart's symbols and timeframes a [`LayerTarget`] holds values. The host
/// compares the strings exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Every symbol and timeframe.
    All,
    /// One timeframe, such as `1h`.
    Timeframe(String),
    /// One symbol, such as `BTCUSDT`.
    Symbol(String),
    /// One symbol at one timeframe.
    Both {
        /// The symbol.
        symbol: String,
        /// The timeframe.
        timeframe: String,
    },
}

impl Variant {
    /// This variant as the preferences file and a share file name it, or `None` for every
    /// symbol and timeframe, which their sections hold without a variant.
    pub(crate) fn file_variant(&self) -> Option<DefaultsVariant> {
        match self {
            Self::All => None,
            Self::Timeframe(timeframe) => Some(DefaultsVariant::Timeframe(timeframe.clone())),
            Self::Symbol(symbol) => Some(DefaultsVariant::Symbol(symbol.clone())),
            Self::Both { symbol, timeframe } => Some(DefaultsVariant::Both {
                symbol: symbol.clone(),
                timeframe: timeframe.clone(),
            }),
        }
    }
}

impl From<&DefaultsVariant> for Variant {
    /// The variant a share file or the preferences file names (ADR 0062).
    fn from(variant: &DefaultsVariant) -> Self {
        match variant {
            DefaultsVariant::Timeframe(timeframe) => Self::Timeframe(timeframe.clone()),
            DefaultsVariant::Symbol(symbol) => Self::Symbol(symbol.clone()),
            DefaultsVariant::Both { symbol, timeframe } => Self::Both {
                symbol: symbol.clone(),
                timeframe: timeframe.clone(),
            },
        }
    }
}

/// The variants for what `chart` shows, from the broadest. A chart with no symbol or no timeframe,
/// such as one of a plugin's sample data, has none for the part it lacks.
fn variants_of(chart: &ChartState) -> Vec<Variant> {
    let ChartState {
        symbol, timeframe, ..
    } = chart;
    let mut variants = vec![Variant::All];
    if !timeframe.is_empty() {
        variants.push(Variant::Timeframe(timeframe.clone()));
    }
    if !symbol.is_empty() {
        variants.push(Variant::Symbol(symbol.clone()));
    }
    if !symbol.is_empty() && !timeframe.is_empty() {
        variants.push(Variant::Both {
            symbol: symbol.clone(),
            timeframe: timeframe.clone(),
        });
    }
    variants
}

/// A node or a series, whose settings resolve from a stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subject {
    /// A node.
    Node(NodeId),
    /// A series (ADR 0065).
    Series(SeriesId),
}

/// Why the host couldn't resolve a stack or make an edit of one.
#[derive(Clone, Debug, PartialEq)]
pub enum StackError {
    /// The graph has no such node or series.
    NoSuchSubject(Subject),
    /// No plugin with this id is loaded, or it has no settings schema, so its nodes and series
    /// have no stack.
    NoSchema(String),
    /// The layer is scoped to a node or series of another plugin.
    WrongPlugin(LayerTarget),
    /// The form's target isn't in the subject's stack.
    NotInStack(LayerTarget),
    /// The values take more than [`MAX_LAYER_BYTES`], which the resolver wouldn't read.
    TooLarge {
        /// How many bytes they take.
        len: usize,
    },
    /// The values hold more than MessagePack can encode, such as a string of 4 GiB.
    Unencodable,
    /// A preset copy, or an unreadable or newer layer whose values would be lost.
    Unwritable(LayerTarget),
    /// A replace sets `field` to a value that the subject's own layer for a symbol or
    /// timeframe overrides, so the node would run with settings its stack doesn't resolve to.
    /// Edit or remove that layer first.
    Overridden {
        /// The field.
        field: String,
        /// The own layer that sets it.
        target: LayerTarget,
    },
    /// The graph refused the layer edit.
    Layer(LayerError),
    /// The graph refused the chart edit.
    Chart(ChartError),
    /// The graph refused the owner edit.
    Owner(OwnerError),
    /// A node whose settings the edit changes didn't build, so the host made no edit.
    Build {
        /// The node.
        node: NodeId,
        /// What its plugin reported.
        error: NodeError,
    },
    /// The graph refused a replace inside the edit's group. The host builds every node before
    /// it edits, so this is a bug; the group keeps what was made, and one undo takes it back.
    Replace(ReplaceError),
    /// The graph refused a series edit inside the edit's group, as for
    /// [`Replace`](Self::Replace).
    Series(SeriesError),
}

impl fmt::Display for StackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchSubject(Subject::Node(node)) => write!(f, "the graph has no {node}"),
            Self::NoSuchSubject(Subject::Series(series)) => write!(f, "the graph has no {series}"),
            Self::NoSchema(plugin) => write!(f, "`{plugin}` has no settings schema loaded"),
            Self::WrongPlugin(target) => write!(f, "{target} is of another plugin"),
            Self::NotInStack(target) => write!(f, "{target} doesn't reach it"),
            Self::TooLarge { len } => write!(
                f,
                "the values take {len} bytes, more than {MAX_LAYER_BYTES}"
            ),
            Self::Unencodable => write!(f, "the values are too large to encode"),
            Self::Unwritable(target) if matches!(target.scope, TargetScope::Preset(..)) => {
                write!(f, "the saved copy of {target} is read-only")
            }
            Self::Unwritable(target) => write!(
                f,
                "{target} is from a newer version or doesn't read, so an edit would lose it"
            ),
            Self::Overridden { field, target } => {
                write!(f, "{target} overrides `{field}`, which the replace sets")
            }
            Self::Layer(error) => write!(f, "{error}"),
            Self::Chart(error) => write!(f, "{error}"),
            Self::Owner(error) => write!(f, "{error}"),
            Self::Build { node, error } => write!(f, "{node} didn't build: {error}"),
            Self::Replace(error) => write!(f, "{error}"),
            Self::Series(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for StackError {}

impl From<StackError> for DesktopError {
    fn from(error: StackError) -> Self {
        Self::Settings(error)
    }
}

impl LayerTarget {
    pub(crate) fn migration_drops_values(
        &self,
        schema: &SettingsSchema,
        layer: &SettingsLayer,
    ) -> bool {
        self.resolve_layer(schema, layer)
            .warnings
            .iter()
            .any(|warning| matches!(warning.kind, achart_host::WarningKind::Dropped(_)))
    }

    /// Defaults copies and workspace settings share a graph scope.
    pub(crate) fn from_key(key: &[u8], scope: LayerScope) -> Option<Self> {
        reset::target_in(key, target_scope(scope)).or_else(|| {
            if scope == LayerScope::Workspace {
                reset::target_in(key, TargetScope::Defaults)
            } else {
                None
            }
        })
    }

    fn resolve_layer(&self, schema: &SettingsSchema, layer: &SettingsLayer) -> Resolved {
        resolve_for(
            schema,
            &[Layer {
                name: "",
                version: layer.version,
                values: &layer.values,
            }],
            Some(&self.plugin),
        )
    }

    /// The key the graph keeps the layer under, which a workspace saves. Each part is a
    /// netstring (`<length>:<bytes>,`), so no symbol or timeframe can make two targets share a
    /// key: the plugin, the scope's kind (`defaults`, `workspace`, `window`, `chart`, `node`
    /// or `series`), the id of a window, chart, node or series in decimal, then the variant's
    /// kind (`all`, `timeframe`, `symbol` or `both`) and its symbol and timeframe. A preset
    /// instead uses [`PresetId::key`], with its source and name after the node number.
    pub(crate) fn key(&self) -> Vec<u8> {
        let (scope, id) = match self.scope {
            TargetScope::Defaults => ("defaults", None),
            TargetScope::Workspace => ("workspace", None),
            TargetScope::Window(window) => ("window", Some(window.0.to_string())),
            TargetScope::Chart(chart) => ("chart", Some(chart.0.to_string())),
            TargetScope::Preset(node, ref id) => return id.key(&self.plugin, node),
            TargetScope::Node(node) => ("node", Some(node.index().to_string())),
            TargetScope::Series(series) => ("series", Some(series.0.to_string())),
        };
        let mut key = Vec::new();
        push_part(&mut key, &self.plugin);
        push_part(&mut key, scope);
        if let Some(id) = id {
            push_part(&mut key, &id);
        }
        match &self.variant {
            Variant::All => push_part(&mut key, "all"),
            Variant::Timeframe(timeframe) => {
                push_part(&mut key, "timeframe");
                push_part(&mut key, timeframe);
            }
            Variant::Symbol(symbol) => {
                push_part(&mut key, "symbol");
                push_part(&mut key, symbol);
            }
            Variant::Both { symbol, timeframe } => {
                push_part(&mut key, "both");
                push_part(&mut key, symbol);
                push_part(&mut key, timeframe);
            }
        }
        key
    }

    /// The scope the graph keeps the layer under, which removing a chart, a window, a node or
    /// a series takes. Your defaults' copy is the workspace's.
    pub(crate) fn graph_scope(&self) -> LayerScope {
        match self.scope {
            TargetScope::Defaults | TargetScope::Workspace => LayerScope::Workspace,
            TargetScope::Window(window) => LayerScope::Window(window),
            TargetScope::Chart(chart) => LayerScope::Chart(chart),
            TargetScope::Preset(node, _) | TargetScope::Node(node) => LayerScope::Node(node),
            TargetScope::Series(series) => LayerScope::Series(series),
        }
    }
}

impl fmt::Display for LayerTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.scope {
            TargetScope::Defaults => write!(f, "your defaults")?,
            TargetScope::Workspace => write!(f, "the workspace")?,
            TargetScope::Window(window) => write!(f, "{window}")?,
            TargetScope::Chart(chart) => write!(f, "{chart}")?,
            TargetScope::Preset(_, ref id) => write!(f, "{id}")?,
            TargetScope::Node(node) => write!(f, "{node}")?,
            TargetScope::Series(series) => write!(f, "{series}")?,
        }
        match &self.variant {
            Variant::All => Ok(()),
            Variant::Timeframe(timeframe) => write!(f, " at {timeframe}"),
            Variant::Symbol(symbol) => write!(f, " for {symbol}"),
            Variant::Both { symbol, timeframe } => write!(f, " for {symbol} at {timeframe}"),
        }
    }
}

/// What an edit changes in what the stacks read, so the host can resolve them as if it were
/// made before making it.
#[derive(Default)]
struct Pending {
    /// Each layer the edit sets, or removes with `None`.
    layers: BTreeMap<Vec<u8>, Option<SettingsLayer>>,
    /// Each chart's symbol, timeframe and window after the edit.
    charts: BTreeMap<ChartId, ChartState>,
    /// Each node's or series' owner after the edit.
    owners: BTreeMap<Subject, Option<Owner>>,
}

impl Pending {
    fn with_copy(copy: &[(Vec<u8>, SettingsLayer)]) -> Self {
        let mut pending = Self::default();
        for (key, layer) in copy {
            pending.layers.insert(key.clone(), Some(layer.clone()));
        }
        pending
    }
}

/// A node an edit replaces, built from its new description.
struct Rebuilt {
    node: NodeId,
    description: NodeDescription,
    built: Box<dyn Node>,
    linked: Linked,
}

/// What an edit makes besides itself: the settings layers it seeds and the
/// nodes and series whose settings it changes.
#[derive(Default)]
struct Plan {
    seeds: Vec<(Vec<u8>, SettingsLayer)>,
    nodes: Vec<Rebuilt>,
    series: Vec<(SeriesId, Series)>,
}

/// The own layer that gives a subject the settings it has.
enum Own {
    /// None: the plugin has no settings schema, or the settings don't decode.
    Nothing,
    /// The rest of the stack resolves to the settings, so the own layer is empty.
    Empty,
    /// The values the rest of the stack doesn't give, encoded for this settings version.
    Values { version: u32, values: Vec<u8> },
}

impl Host {
    /// The layers `subject`'s settings resolve from, from the bottom, above the plugin's
    /// defaults. A form offers each as a target. The ones the graph doesn't hold resolve as
    /// empty.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSuchSubject`] if the graph has no such node or series.
    pub fn settings_stack(&self, subject: Subject) -> Result<Vec<LayerTarget>, StackError> {
        let (kind, owner) = self.subject_of(subject, &Pending::default())?;
        Ok(self.stack_of(&kind, owner, Some(subject), &Pending::default()))
    }

    /// `subject`'s settings resolved from its stack, with where each value came from.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSuchSubject`] if the graph has no such node or series, and
    /// [`StackError::NoSchema`] if its plugin has no settings schema.
    pub fn resolve_settings(&self, subject: Subject) -> Result<Resolved, StackError> {
        let (kind, owner) = self.subject_of(subject, &Pending::default())?;
        let schema = self.schema_of(&kind)?;
        let stack = self.stack_of(&kind, owner, Some(subject), &Pending::default());
        self.resolve_stack(schema, &stack, &Pending::default(), true)
    }

    /// The form for `target`, one layer of `subject`'s stack, in `view`, for the shell's call
    /// that opens a settings form (ADR 0064). `input` is as for [`SettingsForm::new`].
    ///
    /// # Errors
    ///
    /// As [`resolve_settings`](Self::resolve_settings), and [`StackError::NotInStack`] if
    /// `target` isn't in the stack. A preset copy is read-only and returns
    /// [`StackError::Unwritable`].
    pub fn settings_form<'a>(
        &'a self,
        subject: Subject,
        target: &LayerTarget,
        view: View,
        input: Option<&'a Schema>,
    ) -> Result<SettingsForm<'a>, StackError> {
        let (kind, owner) = self.subject_of(subject, &Pending::default())?;
        let schema = self.schema_of(&kind)?;
        let stack = self.stack_of(&kind, owner, Some(subject), &Pending::default());
        let index = stack
            .iter()
            .position(|layer| layer == target)
            .ok_or_else(|| StackError::NotInStack(target.clone()))?;
        if matches!(target.scope, TargetScope::Preset(..)) {
            return Err(StackError::Unwritable(target.clone()));
        }
        let resolved = self.resolve_stack(schema, &stack, &Pending::default(), true)?;
        Ok(SettingsForm::for_layer(
            schema, &resolved, index, view, input,
        ))
    }

    /// `target`'s values as the resolver reads them, or `None` if the layer is empty. A
    /// node's or series' own layer that the graph doesn't hold yet reads as the one its
    /// description gives.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSchema`] if the plugin has no settings schema, [`StackError::Layer`] if
    /// the graph has no such chart, window, node or series, and [`StackError::WrongPlugin`] if
    /// the target is a node or series of another plugin.
    pub fn settings_layer(&self, target: &LayerTarget) -> Result<Option<LayerValues>, StackError> {
        let schema = self.schema_of(&target.plugin)?;
        self.check_target(target)?;
        Ok(self.layer_values(schema, target))
    }

    /// Adds a node of `plugin` owned by `owner`, built from what its stack resolves to, and
    /// returns its id. If it's the workspace's first node of the plugin, the workspace copies
    /// `your_defaults` first and the node resolves over the copy (ADR 0062). The copy and the
    /// add, with its owner, are one undo step.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSchema`] if the plugin has no settings schema, [`StackError::Owner`] if
    /// the graph has no such chart or window, [`StackError::TooLarge`] if a layer of your
    /// defaults is larger than [`MAX_LAYER_BYTES`], and [`DesktopError::Node`] or
    /// [`DesktopError::Plugin`] if the node doesn't start.
    pub fn add_resolved(
        &mut self,
        plugin: &str,
        owner: Option<Owner>,
        your_defaults: YourDefaults<'_>,
    ) -> Result<NodeId, DesktopError> {
        let schema = self.schema_of(plugin)?;
        let copy = self.defaults_copy(plugin, your_defaults)?;
        let pending = Pending::with_copy(&copy);
        let stack = self.stack_of(plugin, owner, None, &pending);
        let resolved = self.resolve_stack(schema, &stack, &pending, false)?;
        let description = NodeDescription {
            kind: plugin.to_owned(),
            settings: encoded(&resolved.settings)?,
            settings_version: schema.version,
        };
        let node = self.add_started(description, owner, copy)?;
        self.note_fresh_node(node);
        Ok(node)
    }

    /// Adds `series` with the settings its stack resolves to in place of its own, and returns
    /// its id. On first use it copies the kind's defaults from the host's preferences.
    ///
    /// # Errors
    ///
    /// As [`add_resolved_series_with_defaults`](Self::add_resolved_series_with_defaults).
    pub fn add_resolved_series(&mut self, series: Series) -> Result<SeriesId, StackError> {
        let saved = self.saved_defaults(&series.kind);
        self.add_resolved_series_with_defaults(series, saved.as_your_defaults())
    }

    /// Adds a series resolved over the workspace's copy of the kind's defaults.
    ///
    /// The first add copies `defaults`, including variants, in the series' undo step.
    /// A workspace with any copy layer, node or series of the kind keeps its copy.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSchema`] if the kind has no schema, [`StackError::TooLarge`] if a
    /// layer is too large, [`StackError::Unencodable`] if the settings don't encode, or
    /// [`StackError::Series`] if the graph refuses the series.
    pub fn add_resolved_series_with_defaults(
        &mut self,
        series: Series,
        defaults: YourDefaults<'_>,
    ) -> Result<SeriesId, StackError> {
        let schema = self.schema_of(&series.kind)?;
        let copy = self.defaults_copy(&series.kind, defaults)?;
        let pending = Pending::with_copy(&copy);
        let stack = self.stack_of(&series.kind, series.owner, None, &pending);
        let resolved = self.resolve_stack(schema, &stack, &pending, false)?;
        let series = Series {
            settings_version: Some(schema.version),
            settings: encoded(&resolved.settings)?,
            ..series
        };
        // Add first so a refused series leaves the copy and the redo history alone.
        let plan = Plan {
            seeds: copy,
            ..Plan::default()
        };
        self.apply(plan, |graph| {
            graph.add_series(series).map_err(StackError::Series)
        })
    }

    /// The settings `series`, whose id is `id`, would have as a series of `kind`: what `kind`'s
    /// stack resolves to for its owner, plus the values of its own layer for every symbol and
    /// timeframe that `kind`'s schema has a field for and that fit it. Its other values are
    /// dropped. A kind with no settings schema gets no settings.
    ///
    /// # Errors
    ///
    /// [`StackError::Unencodable`] if the settings don't encode.
    pub(in crate::host) fn settings_as_kind(
        &self,
        id: SeriesId,
        series: &Series,
        kind: &str,
    ) -> Result<(Vec<u8>, Option<u32>), StackError> {
        let Ok(schema) = self.schema_of(kind) else {
            return Ok((encoded(&Settings::new())?, None));
        };
        let subject = Some(Subject::Series(id));
        let own = match self.own_layer(&series.kind, series.owner, subject, &series.settings)? {
            Own::Values { values, .. } => Settings::decode(&values).unwrap_or_default(),
            Own::Empty | Own::Nothing => Settings::new(),
        };
        let pending = Pending::default();
        let stack = self.stack_of(kind, series.owner, None, &pending);
        let resolved = self.resolve_over(schema, &stack, &pending, &encoded(&own)?)?;
        Ok((encoded(&resolved.settings)?, Some(schema.version)))
    }

    /// Sets `target`'s values, or removes the layer if `values` is empty, and replaces every
    /// node and sets every series whose settings that changes, in one undo group. A value
    /// that doesn't fit its field stays in the layer and is skipped.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSchema`] if the plugin has no settings schema, [`StackError::Layer`] if
    /// the graph has no such chart, window, node or series, [`StackError::WrongPlugin`] if the
    /// target is a node or series of another plugin, [`StackError::Unwritable`] if the layer
    /// is a preset copy or holds values the host can't read, [`StackError::TooLarge`] if the
    /// values take more than [`MAX_LAYER_BYTES`], and [`StackError::Build`] if a node doesn't
    /// build with its new settings. The host then makes no edit.
    pub fn set_settings_layer(
        &mut self,
        target: &LayerTarget,
        values: &Settings,
    ) -> Result<(), StackError> {
        self.write_layer(target, values, false)
    }

    fn write_layer(
        &mut self,
        target: &LayerTarget,
        values: &Settings,
        field_edit: bool,
    ) -> Result<(), StackError> {
        let schema = self.schema_of(&target.plugin)?;
        self.check_target(target)?;
        if matches!(target.scope, TargetScope::Preset(..)) {
            return Err(StackError::Unwritable(target.clone()));
        }
        let layer = match layer_bytes(values)? {
            // A field reset can leave no values after migration. Keep the new version
            // so a save can tell this from an explicit deletion of the whole layer.
            None if field_edit
                && self
                    .workspace_file
                    .saved_layer(&target.key())
                    .is_some_and(|old| target.migration_drops_values(schema, old)) =>
            {
                Some(SettingsLayer {
                    scope: target.graph_scope(),
                    version: schema.version,
                    values: encoded(values)?,
                })
            }
            None => None,
            Some(bytes) => {
                if let Some(LayerValues::Newer(_) | LayerValues::Unreadable) =
                    self.layer_values(schema, target)
                {
                    return Err(StackError::Unwritable(target.clone()));
                }
                Some(SettingsLayer {
                    scope: target.graph_scope(),
                    version: schema.version,
                    values: bytes,
                })
            }
        };
        let key = target.key();
        let mut pending = Pending::default();
        pending.layers.insert(key.clone(), layer.clone());
        let plan = self.plan(pending, self.reached(target))?;
        self.apply(plan, |graph| {
            if let Some(layer) = layer {
                graph.set_layer(key, layer).map_err(StackError::Layer)
            } else {
                let _removed = graph.remove_layer(&key);
                Ok(())
            }
        })
    }

    /// Sets `field` in `target` to `value`, or takes it out with `None` so the layers below
    /// give it, as [`set_settings_layer`](Self::set_settings_layer) sets the whole layer.
    ///
    /// # Errors
    ///
    /// As [`set_settings_layer`](Self::set_settings_layer).
    pub fn set_layer_value(
        &mut self,
        target: &LayerTarget,
        field: &str,
        value: Option<Setting>,
    ) -> Result<(), StackError> {
        let schema = self.schema_of(&target.plugin)?;
        self.check_target(target)?;
        let current = match self.layer_values(schema, target) {
            None => Settings::new(),
            Some(LayerValues::Applied(values)) => values,
            Some(LayerValues::Newer(_) | LayerValues::Unreadable) => {
                return Err(StackError::Unwritable(target.clone()));
            }
        };
        let values = match value {
            Some(value) => current.with(field, value),
            None => current
                .iter()
                .filter(|(name, _)| *name != field)
                .fold(Settings::new(), |values, (name, value)| {
                    values.with(name, value.clone())
                }),
        };
        self.write_layer(target, &values, true)
    }

    /// Shows `symbol` on `chart`, and replaces every node and sets every series the chart owns
    /// whose settings that changes, in one undo group.
    ///
    /// # Errors
    ///
    /// [`StackError::Chart`] if there is no such chart, and [`StackError::Build`] as for
    /// [`set_settings_layer`](Self::set_settings_layer).
    pub fn set_chart_symbol(&mut self, chart: ChartId, symbol: String) -> Result<(), StackError> {
        let state = self.chart_state(chart)?;
        let changed = ChartState {
            symbol: symbol.clone(),
            ..state
        };
        self.edit_chart(chart, changed, |graph| {
            graph
                .set_chart_symbol(chart, symbol)
                .map_err(StackError::Chart)
        })
    }

    /// Names `chart` by `timeframe`, as [`set_chart_symbol`](Self::set_chart_symbol) shows a
    /// symbol. Its source keeps the bars it has: [`Windows::set_timeframe`] loads others.
    ///
    /// [`Windows::set_timeframe`]: crate::Windows::set_timeframe
    ///
    /// # Errors
    ///
    /// As [`set_chart_symbol`](Self::set_chart_symbol).
    pub fn set_chart_timeframe(
        &mut self,
        chart: ChartId,
        timeframe: String,
    ) -> Result<(), StackError> {
        let state = self.chart_state(chart)?;
        let changed = ChartState {
            timeframe: timeframe.clone(),
            ..state
        };
        self.edit_chart(chart, changed, |graph| {
            graph
                .set_chart_timeframe(chart, timeframe)
                .map_err(StackError::Chart)
        })
    }

    /// Moves `chart` to `window`, and replaces every node and sets every series the chart owns
    /// whose settings the other window's layers change, in one undo group. The window the
    /// chart leaves closes in the same group if it holds no other chart, node or series
    /// (ADR 0062).
    ///
    /// # Errors
    ///
    /// [`StackError::Chart`] if there is no such chart or window, and [`StackError::Build`] as
    /// for [`set_settings_layer`](Self::set_settings_layer).
    pub fn move_chart(&mut self, chart: ChartId, window: WindowId) -> Result<(), StackError> {
        let state = self.chart_state(chart)?;
        if !self.graph.has_window(window) {
            return Err(StackError::Chart(ChartError::NoSuchWindow(window)));
        }
        let left = state.window;
        let closes = left != window && self.is_empty_without(left, chart);
        let changed = ChartState { window, ..state };
        self.edit_chart(chart, changed, |graph| {
            graph.move_chart(chart, window).map_err(StackError::Chart)?;
            if closes {
                let _closed = graph.remove_window(left);
            }
            Ok(())
        })
    }

    /// Gives `subject` the owner `owner`, as when a panel moves to another window, and
    /// replaces the node or sets the series if that changes its settings, in one undo group.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSuchSubject`] if there is no such node or series,
    /// [`StackError::Owner`] if there is no such chart or window, and [`StackError::Build`] as
    /// for [`set_settings_layer`](Self::set_settings_layer).
    pub fn set_owner(&mut self, subject: Subject, owner: Option<Owner>) -> Result<(), StackError> {
        if self.settings_of(subject).is_none() {
            return Err(StackError::NoSuchSubject(subject));
        }
        if let Some(owner) = owner
            && !self.has_owner(owner)
        {
            return Err(StackError::Owner(OwnerError::NoSuchOwner(owner)));
        }
        let mut pending = Pending::default();
        pending.owners.insert(subject, owner);
        let plan = self.plan(pending, vec![subject])?;
        match subject {
            Subject::Node(node) => self.apply(plan, |graph| {
                graph.set_owner(node, owner).map_err(StackError::Owner)
            }),
            Subject::Series(id) => self.apply(plan, |graph| {
                let series = graph
                    .series(id)
                    .cloned()
                    .ok_or(StackError::NoSuchSubject(subject))?;
                graph
                    .set_series(id, Series { owner, ..series })
                    .map_err(StackError::Series)
            }),
        }
    }

    /// Starts a node from `description` and adds it, owned by `owner`. `copy` holds the layers
    /// of the workspace's copy of your defaults, empty if this add takes none; the layers and
    /// the node are one undo step. The node gets no own layer: it reads the one its description
    /// gives until an edit reaches it and writes that layer, so a workspace that never edits a
    /// layer has none to save.
    ///
    /// It says nothing about where the settings come from: a caller that made them for this node
    /// calls [`note_fresh_node`](Self::note_fresh_node).
    pub(super) fn add_started(
        &mut self,
        description: NodeDescription,
        owner: Option<Owner>,
        copy: Vec<(Vec<u8>, SettingsLayer)>,
    ) -> Result<NodeId, DesktopError> {
        if let Some(owner) = owner
            && !self.has_owner(owner)
        {
            return Err(StackError::Owner(OwnerError::NoSuchOwner(owner)).into());
        }
        let (node, linked) = self.start(&description, None)?;
        self.graph.begin_group();
        let added = copy
            .into_iter()
            .try_for_each(|(key, layer)| self.graph.set_layer(key, layer))
            .map_err(StackError::Layer)
            .and_then(|()| match owner {
                Some(owner) => self
                    .graph
                    .add_owned(node, description, owner)
                    .map_err(StackError::Owner),
                None => Ok(self.graph.add_node(node, description)),
            });
        let id = match added {
            Ok(id) => {
                self.graph.end_group();
                id
            }
            Err(error) => {
                // `set_layer` takes the copy's layers and the owner is checked above, so this
                // isn't reached. Taking back layers and an add builds no node, so it can't
                // fail; if it did, the edits would stay as one step to undo.
                let _taken_back = self.with_factory(|graph, factory| graph.abandon_group(factory));
                return Err(error.into());
            }
        };
        self.links.keep(vec![(id, linked)]);
        Ok(id)
    }

    /// Puts a node built from `description` in `node`'s place. If the graph holds the node's
    /// own layer, it then holds the values the rest of the stack doesn't give, in one undo
    /// group with the replace; otherwise the node reads the one its new description gives.
    /// A replace that the node's own symbol or timeframe layers would override is refused, so
    /// the description stays what the stack resolves to (ADR 0062).
    pub(super) fn replace_own(
        &mut self,
        node: NodeId,
        description: NodeDescription,
    ) -> Result<(), StackError> {
        if self.graph.description(node).is_none() {
            return Err(StackError::Replace(ReplaceError::NoSuchNode { node }));
        }
        let subject = Subject::Node(node);
        let target = own_target(description.kind.clone(), subject);
        let key = target.key();
        let held = self.graph.layer(&key).is_some();
        let owner = self.graph.owner(node);
        let own = self.own_layer(
            &description.kind,
            owner,
            Some(subject),
            &description.settings,
        )?;
        if held
            && let Ok(schema) = self.schema_of(&description.kind)
            && let Some(LayerValues::Newer(_) | LayerValues::Unreadable) =
                self.layer_values(schema, &target)
        {
            return Err(StackError::Unwritable(target));
        }
        self.check_not_overridden(node, &own, &description)?;
        self.graph.begin_group();
        let made = self
            .with_factory(|graph, factory| graph.replace(node, description, factory))
            .map_err(StackError::Replace)
            .and_then(|()| match own {
                Own::Values { version, values } if held => {
                    let layer = SettingsLayer {
                        scope: LayerScope::Node(node),
                        version,
                        values,
                    };
                    self.graph.set_layer(key, layer).map_err(StackError::Layer)
                }
                // Removing a layer the graph doesn't hold changes nothing and records nothing.
                Own::Empty => {
                    let _removed = self.graph.remove_layer(&key);
                    Ok(())
                }
                Own::Values { .. } | Own::Nothing => Ok(()),
            });
        self.graph.end_group();
        made
    }

    /// Refuses a replace of `node` with `description` if, with `own` as its own layer, a field
    /// would resolve to another value than the description's: one of the subject's own
    /// variants, the only layers above it, sets the field.
    fn check_not_overridden(
        &self,
        node: NodeId,
        own: &Own,
        description: &NodeDescription,
    ) -> Result<(), StackError> {
        let Ok(schema) = self.schema_of(&description.kind) else {
            return Ok(());
        };
        let subject = Subject::Node(node);
        let target = own_target(description.kind.clone(), subject);
        let Ok(settings) = Settings::decode(&description.settings) else {
            return Ok(());
        };
        let layer = match own {
            Own::Values { version, values } => Some(SettingsLayer {
                scope: target.graph_scope(),
                version: *version,
                values: values.clone(),
            }),
            Own::Empty | Own::Nothing => None,
        };
        let mut pending = Pending::default();
        pending.layers.insert(target.key(), layer);
        let owner = self.graph.owner(node);
        let stack = self.stack_of(&description.kind, owner, Some(subject), &pending);
        let resolved = self.resolve_stack(schema, &stack, &pending, false)?;
        for (field, value) in settings.iter() {
            let held = resolved
                .settings
                .get(field)
                .is_none_or(|resolved| same_setting(resolved, value));
            if held {
                continue;
            }
            if let Source::Layer(index) = resolved.source(field)
                && let Some(over) = stack.get(index)
            {
                return Err(StackError::Overridden {
                    field: field.to_owned(),
                    target: over.clone(),
                });
            }
        }
        Ok(())
    }

    fn edit_chart(
        &mut self,
        chart: ChartId,
        changed: ChartState,
        edit: impl FnOnce(&mut Graph) -> Result<(), StackError>,
    ) -> Result<(), StackError> {
        let mut pending = Pending::default();
        pending.charts.insert(chart, changed);
        let plan = self.plan(pending, self.owned_by_chart(chart))?;
        self.apply(plan, edit)
    }

    fn chart_state(&self, chart: ChartId) -> Result<ChartState, StackError> {
        self.graph
            .chart(chart)
            .cloned()
            .ok_or(StackError::Chart(ChartError::NoSuchChart(chart)))
    }

    fn has_owner(&self, owner: Owner) -> bool {
        match owner {
            Owner::Chart(chart) => self.graph.chart(chart).is_some(),
            Owner::Window(window) => self.graph.has_window(window),
            Owner::Node(node) => self.graph.description(node).is_some(),
        }
    }

    /// Whether `window` holds no chart but `chart`, and no node or series.
    fn is_empty_without(&self, window: WindowId, chart: ChartId) -> bool {
        let owner = Some(Owner::Window(window));
        !self
            .graph
            .charts()
            .any(|(id, state)| id != chart && state.window == window)
            && self.graph.owned_by(Owner::Window(window)).is_empty()
            && !self
                .graph
                .series_in_order()
                .any(|(_, series)| series.owner == owner)
    }

    /// Refuses a target whose chart, window, node or series the graph doesn't have, or whose
    /// node or series is of another plugin.
    fn check_target(&self, target: &LayerTarget) -> Result<(), StackError> {
        if matches!(target.scope, TargetScope::Preset(..)) && target.variant != Variant::All {
            return Err(StackError::NotInStack(target.clone()));
        }
        let missing = StackError::Layer(LayerError::NoSuchScope(target.graph_scope()));
        let kind = match target.scope {
            TargetScope::Defaults | TargetScope::Workspace => return Ok(()),
            TargetScope::Window(window) => {
                return if self.graph.has_window(window) {
                    Ok(())
                } else {
                    Err(missing)
                };
            }
            TargetScope::Chart(chart) => {
                return if self.graph.chart(chart).is_some() {
                    Ok(())
                } else {
                    Err(missing)
                };
            }
            TargetScope::Preset(node, _) | TargetScope::Node(node) => {
                self.graph.description(node).map(|node| &node.kind)
            }
            TargetScope::Series(series) => self.graph.series(series).map(|series| &series.kind),
        };
        match kind {
            None => Err(missing),
            Some(kind) if *kind == target.plugin => Ok(()),
            Some(_) => Err(StackError::WrongPlugin(target.clone())),
        }
    }

    /// Your defaults for `plugin` from the host's preferences, empty without a file or schema.
    pub(crate) fn saved_defaults(&self, plugin: &str) -> SavedDefaults {
        match (self.preferences(), self.schema_of(plugin)) {
            (Some(preferences), Ok(schema)) => preferences.your_defaults(plugin, schema),
            (None, _) | (_, Err(_)) => SavedDefaults::default(),
        }
    }

    /// The loaded plugin `plugin`'s settings schema, node or series.
    pub(crate) fn schema_of(&self, plugin: &str) -> Result<&SettingsSchema, StackError> {
        self.plugins
            .get(plugin)
            .and_then(|loaded| loaded.schema.as_ref())
            .or_else(|| self.series_kinds.get(plugin).and_then(SeriesKind::schema))
            .ok_or_else(|| StackError::NoSchema(plugin.to_owned()))
    }

    /// `subject`'s kind and owner, after `pending`.
    fn subject_of(
        &self,
        subject: Subject,
        pending: &Pending,
    ) -> Result<(String, Option<Owner>), StackError> {
        let missing = StackError::NoSuchSubject(subject);
        let (kind, owner) = match subject {
            Subject::Node(node) => {
                let description = self.graph.description(node).ok_or(missing)?;
                (&description.kind, self.graph.owner(node))
            }
            Subject::Series(series) => {
                let series = self.graph.series(series).ok_or(missing)?;
                (&series.kind, series.owner)
            }
        };
        let owner = pending.owners.get(&subject).copied().unwrap_or(owner);
        Ok((kind.clone(), owner))
    }

    /// The settings `subject` runs with, if the graph has it.
    fn settings_of(&self, subject: Subject) -> Option<&[u8]> {
        match subject {
            Subject::Node(node) => self
                .graph
                .description(node)
                .map(|description| description.settings.as_slice()),
            Subject::Series(series) => self
                .graph
                .series(series)
                .map(|series| series.settings.as_slice()),
        }
    }

    /// The stack of a subject of `kind` owned by `owner`, after `pending`, from the bottom.
    /// `own` is the subject, whose own layers go on top, or `None` for what lies below them.
    fn stack_of(
        &self,
        kind: &str,
        owner: Option<Owner>,
        own: Option<Subject>,
        pending: &Pending,
    ) -> Vec<LayerTarget> {
        let chart_of = |chart: ChartId| {
            pending
                .charts
                .get(&chart)
                .or_else(|| self.graph.chart(chart))
        };
        let preset = own.and_then(|subject| match subject {
            Subject::Node(node) => self.preset_scope(kind, node, pending),
            Subject::Series(_) => None,
        });
        Self::stack_targets(kind, owner, own, preset, chart_of)
    }

    fn stack_targets<'a>(
        kind: &str,
        owner: Option<Owner>,
        own: Option<Subject>,
        preset: Option<TargetScope>,
        chart_of: impl Fn(ChartId) -> Option<&'a ChartState>,
    ) -> Vec<LayerTarget> {
        let chain =
            LayerScope::owner_chain(owner, |chart| chart_of(chart).map(|state| state.window));
        let chart = match owner {
            Some(Owner::Chart(chart)) => chart_of(chart),
            Some(Owner::Window(_) | Owner::Node(_)) | None => None,
        };
        let variants = chart.map_or_else(|| vec![Variant::All], variants_of);
        let scopes = std::iter::once(TargetScope::Defaults)
            .chain(chain.into_iter().rev().map(target_scope))
            .chain(preset)
            .chain(own.map(own_scope));
        scopes
            .flat_map(|scope| {
                let count = if matches!(scope, TargetScope::Preset(..)) {
                    1
                } else {
                    variants.len()
                };
                variants.iter().take(count).map(move |variant| LayerTarget {
                    plugin: kind.to_owned(),
                    scope: scope.clone(),
                    variant: variant.clone(),
                })
            })
            .collect()
    }

    /// The layer `target` reads after `pending`: the pending one, the graph's, or for a
    /// node's or series' own layer the graph doesn't hold, the one its description gives.
    fn read_layer<'a>(
        &'a self,
        target: &LayerTarget,
        pending: &'a Pending,
    ) -> Option<Cow<'a, SettingsLayer>> {
        let key = target.key();
        if let Some(layer) = pending.layers.get(&key) {
            return layer.as_ref().map(Cow::Borrowed);
        }
        if let Some(layer) = self.graph.layer(&key) {
            return Some(Cow::Borrowed(layer));
        }
        self.seed(target).map(Cow::Owned)
    }

    /// The own layer that a node's or series' description gives `target`, if `target` is
    /// that layer and the graph doesn't hold it.
    fn seed(&self, target: &LayerTarget) -> Option<SettingsLayer> {
        let subject = match target.scope {
            TargetScope::Node(node) => Subject::Node(node),
            TargetScope::Series(series) => Subject::Series(series),
            TargetScope::Preset(..)
            | TargetScope::Defaults
            | TargetScope::Workspace
            | TargetScope::Window(_)
            | TargetScope::Chart(_) => return None,
        };
        if target.variant != Variant::All {
            return None;
        }
        let (kind, owner) = self.subject_of(subject, &Pending::default()).ok()?;
        if kind != target.plugin {
            return None;
        }
        let settings = self.settings_of(subject)?;
        match self.own_layer(&kind, owner, Some(subject), settings).ok()? {
            Own::Values { version, values } => Some(SettingsLayer {
                scope: target.graph_scope(),
                version,
                values,
            }),
            Own::Nothing | Own::Empty => None,
        }
    }

    /// The own layer for every symbol and timeframe that a subject of `kind` owned by `owner`
    /// needs to resolve to `settings`: the values of `settings` that differ from what the rest
    /// of its stack resolves to. That includes `subject`'s own layers for the chart's symbol
    /// and timeframe, which sit above it; `None` is a subject not added yet, which has none.
    fn own_layer(
        &self,
        kind: &str,
        owner: Option<Owner>,
        subject: Option<Subject>,
        settings: &[u8],
    ) -> Result<Own, StackError> {
        let Ok(schema) = self.schema_of(kind) else {
            return Ok(Own::Nothing);
        };
        let Ok(settings) = Settings::decode(settings) else {
            return Ok(Own::Nothing);
        };
        let mut pending = Pending::default();
        if let Some(subject) = subject {
            pending
                .layers
                .insert(own_target(kind.to_owned(), subject).key(), None);
        }
        let stack = self.stack_of(kind, owner, subject, &pending);
        let below = self
            .resolve_stack(schema, &stack, &pending, false)?
            .settings;
        let own = differences(&settings, &below);
        Ok(match layer_bytes(&own)? {
            None => Own::Empty,
            Some(values) => Own::Values {
                version: schema.version,
                values,
            },
        })
    }

    /// `target`'s values as the resolver reads them, or `None` if the layer is empty.
    fn layer_values(&self, schema: &SettingsSchema, target: &LayerTarget) -> Option<LayerValues> {
        let pending = Pending::default();
        let layer = self.read_layer(target, &pending)?;
        let resolved = target.resolve_layer(schema, &layer);
        resolved.layer(0).map(|read| read.values.clone())
    }

    /// Resolves `stack` with `schema`, reading each layer as `pending` leaves it. Each layer
    /// is named for its target if `named`, for warnings and forms.
    fn resolve_stack(
        &self,
        schema: &SettingsSchema,
        stack: &[LayerTarget],
        pending: &Pending,
        named: bool,
    ) -> Result<Resolved, StackError> {
        let empty = encoded(&Settings::new())?;
        let read: Vec<(String, Option<Cow<'_, SettingsLayer>>)> = stack
            .iter()
            .map(|target| {
                let name = if named {
                    target.to_string()
                } else {
                    String::new()
                };
                (name, self.read_layer(target, pending))
            })
            .collect();
        let layers: Vec<Layer<'_>> = read
            .iter()
            .map(|(name, layer)| match layer {
                Some(layer) => Layer {
                    name,
                    version: layer.version,
                    values: &layer.values,
                },
                None => Layer {
                    name,
                    version: schema.version,
                    values: &empty,
                },
            })
            .collect();
        let plugin = stack.first().map(|target| target.plugin.as_str());
        Ok(resolve_for(schema, &layers, plugin))
    }

    /// The nodes and series of `target`'s plugin that its scope reaches.
    fn reached(&self, target: &LayerTarget) -> Vec<Subject> {
        let reaches = |owner: Option<Owner>| match target.scope {
            TargetScope::Defaults | TargetScope::Workspace => true,
            TargetScope::Window(window) => match owner {
                Some(Owner::Window(owner)) => owner == window,
                Some(Owner::Chart(chart)) => self
                    .graph
                    .chart(chart)
                    .is_some_and(|state| state.window == window),
                Some(Owner::Node(_)) | None => false,
            },
            TargetScope::Chart(chart) => owner == Some(Owner::Chart(chart)),
            TargetScope::Preset(..) | TargetScope::Node(_) | TargetScope::Series(_) => false,
        };
        match target.scope {
            TargetScope::Preset(node, _) | TargetScope::Node(node) => {
                return vec![Subject::Node(node)];
            }
            TargetScope::Series(series) => return vec![Subject::Series(series)],
            TargetScope::Defaults
            | TargetScope::Workspace
            | TargetScope::Window(_)
            | TargetScope::Chart(_) => {}
        }
        let nodes = self
            .graph
            .descriptions()
            .filter(|(node, description)| {
                description.kind == target.plugin && reaches(self.graph.owner(*node))
            })
            .map(|(node, _)| Subject::Node(node));
        let series = self
            .graph
            .series_in_order()
            .filter(|(_, series)| series.kind == target.plugin && reaches(series.owner))
            .map(|(id, _)| Subject::Series(id));
        nodes.chain(series).collect()
    }

    /// The nodes and series `chart` owns.
    fn owned_by_chart(&self, chart: ChartId) -> Vec<Subject> {
        let owner = Owner::Chart(chart);
        let series = self
            .graph
            .series_in_order()
            .filter(|(_, series)| series.owner == Some(owner))
            .map(|(id, _)| Subject::Series(id));
        self.graph
            .owned_by(owner)
            .into_iter()
            .map(Subject::Node)
            .chain(series)
            .collect()
    }

    /// Resolves each of `subjects` as if `pending` were made, and builds each node whose bytes
    /// change. A subject with no own layer gets the one its description gives, so the edit
    /// keeps its values. A subject whose plugin has no settings schema has no stack and is
    /// left as it is.
    fn plan(&self, mut pending: Pending, subjects: Vec<Subject>) -> Result<Plan, StackError> {
        let mut plan = Plan::default();
        for subject in subjects {
            let (kind, owner) = self.subject_of(subject, &pending)?;
            let Ok(schema) = self.schema_of(&kind) else {
                continue;
            };
            let own = own_target(kind.clone(), subject);
            let key = own.key();
            if !pending.layers.contains_key(&key)
                && self.graph.layer(&key).is_none()
                && let Some(seed) = self.seed(&own)
            {
                pending.layers.insert(key.clone(), Some(seed.clone()));
                plan.seeds.push((key, seed));
            }
            let stack = self.stack_of(&kind, owner, Some(subject), &pending);
            let resolved = self.resolve_stack(schema, &stack, &pending, false)?;
            let settings = encoded(&resolved.settings)?;
            match subject {
                Subject::Node(node) => {
                    let Some(old) = self.graph.description(node) else {
                        continue;
                    };
                    if old.settings == settings {
                        continue;
                    }
                    let description = NodeDescription {
                        kind,
                        settings,
                        settings_version: schema.version,
                    };
                    let started = self.start(&description, Some(node));
                    let (built, linked) = started.map_err(|error| StackError::Build {
                        node,
                        error: node_error(error),
                    })?;
                    plan.nodes.push(Rebuilt {
                        node,
                        description,
                        built,
                        linked,
                    });
                }
                Subject::Series(id) => {
                    if let Some(old) = self.graph.series(id)
                        && old.settings != settings
                    {
                        let series = Series {
                            settings_version: Some(schema.version),
                            settings,
                            owner,
                            ..old.clone()
                        };
                        plan.series.push((id, series));
                    }
                }
            }
        }
        Ok(plan)
    }

    /// Makes `edit`, then writes the seeds of `plan` and makes its replaces and series edits,
    /// in one undo group. The seeds were made from the stacks before the edit, so writing them
    /// after it doesn't change them, and an edit the graph refuses leaves none to undo.
    fn apply<T>(
        &mut self,
        plan: Plan,
        edit: impl FnOnce(&mut Graph) -> Result<T, StackError>,
    ) -> Result<T, StackError> {
        self.graph.begin_group();
        let made = self.apply_grouped(plan, edit);
        self.graph.end_group();
        made
    }

    fn apply_grouped<T>(
        &mut self,
        plan: Plan,
        edit: impl FnOnce(&mut Graph) -> Result<T, StackError>,
    ) -> Result<T, StackError> {
        let made = edit(&mut self.graph)?;
        for (key, seed) in plan.seeds {
            self.graph.set_layer(key, seed).map_err(StackError::Layer)?;
        }
        for rebuilt in plan.nodes {
            let mut factory = Prebuilt(Some(rebuilt.built));
            self.graph
                .replace(rebuilt.node, rebuilt.description, &mut factory)
                .map_err(StackError::Replace)?;
            self.links.keep(vec![(rebuilt.node, rebuilt.linked)]);
        }
        for (id, series) in plan.series {
            self.graph
                .set_series(id, series)
                .map_err(StackError::Series)?;
        }
        Ok(made)
    }

    /// Builds the merged [`SettingsLayer`] for applying `delta` onto `target`, returning `Ok(None)`
    /// when `delta` is empty so unrelated existing fields are preserved and `Newer`/`Unreadable`
    /// layers are never silently removed.
    fn merged_layer_edit(
        &self,
        target: &LayerTarget,
        delta: &Settings,
    ) -> Result<Option<SettingsLayer>, StackError> {
        if delta.is_empty() {
            return Ok(None);
        }
        let schema = self.schema_of(&target.plugin)?;
        self.check_target(target)?;
        if matches!(target.scope, TargetScope::Preset(..)) {
            return Err(StackError::Unwritable(target.clone()));
        }
        let mut merged = match self.layer_values(schema, target) {
            Some(LayerValues::Newer(_) | LayerValues::Unreadable) => {
                return Err(StackError::Unwritable(target.clone()));
            }
            Some(LayerValues::Applied(existing)) => existing,
            None => Settings::new(),
        };
        for (field, value) in delta.iter() {
            merged = merged.with(field, value.clone());
        }
        let Some(bytes) = layer_bytes(&merged)? else {
            return Ok(None);
        };
        Ok(Some(SettingsLayer {
            scope: target.graph_scope(),
            version: schema.version,
            values: bytes,
        }))
    }

    /// Simulates merging `edits` without mutating the graph or instantiating plugins, returning
    /// the sorted ids of existing nodes whose resolved settings bytes would change. Failing or
    /// schemaless entries are skipped individually so one entry cannot suppress risk checks for
    /// other plugins.
    pub(crate) fn preview_layer_batch(&self, edits: &[(LayerTarget, Settings)]) -> Vec<NodeId> {
        let mut pending = Pending::default();
        let mut subjects = Vec::new();
        for (target, delta) in edits {
            let Ok(Some(layer)) = self.merged_layer_edit(target, delta) else {
                continue;
            };
            pending.layers.insert(target.key(), Some(layer));
            subjects.extend(self.reached(target));
        }
        subjects.sort_unstable();
        subjects.dedup();
        let mut changed = Vec::new();
        for subject in subjects {
            let Subject::Node(node) = subject else {
                continue;
            };
            let Ok((kind, owner)) = self.subject_of(subject, &pending) else {
                continue;
            };
            let Ok(schema) = self.schema_of(&kind) else {
                continue;
            };
            let stack = self.stack_of(&kind, owner, Some(subject), &pending);
            let Ok(resolved) = self.resolve_stack(schema, &stack, &pending, false) else {
                continue;
            };
            let Ok(next) = encoded(&resolved.settings) else {
                continue;
            };
            if self
                .graph
                .description(node)
                .is_some_and(|old| old.settings != next)
            {
                changed.push(node);
            }
        }
        changed
    }

    /// Merges a batch of settings layer edits inside the caller's open undo group, pre-building
    /// every affected node before mutating the graph. Empty deltas are skipped rather than
    /// removing existing layers. Returns the ids of replaced nodes.
    pub(crate) fn apply_layer_batch(
        &mut self,
        edits: &[(LayerTarget, Settings)],
    ) -> Result<Vec<NodeId>, StackError> {
        let mut pending = Pending::default();
        let mut prepared = Vec::with_capacity(edits.len());
        let mut subjects = Vec::new();
        for (target, delta) in edits {
            let Some(layer) = self.merged_layer_edit(target, delta)? else {
                continue;
            };
            let key = target.key();
            pending.layers.insert(key.clone(), Some(layer.clone()));
            prepared.push((key, layer));
            subjects.extend(self.reached(target));
        }
        if prepared.is_empty() {
            return Ok(Vec::new());
        }
        subjects.sort_unstable();
        subjects.dedup();
        let plan = self.plan(pending, subjects)?;
        let replaced: Vec<NodeId> = plan.nodes.iter().map(|node| node.node).collect();
        self.apply_grouped(plan, |graph| {
            for (key, layer) in prepared {
                graph.set_layer(key, layer).map_err(StackError::Layer)?;
            }
            Ok(())
        })?;
        Ok(replaced)
    }

    /// Resolves a new node of `plugin` owned by `owner` with `own` values overlaid on its stack,
    /// returning its [`NodeDescription`] and encoded own-layer bytes (if schema-backed and
    /// non-empty).
    pub(crate) fn prepare_owned_node(
        &self,
        plugin: &str,
        owner: Owner,
        own: &Settings,
    ) -> Result<(NodeDescription, Option<Vec<u8>>), StackError> {
        let Ok(schema) = self.schema_of(plugin) else {
            return Ok((
                NodeDescription {
                    kind: plugin.to_owned(),
                    settings: encoded(own)?,
                    settings_version: 1,
                },
                None,
            ));
        };
        let pending = Pending::default();
        let stack = self.stack_of(plugin, Some(owner), None, &pending);
        let top = encoded(own)?;
        let resolved = self.resolve_over(schema, &stack, &pending, &top)?;
        let description = NodeDescription {
            kind: plugin.to_owned(),
            settings: encoded(&resolved.settings)?,
            settings_version: schema.version,
        };
        Ok((description, layer_bytes(own)?))
    }

    /// Starts a node from `description`, adds it owned by `owner`, and records its optional own
    /// settings layer.
    pub(crate) fn add_owned_with_layer(
        &mut self,
        description: NodeDescription,
        owner: Owner,
        own_bytes: Option<Vec<u8>>,
    ) -> Result<NodeId, DesktopError> {
        let version = description.settings_version;
        let kind = description.kind.clone();
        let node = self.add_started(description, Some(owner), Vec::new())?;
        if let Some(values) = own_bytes {
            let layer = SettingsLayer {
                scope: LayerScope::Node(node),
                version,
                values,
            };
            let key = own_target(kind, Subject::Node(node)).key();
            self.graph
                .set_layer(key, layer)
                .map_err(StackError::Layer)?;
        }
        Ok(node)
    }
    /// Replaces a loaded plugin's schema in unit tests to exercise schema migration paths.
    #[cfg(test)]
    pub(crate) fn set_schema_for_test(&mut self, plugin: &str, schema: SettingsSchema) {
        if let Some(loaded) = self.plugins.get_mut(plugin) {
            loaded.schema = Some(schema);
        }
    }
}

/// A factory that hands over a node built before the edit, once.
struct Prebuilt(Option<Box<dyn Node>>);

impl NodeFactory for Prebuilt {
    fn build(
        &mut self,
        _node: NodeId,
        _description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        self.0.take().ok_or_else(|| NodeError {
            message: "the node was built once already".into(),
        })
    }
}

/// The start of every key of the workspace's copy of your defaults for `plugin`: one key for
/// the values for every symbol and timeframe, and one for each variant.
fn defaults_prefix(plugin: &str) -> Vec<u8> {
    let mut prefix = Vec::new();
    push_part(&mut prefix, plugin);
    push_part(&mut prefix, "defaults");
    prefix
}

/// Adds `part` to `key` as a netstring.
pub(super) fn push_part(key: &mut Vec<u8>, part: &str) {
    key.extend_from_slice(part.len().to_string().as_bytes());
    key.push(b':');
    key.extend_from_slice(part.as_bytes());
    key.push(b',');
}

/// The target scope of a graph's layer scope.
fn target_scope(scope: LayerScope) -> TargetScope {
    match scope {
        LayerScope::Workspace => TargetScope::Workspace,
        LayerScope::Chart(chart) => TargetScope::Chart(chart),
        LayerScope::Window(window) => TargetScope::Window(window),
        LayerScope::Node(node) => TargetScope::Node(node),
        LayerScope::Series(series) => TargetScope::Series(series),
    }
}

/// The scope of `subject`'s own layers.
fn own_scope(subject: Subject) -> TargetScope {
    match subject {
        Subject::Node(node) => TargetScope::Node(node),
        Subject::Series(series) => TargetScope::Series(series),
    }
}

/// `subject`'s own layer for every symbol and timeframe.
fn own_target(plugin: String, subject: Subject) -> LayerTarget {
    LayerTarget {
        plugin,
        scope: own_scope(subject),
        variant: Variant::All,
    }
}

/// Values the lower layers don't supply, including fields the schema doesn't know.
fn differences(settings: &Settings, below: &Settings) -> Settings {
    settings
        .iter()
        .filter(|(name, value)| {
            below
                .get(name)
                .is_none_or(|below| !same_setting(below, value))
        })
        .fold(Settings::new(), |own, (name, value)| {
            own.with(name, value.clone())
        })
}

/// The settings' bytes.
fn encoded(settings: &Settings) -> Result<Vec<u8>, StackError> {
    settings
        .encode()
        .map_err(|_too_large| StackError::Unencodable)
}

/// The bytes of a layer holding `values`, or `None` if it holds none.
fn layer_bytes(values: &Settings) -> Result<Option<Vec<u8>>, StackError> {
    if values.iter().next().is_none() {
        return Ok(None);
    }
    let bytes = encoded(values)?;
    if bytes.len() > MAX_LAYER_BYTES {
        return Err(StackError::TooLarge { len: bytes.len() });
    }
    Ok(Some(bytes))
}

mod chart_add;
mod copies;
mod defaults;
mod entry;
mod legacy;
mod opening;
mod preset;
mod reset;
mod shared;
mod without_node;

pub use chart_add::{AddToChart, AddToChartError, AddedToChart, PaneChoice};
pub use defaults::{DefaultsError, PreferencesUndoError};
pub use entry::{EntryError, OpenEntry, OpenedEntry, TimeframeOutcome, YourDefaults};
pub use opening::LoadUpgrade;
pub use reset::ChartReset;
pub use without_node::{FormWithoutNode, Narrower, PluginForm};

#[cfg(test)]
mod tests;
