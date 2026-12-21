//! Adding a plugin's node from the palette, and previewing it while its form's values change
//! (ADR 0075).
//!
//! A contained plugin's form adds its node in an undo group the host leaves open, and adds it
//! again as the values change: [`PaletteEffect::UpdatePreview`]. Add closes the group, so the
//! add is one undo step. Leaving the form, closing the palette or the undo chord abandon it:
//! [`PaletteEffect::AbandonPreview`]. An edit from outside the palette abandons it first, which
//! the app asks for with [`PaletteLayer::before_outside_edit`]. Any other plugin's form adds its
//! node once, on Add, without a preview: [`PaletteAction::AddPlugin`] with no group open.

use core::fmt;

use achart_abi::palette::PanePlace;
use achart_core::{AbandonError, ChartId, Settings};
use achart_palette::{PaletteAction, PaletteEffect, is_contained};

use super::PaletteLayer;
use crate::{AddToChart, AddToChartError, AddedToChart, Host, PaneChoice, SavedDefaults, Windows};

/// What the app gives the layer to add a plugin's node from the palette.
#[derive(Clone, Copy, Debug)]
pub struct PaletteAdd<'a> {
    /// The kind of series that draws each `f64` column of the node's outputs, such as
    /// `chart.line`, as [`AddToChart::series`] takes it.
    pub series: &'a str,
}

/// What [`PaletteLayer::apply_add`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteAdded {
    /// The chart shows the node in an undo group that stays open while the form does.
    Previewed(AddedToChart),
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

/// The preview a layer holds: what it added and the values it added it with.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Preview {
    added: AddedToChart,
    plugin: String,
    inputs: Settings,
    place: PanePlace,
}

impl Preview {
    fn shows(&self, plugin: &str, inputs: &Settings, place: PanePlace) -> bool {
        self.plugin == plugin && self.inputs == *inputs && self.place == place
    }
}

impl PaletteLayer {
    /// Applies `effect` if it's one of the palette's adds, and returns `None` for any other,
    /// which the app applies itself.
    ///
    /// - [`PaletteEffect::UpdatePreview`] adds the node to the chart the palette opened over,
    ///   in an undo group it leaves open, after taking back the preview it replaces.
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

    /// Whether the chart shows a preview of the palette's form.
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
        if let Some(preview) = self
            .preview
            .as_ref()
            .filter(|p| p.shows(plugin, inputs, place))
        {
            return Ok(PaletteAdded::Previewed(preview.added.clone()));
        }
        self.abandon(windows, host)?;
        if !host.manifest(plugin).is_some_and(is_contained) {
            return Err(PaletteAddError::NotContained(plugin.to_owned()));
        }
        let chart = self.chart(windows)?;
        let defaults = your_defaults(host, plugin);
        let to_chart = to_chart(add, chart, (plugin, inputs, place), &defaults);
        let added = windows
            .begin_add(host, &to_chart)
            .map_err(PaletteAddError::Add)?;
        self.preview = Some(Preview {
            added: added.clone(),
            plugin: plugin.to_owned(),
            inputs: inputs.clone(),
            place,
        });
        Ok(PaletteAdded::Previewed(added))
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
        if let Some(preview) = self.preview.take_if(|p| p.shows(plugin, inputs, place)) {
            host.graph_mut().end_group();
            return Ok(PaletteAdded::Added(preview.added));
        }
        self.abandon(windows, host)?;
        let chart = self.chart(windows)?;
        let defaults = your_defaults(host, plugin);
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
        if self.preview.take().is_none() {
            return Ok(());
        }
        windows
            .abandon_add(host)
            .map_err(PaletteAddError::NotTakenBack)
    }

    /// The chart the palette opened over: the one its window focuses.
    pub(super) fn chart(&self, windows: &Windows) -> Result<ChartId, PaletteAddError> {
        self.over
            .and_then(|key| windows.window(key))
            .and_then(crate::ChartWindow::focus)
            .ok_or(PaletteAddError::NoChart)
    }
}

/// Your defaults for `plugin` from the host's preferences, for the schema the host loaded it
/// with, or none if the host holds no preferences or the plugin has no schema.
pub(super) fn your_defaults(host: &Host, plugin: &str) -> SavedDefaults {
    match (host.preferences(), host.schema_of(plugin)) {
        (Some(preferences), Ok(schema)) => preferences.your_defaults(plugin, schema),
        (None, _) | (_, Err(_)) => SavedDefaults::default(),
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
        your_defaults: defaults.as_your_defaults(),
    }
}

#[cfg(test)]
pub(super) mod tests;
