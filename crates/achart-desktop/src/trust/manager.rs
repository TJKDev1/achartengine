//! The plugin manager: the bundled and installed plugins, what each may do, removing the
//! installed ones, and removing and restoring the bundled ones (ADR 0059).

use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, NamedKey, PointerAction, PointerEvent, TextEvent,
};
use achart_draw::text::Measure;
use achart_draw::theme::{Lengths, Theme};
use achart_host::Dependent;
use achart_host::manifest::{Orders, Permission};
use achart_ui::{Response, Ui, Widget};
use achart_view::ControlId;

use bundled::{CANCEL, CONFIRM, Confirming, FieldMessage, INSTALL, RESTORE_DEFAULTS, UNDO};

use super::describe::{PermissionText, describe};
use super::layout::{ButtonKind, Panel, Screen, Tone, contains, scroll_by};
use super::mark::TrustMark;
use crate::LogicalSize;
use crate::install::Listed;

/// The screen that lists the installed plugins with the permissions each was granted, and lets
/// the user review a plugin's permissions or remove it.
///
/// An app that bundles plugins lists them too, with [`with_bundled`](Self::with_bundled). They
/// are drawn under "Built in", above the installed ones under "Installed". The app gives them
/// their grants, so their rows have no review button. Each has Remove, or Restore once removed,
/// and the footer has Restore defaults (#693). Remove first asks as the row's [`ConfirmLevel`]
/// says, then gives the app [`ManagerRequest::RemoveBundled`] and shows "Removed X" with Undo.
/// After the app acts on a request it hands the manager the new rows with
/// [`set_bundled`](Self::set_bundled).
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
    /// The bundled row whose removal the user is confirming, if any.
    confirming: Option<Confirming>,
    /// The id of the bundled plugin the user removed last, whose row shows Undo while it stays
    /// removed.
    toast: Option<String>,
    /// The id of the bundled plugin whose permissions show under its row, after a click on its
    /// name.
    expanded: Option<String>,
}

/// A plugin the app bundles, as the manager lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundledRow {
    /// The plugin's id.
    pub id: String,
    /// Its name as the row shows it, such as "Candles".
    pub name: String,
    /// What kind of plugin it is in a word, such as "Series" or "Data".
    pub kind: String,
    /// Its version.
    pub version: String,
    /// What the app grants it. The row tags it Network if it may reach the network, and a
    /// click on its name lists every grant in words from [`describe`](crate::describe) under it.
    pub granted: Vec<Permission>,
    /// Whether the app marks it required, which the row says.
    pub required: bool,
    /// Whether it is loaded or the user removed it.
    pub state: BundledState,
    /// How much the workspace uses it, in a few words such as "4 charts", or empty.
    pub usage: String,
    /// What removing it does, one or two short lines such as "Bars leave all 4 charts". A
    /// confirmation in the row shows the first.
    pub effects: Vec<String>,
    /// How the manager confirms its removal.
    pub confirm: ConfirmLevel,
}

/// Whether a bundled plugin is loaded or removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BundledState {
    /// It runs; its row offers Remove.
    Loaded,
    /// The user removed it; its row offers Restore.
    Removed,
}

/// How the plugin manager confirms removing a bundled plugin, as the app decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmLevel {
    /// Remove at once, with Undo after.
    None,
    /// Turn the row into a confirmation: the first effect line, Cancel and Remove.
    Ask,
    /// Show every effect line and a field, and take Remove only once the user typed the
    /// plugin's name exactly.
    TypeName,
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

/// The window the manager is drawn in: its theme, its size and what measures its text.
#[derive(Clone, Copy)]
struct ManagerWindow<'a> {
    theme: &'a Theme,
    size: LogicalSize<u32>,
    measure: &'a dyn Measure,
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
    /// Remove this bundled plugin, which the user confirmed as its row asked, keeping their work
    /// with it ([`Host::unload_plugin_keeping`](crate::Host::unload_plugin_keeping)).
    RemoveBundled(String),
    /// Load this removed bundled plugin again, from its Restore or Undo.
    RestoreBundled(String),
    /// Load every removed bundled plugin again.
    RestoreDefaults,
    /// Start installing a plugin, from the heading's Install…
    Install,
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
            confirming: None,
            toast: None,
            expanded: None,
        }
    }

    /// Lists the plugins the app bundles, `bundled`, above the installed ones.
    #[must_use]
    pub fn with_bundled(mut self, bundled: Vec<BundledRow>) -> Self {
        self.bundled = bundled;
        self
    }

    /// Replaces the bundled rows with `bundled`, after the app acted on a request, keeping where
    /// the user is: a confirmation stays open while its plugin is still loaded, and the toast
    /// stays while its plugin is still removed.
    pub fn set_bundled(&mut self, bundled: Vec<BundledRow>) {
        let state_of = |id: &str| bundled.iter().find(|row| row.id == id).map(|row| row.state);
        if let Some(confirming) = &self.confirming
            && state_of(&confirming.id) != Some(BundledState::Loaded)
        {
            self.confirming = None;
        }
        if let Some(id) = &self.toast
            && state_of(id) != Some(BundledState::Removed)
        {
            self.toast = None;
        }
        if let Some(id) = &self.expanded
            && state_of(id).is_none()
        {
            self.expanded = None;
        }
        self.bundled = bundled;
    }

    /// Replaces the installed rows with those of `listed`, such as after an install or a
    /// removal.
    pub fn set_installed(&mut self, listed: &[Listed]) {
        self.rows = listed.iter().map(row).collect();
        if let ManagerStage::ConfirmRemove { id, .. } = &self.stage
            && !self.rows.iter().any(|row| row.id == *id)
        {
            self.cancel();
        }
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
        self.confirming = None;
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
        let window = ManagerWindow {
            theme,
            size,
            measure,
        };
        if let Input::Pointer(event) = input
            && let Some(response) = self.field_pointer(event, window)
        {
            return response;
        }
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
            Input::Key(event) => self.key(event, input, window),
            Input::Touch(_) => ManagerResponse::default(),
        }
    }

    /// What key `event`, the whole of `input`, does: Escape goes back from a confirmation, Enter
    /// confirms one in the row, and a typed confirmation's field takes the rest.
    fn key(
        &mut self,
        event: &KeyEvent,
        input: &Input,
        window: ManagerWindow<'_>,
    ) -> ManagerResponse {
        let pressed = |named| event.key == Key::Named(named) && event.state == KeyState::Pressed;
        let redrawn = ManagerResponse {
            redraw: true,
            request: None,
        };
        if let ManagerStage::ConfirmRemove { .. } = self.stage {
            if pressed(NamedKey::Escape) {
                self.cancel();
                return redrawn;
            }
            return ManagerResponse::default();
        }
        let Some((id, level)) = self.confirming_row() else {
            // With nothing open, Escape closes the manager, as its × does; the app stops drawing
            // it, so nothing needs drawing again.
            if pressed(NamedKey::Escape) {
                return ManagerResponse {
                    redraw: false,
                    request: Some(ManagerRequest::Close),
                };
            }
            return ManagerResponse::default();
        };
        if pressed(NamedKey::Escape) {
            self.confirming = None;
            return redrawn;
        }
        match level {
            ConfirmLevel::TypeName => self.field_input(window, |ui, tree, lengths| {
                ui.input(tree, input, lengths, window.measure)
            }),
            ConfirmLevel::Ask if pressed(NamedKey::Enter) => {
                self.confirming = None;
                self.remove_bundled(id)
            }
            ConfirmLevel::Ask | ConfirmLevel::None => ManagerResponse::default(),
        }
    }

    /// The id and confirm level of the bundled row being confirmed, while the list shows.
    fn confirming_row(&self) -> Option<(String, ConfirmLevel)> {
        let confirming = self.confirming.as_ref()?;
        let row = self.bundled.iter().find(|row| row.id == confirming.id)?;
        Some((row.id.clone(), row.confirm))
    }

    /// Applies text the input method composed or committed (ADR 0009) to the field of a typed
    /// confirmation, if one is open: the app passes the window's text events here while the
    /// manager is open.
    pub fn text(
        &mut self,
        event: &TextEvent,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> ManagerResponse {
        let window = ManagerWindow {
            theme,
            size,
            measure,
        };
        self.field_input(window, |ui, tree, lengths| {
            ui.text(tree, event, lengths, measure)
        })
    }

    /// Hands pointer `event` to the open typed confirmation's field when it lands on the field,
    /// so a click there gives the field the keyboard and puts its caret under the pointer.
    /// Returns `None` for an event that goes on to the rest of the manager.
    fn field_pointer(
        &mut self,
        event: &PointerEvent,
        window: ManagerWindow<'_>,
    ) -> Option<ManagerResponse> {
        let (_, ConfirmLevel::TypeName) = self.confirming_row()? else {
            return None;
        };
        let place = self.draw(window.theme, window.size, window.measure).field?;
        if !contains(place.rect, event.point) {
            return None;
        }
        let moved = Input::Pointer(PointerEvent {
            action: event.action,
            point: Point::new(
                event.point.x - place.offset.x,
                event.point.y - place.offset.y,
            ),
            modifiers: event.modifiers,
        });
        Some(self.field_input(window, |ui, tree, lengths| {
            ui.input(tree, &moved, lengths, window.measure)
        }))
    }

    /// Feeds the open typed confirmation's field one event through `dispatch`, and acts on what
    /// it sent: an edit, Enter, which removes once the name matches, or Cancel.
    fn field_input(
        &mut self,
        window: ManagerWindow<'_>,
        dispatch: impl FnOnce(
            &mut Ui,
            &Widget<'static, FieldMessage>,
            &Lengths,
        ) -> Response<FieldMessage>,
    ) -> ManagerResponse {
        if self.stage != ManagerStage::List {
            return ManagerResponse::default();
        }
        let Some(confirming) = self.confirming.as_mut() else {
            return ManagerResponse::default();
        };
        let Some(row) = self.bundled.iter().find(|row| row.id == confirming.id) else {
            return ManagerResponse::default();
        };
        if row.confirm != ConfirmLevel::TypeName {
            return ManagerResponse::default();
        }
        let response = bundled::field_input(confirming, row, window, dispatch);
        let mut redraw = response.redraw;
        for message in response.messages {
            redraw = true;
            match message {
                FieldMessage::Edit(text) => confirming.typed = text,
                FieldMessage::Cancel => {
                    self.confirming = None;
                    break;
                }
                FieldMessage::Submit if bundled::names(row, &confirming.typed) => {
                    let id = row.id.clone();
                    self.confirming = None;
                    return self.remove_bundled(id);
                }
                FieldMessage::Submit => {}
            }
        }
        ManagerResponse {
            redraw,
            request: None,
        }
    }

    /// Asks the app to remove bundled plugin `id`, and keeps its toast for when the app has
    /// removed it.
    fn remove_bundled(&mut self, id: String) -> ManagerResponse {
        self.toast = Some(id.clone());
        ManagerResponse {
            redraw: true,
            request: Some(ManagerRequest::RemoveBundled(id)),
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
        panel.heading_with_buttons(
            "Plugins",
            &[
                (INSTALL, "Install…", ButtonKind::Quiet),
                (CLOSE, "Close", ButtonKind::Close),
            ],
        );
        if !self.bundled.is_empty() {
            let shown = bundled::Shown {
                confirming: self.confirming.as_ref(),
                toast: self.toast.as_deref(),
                expanded: self.expanded.as_deref(),
            };
            bundled::draw_rows(&mut panel, &self.bundled, shown);
            panel.gap();
            bundled::section(&mut panel, "Installed", Some(self.rows.len()));
        }
        // With bundled rows above, the Installed section's count says there are none.
        if self.rows.is_empty() && self.bundled.is_empty() {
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
        if self.bundled.is_empty() {
            panel.finish(&[])
        } else {
            panel.footer_label(&format!("{} built in", self.bundled.len()));
            panel.finish(&[(RESTORE_DEFAULTS, "Restore defaults", ButtonKind::Link)])
        }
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
        if let Some(response) = self.click_bundled(control) {
            return response;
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

    /// What a click on `control` does if it is one of the bundled rows' controls, or the footer's
    /// Restore defaults.
    fn click_bundled(&mut self, control: ControlId) -> Option<ManagerResponse> {
        let asked = |request| {
            Some(ManagerResponse {
                redraw: true,
                request: Some(request),
            })
        };
        match control {
            INSTALL => return asked(ManagerRequest::Install),
            RESTORE_DEFAULTS => return asked(ManagerRequest::RestoreDefaults),
            UNDO => {
                let id = self.toast.take()?;
                return asked(ManagerRequest::RestoreBundled(id));
            }
            CANCEL => {
                self.confirming = None;
                return Some(ManagerResponse {
                    redraw: true,
                    request: None,
                });
            }
            CONFIRM => {
                let id = self.confirming.take()?.id;
                return Some(self.remove_bundled(id));
            }
            _ => {}
        }
        if let Some(row) = bundled::details_of(control).and_then(|index| self.bundled.get(index)) {
            let id = row.id.clone();
            self.expanded = (self.expanded.as_ref() != Some(&id)).then_some(id);
            return Some(ManagerResponse {
                redraw: true,
                request: None,
            });
        }
        let row = self.bundled.get(bundled::row_of(control)?)?;
        let id = row.id.clone();
        match (row.state, row.confirm) {
            (BundledState::Removed, _) => {
                // The row's Undo and Restore both load it again; either ends the toast.
                if self.toast.as_ref() == Some(&id) {
                    self.toast = None;
                }
                asked(ManagerRequest::RestoreBundled(id))
            }
            (BundledState::Loaded, ConfirmLevel::None) => Some(self.remove_bundled(id)),
            (BundledState::Loaded, ConfirmLevel::Ask | ConfirmLevel::TypeName) => {
                self.confirming = Some(Confirming::new(&id));
                Some(ManagerResponse {
                    redraw: true,
                    request: None,
                })
            }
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

mod bundled;

#[cfg(test)]
mod tests;
