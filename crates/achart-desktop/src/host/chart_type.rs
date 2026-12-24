//! A chart's type: the kind of series that draws its prices, such as candles or a line, and the
//! one undoable edit that changes it (ADR 0065, "Amendment: a chart's type").
//!
//! A loaded kind is a chart type if, bound with its schema's defaults, it reads one time-keyed
//! input and only the columns `open`, `high`, `low` and `close`. The host binds each kind once
//! when it is added or loaded, so a series plugin declares it through its Bind and needs no
//! manifest field. A chart's price series is its first series, in the graph's order, whose kind
//! is a chart type.

use std::fmt;

use achart_abi::commands::{Command, CommandFlags};
use achart_abi::manifest::valid_id;
use achart_abi::{Settings, SettingsCodec as _};
use achart_chart::SeriesKinds as _;
use achart_core::{ChartId, ColumnType, LayerScope, Schema, Series, SeriesId};
use achart_host::Trial;
use achart_host::settings_schema::SettingsSchema;
use achart_series::Bound;

use super::series::{HostKinds, SeriesKind};
use super::{Host, StackError};

/// The prefix of every chart-type command's id, which the kind follows, as in
/// `chart.type.chart.line`. [`Host::chart_type_commands`] lists one for each chart type.
pub const CHART_TYPE_COMMAND: &str = "chart.type.";

/// The columns a chart type may read: a bar's prices.
const PRICE_COLUMNS: [&str; 4] = ["open", "high", "low", "close"];

/// Why [`Host::set_chart_type`] made no edit.
#[derive(Debug)]
pub enum ChartTypeError {
    /// The graph has no such chart.
    NoSuchChart(ChartId),
    /// No series on the chart is of a chart type, so nothing draws its prices.
    NoPriceSeries(ChartId),
    /// No series of this kind is loaded.
    UnknownKind(String),
    /// The kind is loaded but doesn't draw prices, such as a volume histogram.
    NotAChartType(String),
    /// The kind, with the settings it would get, doesn't read what the price series is bound
    /// to, such as candles on a dataset of closes alone.
    Unfit {
        /// The kind.
        kind: String,
        /// The chart's price series.
        series: SeriesId,
    },
    /// The settings didn't resolve, or the graph refused the edit.
    Stack(StackError),
}

impl fmt::Display for ChartTypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchChart(chart) => write!(f, "there is no {chart}"),
            Self::NoPriceSeries(chart) => write!(f, "no series draws the prices of {chart}"),
            Self::UnknownKind(kind) => write!(f, "no series of kind `{kind}` is loaded"),
            Self::NotAChartType(kind) => write!(f, "`{kind}` doesn't draw a chart's prices"),
            Self::Unfit { kind, series } => {
                write!(f, "`{kind}` can't read what {series} is bound to")
            }
            Self::Stack(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ChartTypeError {}

impl From<StackError> for ChartTypeError {
    fn from(error: StackError) -> Self {
        Self::Stack(error)
    }
}

impl Host {
    /// The loaded kinds of series that can draw a chart's prices, sorted by kind.
    #[must_use]
    pub fn chart_types(&self) -> Vec<&str> {
        self.chart_types.iter().map(String::as_str).collect()
    }

    /// The series that draws `chart`'s prices: its first series, in the graph's order, whose
    /// kind is a chart type. `None` if it has none.
    #[must_use]
    pub fn price_series(&self, chart: ChartId) -> Option<(SeriesId, &Series)> {
        self.graph.series_in_order().find(|(_, series)| {
            self.chart_types.contains(&series.kind)
                && series.placements.iter().any(|at| at.chart == chart)
        })
    }

    /// Draws `chart`'s prices with a series of `kind`, such as `chart.line` in place of
    /// `chart.candles`, and returns whether that changed anything.
    ///
    /// The price series keeps its id, its place in the order, its inputs, owner and
    /// placements. Its settings become what `kind`'s stack resolves to, plus the values of its
    /// own layer that `kind` also has a field for, such as the colour a line and an area share.
    /// Its own layers are removed. The whole edit is one undo step.
    ///
    /// # Errors
    ///
    /// The [`ChartTypeError`] that says why, with no edit made.
    pub fn set_chart_type(&mut self, chart: ChartId, kind: &str) -> Result<bool, ChartTypeError> {
        if self.graph.chart(chart).is_none() {
            return Err(ChartTypeError::NoSuchChart(chart));
        }
        let (id, series) = self
            .price_series(chart)
            .map(|(id, series)| (id, series.clone()))
            .ok_or(ChartTypeError::NoPriceSeries(chart))?;
        if series.kind == kind {
            return Ok(false);
        }
        if !self.series_kinds.contains_key(kind) {
            return Err(ChartTypeError::UnknownKind(kind.to_owned()));
        }
        if !self.chart_types.contains(kind) {
            return Err(ChartTypeError::NotAChartType(kind.to_owned()));
        }
        let (settings, settings_version) = self.settings_as_kind(id, &series, kind)?;
        if !self.fits(kind, &settings, &series) {
            return Err(ChartTypeError::Unfit {
                kind: kind.to_owned(),
                series: id,
            });
        }
        let switched = Series {
            kind: kind.to_owned(),
            settings,
            settings_version,
            ..series
        };
        self.graph.begin_group();
        // Remove the layers only once the series is set, so a refusal leaves both as they were.
        let set = self.graph.set_series(id, switched);
        if set.is_ok() {
            for key in self.graph.layers_scoped(LayerScope::Series(id)) {
                let _removed = self.graph.remove_layer(&key);
            }
        }
        self.graph.end_group();
        set.map_err(|error| ChartTypeError::Stack(StackError::Series(error)))?;
        self.refresh_installed_states();
        Ok(true)
    }

    /// One undoable toggle app command per chart type, for the app to add to its own commands.
    ///
    /// The id is [`CHART_TYPE_COMMAND`] followed by the kind, and the title is the kind's
    /// display name. The host keeps their states: the [command chart](Self::set_command_chart)'s
    /// type is on and the others are off. A kind whose command id would be longer than an id
    /// may be is left out.
    #[must_use]
    pub fn chart_type_commands(&self) -> Vec<Command> {
        let flags = CommandFlags {
            undoable: true,
            toggle: true,
            ..CommandFlags::NONE
        };
        self.chart_types
            .iter()
            .filter_map(|kind| {
                let id = format!("{CHART_TYPE_COMMAND}{kind}");
                let title = self
                    .series_kinds
                    .get(kind)
                    .and_then(SeriesKind::display_name)
                    .unwrap_or(kind);
                valid_id(&id).then(|| {
                    Command::new(id, title)
                        .with_keywords(["chart type"])
                        .with_flags(flags)
                })
            })
            .collect()
    }

    /// Runs the app command `command` on `chart` if it is a chart type's, from
    /// [`chart_type_commands`](Self::chart_type_commands): makes `chart` the
    /// [command chart](Self::set_command_chart) and sets its type with
    /// [`set_chart_type`](Self::set_chart_type). `None` for any other command, which the app
    /// runs itself; `Some` holds what `set_chart_type` returned.
    pub fn run_chart_type_command(
        &mut self,
        chart: ChartId,
        command: &str,
    ) -> Option<Result<bool, ChartTypeError>> {
        let kind = command.strip_prefix(CHART_TYPE_COMMAND)?;
        self.set_command_chart(Some(chart));
        Some(self.set_chart_type(chart, kind))
    }

    /// Names the chart the user works in, or none with `None`.
    ///
    /// The chart-type commands mark this chart's type. The
    /// [series commands](Self::series_commands) act on its series, and are disabled if it has
    /// none of their kind. Call it when the user moves to another chart. Running a chart-type or
    /// series command also calls it, as does the shell's Set chart type call. If a mark changed,
    /// the shell gets Installed again.
    pub fn set_command_chart(&mut self, chart: Option<ChartId>) {
        self.command_chart = chart;
        self.refresh_installed_states();
    }

    /// The state of the chart-type command of `kind`: whether `kind` draws the command
    /// chart's prices, or `None` when it isn't a chart type, there is no command chart or nothing
    /// draws its prices.
    pub(super) fn chart_type_state(&self, kind: &str) -> Option<bool> {
        self.command_chart
            .filter(|_| self.chart_types.contains(kind))
            .and_then(|chart| self.price_series(chart))
            .map(|(_, series)| series.kind == kind)
    }

    /// Binds the loaded kind `kind` with its schema's defaults, keeps whether it is a chart
    /// type, and refreshes the chart-type marks. The host calls it each time it adds, loads or
    /// reloads a kind.
    pub(super) fn note_chart_type(&mut self, kind: &str) {
        let defaults = self
            .series_kinds
            .get(kind)
            .and_then(SeriesKind::schema)
            .map_or_else(Settings::new, SettingsSchema::defaults);
        let draws_prices = defaults
            .encode()
            .ok()
            .and_then(|settings| self.bind(kind, &settings))
            .is_some_and(|bound| reads_prices(&bound));
        self.set_chart_type_flag(kind, draws_prices);
    }

    pub(super) fn set_chart_type_flag(&mut self, kind: &str, draws_prices: bool) {
        if draws_prices {
            self.chart_types.insert(kind.to_owned());
        } else {
            self.chart_types.remove(kind);
        }
        self.refresh_installed_states();
    }

    /// Whether a series of `kind` with `settings` reads only prices, from what `series` is
    /// bound to. Outputs with no dataset yet can't be checked, and pass.
    fn fits(&self, kind: &str, settings: &[u8], series: &Series) -> bool {
        let Some(bound) = self.bind(kind, settings) else {
            return false;
        };
        let outputs: Option<Vec<Schema>> = series
            .inputs
            .iter()
            .map(|&output| self.graph.output_schema(output).cloned())
            .collect();
        reads_prices(&bound) && outputs.is_none_or(|outputs| bound.check(&outputs).is_ok())
    }

    /// What a new instance of the loaded kind `kind` binds with `settings`, or `None` if it
    /// didn't start or bind.
    fn bind(&self, kind: &str, settings: &[u8]) -> Option<Bound> {
        let mut kinds = HostKinds {
            runtime: &self.runtime,
            kinds: &self.series_kinds,
            logs: &self.logs,
            trial: Some(Trial::Check),
        };
        let mut instance = kinds.start(kind)?.ok()?;
        instance.bind(settings, &[]).ok()
    }
}

/// Whether `bound` reads one time-keyed input and only [`PRICE_COLUMNS`] of it, at least one.
pub(super) fn reads_prices(bound: &Bound) -> bool {
    let [main] = bound.inputs.as_slice() else {
        return false;
    };
    main.key == Some(ColumnType::Timestamp)
        && !main.columns.is_empty()
        && main
            .columns
            .iter()
            .all(|column| PRICE_COLUMNS.contains(&column.name.as_str()))
}

#[cfg(test)]
mod tests;
