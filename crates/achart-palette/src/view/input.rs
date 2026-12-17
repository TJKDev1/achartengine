//! Keyboard, pointer, touch and IME input routing for [`Palette`] (ADR 0075).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::palette::{PlanStep, Scope};
use achart_draw::input::{
    Button as MouseButton, Input, Key as KeyName, KeyEvent, KeyState, NamedKey, PointerAction,
    PointerEvent, TextEvent, TouchEvent, TouchPhase, WheelEvent,
};
use achart_draw::theme::Lengths;
use achart_draw::{Point, Rect};

use crate::form::{FormMessage, FormState, FormTarget};
use crate::plan::{PlanEnvironment, PlanPlugin};
use crate::policy::is_contained;
use crate::rows::{CommandOwner, PaletteAction, QueryContext};
use crate::scope::parse_scope;
use crate::wait::EnterDecision;

use super::tree::{UiMessage, build_tree};
use super::{
    AskSession, DrawContext, FOLLOWUP_FIELD, ImeState, PALETTE_LIST, Palette, PaletteEffect,
    PaletteLevel, PaletteResponse, PressState, QUERY_FIELD,
};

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
        match event {
            Input::Pointer(pointer) => self.handle_pointer(*pointer, ctx, draw),
            Input::Touch(touch) => self.handle_touch(*touch, ctx, draw),
            Input::Wheel(wheel) => self.dispatch_ui(&self.local_wheel(*wheel), ctx, draw),
            Input::Key(key) => self.handle_key(key, ctx, draw),
        }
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
            }
            TextEvent::FocusGained => {}
        }
        let lengths = Lengths::from_theme(draw.theme);
        let ui_response = {
            let widget_tree = build_tree(&self.state, self.state.inner.height);
            self.ui.text(&widget_tree, event, &lengths, draw.measure)
        };
        self.apply_ui_response(ui_response, ctx, false)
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
                self.dispatch_ui_press(&local, ctx, draw)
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
                let previous = core::mem::replace(&mut self.state.press, PressState::Idle);
                if previous == PressState::Idle {
                    // Ignore releases whose mouse-down happened before the palette opened.
                    return PaletteResponse {
                        used: true,
                        ..PaletteResponse::default()
                    };
                }
                let local = self.local_pointer(pointer);
                let mut out = self.dispatch_ui(&local, ctx, draw);
                if let PressState::Row(index) = previous
                    && rect_contains(self.state.rect, pointer.point)
                {
                    out.effects.extend(self.activate_row_index(index, ctx));
                    out.redraw = true;
                }
                out.used = true;
                out
            }
            PointerAction::Left => {
                self.state.press = PressState::Idle;
                self.dispatch_ui(&self.local_pointer(pointer), ctx, draw)
            }
            PointerAction::Moved | PointerAction::Released(_) => {
                self.dispatch_ui(&self.local_pointer(pointer), ctx, draw)
            }
        }
    }

    fn handle_touch(
        &mut self,
        touch: TouchEvent,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        match touch.phase {
            TouchPhase::Started => {
                if !rect_contains(self.state.rect, touch.point) {
                    return self.close_consuming();
                }
                self.state.press = PressState::Inside;
                let local = self.local_touch(touch);
                self.dispatch_ui_press(&local, ctx, draw)
            }
            TouchPhase::Ended => {
                let previous = core::mem::replace(&mut self.state.press, PressState::Idle);
                if previous == PressState::Idle {
                    return PaletteResponse {
                        used: true,
                        ..PaletteResponse::default()
                    };
                }
                let local = self.local_touch(touch);
                let mut out = self.dispatch_ui(&local, ctx, draw);
                if let PressState::Row(index) = previous
                    && rect_contains(self.state.rect, touch.point)
                {
                    out.effects.extend(self.activate_row_index(index, ctx));
                    out.redraw = true;
                }
                out.used = true;
                out
            }
            TouchPhase::Cancelled => {
                self.state.press = PressState::Idle;
                self.dispatch_ui(&self.local_touch(touch), ctx, draw)
            }
            TouchPhase::Moved => self.dispatch_ui(&self.local_touch(touch), ctx, draw),
        }
    }

    fn handle_key(
        &mut self,
        event: &KeyEvent,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        if event.state == KeyState::Released {
            let mut out = self.dispatch_ui(&Input::Key(event.clone()), ctx, draw);
            out.used = true;
            return out;
        }
        match &self.state.level {
            PaletteLevel::Search => self.handle_search_key(event, ctx, draw),
            PaletteLevel::Form { .. } | PaletteLevel::Ask(_) => {
                self.handle_sublevel_key(event, ctx, draw)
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
            let mut out = self.dispatch_ui(&Input::Key(event.clone()), ctx, draw);
            out.used = true;
            return out;
        }
        let named = match &event.key {
            KeyName::Named(named) => Some(*named),
            KeyName::Character(_) | KeyName::Other => None,
        };
        if named == Some(NamedKey::Escape) && event.state == KeyState::Pressed {
            if self.state.wait.cancel() {
                return PaletteResponse {
                    used: true,
                    redraw: true,
                    ..PaletteResponse::default()
                };
            }
            return self.close_consuming();
        }
        if matches!(
            named,
            Some(NamedKey::ArrowUp | NamedKey::ArrowDown | NamedKey::PageUp | NamedKey::PageDown)
        ) {
            self.move_selection(named);
            return PaletteResponse {
                used: true,
                redraw: true,
                ..PaletteResponse::default()
            };
        }
        if named == Some(NamedKey::Backspace)
            && self.state.query.is_empty()
            && self.state.scope.is_some()
            && self.ui.focus() == Some(QUERY_FIELD)
        {
            return self.clear_scope(ctx);
        }
        if named == Some(NamedKey::Enter)
            && matches!(self.ui.focus(), Some(QUERY_FIELD | PALETTE_LIST) | None)
        {
            return self.handle_search_enter(event.state, ctx);
        }
        if self.state.wait.is_waiting() && is_wait_cancelling_key(event) {
            let _cancelled = self.state.wait.cancel();
        }
        let mut out = self.dispatch_ui(&Input::Key(event.clone()), ctx, draw);
        out.used = true;
        out
    }

    fn handle_search_enter(&mut self, state: KeyState, ctx: &QueryContext<'_>) -> PaletteResponse {
        if state != KeyState::Pressed {
            return PaletteResponse {
                used: true,
                ..PaletteResponse::default()
            };
        }
        if self.state.scope == Some(Scope::Ask) {
            let effects = self.submit_ask_from_search(ctx);
            return PaletteResponse {
                effects,
                used: true,
                redraw: true,
                ..PaletteResponse::default()
            };
        }
        let has_query = !self.state.query.trim().is_empty();
        match self
            .state
            .wait
            .on_enter(ctx.now, self.state.user_moved_selection, has_query)
        {
            EnterDecision::Waiting { .. } => PaletteResponse {
                used: true,
                redraw: true,
                ..PaletteResponse::default()
            },
            EnterDecision::RunNow => {
                let target = if self.state.user_moved_selection {
                    self.selected_index()
                } else {
                    self.state.rows.default_enter
                };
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
        let mut out = self.dispatch_ui(&Input::Key(event.clone()), ctx, draw);
        let escape = matches!(
            (&event.key, event.state),
            (KeyName::Named(NamedKey::Escape), KeyState::Pressed)
        );
        if escape && !out.used {
            out.effects.extend(self.leave_sublevel());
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
        self.refresh(ctx);
        PaletteResponse {
            effects: vec![PaletteEffect::QueryChanged {
                scope: None,
                query: self.state.query.clone(),
            }],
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
    ) -> PaletteResponse {
        let lengths = Lengths::from_theme(draw.theme);
        let ui_response = {
            let widget_tree = build_tree(&self.state, self.state.inner.height);
            self.ui
                .input(&widget_tree, local_event, &lengths, draw.measure)
        };
        self.apply_ui_response(ui_response, ctx, false)
    }

    fn dispatch_ui_press(
        &mut self,
        local_event: &Input,
        ctx: &QueryContext<'_>,
        draw: &DrawContext<'_>,
    ) -> PaletteResponse {
        let lengths = Lengths::from_theme(draw.theme);
        let ui_response = {
            let widget_tree = build_tree(&self.state, self.state.inner.height);
            self.ui
                .input(&widget_tree, local_event, &lengths, draw.measure)
        };
        self.apply_ui_response(ui_response, ctx, true)
    }

    fn apply_ui_response(
        &mut self,
        response: achart_ui::Response<UiMessage>,
        ctx: &QueryContext<'_>,
        is_press: bool,
    ) -> PaletteResponse {
        let mut effects = Vec::new();
        for message in response.messages {
            self.apply_message(message, ctx, is_press, &mut effects);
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
        is_press: bool,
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
            UiMessage::ListRowSelected(index) => self.on_list_row_selected(index, is_press),
            UiMessage::RowButtonActivated(index) => {
                self.on_row_button_activated(index, ctx, effects);
            }
            UiMessage::DisableSearchAsYouType(plugin) => {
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

    fn on_list_row_selected(&mut self, index: usize, is_press: bool) {
        let _cancelled = self.state.wait.cancel();
        if let Some(row) = self.state.rows.get(index) {
            self.state.selected_id = Some(row.id.clone());
            self.state.user_moved_selection = true;
            if is_press {
                self.state.press = PressState::Row(index);
            }
        }
    }

    fn on_row_button_activated(
        &mut self,
        index: usize,
        ctx: &QueryContext<'_>,
        effects: &mut Vec<PaletteEffect>,
    ) {
        let _cancelled = self.state.wait.cancel();
        if let Some(row) = self.state.rows.get(index) {
            self.state.selected_id = Some(row.id.clone());
            self.state.user_moved_selection = true;
            effects.extend(self.activate_row_index(index, ctx));
        }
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
                if let Some(mut session) = return_to_ask {
                    if let Some(plan) = &mut session.plan {
                        let env = plan_env_from_sources(ctx);
                        let _updated =
                            plan.update_add_step(step_id, state.values, place, &env.as_env());
                    }
                    self.state.level = PaletteLevel::Ask(session);
                    self.ui.set_focus(Some(FOLLOWUP_FIELD));
                }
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
                    self.ui.set_focus(Some(QUERY_FIELD));
                }
            }
            PaletteLevel::Ask(_) => {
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
                PlanStep::Command { .. } | PlanStep::Set { .. } => None,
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
        self.state.level = PaletteLevel::Form {
            state: Box::new(state),
            return_to_ask: Some(session),
        };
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
            .selected_row()
            .and_then(|row| match &row.action {
                PaletteAction::SubmitAsk { plugin, .. } => Some(plugin.clone()),
                PaletteAction::RunAppCommand { .. }
                | PaletteAction::RunPluginCommand { .. }
                | PaletteAction::OpenCommandForm { .. }
                | PaletteAction::OpenCatalogEntry { .. }
                | PaletteAction::OpenSymbol { .. }
                | PaletteAction::AddPlugin { .. }
                | PaletteAction::OpenAddForm { .. }
                | PaletteAction::SetAppSetting { .. }
                | PaletteAction::SetNodeSetting { .. }
                | PaletteAction::OpenSettingInForm { .. }
                | PaletteAction::OpenWorkspace { .. }
                | PaletteAction::SearchProviderOnce { .. }
                | PaletteAction::RetryProvider { .. }
                | PaletteAction::ReviewPlugin { .. }
                | PaletteAction::NoOp => None,
            })
            .or_else(|| {
                ctx.sources
                    .ask_providers
                    .first()
                    .map(|provider| provider.plugin_id.clone())
            });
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
        match action {
            PaletteAction::NoOp => Vec::new(),
            PaletteAction::SearchProviderOnce { .. } | PaletteAction::RetryProvider { .. } => {
                vec![PaletteEffect::Activate(action)]
            }
            PaletteAction::SubmitAsk { plugin, question } => {
                self.start_ask_session(&plugin, question, ctx)
            }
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
            | PaletteAction::OpenSettingInForm { .. }
            | PaletteAction::OpenWorkspace { .. }
            | PaletteAction::ReviewPlugin { .. } => {
                let mut effects = vec![PaletteEffect::Activate(action)];
                effects.extend(self.close());
                effects
            }
        }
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
        self.state.level = PaletteLevel::Form {
            state: Box::new(state),
            return_to_ask: None,
        };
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
        self.state.level = PaletteLevel::Form {
            state: Box::new(state),
            return_to_ask: None,
        };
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

fn rect_contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x <= rect.x + rect.width
        && point.y >= rect.y
        && point.y <= rect.y + rect.height
}
