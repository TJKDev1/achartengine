//! The kinds of series the host runs, native or plugin, and the instances that draw the graph's
//! series (ADR 0065).

use achart_abi::SettingsCodec as _;
use achart_abi::settings_schema::ToSchema as _;
use achart_chart::{NativeSeries, SeriesInstance, SeriesInstances, SeriesKinds};
use achart_core::{Change, ChartId, Dataset, Graph, Schema, SeriesId, Settings};
use achart_draw::text::Measure;
use achart_host::manifest::{Manifest, Role};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{
    Limits, Logs, NoHostCalls, PluginSeries, Runtime, StopRecord, StopSlot, Trial, read_manifest,
    read_settings_schema,
};
use achart_host_wasmtime::{WasmtimePlugin, WasmtimeRuntime};
use achart_series::{Bound, Drawn, Series};
use achart_view::Frame;
use std::collections::BTreeMap;

use super::{FUEL_PER_REQUEST, Host, MEMORY_BYTES, note_start};
use crate::{DesktopError, LoadUpgrade};

/// A kind of series the host can start.
pub(super) enum SeriesKind {
    /// A native series, made fresh for each series of the kind, and the settings schema its
    /// [`Series::settings`] declares.
    Native {
        start: fn() -> Box<dyn Series>,
        schema: SettingsSchema,
    },
    /// A series plugin's compiled module, manifest and settings schema, if it declares one,
    /// instantiated for each series of the kind.
    Plugin {
        module: <WasmtimeRuntime as Runtime>::Module,
        manifest: Manifest,
        schema: Option<SettingsSchema>,
    },
}

impl SeriesKind {
    /// The kind's settings schema, or `None` for a series plugin that declares none.
    pub(super) fn schema(&self) -> Option<&SettingsSchema> {
        match self {
            Self::Native { schema, .. } => Some(schema),
            Self::Plugin { schema, .. } => schema.as_ref(),
        }
    }

    /// Whether this kind is a loaded series plugin rather than a native series.
    pub(super) fn is_plugin(&self) -> bool {
        match self {
            Self::Native { .. } => false,
            Self::Plugin { .. } => true,
        }
    }

    /// The series plugin's display name, or `None` for a native series.
    pub(super) fn display_name(&self) -> Option<&str> {
        self.manifest().map(Manifest::display_name)
    }

    /// The series plugin's manifest, or `None` for a native series.
    pub(super) fn manifest(&self) -> Option<&Manifest> {
        match self {
            Self::Native { .. } => None,
            Self::Plugin { manifest, .. } => Some(manifest),
        }
    }
}

impl Host {
    /// Loaded series manifests in plugin id order. Native series have no manifest.
    pub(crate) fn series_manifests(&self) -> impl Iterator<Item = &Manifest> {
        self.series_kinds.values().filter_map(SeriesKind::manifest)
    }

    /// Compiles the series plugin in `wasm`, or takes it from the module cache, keeps its
    /// settings schema if it declares one, and returns its id, the kind of series it draws.
    ///
    /// Its settings schema is listed by [`settings_schemas`](Self::settings_schemas) and used by
    /// the settings stack for series of its kind (ADR 0062). A series asks for no permissions,
    /// and each of its instances has every host call refused (ADR 0065). Each Bind, Feed and
    /// Draw gets [`FUEL_PER_REQUEST`], and each instance [`MEMORY_BYTES`].
    ///
    /// Series the workspace saved for an older settings version are migrated outside undo
    /// history, and [`take_load_upgrades`](Self::take_load_upgrades) reports the changes.
    ///
    /// # Errors
    ///
    /// [`DesktopError::Plugin`] if the manifest or settings schema doesn't read or wasmtime
    /// can't compile the module, [`DesktopError::NotASeries`] if the plugin has no series role,
    /// [`DesktopError::AlreadyLoaded`] if a series of its kind is, and
    /// [`DesktopError::DeveloperTools`] if a developer tool loaded a plugin with its id.
    pub fn load_series_plugin(&mut self, wasm: &[u8]) -> Result<String, DesktopError> {
        let manifest = read_manifest(wasm)?;
        if !manifest.roles.contains(&Role::Series) {
            return Err(DesktopError::NotASeries(manifest.id));
        }
        if self.series_kinds.contains_key(&manifest.id) {
            return Err(DesktopError::AlreadyLoaded(manifest.id));
        }
        self.refuse_dev_tools_plugin(&manifest.id)?;
        self.whose.claim(&manifest.id);
        let schema = read_settings_schema(wasm)?;
        let module = self.runtime.load(wasm)?;
        let id = manifest.id.clone();
        self.series_kinds.insert(
            id.clone(),
            SeriesKind::Plugin {
                module,
                manifest,
                schema,
            },
        );
        // Any series of this kind left unknown from an earlier open or undo starts on the next
        // frame now that the plugin is loaded.
        self.series.drop_kind(&id);
        self.upgrade_loaded_series(&id);
        self.note_chart_type(&id);
        self.forget_removal_if_back(&id);
        Ok(id)
    }

    /// Migrates the series and layers the workspace kept from an older version of the series
    /// plugin `id`, before its instances start.
    fn upgrade_loaded_series(&mut self, id: &str) {
        let Some(schema) = self.series_kinds.get(id).and_then(SeriesKind::schema) else {
            return;
        };
        if !self.series_need_upgrade(id, schema) {
            return;
        }
        let schema = schema.clone();
        let mut result = self.series_upgrade(id, &schema, None);
        if let Ok(report) = &mut result {
            report.series = self.series_of_kind(id);
            self.workspace_file.record_upgrade(&report.migrated_layers);
            self.remember_workspace_losses(id);
        }
        self.load_upgrades.push(LoadUpgrade {
            plugin: id.to_owned(),
            result,
        });
    }

    /// Runs the graph's series of kind `kind` as the native series `start` makes, with their
    /// settings decoded as a workspace saves them.
    ///
    /// The kind's settings schema is the one [`Series::settings`] declares, read once from a
    /// series `start` makes, so every series of the kind must declare the same. Like a series
    /// plugin's, it is listed by [`settings_schemas`](Self::settings_schemas) and gives series of
    /// the kind a settings stack (ADR 0062), so their settings have layers, your defaults and a
    /// form.
    ///
    /// # Errors
    ///
    /// [`DesktopError::AlreadyLoaded`] if a series of the kind is.
    pub fn add_native_series(
        &mut self,
        kind: &str,
        start: fn() -> Box<dyn Series>,
    ) -> Result<(), DesktopError> {
        if self.series_kinds.contains_key(kind) {
            return Err(DesktopError::AlreadyLoaded(kind.to_owned()));
        }
        let schema = start().settings().to_schema();
        self.series_kinds
            .insert(kind.to_owned(), SeriesKind::Native { start, schema });
        self.note_chart_type(kind);
        Ok(())
    }

    /// Gets the graph's series ready for a frame that shows the graph's charts `charts`, before
    /// any of them draws, with [`SeriesInstances::before_frame`]: it starts and binds new
    /// series, checks their outputs, and feeds those on `charts` their changes.
    pub fn before_frame(&mut self, charts: &[ChartId]) {
        self.series.set_legend_titles(self.legend_titles());
        let mut kinds = HostKinds {
            runtime: &self.runtime,
            kinds: &self.series_kinds,
            logs: &self.logs,
            trial: None,
        };
        self.series
            .before_frame(&mut self.graph, &mut kinds, charts);
        self.forget_gone_stops();
    }

    pub(crate) fn window_draw_parts(
        &mut self,
    ) -> (
        &Graph,
        &mut SeriesInstances,
        &dyn Measure,
        Option<&mut super::tools::Drawings>,
    ) {
        self.drawings
            .charts
            .retain(|id, _| self.graph.chart(*id).is_some());
        let enabled = !self.drawings.plugins.is_empty();
        (
            &self.graph,
            &mut self.series,
            super::panel::measurer_or_estimate(self.measurer.as_deref()),
            enabled.then_some(&mut self.drawings),
        )
    }

    /// The graph and the series instances, for a chart to draw with: see
    /// [`Windows::draw`](crate::Windows::draw). [`measured_draw_parts`](Self::measured_draw_parts)
    /// adds the text measurer, so that a value axis is as wide as its labels.
    pub fn draw_parts(&mut self) -> (&Graph, &mut SeriesInstances) {
        (&self.graph, &mut self.series)
    }

    /// The graph, the series instances and the text measurer, for
    /// [`ChartView::draw_in_measured`](achart_chart::ChartView::draw_in_measured). An app draws a
    /// second view of a chart with them, such as a preview beside its settings.
    ///
    /// They come together because the series are borrowed mutably, so [`measurer`](Self::measurer)
    /// can't be called beside them. [`Windows::draw_window`](crate::Windows::draw_window) draws its
    /// charts with the same ones.
    pub fn measured_draw_parts(&mut self) -> (&Graph, &mut SeriesInstances, &dyn Measure) {
        (
            &self.graph,
            &mut self.series,
            super::panel::measurer_or_estimate(self.measurer.as_deref()),
        )
    }

    /// The series instances, to read what each series binds.
    #[must_use]
    pub fn series(&self) -> &SeriesInstances {
        &self.series
    }

    /// The series instances, for settings drags, the clock that times each Draw, and the
    /// problems to show the user.
    pub fn series_mut(&mut self) -> &mut SeriesInstances {
        &mut self.series
    }

    /// Ends the settings drag of series `id` with one edit that gives it the dragged settings,
    /// and returns whether there was a drag (ADR 0065).
    ///
    /// # Errors
    ///
    /// [`DesktopError::Series`] if the graph refuses the edit.
    pub fn release_series_drag(&mut self, id: SeriesId) -> Result<bool, DesktopError> {
        let version = self
            .graph
            .series(id)
            .and_then(|series| self.series_kinds.get(&series.kind))
            .and_then(SeriesKind::schema)
            .map(|schema| schema.version);
        self.series
            .release_with_version(&mut self.graph, id, version)
            .map_err(DesktopError::Series)
    }
}

/// The host's series kinds, which start instances for [`SeriesInstances::before_frame`].
pub(super) struct HostKinds<'a> {
    pub(super) runtime: &'a WasmtimeRuntime,
    pub(super) kinds: &'a BTreeMap<String, SeriesKind>,
    pub(super) logs: &'a Logs,
    /// What the instances are started for, if not to draw the graph's series.
    pub(super) trial: Option<Trial>,
}

impl SeriesKinds for HostKinds<'_> {
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>> {
        let started: Result<Box<dyn SeriesInstance>, String> = match self.kinds.get(kind)? {
            SeriesKind::Native { start, .. } => {
                Ok(Box::new(NativeSeries::new(start(), decode_settings)))
            }
            SeriesKind::Plugin { module, .. } => {
                let mut logs = self.logs.written_by(kind);
                if let Some(trial) = self.trial {
                    logs = logs.on_trial(trial);
                }
                start_plugin(self.runtime, module, kind, logs.stop_record())
            }
        };
        Some(started)
    }
}

/// Starts an instance of the series plugin `kind`, which notes in `record` why it stops.
pub(super) fn start_plugin(
    runtime: &WasmtimeRuntime,
    module: &<WasmtimeRuntime as Runtime>::Module,
    kind: &str,
    record: StopRecord,
) -> Result<Box<dyn SeriesInstance>, String> {
    let limits = Limits {
        fuel: FUEL_PER_REQUEST,
        memory_bytes: MEMORY_BYTES,
        deadline_ticks: None,
    };
    let series = note_start(&record, StopSlot::Series, || {
        Ok(PluginSeries::start_with_limits(
            runtime,
            module,
            limits,
            kind,
            FUEL_PER_REQUEST,
        )?)
    })
    .map_err(|error| error.to_string())?;
    Ok(Box::new(PluginInstance(series.with_stop_record(record))))
}

/// Decodes a series' settings as the graph holds them, a MessagePack map.
///
/// # Errors
///
/// Why the bytes aren't a map of settings.
pub fn decode_settings(bytes: &[u8]) -> Result<Settings, String> {
    Settings::decode(bytes).map_err(|error| error.to_string())
}

/// A series plugin's instance, which keeps its own copy of its rows.
struct PluginInstance(PluginSeries<WasmtimePlugin<NoHostCalls>>);

impl SeriesInstance for PluginInstance {
    fn bind(&mut self, settings: &[u8], outputs: &[Schema]) -> Result<Bound, String> {
        // `SeriesInstances` works out whether the inputs changed and checks the outputs itself.
        let _binding = self
            .0
            .bind(settings, outputs)
            .map_err(|error| error.to_string())?;
        self.0
            .bound()
            .cloned()
            .ok_or_else(|| "the plugin bound nothing".to_owned())
    }

    fn check(&mut self, outputs: &[Schema]) {
        // The plugin draws only once its outputs fit; `SeriesInstances` reports those that don't.
        let _fit = self.0.check(outputs);
    }

    fn keeps_rows(&self) -> bool {
        true
    }

    fn feed(&mut self, changes: &[Vec<Change>]) -> Result<(), String> {
        self.0.feed(changes).map_err(|error| error.to_string())
    }

    fn draw(
        &mut self,
        settings: &[u8],
        _inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, String> {
        self.0
            .draw(settings, frame)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests;
