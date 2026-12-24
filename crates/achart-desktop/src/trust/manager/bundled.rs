//! The plugin manager's "Built in" rows: removing and restoring the plugins an app bundles, with
//! the confirmation the app asks for on each (#693, achart-app #73).
//!
//! A row the app gives [`ConfirmLevel::None`] asks the app to remove the plugin at once, and the
//! manager shows a "Removed X" toast with Undo. [`ConfirmLevel::Ask`] turns the row into a
//! confirmation with the first effect line. [`ConfirmLevel::TypeName`] opens a warning
//! under the row with every effect line and a text field: Remove takes a click only once the
//! field holds the plugin's name exactly.

use std::collections::BTreeMap;

use achart_draw::theme::{ColorToken, Lengths};
use achart_host::StopReason;
use achart_host::manifest::Permission;
use achart_ui::{
    Axis, Button, ButtonIcon, ButtonKind, FieldLook, Gap, Handler, Response, Stack, TextField,
    TextStyle, Ui, Widget,
};
use achart_view::ControlId;

use super::super::layout::{Panel, RowLines, Tree, key_of};
use super::installed::{chevron, remove_kind};
use super::{BundledRow, BundledState, ConfirmLevel};

pub(super) const RESTORE_DEFAULTS: ControlId = ControlId(3);
pub(super) const UNDO: ControlId = ControlId(4);
pub(super) const CANCEL: ControlId = ControlId(5);
pub(super) const CONFIRM: ControlId = ControlId(6);
pub(super) const INSTALL: ControlId = ControlId(8);
/// The Install button under an empty Installed section.
pub(super) const INSTALL_FIRST: ControlId = ControlId(9);
/// The typed confirmation's field. It is no button, so a click never reports it; it only keeps
/// the confirmation row's keys in step with its ids.
const FIELD: ControlId = ControlId(7);
/// The key of the typed confirmation's field among its line's widgets, which has the keyboard
/// from the start.
const FIELD_KEY: u64 = 1;
/// The id of the first bundled row's Remove, Restore or Undo button; the others follow one by
/// one, after the installed rows' ids.
const FIRST_BUNDLED: u64 = 1 << 32;
/// The tags a row may have: the app marks the plugin required, it may reach the network, and the
/// host stopped it.
const REQUIRED: &str = "Required";
pub(super) const NETWORK: &str = "Network";
pub(super) const STOPPED: &str = "Stopped";
/// The id of the first bundled row's name, which opens its page.
const FIRST_DETAILS: u64 = 1 << 33;

/// A bundled row the user is confirming the removal of.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Confirming {
    /// The plugin's id.
    pub(super) id: String,
    /// What the user typed, for [`ConfirmLevel::TypeName`].
    pub(super) typed: String,
    /// The typed confirmation's own `achart-ui` state: its focus, caret and composed text.
    pub(super) field: Ui,
}

impl Confirming {
    /// Starts confirming the removal of `id`, with the field holding the keyboard.
    pub(super) fn new(id: &str) -> Self {
        let mut field = Ui::new();
        // The panel finds a row's buttons in the semantic tree, so this `Ui` builds one too.
        field.set_semantic_tree(true);
        field.set_compact(true);
        field.set_focus(Some(key_of(FIELD_KEY)));
        Self {
            id: id.to_owned(),
            typed: String::new(),
            field,
        }
    }
}

/// What the typed confirmation's widgets send while the user types in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FieldMessage {
    /// The field holds this text now.
    Edit(String),
    /// Enter in the field.
    Submit,
    /// Cancel.
    Cancel,
}

/// The control of bundled row `index`'s Remove or Restore button.
pub(super) fn row_control(index: usize) -> ControlId {
    let offset = u64::try_from(index).unwrap_or(u64::MAX);
    ControlId(FIRST_BUNDLED.saturating_add(offset))
}

/// The bundled row whose Remove, Restore or Undo button `control` is, if it is one.
pub(super) fn row_of(control: ControlId) -> Option<usize> {
    let ControlId(id) = control;
    if id >= FIRST_DETAILS {
        return None;
    }
    usize::try_from(id.checked_sub(FIRST_BUNDLED)?).ok()
}

/// The control of bundled row `index`'s name.
pub(super) fn details_control(index: usize) -> ControlId {
    let offset = u64::try_from(index).unwrap_or(u64::MAX);
    ControlId(FIRST_DETAILS.saturating_add(offset))
}

/// The bundled row whose name `control` is, if it is one.
pub(super) fn details_of(control: ControlId) -> Option<usize> {
    let ControlId(id) = control;
    usize::try_from(id.checked_sub(FIRST_DETAILS)?).ok()
}

/// What the "Built in" rows show besides the rows themselves.
#[derive(Clone, Copy)]
pub(super) struct Shown<'a> {
    /// The row whose removal the user is confirming.
    pub(super) confirming: Option<&'a Confirming>,
    /// The plugin the user removed last, while Undo can still bring it back.
    pub(super) toast: Option<&'a str>,
    /// Whether the row with this button has its Remove without an outline.
    pub(super) quiet: &'a dyn Fn(ControlId) -> bool,
    /// Why the host stopped the plugins it stopped, by their ids.
    pub(super) stops: &'a BTreeMap<String, StopReason>,
}

/// Draws the "Built in" rows as `shown` says: the confirmation of one, and the toast for the plugin
/// removed last.
pub(super) fn draw_rows(panel: &mut Panel<'_>, rows: &[BundledRow], shown: Shown<'_>) {
    panel.section("Built in", None);
    for (index, row) in rows.iter().enumerate() {
        let first = panel.row_count();
        let control = row_control(index);
        let stopped = shown.stops.contains_key(&row.id);
        let line = RowLine {
            row,
            index,
            lines: panel.row_lines(),
            stopped,
        };
        let confirming = shown
            .confirming
            .filter(|confirming| confirming.id == row.id);
        match (confirming, row.confirm) {
            (Some(_), ConfirmLevel::Ask) => {
                let start = panel.row_count();
                let (tree, ids) = ask_tree(row, panel.row_lines());
                draw_line(panel, row, &tree, &ids);
                highlight(panel, start);
                panel.question(first);
            }
            (Some(confirming), ConfirmLevel::TypeName) => {
                let start = panel.row_count();
                let (tree, ids) = row_tree(line, Action::None);
                draw_line(panel, row, &tree, &ids);
                highlight(panel, start);
                draw_question(panel, row, confirming);
                panel.question(first);
            }
            // Not confirming, or confirming a row that removes at once.
            (Some(_) | None, _) => {
                let action = match row.state {
                    BundledState::Loaded => Action::Remove {
                        quiet: (shown.quiet)(control),
                    },
                    BundledState::Removed if shown.toast == Some(row.id.as_str()) => Action::Undo,
                    BundledState::Removed => Action::Restore,
                };
                let (tree, ids) = row_tree(line, action);
                draw_line(panel, row, &tree, &ids);
            }
        }
        panel.item(first, control);
    }
    draw_toast(panel, rows, shown.toast);
}

/// Draws `row`'s line, `tree`, with its icon before it and its summary under it.
fn draw_line(panel: &mut Panel<'_>, row: &BundledRow, tree: &Tree, ids: &[ControlId]) {
    panel.card_row(row.icon, tree, ids);
    if !row.summary.is_empty() {
        panel.detail(&row.summary);
        panel.small_gap();
    }
}

/// Pins the "Removed X · Undo" toast for `toast`, the plugin removed last, above the footer once
/// the app has removed it, so a refused removal shows none.
fn draw_toast(panel: &mut Panel<'_>, rows: &[BundledRow], toast: Option<&str>) {
    let toasted = toast.and_then(|id| {
        rows.iter()
            .find(|row| row.id == id && row.state == BundledState::Removed)
    });
    let Some(row) = toasted else {
        return;
    };
    let tree = line(vec![
        Widget::styled(format!("Removed {}", row.name), TextStyle::Small),
        button(1, UNDO, "Undo", ButtonKind::StrongQuiet),
    ]);
    panel.toast(&tree, &[UNDO], (ColorToken::Text, ColorToken::Background));
}

/// Draws the rows added since the column had `start` of them as the row being confirmed. The fill is
/// the faint one of a row under the pointer: `color.selected-row` is a solid black or white in some
/// themes, and text in `color.text` can't be read on it.
fn highlight(panel: &mut Panel<'_>, start: usize) {
    panel.band(start, Some(ColorToken::Hover.into()), ColorToken::Accent);
}

/// Feeds one event to `row`'s typed confirmation through `dispatch`, laying the field out as
/// [`draw_rows`] does in the manager's window.
pub(super) fn field_input(
    confirming: &mut Confirming,
    row: &BundledRow,
    window: super::ManagerWindow<'_>,
    dispatch: impl FnOnce(&mut Ui, &Widget<'static, FieldMessage>, &Lengths) -> Response<FieldMessage>,
) -> Response<FieldMessage> {
    let mut panel = Panel::card(window.theme, window.measure, window.size, 0.0, None);
    panel.start_block();
    let lengths = Lengths::from_theme(window.theme);
    let messages = FieldMessages {
        edit: Box::new(FieldMessage::Edit),
        submit: FieldMessage::Submit,
        cancel: FieldMessage::Cancel,
    };
    let tree = typed_tree(row, &confirming.typed, panel.row_lines(), messages);
    let _frame = confirming
        .field
        .view(&tree, panel.focused_row_area(), &lengths, window.measure);
    dispatch(&mut confirming.field, &tree, &lengths)
}

/// Whether `typed` names `row` exactly, so its typed confirmation may remove it.
pub(super) fn names(row: &BundledRow, typed: &str) -> bool {
    typed == row.name
}

/// The button of a bundled row.
#[derive(Clone, Copy)]
enum Action {
    /// None, while the row's typed confirmation is open.
    None,
    /// Remove, without its outline if `quiet`.
    Remove {
        quiet: bool,
    },
    /// Undo, on the row removed last.
    Undo,
    Restore,
}

/// Row `index` of the bundled plugins, and how it lies.
#[derive(Clone, Copy)]
struct RowLine<'a> {
    row: &'a BundledRow,
    index: usize,
    lines: RowLines,
    stopped: bool,
}

/// A loaded or removed row: its name, which opens its page, its kind and use, its tags, the button
/// for `action`, and an arrow that opens the page too.
fn row_tree(placed: RowLine<'_>, action: Action) -> (Tree, Vec<ControlId>) {
    let RowLine {
        row, index, lines, ..
    } = placed;
    let name = details_control(index);
    let (subtitle, name_kind) = match row.state {
        BundledState::Loaded => (subtitle(row), ButtonKind::Name),
        BundledState::Removed => (removed_subtitle(row), ButtonKind::DimName),
    };
    let button_of = match action {
        Action::None => None,
        Action::Remove { quiet } => Some(("Remove", remove_kind(quiet))),
        Action::Undo => Some(("Undo", ButtonKind::Secondary)),
        Action::Restore => Some(("Restore", ButtonKind::Secondary)),
    };
    let mut details = vec![Widget::styled(subtitle, TextStyle::Small), Widget::Fill];
    details.extend(
        tag_words(row, placed.stopped)
            .into_iter()
            .map(|(word, style)| Widget::styled(word, style)),
    );
    let name_button = button(1, name, &row.name, name_kind);
    let mut ids = vec![name];
    let mut action = Vec::new();
    if let Some((label, kind)) = button_of {
        let control = row_control(index);
        action.push(button(2, control, label, kind));
        action.push(chevron(name));
        ids.extend([control, name]);
    }
    let tree = if lines == RowLines::Wrapped {
        let mut first = vec![name_button, Widget::Fill];
        first.extend(action);
        two_lines(first, details)
    } else {
        let mut children = vec![name_button];
        children.extend(details);
        children.extend(action);
        line(children)
    };
    (tree, ids)
}

/// The words of the row's tags: Stopped if the host `stopped` the plugin, Required if the app marks
/// it so, and Network if it may reach the network. A removed row has none.
fn tag_words(row: &BundledRow, stopped: bool) -> Vec<(&'static str, TextStyle)> {
    if row.state == BundledState::Removed {
        return Vec::new();
    }
    let network = may_reach_network(&row.granted);
    [
        (stopped, STOPPED, TextStyle::DangerTag),
        (row.required, REQUIRED, TextStyle::StrongTag),
        (network, NETWORK, TextStyle::Tag),
    ]
    .into_iter()
    .filter_map(|(has, word, style)| has.then_some((word, style)))
    .collect()
}

/// Whether `granted` lets a plugin reach the network.
pub(super) fn may_reach_network(granted: &[Permission]) -> bool {
    granted
        .iter()
        .any(|permission| matches!(permission, Permission::Net(_) | Permission::UserHosts))
}

/// A row asking for confirmation: its name, its kind and use, its first effect line,
/// Cancel and Remove.
fn ask_tree(row: &BundledRow, lines: RowLines) -> (Tree, Vec<ControlId>) {
    let mut about = vec![
        // The weight of the name in [`row_tree`], so asking moves nothing.
        Widget::styled(row.name.clone(), TextStyle::Label),
        Widget::styled(subtitle(row), TextStyle::Small),
    ];
    let effect = row
        .effects
        .first()
        .map(|effect| Widget::styled(effect.clone(), TextStyle::Small));
    let answers = answers_to_ask();
    let tree = match lines {
        RowLines::One => {
            about.push(Widget::Fill);
            about.extend(effect);
            about.extend(answers);
            line(about)
        }
        RowLines::Wrapped => {
            let mut last = vec![Widget::Fill];
            last.extend(answers);
            let mut stack = vec![line(about)];
            stack.extend(effect);
            stack.push(line(last));
            stacked(stack)
        }
    };
    (tree, vec![CANCEL, CONFIRM])
}

/// The question under a row or on a plugin's page: its effects as a list behind a bar, and the
/// answers. If the removal needs the plugin's name typed, the bar is in `color.danger` and the
/// field is before the answers.
pub(super) fn draw_question(panel: &mut Panel<'_>, row: &BundledRow, confirming: &Confirming) {
    let typed = row.confirm == ConfirmLevel::TypeName;
    let (bar, dot) = if typed {
        (ColorToken::Danger, ColorToken::Danger)
    } else {
        (ColorToken::Border, ColorToken::TextMuted)
    };
    let start = panel.row_count();
    panel.small_gap();
    panel.start_block();
    panel.gap();
    let question = format!("Remove {}?", row.name);
    panel.custom_row(&Widget::styled(question, TextStyle::Strong), &[]);
    panel.small_gap();
    for effect in &row.effects {
        panel.small_gap();
        panel.custom_row(&Widget::styled(effect.clone(), TextStyle::Bullet(dot)), &[]);
    }
    panel.gap();
    if typed {
        let messages = FieldMessages {
            edit: Box::new(|_| FIELD),
            submit: CONFIRM,
            cancel: CANCEL,
        };
        let tree = typed_tree(row, &confirming.typed, panel.row_lines(), messages);
        panel.focused_row(confirming.field.clone(), &tree, &[FIELD, CANCEL, CONFIRM]);
    } else {
        let mut answers = vec![Widget::Fill];
        answers.extend(answers_to_ask());
        panel.custom_row(&line(answers), &[CANCEL, CONFIRM]);
    }
    panel.band(start, None, bar);
    panel.end_block();
    // The band's own space, then a gap before the next row.
    panel.gap();
    panel.gap();
}

/// The typed confirmation's line: "Type X", the field, Cancel and Remove, sending `messages`'
/// edit, submit and cancel. Remove sends the submit message, and only once `typed` names
/// `row`. When `lines` wraps, the field and the buttons each go on a line of their own.
fn typed_tree<M: Clone + 'static>(
    row: &BundledRow,
    typed: &str,
    lines: RowLines,
    messages: FieldMessages<M>,
) -> Widget<'static, M> {
    let FieldMessages {
        edit,
        submit,
        cancel,
    } = messages;
    let named = names(row, typed);
    let mut asked = vec![
        Widget::styled("Type", TextStyle::Small),
        Widget::styled(row.name.clone(), TextStyle::Strong),
    ];
    let field = Widget::TextField(TextField {
        key: key_of(FIELD_KEY),
        text: typed.to_owned().into(),
        label: format!("Type {} to remove it", row.name).into(),
        placeholder: "".into(),
        look: FieldLook::Box,
        on_change: Some(Handler::new(edit)),
        on_submit: Some(submit.clone()),
    });
    let buttons = [
        Widget::Button(Button {
            key: key_of(2),
            label: "Cancel".into(),
            kind: ButtonKind::Quiet,
            icon: ButtonIcon::None,
            on_press: Some(cancel),
        }),
        Widget::Button(Button {
            key: key_of(3),
            label: "Remove".into(),
            kind: ButtonKind::Danger,
            icon: ButtonIcon::None,
            on_press: named.then_some(submit),
        }),
    ];
    if lines == RowLines::One {
        asked.push(field);
        asked.extend(buttons);
        return line(asked);
    }
    let mut answers = vec![Widget::Fill];
    answers.extend(buttons);
    stacked(vec![line(asked), line(vec![field]), line(answers)])
}

/// The buttons that answer a question without a field.
fn answers_to_ask() -> [Tree; 2] {
    [
        button(1, CANCEL, "Cancel", ButtonKind::Quiet),
        button(2, CONFIRM, "Remove", ButtonKind::Primary),
    ]
}

/// The messages of [`typed_tree`]'s widgets. The panel's rows send `ControlId`s, but the field
/// needs its text in its messages, so the same line is built with either: `ControlId`s to draw,
/// [`FieldMessage`]s to take input.
struct FieldMessages<M> {
    edit: Box<dyn Fn(String) -> M>,
    submit: M,
    cancel: M,
}

/// What a removed row says after its name: "Removed", and the app's usage line if it gave one,
/// such as "Removed · was not used".
fn removed_subtitle(row: &BundledRow) -> String {
    if row.usage.is_empty() {
        "Removed".to_owned()
    } else {
        format!("Removed · {}", row.usage)
    }
}

/// The row's kind and, when the app gave one, how much it is used: "Series · 4 charts".
fn subtitle(row: &BundledRow) -> String {
    if row.usage.is_empty() {
        row.kind.clone()
    } else {
        format!("{} · {}", row.kind, row.usage)
    }
}

/// The `n`th control of a row: a button labelled `label` that stands for `id`.
pub(super) fn button(n: u64, id: ControlId, label: &str, kind: ButtonKind) -> Tree {
    Widget::Button(Button {
        key: key_of(n),
        label: label.to_owned().into(),
        kind,
        icon: ButtonIcon::None,
        on_press: Some(id),
    })
}

/// A row of a card too narrow for one line: `first`, and `second` under it.
pub(super) fn two_lines<M>(
    first: Vec<Widget<'static, M>>,
    second: Vec<Widget<'static, M>>,
) -> Widget<'static, M> {
    stacked(vec![line(first), line(second)])
}

/// `children` one under another with the small gap.
pub(super) fn stacked<M>(children: Vec<Widget<'static, M>>) -> Widget<'static, M> {
    Widget::Stack(Stack {
        axis: Axis::Column,
        gap: Gap::Small,
        padding: Gap::None,
        children,
    })
}

/// `children` side by side with the medium gap.
pub(super) fn line<M>(children: Vec<Widget<'static, M>>) -> Widget<'static, M> {
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Medium,
        padding: Gap::None,
        children,
    })
}

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod tests;
