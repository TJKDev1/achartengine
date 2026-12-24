//! The settings a source's catalog resolves, and opening an entry it lists on a chart, as one
//! undo group (ADR 0067).

use std::fmt;

use achart_abi::Settings;
use achart_abi::catalog::{Entry, EntryKind, Timeframe};
use achart_core::{
    AbandonError, AppEdit, ChartId, ChartState, Connection, Edge, Graph, LayerScope, Node,
    NodeDescription, NodeError, NodeId, OutputPort, Owner, Schema, Series, SeriesId, SettingsLayer,
};
use achart_host::catalog::SERVICE;
use achart_host::settings_schema::{SettingsSchema, same_setting};
use achart_host::{InvalidEntry, Layer, Resolved, Source, check_entry_for, resolve_for};

use super::{
    LayerTarget, Pending, StackError, Subject, TargetScope, Variant, defaults_prefix, encoded,
    layer_bytes, own_target,
};
use crate::host::Host;
use crate::host::factory::{keep_links, node_error};
use crate::host::wires::{candidates, same_kind};

mod timeframe;

pub use timeframe::TimeframeSet;

/// An entry of a source's catalog to open on a chart, and what goes with it (ADR 0067).
#[derive(Clone, Debug)]
pub struct OpenEntry<'a> {
    /// The plugin whose catalog listed the entry.
    pub plugin: &'a str,
    /// The entry.
    pub entry: &'a Entry,
    /// The timeframe the user chose, by its index in the entry's, or `None` for the first.
    pub timeframe: Option<usize>,
    /// The chart the picker opens the entry on.
    pub chart: ChartId,
    /// The source the picker was opened on, which the entry replaces, or `None` to add one.
    pub source: Option<NodeId>,
    /// The charts that follow the chart's symbol, which take a symbol entry's symbol too. The
    /// app knows them from its link groups (ADR 0051), and publishes the change on `symbol.1`
    /// itself.
    pub linked: &'a [ChartId],
    /// Your defaults for the plugin, from the preferences file. A workspace with no node of the
    /// plugin copies them when the entry adds its first, as ADR 0062 does.
    pub your_defaults: YourDefaults<'a>,
    /// The app's edit of its panes that goes with it, such as the pane a new source shows in,
    /// recorded in the same group (ADR 0065). The app applies it once `open_entry` returns
    /// `Ok`.
    pub pane: Option<AppEdit>,
}

/// Your defaults for a plugin as the preferences file holds them (ADR 0062): the values for
/// every symbol and timeframe, and those for some, written for a settings version that the
/// resolver migrates from if the plugin's is newer.
#[derive(Clone, Copy, Debug)]
pub struct YourDefaults<'a> {
    /// The settings version the values were written for.
    pub version: u32,
    /// The values for every symbol and timeframe.
    pub values: &'a Settings,
    /// The values for a symbol, a timeframe or both, which the workspace's copy keeps as its
    /// variants. A catalog reads none of them, since it has no chart.
    pub variants: &'a [(Variant, Settings)],
}

impl YourDefaults<'static> {
    /// No defaults of yours, as an empty preferences file gives.
    pub(crate) fn none() -> Self {
        static NONE: std::sync::LazyLock<Settings> = std::sync::LazyLock::new(Settings::new);
        Self {
            version: 1,
            values: &NONE,
            variants: &[],
        }
    }
}

/// What opening an entry made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedEntry {
    /// The node that loads the entry: the source it replaced, a copy of that source if another
    /// chart still draws it, or a new one.
    pub node: NodeId,
    /// The wires the open dropped: those that no longer fit once a shared source was split, then
    /// those from the replaced source that no output of the new node could take, then those
    /// downstream that no longer fit the schemas they're fed. The host takes the second kind from
    /// [`Graph::take_dropped`] for the app.
    pub dropped: Vec<Connection>,
}

/// Why the host couldn't open an entry. It then made no edit.
#[derive(Clone, Debug, PartialEq)]
pub enum EntryError {
    /// The entry's values don't fit the plugin's settings schema, so the app shows the entry as
    /// one it can't open, with this.
    Invalid(InvalidEntry),
    /// The entry has no timeframe at this index.
    NoSuchTimeframe(usize),
    /// The node of the entry's plugin didn't start with the settings its stack resolves to.
    NotStarted(NodeError),
    /// The plugin isn't loaded, or doesn't provide `source.catalog`, so it lists no entries.
    NoCatalog(String),
    /// The node the entry would replace has inputs, so it isn't a source.
    NotASource(NodeId),
    /// The graph refused an edit partway, and the edits made before it couldn't be taken
    /// back, so they stay made, in an undo group of their own.
    NotTakenBack {
        /// The edit the graph refused.
        edit: Box<StackError>,
        /// Why the edits before it stay.
        undo: Box<AbandonError>,
    },
    /// The node the entry would replace isn't one the chart owns or draws.
    NotOnChart {
        /// The node.
        node: NodeId,
        /// The chart the entry opens on.
        chart: ChartId,
    },
    /// The settings stack couldn't resolve, or the graph refused an edit.
    Stack(StackError),
}

impl fmt::Display for EntryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(invalid) => write!(f, "the entry can't be opened: {invalid}"),
            Self::NoSuchTimeframe(index) => write!(f, "the entry has no timeframe {index}"),
            Self::NotStarted(error) => write!(f, "the source didn't start: {error}"),
            Self::NoCatalog(plugin) => write!(f, "`{plugin}` doesn't provide {SERVICE}"),
            Self::NotASource(node) => write!(f, "{node} has inputs, so it isn't a source"),
            Self::NotOnChart { node, chart } => write!(f, "{chart} doesn't own or draw {node}"),
            Self::NotTakenBack { edit, undo } => {
                write!(f, "{edit}, and the edits before it stay made: {undo}")
            }
            Self::Stack(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for EntryError {}

impl EntryError {
    /// The error once the edits before it couldn't be taken back, for `undo`. `source` is the
    /// node that didn't start, if this says that one didn't.
    fn not_taken_back(self, source: NodeId, undo: AbandonError) -> Self {
        let edit = match self {
            Self::Stack(edit) => edit,
            Self::NotStarted(error) => StackError::Build {
                node: source,
                error,
            },
            // None of these comes after an edit but the last, which says it already.
            Self::Invalid(_)
            | Self::NoSuchTimeframe(_)
            | Self::NoCatalog(_)
            | Self::NotASource(_)
            | Self::NotOnChart { .. }
            | Self::NotTakenBack { .. } => return self,
        };
        Self::NotTakenBack {
            edit: Box::new(edit),
            undo: Box::new(undo),
        }
    }
}

impl From<StackError> for EntryError {
    fn from(error: StackError) -> Self {
        Self::Stack(error)
    }
}

/// Where values that load a source go: what [`OpenEntry`] says apart from the entry itself.
#[derive(Clone)]
struct Place<'a> {
    /// The source's plugin.
    plugin: &'a str,
    /// The chart that shows it.
    chart: ChartId,
    /// The source it replaces, or `None` to add one.
    source: Option<NodeId>,
    /// The charts that move with the chart.
    linked: &'a [ChartId],
    your_defaults: YourDefaults<'a>,
    pane: Option<AppEdit>,
}

impl<'a> Place<'a> {
    fn of(open: &OpenEntry<'a>) -> Self {
        Self {
            plugin: open.plugin,
            chart: open.chart,
            source: open.source,
            linked: open.linked,
            your_defaults: open.your_defaults,
            pane: open.pane.clone(),
        }
    }
}

/// What the chart edits of opening an entry change: each chart's state before and after.
type ChartEdits = Vec<(ChartId, ChartState, ChartState)>;

/// The layers of the workspace's copy of your defaults for a plugin, with their keys.
type DefaultsCopy = Vec<(Vec<u8>, SettingsLayer)>;

impl Host {
    /// The settings a catalog of `plugin` runs with: layers 1 to 3 of the workspace's stack,
    /// the plugin's defaults, the workspace's copy of your defaults and the workspace's values,
    /// with no owner and no variants (ADR 0067). A workspace with no copy and no node of the
    /// plugin reads `your_defaults`, from the preferences file, as its copy.
    pub(in crate::host) fn catalog_settings(
        &self,
        plugin: &str,
        your_defaults: YourDefaults<'_>,
    ) -> Result<Vec<u8>, StackError> {
        let schema = self.schema_of(plugin)?;
        let mut pending = Pending::default();
        for (key, copy) in self.defaults_copy(plugin, your_defaults)? {
            pending.layers.insert(key, Some(copy));
        }
        let stack = [TargetScope::Defaults, TargetScope::Workspace].map(|scope| LayerTarget {
            plugin: plugin.to_owned(),
            scope,
            variant: Variant::All,
        });
        let resolved = self.resolve_stack(schema, &stack, &pending, false)?;
        encoded(&resolved.settings)
    }

    /// Opens `open.entry` on `open.chart`, in one undo group (ADR 0067):
    ///
    /// - the entry's values ([`Entry::node_settings`] for the chosen timeframe) become the own
    ///   layer of the source the picker was opened on, if it's a node of the entry's plugin;
    /// - otherwise that source is removed, a node of the entry's plugin owned by the chart with
    ///   those values as its own layer is added, and each of the source's wires and series
    ///   bindings moves to the new node's output of the same kind: the same key and tags, the
    ///   same port first. A wire that no such output can feed is dropped, and a series input
    ///   stays on the removed port, where it shows no rows;
    /// - the workspace copies your defaults for the plugin if it has no node of it yet;
    /// - a symbol entry's symbol becomes the chart's and each linked chart's, and the chosen
    ///   timeframe, or the first, the chart's ([`Timeframe::chart_timeframe`]);
    /// - each node and series those charts own that this changes is replaced or set, and the
    ///   app's pane edit is recorded.
    ///
    /// If a chart that is neither `open.chart` nor in `open.linked` still draws the source,
    /// directly or through other nodes, the source passes to the first such chart (#958). The entry
    /// then opens on a copy of the source, which `open.chart` and `open.linked` draw from then on,
    /// and `OpenedEntry::node` is the copy, or the node that replaced it. So does an entry that
    /// opens on a source of another chart, which keeps it.
    ///
    /// The chart's viewport is view state, and stays out of it (ADR 0066). If the graph refuses
    /// an edit partway, the host abandons the group, taking back the edits it made
    /// ([`Graph::abandon_group`]).
    ///
    /// # Errors
    ///
    /// [`EntryError::NoCatalog`] if the plugin doesn't provide `source.catalog`,
    /// [`EntryError::NotASource`] if `open.source` has inputs, [`EntryError::NotOnChart`] if the
    /// chart neither owns nor draws it, [`EntryError::Invalid`] if the entry's values don't fit the
    /// plugin's schema ([`check_entry_for`]), [`EntryError::NoSuchTimeframe`] if `open.timeframe`
    /// is past them, [`EntryError::NotStarted`] if a new node of the plugin doesn't start, and
    /// [`EntryError::Stack`] as for [`set_settings_layer`](Self::set_settings_layer), or with
    /// [`StackError::Overridden`] if one of the source's own symbol or timeframe layers sets a
    /// value of the entry. The host then makes no edit, except with [`EntryError::NotTakenBack`]:
    /// the graph refused an edit partway and the edits before it couldn't be taken back.
    pub fn open_entry(&mut self, open: &OpenEntry<'_>) -> Result<OpenedEntry, EntryError> {
        let (values, charts) = self.check_entry(open)?;
        self.load(&Place::of(open), values, charts)
    }

    /// Loads `values` in the source at `place`, or in a copy of it if another chart owns or draws
    /// it too, and makes `charts`' edits, all in one undo group.
    fn load(
        &mut self,
        place: &Place<'_>,
        values: Settings,
        charts: ChartEdits,
    ) -> Result<OpenedEntry, EntryError> {
        let mut moving = vec![place.chart];
        moving.extend(place.linked);
        match place.source {
            Some(source)
                if self.graph.owner(source) != Some(Owner::Chart(place.chart))
                    || self.is_drawn_elsewhere(source, &moving) =>
            {
                self.open_apart((place, source), &moving, values, charts)
            }
            Some(_) | None => self.open_on_source(place, values, charts),
        }
    }

    /// Checks everything of `open` that can be checked before an edit, and returns the values of
    /// the entry and the chart edits it makes.
    fn check_entry(&self, open: &OpenEntry<'_>) -> Result<(Settings, ChartEdits), EntryError> {
        self.check_source(open)?;
        let schema = self.schema_of(open.plugin)?;
        check_entry_for(schema, open.entry, Some(open.plugin)).map_err(EntryError::Invalid)?;
        let values = open
            .entry
            .node_settings(open.timeframe)
            .ok_or(EntryError::NoSuchTimeframe(open.timeframe.unwrap_or(0)))?;
        Ok((values, self.chart_edits(open)?))
    }

    /// Opens the entry on a copy of `source`, `place`'s source, for the charts in `moving`, since
    /// another chart owns or draws the source too, all in one undo group.
    fn open_apart(
        &mut self,
        (place, source): (&Place<'_>, NodeId),
        moving: &[ChartId],
        values: Settings,
        charts: ChartEdits,
    ) -> Result<OpenedEntry, EntryError> {
        if self.is_of(source, place.plugin) {
            // The copy gets the source's own layers, so an entry they override is refused here,
            // before any edit.
            let (mut pending, _) = self.pending_for(place, &charts)?;
            let owner = Some(Owner::Chart(place.chart));
            self.layer_in_place(source, owner, &values, &mut pending)?;
        }
        self.graph.begin_group();
        let opened = self
            .split_source(source, place.chart, moving)
            .map_err(EntryError::Stack)
            .and_then(|(copy, dropped)| {
                let place = Place {
                    source: Some(copy),
                    ..place.clone()
                };
                let mut opened = self.open_on_source(&place, values, charts)?;
                opened.dropped.splice(0..0, dropped);
                Ok(opened)
            });
        match opened {
            Ok(opened) => {
                self.graph.end_group();
                Ok(opened)
            }
            Err(error) => match self.with_factory(|graph, factory| graph.abandon_group(factory)) {
                Ok(_walked) => Err(error),
                Err(undo) => Err(error.not_taken_back(source, undo)),
            },
        }
    }

    fn is_of(&self, node: NodeId, plugin: &str) -> bool {
        let description = self.graph.description(node);
        description.is_some_and(|description| description.kind == plugin)
    }

    /// The charts and the copy of your defaults as opening the entry leaves them, and that copy.
    fn pending_for(
        &self,
        place: &Place<'_>,
        charts: &ChartEdits,
    ) -> Result<(Pending, DefaultsCopy), StackError> {
        let copy = self.defaults_copy(place.plugin, place.your_defaults)?;
        let mut pending = Pending::with_copy(&copy);
        for (chart, _, after) in charts {
            pending.charts.insert(*chart, after.clone());
        }
        Ok((pending, copy))
    }

    /// Opens the entry on `place.source`, which only `place.chart` and its linked charts draw, or
    /// on a new source.
    fn open_on_source(
        &mut self,
        place: &Place<'_>,
        values: Settings,
        charts: ChartEdits,
    ) -> Result<OpenedEntry, EntryError> {
        let (pending, copy) = self.pending_for(place, &charts)?;
        let mut subjects: Vec<Subject> = charts
            .iter()
            .flat_map(|(chart, _, _)| self.owned_by_chart(*chart))
            .collect();
        subjects.sort_unstable();
        subjects.dedup();
        let same_plugin = place.source.filter(|&node| self.is_of(node, place.plugin));
        let prepared = Prepared {
            values,
            pending,
            subjects,
            edits: Edits {
                charts,
                copy,
                pane: place.pane.clone(),
            },
        };
        match same_plugin {
            Some(node) => {
                let dropped = self.open_in_place(node, prepared)?;
                Ok(OpenedEntry { node, dropped })
            }
            None => self.open_new(place, prepared),
        }
    }

    /// Refuses an entry of a plugin with no catalog, and a source that isn't one: a node the
    /// graph doesn't have, one with inputs, or one the chart neither owns nor draws.
    fn check_source(&self, open: &OpenEntry<'_>) -> Result<(), EntryError> {
        let lists = self
            .plugins
            .get(open.plugin)
            .is_some_and(|loaded| loaded.services.provided(SERVICE).is_some());
        if !lists {
            return Err(EntryError::NoCatalog(open.plugin.to_owned()));
        }
        let Some(node) = open.source else {
            return Ok(());
        };
        let inputs = self
            .graph
            .inputs(node)
            .ok_or(StackError::NoSuchSubject(Subject::Node(node)))?;
        if !inputs.is_empty() {
            return Err(EntryError::NotASource(node));
        }
        if self.graph.owner(node) != Some(Owner::Chart(open.chart))
            && !self.graph.charts_drawing(node).contains(&open.chart)
        {
            return Err(EntryError::NotOnChart {
                node,
                chart: open.chart,
            });
        }
        Ok(())
    }

    /// Makes `edits` in one undo group, and abandons the group if they fail partway, so a
    /// refused edit leaves the graph as it was ([`Graph::abandon_group`]).
    fn grouped<T>(
        &mut self,
        edits: impl FnOnce(&mut Self) -> Result<T, StackError>,
    ) -> Result<T, EntryError> {
        self.graph.begin_group();
        match edits(self) {
            Ok(made) => {
                self.graph.end_group();
                Ok(made)
            }
            Err(edit) => match self.with_factory(|graph, factory| graph.abandon_group(factory)) {
                // The app only applies `open.pane` once `open_entry` returns `Ok`, so none
                // needs taking back.
                Ok(_walked) => Err(edit.into()),
                Err(undo) => Err(EntryError::NotTakenBack {
                    edit: Box::new(edit),
                    undo: Box::new(undo),
                }),
            },
        }
    }

    /// The charts whose state opening the entry changes, before and after.
    fn chart_edits(&self, open: &OpenEntry<'_>) -> Result<ChartEdits, StackError> {
        let state = self.chart_state(open.chart)?;
        let symbol = match &open.entry.kind {
            EntryKind::Symbol(symbol) => Some(symbol),
            EntryKind::File | EntryKind::Metric => None,
        };
        let chosen = match open.timeframe {
            Some(index) => open.entry.timeframes.get(index),
            None => open.entry.timeframes.first(),
        };
        let after = ChartState {
            symbol: symbol.cloned().unwrap_or_else(|| state.symbol.clone()),
            timeframe: chosen.map_or_else(|| state.timeframe.clone(), Timeframe::chart_timeframe),
            window: state.window,
        };
        let mut edits = vec![(open.chart, state, after)];
        let Some(symbol) = symbol else {
            return Ok(edits);
        };
        for &linked in open.linked {
            if edits.iter().any(|(chart, _, _)| *chart == linked) {
                continue;
            }
            let state = self.chart_state(linked)?;
            let after = ChartState {
                symbol: symbol.clone(),
                ..state.clone()
            };
            edits.push((linked, state, after));
        }
        Ok(edits)
    }

    /// Whether the workspace took its copy of your defaults for `plugin` when it added its
    /// first node or series. Even an empty copy counts while either is present.
    pub(super) fn took_copy_on_add(&self, plugin: &str) -> bool {
        let prefix = defaults_prefix(plugin);
        self.graph.layers().any(|(key, _)| key.starts_with(&prefix))
            || self
                .graph
                .descriptions()
                .any(|(_, description)| description.kind == plugin)
            || self
                .graph
                .series_in_order()
                .any(|(_, series)| series.kind == plugin)
    }

    /// The layers of the copy of `your_defaults` the workspace takes for `plugin`, with their
    /// keys, if it has no copy, node or series of the plugin (ADR 0062). They keep the
    /// settings version the preferences file wrote them for, so the resolver migrates them.
    pub(in crate::host) fn defaults_copy(
        &self,
        plugin: &str,
        your_defaults: YourDefaults<'_>,
    ) -> Result<Vec<(Vec<u8>, SettingsLayer)>, StackError> {
        if self.took_copy_on_add(plugin) {
            return Ok(Vec::new());
        }
        defaults_layers(plugin, your_defaults)
    }

    /// Opens the entry in `node`, a node of its plugin: its values become the node's own layer.
    /// Returns the wires downstream that no longer fit.
    fn open_in_place(
        &mut self,
        node: NodeId,
        prepared: Prepared,
    ) -> Result<Vec<Connection>, EntryError> {
        let Prepared {
            values,
            mut pending,
            subjects,
            edits,
        } = prepared;
        let owner = self.graph.owner(node);
        let (key, layer) = self.layer_in_place(node, owner, &values, &mut pending)?;
        // The chart owns the source (`open_entry`), so `subjects` holds it already.
        let plan = self.plan(pending, subjects)?;
        self.grouped(|host| {
            host.apply(plan, |graph| {
                edits.make(graph)?;
                match layer {
                    Some(layer) => graph.set_layer(key, layer).map_err(StackError::Layer)?,
                    None => drop(graph.remove_layer(&key)),
                }
                Ok(())
            })?;
            Ok(host.graph.take_dropped())
        })
    }

    /// The own layer that opens an entry of `values` in `node`, once `owner` owns it, with its key.
    /// Puts it in `pending` too, and refuses values that a layer above it overrides.
    fn layer_in_place(
        &self,
        node: NodeId,
        owner: Option<Owner>,
        values: &Settings,
        pending: &mut Pending,
    ) -> Result<(Vec<u8>, Option<SettingsLayer>), StackError> {
        let subject = Subject::Node(node);
        let (kind, _) = self.subject_of(subject, pending)?;
        let schema = self.schema_of(&kind)?;
        let key = own_target(kind.clone(), subject).key();
        let layer = layer_bytes(values)?.map(|values| SettingsLayer {
            scope: LayerScope::Node(node),
            version: schema.version,
            values,
        });
        pending.layers.insert(key.clone(), layer.clone());
        let stack = self.stack_of(&kind, owner, Some(subject), pending);
        let resolved = self.resolve_stack(schema, &stack, pending, false)?;
        check_holds(&resolved, &stack, values)?;
        Ok((key, layer))
    }

    /// Opens the entry in a new node of its plugin, in place of the source the picker was
    /// opened on if there was one.
    fn open_new(
        &mut self,
        place: &Place<'_>,
        prepared: Prepared,
    ) -> Result<OpenedEntry, EntryError> {
        let Prepared {
            values,
            pending,
            mut subjects,
            edits,
        } = prepared;
        let schema = self.schema_of(place.plugin)?;
        let owner = Owner::Chart(place.chart);
        if let Some(old) = place.source {
            subjects.retain(|subject| *subject != Subject::Node(old));
        }
        let stack = self.stack_of(place.plugin, Some(owner), None, &pending);
        let own = encoded(&values)?;
        let resolved = self.resolve_over(schema, &stack, &pending, &own)?;
        let description = NodeDescription {
            kind: place.plugin.to_owned(),
            settings: encoded(&resolved.settings)?,
            settings_version: schema.version,
        };
        let (built, linked) = self
            .start(&description)
            .map_err(|error| EntryError::NotStarted(node_error(error)))?;
        let moves = place.source.map(|old| self.moves(old, built.as_ref()));
        let added = Added {
            replaced: place.source,
            owner,
            built,
            description,
            own: layer_bytes(&values)?,
            version: schema.version,
        };
        let plan = self.plan(pending, subjects)?;
        let opened = self.grouped(|host| {
            let mut opened = host.apply(plan, |graph| {
                edits.make(graph)?;
                let node = added.add(graph)?;
                let dropped = moves
                    .as_ref()
                    .map_or_else(Vec::new, |moves| moves.rewire(graph, node));
                Ok(OpenedEntry { node, dropped })
            })?;
            // After the plan's series edits, which keep the old bindings.
            if let Some(moves) = &moves {
                moves.rebind(&mut host.graph, opened.node)?;
            }
            opened.dropped.extend(host.graph.take_dropped());
            Ok(opened)
        })?;
        keep_links(&mut self.links, vec![(opened.node, linked)]);
        Ok(opened)
    }

    /// `stack` resolved as `pending` leaves it, with the values in `top` over it, as a new
    /// node's own layer, which has no id yet.
    pub(super) fn resolve_over(
        &self,
        schema: &SettingsSchema,
        stack: &[LayerTarget],
        pending: &Pending,
        top: &[u8],
    ) -> Result<Resolved, StackError> {
        let empty = encoded(&Settings::new())?;
        let read: Vec<_> = stack
            .iter()
            .map(|target| self.read_layer(target, pending))
            .collect();
        let mut layers: Vec<Layer<'_>> = read
            .iter()
            .map(|layer| match layer {
                Some(layer) => Layer {
                    name: "",
                    version: layer.version,
                    values: &layer.values,
                },
                None => Layer {
                    name: "",
                    version: schema.version,
                    values: &empty,
                },
            })
            .collect();
        layers.push(Layer {
            name: "",
            version: schema.version,
            values: top,
        });
        let plugin = stack.first().map(|target| target.plugin.as_str());
        Ok(resolve_for(schema, &layers, plugin))
    }

    /// Where the wires and series bindings of `old` go when `new` takes its place.
    fn moves(&self, old: NodeId, new: &dyn Node) -> Moves {
        let schemas = new.outputs();
        let ports = self
            .graph
            .outputs(old)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(port, schema)| same_kind(port, schema, &schemas))
            .collect();
        let wires = self
            .graph
            .connections(old)
            .into_iter()
            .filter(|connection| connection.from.node == old)
            .collect();
        let series = self
            .graph
            .series_in_order()
            .filter(|(_, series)| series.inputs.iter().any(|input| input.node == old))
            .map(|(id, _)| id)
            .collect();
        Moves {
            old,
            declared: schemas,
            ports,
            wires,
            series,
        }
    }
}

/// The layers of a copy of `your_defaults` for `plugin`, with their keys: one for every symbol
/// and timeframe and one for each variant, each left out if it holds no values. They keep the
/// settings version the preferences file wrote them for, so the resolver migrates them.
pub(super) fn defaults_layers(
    plugin: &str,
    your_defaults: YourDefaults<'_>,
) -> Result<Vec<(Vec<u8>, SettingsLayer)>, StackError> {
    let all = (Variant::All, your_defaults.values);
    let variants = your_defaults
        .variants
        .iter()
        .map(|(variant, values)| (variant.clone(), values));
    let mut copy = Vec::new();
    for (variant, values) in std::iter::once(all).chain(variants) {
        if let Some(values) = layer_bytes(values)? {
            let layer = SettingsLayer {
                scope: LayerScope::Workspace,
                version: your_defaults.version,
                values,
            };
            copy.push((defaults_target(plugin, variant).key(), layer));
        }
    }
    Ok(copy)
}

/// Your defaults' layer for `plugin` and `variant`.
fn defaults_target(plugin: &str, variant: Variant) -> LayerTarget {
    LayerTarget {
        plugin: plugin.to_owned(),
        scope: TargetScope::Defaults,
        variant,
    }
}

/// What opening an entry needs once the host has checked it: the values for the node's own
/// layer, the stack's changes, the subjects to resolve again, and the edits to make.
struct Prepared {
    values: Settings,
    pending: Pending,
    subjects: Vec<Subject>,
    edits: Edits,
}

/// The edits of opening an entry that every case makes: the chart edits, your defaults' copy
/// and the pane edit.
struct Edits {
    charts: ChartEdits,
    copy: DefaultsCopy,
    pane: Option<AppEdit>,
}

impl Edits {
    fn make(self, graph: &mut Graph) -> Result<(), StackError> {
        for (chart, before, after) in self.charts {
            if after.symbol != before.symbol {
                graph
                    .set_chart_symbol(chart, after.symbol)
                    .map_err(StackError::Chart)?;
            }
            if after.timeframe != before.timeframe {
                graph
                    .set_chart_timeframe(chart, after.timeframe)
                    .map_err(StackError::Chart)?;
            }
        }
        for (key, copy) in self.copy {
            graph.set_layer(key, copy).map_err(StackError::Layer)?;
        }
        if let Some(pane) = self.pane {
            graph.app_edit(pane);
        }
        Ok(())
    }
}

/// A new node of an entry's plugin, and where it goes.
struct Added {
    /// The source it replaces, if any.
    replaced: Option<NodeId>,
    owner: Owner,
    built: Box<dyn Node>,
    description: NodeDescription,
    /// Its own layer's values, if the entry sets any, at settings version `version`.
    own: Option<Vec<u8>>,
    version: u32,
}

impl Added {
    /// Removes the source it replaces, adds the node with its owner, and sets its own layer.
    fn add(self, graph: &mut Graph) -> Result<NodeId, StackError> {
        if let Some(old) = self.replaced {
            graph.remove(old);
        }
        let kind = self.description.kind.clone();
        let node = graph
            .add_owned(self.built, self.description, self.owner)
            .map_err(StackError::Owner)?;
        if let Some(values) = self.own {
            let layer = SettingsLayer {
                scope: LayerScope::Node(node),
                version: self.version,
                values,
            };
            let key = own_target(kind, Subject::Node(node)).key();
            graph.set_layer(key, layer).map_err(StackError::Layer)?;
        }
        Ok(node)
    }
}

/// The outputs of a new node, by port, that each output of the node it replaces may move to,
/// and what moves.
struct Moves {
    old: NodeId,
    /// Feedback reads these even when the new source derives extra columns.
    declared: Vec<Schema>,
    /// For each output port of the old node, the new node's ports of the same kind, the one of
    /// the same number first.
    ports: Vec<Vec<usize>>,
    /// The wires out of the old node.
    wires: Vec<Connection>,
    /// The series bound to an output of the old node.
    series: Vec<SeriesId>,
}

impl Moves {
    /// Connects each wire to the first output of `node` of its port's kind that feeds its
    /// input, and returns those that none could.
    fn rewire(&self, graph: &mut Graph, node: NodeId) -> Vec<Connection> {
        let mut dropped = Vec::new();
        for &wire in &self.wires {
            let ports = self
                .ports
                .get(wire.from.port)
                .map_or(&[][..], Vec::as_slice);
            let outputs = match wire.edge {
                Edge::Forward => graph.outputs(node).unwrap_or_default(),
                Edge::Feedback => &self.declared,
            };
            let inputs = graph.inputs(wire.to.node).unwrap_or_default();
            let choices = candidates(wire.edge, (node, outputs), ports, (wire.to, inputs));
            let moved = choices.into_iter().any(|choice| match choice.edge {
                Edge::Forward => graph.connect(choice.from, choice.to).is_ok(),
                Edge::Feedback => graph.connect_feedback(choice.from, choice.to).is_ok(),
            });
            if !moved {
                dropped.push(wire);
            }
        }
        dropped
    }

    /// Binds each series input that read an output of the old node to the first output of
    /// `node` of its kind, and leaves one with none, which then shows no rows.
    fn rebind(&self, graph: &mut Graph, node: NodeId) -> Result<(), StackError> {
        for &id in &self.series {
            let Some(series) = graph.series(id).cloned() else {
                continue;
            };
            let inputs = series
                .inputs
                .iter()
                .map(|&input| self.moved(input, node))
                .collect();
            graph
                .set_series(id, Series { inputs, ..series })
                .map_err(StackError::Series)?;
        }
        Ok(())
    }

    fn moved(&self, input: OutputPort, node: NodeId) -> OutputPort {
        if input.node != self.old {
            return input;
        }
        self.ports
            .get(input.port)
            .and_then(|ports| ports.first())
            .map_or(input, |&port| node.output(port))
    }
}

/// Checks that each of `values` holds in `resolved`, from `stack`: none of the layers above the
/// own layer, the subject's own symbol and timeframe layers, sets it to another value.
fn check_holds(
    resolved: &Resolved,
    stack: &[LayerTarget],
    values: &Settings,
) -> Result<(), StackError> {
    for (field, value) in values.iter() {
        let held = resolved
            .settings
            .get(field)
            .is_some_and(|resolved| same_setting(resolved, value));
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

#[cfg(test)]
mod tests;
