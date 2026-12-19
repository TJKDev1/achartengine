//! Builds the `achart-ui` widget tree for each [`PaletteLevel`].

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::palette::PlanStep;
use achart_ui::{
    Axis, Button, ButtonKind, CheckLook, Checkbox, FieldLook, Gap, Handler, Key, List, Rows,
    Scroll, Stack, TextField, TextStyle, Widget,
};

use crate::form::{FormMessage, form_tree};
use crate::plan::{CheckedPlan, CheckedStep};
use crate::rows::{PaletteRow, RowGroup};
use crate::scope::{scope_label, scope_placeholder};

use super::{AskSession, FOLLOWUP_FIELD, PALETTE_LIST, PaletteLevel, PaletteState, QUERY_FIELD};

const CLEAR_SCOPE: Key = Key::named("palette.scope.clear");
const RESULTS_SCROLL: Key = Key::named("palette.results.scroll");
const ASK_SCROLL: Key = Key::named("palette.ask.scroll");
const ASK_BACK: Key = Key::named("palette.ask.back");
const ASK_RUN_PLAN: Key = Key::named("palette.ask.run_plan");
/// The Ask follow-up field's placeholder and name.
const FOLLOW_UP: &str = "Follow-up";

/// Contiguous rows sharing one [`RowGroup`], pre-formatted for `achart-ui`'s [`List`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroupRows {
    pub(crate) group: RowGroup,
    pub(crate) start: usize,
    pub(crate) items: Vec<(Key, String)>,
}

impl GroupRows {
    pub(crate) fn local_selected(&self, global: Option<usize>) -> Option<usize> {
        let local = global?.checked_sub(self.start)?;
        (local < self.items.len()).then_some(local)
    }
}

impl Rows for GroupRows {
    fn len(&self) -> usize {
        self.items.len()
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        self.items
            .get(index)
            .map_or(Cow::Borrowed(""), |(_, line)| Cow::Borrowed(line.as_str()))
    }

    fn key(&self, index: usize) -> Option<Key> {
        self.items.get(index).map(|(key, _)| *key)
    }
}

pub(crate) fn build_groups(rows: &[PaletteRow]) -> Vec<GroupRows> {
    let mut groups: Vec<GroupRows> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let entry = (Key::named(row.id.as_str()), format_row_line(row));
        if let Some(last) = groups.last_mut().filter(|g| g.group == row.group) {
            last.items.push(entry);
        } else {
            groups.push(GroupRows {
                group: row.group.clone(),
                start: index,
                items: vec![entry],
            });
        }
    }
    groups
}

pub(crate) fn group_list_key(group_index: usize) -> Key {
    Key::named("palette.group").child(group_index as u64)
}

/// Unified `achart-ui` message across Search, Form and Ask levels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UiMessage {
    QueryEdited(String),
    QuerySubmitted,
    ClearScope,
    ListRowSelected(usize),
    DisableSearchAsYouType(String),
    Form(FormMessage),
    AskBack,
    AskFollowUpEdited(String),
    AskFollowUpSubmitted,
    TogglePlanStep(u32),
    EditPlanAddStep(u32),
    RunPlan,
}

/// Builds the `achart-ui` tree for `palette`'s current level inside `height` pixels.
pub(crate) fn build_tree(palette: &PaletteState, height: f32) -> Widget<'_, UiMessage> {
    match &palette.level {
        PaletteLevel::Search => search_tree(palette, height),
        PaletteLevel::Form { state, .. } => {
            form_tree(state, (height - 96.0).max(80.0), UiMessage::Form)
        }
        PaletteLevel::Ask(session) => ask_tree(session, height),
    }
}

fn search_tree(palette: &PaletteState, height: f32) -> Widget<'_, UiMessage> {
    let mut column = Vec::new();
    column.push(search_header(palette));
    append_sent_to_bars(palette, &mut column);
    column.push(Widget::Divider);
    let list_height = (height - 96.0).max(80.0);
    column.extend(results_area(palette, list_height));
    if let Some(footer) = search_footer(palette) {
        column.push(Widget::Divider);
        column.push(footer);
    }
    Widget::Stack(Stack {
        axis: Axis::Column,
        gap: Gap::Small,
        padding: Gap::None,
        children: column,
    })
}

fn search_header(palette: &PaletteState) -> Widget<'_, UiMessage> {
    let mut row = Vec::new();
    if let Some(scope) = palette.scope {
        let badge = format!("{} {}", scope.prefix(), scope_label(scope));
        row.push(Widget::Button(Button {
            key: CLEAR_SCOPE,
            label: Cow::Owned(badge),
            kind: ButtonKind::Secondary,
            on_press: Some(UiMessage::ClearScope),
        }));
    }
    let placeholder = scope_placeholder(palette.scope);
    // The scope badge isn't part of the field's accessible name, so a scoped field is named by
    // its scope (`Add`) rather than by the placeholder (`Search`).
    let label = palette.scope.map_or(placeholder, scope_label);
    row.push(Widget::TextField(TextField {
        key: QUERY_FIELD,
        text: Cow::Borrowed(palette.query.as_str()),
        label: Cow::Borrowed(label),
        placeholder: Cow::Borrowed(placeholder),
        look: FieldLook::Search,
        on_change: Some(Handler::new(UiMessage::QueryEdited)),
        on_submit: Some(UiMessage::QuerySubmitted),
    }));
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: row,
    })
}

fn append_sent_to_bars<'a>(palette: &'a PaletteState, column: &mut Vec<Widget<'a, UiMessage>>) {
    for (plugin_id, plugin_name) in &palette.rows.sent_to {
        let notice = format!("Sent to {plugin_name}");
        let key = Key::named("palette.sent_to").child(Key::named(plugin_id).0);
        column.push(Widget::Stack(Stack {
            axis: Axis::Row,
            gap: Gap::Small,
            padding: Gap::None,
            children: vec![
                Widget::styled(notice, TextStyle::Muted),
                Widget::Fill,
                Widget::Button(Button {
                    key,
                    label: Cow::Borrowed("Turn off"),
                    kind: ButtonKind::Quiet,
                    on_press: Some(UiMessage::DisableSearchAsYouType(plugin_id.clone())),
                }),
            ],
        }));
    }
}

fn format_row_line(row: &PaletteRow) -> String {
    let mut line = String::new();
    if row.toggled_on == Some(true) {
        line.push_str("✓ ");
    }
    line.push_str(&row.title);
    if !row.hint.is_empty() {
        line.push_str(" — ");
        line.push_str(&row.hint);
    }
    if let Some(shortcut) = &row.shortcut {
        line.push_str(" [");
        line.push_str(shortcut);
        line.push(']');
    }
    line
}

/// The rows under the head, or `None` when there are none to show: an unscoped empty query
/// with no rows leaves the head alone, and the field's placeholder says what to type.
fn results_area(palette: &PaletteState, height: f32) -> Option<Widget<'_, UiMessage>> {
    if palette.rows.rows.is_empty() {
        let message = if palette.wait.is_waiting() {
            "Waiting for sources..."
        } else if palette.scope.is_none() && palette.query.trim().is_empty() {
            return None;
        } else {
            "No matches"
        };
        return Some(Widget::styled(message, TextStyle::Muted));
    }
    let selected = palette.selected_index();
    if let [single] = palette.groups.as_slice() {
        let heading = single.group.heading(palette.show_plugin_ids);
        return Some(Widget::Stack(Stack {
            axis: Axis::Column,
            gap: Gap::Small,
            padding: Gap::None,
            children: vec![
                Widget::styled(heading, TextStyle::Muted),
                Widget::List(List {
                    key: PALETTE_LIST,
                    rows: single,
                    selected,
                    // At least one row, even with a limit of 0, and no blank rows past the last.
                    shown: single
                        .items
                        .len()
                        .clamp(1, palette.style.max_group_rows.max(1)),
                    label: Cow::Borrowed("Palette results"),
                    on_select: Some(Handler::new(UiMessage::ListRowSelected)),
                }),
            ],
        }));
    }
    Some(grouped_scroll_area(palette, selected, height))
}

fn grouped_scroll_area(
    palette: &PaletteState,
    selected: Option<usize>,
    height: f32,
) -> Widget<'_, UiMessage> {
    let mut items = Vec::new();
    for (group_index, group) in palette.groups.iter().enumerate() {
        let start = group.start;
        let heading = group.group.heading(palette.show_plugin_ids);
        let list_label = format!("{heading} results");
        let local_selected = group.local_selected(selected);
        items.push(Widget::styled(heading, TextStyle::Muted));
        items.push(Widget::List(List {
            key: group_list_key(group_index),
            rows: group,
            selected: local_selected,
            shown: group.items.len().max(1),
            label: Cow::Owned(list_label),
            on_select: Some(Handler::new(move |local| {
                UiMessage::ListRowSelected(start + local)
            })),
        }));
    }
    Widget::Scroll(Scroll {
        key: RESULTS_SCROLL,
        height,
        child: Box::new(Widget::Stack(Stack {
            axis: Axis::Column,
            gap: Gap::Small,
            padding: Gap::None,
            children: items,
        })),
    })
}

impl Rows for crate::rows::BuiltRows {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        let Some(row) = self.rows.get(index) else {
            return Cow::Borrowed("");
        };
        Cow::Owned(format_row_line(row))
    }

    fn key(&self, index: usize) -> Option<Key> {
        self.rows.get(index).map(|row| Key::named(row.id.as_str()))
    }
}

fn search_footer(palette: &PaletteState) -> Option<Widget<'_, UiMessage>> {
    if palette.wait.is_waiting() {
        return Some(Widget::styled("Waiting for sources...", TextStyle::Muted));
    }
    let selected = palette.selected_row()?;
    if selected.sensitive {
        return Some(Widget::styled(
            "Sensitive command: press Enter to confirm",
            TextStyle::Warning,
        ));
    }
    None
}

fn ask_tree(session: &AskSession, height: f32) -> Widget<'_, UiMessage> {
    let header = Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: vec![
            Widget::styled(session.provider_name.as_str(), TextStyle::Heading),
            Widget::Fill,
            Widget::Button(Button {
                key: ASK_BACK,
                label: Cow::Borrowed("Back"),
                kind: ButtonKind::Quiet,
                on_press: Some(UiMessage::AskBack),
            }),
        ],
    });
    let mut body = vec![Widget::styled(session.question.as_str(), TextStyle::Muted)];
    if session.loading {
        body.push(Widget::styled("Waiting for answer...", TextStyle::Muted));
    }
    if let Some(problem) = &session.problem {
        body.push(Widget::styled(problem.as_str(), TextStyle::Warning));
    }
    if let Some(text) = &session.answer_text {
        // Plain text card: no links, markup or embedded buttons (ADR 0075).
        body.push(Widget::text(text.as_str()));
    }
    if let Some(plan) = &session.plan {
        append_plan_widgets(plan, &mut body);
    }
    let follow_up = Widget::TextField(TextField {
        key: FOLLOWUP_FIELD,
        text: Cow::Borrowed(session.follow_up.as_str()),
        label: Cow::Borrowed(FOLLOW_UP),
        placeholder: Cow::Borrowed(FOLLOW_UP),
        look: FieldLook::Box,
        on_change: Some(Handler::new(UiMessage::AskFollowUpEdited)),
        on_submit: Some(UiMessage::AskFollowUpSubmitted),
    });
    Widget::Stack(Stack {
        axis: Axis::Column,
        gap: Gap::Medium,
        padding: Gap::None,
        children: vec![
            header,
            Widget::Scroll(Scroll {
                key: ASK_SCROLL,
                height: (height - 104.0).max(80.0),
                child: Box::new(Widget::Stack(Stack {
                    axis: Axis::Column,
                    gap: Gap::Small,
                    padding: Gap::None,
                    children: body,
                })),
            }),
            follow_up,
        ],
    })
}

fn append_plan_widgets<'a>(plan: &'a CheckedPlan, out: &mut Vec<Widget<'a, UiMessage>>) {
    if plan.steps.is_empty() {
        return;
    }
    out.push(Widget::Divider);
    out.push(Widget::styled("Proposed plan", TextStyle::Muted));
    for step in &plan.steps {
        out.push(plan_step_row(step));
    }
    if let Some(label) = plan.run_label() {
        out.push(Widget::Button(Button {
            key: ASK_RUN_PLAN,
            label: Cow::Owned(label),
            kind: ButtonKind::Primary,
            on_press: Some(UiMessage::RunPlan),
        }));
    }
}

fn plan_step_row(step: &CheckedStep) -> Widget<'_, UiMessage> {
    let step_id = step.id;
    let check_key = Key::named("palette.plan.step").child(u64::from(step_id));
    if let Some(reason) = step.rejection_reason() {
        let label = format!("{} ({reason})", step.title);
        return Widget::Checkbox(Checkbox {
            key: check_key,
            label: Cow::Owned(label),
            checked: false,
            look: CheckLook::Switch,
            on_toggle: None,
        });
    }
    let mut row = vec![Widget::Checkbox(Checkbox {
        key: check_key,
        label: Cow::Borrowed(step.title.as_str()),
        checked: step.enabled,
        look: CheckLook::Switch,
        on_toggle: Some(Handler::new(move |_| UiMessage::TogglePlanStep(step_id))),
    })];
    if matches!(step.step, PlanStep::Add { .. }) {
        row.push(Widget::Fill);
        row.push(Widget::Button(Button {
            key: Key::named("palette.plan.edit").child(u64::from(step_id)),
            label: Cow::Borrowed("Edit"),
            kind: ButtonKind::Quiet,
            on_press: Some(UiMessage::EditPlanAddStep(step_id)),
        }));
    }
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: row,
    })
}
