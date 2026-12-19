//! The plugin manager: the bundled and installed plugins, what each may do, and removing the
//! installed ones (ADR 0059).

use achart_draw::Point;
use achart_draw::input::{Button, Input, Key, KeyState, NamedKey, PointerAction};
use achart_draw::text::Measure;
use achart_draw::theme::Theme;
use achart_host::Dependent;
use achart_host::manifest::{Orders, Permission};
use achart_view::ControlId;

use super::describe::{PermissionText, describe};
use super::layout::{ButtonKind, Panel, Screen, Tone, scroll_by};
use super::mark::TrustMark;
use crate::LogicalSize;
use crate::install::Listed;

/// The screen that lists the installed plugins with the permissions each was granted, and lets
/// the user review a plugin's permissions or remove it.
///
/// An app that bundles plugins lists them too, with [`with_bundled`](Self::with_bundled). They
/// are drawn under "Built in", above the installed ones under "Installed", and have no buttons:
/// their grants come from the app, so there is nothing for the user to review.
///
/// The manager only asks: a click gives the app a [`ManagerRequest`], and the app opens a
/// [`PermissionPrompt`](crate::PermissionPrompt) or calls
/// [`PluginFolder::remove`](crate::PluginFolder::remove). When that refuses because other
/// plugins need the one being removed, the app calls
/// [`confirm_removal`](Self::confirm_removal), and the manager asks the user whether to remove
/// it anyway.
///
/// When a [`TrustMark`] is set with [`with_trust_mark`](Self::with_trust_mark) (for example
/// from [`Host::trust_mark`](crate::Host::trust_mark)), it is drawn on both the plugin list and
/// the removal confirmation headings.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginManager {
    bundled: Vec<BundledRow>,
    rows: Vec<ManagerRow>,
    stage: ManagerStage,
    /// How far the list has scrolled, in pixels.
    scroll: f32,
    /// The user's trust mark, shown on both the list and removal confirmation headings.
    trust_mark: Option<TrustMark>,
}

/// A plugin the app bundles, as the manager lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundledRow {
    /// The plugin's id.
    pub id: String,
    /// Its version.
    pub version: String,
    /// What the app grants it, each permission in words from [`describe`](crate::describe).
    pub granted: Vec<PermissionText>,
    /// Whether the app can't run without it.
    pub required: bool,
}

/// An installed plugin as the manager lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagerRow {
    /// The plugin's id.
    pub id: String,
    /// What the manager shows about it.
    pub state: RowState,
}

/// What the manager knows about an installed plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowState {
    /// The plugin reads.
    Ready {
        /// Its version.
        version: String,
        /// What it may do, in words: its grants.
        granted: Vec<PermissionText>,
        /// What it asks for that the user hasn't decided on, after an upgrade. The user
        /// reviews its permissions to decide.
        newly_asked: Vec<PermissionText>,
        /// Whether the user decided on this module's permissions. Without a decision it gets
        /// none, and [`newly_asked`](RowState::Ready::newly_asked) holds all it asks for.
        decided: bool,
        /// Whether it asks for live orders and the user allowed paper ones only, so the app
        /// labels it "paper only" (ADR 0020).
        paper_only: bool,
    },
    /// The plugin's module or grants don't read, with why. It can only be removed.
    Unreadable(String),
}

/// What the manager is showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManagerStage {
    /// The list of plugins.
    List,
    /// Asking whether to remove a plugin that others need.
    ConfirmRemove {
        /// The plugin to remove.
        id: String,
        /// The plugins that would be left without a service they need.
        left_without: Vec<String>,
    },
}

/// What the user asked the manager for, which the app carries out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManagerRequest {
    /// Show the permission prompt for this plugin, to review what it may do.
    Review(String),
    /// Remove this plugin, with [`PluginFolder::remove`](crate::PluginFolder::remove).
    Remove(String),
    /// Remove this plugin although others need it, with
    /// [`PluginFolder::remove_anyway`](crate::PluginFolder::remove_anyway).
    RemoveAnyway(String),
    /// Close the manager.
    Close,
}

/// What [`PluginManager::input`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManagerResponse {
    /// Whether the manager changed, so the window should draw it again.
    pub redraw: bool,
    /// What the user asked for, if anything.
    pub request: Option<ManagerRequest>,
}

// The manager's controls. Each row has a review and a remove button, whose ids follow
// `FIRST_ROW` two by two.
const REMOVE_ANYWAY: ControlId = ControlId(0);
const KEEP: ControlId = ControlId(1);
const CLOSE: ControlId = ControlId(2);
const FIRST_ROW: u64 = 100;

impl PluginManager {
    /// A manager listing the plugins of [`PluginFolder::list`](crate::PluginFolder::list).
    #[must_use]
    pub fn new(listed: &[Listed]) -> Self {
        Self {
            bundled: Vec::new(),
            rows: listed.iter().map(row).collect(),
            stage: ManagerStage::List,
            scroll: 0.0,
            trust_mark: None,
        }
    }

    /// Lists the plugins the app bundles, `bundled`, above the installed ones.
    #[must_use]
    pub fn with_bundled(mut self, bundled: Vec<BundledRow>) -> Self {
        self.bundled = bundled;
        self
    }

    /// Sets the user's [`TrustMark`] on this manager, such as from
    /// [`Host::trust_mark`](crate::Host::trust_mark).
    #[must_use]
    pub fn with_trust_mark(mut self, mark: Option<TrustMark>) -> Self {
        self.trust_mark = mark;
        self
    }

    /// Replaces or clears the [`TrustMark`] shown on this manager.
    pub fn set_trust_mark(&mut self, mark: Option<TrustMark>) {
        self.trust_mark = mark;
    }

    /// The [`TrustMark`] shown on this manager, if set.
    #[must_use]
    pub fn trust_mark(&self) -> Option<&TrustMark> {
        self.trust_mark.as_ref()
    }

    /// The plugins the app bundles, as given to [`with_bundled`](Self::with_bundled).
    #[must_use]
    pub fn bundled(&self) -> &[BundledRow] {
        &self.bundled
    }

    /// The installed plugins, by id.
    #[must_use]
    pub fn rows(&self) -> &[ManagerRow] {
        &self.rows
    }

    /// What the manager is showing.
    #[must_use]
    pub fn stage(&self) -> &ManagerStage {
        &self.stage
    }

    /// Asks the user whether to remove `id` although `dependents` need it, after
    /// [`PluginFolder::remove`](crate::PluginFolder::remove) refused with them.
    pub fn confirm_removal(&mut self, id: &str, dependents: &[Dependent]) {
        self.stage = ManagerStage::ConfirmRemove {
            id: id.to_owned(),
            left_without: dependents
                .iter()
                .map(|dependent| dependent.plugin.clone())
                .collect(),
        };
    }

    /// Goes back to the list from asking about a removal.
    pub fn cancel(&mut self) {
        self.stage = ManagerStage::List;
    }

    /// Applies `input` to the manager drawn by [`draw`](Self::draw) with `theme` in a window of
    /// `size` and its text measured by `measure`: a click on a button, a wheel that scrolls the
    /// list, or Escape, which goes back from asking about a removal.
    pub fn input(
        &mut self,
        input: &Input,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> ManagerResponse {
        match input {
            Input::Pointer(event) => match event.action {
                PointerAction::Pressed(Button::Primary) => {
                    self.click(theme, size, measure, event.point)
                }
                PointerAction::Pressed(_)
                | PointerAction::Released(_)
                | PointerAction::Moved
                | PointerAction::Left => ManagerResponse::default(),
            },
            // Only the list scrolls; asking about a removal doesn't.
            Input::Wheel(event) => {
                let redraw = match self.stage {
                    ManagerStage::List => {
                        let max = self.draw(theme, size, measure).max_scroll;
                        scroll_by(&mut self.scroll, event.delta, max)
                    }
                    ManagerStage::ConfirmRemove { .. } => false,
                };
                ManagerResponse {
                    redraw,
                    request: None,
                }
            }
            Input::Key(event) => {
                let escape =
                    event.key == Key::Named(NamedKey::Escape) && event.state == KeyState::Pressed;
                let confirming = matches!(self.stage, ManagerStage::ConfirmRemove { .. });
                if escape && confirming {
                    self.cancel();
                }
                ManagerResponse {
                    redraw: escape && confirming,
                    request: None,
                }
            }
            Input::Touch(_) => ManagerResponse::default(),
        }
    }

    /// The manager in a window of `size`, with the colours and sizes of `theme`'s tokens, laid
    /// out with `achart-ui` and its text measured by `measure`, such as [`Host::measurer`].
    ///
    /// [`Host::measurer`]: crate::Host::measurer
    #[must_use]
    pub fn draw(&self, theme: &Theme, size: LogicalSize<u32>, measure: &dyn Measure) -> Screen {
        match &self.stage {
            ManagerStage::List => self.draw_list(theme, size, measure),
            ManagerStage::ConfirmRemove { id, left_without } => {
                let panel = Panel::new(theme, measure, size, 0.0, self.trust_mark.as_ref());
                draw_confirm_remove(panel, id, left_without)
            }
        }
    }

    fn draw_list(&self, theme: &Theme, size: LogicalSize<u32>, measure: &dyn Measure) -> Screen {
        let mut panel = Panel::new(theme, measure, size, self.scroll, self.trust_mark.as_ref());
        panel.heading("Plugins");
        if !self.bundled.is_empty() {
            panel.heading("Built in");
            for bundled in &self.bundled {
                panel.gap();
                draw_bundled(&mut panel, bundled);
            }
            panel.gap();
            panel.heading("Installed");
        }
        if self.rows.is_empty() {
            panel.text("No plugins are installed.", Tone::Muted);
        }
        for (index, row) in self.rows.iter().enumerate() {
            panel.gap();
            draw_row(&mut panel, row);
            let (review, remove) = row_ids(index);
            // A row's buttons sit in the list, where they scroll with the row.
            let remove = (remove, "Remove", ButtonKind::Secondary);
            match row.state {
                RowState::Ready { .. } => panel.buttons(&[
                    (review, "Review permissions", ButtonKind::Secondary),
                    remove,
                ]),
                RowState::Unreadable(_) => panel.buttons(&[remove]),
            }
        }
        panel.finish(&[(CLOSE, "Close", ButtonKind::Primary)])
    }

    fn click(
        &mut self,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
        point: Point,
    ) -> ManagerResponse {
        let Some(control) = self.draw(theme, size, measure).control_at(point) else {
            return ManagerResponse::default();
        };
        if let ManagerStage::ConfirmRemove { id, .. } = &self.stage {
            let request =
                (control == REMOVE_ANYWAY).then(|| ManagerRequest::RemoveAnyway(id.clone()));
            self.cancel();
            return ManagerResponse {
                redraw: true,
                request,
            };
        }
        if control == CLOSE {
            return ManagerResponse {
                redraw: false,
                request: Some(ManagerRequest::Close),
            };
        }
        let ControlId(id) = control;
        let Some((index, remove)) = id
            .checked_sub(FIRST_ROW)
            .and_then(|offset| Some((usize::try_from(offset / 2).ok()?, offset % 2 == 1)))
        else {
            return ManagerResponse::default();
        };
        let Some(row) = self.rows.get(index) else {
            return ManagerResponse::default();
        };
        let request = if remove {
            ManagerRequest::Remove(row.id.clone())
        } else {
            ManagerRequest::Review(row.id.clone())
        };
        ManagerResponse {
            redraw: false,
            request: Some(request),
        }
    }
}

fn row(listed: &Listed) -> ManagerRow {
    let state = match &listed.plugin {
        Ok(plugin) => {
            let grants = plugin.grants();
            let asks_live = plugin
                .file
                .manifest()
                .permissions
                .contains(&Permission::Orders(Orders::Live));
            RowState::Ready {
                version: plugin.file.manifest().version.clone(),
                granted: grants.permissions().iter().map(describe).collect(),
                newly_asked: plugin.newly_asked().iter().map(describe).collect(),
                decided: plugin.approval.is_some(),
                paper_only: asks_live && grants.orders() == Some(Orders::Paper),
            }
        }
        Err(error) => RowState::Unreadable(error.to_string()),
    };
    ManagerRow {
        id: listed.id.clone(),
        state,
    }
}

fn draw_bundled(panel: &mut Panel<'_>, bundled: &BundledRow) {
    let BundledRow {
        id,
        version,
        granted,
        required,
    } = bundled;
    let label = if *required {
        format!("{id} {version}, required")
    } else {
        format!("{id} {version}")
    };
    panel.text(&label, Tone::Normal);
    draw_granted(panel, granted);
}

fn draw_row(panel: &mut Panel<'_>, row: &ManagerRow) {
    match &row.state {
        RowState::Ready {
            version,
            granted,
            newly_asked,
            decided,
            paper_only,
        } => {
            let label = if *paper_only {
                format!("{} {version}, paper only", row.id)
            } else {
                format!("{} {version}", row.id)
            };
            panel.text(&label, Tone::Normal);
            draw_granted(panel, granted);
            if !newly_asked.is_empty() {
                let note = if *decided {
                    "Asks for more since you approved it. Review it to decide:"
                } else {
                    "You haven't decided what it may do. Review it to decide:"
                };
                panel.text(note, Tone::Warning);
                for text in newly_asked {
                    panel.detail(&text.summary);
                }
            }
        }
        RowState::Unreadable(reason) => {
            panel.text(&row.id, Tone::Normal);
            panel.text(&format!("Doesn't load: {reason}"), Tone::Warning);
        }
    }
}

fn draw_granted(panel: &mut Panel<'_>, granted: &[PermissionText]) {
    if granted.is_empty() {
        panel.detail("May do nothing beyond computing on its inputs.");
    }
    for text in granted {
        panel.detail(&text.summary);
    }
}

fn draw_confirm_remove(mut panel: Panel<'_>, id: &str, left_without: &[String]) -> Screen {
    panel.heading(&format!("Remove {id}?"));
    panel.gap();
    panel.text(
        "These plugins need a service only it provides, and stop working without it:",
        Tone::Warning,
    );
    for plugin in left_without {
        panel.detail(plugin);
    }
    panel.finish_unscrolled(&[
        (KEEP, "Keep it", ButtonKind::Secondary),
        (REMOVE_ANYWAY, "Remove anyway", ButtonKind::Primary),
    ])
}

/// The ids of row `index`'s review and remove buttons.
fn row_ids(index: usize) -> (ControlId, ControlId) {
    let first = u64::try_from(index)
        .ok()
        .and_then(|index| index.checked_mul(2))
        .and_then(|offset| offset.checked_add(FIRST_ROW))
        .unwrap_or(u64::MAX - 1);
    (ControlId(first), ControlId(first.saturating_add(1)))
}

#[cfg(test)]
mod tests;
