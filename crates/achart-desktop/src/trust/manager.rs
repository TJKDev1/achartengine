//! The plugin manager: the bundled and installed plugins, what each may do, removing the
//! installed ones, and removing and restoring the bundled ones (ADR 0059).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, NamedKey, PointerAction, PointerEvent, TextEvent,
};
use achart_draw::text::Measure;
use achart_draw::theme::{Lengths, Theme};
use achart_host::manifest::{Orders, Permission};
use achart_host::{Dependent, StopReason};
use achart_ui::{Icon, Response, Ui, Widget};
use achart_view::ControlId;

use bundled::{
    CANCEL, CONFIRM, Confirming, FieldMessage, INSTALL, INSTALL_FIRST, RESTORE_DEFAULTS, UNDO,
};

use page::{Group, Page};

use super::describe::{PermissionText, describe_briefly};
use super::layout::{ButtonKind, Panel, Screen, Span, Tone, contains, scroll_by};
use super::mark::TrustMark;
use crate::install::Listed;
use crate::{DOUBLE_CLICK, LogicalSize};

/// The screen that lists the plugins, and shows what each may do, what it logged and what it says
/// about itself on a page of its own (#921).
///
/// A click on a plugin's name opens its page in the list's place, and the arrow in the header goes
/// back to the list, which is where it was. The app calls [`read_log`](Self::read_log) for the
/// page's log and for which plugins the host stopped.
///
/// An app that bundles plugins lists them too, with [`with_bundled`](Self::with_bundled). They
/// are drawn under "Built in", above the installed ones under "Installed". The app gives them
/// their grants, so their pages have no Review button. Each has Remove, or Restore once removed,
/// and the footer has Restore defaults (#693). Remove first asks as the row's [`ConfirmLevel`]
/// says, then gives the app [`ManagerRequest::RemoveBundled`] and shows "Removed X" with Undo.
/// After the app acts on a request it hands the manager the new rows with
/// [`set_bundled`](Self::set_bundled).
///
/// Remove has no outline until the pointer or the keyboard is in its row, so a list of them stays
/// calm. Fingers don't hover, so after a touch every Remove has one (#1007).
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
    /// The page of one plugin, which is open over the list after a click on its name.
    page: Option<Page>,
    /// Why the host stopped each plugin it stopped, by the plugin's id.
    stops: BTreeMap<String, StopReason>,
    /// Where the pointer is, so the row and the control under it are drawn hovered.
    pointer: Option<Point>,
    /// Whether the last input was a finger's, which hovers over nothing.
    touched: bool,
    /// The last press, until the pointer moves away from it.
    press: Option<Press>,
    /// The last press that did something, while quick presses there are ignored.
    acted: Option<Acted>,
    /// The control with the keyboard, once a key moved it.
    focus: Option<ControlId>,
    /// The control that gets the keyboard back when the question about a removal closes.
    asked_from: Option<ControlId>,
    /// When Enter last did something or a click opened a question, or when Enter was last ignored
    /// since it came too soon after that.
    entered: Option<Duration>,
    /// Whether Space pressed a button and is still down, so its text isn't for the field that the
    /// press may have opened.
    space_pressed: bool,
}

/// A press that did something, which the manager ignores quick presses after.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Acted {
    at: Point,
    /// When there was last a press there, that one or an ignored one after it.
    last_press: Duration,
}

/// A press on the manager: where it was, the window's size, and where the card was.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Press {
    at: Point,
    window: LogicalSize<u32>,
    card: Span,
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
    /// What the app grants it. The row tags it Network if it may reach the network, and its page
    /// lists every grant in words.
    pub granted: Vec<Permission>,
    /// Whether the app marks it required, which the row says.
    pub required: bool,
    /// Whether it is loaded or the user removed it.
    pub state: BundledState,
    /// The icon before its name, if the app gives one. When any row has one, the names of the
    /// others still line up with its.
    pub icon: Option<Icon>,
    /// What it adds, in a short line such as "Draws prices as candlesticks", or empty. The row
    /// shows it under the name.
    pub summary: String,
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
        /// The name its manifest gives it, or its id if it gives none. Two plugins may share a
        /// name, and a plugin picks its own, so the manager shows the id under it
        /// when the two differ.
        name: String,
        /// Its version.
        version: String,
        /// Who its manifest says made it, if it does. It is the plugin's own claim.
        author: Option<String>,
        /// What its manifest says it does, if it does, in the plugin's own words.
        summary: Option<String>,
        /// Whether it may reach the network.
        network: bool,
        /// What it may do, in words: its grants, with the servers, keys and topics they cover.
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
    /// The list of plugins, or the page of one of them
    /// ([`shown_plugin`](PluginManager::shown_plugin)).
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

/// What the pointer is over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Hovered {
    control: Option<ControlId>,
    /// The plugin's row, by its Remove or Restore button.
    row: Option<ControlId>,
}

impl Hovered {
    /// What is at `pointer` on `screen`.
    fn at(screen: &Screen, pointer: Option<Point>) -> Self {
        Self {
            control: pointer.and_then(|point| screen.control_at(point)),
            row: pointer.and_then(|point| screen.item_at(point)),
        }
    }
}

/// What the user asked the manager for, which the app carries out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManagerRequest {
    /// Show the permission prompt for this installed plugin, to review what it may do. The manager
    /// never asks it for an installed plugin with the id of a bundled one, which is the one that
    /// runs under that id.
    Review(String),
    /// Remove this installed plugin, with [`PluginFolder::remove`](crate::PluginFolder::remove),
    /// even if a bundled plugin has the same id.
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
    /// Put this text, the log of the plugin whose page is open, on the clipboard, with
    /// [`Host::copy_text`](crate::Host::copy_text). If that worked, call
    /// [`PluginManager::log_copied`], so the page's button says so.
    Copy(String),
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

// The manager's controls. Each row has a name and a Remove, whose ids follow `FIRST_ROW` two by
// two.
const REMOVE_ANYWAY: ControlId = ControlId(0);
const KEEP: ControlId = ControlId(1);
const CLOSE: ControlId = ControlId(2);
const FIRST_ROW: u64 = 100;
/// How far the pointer may move, in pixels, between the clicks of a double click.
const DOUBLE_CLICK_SLOP: f32 = 8.0;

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
            page: None,
            stops: BTreeMap::new(),
            pointer: None,
            touched: false,
            press: None,
            acted: None,
            focus: None,
            asked_from: None,
            entered: None,
            space_pressed: false,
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
            self.close_question();
        }
        if let Some(id) = &self.toast
            && state_of(id) != Some(BundledState::Removed)
        {
            self.close_toast();
        }
        let focused = self.focused_row();
        self.bundled = bundled;
        self.drop_stale_page();
        self.keep_focus(focused);
    }

    /// Replaces the installed rows with those of `listed`, such as after an install or a
    /// removal.
    pub fn set_installed(&mut self, listed: &[Listed]) {
        let focused = self.focused_row();
        self.rows = listed.iter().map(row).collect();
        if let ManagerStage::ConfirmRemove { id, .. } = &self.stage
            && !self.rows.iter().any(|row| row.id == *id)
        {
            self.cancel();
        }
        self.drop_stale_page();
        self.keep_focus(focused);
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
        self.close_question();
        let focus = self.focus.take();
        if self.stage == ManagerStage::List {
            self.asked_from = focus;
        }
        self.stage = ManagerStage::ConfirmRemove {
            id: id.to_owned(),
            left_without: dependents
                .iter()
                .map(|dependent| dependent.plugin.clone())
                .collect(),
        };
    }

    /// Goes back from asking about a removal to the list or the page it was asked from.
    pub fn cancel(&mut self) {
        if self.stage != ManagerStage::List {
            self.focus = self.asked_from.take();
        }
        self.stage = ManagerStage::List;
    }

    /// Applies `input` to the manager drawn by [`draw`](Self::draw) with `theme` in a window of
    /// `size` and its text measured by `measure`: a click on a button or a plugin's name, a wheel
    /// that scrolls the list, a page or its log, the copy chord on a page, or Escape, which goes
    /// back from a question, then from a page, and then closes the manager. Up and Down go from
    /// plugin to plugin, or scroll a page. Tab goes through the buttons, or between the answers of
    /// a question. Enter opens the marked plugin's page or presses the button, and only scrolls to
    /// it if it is out of view.
    ///
    /// It can open a page, whose log the app then gives it with [`read_log`](Self::read_log).
    ///
    /// `now` is the time on any clock that doesn't go back. A press can put another row's button,
    /// or a question's, under the pointer. So after a press that did something, the manager
    /// ignores presses in the same place until [`DOUBLE_CLICK`] passes without one. A double
    /// click then can't remove a second plugin or answer a question the user hasn't read. After
    /// a request, refresh the open manager's rows rather than make a new one, which doesn't know
    /// of the press.
    #[expect(
        clippy::too_many_arguments,
        reason = "the time joins what every screen's input takes"
    )]
    pub fn input(
        &mut self,
        input: &Input,
        now: Duration,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> ManagerResponse {
        let window = ManagerWindow {
            theme,
            size,
            measure,
        };
        let moved = self.follow_pointer(input, window);
        let mut response = self.route(input, now, window);
        response.redraw |= moved;
        response
    }

    /// Keeps where the pointer is and where it last pressed, or that a finger is used in its
    /// place, and returns whether the manager looks different for it.
    fn follow_pointer(&mut self, input: &Input, window: ManagerWindow<'_>) -> bool {
        let touched = match input {
            Input::Pointer(_) => false,
            Input::Touch(_) => true,
            Input::Wheel(_) | Input::Key(_) => return false,
        };
        let switched = std::mem::replace(&mut self.touched, touched) != touched;
        let Input::Pointer(event) = input else {
            self.pointer = None;
            return switched;
        };
        self.move_pointer(event, window) || switched
    }

    /// Keeps where `event` put the pointer or pressed, and returns whether the manager looks
    /// different for it.
    fn move_pointer(&mut self, event: &PointerEvent, window: ManagerWindow<'_>) -> bool {
        let pointer = match event.action {
            PointerAction::Left => None,
            PointerAction::Moved => Some(event.point),
            PointerAction::Pressed(_) => {
                self.press = Some(Press {
                    at: event.point,
                    window: window.size,
                    card: self.draw_hovered(window, Hovered::default()).frame,
                });
                return false;
            }
            PointerAction::Released(_) => return false,
        };
        let card_moved = self.release_card(pointer, window);
        let hover_changed = self.hover(pointer, window);
        card_moved || hover_changed
    }

    /// Forgets a press that `pointer` has left, and returns whether the card moves now that
    /// nothing holds it.
    fn release_card(&mut self, pointer: Option<Point>, window: ManagerWindow<'_>) -> bool {
        let Some(press) = self.press else {
            return false;
        };
        if pointer.is_some_and(|point| is_near(point, press.at)) {
            return false;
        }
        let held = self.draw_hovered(window, Hovered::default()).frame;
        self.press = None;
        self.draw_hovered(window, Hovered::default()).frame != held
    }

    /// Moves the pointer to `pointer`, and returns whether it is over another control or row now.
    fn hover(&mut self, pointer: Option<Point>, window: ManagerWindow<'_>) -> bool {
        let screen = self.draw_hovered(window, Hovered::default());
        let changed = Hovered::at(&screen, self.pointer) != Hovered::at(&screen, pointer);
        self.pointer = pointer;
        changed
    }

    /// Hands `input` to the open field, or to the rest of the manager.
    fn route(
        &mut self,
        input: &Input,
        now: Duration,
        window: ManagerWindow<'_>,
    ) -> ManagerResponse {
        let ManagerWindow {
            theme,
            size,
            measure,
        } = window;
        if let Input::Pointer(event) = input
            && let Some(response) = self.field_pointer(event, window)
        {
            return response;
        }
        match input {
            Input::Pointer(event) => match event.action {
                PointerAction::Pressed(Button::Primary) => self.press_at(event.point, now, window),
                PointerAction::Pressed(_)
                | PointerAction::Released(_)
                | PointerAction::Moved
                | PointerAction::Left => ManagerResponse::default(),
            },
            // The list and a page scroll; asking about a removal doesn't.
            Input::Wheel(event) => {
                let redraw = match self.stage {
                    ManagerStage::List => self.scroll_page(event, window).unwrap_or_else(|| {
                        let max = self.draw(theme, size, measure).max_scroll;
                        scroll_by(&mut self.scroll, event.delta, max)
                    }),
                    ManagerStage::ConfirmRemove { .. } => false,
                };
                ManagerResponse {
                    redraw,
                    request: None,
                }
            }
            Input::Key(event) => self.key(event, input, now, window),
            Input::Touch(_) => ManagerResponse::default(),
        }
    }

    /// What key `event`, the whole of `input`, does: Escape goes back from a question, a typed
    /// confirmation's field takes every other key while it is open, and the rest is for
    /// [`focus_key`](Self::focus_key) and the page.
    fn key(
        &mut self,
        event: &KeyEvent,
        input: &Input,
        now: Duration,
        window: ManagerWindow<'_>,
    ) -> ManagerResponse {
        if event.key != Key::Named(NamedKey::Space) || event.state != KeyState::Repeated {
            self.space_pressed = false;
        }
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
            return self.focus_key(event, now, window).unwrap_or_default();
        }
        let Some((_, level)) = self.confirming_row() else {
            if let Some(response) = self.focus_key(event, now, window) {
                return response;
            }
            if self.page.is_some() {
                return self.page_key(event);
            }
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
            self.close_question();
            return redrawn;
        }
        let response = match level {
            ConfirmLevel::TypeName => match event.key {
                Key::Named(NamedKey::Enter | NamedKey::Space) => {
                    self.press_in_question(event, input, now, window)
                }
                Key::Named(NamedKey::Tab) => self.tab_in_question(input, window),
                Key::Named(_) | Key::Character(_) | Key::Other => self.field_key(input, window),
            },
            ConfirmLevel::Ask => self.focus_key(event, now, window).unwrap_or_default(),
            ConfirmLevel::None => ManagerResponse::default(),
        };
        if self.confirming.is_none() {
            // The keyboard is on the button that asked again, which a second Enter would press.
            self.entered = Some(now);
        }
        response
    }

    /// Hands key `input` to the open typed confirmation's field.
    fn field_key(&mut self, input: &Input, window: ManagerWindow<'_>) -> ManagerResponse {
        self.field_input(window, |ui, tree, lengths| {
            ui.input(tree, input, lengths, window.measure)
        })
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
        if self.space_pressed && *event == TextEvent::Commit(" ".into()) {
            return ManagerResponse::default();
        }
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
        let window = ManagerWindow {
            theme,
            size,
            measure,
        };
        let screen = self.draw_hovered(window, Hovered::default());
        // Hovering moves nothing, so the first screen says what the pointer is over.
        let hovered = Hovered::at(&screen, self.pointer);
        if hovered == Hovered::default() {
            screen
        } else {
            self.draw_hovered(window, hovered)
        }
    }

    /// The manager with `hovered` drawn as under the pointer.
    fn draw_hovered(&self, window: ManagerWindow<'_>, hovered: Hovered) -> Screen {
        match &self.stage {
            ManagerStage::List => self.draw_open(window, hovered),
            ManagerStage::ConfirmRemove { id, left_without } => {
                let before = self.draw_open(window, Hovered::default());
                let mut panel = self.card(window, 0.0, hovered.control);
                panel.at_least_as_tall_as(before.frame.height);
                draw_confirm_remove(panel, id, left_without)
            }
        }
    }

    /// The manager's empty card, with its trust mark and the control under the pointer.
    fn card<'a>(
        &'a self,
        window: ManagerWindow<'a>,
        scroll: f32,
        hovered: Option<ControlId>,
    ) -> Panel<'a> {
        let mark = self.trust_mark.as_ref();
        let mut panel = Panel::card(window.theme, window.measure, window.size, scroll, mark);
        panel.set_hovered(hovered);
        // A name's row is marked, so the name needs no ring.
        panel.ring_around(self.focus.filter(|&control| !keys::is_name(control)));
        // In a window of another size, where the card was says nothing about where it fits.
        let press = self.press.filter(|press| press.window == window.size);
        panel.hold(press.map(|press| press.card));
        panel
    }

    /// The open page, or the list.
    fn draw_open(&self, window: ManagerWindow<'_>, hovered: Hovered) -> Screen {
        match &self.page {
            Some(page) => self.draw_page(page, window, hovered),
            None => self.draw_list(window, hovered),
        }
    }

    fn draw_list(&self, window: ManagerWindow<'_>, hovered: Hovered) -> Screen {
        let mut panel = self.card(window, self.scroll, hovered.control);
        let marked = self.focus.and_then(keys::button_beside);
        let quiet =
            |row: ControlId| !self.touched && hovered.row != Some(row) && marked != Some(row);
        panel.hover_item(hovered.row);
        panel.mark_item(marked);
        panel.heading_with_buttons(
            "Plugins",
            &[
                (INSTALL, "Install…", ButtonKind::Quiet),
                (CLOSE, "Close", ButtonKind::Close),
            ],
        );
        if self.bundled.iter().any(|row| row.icon.is_some()) {
            panel.make_room_for_icons();
        }
        if !self.bundled.is_empty() {
            let shown = bundled::Shown {
                confirming: self.confirming.as_ref(),
                toast: self.toast.as_deref(),
                quiet: &quiet,
                stops: &self.stops,
            };
            bundled::draw_rows(&mut panel, &self.bundled, shown);
            let count = Some(self.rows.len()).filter(|&count| count > 0);
            panel.section("Installed", count);
        }
        if self.rows.is_empty() {
            installed::draw_none(&mut panel);
        }
        for (index, row) in self.rows.iter().enumerate() {
            let (open, remove) = row_ids(index);
            let start = panel.row_count();
            let listing = installed::Listing {
                row,
                stopped: self.stop_of(Group::Installed, &row.id),
                open,
                remove,
                quiet: quiet(remove),
            };
            installed::draw_row(&mut panel, listing);
            panel.item(start, remove);
        }
        if self.bundled.is_empty() {
            panel.footer_label(&format!("{} installed", self.rows.len()));
            panel.finish(&[])
        } else {
            let mut label = format!("{} built in", self.bundled.len());
            if !self.rows.is_empty() {
                let _written = write!(label, " · {} installed", self.rows.len());
            }
            panel.footer_label(&label);
            panel.finish(&[(RESTORE_DEFAULTS, "Restore defaults", ButtonKind::Link)])
        }
    }

    /// Clicks what is at `point`, unless a press there did something and presses have followed it
    /// quickly since. Each one ignored starts the wait again, so a run of quick clicks does no
    /// more than its first.
    fn press_at(
        &mut self,
        point: Point,
        now: Duration,
        window: ManagerWindow<'_>,
    ) -> ManagerResponse {
        if let Some(acted) = &mut self.acted
            && is_near(point, acted.at)
            && now.saturating_sub(acted.last_press) < DOUBLE_CLICK
        {
            acted.last_press = now;
            return ManagerResponse::default();
        }
        let mut response = self.click(window.theme, window.size, window.measure, point);
        if response.redraw || response.request.is_some() {
            self.acted = Some(Acted {
                at: point,
                last_press: now,
            });
            if self.confirming.is_some() {
                // An Enter right after the click would answer a question the user hasn't read.
                self.entered = Some(now);
            }
        }
        if let Some(page) = &mut self.page {
            page.by_key = false;
        }
        response.redraw |= self.focus.take().is_some();
        response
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
        self.activate(control)
    }

    /// Does what `control`, which is on the screen, is for.
    fn activate(&mut self, control: ControlId) -> ManagerResponse {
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
        if let Some(response) = self
            .click_page(control)
            .or_else(|| self.click_bundled(control))
        {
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
        let id = row.id.clone();
        if remove {
            return ManagerResponse {
                redraw: false,
                request: Some(ManagerRequest::Remove(id)),
            };
        }
        ManagerResponse {
            redraw: self.open_page(Group::Installed, &id),
            request: None,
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
            INSTALL | INSTALL_FIRST => return asked(ManagerRequest::Install),
            RESTORE_DEFAULTS => return asked(ManagerRequest::RestoreDefaults),
            UNDO => {
                let id = self.close_toast()?;
                return asked(ManagerRequest::RestoreBundled(id));
            }
            CANCEL => {
                self.close_question();
                return Some(ManagerResponse {
                    redraw: true,
                    request: None,
                });
            }
            CONFIRM => {
                let id = self.confirming.as_ref()?.id.clone();
                self.close_question();
                return Some(self.remove_bundled(id));
            }
            _ => {}
        }
        if let Some(row) = bundled::details_of(control).and_then(|index| self.bundled.get(index)) {
            let id = row.id.clone();
            return Some(ManagerResponse {
                redraw: self.open_page(Group::Bundled, &id),
                request: None,
            });
        }
        let row = self.bundled.get(bundled::row_of(control)?)?;
        let (id, state, confirm) = (row.id.clone(), row.state, row.confirm);
        Some(self.act_on_bundled(id, state, confirm))
    }

    /// What Remove, Restore or Undo does for the bundled plugin `id`, which is in `state` and has
    /// its removal confirmed as `confirm` says.
    fn act_on_bundled(
        &mut self,
        id: String,
        state: BundledState,
        confirm: ConfirmLevel,
    ) -> ManagerResponse {
        match (state, confirm) {
            (BundledState::Removed, _) => {
                // The row's Undo and Restore both load it again; either ends the toast.
                if self.toast.as_ref() == Some(&id) {
                    self.close_toast();
                }
                ManagerResponse {
                    redraw: true,
                    request: Some(ManagerRequest::RestoreBundled(id)),
                }
            }
            (BundledState::Loaded, ConfirmLevel::None) => self.remove_bundled(id),
            (BundledState::Loaded, ConfirmLevel::Ask | ConfirmLevel::TypeName) => {
                self.confirming = Some(Confirming::new(&id));
                ManagerResponse {
                    redraw: true,
                    request: None,
                }
            }
        }
    }
}

/// Whether `a` and `b` are close enough for two presses there to be a double click.
fn is_near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() <= DOUBLE_CLICK_SLOP && (a.y - b.y).abs() <= DOUBLE_CLICK_SLOP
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
                name: plugin.file.manifest().display_name().to_owned(),
                version: plugin.file.manifest().version.clone(),
                author: plugin.file.manifest().author.clone(),
                summary: plugin.file.manifest().summary.clone(),
                network: bundled::may_reach_network(grants.permissions()),
                granted: grants.permissions().iter().map(describe_briefly).collect(),
                newly_asked: plugin.newly_asked().iter().map(describe_briefly).collect(),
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
    panel.gap();
    panel.finish_unscrolled(&[
        (KEEP, "Keep it", ButtonKind::Secondary),
        (REMOVE_ANYWAY, "Remove anyway", ButtonKind::Primary),
    ])
}

/// The ids of row `index`'s name, which opens its page, and its Remove.
fn row_ids(index: usize) -> (ControlId, ControlId) {
    let first = u64::try_from(index)
        .ok()
        .and_then(|index| index.checked_mul(2))
        .and_then(|offset| offset.checked_add(FIRST_ROW))
        .unwrap_or(u64::MAX - 1);
    (ControlId(first), ControlId(first.saturating_add(1)))
}

mod bundled;
mod installed;
mod keys;
mod page;

#[cfg(test)]
mod tests;
