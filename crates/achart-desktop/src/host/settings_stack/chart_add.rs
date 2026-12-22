//! Adding a plugin's node to a chart with input values, wired to the chart's series, with a
//! series for each of its columns (ADR 0075). [`Windows::add_to_chart`] places the series and
//! makes the add one undo group.
//!
//! [`Windows::add_to_chart`]: crate::Windows::add_to_chart

use std::fmt;

mod series_colour;

use achart_abi::Settings;
use achart_core::{
    AbandonError, ChartId, ColumnType, ConnectError, Graph, LayerScope, Node, NodeDescription,
    NodeError, NodeId, OutputPort, Owner, Placement, Series, SeriesId, SettingsLayer,
};
use achart_host::manifest::{Manifest, Role};
use achart_host::settings_schema::{Problem, SettingsSchema};
use achart_host::{InvalidValue, ValueProblem, check_input_values};
use achart_view::LayoutError;

use super::{Pending, StackError, Subject, YourDefaults, encoded, layer_bytes, own_target};
use crate::host::factory::{Linked, keep_links, node_error};
use crate::host::{Host, SeriesKind};

/// A node of a loaded plugin to add to a chart, with its input values and the pane its series
/// go in.
#[derive(Clone, Copy, Debug)]
pub struct AddToChart<'a> {
    /// The loaded compute plugin, such as `achart.sma`.
    pub plugin: &'a str,
    /// The node's input values, such as `period = 14`: a field of an inputs group of the
    /// plugin's settings schema each. They become the node's own settings layer, over what its
    /// stack resolves to, so a field they don't set keeps the stack's value (ADR 0062).
    pub inputs: &'a Settings,
    /// The chart to add the node to. The chart owns the node and its series.
    pub chart: ChartId,
    /// Where the node's series go. The manifest has no hint for it, so the caller decides:
    /// the palette's Add step carries it (ADR 0075).
    pub pane: PaneChoice,
    /// The kind of series that draws each `f64` column of the node's outputs, such as
    /// `chart.line`. It must be loaded, and take the column in a `column` setting, as the line
    /// does.
    pub series: &'a str,
    /// Values for the settings of each new series, such as `line_style = "dotted"`, over what its
    /// stack resolves to. They become its own settings layer, as `inputs` do the node's. The add
    /// sets `column` itself.
    ///
    /// A series whose colour neither these nor any layer sets takes the series colour the fewest
    /// series on the chart use, with the dash the theme pairs with it, so two averages look
    /// apart. That needs a `color` setting whose default is a series colour, as the line has.
    pub series_settings: &'a Settings,
    /// Your defaults for the plugin, from the preferences file. A workspace with no node of the
    /// plugin copies them when this add makes its first, as opening a catalog's entry does
    /// (ADR 0062), and the node resolves its settings over the copy.
    pub your_defaults: YourDefaults<'a>,
}

/// Which pane a node added with [`Windows::add_to_chart`](crate::Windows::add_to_chart) shows
/// its series in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneChoice {
    /// Over the price: the pane and axis of the first series on the chart that reads what the
    /// node's first input reads, usually the candles, or else the chart's top pane and its
    /// first axis. An overlay such as a moving average goes here.
    Price,
    /// A new pane at the bottom of the chart, a quarter of its height, with an axis of its own.
    /// An oscillator such as RSI goes here.
    New,
}

/// What [`Windows::add_to_chart`](crate::Windows::add_to_chart) added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddedToChart {
    /// The node.
    pub node: NodeId,
    /// The series that show its columns, in the order of its outputs and their columns.
    pub series: Vec<SeriesId>,
    /// Where the series are: the price pane's or the new pane's.
    pub placement: Placement,
}

/// Why [`Windows::add_to_chart`](crate::Windows::add_to_chart) refused an add. Every error
/// leaves the graph and the layout as they were, except [`AddToChartError::NotTakenBack`], after
/// which some edits stay made.
#[derive(Debug)]
pub enum AddToChartError {
    /// No compute plugin with this id is loaded.
    UnknownPlugin(String),
    /// No series of this kind is loaded.
    UnknownSeries(String),
    /// Input values that don't fit the plugin's settings schema, each with its problem.
    Invalid(Vec<InvalidValue>),
    /// Series settings that don't fit the settings schema of the series kind, each with its
    /// problem.
    InvalidSeries(Vec<InvalidValue>),
    /// The chart isn't in the graph or in an open window.
    NoSuchChart(ChartId),
    /// No output of the chart's series fits the node's input at this index, counting from 0 in
    /// the order the plugin declares its inputs. Inputs have no names, so the palette can say
    /// which only by position.
    NoInputFits(usize),
    /// The node's outputs have no `f64` column for a series to draw.
    NothingToDraw,
    /// The node didn't start with the settings its stack resolves to.
    NotStarted(NodeError),
    /// The chart's panes refused the new pane.
    Pane(LayoutError),
    /// The graph refused to connect an input.
    Connect(ConnectError),
    /// The settings stack couldn't resolve, or the graph refused an edit.
    Stack(StackError),
    /// The graph refused an edit partway, and the edits before it couldn't be taken back, so
    /// they stay made, in an undo group of their own.
    NotTakenBack {
        /// The edit the graph refused.
        edit: Box<AddToChartError>,
        /// Why the edits before it stay.
        undo: Box<AbandonError>,
    },
}

impl fmt::Display for AddToChartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownPlugin(plugin) => write!(f, "no compute plugin `{plugin}` is loaded"),
            Self::UnknownSeries(kind) => write!(f, "no series of kind `{kind}` is loaded"),
            Self::Invalid(invalid) => write_invalid(f, invalid),
            Self::InvalidSeries(invalid) => {
                f.write_str("the series: ")?;
                write_invalid(f, invalid)
            }
            Self::NoSuchChart(chart) => write!(f, "no open window shows {chart}"),
            Self::NoInputFits(input) => {
                write!(f, "no series on the chart fits the node's input {input}")
            }
            Self::NothingToDraw => write!(f, "the node's outputs have no f64 column to draw"),
            Self::NotStarted(error) => write!(f, "the node didn't start: {error}"),
            Self::Pane(error) => write!(f, "{error}"),
            Self::Connect(error) => write!(f, "{error}"),
            Self::Stack(error) => write!(f, "{error}"),
            Self::NotTakenBack { edit, undo } => {
                write!(f, "{edit}, and the edits before it stay made: {undo}")
            }
        }
    }
}

fn write_invalid(f: &mut fmt::Formatter<'_>, invalid: &[InvalidValue]) -> fmt::Result {
    let mut separator = "";
    for value in invalid {
        write!(f, "{separator}{value}")?;
        separator = "; ";
    }
    Ok(())
}

impl std::error::Error for AddToChartError {}

impl From<StackError> for AddToChartError {
    fn from(error: StackError) -> Self {
        Self::Stack(error)
    }
}

/// A node checked and started for [`AddToChart`], before any edit.
pub(crate) struct StartedAdd {
    built: Box<dyn Node>,
    linked: Linked,
    description: NodeDescription,
    /// The input values as the node's own layer, if they set any, at settings version
    /// `version`.
    own: Option<Vec<u8>>,
    version: u32,
    /// Layers copied on first use of the compute plugin or the series kind.
    copy: Vec<(Vec<u8>, SettingsLayer)>,
    /// The output that feeds each of the node's inputs, in their order.
    wires: Vec<OutputPort>,
    /// The undo step's label, such as `Add SMA`.
    pub(crate) label: String,
}

/// The settings a new node starts with, their version, and the copy of your defaults the
/// workspace takes with it.
struct AddSettings {
    resolved: Vec<u8>,
    version: u32,
    copy: Vec<(Vec<u8>, SettingsLayer)>,
}

/// The label of the undo step that adds a node of the plugin `manifest` describes, such as
/// `Add SMA`.
fn add_label(manifest: &Manifest) -> String {
    format!("Add {}", manifest.display_name())
}

impl StartedAdd {
    /// The output the node's first input will read, or `None` for a node without inputs.
    pub(crate) fn first_wire(&self) -> Option<OutputPort> {
        self.wires.first().copied()
    }
}

impl Host {
    /// The label of the undo step that adds a node of `plugin`, such as `Add SMA`, or `Add` and
    /// the id of a plugin that isn't loaded.
    pub(crate) fn add_label(&self, plugin: &str) -> String {
        self.manifest(plugin)
            .map_or_else(|| format!("Add {plugin}"), add_label)
    }

    /// Each loaded compute plugin, whose node [`Windows::add_to_chart`](crate::Windows::add_to_chart)
    /// can add, with its manifest and its settings schema if it declares one, by id in byte
    /// order.
    pub(crate) fn compute_plugins(
        &self,
    ) -> impl Iterator<Item = (&str, &Manifest, Option<&SettingsSchema>)> {
        self.plugins
            .iter()
            .filter(|(_, loaded)| loaded.role == Role::Compute)
            .map(|(id, loaded)| (id.as_str(), &loaded.manifest, loaded.schema.as_ref()))
    }

    /// Checks `add` against the loaded plugins and the graph, and starts its node, without
    /// making an edit.
    pub(crate) fn start_chart_add(
        &self,
        add: &AddToChart<'_>,
        series_defaults: YourDefaults<'_>,
    ) -> Result<StartedAdd, AddToChartError> {
        let unknown = || AddToChartError::UnknownPlugin(add.plugin.to_owned());
        let loaded = self.plugins.get(add.plugin).ok_or_else(unknown)?;
        if loaded.role != Role::Compute {
            return Err(unknown());
        }
        let kind = self
            .series_kinds
            .get(add.series)
            .ok_or_else(|| AddToChartError::UnknownSeries(add.series.to_owned()))?;
        if self.graph.chart(add.chart).is_none() {
            return Err(AddToChartError::NoSuchChart(add.chart));
        }
        if let Some(schema) = kind.schema() {
            let invalid = invalid_values(schema, add.series_settings, add.series);
            if !invalid.is_empty() {
                return Err(AddToChartError::InvalidSeries(invalid));
            }
            let _fits = layer_bytes(add.series_settings)?;
        }
        let mut settings = self.chart_add_settings(add)?;
        // Every column reads the same copy. A plugin with both roles shares one stack.
        if add.series != add.plugin && kind.schema().is_some() {
            settings
                .copy
                .extend(self.defaults_copy(add.series, series_defaults)?);
        }
        let own = layer_bytes(add.inputs)?;
        let description = NodeDescription {
            kind: add.plugin.to_owned(),
            settings: settings.resolved,
            settings_version: settings.version,
        };
        // A plugin declares its inputs when it starts, in its answer to Init, so the wires can
        // only be checked after the start, and a chart with nothing to feed the node starts it
        // and drops it.
        let (built, linked) = self
            .start(&description)
            .map_err(|error| AddToChartError::NotStarted(node_error(error)))?;
        let wires = wires(&self.graph, add.chart, &built.inputs())?;
        Ok(StartedAdd {
            built,
            linked,
            description,
            own,
            version: settings.version,
            copy: settings.copy,
            wires,
            label: add_label(&loaded.manifest),
        })
    }

    /// Makes the edits of `started` in the graph's open group: the node owned by the chart,
    /// its own layer, its wires, and a series of `add.series` at `placement` for each `f64`
    /// column of its outputs. Keeps the node's link once every edit is made.
    pub(crate) fn make_chart_add(
        &mut self,
        started: StartedAdd,
        add: &AddToChart<'_>,
        placement: Placement,
    ) -> Result<AddedToChart, AddToChartError> {
        for (key, layer) in started.copy {
            self.graph
                .set_layer(key, layer)
                .map_err(StackError::Layer)?;
        }
        let owner = Owner::Chart(add.chart);
        let node = self
            .graph
            .add_owned(started.built, started.description, owner)
            .map_err(StackError::Owner)?;
        if let Some(values) = started.own {
            let layer = SettingsLayer {
                scope: LayerScope::Node(node),
                version: started.version,
                values,
            };
            let key = own_target(add.plugin.to_owned(), Subject::Node(node)).key();
            self.graph
                .set_layer(key, layer)
                .map_err(StackError::Layer)?;
        }
        for (input, &from) in started.wires.iter().enumerate() {
            self.graph
                .connect(from, node.input(input))
                .map_err(AddToChartError::Connect)?;
        }
        let series = self.add_column_series(node, add, placement)?;
        keep_links(&mut self.links, vec![(node, started.linked)]);
        Ok(AddedToChart {
            node,
            series,
            placement,
        })
    }

    /// The settings a node of `add.plugin` on `add.chart` starts with: what its stack resolves
    /// to with `add.inputs` on top, after the workspace takes its copy of your defaults if this
    /// is its first node of the plugin. A plugin without a settings schema takes no input values
    /// and has no defaults to copy.
    fn chart_add_settings(&self, add: &AddToChart<'_>) -> Result<AddSettings, AddToChartError> {
        let Ok(schema) = self.schema_of(add.plugin) else {
            // An empty schema refuses every value as unknown.
            let invalid = check_input_values(&SettingsSchema::default(), add.inputs, None);
            if !invalid.is_empty() {
                return Err(AddToChartError::Invalid(invalid));
            }
            return Ok(AddSettings {
                resolved: encoded(&Settings::new())?,
                version: 1,
                copy: Vec::new(),
            });
        };
        let invalid = check_input_values(schema, add.inputs, Some(add.plugin));
        if !invalid.is_empty() {
            return Err(AddToChartError::Invalid(invalid));
        }
        let copy = self.defaults_copy(add.plugin, add.your_defaults)?;
        let pending = Pending::with_copy(&copy);
        let stack = self.stack_of(add.plugin, Some(Owner::Chart(add.chart)), None, &pending);
        let resolved = self.resolve_over(schema, &stack, &pending, &encoded(add.inputs)?)?;
        Ok(AddSettings {
            resolved: encoded(&resolved.settings)?,
            version: schema.version,
            copy,
        })
    }

    /// Adds a series of `add.series` at `placement` for each `f64` column of `node`'s outputs,
    /// in their order, owned by the chart.
    fn add_column_series(
        &mut self,
        node: NodeId,
        add: &AddToChart<'_>,
        placement: Placement,
    ) -> Result<Vec<SeriesId>, AddToChartError> {
        let columns: Vec<(OutputPort, String)> = (0..)
            .map_while(|port| {
                let output = node.output(port);
                Some((output, self.graph.output_schema(output)?))
            })
            .flat_map(|(output, schema)| {
                schema
                    .columns
                    .iter()
                    .filter(|column| column.column_type == ColumnType::F64)
                    .map(move |column| (output, column.name.clone()))
            })
            .collect();
        if columns.is_empty() {
            return Err(AddToChartError::NothingToDraw);
        }
        let owner = Owner::Chart(add.chart);
        let mut added = Vec::with_capacity(columns.len());
        for (output, column) in columns {
            let made = self.column_series_settings(add, &column)?;
            let series = Series {
                kind: add.series.to_owned(),
                settings: made.settings,
                settings_version: made.version,
                inputs: vec![output],
                owner: Some(owner),
                placements: vec![placement],
            };
            let id = self.graph.add_series(series).map_err(StackError::Series)?;
            if let (Some(values), Some(version)) = (made.own, made.version) {
                let layer = SettingsLayer {
                    scope: LayerScope::Series(id),
                    version,
                    values,
                };
                let key = own_target(add.series.to_owned(), Subject::Series(id)).key();
                self.graph
                    .set_layer(key, layer)
                    .map_err(StackError::Layer)?;
            }
            added.push(id);
        }
        Ok(added)
    }

    /// The settings of the series that `add` draws `column` with: the series settings `add` gives
    /// and the column, over what the stack resolves to for a kind with a settings schema, native
    /// or plugin. A colour nobody chose is the chart's least used.
    fn column_series_settings(
        &self,
        add: &AddToChart<'_>,
        column: &str,
    ) -> Result<ColumnSettings, StackError> {
        let mut own = add.series_settings.clone().with("column", column);
        let kind = self.series_kinds.get(add.series);
        let Some(schema) = kind.and_then(SeriesKind::schema) else {
            return Ok(ColumnSettings {
                settings: encoded(&own)?,
                version: None,
                own: None,
            });
        };
        let pending = Pending::default();
        let stack = self.stack_of(add.series, Some(Owner::Chart(add.chart)), None, &pending);
        let resolved = self.resolve_over(schema, &stack, &pending, &encoded(&own)?)?;
        let mut settings = resolved.settings.clone();
        for (name, value) in self.least_used_look(add.chart, schema, &resolved).iter() {
            settings = settings.with(name, value.clone());
            own = own.with(name, value.clone());
        }
        // Settings the caller chose are the series' own even where they equal the default, so a
        // later default doesn't replace them. Without any, the series needs no layer until an
        // edit reaches it.
        let chosen = add.series_settings.iter().next().is_some();
        let own = if chosen { layer_bytes(&own)? } else { None };
        Ok(ColumnSettings {
            settings: encoded(&settings)?,
            version: Some(schema.version),
            own,
        })
    }
}

/// The settings of a series an add makes.
struct ColumnSettings {
    settings: Vec<u8>,
    /// The version of the kind's settings schema, if it has one.
    version: Option<u32>,
    /// The series' own layer, if the caller chose any of its settings.
    own: Option<Vec<u8>>,
}

/// The values of `settings` that a series of `kind` with `schema` refuses, or has no field for.
fn invalid_values(schema: &SettingsSchema, settings: &Settings, kind: &str) -> Vec<InvalidValue> {
    settings
        .iter()
        .filter_map(|(name, value)| {
            let problem = match schema.field(name) {
                None => Problem::Unknown,
                Some(field) => field.check_for(Some(value), Some(kind)).err()?,
            };
            Some(InvalidValue {
                name: name.into(),
                problem: ValueProblem::Invalid(problem),
            })
        })
        .collect()
}

/// The output that feeds each of `inputs`, a new node's inputs on `chart`: the first output, in
/// the order the graph lists the chart's series and then each series' inputs, whose schema
/// satisfies the input's. So a node that reads `close` takes the candles' source.
fn wires(
    graph: &Graph,
    chart: ChartId,
    inputs: &[achart_core::Schema],
) -> Result<Vec<OutputPort>, AddToChartError> {
    let mut candidates: Vec<OutputPort> = Vec::new();
    let on_chart = graph
        .series_in_order()
        .filter(|(_, series)| series.placements.iter().any(|at| at.chart == chart));
    for (_, series) in on_chart {
        for &output in &series.inputs {
            if !candidates.contains(&output) {
                candidates.push(output);
            }
        }
    }
    inputs
        .iter()
        .enumerate()
        .map(|(index, input)| {
            candidates
                .iter()
                .copied()
                .find(|&output| {
                    graph
                        .output_schema(output)
                        .is_some_and(|schema| schema.satisfies(input).is_ok())
                })
                .ok_or(AddToChartError::NoInputFits(index))
        })
        .collect()
}
