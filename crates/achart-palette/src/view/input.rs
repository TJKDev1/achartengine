//! Keyboard, pointer, touch and IME input routing for [`Palette`] (ADR 0075).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::palette::{PlanStep, Scope};
use achart_draw::input::{
    Button as MouseButton, Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey,
    PointerAction, PointerEvent, TextEvent, TouchEvent, TouchPhase, WheelEvent,
};
use achart_draw::semantic::{Node as SemanticNode, Role as SemanticRole};
use achart_draw::theme::Lengths;
use achart_draw::{Point, Rect};
use achart_ui::{Area, Key};

use crate::form::{FormMessage, FormState, FormTarget};
use crate::history::RowId;
use crate::plan::{PlanEnvironment, PlanPlugin};
use crate::policy::is_contained;
use crate::rows::{
    BuiltRows, CommandOwner, PaletteAction, QueryContext, SymbolSearch, symbol_level_rows,
};
use crate::scope::parse_scope;
use crate::wait::{EnterDecision, QueryState, SelectionState};

use super::tree::{
    EscapeStep, PIN_SOURCE, SYMBOL_BACK, SYMBOL_TABS, UiMessage, build_tree, escape_step,
};
use super::{
    AskSession, DrawContext, FOLLOWUP_FIELD, ImeState, PALETTE_LIST, Palette, PaletteEffect,
    PaletteLevel, PaletteResponse, PressState, QUERY_FIELD,
};

/// Whether a UI dispatch may resolve a list row press (primary press/touch-start, or a touch
/// release completing a deferred tap inside an overflowing list or scroll area).
#[derive(Clone, Copy)]
enum DispatchKind<'a> {
    Normal,
    Press(&'a DrawContext<'a>),
}

impl Palette {
    /// Handles a pointer, wheel, keyboard or touch event in window pixels while the palette is
    /// open.
    ///
    /// Enforces ADR 0075's modal rules:
    /// - A press outside the palette closes it and consumes the event so nothing below sees it.
    /// - A row runs only on an Enter press or a click that went down after the palette opened.
    pub fn input(
        &mut self,
        event: &Input,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        if !self.state.open {
            return PaletteResponse::default();
        }
        let preview = self.state.row_preview.take();
        let mut response = match event {
            Input::Pointer(pointer) => self.handle_pointer(*pointer, ctx, draw),
            Input::Touch(touch) => self.handle_touch(*touch, ctx, draw),
            Input::Wheel(wheel) => {
                self.dispatch_ui(&self.local_wheel(*wheel), ctx, draw, DispatchKind::Normal)
            }
            Input::Key(key) => self.handle_key(key, ctx, draw),
        };
        response.effects = self.follow_selection(preview, response.effects, ctx);
        response
    }

    /// Handles an IME preedit, commit or focus event (ADR 0009).
    pub fn text(
        &mut self,
        event: &TextEvent,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        if !self.state.open {
            return PaletteResponse::default();
        }
        match event {
            TextEvent::Preedit { text, .. } => {
                self.state.ime = if text.is_empty() {
                    ImeState::Idle
                } else {
                    ImeState::Composing
                };
                let _cancelled = self.state.wait.cancel();
            }
            TextEvent::Commit(_) => {
                self.state.ime = ImeState::Idle;
                let _cancelled = self.state.wait.cancel();
            }
            TextEvent::FocusLost => {
                self.state.ime = ImeState::Idle;
                self.state.active_touch = None;
            }
            TextEvent::FocusGained => {}
        }
        let lengths = Lengths::from_theme(draw.theme);
        let ui_response = {
            let widget_tree = build_tree(&self.state, self.state.room, draw.theme);
            self.ui.text(&widget_tree, event, &lengths, draw.measure)
        };
        let preview = self.state.row_preview.take();
        let mut response = self.apply_ui_response(ui_response, ctx, DispatchKind::Normal);
        response.effects = self.follow_selection(preview, response.effects, ctx);
        response
    }

    /// Runs the first eligible row after an Enter wait resolves.
    pub(super) fn run_first_eligible(&mut self, ctx: &QueryContext<'_>) -> Vec<PaletteEffect> {
        let Some(index) = self.state.rows.default_enter else {
            return Vec::new();
        };
        self.activate_row_index(index, ctx)
    }

    fn handle_pointer(
        &mut self,
        pointer: PointerEvent,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        match pointer.action {
            PointerAction::Pressed(MouseButton::Primary) => {
                self.state.ime = ImeState::Idle;
                if !rect_contains(self.state.rect, pointer.point) {
                    return self.close_consuming();
                }
                self.state.press = PressState::Inside;
                let local = self.local_pointer(pointer);
                self.dispatch_ui(&local, ctx, draw, DispatchKind::Press(draw))
            }
            PointerAction::Pressed(_) => {
                if !rect_contains(self.state.rect, pointer.point) {
                    return self.close_consuming();
                }
                PaletteResponse {
                    used: true,
                    ..PaletteResponse::default()
                }
            }
            PointerAction::Released(MouseButton::Primary) => {
                let local = self.local_pointer(pointer);
                self.finish_press(pointer.point, &local, ctx, draw)
            }
            PointerAction::Left => {
                self.state.press = PressState::Idle;
                self.dispatch_ui(
                    &self.local_pointer(pointer),
                    ctx,
                    draw,
                    DispatchKind::Normal,
                )
            }
            PointerAction::Moved | PointerAction::Released(_) => self.dispatch_ui(
                &self.local_pointer(pointer),
                ctx,
                draw,
                DispatchKind::Normal,
            ),
        }
    }

    fn handle_touch(
        &mut self,
        touch: TouchEvent,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        if self.state.active_touch.is_some_and(|id| id != touch.finger) {
            return PaletteResponse {
                used: true,
                ..PaletteResponse::default()
            };
        }
        match touch.phase {
            TouchPhase::Started => {
                if !rect_contains(self.state.rect, touch.point) {
                    return self.close_consuming();
                }
                self.state.active_touch = Some(touch.finger);
                self.state.press = PressState::Inside;
                self.state.ime = ImeState::Idle;
                let local = self.local_touch(touch);
                self.dispatch_ui(&local, ctx, draw, DispatchKind::Press(draw))
            }
            TouchPhase::Ended => {
                let was_active = self.state.active_touch.take().is_some();
                if self.state.press == PressState::Idle && was_active {
                    let cancel = self.local_touch(TouchEvent {
                        phase: TouchPhase::Cancelled,
                        ..touch
                    });
                    let mut out = self.dispatch_ui(&cancel, ctx, draw, DispatchKind::Normal);
                    out.used = true;
                    return out;
                }
                let local = self.local_touch(touch);
                self.finish_press(touch.point, &local, ctx, draw)
            }
            TouchPhase::Cancelled => {
                self.state.active_touch = None;
                self.state.press = PressState::Idle;
                self.dispatch_ui(&self.local_touch(touch), ctx, draw, DispatchKind::Normal)
            }
            TouchPhase::Moved => {
                self.dispatch_ui(&self.local_touch(touch), ctx, draw, DispatchKind::Normal)
            }
        }
    }

    fn finish_press(
        &mut self,
        point: Point,
        local: &Input,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        let previous = core::mem::replace(&mut self.state.press, PressState::Idle);
        if previous == PressState::Idle {
            // Ignore releases whose press happened before the palette opened.
            return PaletteResponse {
                used: true,
                ..PaletteResponse::default()
            };
        }
        // A touch tap inside an overflowing list or scroll area defers `ListRowSelected` from
        // `Started` to `Ended`, so let an `Inside` release promote to `PressState::Row`.
        let kind = if previous == PressState::Inside {
            DispatchKind::Press(draw)
        } else {
            DispatchKind::Normal
        };
        let mut out = self.dispatch_ui(local, ctx, draw, kind);
        let pressed = match previous {
            PressState::Row { .. } => previous,
            PressState::Inside => core::mem::replace(&mut self.state.press, PressState::Idle),
            PressState::Idle => PressState::Idle,
        };
        if let PressState::Row { id, rect } = pressed
            && rect_contains(rect, point)
            && let Some(index) = self.state.rows.index_of(&id)
        {
            // The trailing square covers the chevron and its padding. The rest of the
            // command row still runs it, including on touch.
            let on_keys = matches!(self.state.level, PaletteLevel::Search)
                && point.x >= rect.x + rect.width - rect.height
                && self
                    .state
                    .rows
                    .get(index)
                    .is_some_and(|row| row.kind == crate::RowKind::Command);
            out.effects.extend(if on_keys {
                self.drill(index, ctx)
            } else {
                self.activate_row_index(index, ctx)
            });
            out.redraw = true;
        }
        out.used = true;
        out
    }

    fn handle_key(
        &mut self,
        event: &KeyEvent,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        if self.capturing_keys() {
            return redrawn(self.capture_key(event));
        }
        if event.state == KeyState::Released {
            let mut out =
                self.dispatch_ui(&Input::Key(event.clone()), ctx, draw, DispatchKind::Normal);
            out.used = true;
            return out;
        }
        match &self.state.level {
            PaletteLevel::Search => self.handle_search_key(event, ctx, draw),
            PaletteLevel::Form { .. } | PaletteLevel::Ask(_) => {
                self.handle_sublevel_key(event, ctx, draw)
            }
            PaletteLevel::Command(_) | PaletteLevel::Symbol { .. } => {
                self.handle_list_key(event, ctx, draw)
            }
        }
    }

    fn handle_search_key(
        &mut self,
        event: &KeyEvent,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        if self.state.ime == ImeState::Composing {
            let mut out =
                self.dispatch_ui(&Input::Key(event.clone()), ctx, draw, DispatchKind::Normal);
            out.used = true;
            return out;
        }
        let named = match &event.key {
            KeyName::Named(named) => Some(*named),
            KeyName::Character(_) | KeyName::Other => None,
        };
        if named == Some(NamedKey::Escape) && event.state == KeyState::Pressed {
            return self.escape(ctx);
        }
        if named == Some(NamedKey::ArrowRight)
            && event.state == KeyState::Pressed
            && event.modifiers == Modifiers::NONE
            && let Some(index) = self.drill_target()
        {
            return redrawn(self.drill(index, ctx));
        }
        if named == Some(NamedKey::Tab) && is_tab_step(event) && !self.state.tabs.is_empty() {
            return redrawn(self.step_tab(event.modifiers.shift, ctx));
        }
        if matches!(
            named,
            Some(NamedKey::ArrowUp | NamedKey::ArrowDown | NamedKey::PageUp | NamedKey::PageDown)
        ) {
            self.move_selection(named);
            return redrawn(Vec::new());
        }
        if named == Some(NamedKey::Backspace)
            && self.state.query.is_empty()
            && self.state.scope.is_some()
            && self.ui.focus() == Some(QUERY_FIELD)
        {
            return self.clear_scope(ctx);
        }
        if named == Some(NamedKey::Enter) && self.is_search_enter_focus() {
            if self.state.primary.is_held(event.modifiers) {
                return self.run_and_keep_open(event.state, ctx);
            }
            return self.handle_search_enter(event.state, ctx);
        }
        if self.state.wait.is_waiting() && is_wait_cancelling_key(event) {
            let _cancelled = self.state.wait.cancel();
        }
        let mut out = self.dispatch_ui(&Input::Key(event.clone()), ctx, draw, DispatchKind::Normal);
        out.used = true;
        out
    }

    /// Esc in the search level: cancels an Enter wait, then clears the typed query, then drops
    /// the scope, then closes the box (the palette mock's SPEC §5). The footer names the step
    /// it takes next.
    fn escape(&mut self, ctx: &QueryContext<'_>) -> PaletteResponse {
        if self.state.wait.cancel() {
            return PaletteResponse {
                used: true,
                redraw: true,
                ..PaletteResponse::default()
            };
        }
        match escape_step(&self.state.query, self.state.scope) {
            EscapeStep::Clear => self.clear_query(ctx),
            EscapeStep::Back => self.clear_scope(ctx),
            EscapeStep::Close => self.close_consuming(),
        }
    }

    /// Empties the query, keeping the scope, and lists what an empty query shows.
    fn clear_query(&mut self, ctx: &QueryContext<'_>) -> PaletteResponse {
        self.state.query.clear();
        self.state.user_moved_selection = false;
        self.state.press = PressState::Idle;
        self.ui.set_focus(Some(QUERY_FIELD));
        self.refresh(ctx);
        PaletteResponse {
            effects: vec![PaletteEffect::QueryChanged {
                scope: self.state.scope,
                query: String::new(),
            }],
            used: true,
            redraw: true,
            ..PaletteResponse::default()
        }
    }

    /// The row Enter runs: the one the user moved to, or else the default.
    fn enter_target(&self) -> Option<usize> {
        if self.state.user_moved_selection {
            self.selected_index()
        } else {
            self.state.rows.default_enter
        }
    }

    /// The row → opens, if → would open one: the row Enter runs, when it has a level of its own
    /// and the caret stands at the end of the query, where → has nothing left to move past.
    fn drill_target(&self) -> Option<usize> {
        if self.ui.focus() != Some(QUERY_FIELD)
            || self.ui.caret(QUERY_FIELD) != Some(self.state.query.len())
        {
            return None;
        }
        let index = self.enter_target()?;
        let row = self.state.rows.get(index)?;
        super::tree::drill_label(row).map(|_| index)
    }

    /// Opens a command's Keys, an Add's form or a symbol's timeframes.
    fn drill(&mut self, index: usize, ctx: &QueryContext<'_>) -> Vec<PaletteEffect> {
        let _cancelled = self.state.wait.cancel();
        let Some(row) = self.state.rows.get(index).cloned() else {
            return Vec::new();
        };
        match row.action.clone() {
            PaletteAction::RunAppCommand { command, .. } => {
                self.enter_keys(row, CommandOwner::App, command);
                Vec::new()
            }
            PaletteAction::RunPluginCommand {
                plugin, command, ..
            } => {
                self.enter_keys(row, CommandOwner::Plugin(plugin), command);
                Vec::new()
            }
            PaletteAction::OpenCommandForm { owner, command, .. } => {
                self.enter_keys(row, owner, command);
                Vec::new()
            }
            PaletteAction::AddPlugin {
                plugin,
                inputs,
                place,
            } => self.enter_add_form(&plugin, inputs, place, ctx),
            PaletteAction::OpenAddForm { .. } => self.activate_row_index(index, ctx),
            PaletteAction::OpenCatalogEntry {
                plugin,
                entry_id,
                timeframe,
            } => self
                .enter_symbol_level((&plugin, &entry_id), timeframe, ctx)
                .unwrap_or_else(|| self.activate_row_index(index, ctx)),
            PaletteAction::OpenSymbol { .. }
            | PaletteAction::SetAppSetting { .. }
            | PaletteAction::SetNodeSetting { .. }
            | PaletteAction::OpenSettingInForm { .. }
            | PaletteAction::OpenWorkspace { .. }
            | PaletteAction::SearchProviderOnce { .. }
            | PaletteAction::RetryProvider { .. }
            | PaletteAction::SubmitAsk { .. }
            | PaletteAction::ReviewPlugin { .. }
            | PaletteAction::UseScope { .. }
            | PaletteAction::SetSeriesSetting { .. }
            | PaletteAction::SetDefaultSetting { .. }
            | PaletteAction::SearchAllSources
            | PaletteAction::NoOp => Vec::new(),
        }
    }

    /// Opens the level of the catalog entry `entry_id` from `plugin`: its timeframes, then the
    /// app's commands that act on a symbol, starting on `timeframe` when the row named one. The
    /// query, its rows and the selection wait underneath. Returns `None`, opening nothing, when
    /// the entry is gone or its level would be empty, so the caller runs the row instead.
    fn enter_symbol_level(
        &mut self,
        (plugin, entry_id): (&str, &str),
        timeframe: Option<usize>,
        ctx: &QueryContext<'_>,
    ) -> Option<Vec<PaletteEffect>> {
        let entry = ctx
            .sources
            .catalog_entries
            .iter()
            .find(|entry| entry.plugin_id == plugin && entry.entry.id == entry_id)?;
        let (rows, default_enter) = symbol_level_rows(entry, ctx.sources);
        if rows.is_empty() {
            return None;
        }
        // A row such as `btc 4h` named its timeframe; the level starts there.
        let default_enter = timeframe
            .filter(|index| *index < entry.entry.timeframes.len())
            .or(default_enter);
        self.state.level_return = Some((
            self.state.selected_id.take(),
            self.state.user_moved_selection,
        ));
        self.state.selected_id = default_enter
            .and_then(|index| rows.get(index))
            .map(|row| row.id.clone());
        self.state.rows = BuiltRows {
            rows,
            default_enter,
            sent_to: Vec::new(),
        };
        self.state.groups = super::tree::build_groups(&self.state.rows.rows, self.state.scope);
        self.state.level = PaletteLevel::Symbol {
            title: entry.entry.title.clone(),
        };
        self.ui.set_focus(Some(QUERY_FIELD));
        Some(Vec::new())
    }

    /// Goes back from a list level to the query it was opened from: its rows, the row that
    /// was selected if it is still there, and the caret at the query's end, where → found it.
    fn leave_list_level(&mut self, ctx: &QueryContext<'_>) {
        if self.cancel_keys() {
            return;
        }
        self.state.level = PaletteLevel::Search;
        let (selected, moved) = self.state.level_return.take().unwrap_or((None, false));
        self.state.user_moved_selection = moved;
        self.state.selected_id = selected;
        self.refresh(ctx);
        // The level's tree has no query field, so drawing it dropped the field's caret.
        self.ui.set_focus(Some(QUERY_FIELD));
        self.ui.set_caret(QUERY_FIELD, self.state.query.len());
    }

    /// A key on a list level: ↑ and ↓ move, Enter runs the row, Esc and ← go back up, and
    /// the rest reach the controls (the palette mock's SPEC §6). ← always goes up, since the
    /// level has no text field whose caret it could move. Keys held with Ctrl, Alt or the
    /// platform key, and Enter on the focused Back button, reach the controls too.
    fn handle_list_key(
        &mut self,
        event: &KeyEvent,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        let modifiers = event.modifiers;
        let plain = !modifiers.control && !modifiers.alt && !modifiers.meta && !modifiers.shift;
        let named = match &event.key {
            KeyName::Named(named) if plain => Some(*named),
            KeyName::Named(_) | KeyName::Character(_) | KeyName::Other => None,
        };
        let pressed = event.state == KeyState::Pressed;
        let on_back = self.ui.focus() == Some(SYMBOL_BACK);
        let handled = |effects| PaletteResponse {
            effects,
            used: true,
            redraw: true,
            ..PaletteResponse::default()
        };
        match named {
            Some(NamedKey::Escape | NamedKey::ArrowLeft) if pressed => {
                self.leave_list_level(ctx);
                handled(Vec::new())
            }
            Some(
                NamedKey::ArrowUp | NamedKey::ArrowDown | NamedKey::PageUp | NamedKey::PageDown,
            ) => {
                self.move_selection(named);
                handled(Vec::new())
            }
            Some(NamedKey::Enter) if pressed && !on_back => {
                let effects = self
                    .selected_index()
                    .map(|index| self.activate_row_index(index, ctx))
                    .unwrap_or_default();
                handled(effects)
            }
            Some(_) | None => {
                let mut out =
                    self.dispatch_ui(&Input::Key(event.clone()), ctx, draw, DispatchKind::Normal);
                out.used = true;
                out
            }
        }
    }

    /// Mod+Enter: runs the row Enter runs and keeps the box open with the query cleared, so
    /// pressing it again doesn't run the row twice (the palette mock's SPEC §5). While catalogs
    /// load and the user hasn't picked a row, the default may still change, so it acts as Enter
    /// does and waits; a row that can't stay open runs as Enter runs it too.
    fn run_and_keep_open(&mut self, state: KeyState, ctx: &QueryContext<'_>) -> PaletteResponse {
        let target = self.enter_target();
        let keeps = target
            .and_then(|index| self.state.rows.get(index))
            .is_some_and(super::tree::keeps_open);
        let settled = self.state.user_moved_selection || self.state.wait.pending_count() == 0;
        let (Some(index), true, true, KeyState::Pressed) = (target, keeps, settled, state) else {
            return self.handle_search_enter(state, ctx);
        };
        let _cancelled = self.state.wait.cancel();
        let Some(action) = self.state.rows.get(index).map(|row| row.action.clone()) else {
            return self.handle_search_enter(state, ctx);
        };
        let mut response = self.clear_query(ctx);
        response.effects.insert(0, PaletteEffect::Activate(action));
        response
    }

    fn is_search_enter_focus(&self) -> bool {
        match self.ui.focus() {
            None | Some(QUERY_FIELD | PALETTE_LIST) => true,
            Some(focused) => {
                (0..self.state.groups.len()).any(|i| super::tree::group_list_key(i) == focused)
            }
        }
    }

    fn handle_search_enter(&mut self, state: KeyState, ctx: &QueryContext<'_>) -> PaletteResponse {
        if state != KeyState::Pressed {
            return PaletteResponse {
                used: true,
                ..PaletteResponse::default()
            };
        }
        if self.state.scope == Some(Scope::Ask) && !self.state.user_moved_selection {
            let effects = self.submit_ask_from_search(ctx);
            return PaletteResponse {
                effects,
                used: true,
                redraw: true,
                ..PaletteResponse::default()
            };
        }
        let selection = if self.state.user_moved_selection {
            SelectionState::UserMoved
        } else {
            SelectionState::Default
        };
        let query = if self.state.query.trim().is_empty() {
            QueryState::Empty
        } else {
            QueryState::NonEmpty
        };
        match self.state.wait.on_enter(ctx.now, selection, query) {
            EnterDecision::Waiting { .. } => PaletteResponse {
                used: true,
                redraw: true,
                ..PaletteResponse::default()
            },
            EnterDecision::RunNow => {
                let target = self.enter_target();
                let effects = target.map_or_else(Vec::new, |idx| self.activate_row_index(idx, ctx));
                PaletteResponse {
                    effects,
                    used: true,
                    redraw: true,
                    ..PaletteResponse::default()
                }
            }
        }
    }

    fn handle_sublevel_key(
        &mut self,
        event: &KeyEvent,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        let pressed_named = if event.state == KeyState::Pressed {
            match &event.key {
                KeyName::Named(named) => Some(*named),
                KeyName::Character(_) | KeyName::Other => None,
            }
        } else {
            None
        };
        let form_input_ready = self.state.ime != ImeState::Composing
            && matches!(
                &self.state.level,
                PaletteLevel::Form { state, .. } if state.is_text_or_number_focus(self.ui.focus())
            );
        let mut out = self.dispatch_ui(&Input::Key(event.clone()), ctx, draw, DispatchKind::Normal);
        if pressed_named == Some(NamedKey::Escape) && !out.used {
            out.effects.extend(self.leave_sublevel());
            out.redraw = true;
        } else if pressed_named == Some(NamedKey::Enter)
            && matches!(self.state.level, PaletteLevel::Form { .. })
            && (!out.used || form_input_ready)
        {
            self.confirm_form(ctx, &mut out.effects);
            out.redraw = true;
        }
        out.used = true;
        out
    }

    fn move_selection(&mut self, key: Option<NamedKey>) {
        let _cancelled = self.state.wait.cancel();
        let len = self.state.rows.rows.len();
        if len == 0 {
            self.state.selected_id = None;
            return;
        }
        let step = self.state.style.max_group_rows.max(1);
        let current = self.selected_index();
        let next = match (key, current) {
            (Some(NamedKey::ArrowDown | NamedKey::PageDown), None) => 0,
            (Some(NamedKey::ArrowUp | NamedKey::PageUp), None) => len - 1,
            (Some(NamedKey::ArrowDown), Some(i)) => (i + 1) % len,
            (Some(NamedKey::ArrowUp), Some(i)) => i.checked_sub(1).unwrap_or(len - 1),
            (Some(NamedKey::PageDown), Some(i)) => (i + step).min(len - 1),
            (Some(NamedKey::PageUp), Some(i)) => i.saturating_sub(step),
            _ => return,
        };
        if let Some(row) = self.state.rows.get(next) {
            self.state.selected_id = Some(row.id.clone());
            self.state.user_moved_selection = true;
        }
    }

    fn clear_scope(&mut self, ctx: &QueryContext<'_>) -> PaletteResponse {
        self.state.scope = None;
        self.state.user_moved_selection = false;
        self.state.press = PressState::Idle;
        let _cancelled = self.state.wait.cancel();
        self.ui.set_focus(Some(QUERY_FIELD));
        self.refresh(ctx);
        let mut effects = Vec::new();
        // Leaving `@` stops its catalogs, so `@` typed again starts on the Pinned tab.
        let symbols = core::mem::take(&mut self.state.symbols);
        if symbols != SymbolSearch::CurrentAndPinned {
            effects.push(PaletteEffect::SymbolSearchChanged(
                SymbolSearch::CurrentAndPinned,
            ));
        }
        effects.push(PaletteEffect::QueryChanged {
            scope: None,
            query: self.state.query.clone(),
        });
        PaletteResponse {
            effects,
            used: true,
            redraw: true,
            ..PaletteResponse::default()
        }
    }

    fn dispatch_ui(
        &mut self,
        local_event: &Input,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
        kind: DispatchKind<'_>,
    ) -> PaletteResponse {
        let lengths = Lengths::from_theme(draw.theme);
        let ui_response = {
            let widget_tree = build_tree(&self.state, self.state.room, draw.theme);
            self.ui
                .input(&widget_tree, local_event, &lengths, draw.measure)
        };
        self.apply_ui_response(ui_response, ctx, kind)
    }

    fn apply_ui_response(
        &mut self,
        response: achart_ui::Response<UiMessage>,
        ctx: &QueryContext<'_>,
        kind: DispatchKind<'_>,
    ) -> PaletteResponse {
        let mut effects = Vec::new();
        for message in response.messages {
            self.apply_message(message, ctx, kind, &mut effects);
        }
        // A press on the `@` tabs or the pin control takes the focus, and a press on the tab
        // already shown sends no message, so the query field takes it back here: typing and
        // Enter keep working, and Tab keeps stepping through the tabs.
        if matches!(self.ui.focus(), Some(key) if key == SYMBOL_TABS || key == PIN_SOURCE) {
            self.ui.set_focus(Some(QUERY_FIELD));
        }
        PaletteResponse {
            effects,
            used: response.used,
            redraw: response.redraw,
            cursor: response.cursor,
            copied: response.copied,
        }
    }

    fn apply_message(
        &mut self,
        message: UiMessage,
        ctx: &QueryContext<'_>,
        kind: DispatchKind<'_>,
        effects: &mut Vec<PaletteEffect>,
    ) {
        match message {
            UiMessage::QueryEdited(text) => self.on_query_edited(text, ctx, effects),
            UiMessage::QuerySubmitted => {
                let enter = self.handle_search_enter(KeyState::Pressed, ctx);
                effects.extend(enter.effects);
            }
            UiMessage::ClearScope => {
                let cleared = self.clear_scope(ctx);
                effects.extend(cleared.effects);
            }
            UiMessage::SymbolTab(index) => effects.extend(self.select_tab(index, ctx)),
            UiMessage::TogglePin => effects.extend(self.pin_pressed()),
            UiMessage::SymbolBack => self.leave_list_level(ctx),
            UiMessage::ListRowSelected(index) => self.on_list_row_selected(index, kind),
            UiMessage::DisableSearchAsYouType(plugin) => {
                self.ui.set_focus(Some(QUERY_FIELD));
                effects.push(PaletteEffect::DisableSearchAsYouType { plugin });
            }
            UiMessage::Form(form_msg) => self.on_form_message(form_msg, ctx, effects),
            UiMessage::AskBack => effects.extend(self.leave_sublevel()),
            UiMessage::AskFollowUpEdited(text) => {
                if let PaletteLevel::Ask(session) = &mut self.state.level {
                    session.follow_up = text;
                }
            }
            UiMessage::AskFollowUpSubmitted => self.on_ask_followup(effects),
            UiMessage::TogglePlanStep(step_id) => {
                if let PaletteLevel::Ask(session) = &mut self.state.level
                    && let Some(plan) = &mut session.plan
                {
                    let _changed = plan.toggle_step(step_id);
                }
            }
            UiMessage::EditPlanAddStep(step_id) => self.open_plan_step_editor(step_id, ctx),
            UiMessage::RunPlan => self.on_run_plan(effects),
        }
    }

    fn on_query_edited(
        &mut self,
        text: String,
        ctx: &QueryContext<'_>,
        effects: &mut Vec<PaletteEffect>,
    ) {
        if self.state.scope.is_none() {
            let parsed = parse_scope(&text, None);
            if parsed.from_prefix {
                self.state.scope = parsed.scope;
                self.state.query = String::from(parsed.raw_body);
            } else {
                self.state.query = text;
            }
        } else {
            self.state.query = text;
        }
        self.state.user_moved_selection = false;
        self.state.press = PressState::Idle;
        let _cancelled = self.state.wait.cancel();
        self.refresh(ctx);
        effects.push(PaletteEffect::QueryChanged {
            scope: self.state.scope,
            query: self.state.query.clone(),
        });
    }

    fn on_list_row_selected(&mut self, index: usize, kind: DispatchKind<'_>) {
        let _cancelled = self.state.wait.cancel();
        let Some(row_id) = self.state.rows.get(index).map(|row| row.id.clone()) else {
            return;
        };
        self.state.selected_id = Some(row_id.clone());
        self.state.user_moved_selection = true;
        if let DispatchKind::Press(draw) = kind
            && let Some(rect) = self.list_row_rect(&row_id, draw)
        {
            self.state.press = PressState::Row { id: row_id, rect };
        }
    }

    fn list_row_rect(&mut self, row_id: &RowId, draw: &DrawContext<'_>) -> Option<Rect> {
        let lengths = Lengths::from_theme(draw.theme);
        let area = Area {
            width: self.state.inner.width,
            height: self.state.room,
            focused: true,
        };
        let frame = {
            let widget_tree = build_tree(&self.state, self.state.room, draw.theme);
            self.ui.view(&widget_tree, area, &lengths, draw.measure)
        };
        let root = frame.semantic.as_ref()?;
        let target_id = Key::named(row_id.as_str()).0;
        let local = find_list_row_rect(root, target_id)?;
        Some(Rect {
            x: local.x + self.state.inner.x,
            y: local.y + self.state.inner.y,
            width: local.width,
            height: local.height,
        })
    }

    fn on_form_message(
        &mut self,
        message: FormMessage,
        ctx: &QueryContext<'_>,
        effects: &mut Vec<PaletteEffect>,
    ) {
        match message {
            FormMessage::Set(field, value) => {
                if let PaletteLevel::Form { state, .. } = &mut self.state.level
                    && state.set_value(&field, value)
                {
                    maybe_emit_preview(state, effects);
                }
            }
            FormMessage::Draft(field, text) => {
                if let PaletteLevel::Form { state, .. } = &mut self.state.level {
                    state.set_draft(&field, text);
                }
            }
            FormMessage::SubmitDraft(field) => {
                if let PaletteLevel::Form { state, .. } = &mut self.state.level
                    && state.commit_draft(&field)
                {
                    maybe_emit_preview(state, effects);
                }
            }
            FormMessage::Place(place) => {
                if let PaletteLevel::Form { state, .. } = &mut self.state.level
                    && state.set_place(place)
                {
                    maybe_emit_preview(state, effects);
                }
            }
            FormMessage::Back => effects.extend(self.leave_sublevel()),
            FormMessage::Confirm => self.confirm_form(ctx, effects),
        }
    }

    fn confirm_form(&mut self, ctx: &QueryContext<'_>, effects: &mut Vec<PaletteEffect>) {
        let PaletteLevel::Form { state, .. } = &mut self.state.level else {
            return;
        };
        if !state.validate_all() {
            return;
        }
        let prev = core::mem::replace(&mut self.state.level, PaletteLevel::Search);
        let PaletteLevel::Form {
            mut state,
            return_to_ask,
        } = prev
        else {
            return;
        };
        state.preview_active = false;
        match state.target {
            FormTarget::AddPlugin {
                plugin_id, place, ..
            } => {
                effects.push(PaletteEffect::Activate(PaletteAction::AddPlugin {
                    plugin: plugin_id,
                    inputs: state.values,
                    place,
                }));
                effects.extend(self.close());
            }
            FormTarget::Command {
                owner, command_id, ..
            } => {
                let action = match owner {
                    CommandOwner::App => PaletteAction::RunAppCommand {
                        command: command_id,
                        arguments: Some(state.values),
                    },
                    CommandOwner::Plugin(plugin) => PaletteAction::RunPluginCommand {
                        plugin,
                        command: command_id,
                        arguments: Some(state.values),
                    },
                };
                effects.push(PaletteEffect::Activate(action));
                effects.extend(self.close());
            }
            FormTarget::PlanAddStep { step_id, place, .. } => {
                self.confirm_plan_add_step((step_id, place), state, return_to_ask, ctx);
            }
        }
    }

    fn confirm_plan_add_step(
        &mut self,
        (step_id, place): (u32, achart_abi::palette::PanePlace),
        mut state: Box<FormState>,
        return_to_ask: Option<Box<AskSession>>,
        ctx: &QueryContext<'_>,
    ) {
        let Some(mut session) = return_to_ask else {
            return;
        };
        let update_result = if let Some(plan) = &mut session.plan {
            let env = plan_env_from_sources(ctx);
            plan.update_add_step(step_id, state.values.clone(), place, &env.as_env())
        } else {
            Ok(())
        };
        match update_result {
            Ok(()) => {
                self.state.level = PaletteLevel::Ask(session);
                self.ui.set_focus(Some(FOLLOWUP_FIELD));
            }
            Err(rejection) => {
                state.error = Some(String::from(rejection.reason()));
                self.state.level = PaletteLevel::Form {
                    state,
                    return_to_ask: Some(session),
                };
            }
        }
    }

    fn leave_sublevel(&mut self) -> Vec<PaletteEffect> {
        let mut effects = Vec::new();
        let prev = core::mem::replace(&mut self.state.level, PaletteLevel::Search);
        match prev {
            PaletteLevel::Form {
                state,
                return_to_ask,
            } => {
                if state.preview_active {
                    effects.push(PaletteEffect::AbandonPreview);
                }
                if let Some(session) = return_to_ask {
                    self.state.level = PaletteLevel::Ask(session);
                    self.ui.set_focus(Some(FOLLOWUP_FIELD));
                } else {
                    // The form's tree has no query field, so drawing it dropped the field's
                    // caret; it goes back to the query's end, where → found it.
                    self.ui.set_focus(Some(QUERY_FIELD));
                    self.ui.set_caret(QUERY_FIELD, self.state.query.len());
                }
            }
            PaletteLevel::Ask(_) | PaletteLevel::Command(_) | PaletteLevel::Symbol { .. } => {
                self.ui.set_focus(Some(QUERY_FIELD));
            }
            PaletteLevel::Search => {}
        }
        effects
    }

    fn open_plan_step_editor(&mut self, step_id: u32, ctx: &QueryContext<'_>) {
        let prev = core::mem::replace(&mut self.state.level, PaletteLevel::Search);
        let PaletteLevel::Ask(session) = prev else {
            self.state.level = prev;
            return;
        };
        let found = session
            .plan
            .as_ref()
            .and_then(|plan| plan.steps.iter().find(|s| s.id == step_id))
            .and_then(|checked| match &checked.step {
                PlanStep::Add {
                    plugin,
                    inputs,
                    place,
                } => Some((plugin.clone(), inputs.clone(), *place)),
                PlanStep::Command { .. }
                | PlanStep::Set { .. }
                | PlanStep::PluginCommand { .. } => None,
            });
        let Some((plugin_id, inputs, place)) = found else {
            self.state.level = PaletteLevel::Ask(session);
            return;
        };
        let Some(plugin) = ctx
            .sources
            .add_plugins
            .iter()
            .find(|p| p.plugin_id == plugin_id)
        else {
            self.state.level = PaletteLevel::Ask(session);
            return;
        };
        let state = FormState::new(
            FormTarget::PlanAddStep {
                step_id,
                plugin_id,
                plugin_name: plugin.name.clone(),
                place,
            },
            plugin.schema.clone(),
            &inputs,
        );
        let focus = state.initial_focus_key();
        self.state.level = PaletteLevel::Form {
            state: Box::new(state),
            return_to_ask: Some(session),
        };
        self.ui.set_focus(Some(focus));
    }

    fn on_ask_followup(&mut self, effects: &mut Vec<PaletteEffect>) {
        let PaletteLevel::Ask(session) = &mut self.state.level else {
            return;
        };
        let question = String::from(session.follow_up.trim());
        if question.is_empty() {
            return;
        }
        session.follow_up.clear();
        session.question.clone_from(&question);
        session.loading = true;
        session.problem = None;
        effects.push(PaletteEffect::SubmitAsk {
            plugin: session.provider_id.clone(),
            question,
            thread: session.thread,
        });
    }

    fn on_run_plan(&mut self, effects: &mut Vec<PaletteEffect>) {
        let PaletteLevel::Ask(session) = &self.state.level else {
            return;
        };
        let Some(plan) = &session.plan else {
            return;
        };
        let Some(undo_title) = plan.undo_title() else {
            return;
        };
        let steps: Vec<crate::plan::CheckedStep> =
            plan.runnable_steps().into_iter().cloned().collect();
        effects.push(PaletteEffect::RunPlan { steps, undo_title });
        effects.extend(self.close());
    }

    fn submit_ask_from_search(&mut self, ctx: &QueryContext<'_>) -> Vec<PaletteEffect> {
        let question = String::from(self.state.query.trim());
        if question.is_empty() {
            return Vec::new();
        }
        let target_provider = self
            .state
            .rows
            .rows
            .iter()
            .find_map(|row| ask_plugin_of(&row.action))
            .map(String::from);
        let Some(plugin_id) = target_provider else {
            return Vec::new();
        };
        self.start_ask_session(&plugin_id, question, ctx)
    }

    fn start_ask_session(
        &mut self,
        plugin_id: &str,
        question: String,
        ctx: &QueryContext<'_>,
    ) -> Vec<PaletteEffect> {
        if question.trim().is_empty() {
            return Vec::new();
        }
        let provider_name = ctx
            .sources
            .ask_providers
            .iter()
            .find(|p| p.plugin_id == plugin_id)
            .map_or_else(|| String::from(plugin_id), |p| p.name.clone());
        let thread = self.state.next_thread;
        self.state.next_thread = self.state.next_thread.saturating_add(1);
        self.state.level = PaletteLevel::Ask(Box::new(AskSession {
            provider_id: String::from(plugin_id),
            provider_name,
            thread,
            question: question.clone(),
            follow_up: String::new(),
            loading: true,
            answer_text: None,
            problem: None,
            plan: None,
        }));
        self.ui.set_focus(Some(FOLLOWUP_FIELD));
        vec![PaletteEffect::SubmitAsk {
            plugin: String::from(plugin_id),
            question,
            thread,
        }]
    }

    fn activate_row_index(&mut self, index: usize, ctx: &QueryContext<'_>) -> Vec<PaletteEffect> {
        let Some(action) = self.state.rows.get(index).map(|row| row.action.clone()) else {
            return Vec::new();
        };
        if let Some(effects) = self.choose_key_row(index) {
            return effects;
        }
        if matches!(self.state.level, PaletteLevel::Command(_)) {
            self.leave_list_level(ctx);
        }
        match action {
            PaletteAction::NoOp => Vec::new(),
            PaletteAction::UseScope { scope } => self.use_scope(scope, ctx),
            PaletteAction::SearchProviderOnce { .. } | PaletteAction::RetryProvider { .. } => {
                self.ui.set_focus(Some(QUERY_FIELD));
                vec![PaletteEffect::Activate(action)]
            }
            PaletteAction::SubmitAsk { plugin, question } => {
                self.start_ask_session(&plugin, question, ctx)
            }
            PaletteAction::SearchAllSources => self.search_all_sources(ctx),
            PaletteAction::OpenAddForm {
                plugin,
                inputs,
                place,
            } => self.enter_add_form(&plugin, inputs, place, ctx),
            PaletteAction::OpenCommandForm {
                owner,
                command,
                arguments,
            } => self.enter_command_form(owner, &command, arguments, ctx),
            PaletteAction::RunAppCommand { .. }
            | PaletteAction::RunPluginCommand { .. }
            | PaletteAction::OpenCatalogEntry { .. }
            | PaletteAction::OpenSymbol { .. }
            | PaletteAction::AddPlugin { .. }
            | PaletteAction::SetAppSetting { .. }
            | PaletteAction::SetNodeSetting { .. }
            | PaletteAction::SetSeriesSetting { .. }
            | PaletteAction::SetDefaultSetting { .. }
            | PaletteAction::OpenSettingInForm { .. }
            | PaletteAction::OpenWorkspace { .. }
            | PaletteAction::ReviewPlugin { .. } => {
                let mut effects = vec![PaletteEffect::Activate(action)];
                effects.extend(self.close());
                effects
            }
        }
    }

    /// Moves to the next tab, or the one before with `back`, wrapping round. After All sources
    /// it starts from the Pinned tab.
    fn step_tab(&mut self, back: bool, ctx: &QueryContext<'_>) -> Vec<PaletteEffect> {
        let count = self.state.tabs.len() + 1;
        let next = match (self.state.tab_index(), back) {
            (None, false) => 1,
            (None, true) => count - 1,
            (Some(index), false) => (index + 1) % count,
            (Some(index), true) => (index + count - 1) % count,
        };
        self.select_tab(next, ctx)
    }

    /// Shows tab `index`: 0 for Pinned, then the source tabs.
    pub(crate) fn select_tab(
        &mut self,
        index: usize,
        ctx: &QueryContext<'_>,
    ) -> Vec<PaletteEffect> {
        let symbols = match index.checked_sub(1) {
            None => SymbolSearch::CurrentAndPinned,
            Some(source) => match self.state.tabs.get(source) {
                Some(tab) => SymbolSearch::Source(tab.plugin_id.clone()),
                None => return Vec::new(),
            },
        };
        self.change_symbol_search(symbols, ctx)
    }

    /// Shows `symbols`, refreshes the rows and tells the host which catalogs to run and to send
    /// them the query.
    fn change_symbol_search(
        &mut self,
        symbols: SymbolSearch,
        ctx: &QueryContext<'_>,
    ) -> Vec<PaletteEffect> {
        if self.state.symbols == symbols {
            return Vec::new();
        }
        self.state.symbols = symbols.clone();
        self.state.user_moved_selection = false;
        let _cancelled = self.state.wait.cancel();
        self.refresh(ctx);
        vec![
            PaletteEffect::SymbolSearchChanged(symbols),
            PaletteEffect::QueryChanged {
                scope: self.state.scope,
                query: self.state.query.clone(),
            },
        ]
    }

    /// Widens the `@` search to every source and keeps the box open on the same query, so the
    /// user picks from what the other catalogs answer.
    fn search_all_sources(&mut self, ctx: &QueryContext<'_>) -> Vec<PaletteEffect> {
        self.ui.set_focus(Some(QUERY_FIELD));
        self.change_symbol_search(SymbolSearch::AllSources, ctx)
    }

    /// Narrows the palette to `scope` with an empty query, as typing its prefix does.
    fn use_scope(&mut self, scope: Scope, ctx: &QueryContext<'_>) -> Vec<PaletteEffect> {
        self.state.scope = Some(scope);
        self.state.query.clear();
        self.state.user_moved_selection = false;
        self.state.press = PressState::Idle;
        self.ui.set_focus(Some(QUERY_FIELD));
        self.refresh(ctx);
        vec![PaletteEffect::QueryChanged {
            scope: Some(scope),
            query: String::new(),
        }]
    }

    fn enter_add_form(
        &mut self,
        plugin_id: &str,
        inputs: achart_core::Settings,
        place: achart_abi::palette::PanePlace,
        ctx: &QueryContext<'_>,
    ) -> Vec<PaletteEffect> {
        let Some(plugin) = ctx
            .sources
            .add_plugins
            .iter()
            .find(|p| p.plugin_id == plugin_id)
        else {
            return vec![PaletteEffect::Activate(PaletteAction::OpenAddForm {
                plugin: String::from(plugin_id),
                inputs,
                place,
            })];
        };
        let contained = is_contained(&plugin.manifest);
        let mut state = FormState::new(
            FormTarget::AddPlugin {
                plugin_id: plugin.plugin_id.clone(),
                plugin_name: plugin.name.clone(),
                contained,
                place,
            },
            plugin.schema.clone(),
            &inputs,
        );
        let mut effects = Vec::new();
        maybe_emit_preview(&mut state, &mut effects);
        let focus = state.initial_focus_key();
        self.state.level = PaletteLevel::Form {
            state: Box::new(state),
            return_to_ask: None,
        };
        self.ui.set_focus(Some(focus));
        effects
    }

    fn enter_command_form(
        &mut self,
        owner: CommandOwner,
        command_id: &str,
        arguments: achart_core::Settings,
        ctx: &QueryContext<'_>,
    ) -> Vec<PaletteEffect> {
        let found = match &owner {
            CommandOwner::App => ctx
                .sources
                .app_commands
                .iter()
                .find(|c| c.command.id == command_id)
                .and_then(|c| {
                    c.command
                        .parameters
                        .as_ref()
                        .map(|schema| (c.command.title.clone(), schema.clone()))
                }),
            CommandOwner::Plugin(plugin) => ctx
                .sources
                .plugin_commands
                .iter()
                .find(|c| c.plugin_id == *plugin && c.command.id == command_id)
                .and_then(|c| {
                    c.command
                        .parameters
                        .as_ref()
                        .map(|schema| (c.command.title.clone(), schema.clone()))
                }),
        };
        let Some((command_title, schema)) = found else {
            return vec![PaletteEffect::Activate(PaletteAction::OpenCommandForm {
                owner,
                command: String::from(command_id),
                arguments,
            })];
        };
        let state = FormState::new(
            FormTarget::Command {
                owner,
                command_id: String::from(command_id),
                command_title,
            },
            schema,
            &arguments,
        );
        let focus = state.initial_focus_key();
        self.state.level = PaletteLevel::Form {
            state: Box::new(state),
            return_to_ask: None,
        };
        self.ui.set_focus(Some(focus));
        Vec::new()
    }

    fn close_consuming(&mut self) -> PaletteResponse {
        PaletteResponse {
            effects: self.close(),
            used: true,
            redraw: true,
            ..PaletteResponse::default()
        }
    }

    fn local_pointer(&self, pointer: PointerEvent) -> Input {
        Input::Pointer(PointerEvent {
            point: self.to_inner(pointer.point),
            ..pointer
        })
    }

    fn local_wheel(&self, wheel: WheelEvent) -> Input {
        Input::Wheel(WheelEvent {
            point: self.to_inner(wheel.point),
            ..wheel
        })
    }

    fn local_touch(&self, touch: TouchEvent) -> Input {
        Input::Touch(TouchEvent {
            point: self.to_inner(touch.point),
            ..touch
        })
    }

    fn to_inner(&self, point: Point) -> Point {
        Point::new(point.x - self.state.inner.x, point.y - self.state.inner.y)
    }
}

fn maybe_emit_preview(state: &mut FormState, effects: &mut Vec<PaletteEffect>) {
    if !state.previews() || !state.refused.is_empty() {
        return;
    }
    if let FormTarget::AddPlugin {
        plugin_id, place, ..
    } = &state.target
    {
        state.preview_active = true;
        effects.push(PaletteEffect::UpdatePreview {
            plugin: plugin_id.clone(),
            inputs: state.values.clone(),
            place: *place,
        });
    }
}

fn plan_env_from_sources(ctx: &QueryContext<'_>) -> OwnedPlanEnv {
    let app_commands = ctx
        .sources
        .app_commands
        .iter()
        .map(|entry| entry.command.clone())
        .collect();
    let plugins = ctx
        .sources
        .add_plugins
        .iter()
        .map(|plugin| PlanPlugin {
            id: plugin.plugin_id.clone(),
            name: plugin.name.clone(),
            manifest: plugin.manifest.clone(),
            schema: plugin.schema.clone(),
            // This environment checks an edited Add step, which runs no command.
            commands: Vec::new(),
        })
        .collect();
    OwnedPlanEnv {
        app_commands,
        plugins,
    }
}

struct OwnedPlanEnv {
    app_commands: Vec<achart_abi::commands::Command>,
    plugins: Vec<PlanPlugin>,
}

impl OwnedPlanEnv {
    fn as_env(&self) -> PlanEnvironment<'_> {
        PlanEnvironment {
            app_commands: &self.app_commands,
            plugins: &self.plugins,
            chart_nodes: &[],
        }
    }
}

fn is_wait_cancelling_key(event: &KeyEvent) -> bool {
    match &event.key {
        KeyName::Character(_) => true,
        KeyName::Named(named) => {
            matches!(
                named,
                NamedKey::Backspace | NamedKey::Delete | NamedKey::Space
            )
        }
        KeyName::Other => false,
    }
}

/// Whether a Tab press steps through the `@` scope's tabs: alone or with Shift, never with a
/// chord modifier.
const fn is_tab_step(event: &KeyEvent) -> bool {
    matches!(event.state, KeyState::Pressed)
        && !event.modifiers.control
        && !event.modifiers.alt
        && !event.modifiers.meta
}

fn ask_plugin_of(action: &PaletteAction) -> Option<&str> {
    match action {
        PaletteAction::SubmitAsk { plugin, .. } => Some(plugin.as_str()),
        PaletteAction::RunAppCommand { .. }
        | PaletteAction::RunPluginCommand { .. }
        | PaletteAction::OpenCommandForm { .. }
        | PaletteAction::OpenCatalogEntry { .. }
        | PaletteAction::OpenSymbol { .. }
        | PaletteAction::AddPlugin { .. }
        | PaletteAction::OpenAddForm { .. }
        | PaletteAction::SetAppSetting { .. }
        | PaletteAction::SetNodeSetting { .. }
        | PaletteAction::SetSeriesSetting { .. }
        | PaletteAction::SetDefaultSetting { .. }
        | PaletteAction::OpenSettingInForm { .. }
        | PaletteAction::OpenWorkspace { .. }
        | PaletteAction::SearchAllSources
        | PaletteAction::SearchProviderOnce { .. }
        | PaletteAction::RetryProvider { .. }
        | PaletteAction::ReviewPlugin { .. }
        | PaletteAction::UseScope { .. }
        | PaletteAction::NoOp => None,
    }
}

/// A response that used the event, redraws and carries `effects`.
fn redrawn(effects: Vec<PaletteEffect>) -> PaletteResponse {
    PaletteResponse {
        effects,
        used: true,
        redraw: true,
        ..PaletteResponse::default()
    }
}

fn find_list_row_rect(node: &SemanticNode, target_id: u64) -> Option<Rect> {
    if node.role == SemanticRole::List {
        return node
            .children
            .iter()
            .find(|child| child.id == target_id)
            .map(|row| row.rect);
    }
    node.children
        .iter()
        .find_map(|child| find_list_row_rect(child, target_id))
}

fn rect_contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x <= rect.x + rect.width
        && point.y >= rect.y
        && point.y <= rect.y + rect.height
}
