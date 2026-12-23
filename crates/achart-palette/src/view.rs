//! Interactive palette model, `achart-ui` rendering, and keyboard/pointer routing (ADR 0075).
//!
//! [`Palette`] owns the search field, active scope, drill-in levels, selection
//! state, catalog wait and `achart-ui` widget state. Hosts (`achart-desktop`, `achart-web`) draw
//! it on their layer above the shell and panels and act on the [`PaletteEffect`]s it returns.

mod input;
mod keys;
pub use keys::{CommandLevel, KeyEdit, KeyFeedback};
mod row_preview;
pub use row_preview::PREVIEW_REST_NANOS;
pub(crate) use row_preview::RowPreview;
#[cfg(test)]
mod tests;
mod tree;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::palette::{AskAnswer, PanePlace, Scope};
use achart_core::Settings;
use achart_draw::input::Modifiers;
use achart_draw::semantic::Node as SemanticNode;
use achart_draw::text::Measure;
use achart_draw::theme::{ColorToken, LengthToken, Lengths, Theme, WeightToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke, shadow};
use achart_ui::{Area, Cursor, Key, Roles, TextArea, Ui};

use crate::form::FormState;
use crate::history::RowId;
use crate::plan::{CheckedPlan, CheckedStep, PlanEnvironment, check_plan};
use crate::rows::{
    BuiltRows, PaletteAction, PaletteRow, QueryContext, SymbolSearch, SymbolSource, build_rows_with,
};
use crate::wait::{CatalogWait, WaitResolution};

pub(crate) const QUERY_FIELD: Key = Key::named("palette.query");
pub(crate) const PALETTE_LIST: Key = Key::named("palette.list");
pub(crate) const FOLLOWUP_FIELD: Key = Key::named("palette.ask.followup");

/// Theme tokens and dimensions used to draw the palette box (ADR 0075).
///
/// Defaults name the engine's palette tokens (`color.palette-surface`,
/// `color.palette-selected-row`, `color.palette-text`, `radius.palette`, `width.palette`, and
/// `height.palette-row`), each defaulting in the base theme to the corresponding trust screen
/// role so a theme can restyle the palette alone or let it inherit trust-screen styling. The box's
/// outline is `color.divider`, the weight of the flat UI's other lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaletteStyle {
    /// Fill colour token of the palette box.
    pub surface: ColorToken,
    /// Selected row fill colour token inside the palette.
    pub selected_row: ColorToken,
    /// Primary text colour token inside the palette.
    pub text: ColorToken,
    /// Outline colour token of the palette box.
    pub border: ColorToken,
    /// Corner radius length token of the palette box.
    pub radius: LengthToken,
    /// Preferred box width length token.
    pub width: LengthToken,
    /// Result row height length token.
    pub row_height: LengthToken,
    /// Greatest box height, in pixels. The box fits its rows up to this height, and its list
    /// scrolls past it.
    pub max_height: f32,
    /// Maximum number of visible rows per single-group list.
    pub max_group_rows: usize,
}

impl Default for PaletteStyle {
    fn default() -> Self {
        Self {
            surface: ColorToken::PaletteSurface,
            selected_row: ColorToken::PaletteSelectedRow,
            text: ColorToken::PaletteText,
            border: ColorToken::Divider,
            radius: LengthToken::PaletteRadius,
            width: LengthToken::PaletteWidth,
            row_height: LengthToken::PaletteRowHeight,
            max_height: 540.0,
            max_group_rows: 8,
        }
    }
}

impl PaletteStyle {
    pub(crate) const fn ui_roles(self) -> Roles {
        Roles {
            text: self.text,
            selected_row: self.selected_row,
            selected_row_text: self.text,
            row_height: Some(self.row_height),
            // A row's hint follows its name, so a selected row keeps the weight.
            row_weight: WeightToken::Label,
            selected_row_weight: WeightToken::Label,
            button_weight: WeightToken::Text,
        }
    }
}

/// The key a chord's primary modifier is on the host's platform (ADR 0056): Command on macOS,
/// Control elsewhere. Mod+Enter in the palette runs a row and keeps the box open, and the footer
/// names the key as the platform does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrimaryKey {
    /// Control, written `Ctrl`.
    #[default]
    Control,
    /// Command, written `⌘`.
    Command,
}

impl PrimaryKey {
    /// How the footer writes the key.
    #[must_use]
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Control => "Ctrl",
            Self::Command => "⌘",
        }
    }

    /// Whether `modifiers` are this key alone, so Mod+Shift+Enter isn't Mod+Enter.
    #[must_use]
    pub const fn is_held(self, modifiers: Modifiers) -> bool {
        let alone = !modifiers.shift && !modifiers.alt;
        match self {
            Self::Control => alone && modifiers.control && !modifiers.meta,
            Self::Command => alone && modifiers.meta && !modifiers.control,
        }
    }
}

/// Window bounds and optional shell anchor rectangle for positioning the palette (ADR 0075).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// Window width, in pixels.
    pub window_width: f32,
    /// Window height, in pixels.
    pub window_height: f32,
    /// Optional anchor rectangle (e.g. from shell call 33) below which the box opens.
    /// `None` opens centred near the top of the window.
    pub anchor: Option<Rect>,
}

/// Theme and text measurer used to lay out, draw and hit-test the palette.
pub struct DrawContext<'a> {
    /// Active theme for resolving lengths and tokens.
    pub theme: &'a Theme,
    /// Text measurer matching the host's renderer.
    pub measure: &'a dyn Measure,
}

impl core::fmt::Debug for DrawContext<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DrawContext")
            .field("mode", &self.theme.mode())
            .finish_non_exhaustive()
    }
}

/// What [`Palette::draw`] returns to the host for one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteFrame {
    /// Clamped palette box rectangle in window pixels.
    pub rect: Rect,
    /// Draw commands in window pixels: the shadow, the surface, the border and the clipped
    /// widgets.
    ///
    /// Commands sit on [`Theme::RAISED_STEP`], matching `achart-draw`'s palette contrast checks,
    /// so hosts must resolve [`Paint::Token`]s there (for example via [`Theme::resolve_tokens`] or
    /// [`Theme::paint`]). In dark mode, resolving a step lower collapses
    /// [`ColorToken::PaletteSelectedRow`] (`{surface+1}`) onto [`ColorToken::PaletteSurface`].
    pub commands: Vec<Command>,
    /// An open dropdown's list in window pixels, drawn after [`commands`](Self::commands) on the
    /// same step, or empty when none is open.
    pub popover: Vec<Command>,
    /// Focused text field and caret in window pixels for the OS input method.
    pub text_area: Option<TextArea>,
    /// Accessibility semantic tree in window pixels (#132).
    pub semantic: Option<SemanticNode>,
}

/// One side effect the host executes in response to user interaction with [`Palette`].
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteEffect {
    /// Apply a shortcut edit to the current command and report the result with [`Palette::key_feedback`].
    Rebind(KeyEdit),
    /// Close the palette overlay and return focus to the underlying window.
    Close,
    /// Execute a picked row's action (and record it in [`History`](crate::History) if eligible).
    Activate(PaletteAction),
    /// The query text or active scope changed; host should route text to catalogs and providers.
    QueryChanged {
        /// Active scope.
        scope: Option<Scope>,
        /// Current query body.
        query: String,
    },
    /// User clicked the turn-off control in the `"Sent to <name>"` disclosure bar.
    DisableSearchAsYouType {
        /// Provider plugin id.
        plugin: String,
    },
    /// Update the live preview node in an open undo group (contained plugins only).
    UpdatePreview {
        /// Plugin id.
        plugin: String,
        /// Validated input settings.
        inputs: Settings,
        /// Target pane placement.
        place: PanePlace,
    },
    /// Show what the selected Add row would add in an open undo group, as
    /// [`UpdatePreview`](Self::UpdatePreview) does for a form. The user hasn't picked the plugin,
    /// so the host shows it only if that can have no effect outside the graph.
    PreviewRow {
        /// Plugin id.
        plugin: String,
        /// Validated input values.
        inputs: Settings,
        /// Pane placement.
        place: PanePlace,
    },
    /// Abandon any open preview undo group.
    AbandonPreview,
    /// The user pinned or unpinned the source `plugin` with the pin control or the app's
    /// `palette.pin` command. The host saves the pins where its symbol picker keeps them and
    /// passes the new ones in [`Sources::symbol_tabs`](crate::Sources) on the next refresh.
    TogglePin {
        /// Source plugin id.
        plugin: String,
    },
    /// The sources the `@` scope's search reaches changed. The host runs the catalogs
    /// [`SymbolSearch::reached`] names and stops the others. The [`Self::QueryChanged`] that
    /// follows sends them the query, and the host passes the ones still loading to
    /// [`Palette::set_pending_catalogs`] as for any query, so Enter waits on them.
    SymbolSearchChanged(SymbolSearch),
    /// Run the enabled allowed steps of an Ask plan inside one undo group.
    RunPlan {
        /// Ordered runnable steps.
        steps: Vec<CheckedStep>,
        /// Host-generated deterministic undo title.
        undo_title: String,
    },
    /// Submit a question or follow-up to an Ask provider.
    SubmitAsk {
        /// Ask provider plugin id.
        plugin: String,
        /// Question text.
        question: String,
        /// Conversation thread number (stays equal across follow-ups while the palette is open).
        thread: u64,
    },
}

/// Outcome of handling one input or text event in [`Palette`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaletteResponse {
    /// Ordered effects for the host to apply.
    pub effects: Vec<PaletteEffect>,
    /// Whether the palette consumed the event.
    pub used: bool,
    /// Whether the palette needs redrawing.
    pub redraw: bool,
    /// Pointer cursor over the palette.
    pub cursor: Cursor,
    /// Text copied or cut from a focused field, for the host clipboard.
    pub copied: Option<String>,
}

/// State of an active Ask conversation and optional checked plan inside the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct AskSession {
    /// Provider plugin id.
    pub provider_id: String,
    /// Provider display name shown at the top of the answer card.
    pub provider_name: String,
    /// Conversation thread id reused for follow-ups until the palette closes.
    pub thread: u64,
    /// Most recent submitted question.
    pub question: String,
    /// Draft follow-up input text.
    pub follow_up: String,
    /// Whether waiting for the provider's answer.
    pub loading: bool,
    /// Plain-text answer (no links, markup or embedded buttons).
    pub answer_text: Option<String>,
    /// Problem message if the provider failed, timed out or returned a problem.
    pub problem: Option<String>,
    /// Checked plan proposed by the provider, if any.
    pub plan: Option<CheckedPlan>,
}

/// Current navigation level inside the palette.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteLevel {
    /// A command's keys and Run action.
    Command(Box<CommandLevel>),
    /// Main search input and grouped results.
    Search,
    /// Parameter / input form level (for Add, commands with parameters, or editing a plan Add step).
    Form {
        /// Form state.
        state: Box<FormState>,
        /// Ask session to return to when editing a plan step.
        return_to_ask: Option<Box<AskSession>>,
    },
    /// Ask answer card and plan preview level.
    Ask(Box<AskSession>),
    /// A symbol's level: its timeframes, then the app's commands that act on it. Its rows are
    /// the palette's [`rows`](Palette::rows) while it is open; the query waits underneath.
    Symbol {
        /// The symbol's title, shown in the head.
        title: String,
    },
}

/// Post-open pointer/touch press tracking for ADR 0075's click guard.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum PressState {
    /// No active press started inside the palette after it opened.
    #[default]
    Idle,
    /// A press went down inside the palette box (not on a list row).
    Inside,
    /// A press went down on a list row, keeping its row id and window rectangle.
    Row {
        /// Stable row identifier resolved on release so refreshes never fire a shifted row.
        id: RowId,
        /// Pressed row rectangle in window pixels; release must remain inside it to activate.
        rect: Rect,
    },
}

/// Whether an input method is actively composing preedit text in a palette field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ImeState {
    /// No active IME composition.
    #[default]
    Idle,
    /// IME preedit text is active; keys belong to the IME, not palette shortcuts.
    Composing,
}

/// Palette state kept apart from [`Ui`] so widget trees can borrow it while [`Ui`] mutates.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaletteState {
    pub(crate) open: bool,
    pub(crate) style: PaletteStyle,
    pub(crate) scope: Option<Scope>,
    /// Which sources the `@` scope's search reaches.
    pub(crate) symbols: SymbolSearch,
    /// While a symbol's level is open, the selection it replaced and whether the user had
    /// moved it, put back on leaving.
    pub(crate) level_return: Option<(Option<RowId>, bool)>,
    /// The `@` scope's source tabs after the Pinned one: the pinned sources, then the others,
    /// each in the order the host listed them. Empty outside `@`.
    pub(crate) tabs: Vec<SymbolSource>,
    pub(crate) query: String,
    pub(crate) level: PaletteLevel,
    pub(crate) rows: BuiltRows,
    pub(crate) groups: Vec<tree::GroupRows>,
    pub(crate) selected_id: Option<RowId>,
    pub(crate) user_moved_selection: bool,
    pub(crate) show_plugin_ids: bool,
    pub(crate) wait: CatalogWait,
    pub(crate) rect: Rect,
    pub(crate) inner: Rect,
    /// The height the tree was last laid out in, on every pass, drawing and input alike, so
    /// input hits the layout that was drawn: the tallest box's inside, less what its content
    /// overflowed it by. `inner` is only as tall as the content.
    pub(crate) room: f32,
    pub(crate) press: PressState,
    pub(crate) active_touch: Option<u64>,
    pub(crate) ime: ImeState,
    pub(crate) next_thread: u64,
    pub(crate) primary: PrimaryKey,
    /// The preview of the selected Add row.
    pub(crate) row_preview: Option<RowPreview>,
}

impl PaletteState {
    pub(crate) fn selected_index(&self) -> Option<usize> {
        self.selected_id
            .as_ref()
            .and_then(|id| self.rows.index_of(id))
    }

    /// The index of the tab the `@` search shows among the Pinned tab (0) and the source tabs,
    /// or `None` after All sources, which no tab shows.
    pub(crate) fn tab_index(&self) -> Option<usize> {
        match &self.symbols {
            SymbolSearch::CurrentAndPinned => Some(0),
            SymbolSearch::AllSources => None,
            SymbolSearch::Source(plugin) => self
                .tabs
                .iter()
                .position(|tab| tab.plugin_id == *plugin)
                .map(|index| index + 1),
        }
    }

    pub(crate) fn selected_row(&self) -> Option<&PaletteRow> {
        let index = self.selected_index()?;
        self.rows.get(index)
    }
}

/// Complete host-side command palette model and `achart-ui` view (ADR 0075).
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    locked_commands: Vec<String>,
    pub(crate) state: PaletteState,
    pub(crate) ui: Ui,
}

impl Default for Palette {
    fn default() -> Self {
        Self::new()
    }
}

impl Palette {
    /// Creates a closed palette with [`PaletteStyle::default`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_style(PaletteStyle::default())
    }

    /// Creates a closed palette styled with `style`.
    #[must_use]
    pub fn with_style(style: PaletteStyle) -> Self {
        let ui = make_ui(style);
        Self {
            locked_commands: Vec::new(),
            state: PaletteState {
                open: false,
                style,
                scope: None,
                symbols: SymbolSearch::CurrentAndPinned,
                level_return: None,
                tabs: Vec::new(),
                query: String::new(),
                level: PaletteLevel::Search,
                rows: BuiltRows::default(),
                groups: Vec::new(),
                selected_id: None,
                user_moved_selection: false,
                show_plugin_ids: false,
                wait: CatalogWait::new(),
                rect: empty_rect(),
                inner: empty_rect(),
                room: 0.0,
                press: PressState::Idle,
                active_touch: None,
                ime: ImeState::Idle,
                next_thread: 1,
                primary: PrimaryKey::default(),
                row_preview: None,
            },
            ui,
        }
    }

    /// Opens the palette, optionally scoped to `scope`, focusing the query text field.
    ///
    /// Resets query text, selection, pending catalog waits, and post-open click guards so no
    /// stray click or Enter pressed before open can trigger a row (ADR 0075).
    pub fn open(&mut self, scope: Option<Scope>, ctx: &QueryContext<'_>) {
        self.state.open = true;
        self.state.scope = scope;
        self.state.symbols = SymbolSearch::CurrentAndPinned;
        self.state.query.clear();
        self.state.level = PaletteLevel::Search;
        self.state.level_return = None;
        self.state.selected_id = None;
        self.state.user_moved_selection = false;
        self.state.wait.reset();
        self.state.press = PressState::Idle;
        self.state.active_touch = None;
        self.state.ime = ImeState::Idle;
        self.ui = make_ui(self.state.style);
        self.ui.set_focus(Some(QUERY_FIELD));
        self.refresh(ctx);
    }

    /// Closes the palette, abandoning any active preview and ending Ask conversations.
    pub fn close(&mut self) -> Vec<PaletteEffect> {
        let mut effects = Vec::new();
        if self.end_row_preview() || self.has_active_preview() {
            effects.push(PaletteEffect::AbandonPreview);
        }
        self.state.row_preview = None;
        self.state.open = false;
        self.state.scope = None;
        self.state.symbols = SymbolSearch::CurrentAndPinned;
        self.state.query.clear();
        self.state.level = PaletteLevel::Search;
        self.state.level_return = None;
        self.state.rows = BuiltRows::default();
        self.state.groups.clear();
        self.state.selected_id = None;
        self.state.user_moved_selection = false;
        self.state.wait.reset();
        self.state.press = PressState::Idle;
        self.state.active_touch = None;
        self.state.ime = ImeState::Idle;
        self.state.next_thread = self.state.next_thread.saturating_add(1);
        effects.push(PaletteEffect::Close);
        effects
    }

    /// Whether the palette overlay is currently open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.state.open
    }

    /// Active palette scope, if any.
    #[must_use]
    pub const fn scope(&self) -> Option<Scope> {
        self.state.scope
    }

    /// Which sources a search in the `@` scope reaches: the catalogs the host runs there.
    #[must_use]
    pub const fn symbol_search(&self) -> &SymbolSearch {
        &self.state.symbols
    }

    /// Current query body text (excluding any stripped scope prefix).
    #[must_use]
    pub fn query(&self) -> &str {
        &self.state.query
    }

    /// Active navigation level.
    #[must_use]
    pub const fn level(&self) -> &PaletteLevel {
        &self.state.level
    }

    /// Rows of the current list, including a symbol or command's level.
    #[must_use]
    pub fn rows(&self) -> &[PaletteRow] {
        &self.state.rows.rows
    }

    /// Currently selected row, if any.
    #[must_use]
    pub fn selected_row(&self) -> Option<&PaletteRow> {
        self.state.selected_row()
    }

    /// Index of the currently selected row in [`rows`](Self::rows), if any.
    #[must_use]
    pub fn selected_index(&self) -> Option<usize> {
        self.state.selected_index()
    }

    /// Whether provider group headings also display plugin ids (ADR 0075).
    #[must_use]
    pub const fn show_plugin_ids(&self) -> bool {
        self.state.show_plugin_ids
    }

    /// The platform's primary modifier, which Mod+Enter means and the footer names.
    #[must_use]
    pub const fn primary_key(&self) -> PrimaryKey {
        self.state.primary
    }

    /// Sets the platform's primary modifier, which Mod+Enter means and the footer names.
    /// [`PrimaryKey::Control`] until a host sets it.
    pub const fn set_primary_key(&mut self, primary: PrimaryKey) {
        self.state.primary = primary;
    }

    /// Toggles showing plugin ids beside provider names on request.
    pub fn set_show_plugin_ids(&mut self, show: bool) {
        self.state.show_plugin_ids = show;
    }

    /// Whether Enter is currently waiting on loading catalogs.
    #[must_use]
    pub const fn is_waiting_for_catalogs(&self) -> bool {
        self.state.wait.is_waiting()
    }

    /// Last drawn palette rectangle in window pixels.
    #[must_use]
    pub const fn rect(&self) -> Rect {
        self.state.rect
    }

    /// Records the catalogs the current query was dispatched to, starting a fresh wait set.
    pub fn set_pending_catalogs(&mut self, pending: impl IntoIterator<Item = String>) {
        self.state.wait.start_query(pending);
    }

    /// Rebuilds the result rows from `ctx`, preserving any user-moved selection by [`RowId`].
    pub fn refresh(&mut self, ctx: &QueryContext<'_>) {
        // A symbol's level holds the rows it opened with; the query's rows come back on leaving.
        if matches!(
            self.state.level,
            PaletteLevel::Symbol { .. } | PaletteLevel::Command(_)
        ) {
            return;
        }
        self.state.tabs = if self.state.scope == Some(Scope::Symbols) {
            let listed = ctx.sources.symbol_tabs.iter();
            let (pinned, others): (Vec<_>, Vec<_>) = listed.cloned().partition(|tab| tab.pinned);
            pinned.into_iter().chain(others).collect()
        } else {
            Vec::new()
        };
        // A source the host no longer lists has no tab to show, so the search goes back to the
        // Pinned tab, which the host reads from `symbol_search`.
        if let SymbolSearch::Source(plugin) = &self.state.symbols
            && !self.state.tabs.iter().any(|tab| tab.plugin_id == *plugin)
        {
            self.state.symbols = SymbolSearch::CurrentAndPinned;
        }
        let moved_to = if self.state.user_moved_selection {
            self.state.selected_row().map(|row| row.action.clone())
        } else {
            None
        };
        self.state.rows = build_rows_with(
            self.state.scope,
            &self.state.symbols,
            &self.state.query,
            ctx,
        );
        self.state.groups = tree::build_groups(&self.state.rows.rows, self.state.scope);
        if self.state.user_moved_selection {
            if let Some(id) = &self.state.selected_id
                && self.state.rows.index_of(id).is_none()
            {
                // An intent may have taken the place of the symbol row the user moved to.
                self.state.selected_id = self
                    .state
                    .rows
                    .rows
                    .iter()
                    .find(|row| moved_to.as_ref() == Some(&row.action))
                    .map(|row| row.id.clone());
            }
        } else {
            self.state.selected_id = self
                .state
                .rows
                .default_enter
                .and_then(|index| self.state.rows.get(index))
                .map(|row| row.id.clone());
        }
    }

    /// Delivers a catalog answer, refreshing rows without moving a user selection and resolving
    /// any Enter wait once all pending catalogs have answered.
    pub fn catalog_answered(
        &mut self,
        plugin_id: &str,
        ctx: &QueryContext<'_>,
    ) -> Vec<PaletteEffect> {
        let preview = self.state.row_preview.take();
        self.refresh(ctx);
        let effects = match self.state.wait.on_catalog_answered(plugin_id) {
            WaitResolution::RunFirst => self.run_first_eligible(ctx),
            WaitResolution::Idle | WaitResolution::StillWaiting => Vec::new(),
        };
        self.follow_selection(preview, effects, ctx)
    }

    /// Advances the palette's logical clock to `now`: fires an active 1.5 s Enter wait if its
    /// deadline has elapsed, and previews the Add row the selection has rested on for
    /// [`PREVIEW_REST_NANOS`].
    pub fn tick(&mut self, ctx: &QueryContext<'_>) -> Vec<PaletteEffect> {
        let preview = self.state.row_preview.take();
        let effects = match self.state.wait.on_tick(ctx.now) {
            WaitResolution::RunFirst => self.run_first_eligible(ctx),
            WaitResolution::Idle | WaitResolution::StillWaiting => Vec::new(),
        };
        let mut effects = self.follow_selection(preview, effects, ctx);
        effects.extend(self.start_rested_preview(ctx.now));
        effects
    }

    /// Delivers an [`AskAnswer`] to the active Ask session, checking any proposed plan against
    /// `env`.
    pub fn receive_ask_answer(&mut self, answer: AskAnswer, env: &PlanEnvironment<'_>) {
        let PaletteLevel::Ask(session) = &mut self.state.level else {
            return;
        };
        session.loading = false;
        match answer {
            AskAnswer::Answer { text, plan } => {
                session.answer_text = Some(text);
                session.problem = None;
                session.plan = plan.map(|steps| check_plan(&steps, env));
            }
            AskAnswer::Problem { message, .. } => {
                session.problem = Some(if message.is_empty() {
                    String::from("Provider could not answer.")
                } else {
                    message
                });
                session.plan = None;
            }
        }
    }

    /// Reports that the Ask provider exceeded its 20-second budget (ADR 0075).
    pub fn ask_timed_out(&mut self) {
        let PaletteLevel::Ask(session) = &mut self.state.level else {
            return;
        };
        session.loading = false;
        session.problem = Some(String::from("No answer (timed out)."));
        session.plan = None;
    }

    /// Handles the host's undo chord while the palette is open (ADR 0075).
    ///
    /// If a form or the selected row has a preview, returns `[AbandonPreview]`, and the undo chord
    /// does nothing else. On a command level it requests undo of the last key edit.
    pub fn undo_pressed(&mut self) -> Vec<PaletteEffect> {
        if let PaletteLevel::Command(level) = &self.state.level
            && level.undo
        {
            return vec![PaletteEffect::Rebind(KeyEdit::Undo)];
        }
        self.abandon_preview()
    }

    fn abandon_preview(&mut self) -> Vec<PaletteEffect> {
        if self.end_row_preview() {
            return vec![PaletteEffect::AbandonPreview];
        }
        if let PaletteLevel::Form { state, .. } = &mut self.state.level
            && state.preview_active
        {
            state.preview_active = false;
            return vec![PaletteEffect::AbandonPreview];
        }
        Vec::new()
    }

    /// Pins or unpins the source whose tab the `@` scope shows, as the pin control does, when the
    /// host's `palette.pin` chord is pressed. Returns [`PaletteEffect::TogglePin`], or nothing
    /// on the Pinned tab, after All sources or outside `@`.
    pub fn pin_pressed(&mut self) -> Vec<PaletteEffect> {
        if self.state.scope == Some(Scope::Symbols)
            && matches!(self.state.level, PaletteLevel::Search)
            && let SymbolSearch::Source(plugin) = &self.state.symbols
        {
            return vec![PaletteEffect::TogglePin {
                plugin: plugin.clone(),
            }];
        }
        Vec::new()
    }

    /// Called by the host before applying an edit from outside the palette (e.g. a linked symbol
    /// arriving over `symbol.1`), abandoning any active preview (ADR 0075).
    pub fn before_external_edit(&mut self) -> Vec<PaletteEffect> {
        self.abandon_preview()
    }

    /// Lays out and draws the palette box inside `placement` using `achart-ui`.
    ///
    /// The host resolves the commands on the step [`PaletteFrame::commands`] names. An open
    /// dropdown's list is in [`PaletteFrame::popover`], on step 2.
    ///
    /// Returns an empty [`PaletteFrame`] when the palette is closed.
    pub fn draw(&mut self, placement: Placement, draw: &DrawContext<'_>) -> PaletteFrame {
        if !self.state.open {
            return PaletteFrame {
                rect: empty_rect(),
                commands: Vec::new(),
                popover: Vec::new(),
                text_area: None,
                semantic: None,
            };
        }
        let lengths = Lengths::from_theme(draw.theme);
        let margin = draw.theme.length(LengthToken::LargeSpace);
        let padding = draw.theme.length(LengthToken::MediumSpace);
        let width = draw.theme.length(self.state.style.width);
        let radius = draw.theme.length(self.state.style.radius);
        let tallest_box = palette_rect(placement, width, self.state.style.max_height, margin);
        let room = inset_rect(tallest_box, padding);
        let area = Area {
            width: room.width,
            height: room.height,
            focused: true,
        };
        let mut layout_height = room.height;
        let view = |palette: &mut Self, height: f32| {
            // The tree borrows the state, which is written below.
            let widget_tree = tree::build_tree(&palette.state, height, draw.theme);
            palette.ui.view(&widget_tree, area, &lengths, draw.measure)
        };
        let mut frame = view(self, layout_height);
        let overflow = frame.height - room.height;
        if overflow > 0.0 {
            // The scroll areas' heights leave a reckoned room for the head and footer. When
            // that falls short, they give up the difference, so the footer stays in the box.
            layout_height -= overflow;
            frame = view(self, layout_height);
        }
        let (rect, inner) = fit_box(tallest_box, room, frame.height, padding);
        self.state.rect = rect;
        self.state.inner = inner;
        self.state.room = layout_height;
        assemble_frame(self.state.style, (rect, inner), radius, frame, placement)
    }

    fn has_active_preview(&self) -> bool {
        matches!(
            &self.state.level,
            PaletteLevel::Form { state, .. } if state.preview_active
        )
    }
}

/// Computes the palette rectangle below `placement.anchor` (or top-centred when `None`), clamped
/// so the whole box stays inside `(0, 0, window_width, window_height)` (ADR 0075).
#[must_use]
pub fn palette_rect(placement: Placement, box_width: f32, box_height: f32, margin: f32) -> Rect {
    let win_w = placement.window_width.max(0.0);
    let win_h = placement.window_height.max(0.0);
    let usable_w = (win_w - 2.0 * margin).max(0.0);
    let usable_h = (win_h - 2.0 * margin).max(0.0);
    let width = box_width
        .max(0.0)
        .min(if usable_w > 0.0 { usable_w } else { win_w });
    let height = box_height
        .max(0.0)
        .min(if usable_h > 0.0 { usable_h } else { win_h });
    let finite_anchor = placement.anchor.filter(|anchor| {
        anchor.x.is_finite()
            && anchor.y.is_finite()
            && anchor.width.is_finite()
            && anchor.height.is_finite()
    });
    let centred = (win_w - width) / 2.0;
    // Half a pixel to the side would blur every icon in the palette, so it goes on a whole one.
    // `core` has no `f32::floor`.
    let (raw_x, raw_y) = match finite_anchor {
        Some(anchor) => (anchor.x, anchor.y + anchor.height + (margin / 2.0).min(8.0)),
        None => (centred - centred % 1.0, margin),
    };
    Rect {
        x: raw_x.max(0.0).min((win_w - width).max(0.0)),
        y: raw_y.max(0.0).min((win_h - height).max(0.0)),
        width,
        height,
    }
}

fn make_ui(style: PaletteStyle) -> Ui {
    let mut ui = Ui::new();
    ui.set_semantic_tree(true);
    ui.set_roles(style.ui_roles());
    ui
}

fn assemble_frame(
    style: PaletteStyle,
    (rect, inner): (Rect, Rect),
    radius: f32,
    frame: achart_ui::Frame,
    window: Placement,
) -> PaletteFrame {
    let [surface_cmd, border_cmd] = box_commands(style, rect, radius);
    let commands = vec![
        box_shadow(rect, radius),
        surface_cmd,
        border_cmd,
        Command::Clip {
            offset: Point::new(inner.x, inner.y),
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: inner.width,
                height: inner.height,
            },
            commands: frame.commands,
        },
    ];
    let popover = frame
        .popover
        .into_iter()
        .map(|popover| Command::Clip {
            offset: Point::new(inner.x, inner.y),
            // The whole window, since the list's shadow reaches past it.
            rect: Rect {
                x: -inner.x,
                y: -inner.y,
                width: window.window_width,
                height: window.window_height,
            },
            commands: popover.commands,
        })
        .collect();
    let shift = |r: Rect| Rect {
        x: r.x + inner.x,
        y: r.y + inner.y,
        ..r
    };
    let text_area = frame.text_area.map(|area| TextArea {
        field: shift(area.field),
        caret: shift(area.caret),
    });
    let semantic = frame.semantic.map(|mut node| {
        offset_semantic(&mut node, inner.x, inner.y);
        node
    });
    PaletteFrame {
        rect,
        commands,
        popover,
        text_area,
        semantic,
    }
}

/// The shadow the box casts on the window under it, in the theme's `color.shadow`, as the
/// mock's raised card (#677). Its corners are the box's: `radius` cut to half the box's
/// shorter side, or square when it isn't a length above 0.
fn box_shadow(rect: Rect, radius: f32) -> Command {
    let corner = if radius.is_finite() {
        radius.min(rect.width.min(rect.height) / 2.0).max(0.0)
    } else {
        0.0
    };
    Command::Shadow {
        rect,
        radius: Length::Pixels(corner),
        color: Paint::Token(ColorToken::Shadow),
        offset: Length::Token(LengthToken::ShadowOffset),
        blur: Length::Token(LengthToken::ShadowBlur),
    }
}

fn box_commands(style: PaletteStyle, rect: Rect, radius: f32) -> [Command; 2] {
    let stroke = Stroke {
        color: Paint::Token(style.border),
        width: Length::Token(LengthToken::ThinLineWidth),
        dash: Dash::SOLID,
    };
    let max_radius = rect.width.min(rect.height) / 2.0;
    if !(rect.width.is_finite()
        && rect.height.is_finite()
        && max_radius > 0.0
        && radius.is_finite()
        && radius > 0.0)
    {
        return [
            Command::FillRects {
                color: Paint::Token(style.surface),
                rects: vec![rect],
            },
            Command::StrokeRects {
                stroke,
                rects: vec![rect],
            },
        ];
    }
    let perimeter = shadow::rounded_outline(rect, radius.min(max_radius));
    let center = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    let triangles = shadow::fan(center, &perimeter);
    let mut outline = perimeter;
    if let Some(&first) = outline.first() {
        outline.push(first);
    }
    [
        Command::FillTriangles {
            color: Paint::Token(style.surface),
            triangles,
        },
        Command::Polyline {
            stroke,
            points: outline,
        },
    ]
}

fn offset_semantic(node: &mut SemanticNode, dx: f32, dy: f32) {
    node.rect.x += dx;
    node.rect.y += dy;
    for child in &mut node.children {
        offset_semantic(child, dx, dy);
    }
}

/// The box and its inside cut to `content` high, from the top, never past the tallest box the
/// window allows. The scroll areas inside keep longer content within that.
fn fit_box(tallest_box: Rect, room: Rect, content: f32, padding: f32) -> (Rect, Rect) {
    let content = content.max(0.0).min(room.height);
    let rect = Rect {
        height: (content + 2.0 * padding).min(tallest_box.height),
        ..tallest_box
    };
    let inner = Rect {
        height: content,
        ..room
    };
    (rect, inner)
}

fn inset_rect(rect: Rect, padding: f32) -> Rect {
    Rect {
        x: rect.x + padding,
        y: rect.y + padding,
        width: (rect.width - 2.0 * padding).max(0.0),
        height: (rect.height - 2.0 * padding).max(0.0),
    }
}

const fn empty_rect() -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    }
}
