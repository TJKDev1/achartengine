//! The preview of the selected Add row, before the user picks it (ADR 0075's amendment for #849).

use alloc::string::String;
use alloc::vec::Vec;

use achart_abi::palette::PanePlace;
use achart_core::{Settings, Timestamp};

use super::{Palette, PaletteEffect, PaletteLevel};
use crate::form::{FormState, FormTarget};
use crate::policy::previews_before_a_pick;
use crate::rows::{PaletteAction, QueryContext};

/// How long the selection rests on an Add row before its preview starts, in nanoseconds: 0.25
/// seconds. Moving through the rows then adds no node for each row passed.
pub const PREVIEW_REST_NANOS: i64 = 250_000_000;

/// What an Add row would add.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowAdd {
    plugin: String,
    inputs: Settings,
    place: PanePlace,
}

/// How far the preview of the selected Add row has come.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowPreview {
    /// The selection came to the row at `since`.
    Resting {
        /// What the row would add.
        add: RowAdd,
        /// When the selection came to it.
        since: Timestamp,
    },
    /// The host was asked to show it.
    Shown(RowAdd),
    /// It was added or taken back while its row stayed selected, so it doesn't start again until
    /// the selection has moved.
    Done(RowAdd),
}

impl Palette {
    /// Moves the preview on after an event that returned `effects`: takes it back when its row is
    /// no longer selected, and starts resting on a newly selected Add row. `before` is the
    /// preview as the event found it.
    ///
    /// Taking it back goes before the other effects, so that nothing they run joins the preview's
    /// undo group.
    pub(super) fn follow_selection(
        &mut self,
        before: Option<RowPreview>,
        mut effects: Vec<PaletteEffect>,
        ctx: &QueryContext<'_>,
    ) -> Vec<PaletteEffect> {
        let selected = self.selected_add(ctx);
        let stays = selected.is_some() && selected.as_ref() == before.as_ref().map(RowPreview::add);
        let runs_an_action = effects
            .iter()
            .any(|effect| matches!(effect, PaletteEffect::Activate(_)));
        let mut ended = false;
        if let Some(RowPreview::Shown(add)) = &before {
            ended = !stays || runs_an_action;
            if ended && !self.keeps_preview(add, &effects) {
                effects.insert(0, PaletteEffect::AbandonPreview);
            }
        }
        self.state.row_preview = match (selected, before) {
            (Some(add), _) if stays && ended => Some(RowPreview::Done(add)),
            (Some(_), before) if stays => before,
            (Some(add), _) => Some(RowPreview::Resting {
                add,
                since: ctx.now,
            }),
            (None, _) => None,
        };
        effects
    }

    /// Whether the preview of `add` lives on past its row: `effects` make it the add, or the
    /// row's form took it over.
    fn keeps_preview(&self, add: &RowAdd, effects: &[PaletteEffect]) -> bool {
        let form_previews =
            matches!(&self.state.level, PaletteLevel::Form { state, .. } if state.preview_active);
        form_previews || effects.iter().any(|effect| add.is_picked_by(effect))
    }

    /// Starts the preview of the row the selection has rested on for [`PREVIEW_REST_NANOS`].
    pub(super) fn start_rested_preview(&mut self, now: Timestamp) -> Option<PaletteEffect> {
        let Some(RowPreview::Resting { add, since }) = &self.state.row_preview else {
            return None;
        };
        if now.0.saturating_sub(since.0) < PREVIEW_REST_NANOS {
            return None;
        }
        let add = add.clone();
        let RowAdd {
            plugin,
            inputs,
            place,
        } = add.clone();
        self.state.row_preview = Some(RowPreview::Shown(add));
        Some(PaletteEffect::PreviewRow {
            plugin,
            inputs,
            place,
        })
    }

    /// Ends the row's preview if the host shows one, and returns whether it did. The row then
    /// stays without a preview while it is selected.
    pub(super) fn end_row_preview(&mut self) -> bool {
        let Some(RowPreview::Shown(add)) = &self.state.row_preview else {
            return false;
        };
        self.state.row_preview = Some(RowPreview::Done(add.clone()));
        true
    }

    /// What the selected row would add, if it is an Add row of a plugin that may run before the
    /// user picks it.
    fn selected_add(&self, ctx: &QueryContext<'_>) -> Option<RowAdd> {
        if !self.state.open || !matches!(self.state.level, PaletteLevel::Search) {
            return None;
        }
        let (plugin, inputs, place, opens_form) = match &self.state.selected_row()?.action {
            PaletteAction::AddPlugin {
                plugin,
                inputs,
                place,
            } => (plugin, inputs, *place, false),
            PaletteAction::OpenAddForm {
                plugin,
                inputs,
                place,
            } => (plugin, inputs, *place, true),
            PaletteAction::RunAppCommand { .. }
            | PaletteAction::RunPluginCommand { .. }
            | PaletteAction::OpenCommandForm { .. }
            | PaletteAction::OpenCatalogEntry { .. }
            | PaletteAction::OpenSymbol { .. }
            | PaletteAction::SetAppSetting { .. }
            | PaletteAction::SetNodeSetting { .. }
            | PaletteAction::SetSeriesSetting { .. }
            | PaletteAction::SetDefaultSetting { .. }
            | PaletteAction::OpenSettingInForm { .. }
            | PaletteAction::OpenWorkspace { .. }
            | PaletteAction::SearchProviderOnce { .. }
            | PaletteAction::RetryProvider { .. }
            | PaletteAction::SubmitAsk { .. }
            | PaletteAction::ReviewPlugin { .. }
            | PaletteAction::UseScope { .. }
            | PaletteAction::SearchAllSources
            | PaletteAction::NoOp => return None,
        };
        let listed = ctx
            .sources
            .add_plugins
            .iter()
            .find(|listed| listed.plugin_id == *plugin)?;
        if !previews_before_a_pick(&listed.manifest) {
            return None;
        }
        let inputs = if opens_form {
            // The values the form would open with, so that opening it keeps the preview.
            let target = FormTarget::AddPlugin {
                plugin_id: plugin.clone(),
                plugin_name: listed.name.clone(),
                contained: true,
                place,
            };
            FormState::new(target, listed.schema.clone(), inputs).values
        } else {
            inputs.clone()
        };
        Some(RowAdd {
            plugin: plugin.clone(),
            inputs,
            place,
        })
    }
}

impl RowPreview {
    fn add(&self) -> &RowAdd {
        match self {
            Self::Resting { add, .. } | Self::Shown(add) | Self::Done(add) => add,
        }
    }
}

impl RowAdd {
    fn is_picked_by(&self, effect: &PaletteEffect) -> bool {
        matches!(
            effect,
            PaletteEffect::Activate(PaletteAction::AddPlugin { plugin, inputs, place })
                if *plugin == self.plugin && *inputs == self.inputs && *place == self.place
        )
    }
}
