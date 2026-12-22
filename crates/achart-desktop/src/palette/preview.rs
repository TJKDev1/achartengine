//! Adding a plugin's node from the palette, and previewing it while its row is selected or its
//! form's values change (ADR 0075).
//!
//! A contained plugin's form adds its node in an undo group the host leaves open, and adds it
//! again as the values change: [`PaletteEffect::UpdatePreview`]. Add closes the group, so the
//! add is one undo step. Leaving the form, closing the palette or the undo chord abandon it:
//! [`PaletteEffect::AbandonPreview`]. An edit from outside the palette abandons it first, which
//! the app asks for with [`PaletteLayer::before_outside_edit`]. Any other plugin's form adds its
//! node once, on Add, without a preview: [`PaletteAction::AddPlugin`] with no group open.
//!
//! The selected Add row previews the same way, with [`PaletteEffect::PreviewRow`], but the user
//! hasn't picked the plugin yet. So a row's preview needs more than a contained plugin: one that
//! can't reach anything outside the graph, with every permission it asks for granted.

use core::fmt;

use achart_abi::palette::PanePlace;
use achart_core::{AbandonError, ChartId, NodeId, SavedGraph, Settings};
use achart_palette::{PaletteAction, PaletteEffect, is_contained};

use super::PaletteLayer;
use crate::{
    AddToChart, AddToChartError, AddedToChart, DesktopError, Host, PaneChoice, SavedDefaults,
    Windows,
};

/// What the app gives the layer to add a plugin's node from the palette.
#[derive(Clone, Copy, Debug)]
pub struct PaletteAdd<'a> {
    /// The kind of series that draws each `f64` column of the node's outputs, such as
    /// `chart.line`, as [`AddToChart::series`] takes it.
    pub series: &'a str,
    /// Values for the settings of each of those series, as [`AddToChart::series_settings`] takes
    /// them.
    pub series_settings: &'a Settings,
}

/// What [`PaletteLayer::apply_add`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteAdded {
    /// The chart shows the node in an undo group that stays open while the row is selected or
    /// the form is open.
    Previewed(AddedToChart),
    /// The selected row isn't previewed: its plugin may not run before the user picks it, or the
    /// chart can't take the add. The user asked for nothing yet, so the app says nothing.
    NotPreviewed,
    /// The node is added, as one undo step.
    Added(AddedToChart),
    /// The preview was abandoned, or no preview was open.
    Abandoned,
}

/// Why [`PaletteLayer::apply_add`] or [`PaletteLayer::before_outside_edit`] failed.
#[derive(Debug)]
pub enum PaletteAddError {
    /// The palette isn't over a window that shows a chart.
    NoChart,
    /// The plugin isn't contained, so its form doesn't preview it.
    NotContained(String),
    /// The add was refused.
    Add(AddToChartError),
    /// The preview couldn't be taken back, so its add stays, as one undo step.
    NotTakenBack(AbandonError),
}

impl fmt::Display for PaletteAddError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoChart => write!(f, "the palette isn't over a chart"),
            Self::NotContained(plugin) => write!(f, "`{plugin}` can't be previewed"),
            Self::Add(error) => write!(f, "{error}"),
            Self::NotTakenBack(error) => write!(f, "the preview stays added: {error}"),
        }
    }
}

impl std::error::Error for PaletteAddError {}

/// The graph before a preview, to tell whether taking the preview back left anything changed.
#[derive(Clone, Debug, PartialEq)]
struct Before {
    graph: SavedGraph,
    /// The layer's [`content_revision`](PaletteLayer::content_revision) then.
    content: u64,
}

/// A revision of the graph at which the user has what they had before a preview, because it is
/// open or was taken back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SameContent {
    revision: u64,
    /// The layer's [`content_revision`](PaletteLayer::content_revision) before the preview.
    content: u64,
    /// [`Host::graphs_opened`] then.
    graph: u64,
}

/// The preview a layer holds: what it added and the values it added it with.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Preview {
    before: Box<Before>,
    /// [`Host::graphs_opened`] when it was added.
    graph: u64,
    added: AddedToChart,
    plugin: String,
    inputs: Settings,
    place: PanePlace,
    /// The series kind and series settings it was added with.
    series: String,
    series_settings: Settings,
}

impl Preview {
    /// Whether the preview is what an add of these would make.
    fn shows(
        &self,
        (plugin, inputs, place): (&str, &Settings, PanePlace),
        add: &PaletteAdd<'_>,
    ) -> bool {
        self.plugin == plugin
            && self.inputs == *inputs
            && self.place == place
            && self.series == add.series
            && self.series_settings == *add.series_settings
    }
}

impl PaletteLayer {
    /// Applies `effect` if it's one of the palette's adds, and returns `None` for any other,
    /// which the app applies itself.
    ///
    /// - [`PaletteEffect::UpdatePreview`] adds the node to the chart the palette opened over,
    ///   in an undo group it leaves open, after taking back the preview it replaces.
    /// - [`PaletteEffect::PreviewRow`] does the same for the selected row, if its plugin can do
    ///   nothing outside the graph, and otherwise answers [`PaletteAdded::NotPreviewed`].
    /// - [`PaletteAction::AddPlugin`] closes the preview's group if it shows the same values,
    ///   and otherwise adds the node as one undo step.
    /// - [`PaletteEffect::AbandonPreview`] takes the preview back.
    ///
    /// The node goes to the chart focused in the window the palette last opened in. While the
    /// palette is open, the app gives the undo chord to the layer and doesn't call
    /// [`Host::undo`], which would take the preview's edits back under the layer.
    ///
    /// # Errors
    ///
    /// - [`PaletteAddError::NoChart`] if the palette's window shows no chart.
    /// - [`PaletteAddError::NotContained`] for a preview of a plugin that isn't contained (ADR
    ///   0075).
    /// - [`PaletteAddError::Add`] if [`Windows::add_to_chart`] refused the add.
    /// - [`PaletteAddError::NotTakenBack`] if the open preview couldn't be abandoned.
    ///
    /// After a refused preview, no preview is open.
    pub fn apply_add(
        &mut self,
        windows: &mut Windows,
        host: &mut Host,
        effect: &PaletteEffect,
        add: &PaletteAdd<'_>,
    ) -> Option<Result<PaletteAdded, PaletteAddError>> {
        let applied = match effect {
            PaletteEffect::UpdatePreview {
                plugin,
                inputs,
                place,
            } => self.preview(windows, host, (plugin, inputs, *place), add),
            PaletteEffect::PreviewRow {
                plugin,
                inputs,
                place,
            } => self.preview_row(windows, host, (plugin, inputs, *place), add),
            PaletteEffect::Activate(PaletteAction::AddPlugin {
                plugin,
                inputs,
                place,
            }) => self.commit(windows, host, (plugin, inputs, *place), add),
            PaletteEffect::AbandonPreview => self
                .abandon(windows, host)
                .map(|()| PaletteAdded::Abandoned),
            PaletteEffect::Close
            | PaletteEffect::Activate(_)
            | PaletteEffect::QueryChanged { .. }
            | PaletteEffect::DisableSearchAsYouType { .. }
            | PaletteEffect::RunPlan { .. }
            | PaletteEffect::SubmitAsk { .. }
            | PaletteEffect::SymbolSearchChanged(_)
            | PaletteEffect::Rebind(_)
            | PaletteEffect::TogglePin { .. } => return None,
        };
        Some(applied)
    }

    /// Takes the preview back before the app applies an edit that doesn't come from the
    /// palette, such as a symbol arriving over `symbol.1` or a key in another window, so the
    /// edit doesn't join the preview's group (ADR 0075). The form stays open, and adds the
    /// node on Add. Returns whether there was a preview.
    ///
    /// Call it before a save too, autosave or the user's own: [`Host::save_workspace`] refuses
    /// to write a workspace while a preview is open.
    ///
    /// For a symbol from the bus, call it from the `before_edit` hook you pass to
    /// [`Windows::receive`]. `receive` runs the hook only when a symbol is about to change a chart.
    ///
    /// # Errors
    ///
    /// [`PaletteAddError::NotTakenBack`] if the preview couldn't be taken back.
    pub fn before_outside_edit(
        &mut self,
        windows: &mut Windows,
        host: &mut Host,
    ) -> Result<bool, PaletteAddError> {
        // The palette forgets its preview, so Add makes a plain add.
        let _abandon = self.palette.before_external_edit();
        let had = self.preview.is_some();
        self.abandon(windows, host)?;
        Ok(had)
    }

    /// Takes the preview back if its node is among those that failed in `stepped`, the result
    /// of [`Host::step`], and returns whether it did. The app calls it after each step. The box
    /// stays open, and its row or form stays without a preview.
    ///
    /// # Errors
    ///
    /// [`PaletteAddError::NotTakenBack`] if the preview couldn't be taken back.
    pub fn after_step(
        &mut self,
        windows: &mut Windows,
        host: &mut Host,
        stepped: &Result<(), DesktopError>,
    ) -> Result<bool, PaletteAddError> {
        let failed = |node: NodeId| match stepped {
            Err(DesktopError::Step(errors)) => errors.iter().any(|error| error.node() == node),
            Ok(()) | Err(_) => false,
        };
        if self.preview.as_ref().is_some_and(|p| failed(p.added.node)) {
            self.before_outside_edit(windows, host)
        } else {
            Ok(false)
        }
    }

    /// [`Graph::revision`](achart_core::Graph::revision), except that a preview doesn't change
    /// it: neither while it is open nor once it is taken back, if the graph then saves the same
    /// as before it.
    ///
    /// An app that saves when the workspace changed compares this one, so that selecting Add
    /// rows causes no save. Any other edit, before or after the preview ends, gives a number this
    /// hasn't given before for the graph.
    #[must_use]
    pub fn content_revision(&self, host: &Host) -> u64 {
        let revision = host.graph().revision();
        match self.same_content {
            Some(same) if same.revision == revision && same.graph == host.graphs_opened => {
                same.content
            }
            Some(_) | None => revision,
        }
    }

    /// Whether the chart shows a preview of the palette's selected row or form.
    #[must_use]
    pub const fn is_previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Shows the node with `inputs` at `place` in place of the preview, if it doesn't already.
    fn preview(
        &mut self,
        windows: &mut Windows,
        host: &mut Host,
        (plugin, inputs, place): (&str, &Settings, PanePlace),
        add: &PaletteAdd<'_>,
    ) -> Result<PaletteAdded, PaletteAddError> {
        self.forget_another_graphs_preview(host);
        if let Some(preview) = self
            .preview
            .as_ref()
            .filter(|p| p.shows((plugin, inputs, place), add))
        {
            return Ok(PaletteAdded::Previewed(preview.added.clone()));
        }
        self.abandon(windows, host)?;
        if !host.manifest(plugin).is_some_and(is_contained) {
            return Err(PaletteAddError::NotContained(plugin.to_owned()));
        }
        let chart = self.chart(windows)?;
        let defaults = host.saved_defaults(plugin);
        let to_chart = to_chart(add, chart, (plugin, inputs, place), &defaults);
        let before = Box::new(Before {
            graph: host.graph().save(),
            content: self.content_revision(host),
        });
        let added = match windows.begin_add(host, &to_chart) {
            Ok(added) => added,
            Err(error) => {
                self.note_if_unchanged(host, &before);
                return Err(PaletteAddError::Add(error));
            }
        };
        host.previewing = true;
        self.same_content = Some(SameContent::now(host, &before));
        self.preview = Some(Preview {
            before,
            graph: host.graphs_opened,
            added: added.clone(),
            plugin: plugin.to_owned(),
            inputs: inputs.clone(),
            place,
            series: add.series.to_owned(),
            series_settings: add.series_settings.clone(),
        });
        Ok(PaletteAdded::Previewed(added))
    }

    /// Shows what the selected row would add, if its plugin may run before the user picks it.
    fn preview_row(
        &mut self,
        windows: &mut Windows,
        host: &mut Host,
        row: (&str, &Settings, PanePlace),
        add: &PaletteAdd<'_>,
    ) -> Result<PaletteAdded, PaletteAddError> {
        if !host.may_preview_unpicked(row.0) {
            self.abandon(windows, host)?;
            return Ok(PaletteAdded::NotPreviewed);
        }
        match self.preview(windows, host, row, add) {
            Err(
                error @ (PaletteAddError::NotTakenBack(_)
                | PaletteAddError::Add(AddToChartError::NotTakenBack { .. })),
            ) => Err(error),
            Err(
                PaletteAddError::NoChart
                | PaletteAddError::NotContained(_)
                | PaletteAddError::Add(_),
            ) => Ok(PaletteAdded::NotPreviewed),
            Ok(previewed) => Ok(previewed),
        }
    }

    /// Adds the node with `inputs` at `place`: closes the preview's group if it shows them, and
    /// otherwise
    /// takes any preview back and adds the node as one step.
    fn commit(
        &mut self,
        windows: &mut Windows,
        host: &mut Host,
        (plugin, inputs, place): (&str, &Settings, PanePlace),
        add: &PaletteAdd<'_>,
    ) -> Result<PaletteAdded, PaletteAddError> {
        self.forget_another_graphs_preview(host);
        if let Some(preview) = self
            .preview
            .take_if(|p| p.shows((plugin, inputs, place), add))
        {
            host.graph_mut().end_group();
            host.previewing = false;
            self.same_content = None;
            return Ok(PaletteAdded::Added(preview.added));
        }
        self.abandon(windows, host)?;
        let chart = self.chart(windows)?;
        let defaults = host.saved_defaults(plugin);
        let to_chart = to_chart(add, chart, (plugin, inputs, place), &defaults);
        windows
            .add_to_chart(host, &to_chart)
            .map(PaletteAdded::Added)
            .map_err(PaletteAddError::Add)
    }

    /// Takes the preview back, if there is one.
    pub(super) fn abandon(
        &mut self,
        windows: &mut Windows,
        host: &mut Host,
    ) -> Result<(), PaletteAddError> {
        self.forget_another_graphs_preview(host);
        let Some(preview) = self.preview.take() else {
            return Ok(());
        };
        host.previewing = false;
        windows
            .abandon_add(host)
            .map_err(PaletteAddError::NotTakenBack)?;
        self.note_if_unchanged(host, &preview.before);
        Ok(())
    }

    /// Notes that the user has what they had `before` a preview, if the graph saves the same.
    fn note_if_unchanged(&mut self, host: &Host, before: &Before) {
        let unchanged = host.graph().save() == before.graph;
        self.same_content = unchanged.then(|| SameContent::now(host, before));
    }

    /// Forgets a preview whose graph the host replaced, as opening a workspace does.
    fn forget_another_graphs_preview(&mut self, host: &Host) {
        self.preview.take_if(|p| p.graph != host.graphs_opened);
    }

    /// The chart the palette opened over: the one its window focuses.
    pub(super) fn chart(&self, windows: &Windows) -> Result<ChartId, PaletteAddError> {
        self.over
            .and_then(|key| windows.window(key))
            .and_then(crate::ChartWindow::focus)
            .ok_or(PaletteAddError::NoChart)
    }
}

impl SameContent {
    /// The graph as `host` has it, which holds what it held `before`.
    fn now(host: &Host, before: &Before) -> Self {
        Self {
            revision: host.graph().revision(),
            content: before.content,
            graph: host.graphs_opened,
        }
    }
}

/// The add of `plugin` with `inputs` at `place` on `chart`.
pub(super) fn to_chart<'a>(
    add: &PaletteAdd<'a>,
    chart: ChartId,
    (plugin, inputs, place): (&'a str, &'a Settings, PanePlace),
    defaults: &'a SavedDefaults,
) -> AddToChart<'a> {
    AddToChart {
        plugin,
        inputs,
        chart,
        pane: match place {
            PanePlace::Price => PaneChoice::Price,
            PanePlace::New => PaneChoice::New,
        },
        series: add.series,
        series_settings: add.series_settings,
        your_defaults: defaults.as_your_defaults(),
    }
}

#[cfg(test)]
pub(super) mod tests;
